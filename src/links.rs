//! Lets the Install buttons on the pages of add-ons open this program.
//!
//! They are links that start with `stremio://`. The system keeps track of which program opens
//! those, and only changes that when it is asked to, here or by another program.

use anyhow::Result;

/// Whether the system can be told from here. On a Mac it takes an app bundle.
pub const CAN_CHANGE: bool = cfg!(any(target_os = "linux", windows));

/// Whether links open this program now.
pub fn is_on() -> bool {
    system::is_on()
}

pub fn turn(on: bool) -> Result<()> {
    if on {
        system::enable()
    } else {
        system::disable()
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::{fs, path::PathBuf, process::Command};

    use anyhow::{Context as _, Result, ensure};

    /// Apart from the entry in the menu of programs, so that turning this off can delete it.
    const ENTRY: &str = "sonion-links.desktop";
    const SCHEME: &str = "x-scheme-handler/stremio";

    fn entry() -> Result<PathBuf> {
        let folders = directories::BaseDirs::new().context("there is no home folder")?;
        Ok(folders.data_dir().join("applications").join(ENTRY))
    }

    pub fn is_on() -> bool {
        entry().is_ok_and(|entry| entry.exists())
            && Command::new("xdg-mime")
                .args(["query", "default", SCHEME])
                .output()
                .is_ok_and(|output| output.stdout.trim_ascii() == ENTRY.as_bytes())
    }

    pub fn enable() -> Result<()> {
        // An AppImage runs from a folder that is gone afterwards.
        let program = match std::env::var_os("APPIMAGE") {
            Some(image) => PathBuf::from(image),
            None => std::env::current_exe()?,
        };
        let program = program
            .to_str()
            .context("the path of the program is not text")?;
        let entry = entry()?;
        if let Some(folder) = entry.parent() {
            fs::create_dir_all(folder)?;
        }
        let lines = [
            "[Desktop Entry]",
            "Type=Application",
            "Name=sonion",
            &format!("Exec={} %u", quoted(program)),
            "Icon=sonion",
            "NoDisplay=true",
            &format!("MimeType={SCHEME};"),
        ];
        fs::write(&entry, lines.join("\n") + "\n")
            .with_context(|| format!("cannot write {}", entry.display()))?;
        let status = Command::new("xdg-mime")
            .args(["default", ENTRY, SCHEME])
            .status()
            .context("xdg-mime is not installed")?;
        ensure!(status.success(), "xdg-mime did not take it");
        Ok(())
    }

    pub fn disable() -> Result<()> {
        // Without the entry, the system goes back to the next program that opens these links.
        fs::remove_file(entry()?).context("cannot delete the entry")
    }

    /// A path the way the `Exec` line wants it. It is unwrapped twice, as text and as a command.
    pub(super) fn quoted(path: &str) -> String {
        // Without a desktop, xdg-open takes quotes for a part of the name.
        let is_plain = |letter: char| letter.is_alphanumeric() || "/._-+:@,=".contains(letter);
        if path.chars().all(is_plain) {
            return path.to_owned();
        }
        let mut command = String::new();
        for letter in path.chars() {
            match letter {
                '"' | '`' | '$' | '\\' => command.extend(['\\', letter]),
                '%' => command.push_str("%%"),
                _ => command.push(letter),
            }
        }
        format!("\"{}\"", command.replace('\\', "\\\\"))
    }
}

#[cfg(windows)]
mod system {
    use anyhow::Result;
    use windows_registry::CURRENT_USER;

    const SCHEME: &str = r"Software\Classes\stremio";
    const COMMAND: &str = r"Software\Classes\stremio\shell\open\command";
    /// What was there before, to put it back.
    const BEFORE: &str = "BeforeSonion";

    fn command() -> Result<String> {
        let program = std::env::current_exe()?;
        Ok(format!("\"{}\" \"%1\"", program.display()))
    }

    pub fn is_on() -> bool {
        let now = CURRENT_USER
            .open(COMMAND)
            .and_then(|key| key.get_string(""));
        now.is_ok_and(|now| command().is_ok_and(|command| now == command))
    }

    pub fn enable() -> Result<()> {
        if is_on() {
            return Ok(());
        }
        let scheme = CURRENT_USER.create(SCHEME)?;
        scheme.set_string("", "URL:Stremio add-on")?;
        scheme.set_string("URL Protocol", "")?;
        let key = CURRENT_USER.create(COMMAND)?;
        if let Ok(before) = key.get_string("") {
            key.set_string(BEFORE, &before)?;
        }
        key.set_string("", command()?)?;
        Ok(())
    }

    pub fn disable() -> Result<()> {
        if !is_on() {
            return Ok(());
        }
        let key = CURRENT_USER.create(COMMAND)?;
        if let Ok(before) = key.get_string(BEFORE) {
            key.set_string("", &before)?;
            key.remove_value(BEFORE)?;
        } else {
            CURRENT_USER.remove_tree(SCHEME)?;
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod system {
    use anyhow::{Result, bail};

    pub fn is_on() -> bool {
        false
    }

    pub fn enable() -> Result<()> {
        bail!("this system is asked in another way")
    }

    pub fn disable() -> Result<()> {
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::system::quoted;

    #[test]
    fn paths_survive_the_exec_line() {
        assert_eq!(quoted("/usr/bin/sonion"), "/usr/bin/sonion");
        assert_eq!(quoted("/home/a b/50%"), r#""/home/a b/50%%""#);
        assert_eq!(quoted("/tmp/$x"), r#""/tmp/\\$x""#);
    }
}
