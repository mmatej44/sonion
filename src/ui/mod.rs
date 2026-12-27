//! The interface.

mod addons;
mod ambient;
mod app;
mod bar;
mod browse;
mod catalog;
mod change;
mod discover;
mod glass;
mod hero;
mod home;
pub mod icons;
mod list;
mod motion;
mod pace;
mod page;
mod playing;
mod search;
mod settings;
mod shelves;
mod strip;
pub mod theme;
mod tiles;
mod title;
mod widgets;

use std::sync::Arc;

use chrono::{Local, TimeDelta};

pub use app::App;

use crate::{
    addon::{Catalog, Meta, Stream},
    images::Images,
    store::{Addon, List, Part, Store, Title},
    work::Work,
};
use ambient::Ambient;
use shelves::Shelves;

/// The parts of the app that every page works with.
struct Cx<'a> {
    work: &'a Work,
    store: &'a mut Store,
    images: &'a mut Images,
    shelves: &'a mut Shelves,
    /// What lights the room.
    ambient: &'a mut Ambient,
    actions: &'a mut Vec<Action>,
}

/// Things a page wants done once the frame is drawn.
enum Action {
    Go(Destination),
    Back,
    /// Puts a title on My List, or takes it off.
    Save(Title),
    /// The same for a list the user made.
    Enlist(String, Title),
    /// Takes a title off the list of unfinished ones.
    Dismiss(String),
    Play(Box<Request>),
    /// Uninstalls an add-on.
    Remove(String),
    /// Removes a list the user made.
    RemoveList(String),
    RestoreList(usize, Box<List>),
    /// Puts an add-on back where it was.
    Restore(usize, Box<Addon>),
    /// Shows a short message, and a way to undo what it is about.
    Say(String, Option<Box<Action>>),
}

/// Everything needed to start playing.
#[derive(Clone)]
struct Request {
    title: Title,
    /// The full details, which know what comes next.
    meta: Option<Arc<Meta>>,
    part: Part,
    stream: Stream,
    /// What to play if that one does not start. Nothing if the user picked it.
    others: Vec<Stream>,
    /// Where to start, in seconds.
    position: f64,
}

#[derive(Clone, Debug, PartialEq)]
enum Destination {
    Home,
    Movies,
    Shows,
    Discover,
    List,
    /// With a link to install, if one came from outside.
    Addons(Option<String>),
    Settings,
    Catalog {
        addon: String,
        catalog: Catalog,
        genre: Option<String>,
    },
    Title {
        title: Title,
        play: bool,
    },
}

impl Destination {
    fn title(title: Title) -> Self {
        Self::Title { title, play: false }
    }
}

/// The time on the clock when something of this length is over.
fn ends_at(minutes: u32) -> String {
    let end = Local::now() + TimeDelta::minutes(i64::from(minutes));
    end.format("%H:%M").to_string()
}

/// A length like `1 h 36 min`.
fn duration(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// A position in a video, like `4:09` or `1:02:07`.
fn clock(seconds: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "seconds"
    )]
    let seconds = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions() {
        assert_eq!(clock(0.4), "0:00");
        assert_eq!(clock(249.9), "4:09");
        assert_eq!(clock(3727.0), "1:02:07");
        assert_eq!(clock(-3.0), "0:00");
    }

    #[test]
    fn lengths() {
        assert_eq!(duration(14), "14 min");
        assert_eq!(duration(60), "1 h");
        assert_eq!(duration(136), "2 h 16 min");
    }
}
