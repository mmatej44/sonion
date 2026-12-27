//! Movies and TV: every list of one kind, one at a time.

use eframe::egui::Ui;

use super::{
    Action, Cx, Destination, catalog, home, page,
    widgets::{Button, PILLS, notice, pills},
};
use crate::addon::{Catalog, manifest::kind_plural};

pub struct BrowsePage {
    kind: &'static str,
    /// Which list is open, as its add-on and its own id.
    open: Option<(String, String)>,
    genre: Option<String>,
}

impl BrowsePage {
    pub fn new(kind: &'static str) -> Self {
        Self {
            kind,
            open: None,
            genre: None,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let lists: Vec<(String, Catalog)> = home::browsable(cx.store)
            .filter(|(_, catalog)| catalog.kind == self.kind)
            .collect();
        page::scroll(ui, |ui| {
            let is_open = |(addon, catalog): &&(String, Catalog)| {
                let open = self.open.as_ref();
                open.is_some_and(|(url, id)| url == addon && *id == catalog.id)
            };
            // The one that was open may be gone, together with its add-on.
            let Some((addon, catalog)) = lists.iter().find(is_open).or(lists.first()) else {
                nothing(ui, cx, self.kind);
                return;
            };
            let here = Some((addon.clone(), catalog.id.clone()));
            if self.open != here {
                self.open.clone_from(&here);
                self.genre = catalog::first_genre(catalog);
            }

            let choices: Vec<_> = lists
                .iter()
                .map(|(addon, catalog)| {
                    let key = Some((addon.clone(), catalog.id.clone()));
                    (key, label(cx, &lists, addon, catalog))
                })
                .collect();
            // The menu of genres is at the end of the line.
            let line = page::choices(ui, 200.0, |ui| {
                let mut open = here.clone();
                if pills(ui, &mut open, &choices) {
                    self.open = open;
                    let now = lists.iter().find(|(addon, catalog)| {
                        let open = self.open.as_ref();
                        open.is_some_and(|(url, id)| url == addon && *id == catalog.id)
                    });
                    self.genre = now.and_then(|(_, now)| catalog::first_genre(now));
                }
            });
            page::place_right(ui, line, |ui| {
                ui.spacing_mut().interact_size.y = PILLS;
                catalog::genres(ui, catalog, &mut self.genre);
            });
            ui.add_space(28.0);
            if self.open == here {
                catalog::titles(ui, cx, addon, catalog, self.genre.as_deref());
            }
        });
    }
}

/// The name of a list, with its add-on where two are called the same.
fn label(cx: &Cx<'_>, lists: &[(String, Catalog)], addon: &str, catalog: &Catalog) -> String {
    let name = |catalog: &Catalog| {
        let name = catalog.name.clone();
        name.unwrap_or_else(|| kind_plural(&catalog.kind))
    };
    let own = name(catalog);
    let same = lists.iter().filter(|(_, other)| name(other) == own).count();
    let mut addons = cx.store.addons.iter();
    match addons.find(|known| known.url == addon) {
        Some(known) if same > 1 => format!("{own} from {}", known.manifest.name),
        _ => own,
    }
}

/// Shown when no add-on has lists of this kind.
pub fn nothing(ui: &mut Ui, cx: &mut Cx<'_>, kind: &str) {
    let title = format!("No add-on here lists {}", kind_plural(kind).to_lowercase());
    let action = Button::secondary("Find an add-on");
    let body = "Cinemeta does, and is on the list of official add-ons";
    if notice(ui, &title, body, Some(action)) {
        cx.actions.push(Action::Go(Destination::Addons(None)));
    }
}
