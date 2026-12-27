//! A tiny HTTP server that hands torrent files to a player.
//!
//! Players seek by asking for byte ranges, which is all this speaks. It only listens on
//! this computer, on a random port, behind a random path, so websites cannot reach it.

use std::{
    future::Future,
    hash::{BuildHasher as _, Hasher as _, RandomState},
    io::SeekFrom,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, Result};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::{
    io::{
        AsyncRead, AsyncReadExt as _, AsyncSeek, AsyncSeekExt as _, AsyncWriteExt as _, BufReader,
    },
    net::{TcpListener, TcpStream},
    time::timeout,
};

const MAX_HEAD: usize = 16 * 1024;
/// Large enough that a 4K film does not spend its time switching tasks.
const CHUNK: usize = 256 * 1024;

/// Where the bytes come from.
pub trait Files: Send + Sync + 'static {
    type File: AsyncRead + AsyncSeek + Unpin + Send;

    /// Opens a file and tells its length.
    fn open(
        &self,
        hash: &str,
        index: usize,
    ) -> impl Future<Output = Option<(Self::File, u64)>> + Send;
}

#[derive(Clone, Debug)]
pub struct Server {
    address: SocketAddr,
    secret: String,
}

impl Server {
    pub async fn start(files: Arc<impl Files>) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .context("cannot open a local port for the player")?;
        let server = Self {
            address: listener.local_addr()?,
            secret: secret(),
        };
        let secret = server.secret.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((socket, _)) => {
                        let (files, secret) = (files.clone(), secret.clone());
                        tokio::spawn(async move {
                            if let Err(err) = answer(socket, &secret, &*files).await {
                                tracing::debug!("player connection: {err:#}");
                            }
                        });
                    }
                    // Out of file handles, most likely. Give them time to come back.
                    Err(err) => {
                        tracing::warn!("cannot accept a connection: {err}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        });
        Ok(server)
    }

    /// The address of a file. The name is only there for players that show or trust it.
    pub fn url(&self, hash: &str, index: usize, name: &str) -> String {
        let name = utf8_percent_encode(name, NON_ALPHANUMERIC);
        format!(
            "http://{}/{}/{hash}/{index}/{name}",
            self.address, self.secret
        )
    }
}

/// 128 random bits. `RandomState` is seeded by the operating system.
fn secret() -> String {
    let half = || RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", half(), half())
}

async fn answer(mut socket: TcpStream, secret: &str, files: &impl Files) -> Result<()> {
    let head = timeout(Duration::from_secs(10), read_head(&mut socket))
        .await
        .context("no request")??;
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (
        request.next().unwrap_or_default(),
        request.next().unwrap_or_default(),
    );
    if !matches!(method, "GET" | "HEAD") {
        return refuse(&mut socket, "405 Method Not Allowed", "").await;
    }

    let mut parts = path.trim_start_matches('/').split('/');
    let (key, hash, index, name) = (parts.next(), parts.next(), parts.next(), parts.next());
    let index = index.and_then(|index| index.parse().ok());
    let (Some(key), Some(hash), Some(index)) = (key, hash, index) else {
        return refuse(&mut socket, "404 Not Found", "").await;
    };
    if key != secret {
        return refuse(&mut socket, "404 Not Found", "").await;
    }
    let Some((mut file, length)) = files.open(hash, index).await else {
        return refuse(&mut socket, "404 Not Found", "").await;
    };

    let wanted = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("range"))
        .map(|(_, value)| value.trim());
    let (status, start, end) = match range(wanted, length) {
        Range::All => ("200 OK", 0, length),
        Range::Part(start, end) => ("206 Partial Content", start, end),
        Range::Impossible => {
            let extra = format!("Content-Range: bytes */{length}\r\n");
            return refuse(&mut socket, "416 Range Not Satisfiable", &extra).await;
        }
    };

    let mut reply = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {}\r\n\
         Content-Length: {}\r\n\
         Accept-Ranges: bytes\r\n\
         Connection: close\r\n",
        content_type(name.unwrap_or_default()),
        end - start,
    );
    if status.starts_with("206") {
        reply.push_str(&format!(
            "Content-Range: bytes {start}-{}/{length}\r\n",
            end - 1
        ));
    }
    reply.push_str("\r\n");
    socket.write_all(reply.as_bytes()).await?;
    if method == "HEAD" {
        return Ok(socket.shutdown().await?);
    }

    file.seek(SeekFrom::Start(start)).await?;
    let mut body = BufReader::with_capacity(CHUNK, file.take(end - start));
    let (mut reader, mut writer) = socket.into_split();
    let send = async {
        tokio::io::copy_buf(&mut body, &mut writer).await?;
        writer.shutdown().await
    };
    // A player that seeks drops the connection while we may still wait for a piece nobody
    // needs any more. Noticing that right away lets the new position have the bandwidth.
    let hung_up = async {
        let mut byte = [0; 32];
        while matches!(reader.read(&mut byte).await, Ok(count) if count > 0) {}
    };
    tokio::select! {
        sent = send => Ok(sent?),
        () = hung_up => Ok(()),
    }
}

async fn read_head(socket: &mut TcpStream) -> Result<String> {
    let mut head = Vec::with_capacity(1024);
    loop {
        if socket.read_buf(&mut head).await? == 0 {
            anyhow::bail!("the connection closed early");
        }
        if let Some(end) = head.windows(4).position(|window| window == b"\r\n\r\n") {
            head.truncate(end);
            return Ok(String::from_utf8(head)?);
        }
        if head.len() > MAX_HEAD {
            anyhow::bail!("the request is too long");
        }
    }
}

async fn refuse(socket: &mut TcpStream, status: &str, extra: &str) -> Result<()> {
    let reply =
        format!("HTTP/1.1 {status}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n");
    socket.write_all(reply.as_bytes()).await?;
    Ok(socket.shutdown().await?)
}

#[derive(Debug, PartialEq, Eq)]
enum Range {
    All,
    /// From the first byte up to, but not including, the second.
    Part(u64, u64),
    Impossible,
}

/// Reads a `Range` header. Anything this does not understand gets the whole file, as the
/// standard asks for.
fn range(header: Option<&str>, length: u64) -> Range {
    let Some((first, last)) = header
        .and_then(|value| value.strip_prefix("bytes="))
        .filter(|ranges| !ranges.contains(','))
        .and_then(|range| range.trim().split_once('-'))
    else {
        return Range::All;
    };
    let (start, end) = if first.is_empty() {
        // The last so many bytes.
        let Ok(count) = last.parse::<u64>() else {
            return Range::All;
        };
        (length.saturating_sub(count), length)
    } else {
        let Ok(start) = first.parse::<u64>() else {
            return Range::All;
        };
        let end = if last.is_empty() {
            length
        } else {
            match last.parse::<u64>() {
                Ok(last) => last.saturating_add(1).min(length),
                Err(_) => return Range::All,
            }
        };
        (start, end)
    };
    if start < end {
        Range::Part(start, end)
    } else {
        Range::Impossible
    }
}

fn content_type(name: &str) -> &'static str {
    let extension = name.rsplit("%2E").next().unwrap_or_default();
    match extension.to_ascii_lowercase().as_str() {
        "mkv" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "ts" | "m2ts" => "video/mp2t",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    struct Memory(Vec<u8>);

    impl Files for Memory {
        type File = Cursor<Vec<u8>>;

        async fn open(&self, hash: &str, index: usize) -> Option<(Self::File, u64)> {
            (hash == "film" && index == 1)
                .then(|| (Cursor::new(self.0.clone()), self.0.len() as u64))
        }
    }

    async fn ask(server: &Server, method: &str, path: &str, headers: &str) -> (String, Vec<u8>) {
        let mut socket = TcpStream::connect(server.address).await.expect("connect");
        let request = format!("{method} {path} HTTP/1.1\r\nHost: x\r\n{headers}\r\n");
        socket.write_all(request.as_bytes()).await.expect("write");
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).await.expect("read");
        let split = reply
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("head");
        let body = reply.split_off(split + 4);
        (String::from_utf8(reply).expect("text"), body)
    }

    #[tokio::test]
    async fn serves_ranges() {
        let data: Vec<u8> = (0..1_000_000_u32).map(|n| (n % 251) as u8).collect();
        let server = Server::start(Arc::new(Memory(data.clone())))
            .await
            .expect("server");
        let url = server.url("film", 1, "A film (2010).mkv");
        let path = url
            .split_once("//")
            .and_then(|(_, rest)| rest.split_once('/'))
            .expect("path")
            .1;
        let path = format!("/{path}");

        let (head, body) = ask(&server, "GET", &path, "").await;
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert!(
            head.contains("Content-Type: video/x-matroska\r\n"),
            "{head}"
        );
        assert_eq!(body, data);

        let (head, body) = ask(&server, "GET", &path, "range: bytes=500000-\r\n").await;
        assert!(head.starts_with("HTTP/1.1 206"), "{head}");
        assert!(
            head.contains("Content-Range: bytes 500000-999999/1000000\r\n"),
            "{head}"
        );
        assert_eq!(body, data[500_000..]);

        let (_, body) = ask(&server, "GET", &path, "Range: bytes=10-19\r\n").await;
        assert_eq!(body, data[10..20]);

        let (head, body) = ask(&server, "HEAD", &path, "").await;
        assert!(head.contains("Content-Length: 1000000\r\n"), "{head}");
        assert!(body.is_empty());

        let (head, _) = ask(&server, "GET", &path, "Range: bytes=1000000-\r\n").await;
        assert!(head.starts_with("HTTP/1.1 416"), "{head}");
    }

    #[tokio::test]
    async fn keeps_strangers_out() {
        let server = Server::start(Arc::new(Memory(vec![1; 10])))
            .await
            .expect("server");
        for path in ["/", "/film/1/a.mkv", "/0000/film/1/a.mkv"] {
            let (head, _) = ask(&server, "GET", path, "").await;
            assert!(head.starts_with("HTTP/1.1 404"), "{path}: {head}");
        }
        let missing = format!("/{}/film/7/a.mkv", server.secret);
        let (head, _) = ask(&server, "GET", &missing, "").await;
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        let (head, _) = ask(&server, "DELETE", "/", "").await;
        assert!(head.starts_with("HTTP/1.1 405"), "{head}");
        assert_eq!(server.secret.len(), 32);
        assert_ne!(secret(), secret());
    }

    #[test]
    fn range_headers() {
        assert_eq!(range(None, 100), Range::All);
        assert_eq!(range(Some("bytes=0-"), 100), Range::Part(0, 100));
        assert_eq!(range(Some("bytes=10-19"), 100), Range::Part(10, 20));
        assert_eq!(range(Some("bytes=90-500"), 100), Range::Part(90, 100));
        assert_eq!(range(Some("bytes=-10"), 100), Range::Part(90, 100));
        assert_eq!(range(Some("bytes=-500"), 100), Range::Part(0, 100));
        assert_eq!(range(Some("bytes=100-"), 100), Range::Impossible);
        assert_eq!(range(Some("bytes=5-2"), 100), Range::Impossible);
        assert_eq!(range(Some("bytes=0-1,5-6"), 100), Range::All);
        assert_eq!(range(Some("lines=1-2"), 100), Range::All);
        assert_eq!(
            range(Some("bytes=0-18446744073709551615"), 100),
            Range::Part(0, 100)
        );
    }
}
