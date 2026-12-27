//! One window is enough. A second start hands its link to the first one and ends.
//!
//! The first start keeps a lock, which the system lets go of even after a crash, and listens on
//! this computer only. Its port and a secret are in a file that only the same user can read.

use std::{
    fs::{self, File, TryLockError},
    io::{Read as _, Write as _},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};

/// What a later start says instead of a link when the window should close.
pub const QUIT: &str = "--quit";
/// Links are much shorter, even those with a whole configuration in them.
const LONGEST: u64 = 16 * 1024;
const PATIENCE: Duration = Duration::from_secs(2);
/// A film has to stop and its place to be saved.
const FAREWELL: Duration = Duration::from_secs(15);

pub enum Start {
    First(Door),
    /// Another window is open, and knows what this start was about.
    Second,
}

/// Where later starts report.
pub struct Door {
    listener: TcpListener,
    secret: String,
    _lock: File,
}

#[derive(Serialize, Deserialize)]
struct Address {
    port: u16,
    secret: String,
}

/// Finds out whether a window is open already. If so, `link` goes there.
pub fn start(folder: &Path, link: Option<&str>) -> Result<Start> {
    fs::create_dir_all(folder).with_context(|| format!("cannot create {}", folder.display()))?;
    let lock = lock(folder)?;
    if matches!(lock.try_lock(), Err(TryLockError::WouldBlock)) {
        match knock(folder, link.unwrap_or_default()) {
            Ok(()) => return Ok(Start::Second),
            // It may hang, or be on another computer with the same home folder.
            Err(err) => tracing::warn!("the other window does not answer: {err:#}"),
        }
    }
    Door::open(folder, lock).map(Start::First)
}

/// Closes the window that is open, if there is one, and waits until it is gone.
pub fn quit(folder: &Path) -> Result<()> {
    if !folder.exists() {
        return Ok(());
    }
    let lock = lock(folder)?;
    let is_open = || matches!(lock.try_lock(), Err(TryLockError::WouldBlock));
    if !is_open() {
        return Ok(());
    }
    knock(folder, QUIT)?;
    let since = Instant::now();
    while is_open() {
        ensure!(since.elapsed() < FAREWELL, "the window stays open");
        thread::sleep(PATIENCE / 20);
    }
    Ok(())
}

fn lock(folder: &Path) -> Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join("lock"))
        .context("cannot write to the settings")
}

fn knock(folder: &Path, link: &str) -> Result<()> {
    // The other one may have started only a moment ago.
    let mut tries = 0;
    let address: Address = loop {
        match fs::read(folder.join("door.json")) {
            Ok(text) => break serde_json::from_slice(&text)?,
            Err(_) if tries < 10 => tries += 1,
            Err(err) => return Err(err.into()),
        }
        thread::sleep(PATIENCE / 10);
    };
    let there = SocketAddr::from((Ipv4Addr::LOCALHOST, address.port));
    let mut stream = TcpStream::connect_timeout(&there, PATIENCE)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.write_all(format!("{}\n{link}\n", address.secret).as_bytes())?;
    let mut answer = [0; 2];
    stream.read_exact(&mut answer)?;
    ensure!(&answer == b"ok", "something else answers there");
    Ok(())
}

impl Door {
    fn open(folder: &Path, lock: File) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut secret = [0; 16];
        getrandom::fill(&mut secret)?;
        let address = Address {
            port: listener.local_addr()?.port(),
            secret: secret.iter().map(|byte| format!("{byte:02x}")).collect(),
        };
        let path = folder.join("door.json");
        let _ = fs::remove_file(&path);
        let mut options = File::options();
        options.create_new(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&path)
            .and_then(|mut file| file.write_all(&serde_json::to_vec(&address)?))
            .with_context(|| format!("cannot write {}", path.display()))?;
        Ok(Self {
            listener,
            secret: address.secret,
            _lock: lock,
        })
    }

    /// Passes on the link of every later start, or [`QUIT`]. It is empty if there was none.
    pub fn listen(self, ctx: egui::Context) -> Receiver<String> {
        let (sender, receiver) = channel();
        let run = move || {
            for stream in self.listener.incoming().flatten() {
                match self.answer(stream, &sender) {
                    Ok(()) => ctx.request_repaint(),
                    Err(err) => tracing::debug!("a visitor was turned away: {err:#}"),
                }
            }
        };
        if let Err(err) = thread::Builder::new().name("door".into()).spawn(run) {
            tracing::warn!("later starts will not get here: {err}");
        }
        receiver
    }

    fn answer(&self, mut stream: TcpStream, sender: &Sender<String>) -> Result<()> {
        stream.set_read_timeout(Some(PATIENCE))?;
        let mut said = Vec::new();
        let mut part = [0; 1024];
        while said.iter().filter(|&&byte| byte == b'\n').count() < 2 {
            let count = stream.read(&mut part)?;
            if count == 0 || said.len() as u64 > LONGEST {
                bail!("not one of us");
            }
            said.extend_from_slice(&part[..count]);
        }
        let said = String::from_utf8(said)?;
        let mut lines = said.lines();
        ensure!(lines.next() == Some(&*self.secret), "wrong secret");
        sender.send(lines.next().unwrap_or_default().trim().to_owned())?;
        stream.write_all(b"ok")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_hands_over_its_link() {
        let folder = std::env::temp_dir().join(format!("sonion-door-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let Ok(Start::First(door)) = start(&folder, None) else {
            panic!("nobody else is there");
        };
        let port = door.listener.local_addr().expect("address").port();
        let links = door.listen(egui::Context::default());

        let link = "stremio://torrentio.strem.fun/qualityfilter=480p/manifest.json";
        assert!(matches!(start(&folder, Some(link)), Ok(Start::Second)));
        assert_eq!(links.recv_timeout(PATIENCE).as_deref(), Ok(link));
        assert!(matches!(start(&folder, None), Ok(Start::Second)));
        assert_eq!(links.recv_timeout(PATIENCE).as_deref(), Ok(""));

        // A web page could talk to the port, but does not know the secret.
        let mut stranger = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connects");
        stranger
            .write_all(b"POST / HTTP/1.1\nstremio://evil.example/manifest.json\n\n")
            .expect("sends");
        let mut answer = Vec::new();
        let _ = stranger.read_to_end(&mut answer);
        assert!(answer.is_empty());
        assert!(links.try_recv().is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let file = fs::metadata(folder.join("door.json")).expect("is there");
            assert_eq!(
                file.permissions().mode() & 0o077,
                0,
                "others can read the secret"
            );
        }
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_setup_can_close_the_window() {
        let folder = std::env::temp_dir().join(format!("sonion-quit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        assert!(quit(&folder).is_ok(), "nothing has ever been open");
        assert!(!folder.exists(), "asking leaves no traces");

        let Ok(Start::First(door)) = start(&folder, None) else {
            panic!("nobody else is there");
        };
        // The lock goes with the door, here before anyone has answered.
        let window = thread::spawn(move || {
            let (stream, _) = door.listener.accept().expect("someone knocks");
            let (sender, said) = channel();
            door.answer(stream, &sender).expect("knows the secret");
            thread::sleep(PATIENCE / 10);
            said.recv().expect("said something")
        });
        assert!(quit(&folder).is_ok());
        assert_eq!(window.join().expect("closes"), QUIT);
        assert!(quit(&folder).is_ok(), "it is closed already");
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_crash_leaves_nothing_behind_that_matters() {
        let folder = std::env::temp_dir().join(format!("sonion-crash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        drop(start(&folder, None).expect("starts"));
        // The files are still there, but nobody holds the lock.
        assert!(folder.join("door.json").exists());
        assert!(matches!(start(&folder, None), Ok(Start::First(_))));
        let _ = fs::remove_dir_all(&folder);
    }
}
