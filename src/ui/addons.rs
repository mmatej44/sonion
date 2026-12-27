//! Which add-ons there are, what each of them delivers, and where to get more.

use eframe::egui::{
    Align2, Color32, Id, Key, OpenUrl, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
    pos2, vec2,
};

use super::{
    Action, Cx,
    icons::Icon,
    page,
    theme::{CARD, CONTROL, HAIRLINE, MUTED, NEGATIVE, RADIUS, SECONDARY, TEXT, Type},
    widgets::{
        Button, choice, field, hairline, icon_button, layout, menu_right, notice, section, segments,
    },
};
use crate::{
    addon::{
        Catalog, Manifest,
        client::{Listed, Problem, configure_url, host_of, manifest_url},
    },
    images::{Fit, Shown},
    store::{Addon, Installed},
    work::Load,
};

/// Wider than this, names and what belongs to them drift apart.
const WIDTH: f32 = 1000.0;
const ROW: f32 = 64.0;
const LOGO: f32 = 40.0;
/// Where names start, behind the logo.
const LABEL: f32 = LOGO + 16.0;
const SOCKET: f32 = 80.0;

/// What add-ons deliver, by the names of the protocol and of the table.
const SOCKETS: [(&str, &str); 4] = [
    ("catalog", "Catalogs"),
    ("meta", "Details"),
    ("stream", "Streams"),
    ("subtitles", "Subtitles"),
];

/// The add-on that knows the other ones.
const DIRECTORY: &str = "https://v3-cinemeta.strem.io/manifest.json";

pub struct AddonsPage {
    link: String,
    /// Whether the link was opened somewhere else, such as in the browser.
    is_sent: bool,
    /// Whether Enter should add the link without a click into the field first.
    wants_focus: bool,
    /// The add-on that is being fetched before it gets installed.
    asked: Option<Asked>,
    problem: Option<Problem>,
    /// An add-on that only works once it was set up in the browser.
    unfinished: Option<(String, String)>,
    directory: Option<Load<Vec<Listed>>>,
    filter: String,
    /// Only shows add-ons that deliver this.
    offer: Option<&'static str>,
}

struct Asked {
    url: String,
    load: Load<Manifest>,
    /// Whether the link was typed, or the add-on picked from the directory.
    is_typed: bool,
}

impl AddonsPage {
    /// Opens the page, with a link that came from outside already filled in.
    pub fn new(cx: &Cx<'_>, link: Option<String>) -> Self {
        let has_streams = has_streams(cx);
        Self {
            is_sent: link.is_some(),
            wants_focus: link.is_some(),
            link: link.unwrap_or_default(),
            asked: None,
            problem: None,
            unfinished: None,
            directory: None,
            filter: String::new(),
            // What is missing comes first.
            offer: (!has_streams).then_some("stream"),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        self.check(cx);
        page::scroll(ui, |ui| {
            ui.set_max_width(ui.available_width().min(WIDTH));
            page::heading(ui, "Add-ons", None);
            self.form(ui, cx);
            installed(ui, cx);
            ui.add_space(48.0);
            self.more(ui, cx);
            ui.add_space(40.0);
        });
    }

    fn check(&mut self, cx: &mut Cx<'_>) {
        if let Some(asked) = &mut self.asked
            && asked.load.check()
            && let Some(asked) = self.asked.take()
        {
            match asked.load {
                Load::Ready(manifest) => self.install(cx, asked.url, manifest, asked.is_typed),
                Load::Failed(problem) if asked.is_typed => self.problem = Some(problem),
                Load::Failed(problem) => cx.actions.push(Action::Say(problem.0, None)),
                Load::Waiting(_) => {}
            }
        }
        if let Some(directory) = &mut self.directory {
            directory.check();
        }
    }

    fn install(&mut self, cx: &mut Cx<'_>, url: String, manifest: Manifest, is_typed: bool) {
        let name = manifest.name.clone();
        if manifest.behavior_hints.configuration_required {
            self.unfinished = Some((name, configure_url(&url)));
            return;
        }
        if is_typed {
            self.link.clear();
        }
        cx.shelves.forget(&url);
        let addon = Addon {
            url: url.clone(),
            manifest,
        };
        let action = match cx.store.install(addon) {
            Installed::New => {
                let undo = Box::new(Action::Remove(url));
                Action::Say(format!("Added {name}"), Some(undo))
            }
            Installed::Replaced => Action::Say(format!("Updated {name}"), None),
        };
        cx.actions.push(action);
    }

    fn ask(&mut self, cx: &Cx<'_>, url: String, is_typed: bool) {
        let (client, address) = (cx.work.client.clone(), url.clone());
        self.problem = None;
        self.unfinished = None;
        self.is_sent = false;
        self.asked = Some(Asked {
            url,
            load: cx
                .work
                .spawner
                .load(async move { client.manifest(&address).await }),
            is_typed,
        });
    }

    /// A line to paste a link into, and what came of it.
    fn form(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let is_busy = self.asked.as_ref().is_some_and(|asked| asked.is_typed);
        let mut submitted = false;
        let id = Id::unique("add-on link");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let width = (ui.available_width() - 72.0).min(560.0);
            let hint = "Paste the link of an add-on";
            if std::mem::take(&mut self.wants_focus) {
                ui.memory_mut(|memory| memory.request_focus(id));
            }
            let response = field(ui, id, &mut self.link, hint, None, width);
            if response.changed() {
                self.problem = None;
                self.unfinished = None;
                self.is_sent = false;
            }
            let entered = response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            let is_ready = !is_busy && !self.link.trim().is_empty();
            let clicked = ui.add(Button::primary("Add").enabled(is_ready)).clicked();
            submitted = is_ready && (clicked || entered);
        });
        if submitted {
            match manifest_url(&self.link) {
                Ok(url) => self.ask(cx, url, true),
                Err(problem) => self.problem = Some(problem),
            }
            // Ready for the next link, or for another try with this one.
            ui.memory_mut(|memory| memory.request_focus(id));
        }

        ui.add_space(8.0);
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        let (text, color) = if let Some(asked) = self.asked.as_ref().filter(|_| is_busy) {
            (format!("Asking {}", host_of(&asked.url)), SECONDARY)
        } else if let Some(problem) = &self.problem {
            (problem.0.clone(), NEGATIVE)
        } else if let Some((name, _)) = &self.unfinished {
            let text = format!("{name} has to be set up first. Its page gives you a new link.");
            (text, SECONDARY)
        } else if self.is_sent {
            // The field shows the end of a long link, and the start is what matters.
            let host = manifest_url(&self.link)
                .map_or_else(|_| "Something".to_owned(), |url| host_of(&url));
            let text =
                format!("{host} was sent here by another program. Add it if you expected that.");
            (text, SECONDARY)
        } else if cx.store.settings.opens_links {
            let text = "Or press Install on the page of the add-on";
            (text.to_owned(), SECONDARY)
        } else {
            let text = "On the page of the add-on, right click Install and copy the link";
            (text.to_owned(), SECONDARY)
        };
        let galley = layout(ui, text, Type::SMALL, color, line.width(), 1);
        let end = line.left() + galley.size().x;
        ui.painter().galley(line.min, galley, color);
        if let Some((_, page)) = &self.unfinished {
            let button = Rect::from_min_size(
                pos2(end + 8.0, line.center().y - CONTROL / 2.0),
                vec2(160.0, CONTROL),
            );
            page::place_right(ui, button, |ui| {
                if ui
                    .add(Button::quiet("Open its page").trailing(Icon::External))
                    .clicked()
                {
                    ui.ctx().open_url(OpenUrl::new_tab(page));
                }
            });
        }
        ui.add_space(28.0);
    }

    /// Add-ons that others made, to install with one click.
    fn more(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        section(ui, "More add-ons");
        let directory = self.directory.get_or_insert_with(|| {
            let client = cx.work.client.clone();
            cx.work
                .spawner
                .load(async move { directory(&client).await })
        });
        let listed = match directory {
            Load::Ready(listed) => listed,
            Load::Failed(problem) => {
                let retry = Button::secondary("Try again");
                if notice(
                    ui,
                    &problem.0,
                    "The list of add-ons comes from Stremio",
                    Some(retry),
                ) {
                    self.directory = None;
                }
                return;
            }
            Load::Waiting(_) => {
                for _ in 0..4 {
                    let (row, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                    ui.painter().rect_filled(logo_place(row), RADIUS, CARD);
                }
                return;
            }
        };

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let id = Id::unique("add-on filter");
            let hint = format!("Search {} add-ons", listed.len());
            field(ui, id, &mut self.filter, &hint, Some(Icon::Search), 240.0);
            let offers = [
                (None, "All"),
                (Some("stream"), "Streams"),
                (Some("subtitles"), "Subtitles"),
                (Some("catalog"), "Catalogs"),
            ];
            segments(ui, "Show", &mut self.offer, &offers);
        });
        ui.add_space(12.0);

        let wanted = self.filter.trim().to_lowercase();
        let offer = self.offer;
        let found: Vec<&Listed> = listed
            .iter()
            .filter(|listed| {
                let manifest = &listed.manifest;
                let says = |text: &str| text.to_lowercase().contains(&wanted);
                offer.is_none_or(|offer| manifest.provides(offer))
                    && (wanted.is_empty()
                        || says(&manifest.name)
                        || manifest.description.as_deref().is_some_and(says))
            })
            .collect();
        if found.is_empty() {
            ui.add_space(12.0);
            notice(
                ui,
                "Nothing fits",
                "Try another word, or show all kinds",
                None,
            );
            return;
        }

        let busy = self.asked.as_ref().map(|asked| asked.url.clone());
        let mut picked = None;
        page::card(ui, |ui| {
            for listed in found {
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                // The list is long, and logos are only fetched for what can be seen.
                if !ui.is_rect_visible(row) {
                    continue;
                }
                if !page::is_first(ui, row) {
                    hairline(ui, row.left() + LABEL..=row.right(), row.top() - 0.5);
                }
                let manifest = &listed.manifest;
                describe(ui, cx, row, manifest, row.right() - 112.0);
                let place = row.with_min_x(row.right() - 112.0);
                let is_installed = cx.store.addons.iter().any(|addon| {
                    addon.url == listed.url
                        || (addon.manifest.id == manifest.id
                            && host_of(&addon.url) == host_of(&listed.url))
                });
                page::place_right(ui, place, |ui| {
                    ui.push_id(&listed.url, |ui| {
                        if is_installed {
                            let galley = layout(ui, "Added", Type::SMALL, SECONDARY, 80.0, 1);
                            let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
                            ui.painter().galley(rect.min, galley, SECONDARY);
                        } else if manifest.behavior_hints.configuration_required {
                            let button = Button::secondary("Set up").trailing(Icon::External);
                            if ui.add(button).clicked() {
                                let page = configure_url(&listed.url);
                                ui.ctx().open_url(OpenUrl::new_tab(page));
                                let text = "Set it up in your browser, then paste its link here";
                                cx.actions.push(Action::Say(text.to_owned(), None));
                            }
                        } else {
                            let is_busy = busy.as_ref() == Some(&listed.url);
                            let button = Button::secondary("Add").enabled(!is_busy);
                            if ui.add(button).clicked() {
                                picked = Some(listed.url.clone());
                            }
                        }
                    });
                });
            }
        });
        if let Some(url) = picked {
            self.ask(cx, url, false);
        }
    }
}

fn has_streams(cx: &Cx<'_>) -> bool {
    cx.store
        .addons
        .iter()
        .any(|addon| addon.manifest.provides("stream"))
}

/// The installed add-ons, with a filled socket for everything they deliver.
fn installed(ui: &mut Ui, cx: &mut Cx<'_>) {
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let title = layout(ui, "Installed", Type::SECTION, TEXT, 200.0, 1);
    ui.painter().galley(head.min, title, TEXT);
    for (index, (_, label)) in SOCKETS.iter().enumerate() {
        let galley = layout(ui, label, Type::META, MUTED, SOCKET, 1);
        let inside = head.shrink2(vec2(page::CARD_SIDE, 0.0));
        let at = pos2(socket_x(inside, index), head.bottom() - 2.0);
        let corner = Align2::CENTER_BOTTOM.anchor_size(at, galley.size()).min;
        ui.painter().galley(corner, galley, MUTED);
    }
    ui.add_space(8.0);

    let count = cx.store.addons.len();
    let mut moved = None;
    page::card(ui, |ui| {
        for (index, addon) in cx.store.addons.clone().iter().enumerate() {
            let (row, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            let manifest = &addon.manifest;
            describe(ui, cx, row, manifest, socket_x(row, 0) - SOCKET / 2.0 - 8.0);

            let mut delivers = Vec::new();
            for (index, (resource, label)) in SOCKETS.iter().enumerate() {
                let center = pos2(socket_x(row, index), row.center().y);
                let is_on = manifest.provides(resource);
                socket(ui, center, is_on);
                if is_on {
                    delivers.push(label.to_lowercase());
                }
            }
            response.widget_info(|| {
                let text = format!("{} delivers {}", manifest.name, delivers.join(", "));
                WidgetInfo::labeled(Role::Label, true, text)
            });

            let place = row.with_min_x(row.right() - CONTROL);
            page::place_right(ui, place, |ui| {
                ui.push_id(&addon.url, |ui| {
                    let name = format!("More about {}", manifest.name);
                    let button = icon_button(ui, Icon::More, &name);
                    menu_right(&button, 200.0, |ui| {
                        if manifest.behavior_hints.configurable
                            && choice(ui, "Change its setup", Some(Icon::Sliders))
                        {
                            let page = configure_url(&addon.url);
                            ui.ctx().open_url(OpenUrl::new_tab(page));
                        }
                        if choice(ui, "Copy its link", Some(Icon::Copy)) {
                            ui.ctx().copy_text(addon.url.clone());
                        }
                        if index > 0 && choice(ui, "Move up", Some(Icon::ArrowUp)) {
                            moved = Some((addon.url.clone(), true));
                        }
                        if index + 1 < count && choice(ui, "Move down", Some(Icon::ArrowDown)) {
                            moved = Some((addon.url.clone(), false));
                        }
                        if choice(ui, "Remove", Some(Icon::Trash)) {
                            cx.actions.push(Action::Remove(addon.url.clone()));
                        }
                    });
                });
            });
            if !page::is_first(ui, row) {
                hairline(ui, row.left() + LABEL..=row.right(), row.top() - 0.5);
            }
        }
    });
    if let Some((url, up)) = moved {
        cx.store.move_addon(&url, up);
    }

    if !has_streams(cx) {
        ui.add_space(24.0);
        let title = "Nothing to play yet";
        let body =
            "None of these add-ons delivers streams. Pick one below, or paste its link above.";
        notice(ui, title, body, None);
    }
}

/// The middle of a column of the table, counted from the right edge.
fn socket_x(row: Rect, index: usize) -> f32 {
    let columns = f32::from(u8::try_from(SOCKETS.len() - index).unwrap_or(1));
    row.right() - CONTROL - 12.0 - columns * SOCKET + SOCKET / 2.0
}

fn socket(ui: &Ui, center: eframe::egui::Pos2, is_on: bool) {
    let painter = ui.painter();
    if is_on {
        painter.circle_filled(center, 4.5, TEXT);
    } else {
        let edge = Stroke::new(1.0, Color32::from_white_alpha(46));
        painter.circle_stroke(center, 4.0, edge);
    }
}

fn logo_place(row: Rect) -> Rect {
    let corner = pos2(row.left(), row.center().y - LOGO / 2.0);
    Rect::from_min_size(corner, Vec2::splat(LOGO))
}

/// Logo, name and description, up to the given edge.
fn describe(ui: &mut Ui, cx: &mut Cx<'_>, row: Rect, manifest: &Manifest, right: f32) {
    let logo = logo_place(row);
    let shown = manifest.logo.as_deref().map_or(Shown::Missing, |url| {
        cx.images.get(ui.ctx(), url, logo.size(), Fit::Contain)
    });
    ui.painter().rect_filled(logo, RADIUS, CARD);
    match shown {
        Shown::Ready(picture) => {
            let scale = (LOGO / picture.size.x).min(LOGO / picture.size.y);
            let place = Rect::from_center_size(logo.center(), picture.size * scale);
            let tint = Color32::WHITE.gamma_multiply(picture.opacity);
            let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().add(
                eframe::egui::epaint::RectShape::filled(place, RADIUS, tint)
                    .with_texture(picture.texture, full),
            );
        }
        Shown::Missing => Icon::Plug.paint(ui.painter(), logo.center(), 18.0, MUTED),
        Shown::Loading => {}
    }
    let edge = Stroke::new(1.0, HAIRLINE);
    ui.painter()
        .rect_stroke(logo, RADIUS, edge, StrokeKind::Inside);

    let left = row.left() + LABEL;
    let width = right - left;
    let name = layout(ui, manifest.name.trim(), Type::STRONG, TEXT, width, 1);
    ui.painter()
        .galley(pos2(left, row.top() + 12.0), name, TEXT);
    let Some(description) = &manifest.description else {
        return;
    };
    // Some descriptions are whole pages, with lines and all.
    let text = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let galley = layout(ui, &text, Type::SMALL, SECONDARY, width, 1);
    let is_cut = galley.elided;
    let place = Rect::from_min_size(pos2(left, row.top() + 32.0), galley.size());
    ui.painter().galley(place.min, galley, SECONDARY);
    if is_cut {
        ui.interact(
            place,
            ui.scope_id().with(("about", &manifest.id)),
            Sense::hover(),
        )
        .on_hover_ui(|ui| {
            ui.set_max_width(360.0);
            let galley = layout(ui, &text, Type::SMALL, TEXT, 360.0, 12);
            let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
            ui.painter().galley(rect.min, galley, TEXT);
        });
    }
}

/// The add-ons Stremio lists, its own ones first.
async fn directory(client: &crate::addon::Client) -> Result<Vec<Listed>, Problem> {
    let catalog = |id: &str| Catalog {
        kind: "all".to_owned(),
        id: id.to_owned(),
        ..Catalog::default()
    };
    let (official, community) = (catalog("official"), catalog("community"));
    let (official, community) = tokio::join!(
        client.directory(DIRECTORY, &official),
        client.directory(DIRECTORY, &community),
    );
    let mut listed = official?;
    listed.extend(community.unwrap_or_default());
    let mut seen = std::collections::HashSet::new();
    listed
        .retain(|listed| !listed.manifest.behavior_hints.adult && seen.insert(listed.url.clone()));
    Ok(listed)
}
