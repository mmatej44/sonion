//! Plays a torrent from a neighbour on this computer, the way a player would.

use std::{
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use librqbit::{
    AddTorrent, AddTorrentOptions, CreateTorrentOptions, ListenerOptions, Session, SessionOptions,
    create_torrent, limits::LimitsConfig, spawn_utils::BlockingSpawner,
};
use sonion::{
    addon::Torrent,
    torrent::{Engine, Options},
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
};

const FILM: usize = 6_000_000;

/// Bytes without a pattern, so a piece in the wrong place cannot go unnoticed.
fn noise(length: usize) -> Vec<u8> {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut bytes = Vec::with_capacity(length + 8);
    while bytes.len() < length {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend(state.to_le_bytes());
    }
    bytes.truncate(length);
    bytes
}

/// A tracker that knows a few peers on this computer.
async fn tracker(peers: Vec<u16>) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("tracker");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).await;
            let mut body = format!("d8:intervali60e5:peers{}:", peers.len() * 6).into_bytes();
            for peer in &peers {
                body.extend([127, 0, 0, 1]);
                body.extend(peer.to_be_bytes());
            }
            body.push(b'e');
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(&body).await;
        }
    });
    address
}

/// Shares a folder, with that many bytes in a piece, and no more than `limit` bytes per second.
async fn seed(folder: &Path, piece: u32, limit: Option<u32>) -> (Arc<Session>, String, u16) {
    let torrent = create_torrent(
        folder,
        CreateTorrentOptions {
            name: None,
            trackers: Vec::new(),
            piece_length: Some(piece),
        },
        &BlockingSpawner::new(1),
    )
    .await
    .expect("torrent");

    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .and_then(|probe| probe.local_addr())
        .expect("free port")
        .port();
    let session = Session::new_with_opts(
        folder.to_owned(),
        SessionOptions {
            dht: None,
            disable_local_service_discovery: true,
            ipv4_only: true,
            listen: Some(ListenerOptions {
                listen_addr: (Ipv4Addr::LOCALHOST, port).into(),
                ipv4_only: true,
                ..ListenerOptions::default()
            }),
            ratelimits: LimitsConfig {
                upload_bps: limit.and_then(NonZeroU32::new),
                download_bps: None,
            },
            ..SessionOptions::default()
        },
    )
    .await
    .expect("seeder");
    let hash = torrent.info_hash().as_string();
    session
        .add_torrent(
            AddTorrent::from_bytes(torrent.as_bytes().expect("bytes")),
            Some(AddTorrentOptions {
                overwrite: true,
                output_folder: Some(folder.to_string_lossy().into_owned()),
                ..AddTorrentOptions::default()
            }),
        )
        .await
        .expect("seed")
        .into_handle()
        .expect("handle")
        .wait_until_completed()
        .await
        .expect("complete");
    (session, hash, port)
}

/// Reads part of a file from its address and returns the status line and the bytes.
async fn fetch(url: &str, range: Option<(usize, usize)>) -> (String, Vec<u8>) {
    let rest = url.strip_prefix("http://").expect("http");
    let (host, path) = rest.split_once('/').expect("path");
    let mut socket = TcpStream::connect(host).await.expect("connect");
    let range = range.map_or_else(String::new, |(start, end)| {
        format!("Range: bytes={start}-{}\r\n", end - 1)
    });
    socket
        .write_all(format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\n{range}\r\n").as_bytes())
        .await
        .expect("request");
    let mut reply = Vec::new();
    socket.read_to_end(&mut reply).await.expect("reply");
    let split = reply
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("head");
    let body = reply.split_off(split + 4);
    let status = String::from_utf8_lossy(&reply)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    (status, body)
}

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("sonion-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("folder");
    folder
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plays_a_torrent_while_it_downloads() {
    let shared = folder("shared");
    let cache = folder("cache");
    let film = noise(FILM);
    std::fs::write(shared.join("A Film (2010) 1080p.mkv"), &film).expect("film");
    std::fs::write(shared.join("Z sample.mkv"), noise(900_000)).expect("sample");
    let (seeder, hash, port) = seed(&shared, 64 * 1024, None).await;
    let tracker = tracker(vec![port]).await;

    let engine = Engine::new(cache.clone());
    let options = Options {
        upload_limit: None,
        dht: false,
    };
    let torrent = Torrent {
        hash: hash.clone(),
        file: None,
        trackers: vec![format!("http://{tracker}/announce")],
    };
    let opened = tokio::time::timeout(Duration::from_secs(30), engine.open(&torrent, &options))
        .await
        .expect("in time")
        .expect("opened");
    assert_eq!(opened.name, "A Film (2010) 1080p.mkv");
    assert_eq!(opened.bytes, FILM as u64);

    // The end first, as players do to find the index of a film.
    let tail = FILM - 100_000..FILM;
    let (status, body) = fetch(&opened.url, Some((tail.start, tail.end))).await;
    assert_eq!(status, "HTTP/1.1 206 Partial Content");
    assert!(body == film[tail], "the end of the film differs");
    let (status, body) = fetch(&opened.url, None).await;
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(body == film, "the film differs");
    let stats = engine.stats(&hash).expect("stats");
    assert!(stats.complete, "{stats:?}");
    // Nobody asked for the other file. Only the piece the two share may be there.
    let sample = std::fs::read(cache.join(&hash).join("Z sample.mkv")).unwrap_or_default();
    assert!(
        !sample.ends_with(&noise(900_000)[800_000..]),
        "the sample came along"
    );

    // Opening it again picks the same torrent up at once.
    let again = engine.open(&torrent, &options).await.expect("again");
    assert_eq!(again, opened);

    // Kept while there is room, and gone when there is none.
    engine.close(&hash, u64::MAX).await;
    assert!(engine.stats(&hash).is_none());
    assert!(cache.join(&hash).join(&opened.name).exists());
    // Nobody has to be there for a film that was watched before.
    seeder.stop().await;
    let reopen = tokio::time::timeout(Duration::from_secs(5), engine.open(&torrent, &options));
    let kept = reopen.await.expect("at once").expect("kept");
    let (_, body) = fetch(&kept.url, None).await;
    assert!(body == film, "the kept film differs");
    engine.close(&hash, 0).await;
    assert!(!cache.join(&hash).exists());

    let _ = std::fs::remove_dir_all(shared);
    let _ = std::fs::remove_dir_all(cache);
}

/// The piece with the beginning of the film takes these three more than ten seconds. A player gets
/// what is there of it before that, and the end of the film at the same time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starts_long_before_a_large_piece_is_complete() {
    const PIECE: usize = 2 * 1024 * 1024;
    const LIMIT: u32 = 64 * 1024;
    let shared = folder("slow-shared");
    let cache = folder("slow-cache");
    let film = noise(2 * PIECE);
    std::fs::write(shared.join("A Film (2010) 1080p.mkv"), &film).expect("film");
    let mut seeders = Vec::new();
    for _ in 0..3 {
        seeders.push(seed(&shared, PIECE as u32, Some(LIMIT)).await);
    }
    let tracker = tracker(seeders.iter().map(|(_, _, port)| *port).collect()).await;

    let engine = Engine::new(cache.clone());
    let options = Options {
        upload_limit: None,
        dht: false,
    };
    let torrent = Torrent {
        hash: seeders[0].1.clone(),
        file: None,
        trackers: vec![format!("http://{tracker}/announce")],
    };
    let start = std::time::Instant::now();
    let opened = engine.open(&torrent, &options).await.expect("opened");
    let tail = film.len() - 30_000..film.len();
    let (beginning, end) = tokio::join!(
        fetch(&opened.url, Some((0, 200_000))),
        fetch(&opened.url, Some((tail.start, tail.end)))
    );
    let took = start.elapsed();
    assert!(beginning.1 == film[..200_000], "the beginning differs");
    assert!(end.1 == film[tail], "the end differs");
    assert!(took < Duration::from_secs(8), "took {took:?}");
    let stats = engine.stats(&torrent.hash).expect("stats");
    assert!(!stats.complete);

    // What has arrived of the pieces is still there the next time, without anyone to ask.
    engine.close(&torrent.hash, u64::MAX).await;
    for (seeder, ..) in &seeders {
        seeder.stop().await;
    }
    let opened = engine.open(&torrent, &options).await.expect("again");
    let again = fetch(&opened.url, Some((0, 200_000)));
    let (_, again) = tokio::time::timeout(Duration::from_secs(5), again)
        .await
        .expect("at once");
    assert!(again == film[..200_000], "the beginning differs now");
    engine.close(&torrent.hash, 0).await;

    let _ = std::fs::remove_dir_all(shared);
    let _ = std::fs::remove_dir_all(cache);
}
