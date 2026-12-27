//! Video players the user already has.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

/// A player found on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct External {
    pub name: &'static str,
    program: PathBuf,
    dialect: Dialect,
}

/// Which options a player understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dialect {
    Mpv,
    Iina,
    Vlc,
    /// MPC-HC and MPC-BE.
    MediaPlayerClassic,
}

/// What to play.
#[derive(Clone, Debug, Default)]
pub struct Order<'a> {
    pub url: &'a str,
    pub title: &'a str,
    /// In seconds.
    pub start: f64,
    pub headers: &'a [(String, String)],
}

impl External {
    /// Starts the player with the video.
    pub fn open(&self, order: &Order<'_>) -> std::io::Result<Child> {
        let mut command = Command::new(&self.program);
        command
            .args(self.arguments(order))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.spawn()
    }

    fn arguments(&self, order: &Order<'_>) -> Vec<String> {
        let start = order.start.max(0.0).floor();
        let mut arguments = Vec::new();
        match self.dialect {
            Dialect::Mpv => {
                arguments.push(format!("--force-media-title={}", order.title));
                if start > 0.0 {
                    arguments.push(format!("--start={start}"));
                }
                for (name, value) in order.headers {
                    arguments.push(format!("--http-header-fields-append={name}: {value}"));
                }
                arguments.push("--".to_owned());
                arguments.push(order.url.to_owned());
            }
            Dialect::Iina => {
                arguments.push("--keep-running".to_owned());
                arguments.push(format!("--mpv-force-media-title={}", order.title));
                if start > 0.0 {
                    arguments.push(format!("--mpv-start={start}"));
                }
                for (name, value) in order.headers {
                    arguments.push(format!("--mpv-http-header-fields-append={name}: {value}"));
                }
                arguments.push(order.url.to_owned());
            }
            Dialect::Vlc => {
                arguments.push("--play-and-exit".to_owned());
                arguments.push(order.url.to_owned());
                // Options with a colon belong to the video in front of them.
                arguments.push(format!(":meta-title={}", order.title));
                if start > 0.0 {
                    arguments.push(format!(":start-time={start}"));
                }
                for (name, value) in order.headers {
                    if name.eq_ignore_ascii_case("referer") {
                        arguments.push(format!(":http-referrer={value}"));
                    } else if name.eq_ignore_ascii_case("user-agent") {
                        arguments.push(format!(":http-user-agent={value}"));
                    }
                }
            }
            Dialect::MediaPlayerClassic => {
                arguments.push(order.url.to_owned());
                arguments.push("/play".to_owned());
                arguments.push("/close".to_owned());
                if start > 0.0 {
                    arguments.push("/start".to_owned());
                    arguments.push(format!("{}", start * 1000.0));
                }
            }
        }
        arguments
    }
}

/// Every known player that is installed.
pub fn installed() -> Vec<External> {
    let candidates: &[(&'static str, Dialect, &[&str])] = if cfg!(target_os = "windows") {
        &[
            ("VLC", Dialect::Vlc, &["VideoLAN/VLC/vlc.exe", "vlc.exe"]),
            ("mpv", Dialect::Mpv, &["mpv/mpv.exe", "mpv.exe"]),
            (
                "MPC-HC",
                Dialect::MediaPlayerClassic,
                &[
                    "MPC-HC/mpc-hc64.exe",
                    "K-Lite Codec Pack/MPC-HC64/mpc-hc64.exe",
                ],
            ),
            (
                "MPC-BE",
                Dialect::MediaPlayerClassic,
                &["MPC-BE/mpc-be64.exe", "MPC-BE x64/mpc-be64.exe"],
            ),
        ]
    } else if cfg!(target_os = "macos") {
        &[
            ("IINA", Dialect::Iina, &["IINA.app/Contents/MacOS/iina-cli"]),
            ("VLC", Dialect::Vlc, &["VLC.app/Contents/MacOS/VLC"]),
            ("mpv", Dialect::Mpv, &["mpv.app/Contents/MacOS/mpv", "mpv"]),
        ]
    } else {
        &[
            ("mpv", Dialect::Mpv, &["mpv", "io.mpv.Mpv"]),
            ("VLC", Dialect::Vlc, &["vlc", "org.videolan.VLC"]),
        ]
    };
    let folders = folders();
    candidates
        .iter()
        .filter_map(|(name, dialect, paths)| {
            let program = paths
                .iter()
                .flat_map(|path| folders.iter().map(move |folder| folder.join(path)))
                .find(|path| is_program(path))?;
            Some(External {
                name,
                program,
                dialect: *dialect,
            })
        })
        .collect()
}

/// Where programs live: the search path, and the usual places next to it.
fn folders() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "windows") {
        for name in [
            "ProgramFiles",
            "ProgramW6432",
            "ProgramFiles(x86)",
            "LOCALAPPDATA",
        ] {
            folders.extend(std::env::var_os(name).map(PathBuf::from));
        }
    } else if cfg!(target_os = "macos") {
        // Apps started from the Finder get a very short search path.
        folders.extend(["/Applications", "/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        folders.extend(home.map(|home| home.join("Applications")));
    } else {
        folders.push("/var/lib/flatpak/exports/bin".into());
        folders.extend(home.map(|home| home.join(".local/share/flatpak/exports/bin")));
    }
    folders
}

#[cfg(unix)]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(dialect: Dialect, start: f64) -> Vec<String> {
        let headers = [
            ("Referer".to_owned(), "https://a.example/".to_owned()),
            ("X-Token".to_owned(), "1".to_owned()),
        ];
        External {
            name: "x",
            program: "x".into(),
            dialect,
        }
        .arguments(&Order {
            url: "http://127.0.0.1:1/film.mkv",
            title: "A film",
            start,
            headers: &headers,
        })
    }

    #[test]
    fn players_get_what_they_understand() {
        assert_eq!(
            arguments(Dialect::Mpv, 61.7),
            [
                "--force-media-title=A film",
                "--start=61",
                "--http-header-fields-append=Referer: https://a.example/",
                "--http-header-fields-append=X-Token: 1",
                "--",
                "http://127.0.0.1:1/film.mkv",
            ]
        );
        assert_eq!(
            arguments(Dialect::Vlc, 0.0),
            [
                "--play-and-exit",
                "http://127.0.0.1:1/film.mkv",
                ":meta-title=A film",
                ":http-referrer=https://a.example/",
            ]
        );
        let classic = arguments(Dialect::MediaPlayerClassic, 61.0);
        assert_eq!(classic[classic.len() - 2..], ["/start", "61000"]);
        assert!(arguments(Dialect::Iina, 5.0).contains(&"--mpv-start=5".to_owned()));
    }
}
