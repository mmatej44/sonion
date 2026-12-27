//! Everything sonion remembers: add-ons, the library, what was watched, settings.
//!
//! Plain JSON files in the user's configuration folder, written in one step so that a
//! crash in the middle never leaves half a file behind.

use std::{
    collections::HashMap,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    addon::{Manifest, Meta, Video, client::host_of, meta::episode_code, stream::Before},
    language,
};

/// From here on a title counts as watched, the rest is credits.
const WATCHED: f64 = 0.92;
/// Less than this is a look, not a start.
const STARTED: f64 = 60.0;

/// What this program was called up to version 0.1.2.
const FORMER_NAME: &str = "RuStreamio";

/// Where files go.
#[derive(Clone, Debug)]
pub struct Folders {
    pub config: PathBuf,
    pub cache: PathBuf,
}

impl Folders {
    /// The usual places of the platform, or one folder given with `SONION_HOME`.
    pub fn locate() -> Result<Self> {
        match std::env::var_os("SONION_HOME") {
            Some(home) => {
                let home = PathBuf::from(home);
                Ok(Self {
                    config: home.join("config"),
                    cache: home.join("cache"),
                })
            }
            None => Self::usual("sonion"),
        }
    }

    fn usual(name: &str) -> Result<Self> {
        let folders = directories::ProjectDirs::from("", "", name)
            .context("there is no home folder to keep settings in")?;
        Ok(Self {
            config: folders.config_dir().to_owned(),
            cache: folders.cache_dir().to_owned(),
        })
    }

    /// Brings along what was kept under the former name, when this program starts for the first
    /// time. It must not start without that, or it would never try again. A folder given with
    /// `SONION_HOME` begins empty.
    pub fn move_in(&self) -> Result<()> {
        if std::env::var_os("SONION_HOME").is_some() {
            return Ok(());
        }
        self.move_in_from(&Self::usual(FORMER_NAME)?)
    }

    /// The library is copied, so nothing is lost if the former program is still used. Downloads
    /// can take up gigabytes, and are only there to save time, so they move.
    fn move_in_from(&self, former: &Self) -> Result<()> {
        if self.config.exists() || !former.config.exists() {
            return Ok(());
        }
        // In one step, so that a crash in the middle leads to another try and not to half a library.
        let draft = self.config.with_extension("new");
        let _ = fs::remove_dir_all(&draft);
        fs::create_dir_all(&draft).with_context(|| format!("cannot create {}", draft.display()))?;
        for entry in fs::read_dir(&former.config)? {
            let from = entry?.path();
            // The address of an open window is none of the library.
            let is_door = from.file_stem().is_some_and(|name| name == "door");
            if let Some(name) = from.file_name()
                && from.extension().is_some_and(|kind| kind == "json")
                && !is_door
            {
                fs::copy(&from, draft.join(name))
                    .with_context(|| format!("cannot copy {}", from.display()))?;
            }
        }
        fs::rename(&draft, &self.config)
            .with_context(|| format!("cannot write {}", self.config.display()))?;

        // Without them, films are downloaded again.
        if !self.cache.exists()
            && let Some(folder) = self.cache.parent()
        {
            let _ = fs::create_dir_all(folder);
            let _ = fs::rename(&former.cache, &self.cache);
        }
        Ok(())
    }
}

/// An installed add-on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Addon {
    pub url: String,
    pub manifest: Manifest,
}

/// Enough about a title to show it without asking an add-on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Title {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
    pub released: Option<String>,
    pub minutes: Option<u32>,
    pub rating: Option<String>,
}

impl From<&Meta> for Title {
    fn from(meta: &Meta) -> Self {
        Self {
            kind: meta.kind.clone(),
            id: meta.id.clone(),
            name: meta.name.clone(),
            poster: meta.poster.clone(),
            background: meta.background.clone(),
            logo: meta.logo.clone(),
            released: meta.released.clone(),
            minutes: meta.minutes,
            rating: meta.rating.clone(),
        }
    }
}

impl Title {
    /// Takes over what was not known before. True if that was anything.
    fn learn(&mut self, meta: &Meta) -> bool {
        let before = self.clone();
        let new = Self::from(meta);
        self.poster = self.poster.take().or(new.poster);
        self.background = self.background.take().or(new.background);
        self.logo = self.logo.take().or(new.logo);
        self.released = self.released.take().or(new.released);
        self.minutes = self.minutes.or(new.minutes);
        // Ratings change.
        self.rating = new.rating.or(self.rating.take());
        *self != before
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub title: Title,
    pub added: u64,
}

/// The name of the list that is always there.
pub const MY_LIST: &str = "My List";

/// Another list, made by the user.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    pub name: String,
    pub titles: Vec<Saved>,
}

impl List {
    pub fn has(&self, id: &str) -> bool {
        self.titles.iter().any(|saved| saved.title.id == id)
    }
}

/// The episode, or the film itself, that playback is about.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub id: String,
    pub name: Option<String>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub thumbnail: Option<String>,
}

impl Part {
    pub fn code(&self) -> Option<String> {
        episode_code(self.season, self.episode)
    }
}

impl From<&Video> for Part {
    fn from(video: &Video) -> Self {
        Self {
            id: video.id.clone(),
            name: video.title.clone(),
            season: video.season,
            episode: video.episode,
            thumbnail: video.thumbnail.clone(),
        }
    }
}

/// A title to carry on with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unfinished {
    pub title: Title,
    pub part: Part,
    /// Zero when the next episode has not been started.
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub duration: f64,
    /// The file this was played from, and what it has in common with other episodes.
    #[serde(default)]
    pub mark: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub updated: u64,
}

impl Unfinished {
    pub fn before(&self) -> Before {
        Before {
            mark: self.mark.clone(),
            group: self.group.clone(),
        }
    }

    pub fn fraction(&self) -> f32 {
        fraction(self.position, self.duration)
    }

    pub fn minutes_left(&self) -> Option<u32> {
        if self.duration <= 0.0 {
            return self.title.minutes;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "minutes of a film"
        )]
        let minutes = ((self.duration - self.position).max(0.0) / 60.0).ceil() as u32;
        Some(minutes)
    }
}

/// How far a single film or episode was watched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub position: f64,
    pub duration: f64,
    pub watched: bool,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        fraction(self.position, self.duration)
    }
}

#[expect(clippy::cast_possible_truncation, reason = "only used for drawing")]
fn fraction(position: f64, duration: f64) -> f32 {
    if duration > 0.0 {
        (position / duration).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub unfinished: Vec<Unfinished>,
    pub parts: HashMap<String, Progress>,
}

/// Who plays the video.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayerChoice {
    /// Inside the window.
    #[default]
    Here,
    /// Another program on this computer, by name.
    External(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub player: PlayerChoice,
    /// The height the play button looks for.
    pub height: u32,
    /// Two or three letter codes, empty for whatever the file prefers.
    pub audio_language: String,
    /// Empty for no subtitles.
    pub subtitle_language: String,
    pub subtitle_scale: f32,
    pub next_episode: bool,
    /// Whether the graphics card decodes the picture. Some drivers do it badly.
    pub hardware_decoding: bool,
    /// How much finished torrent data to keep. Zero removes it after watching.
    pub cache_gigabytes: u32,
    /// Zero for no limit.
    pub upload_kilobytes: u32,
    /// Whether Install buttons in the browser were asked to open this program.
    pub opens_links: bool,
    pub volume: f64,
    pub muted: bool,
    /// Whether the window took the whole screen when it was last seen.
    pub is_maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            player: PlayerChoice::Here,
            height: 1080,
            audio_language: String::new(),
            subtitle_language: String::new(),
            subtitle_scale: 1.0,
            next_episode: true,
            hardware_decoding: true,
            cache_gigabytes: 10,
            upload_kilobytes: 0,
            opens_links: false,
            volume: 100.0,
            muted: false,
            is_maximized: false,
        }
    }
}

impl Settings {
    /// What is picked for one film goes for the next ones too. Any code or name of the language
    /// will do, and one that nobody knows changes nothing.
    pub fn prefer_sound(&mut self, language: &str) {
        if let Some(language) = language::find(language) {
            language.code.clone_into(&mut self.audio_language);
        }
    }

    /// The same for subtitles, with `None` for a film without them.
    pub fn prefer_subtitles(&mut self, language: Option<&str>) {
        match language.map(language::find) {
            Some(Some(language)) => language.code.clone_into(&mut self.subtitle_language),
            Some(None) => {}
            None => self.subtitle_language.clear(),
        }
    }
}

/// What installing an add-on did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    New,
    /// The same add-on was there with other settings.
    Replaced,
}

pub struct Store {
    folder: PathBuf,
    pub addons: Vec<Addon>,
    /// What is on My List.
    pub library: Vec<Saved>,
    pub lists: Vec<List>,
    pub history: History,
    pub settings: Settings,
    changed: Changed,
}

#[derive(Clone, Copy, Default)]
struct Changed {
    addons: bool,
    library: bool,
    lists: bool,
    history: bool,
    settings: bool,
}

impl Store {
    pub fn open(folder: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            addons: read(&folder.join("addons.json")).unwrap_or_else(default_addons),
            library: read(&folder.join("library.json")).unwrap_or_default(),
            lists: read(&folder.join("lists.json")).unwrap_or_default(),
            history: read(&folder.join("history.json")).unwrap_or_default(),
            settings: read(&folder.join("settings.json")).unwrap_or_default(),
            changed: Changed::default(),
        }
    }

    /// What changed since the last time, ready to be written away from the interface.
    pub fn take_changes(&mut self) -> Result<Vec<Draft>> {
        let changed = std::mem::take(&mut self.changed);
        let mut drafts = Vec::new();
        if changed.addons {
            drafts.push(Draft::new(&self.folder, "addons.json", &self.addons)?);
        }
        if changed.library {
            drafts.push(Draft::new(&self.folder, "library.json", &self.library)?);
        }
        if changed.lists {
            drafts.push(Draft::new(&self.folder, "lists.json", &self.lists)?);
        }
        if changed.history {
            drafts.push(Draft::new(&self.folder, "history.json", &self.history)?);
        }
        if changed.settings {
            drafts.push(Draft::new(&self.folder, "settings.json", &self.settings)?);
        }
        Ok(drafts)
    }

    pub fn has_changes(&self) -> bool {
        let Changed {
            addons,
            library,
            lists,
            history,
            settings,
        } = self.changed;
        addons || library || lists || history || settings
    }

    // Add-ons

    pub fn install(&mut self, addon: Addon) -> Installed {
        self.changed.addons = true;
        // Setting an add-on up again gives it a new address on the same host.
        let same = self.addons.iter_mut().find(|known| {
            known.url == addon.url
                || (known.manifest.id == addon.manifest.id
                    && host_of(&known.url) == host_of(&addon.url))
        });
        if let Some(known) = same {
            *known = addon;
            Installed::Replaced
        } else {
            self.addons.push(addon);
            Installed::New
        }
    }

    pub fn remove_addon(&mut self, url: &str) -> Option<(usize, Addon)> {
        let index = self.addons.iter().position(|addon| addon.url == url)?;
        self.changed.addons = true;
        Some((index, self.addons.remove(index)))
    }

    pub fn restore_addon(&mut self, index: usize, addon: Addon) {
        self.changed.addons = true;
        self.addons.insert(index.min(self.addons.len()), addon);
    }

    /// Moves an add-on up or down. Streams and catalogs follow this order.
    pub fn move_addon(&mut self, url: &str, up: bool) {
        let Some(index) = self.addons.iter().position(|addon| addon.url == url) else {
            return;
        };
        let other = if up {
            index.checked_sub(1)
        } else {
            Some(index + 1).filter(|other| *other < self.addons.len())
        };
        if let Some(other) = other {
            self.addons.swap(index, other);
            self.changed.addons = true;
        }
    }

    /// Stores a manifest that was fetched again, if it is any different.
    pub fn refresh_addon(&mut self, url: &str, manifest: Manifest) -> bool {
        let Some(addon) = self.addons.iter_mut().find(|addon| addon.url == url) else {
            return false;
        };
        if addon.manifest == manifest {
            return false;
        }
        addon.manifest = manifest;
        self.changed.addons = true;
        true
    }

    // Lists

    pub fn is_saved(&self, id: &str) -> bool {
        self.library.iter().any(|saved| saved.title.id == id)
    }

    /// Puts a title on My List or takes it off. True if it is on it now.
    pub fn toggle_saved(&mut self, title: Title) -> bool {
        self.changed.library = true;
        toggle(&mut self.library, title)
    }

    fn list(&mut self, name: &str) -> Option<&mut List> {
        self.lists.iter_mut().find(|list| list.name == name)
    }

    /// The same as [`Self::toggle_saved`] for a list the user made.
    pub fn toggle_in(&mut self, list: &str, title: Title) -> bool {
        let Some(list) = self.list(list) else {
            return false;
        };
        let is_on = toggle(&mut list.titles, title);
        self.changed.lists = true;
        is_on
    }

    /// Makes a new list, unless the name is taken or empty.
    pub fn add_list(&mut self, name: &str) -> bool {
        let name = name.trim();
        let is_taken = |known: &str| known.to_lowercase() == name.to_lowercase();
        if name.is_empty()
            || is_taken(MY_LIST)
            || self.lists.iter().any(|list| is_taken(&list.name))
        {
            return false;
        }
        self.lists.push(List {
            name: name.to_owned(),
            titles: Vec::new(),
        });
        self.changed.lists = true;
        true
    }

    pub fn remove_list(&mut self, name: &str) -> Option<(usize, List)> {
        let index = self.lists.iter().position(|list| list.name == name)?;
        self.changed.lists = true;
        Some((index, self.lists.remove(index)))
    }

    pub fn restore_list(&mut self, index: usize, list: List) {
        self.changed.lists = true;
        self.lists.insert(index.min(self.lists.len()), list);
    }

    /// Notes what the page of a title knows and the lists do not, like a rating.
    pub fn learn(&mut self, meta: &Meta) {
        let update = |titles: &mut Vec<Saved>| {
            let mut changed = false;
            for saved in titles.iter_mut().filter(|saved| saved.title.id == meta.id) {
                changed |= saved.title.learn(meta);
            }
            changed
        };
        self.changed.library |= update(&mut self.library);
        for list in &mut self.lists {
            self.changed.lists |= update(&mut list.titles);
        }
        for unfinished in &mut self.history.unfinished {
            if unfinished.title.id == meta.id {
                self.changed.history |= unfinished.title.learn(meta);
            }
        }
    }

    // History

    pub fn unfinished(&self, title: &str) -> Option<&Unfinished> {
        self.history
            .unfinished
            .iter()
            .find(|unfinished| unfinished.title.id == title)
    }

    pub fn progress(&self, part: &str) -> Progress {
        self.history.parts.get(part).copied().unwrap_or_default()
    }

    /// Where to start playing, so a look at the credits does not count.
    pub fn resume_position(&self, part: &str) -> f64 {
        let progress = self.progress(part);
        if progress.position > STARTED && progress.position < progress.duration * WATCHED {
            progress.position
        } else {
            0.0
        }
    }

    /// Notes how far playback got. `next` is the episode that would follow.
    pub fn record(&mut self, mut now_playing: Unfinished, next: Option<Part>) {
        let Unfinished {
            position, duration, ..
        } = now_playing;
        if duration <= 0.0 || position <= 0.0 {
            return;
        }
        self.changed.history = true;
        let part = self
            .history
            .parts
            .entry(now_playing.part.id.clone())
            .or_default();
        part.position = position;
        part.duration = duration;
        if position >= duration * WATCHED {
            self.finish(now_playing, next);
            return;
        }

        let id = now_playing.title.id.clone();
        if position < STARTED && self.unfinished(&id).is_none() {
            return;
        }
        now_playing.updated = now();
        self.history
            .unfinished
            .retain(|unfinished| unfinished.title.id != id);
        self.history.unfinished.insert(0, now_playing);
    }

    /// Notes that something was watched to the end.
    pub fn finish(&mut self, mut now_playing: Unfinished, next: Option<Part>) {
        self.set_watched(&now_playing.part.id, true);
        let id = now_playing.title.id.clone();
        self.dismiss_unfinished(&id);
        // The title stays on the list only when there is something left to watch.
        let Some(next) = next else { return };
        now_playing.part = next;
        now_playing.position = 0.0;
        now_playing.duration = 0.0;
        now_playing.updated = now();
        self.history.unfinished.insert(0, now_playing);
    }

    pub fn set_watched(&mut self, part: &str, watched: bool) {
        self.changed.history = true;
        let progress = self.history.parts.entry(part.to_owned()).or_default();
        progress.watched = watched;
        progress.position = 0.0;
    }

    pub fn dismiss_unfinished(&mut self, title: &str) {
        self.changed.history = true;
        self.history
            .unfinished
            .retain(|unfinished| unfinished.title.id != title);
    }

    // Settings

    /// Changes settings and remembers to save them.
    pub fn configure(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        change(&mut self.settings);
        self.changed.settings |= before != self.settings;
    }
}

/// The two official add-ons Stremio starts with: catalogs and subtitles, no streams.
///
/// Their manifests are built in, so the first start shows the interface right away.
pub fn default_addons() -> Vec<Addon> {
    [
        (
            "https://v3-cinemeta.strem.io/manifest.json",
            include_str!("../assets/addons/cinemeta.json"),
        ),
        (
            "https://opensubtitles-v3.strem.io/manifest.json",
            include_str!("../assets/addons/opensubtitles.json"),
        ),
    ]
    .into_iter()
    .filter_map(|(url, manifest)| {
        Some(Addon {
            url: url.to_owned(),
            manifest: serde_json::from_str(manifest).ok()?,
        })
    })
    .collect()
}

/// Puts a title in front, or takes it out if it was there. True if it is there now.
fn toggle(titles: &mut Vec<Saved>, title: Title) -> bool {
    let known = titles.iter().position(|saved| saved.title.id == title.id);
    if let Some(index) = known {
        titles.remove(index);
        return false;
    }
    let added = now();
    titles.insert(0, Saved { title, added });
    true
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read(path).ok()?;
    match serde_json::from_slice(&text) {
        Ok(value) => Some(value),
        Err(err) => {
            // Starting over silently would lose data on the next save, so keep a copy.
            tracing::warn!("{} cannot be read: {err}", path.display());
            let _ = fs::rename(path, path.with_extension("json.broken"));
            None
        }
    }
}

/// A file that is about to be written.
pub struct Draft {
    path: PathBuf,
    text: Vec<u8>,
}

impl Draft {
    fn new(folder: &Path, name: &str, value: &impl Serialize) -> Result<Self> {
        Ok(Self {
            path: folder.join(name),
            text: serde_json::to_vec_pretty(value)?,
        })
    }

    pub fn write(&self) -> Result<()> {
        let path = &self.path;
        let folder = path.parent().context("no folder to save in")?;
        fs::create_dir_all(folder)
            .with_context(|| format!("cannot create {}", folder.display()))?;
        let draft = path.with_extension("json.new");
        let mut file = fs::File::create(&draft)
            .with_context(|| format!("cannot write {}", draft.display()))?;
        file.write_all(&self.text)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&draft, path).with_context(|| format!("cannot replace {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("sonion-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    fn addon(id: &str, url: &str) -> Addon {
        Addon {
            url: url.into(),
            manifest: Manifest {
                id: id.into(),
                name: id.into(),
                ..Manifest::default()
            },
        }
    }

    fn playing(part: &str, position: f64) -> Unfinished {
        Unfinished {
            title: Title {
                id: "show".into(),
                ..Title::default()
            },
            part: Part {
                id: part.into(),
                ..Part::default()
            },
            position,
            duration: 1000.0,
            mark: Some("file".into()),
            group: Some("release".into()),
            updated: 0,
        }
    }

    #[test]
    fn everything_comes_along_from_the_former_name() {
        let home = folder("former");
        let place = |name: &str| Folders {
            config: home.join(name).join("config"),
            cache: home.join(name).join("cache"),
        };
        let (former, folders) = (place("former"), place("now"));
        // There is nothing to bring along for somebody new.
        folders.move_in_from(&former).expect("nothing to do");
        assert!(!folders.config.exists() && !folders.cache.exists());

        let mut store = Store::open(&former.config);
        store.install(addon("films", "https://t.example/manifest.json"));
        store.record(playing("s1e1", 400.0), None);
        for draft in store.take_changes().expect("drafts") {
            draft.write().expect("saved");
        }
        fs::write(former.config.join("door.json"), "{}").expect("door");
        fs::write(former.config.join("lock"), "").expect("lock");
        let film = Path::new("torrents").join("a film.mkv");
        fs::create_dir_all(former.cache.join("torrents")).expect("folder");
        fs::write(former.cache.join(&film), "film").expect("film");
        // What a try that did not get to its end has left behind.
        fs::create_dir_all(folders.config.with_extension("new")).expect("folder");
        fs::write(folders.config.with_extension("new").join("x.json"), "").expect("file");

        folders.move_in_from(&former).expect("moved in");
        let now = Store::open(&folders.config);
        assert_eq!(now.addons, store.addons);
        assert_eq!(now.resume_position("s1e1"), store.resume_position("s1e1"));
        assert!(now.resume_position("s1e1") > 0.0);
        for name in ["door.json", "lock", "x.json"] {
            assert!(!folders.config.join(name).exists(), "{name}");
        }
        assert!(!folders.config.with_extension("new").exists());
        assert!(folders.cache.join(&film).exists() && !former.cache.exists());
        // The former program still has its library.
        assert_eq!(Store::open(&former.config).addons, store.addons);

        // Only the first start does that.
        fs::remove_file(folders.config.join("history.json")).expect("removed");
        fs::create_dir_all(&former.cache).expect("folder");
        folders.move_in_from(&former).expect("nothing to do");
        assert!(!folders.config.join("history.json").exists() && former.cache.exists());
        fs::remove_dir_all(&home).expect("clean up");
    }

    #[test]
    fn starts_with_catalogs_and_subtitles_but_no_streams() {
        let addons = default_addons();
        assert_eq!(addons.len(), 2);
        assert!(
            addons
                .iter()
                .any(|addon| addon.manifest.provides("catalog"))
        );
        assert!(
            addons
                .iter()
                .any(|addon| addon.manifest.provides("subtitles"))
        );
        assert!(!addons.iter().any(|addon| addon.manifest.provides("stream")));
    }

    #[test]
    fn remembers_everything() {
        let folder = folder("store");
        let mut store = Store::open(&folder);
        assert!(!store.has_changes());
        store.install(addon("torrentio", "https://t.example/manifest.json"));
        store.toggle_saved(Title {
            id: "tt1".into(),
            ..Title::default()
        });
        assert!(store.add_list("For winter"));
        store.record(playing("show:1:1", 400.0), None);
        store.configure(|settings| settings.height = 2160);
        let drafts = store.take_changes().expect("changes");
        assert_eq!(drafts.len(), 5);
        assert!(!store.has_changes());
        for draft in drafts {
            draft.write().expect("write");
        }

        let again = Store::open(&folder);
        assert_eq!(again.addons, store.addons);
        assert_eq!(again.library, store.library);
        assert_eq!(again.lists, store.lists);
        assert_eq!(again.history, store.history);
        assert_eq!(again.settings.height, 2160);
        fs::remove_dir_all(&folder).expect("clean up");
    }

    #[test]
    fn lists_of_their_own() {
        let mut store = Store::open(&folder("lists"));
        assert!(store.add_list(" For winter "));
        for taken in ["for winter", "My list", "  "] {
            assert!(!store.add_list(taken), "{taken}");
        }
        let title = Title {
            id: "tt1".into(),
            ..Title::default()
        };
        assert!(store.toggle_in("For winter", title.clone()));
        assert!(!store.toggle_in("Nowhere", title.clone()));
        assert!(!store.is_saved("tt1"));

        store.learn(&Meta {
            id: "tt1".into(),
            rating: Some("7.9".into()),
            ..Meta::default()
        });
        assert_eq!(
            store.lists[0].titles[0].title.rating.as_deref(),
            Some("7.9")
        );

        let (index, list) = store.remove_list("For winter").expect("the list");
        assert!(store.lists.is_empty());
        store.restore_list(index, list);
        assert!(!store.toggle_in("For winter", title));
        assert!(store.lists[0].titles.is_empty());
    }

    #[test]
    fn a_broken_file_is_kept_aside() {
        let folder = folder("broken");
        fs::create_dir_all(&folder).expect("folder");
        fs::write(folder.join("library.json"), "{ nope").expect("file");
        let store = Store::open(&folder);
        assert!(store.library.is_empty());
        assert!(folder.join("library.json.broken").exists());
        fs::remove_dir_all(&folder).expect("clean up");
    }

    #[test]
    fn settings_from_other_versions_still_load() {
        let settings: Settings =
            serde_json::from_str(r#"{"height":720,"gone":true}"#).expect("settings");
        assert_eq!(settings.height, 720);
        assert!(settings.next_episode);
    }

    #[test]
    fn languages_picked_in_the_player_last() {
        let mut settings = Settings::default();
        settings.prefer_sound("Japanese");
        settings.prefer_subtitles(Some("cze"));
        assert_eq!(settings.audio_language, "ja");
        assert_eq!(settings.subtitle_language, "cs");
        // Nobody can look for the same again in the next film.
        settings.prefer_sound("Unknown language");
        settings.prefer_subtitles(Some("Unknown language"));
        assert_eq!(settings.audio_language, "ja");
        assert_eq!(settings.subtitle_language, "cs");
        settings.prefer_subtitles(None);
        assert_eq!(settings.subtitle_language, "");
    }

    #[test]
    fn a_new_setup_replaces_the_old_one() {
        let mut store = Store::open(&folder("install"));
        let count = store.addons.len();
        assert_eq!(
            store.install(addon("t", "https://t.example/a/manifest.json")),
            Installed::New
        );
        assert_eq!(
            store.install(addon("t", "https://t.example/b/manifest.json")),
            Installed::Replaced
        );
        // The same add-on hosted elsewhere is a different one.
        assert_eq!(
            store.install(addon("t", "https://u.example/manifest.json")),
            Installed::New
        );
        assert_eq!(store.addons.len(), count + 2);
    }

    #[test]
    fn removing_can_be_undone() {
        let mut store = Store::open(&folder("undo"));
        let before = store.addons.clone();
        let (index, addon) = store.remove_addon(&before[0].url).expect("addon");
        assert_eq!(store.addons.len(), before.len() - 1);
        store.restore_addon(index, addon);
        assert_eq!(store.addons, before);

        store.move_addon(&before[0].url, false);
        assert_eq!(store.addons[1], before[0]);
        store.move_addon(&before[0].url, false);
        assert_eq!(store.addons[1], before[0]);
        store.move_addon(&before[0].url, true);
        assert_eq!(store.addons, before);
    }

    #[test]
    fn finishing_an_episode_queues_the_next() {
        let mut store = Store::open(&folder("next"));
        let next = Part {
            id: "show:1:2".into(),
            ..Part::default()
        };
        store.record(playing("show:1:1", 500.0), Some(next.clone()));
        assert_eq!(
            store.unfinished("show").map(|u| u.part.id.as_str()),
            Some("show:1:1")
        );
        assert!((store.resume_position("show:1:1") - 500.0).abs() < f64::EPSILON);

        store.record(playing("show:1:1", 950.0), Some(next));
        let queued = store.unfinished("show").expect("still on the list");
        assert_eq!(
            (queued.part.id.as_str(), queued.position),
            ("show:1:2", 0.0)
        );
        assert_eq!(queued.before(), playing("show:1:1", 0.0).before());
        assert!(store.progress("show:1:1").watched);
        assert!(store.resume_position("show:1:1") < f64::EPSILON);

        store.record(playing("show:1:2", 990.0), None);
        assert_eq!(store.unfinished("show"), None);
    }

    #[test]
    fn a_short_look_is_not_a_start() {
        let mut store = Store::open(&folder("look"));
        store.record(playing("show:1:1", 20.0), None);
        assert_eq!(store.unfinished("show"), None);
        assert!(store.resume_position("show:1:1") < f64::EPSILON);

        // Going back to the beginning keeps it on the list, though.
        store.record(playing("show:1:1", 300.0), None);
        store.record(playing("show:1:1", 10.0), None);
        assert!(store.unfinished("show").is_some());
    }

    #[test]
    fn time_left() {
        let mut unfinished = playing("a", 400.0);
        assert_eq!(unfinished.minutes_left(), Some(10));
        assert!((unfinished.fraction() - 0.4).abs() < 1e-6);
        unfinished.duration = 0.0;
        unfinished.title.minutes = Some(49);
        assert_eq!(unfinished.minutes_left(), Some(49));
    }
}
