//! Plays torrents while they download.
//!
//! The engine starts with the first torrent and not before, so watching from direct links
//! costs nothing. A torrent only runs while it is being watched.

mod cache;
mod server;

use std::{
    io::SeekFrom,
    net::{Ipv6Addr, SocketAddr, UdpSocket},
    num::NonZeroU32,
    ops::Range,
    path::{Path, PathBuf},
    str::FromStr as _,
    sync::{Arc, PoisonError},
    time::Duration,
};

use anyhow::{Context as _, Result};
use librqbit::{
    AddTorrent, AddTorrentOptions, ConnectionOptions, DhtSessionConfig, ManagedTorrent,
    PeerConnectionOptions, Session, SessionOptions,
    api::TorrentIdOrHash,
    dht::{DhtPersistenceConfig, Id20},
    torrent_from_bytes,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::{
    io::{AsyncReadExt as _, AsyncSeekExt as _},
    sync::OnceCell,
    task::AbortHandle,
    time::timeout,
};

use crate::addon::{Torrent, client::Problem};
use cache::Known;
use server::{Files, Server};

/// How long to look for someone who has the torrent's description.
const PATIENCE: Duration = Duration::from_secs(75);
/// Most addresses belong to computers that are off or cannot be reached. This is long enough for
/// everyone else, also when a packet gets lost on the way.
const CONNECTING: Duration = Duration::from_secs(5);

/// What every player reads first: the beginning, and the end, where many files keep their index.
const BEGINNING: u64 = 2 * 1024 * 1024;
const END: u64 = 512 * 1024;
/// How many of those who shared a torrent are remembered for the next time.
const FRIENDS: usize = 40;

/// Well-known open trackers. Add-ons name others as well, or none.
const TRACKERS: [&str; 5] = [
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://open.demonii.com:1337/announce",
];

const VIDEO: [&str; 10] = [
    "mkv", "mp4", "m4v", "avi", "webm", "mov", "ts", "m2ts", "wmv", "mpg",
];

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Bytes per second for all torrents together, or no limit.
    pub upload_limit: Option<NonZeroU32>,
    /// Whether to look for peers in more places than the add-on named: without a tracker, and at
    /// well-known ones. Off in tests.
    pub dht: bool,
}

pub struct Engine {
    folder: PathBuf,
    running: OnceCell<Running>,
    /// Opening and closing take turns, so a torrent is never opened while it goes away.
    turn: tokio::sync::Mutex<()>,
    /// The torrent on the screen. It may have been closed and opened again in a hurry.
    wanted: std::sync::Mutex<Option<String>>,
    /// Gets what the player is going to read first of which torrent.
    scout: std::sync::Mutex<Option<(String, AbortHandle)>>,
}

struct Running {
    session: Arc<Session>,
    server: Server,
}

/// A torrent file that is ready to be played.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub url: String,
    pub name: String,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub peers: usize,
    /// Bytes per second.
    pub speed: f64,
    /// Whether everything is on disk already.
    pub complete: bool,
}

impl Engine {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            running: OnceCell::new(),
            turn: tokio::sync::Mutex::default(),
            wanted: std::sync::Mutex::default(),
            scout: std::sync::Mutex::default(),
        }
    }

    /// Says which torrent is about to be watched, if any. [`Self::close`] leaves it alone.
    pub fn want(&self, hash: Option<&str>) {
        *self.wanted.lock().unwrap_or_else(PoisonError::into_inner) = hash.map(str::to_owned);
    }

    fn is_wanted(&self, hash: &str) -> bool {
        let wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.as_deref() == Some(hash)
    }

    async fn running(&self, options: &Options) -> Result<&Running> {
        self.running
            .get_or_try_init(|| async {
                std::fs::create_dir_all(&self.folder)
                    .with_context(|| format!("cannot create {}", self.folder.display()))?;
                let session = match self.session(options, true).await {
                    Ok(session) => session,
                    // Another program may have taken the port from last time.
                    Err(err) => {
                        tracing::warn!("starting the torrent engine from scratch: {err:#}");
                        let session = self.session(options, false).await;
                        session.context("the torrent engine did not start")?
                    }
                };
                let server = Server::start(Arc::new(Shelf(session.clone()))).await?;
                Ok(Running { session, server })
            })
            .await
    }

    /// Starts the engine, with the people it knew last time if it `remembers` them.
    async fn session(&self, options: &Options, remembers: bool) -> Result<Arc<Session>> {
        Session::new_with_opts(
            self.folder.clone(),
            SessionOptions {
                dht: options.dht.then(|| DhtSessionConfig {
                    persistence: remembers.then(|| DhtPersistenceConfig {
                        dump_interval: None,
                        config_filename: Some(self.folder.join("dht.json")),
                    }),
                    ..DhtSessionConfig::default()
                }),
                connect: Some(ConnectionOptions {
                    peer_opts: Some(PeerConnectionOptions {
                        connect_timeout: Some(CONNECTING),
                        ..PeerConnectionOptions::default()
                    }),
                    ..ConnectionOptions::default()
                }),
                // Nothing here accepts connections, so there is no use in
                // announcing it, and firewalls would ask about it.
                disable_local_service_discovery: true,
                // Some systems have IPv6 switched off, and the engine insists on it.
                ipv4_only: UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)).is_err(),
                // Every open stream takes one of these, and seeking opens several.
                runtime_worker_threads: Some(16),
                ..SessionOptions::default()
            },
        )
        .await
    }

    /// Starts a torrent and waits until its file can be read from the returned address.
    pub async fn open(&self, torrent: &Torrent, options: &Options) -> Result<Opened, Problem> {
        let failed = |err: anyhow::Error| {
            tracing::warn!("{err:#}");
            Problem("The torrent could not be opened".to_owned())
        };
        let _turn = self.turn.lock().await;
        let running = self.running(options).await.map_err(failed)?;
        let limits = &running.session.ratelimits;
        limits.set_upload_bps(options.upload_limit);
        let handle = match find(&running.session, &torrent.hash) {
            Some(handle) => {
                if handle.is_paused() {
                    running.session.unpause(&handle).await.map_err(failed)?;
                }
                handle
            }
            None => self.add(&running.session, torrent, options).await?,
        };
        handle.wait_until_initialized().await.map_err(failed)?;

        let index = choose(&files(&handle).map_err(failed)?, torrent.file).ok_or_else(no_video)?;
        if handle.only_files() != Some(vec![index]) {
            running
                .session
                .update_only_files(&handle, &[index].into())
                .await
                .map_err(failed)?;
        }
        let (path, bytes) = files(&handle)
            .map_err(failed)?
            .into_iter()
            .nth(index)
            .ok_or_else(no_video)?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !handle.stats().finished {
            self.scout(&torrent.hash, handle, index, bytes);
        }
        Ok(Opened {
            url: running.server.url(&torrent.hash, index, &name),
            name,
            bytes,
        })
    }

    /// Fetches the beginning and the end of a file at the same time. A player asks for one after
    /// the other, and would wait for an answer from far away each time.
    fn scout(&self, hash: &str, torrent: Arc<ManagedTorrent>, file: usize, bytes: u64) {
        let work = async move {
            let parts = [0..BEGINNING.min(bytes), bytes.saturating_sub(END)..bytes];
            let [beginning, end] = parts.map(|part| fetch(torrent.clone(), file, part));
            let (beginning, end) = tokio::join!(beginning, end);
            if let Err(err) = beginning.and(end) {
                tracing::debug!("cannot read ahead: {err:#}");
            }
        };
        let task = tokio::spawn(work).abort_handle();
        self.call_back(None);
        *self.scout.lock().unwrap_or_else(PoisonError::into_inner) = Some((hash.to_owned(), task));
    }

    /// Stops reading ahead, in this torrent or in any.
    fn call_back(&self, hash: Option<&str>) {
        let mut scout = self.scout.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, task)) = scout.take_if(|(of, _)| hash.is_none_or(|hash| hash == of)) {
            task.abort();
        }
    }

    /// Finds out what is in the torrent, then starts the one file that matters.
    async fn add(
        &self,
        session: &Arc<Session>,
        torrent: &Torrent,
        options: &Options,
    ) -> Result<Arc<ManagedTorrent>, Problem> {
        let broken = || Problem("The torrent could not be opened".to_owned());
        let failed = |err: anyhow::Error| {
            tracing::warn!("{err:#}");
            broken()
        };
        let mut trackers = torrent.trackers.clone();
        if options.dht || trackers.is_empty() {
            trackers.extend(TRACKERS.map(str::to_owned));
        }

        let folder = self.folder.join(&torrent.hash);
        let Known { progress, peers } = cache::recall(&folder);
        let description =
            cache::description(&folder).filter(|bytes| is_about(bytes, &torrent.hash));
        // Without it, those who share the torrent are asked what is in it.
        let what = match description {
            Some(bytes) => AddTorrent::from_bytes(bytes),
            None => AddTorrent::from_url(magnet(&torrent.hash, &trackers)),
        };
        let wanted = torrent.file;
        let start = session.add_torrent(
            what,
            Some(AddTorrentOptions {
                choose_files: Some(Arc::new(move |info| {
                    let files: Vec<(PathBuf, u64)> = info
                        .iter_file_details()
                        .map(|file| (file.filename.to_pathbuf(), file.len))
                        .collect();
                    Ok(vec![choose(&files, wanted).ok_or_else(no_video)?])
                })),
                output_folder: Some(folder.to_string_lossy().into_owned()),
                // Carries on with what an earlier evening left behind.
                overwrite: true,
                progress,
                initial_peers: Some(peers),
                trackers: Some(trackers),
                ..AddTorrentOptions::default()
            }),
        );
        let torrent = match timeout(PATIENCE, start).await {
            Ok(Ok(added)) => added.into_handle().ok_or_else(broken)?,
            Ok(Err(err)) => return Err(err.downcast().unwrap_or_else(failed)),
            Err(_) => {
                let text = "Nobody who shares this answered. Try one with more seeds.";
                return Err(Problem(text.to_owned()));
            }
        };
        cache::touch(&folder);
        if let Ok(bytes) = torrent.with_metadata(|metadata| metadata.torrent_bytes.clone()) {
            cache::keep_description(&folder, &bytes);
        }
        Ok(torrent)
    }

    pub fn stats(&self, hash: &str) -> Option<Stats> {
        let handle = find(&self.running.get()?.session, hash)?;
        let stats = handle.stats();
        Some(Stats {
            peers: stats
                .live
                .as_ref()
                .map_or(0, |live| live.snapshot.peer_stats.live as usize),
            speed: stats
                .live
                .as_ref()
                .map_or(0.0, |live| live.download_speed.mbps * 1024.0 * 1024.0),
            complete: stats.finished,
        })
    }

    /// Stops a torrent and makes room, keeping at most `keep` bytes for later.
    pub async fn close(&self, hash: &str, keep: u64) {
        let _turn = self.turn.lock().await;
        let Some(running) = self.running.get().filter(|_| !self.is_wanted(hash)) else {
            return;
        };
        self.call_back(Some(hash));
        if keep > 0
            && let Some(torrent) = find(&running.session, hash)
        {
            let peers = friends(&torrent);
            // Nothing arrives after that, so nothing is left out.
            if let Err(err) = running.session.pause(&torrent).await {
                tracing::debug!("pausing a torrent: {err:#}");
            }
            let progress = torrent.progress();
            cache::note(&self.folder.join(hash), &Known { progress, peers });
        }
        if let Ok(id) = Id20::from_str(hash)
            && let Err(err) = running
                .session
                .delete(TorrentIdOrHash::Hash(id), keep == 0)
                .await
        {
            tracing::debug!("closing a torrent: {err:#}");
        }
        self.tidy(keep).await;
    }

    /// Removes the oldest downloads until the rest fits.
    pub async fn tidy(&self, keep: u64) {
        let folder = self.folder.clone();
        let busy: Vec<String> = self.running.get().map_or_else(Vec::new, |running| {
            running.session.with_torrents(|torrents| {
                torrents
                    .map(|(_, torrent)| torrent.info_hash().as_string())
                    .collect()
            })
        });
        let _ = tokio::task::spawn_blocking(move || cache::trim(&folder, keep, &busy)).await;
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// How many bytes all downloads take up.
    pub async fn used(&self) -> u64 {
        let folder = self.folder.clone();
        tokio::task::spawn_blocking(move || cache::size(&folder))
            .await
            .unwrap_or_default()
    }
}

/// Whether a description really is that of this torrent.
fn is_about(description: &[u8], hash: &str) -> bool {
    torrent_from_bytes(description).is_ok_and(|torrent| torrent.info_hash.as_string() == hash)
}

fn no_video() -> Problem {
    Problem("There is no video in this torrent".to_owned())
}

/// Has a part of a file downloaded before anything else.
async fn fetch(torrent: Arc<ManagedTorrent>, file: usize, part: Range<u64>) -> Result<()> {
    let mut stream = torrent.stream(file).await?;
    stream.seek(SeekFrom::Start(part.start)).await?;
    let mut part = stream.take(part.end - part.start);
    tokio::io::copy(&mut part, &mut tokio::io::sink()).await?;
    Ok(())
}

/// Those who sent the most, who are likely to be there again next time.
fn friends(torrent: &ManagedTorrent) -> Vec<SocketAddr> {
    let Some(live) = torrent.live() else {
        return Vec::new();
    };
    let mut peers: Vec<(u64, SocketAddr)> = live
        .per_peer_stats_snapshot(Default::default())
        .peers
        .iter()
        .filter(|(_, peer)| peer.counters.fetched_bytes > 0)
        .filter_map(|(address, peer)| Some((peer.counters.fetched_bytes, address.parse().ok()?)))
        .collect();
    peers.sort_unstable_by(|a, b| b.cmp(a));
    peers.truncate(FRIENDS);
    peers.into_iter().map(|(_, address)| address).collect()
}

/// Gives the server access to the running torrents.
struct Shelf(Arc<Session>);

impl Files for Shelf {
    type File = Box<dyn ReadSeek>;

    async fn open(&self, hash: &str, index: usize) -> Option<(Self::File, u64)> {
        let stream = find(&self.0, hash)?
            .stream(index)
            .await
            .inspect_err(|err| tracing::debug!("cannot read from the torrent: {err:#}"))
            .ok()?;
        let length = stream.len();
        Some((Box::new(stream), length))
    }
}

/// librqbit does not export the type of its streams.
trait ReadSeek: tokio::io::AsyncRead + tokio::io::AsyncSeek + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncSeek + Unpin + Send> ReadSeek for T {}

fn find(session: &Arc<Session>, hash: &str) -> Option<Arc<ManagedTorrent>> {
    session.get(TorrentIdOrHash::Hash(Id20::from_str(hash).ok()?))
}

fn files(torrent: &ManagedTorrent) -> Result<Vec<(PathBuf, u64)>> {
    torrent.with_metadata(|metadata| {
        metadata
            .file_infos
            .iter()
            .map(|file| (file.relative_filename.clone(), file.len))
            .collect()
    })
}

/// The file to play: the one the add-on named, or else the largest video.
fn choose(files: &[(PathBuf, u64)], wanted: Option<usize>) -> Option<usize> {
    let is_video = |path: &Path| {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| VIDEO.contains(&extension.to_ascii_lowercase().as_str()))
    };
    if let Some(index) = wanted
        && let Some((path, _)) = files.get(index)
        && is_video(path)
    {
        return Some(index);
    }
    files
        .iter()
        .enumerate()
        .filter(|(_, (path, _))| is_video(path))
        .max_by_key(|(_, (_, bytes))| *bytes)
        .map(|(index, _)| index)
}

fn magnet(hash: &str, trackers: &[String]) -> String {
    let mut magnet = format!("magnet:?xt=urn:btih:{hash}");
    for tracker in trackers {
        magnet.push_str("&tr=");
        magnet.extend(utf8_percent_encode(tracker, NON_ALPHANUMERIC));
    }
    magnet
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(files: &[(&str, u64)]) -> Vec<(PathBuf, u64)> {
        files
            .iter()
            .map(|(path, bytes)| (path.into(), *bytes))
            .collect()
    }

    #[test]
    fn plays_the_named_file_or_the_largest_video() {
        let files = listing(&[
            ("Show/sample.mkv", 10),
            ("Show/S01E01.mkv", 700),
            ("Show/S01E02.MKV", 800),
            ("Show/cover.jpg", 9000),
        ]);
        assert_eq!(choose(&files, Some(1)), Some(1));
        assert_eq!(choose(&files, None), Some(2));
        // Some add-ons count files differently. A picture is never what they meant.
        assert_eq!(choose(&files, Some(3)), Some(2));
        assert_eq!(choose(&files, Some(99)), Some(2));
        assert_eq!(choose(&listing(&[("notes.txt", 1)]), Some(0)), None);
    }

    #[test]
    fn trackers_travel_in_the_magnet() {
        let link = magnet(
            &"a".repeat(40),
            &["udp://t.example:80/announce?x=1&y".into()],
        );
        assert_eq!(
            link,
            format!(
                "magnet:?xt=urn:btih:{}&tr=udp%3A%2F%2Ft%2Eexample%3A80%2Fannounce%3Fx%3D1%26y",
                "a".repeat(40)
            )
        );
    }
}
