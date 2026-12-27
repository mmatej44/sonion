//! My List, and the other lists the user made.

use eframe::egui::{Id, Key, Ui};

use super::{
    Action, Cx, Destination,
    icons::Icon,
    page,
    tiles::{self, Stage, Tile},
    widgets::{Button, field, icon_button, notice, pill},
};
use crate::{
    addon::PosterShape,
    store::{MY_LIST, Saved},
};

#[derive(Default)]
pub struct ListPage {
    /// The name of the open list. Nothing for the one that is always there.
    open: Option<String>,
    /// The name of a new list while it is typed.
    draft: Option<String>,
}

impl ListPage {
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        // It may have been removed, or be back.
        if let Some(open) = &self.open
            && !cx.store.lists.iter().any(|list| list.name == *open)
        {
            self.open = None;
        }
        page::scroll(ui, |ui| {
            let line = page::choices(ui, 60.0, |ui| self.lists(ui, cx));
            if let Some(open) = self.open.clone() {
                page::place_right(ui, line, |ui| {
                    if icon_button(ui, Icon::Trash, "Remove this list").clicked() {
                        cx.actions.push(Action::RemoveList(open));
                    }
                });
            }
            ui.add_space(28.0);

            let store = &*cx.store;
            let titles: &[Saved] = match &self.open {
                Some(open) => store
                    .lists
                    .iter()
                    .find(|list| list.name == *open)
                    .map_or(&[], |list| &list.titles),
                None => &store.library,
            };
            if titles.is_empty() {
                let name = self.open.as_deref().unwrap_or(MY_LIST);
                let title = format!("Nothing on {name} yet");
                let body =
                    "Add a movie or series from its page, or with a right click on its poster";
                if notice(ui, &title, body, Some(Button::secondary("Browse movies"))) {
                    cx.actions.push(Action::Go(Destination::Movies));
                }
                return;
            }
            let first = Tile::Title(&titles[0].title);
            if let Some(url) = first.still().or(first.poster()) {
                cx.ambient.follow(url);
            }
            let mut stage = Stage {
                store,
                images: cx.images,
                actions: cx.actions,
            };
            let group = Id::unique(("list", &self.open));
            let shape = PosterShape::Landscape;
            tiles::grid(ui, &mut stage, group, shape, titles.len(), |index| {
                Tile::Title(&titles[index].title)
            });
            ui.add_space(24.0);
        });
    }

    /// A pill for each list, and one to make another.
    fn lists(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        ui.spacing_mut().item_spacing = eframe::egui::vec2(8.0, 8.0);
        if pill(ui, MY_LIST, None, self.open.is_none()).clicked() {
            self.open = None;
        }
        for list in &cx.store.lists {
            let is_open = self.open.as_deref() == Some(&list.name);
            if pill(ui, &list.name, None, is_open).clicked() {
                self.open = Some(list.name.clone());
            }
        }
        let id = Id::unique("new list");
        let Some(draft) = &mut self.draft else {
            if pill(ui, "New list", Some(Icon::Plus), false).clicked() {
                self.draft = Some(String::new());
                ui.memory_mut(|memory| memory.request_focus(id));
            }
            return;
        };
        let response = field(ui, id, draft, "Name of the list", None, 220.0);
        let (enter, escape) = ui.input(|input| {
            (
                input.key_pressed(Key::Enter),
                input.key_pressed(Key::Escape),
            )
        });
        if response.lost_focus() && enter {
            let name = draft.trim().to_owned();
            if cx.store.add_list(&name) {
                self.open = Some(name);
                self.draft = None;
            } else if name.is_empty() {
                self.draft = None;
            } else {
                let text = format!("There already is a list called {name}");
                cx.actions.push(Action::Say(text, None));
                ui.memory_mut(|memory| memory.request_focus(id));
            }
        } else if response.lost_focus() && (escape || draft.trim().is_empty()) {
            self.draft = None;
        }
    }
}
