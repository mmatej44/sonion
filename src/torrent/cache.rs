//! Keeps the folder of downloaded torrents from growing without end.

use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// Its date says when a torrent was last watched.
const MARKER: &str = ".watched";
/// What is in the torrent, as its creator described it.
const DESCRIPTION: &str = ".torrent";
/// How much of it is there. Only the torrent engine reads that.
const PROGRESS: &str = ".progress";
/// Who shared it the last time, one address on each line.
const PEERS: &str = ".peers";

/// What is known about a torrent from last time, so that it goes on at once.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub progress: Option<Vec<u8>>,
    pub peers: Vec<SocketAddr>,
}

/// The description of a torrent that was opened before.
pub fn description(folder: &Path) -> Option<Vec<u8>> {
    fs::read(folder.join(DESCRIPTION)).ok()
}

pub fn keep_description(folder: &Path, bytes: &[u8]) {
    write(&folder.join(DESCRIPTION), bytes);
}

/// Notes what is there when a torrent is closed.
pub fn note(folder: &Path, known: &Known) {
    if let Some(progress) = &known.progress {
        write(&folder.join(PROGRESS), progress);
    }
    // Those from the time before are better than none.
    if !known.peers.is_empty() {
        let peers: String = known.peers.iter().map(|peer| format!("{peer}\n")).collect();
        write(&folder.join(PEERS), peers.as_bytes());
    }
}

/// Reads what [`note`] wrote. The progress is only good once: it is out of date as soon as more
/// arrives, and after a crash all of the file has to be looked at.
pub fn recall(folder: &Path) -> Known {
    let path = folder.join(PROGRESS);
    let progress = fs::read(&path)
        .ok()
        .filter(|_| fs::remove_file(&path).is_ok());
    let peers = fs::read_to_string(folder.join(PEERS)).unwrap_or_default();
    Known {
        progress,
        peers: peers.lines().filter_map(|line| line.parse().ok()).collect(),
    }
}

/// Without it everything still works, only slower.
fn write(path: &Path, bytes: &[u8]) {
    if let Err(err) = fs::write(path, bytes) {
        tracing::debug!("cannot write {}: {err}", path.display());
    }
}

/// Notes that a torrent is being watched now.
pub fn touch(folder: &Path) {
    let result = fs::create_dir_all(folder).and_then(|()| fs::write(folder.join(MARKER), ""));
    if let Err(err) = result {
        tracing::warn!("cannot write to {}: {err}", folder.display());
    }
}

/// Deletes the torrents watched longest ago until the others take up at most `keep` bytes.
///
/// Only folders named like a torrent are looked at, so nothing else can be lost if the
/// cache folder is shared with other files. Torrents in `busy` always stay.
pub fn trim(folder: &Path, keep: u64, busy: &[String]) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut torrents: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.len() == 40
                && name.bytes().all(|b| b.is_ascii_hexdigit())
                && !busy.iter().any(|hash| *hash == *name)
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
        })
        .map(|entry| {
            let path = entry.path();
            let watched = fs::metadata(path.join(MARKER))
                .and_then(|marker| marker.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (watched, size(&path), path)
        })
        .collect();
    torrents.sort();

    let mut total: u64 = torrents.iter().map(|(_, bytes, _)| bytes).sum();
    for (_, bytes, path) in torrents {
        // Empty folders take no room, but with nothing to keep they go as well.
        if keep > 0 && total <= keep {
            break;
        }
        match fs::remove_dir_all(&path) {
            Ok(()) => total -= bytes,
            Err(err) => tracing::warn!("cannot remove {}: {err}", path.display()),
        }
    }
}

/// What a folder really takes up. Unfinished downloads are mostly holes.
pub fn size(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| Some((entry.path(), fs::symlink_metadata(entry.path()).ok()?)))
        .map(|(path, metadata)| {
            if metadata.is_dir() {
                size(&path)
            } else {
                on_disk(&metadata)
            }
        })
        .sum()
}

#[cfg(unix)]
fn on_disk(metadata: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    metadata.blocks() * 512
}

#[cfg(not(unix))]
fn on_disk(metadata: &fs::Metadata) -> u64 {
    metadata.len()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_progress_is_only_good_once() {
        let folder = std::env::temp_dir().join(format!("sonion-known-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        assert_eq!(recall(&folder), Known::default());
        assert_eq!(description(&folder), None);
        touch(&folder);
        keep_description(&folder, b"d4:infoe");
        let known = Known {
            progress: Some(vec![0xf0, 0x80]),
            peers: vec![
                "192.0.2.7:6881".parse().expect("address"),
                "[2001:db8::1]:51413".parse().expect("address"),
            ],
        };
        note(&folder, &known);
        assert_eq!(description(&folder).as_deref(), Some(&b"d4:infoe"[..]));
        assert_eq!(recall(&folder), known);
        let later = recall(&folder);
        assert_eq!((later.progress, later.peers), (None, known.peers));
        fs::remove_dir_all(&folder).expect("clean up");
    }

    #[test]
    fn the_oldest_goes_first_and_strangers_stay() {
        let folder = std::env::temp_dir().join(format!("sonion-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let make = |letter: &str, age: u64| {
            let path = folder.join(letter.repeat(40));
            touch(&path);
            fs::write(path.join("film.mkv"), vec![1; 1_000_000]).expect("file");
            let marker = fs::File::options()
                .write(true)
                .open(path.join(MARKER))
                .expect("marker");
            marker
                .set_modified(SystemTime::now() - Duration::from_secs(age))
                .expect("date");
            path
        };
        let (old, recent, busy) = (make("a", 300), make("b", 100), make("c", 900));
        let stranger = folder.join("holiday pictures");
        fs::create_dir_all(&stranger).expect("folder");

        let in_use = ["c".repeat(40)];
        trim(&folder, 10_000_000, &in_use);
        assert!(old.exists() && recent.exists());
        trim(&folder, 1_500_000, &in_use);
        assert!(!old.exists() && recent.exists() && busy.exists());
        trim(&folder, 0, &in_use);
        assert!(!recent.exists() && busy.exists() && stranger.exists());
        fs::remove_dir_all(&folder).expect("clean up");
    }
}
