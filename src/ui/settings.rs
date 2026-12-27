//! How films play, in which language, and how much room they may take.

use std::{path::PathBuf, process::Command};

use eframe::egui::{Align, Layout, Rect, Sense, Ui, pos2, vec2};

use super::{
    Action, Cx, page,
    theme::{CONTROL, SECONDARY, TEXT, Type},
    title,
    widgets::{Button, dropdown, hairline, keycap, layout, section, segments, switch, text},
};
use crate::{
    language::LANGUAGES,
    links,
    player::{
        external::{self, External},
        mpv,
    },
    store::PlayerChoice,
    work::Task,
};

const WIDTH: f32 = 760.0;
const ROW: f32 = 64.0;

/// Keys that work while something plays.
const KEYS: [(&[&str], &str); 9] = [
    (&["Space"], "Pause and play"),
    (&["←", "→"], "10 seconds back or forward"),
    (&["↑", "↓"], "Volume"),
    (&["M"], "Sound off and on"),
    (&["F"], "Full screen"),
    (&["S"], "Next subtitles, then none"),
    (&["A"], "Next sound track"),
    (&["N"], "Next episode"),
    (&["Esc"], "Back"),
];

pub struct SettingsPage {
    /// Other players on this computer.
    players: Vec<External>,
    /// Why nothing plays in the window, if that is so.
    obstacle: Option<String>,
    used: Option<Task<u64>>,
    bytes: u64,
    /// Whether links of add-ons open this program, once the system has answered.
    links: Option<Task<Result<bool, String>>>,
    /// The terms of everything inside. The setup for Windows puts them next to the program.
    licenses: Option<PathBuf>,
}

impl SettingsPage {
    pub fn new(cx: &Cx<'_>) -> Self {
        let mut page = Self {
            players: external::installed(),
            obstacle: mpv::availability().err().map(|err| err.to_string()),
            used: None,
            bytes: 0,
            links: None,
            licenses: std::env::current_exe()
                .map(|program| program.with_file_name("licenses"))
                .ok()
                .filter(|folder| cfg!(windows) && folder.is_dir()),
        };
        page.measure(cx, None);
        page.link(cx, None);
        page
    }

    /// Asks the system which program opens the links of add-ons, after changing that if wanted.
    fn link(&mut self, cx: &Cx<'_>, on: Option<bool>) {
        self.links = Some(cx.work.spawner.start(async move {
            let ask = move || {
                if let Some(on) = on {
                    links::turn(on).map_err(|err| format!("{err:#}"))?;
                }
                Ok(links::is_on())
            };
            tokio::task::spawn_blocking(ask)
                .await
                .unwrap_or_else(|err| Err(err.to_string()))
        }));
    }

    /// Looks up how much torrents take, after trimming them to `keep` bytes if that is given.
    fn measure(&mut self, cx: &Cx<'_>, keep: Option<u64>) {
        let engine = cx.work.engine.clone();
        self.used = Some(cx.work.spawner.start(async move {
            if let Some(keep) = keep {
                engine.tidy(keep).await;
            }
            engine.used().await
        }));
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if let Some(bytes) = self.used.as_mut().and_then(Task::check) {
            self.bytes = bytes;
            self.used = None;
        }
        if let Some(answer) = self.links.as_mut().and_then(Task::check) {
            self.links = None;
            let is_on = answer.unwrap_or_else(|problem| {
                let text = format!("The links stay as they are: {problem}");
                cx.actions.push(Action::Say(text, None));
                false
            });
            if cx.store.settings.opens_links != is_on {
                cx.store.configure(|settings| settings.opens_links = is_on);
            }
        }
        page::scroll(ui, |ui| {
            ui.set_max_width(ui.available_width().min(WIDTH));
            page::heading(ui, "Settings", None);
            self.playback(ui, cx);
            ui.add_space(36.0);
            if links::CAN_CHANGE {
                self.addons(ui, cx);
                ui.add_space(36.0);
            }
            languages(ui, cx);
            ui.add_space(36.0);
            self.torrents(ui, cx);
            ui.add_space(36.0);
            keys(ui);
            ui.add_space(36.0);
            self.about(ui);
            ui.add_space(40.0);
        });
    }

    fn playback(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        section(ui, "Playing");
        let note = if self.obstacle.is_some() {
            "Playing in this window needs libmpv. Until it is there, another player opens."
        } else if self.players.is_empty() {
            "VLC or mpv show up here once they are installed"
        } else {
            "Other players do not report back, so only this window remembers where you were"
        };
        page::card(ui, |ui| {
            setting(ui, "Player", note, |ui| {
                let mut choices = vec![(PlayerChoice::Here, "This window".to_owned())];
                choices.extend(self.players.iter().map(|player| {
                    let name = player.name.to_owned();
                    (PlayerChoice::External(name.clone()), name)
                }));
                let mut player = cx.store.settings.player.clone();
                if dropdown(ui, "Player", &mut player, &choices) {
                    cx.store.configure(|settings| settings.player = player);
                }
            });
            setting(
                ui,
                "Picture",
                "What the play button looks for first",
                |ui| {
                    let choices: Vec<(u32, String)> = [2160, 1440, 1080, 720, 480]
                        .map(|height| (height, title::resolution(height)))
                        .into();
                    let mut height = cx.store.settings.height;
                    if dropdown(ui, "Picture", &mut height, &choices) {
                        cx.store.configure(|settings| settings.height = height);
                    }
                },
            );
            setting(ui, "Next episode", "Starts by itself when one ends", |ui| {
                let mut next = cx.store.settings.next_episode;
                if switch(ui, "Next episode", &mut next) {
                    cx.store.configure(|settings| settings.next_episode = next);
                }
            });
            let note = "Spares the processor. Turn it off if the picture flickers or falls apart.";
            setting(ui, "Hardware decoding", note, |ui| {
                let mut on = cx.store.settings.hardware_decoding;
                if switch(ui, "Hardware decoding", &mut on) {
                    cx.store
                        .configure(|settings| settings.hardware_decoding = on);
                }
            });
        });
    }

    fn addons(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        section(ui, "Add-ons");
        let note = "Install buttons in your browser open sonion";
        page::card(ui, |ui| {
            setting(ui, "Links of add-ons", note, |ui| {
                let mut on = cx.store.settings.opens_links;
                if switch(ui, "Links of add-ons", &mut on) {
                    cx.store.configure(|settings| settings.opens_links = on);
                    self.link(cx, Some(on));
                }
            });
        });
    }

    fn torrents(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        section(ui, "Torrents");
        let note = if self.bytes > 0 {
            format!(
                "{} in use, and the oldest go first",
                title::size(self.bytes)
            )
        } else {
            "What you watched stays here, so going back starts at once".to_owned()
        };
        page::card(ui, |ui| {
            setting(ui, "Space for downloads", &note, |ui| {
                let mut choices = vec![(0, "Keep nothing".to_owned())];
                choices.extend([5, 10, 25, 50, 100].map(|size| (size, format!("Up to {size} GB"))));
                let mut size = cx.store.settings.cache_gigabytes;
                if dropdown(ui, "Space for downloads", &mut size, &choices) {
                    cx.store
                        .configure(|settings| settings.cache_gigabytes = size);
                    self.measure(cx, Some(u64::from(size) * 1_000_000_000));
                }
                if self.bytes > 0 {
                    ui.add_space(8.0);
                    if ui.add(Button::quiet("Delete all")).clicked() {
                        self.measure(cx, Some(0));
                        let text = "Deleted all downloads".to_owned();
                        cx.actions.push(Action::Say(text, None));
                    }
                }
            });
            let note = "While you watch, others get what you have already loaded";
            setting(ui, "Upload", note, |ui| {
                let mut choices = vec![(0, "No limit".to_owned())];
                choices.extend([50, 200, 500, 1000, 5000].map(|speed| {
                    let text = if speed < 1000 {
                        format!("{speed} kB/s")
                    } else {
                        format!("{} MB/s", speed / 1000)
                    };
                    (speed, text)
                }));
                let mut speed = cx.store.settings.upload_kilobytes;
                if dropdown(ui, "Upload", &mut speed, &choices) {
                    cx.store
                        .configure(|settings| settings.upload_kilobytes = speed);
                }
            });
        });
        ui.add_space(12.0);
        text(
            ui,
            "Everyone who shares a torrent can see the internet address of the others, yours included",
            Type::SMALL,
            SECONDARY,
        );
    }

    fn about(&self, ui: &mut Ui) {
        section(ui, "About");
        let video = match &self.obstacle {
            Some(obstacle) => format!("No video in this window: {obstacle}"),
            None => "Video by mpv".to_owned(),
        };
        page::card(ui, |ui| {
            ui.add_space(16.0);
            for line in [
                concat!("sonion ", env!("CARGO_PKG_VERSION")),
                &format!(
                    "{video}, torrents by rqbit, set in Manrope and Space Grotesk, icons by Lucide"
                ),
                "sonion has nothing to do with Stremio, and does not come with any movies",
            ] {
                text(ui, line, Type::SMALL, SECONDARY);
                ui.add_space(4.0);
            }
            if let Some(folder) = &self.licenses {
                ui.add_space(8.0);
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), CONTROL), Sense::hover());
                // The label starts where the lines do, so the button reaches out a little.
                let row = row.translate(vec2(-16.0, 0.0));
                let clicked = page::place(ui, row, Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Button::quiet("Show licenses")).clicked()
                });
                if clicked && let Err(err) = Command::new("explorer").arg(folder).spawn() {
                    tracing::warn!("cannot show {}: {err}", folder.display());
                }
            }
            ui.add_space(12.0);
        });
    }
}

fn languages(ui: &mut Ui, cx: &mut Cx<'_>) {
    section(ui, "Languages");
    let named = |first: &str| -> Vec<(String, String)> {
        std::iter::once((String::new(), first.to_owned()))
            .chain(
                LANGUAGES
                    .iter()
                    .map(|language| (language.code.to_owned(), language.name.to_owned())),
            )
            .collect()
    };
    page::card(ui, |ui| {
        setting(ui, "Sound", "Picked when a file has more than one", |ui| {
            let mut language = cx.store.settings.audio_language.clone();
            if dropdown(ui, "Sound", &mut language, &named("As in the file")) {
                cx.store
                    .configure(|settings| settings.audio_language = language);
            }
        });
        let note = "Turned on by themselves, from the file or from your add-ons";
        setting(ui, "Subtitles", note, |ui| {
            let mut language = cx.store.settings.subtitle_language.clone();
            if dropdown(ui, "Subtitles", &mut language, &named("Off")) {
                cx.store
                    .configure(|settings| settings.subtitle_language = language);
            }
        });
        setting(
            ui,
            "Size of subtitles",
            "Also in the player, under the subtitles",
            |ui| {
                let mut scale = cx.store.settings.subtitle_scale;
                if segments(ui, "Size of subtitles", &mut scale, &SCALES) {
                    cx.store
                        .configure(|settings| settings.subtitle_scale = scale);
                }
            },
        );
    });
}

/// Sizes of subtitles, compared to what mpv finds normal.
pub const SCALES: [(f32, &str); 3] = [(0.8, "Small"), (1.0, "Normal"), (1.3, "Large")];

fn keys(ui: &mut Ui) {
    section(ui, "Keys in the player");
    page::card(ui, |ui| {
        ui.add_space(8.0);
        // Two columns, read downwards.
        let half = KEYS.len().div_ceil(2);
        let width = (ui.available_width() - 48.0) / 2.0;
        for (index, line) in (0..half).enumerate() {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
            for (column, key) in [KEYS.get(line), KEYS.get(line + half)]
                .into_iter()
                .enumerate()
            {
                let Some((caps, what)) = key else { continue };
                let left = if column == 0 {
                    row.left()
                } else {
                    row.right() - width
                };
                let cell = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()));
                let galley = layout(ui, what, Type::BODY, TEXT, width - 80.0, 1);
                let top = cell.center().y - galley.size().y / 2.0;
                ui.painter().galley(pos2(cell.left(), top), galley, TEXT);
                let mut right = cell.right();
                for cap in caps.iter().rev() {
                    right = keycap(ui, pos2(right, cell.center().y), cap).left() - 4.0;
                }
                if index + 1 < half {
                    hairline(ui, cell.x_range().into(), cell.bottom() - 0.5);
                }
            }
        }
        ui.add_space(8.0);
    });
}

/// A line with what it is about on the left and the control on the right.
fn setting(ui: &mut Ui, name: &str, note: &str, control: impl FnOnce(&mut Ui)) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let title = layout(ui, name, Type::STRONG, TEXT, row.width() * 0.6, 1);
    ui.painter().galley(row.min + vec2(0.0, 12.0), title, TEXT);
    let note = layout(ui, note, Type::SMALL, SECONDARY, row.width() * 0.66, 1);
    ui.painter()
        .galley(row.min + vec2(0.0, 32.0), note, SECONDARY);
    page::place_right(ui, row, control);
    if !page::is_first(ui, row) {
        hairline(ui, row.x_range().into(), row.top() - 0.5);
    }
}
