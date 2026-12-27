//! One catalog, as far as it goes.

use eframe::egui::{Id, Ui};

use super::{
    Cx, page,
    tiles::{self, Stage, Tile},
    widgets::{Button, dropdown, notice},
};
use crate::addon::{Catalog, PosterShape};

pub struct CatalogPage {
    addon: String,
    catalog: Catalog,
    genre: Option<String>,
}

impl CatalogPage {
    pub fn new(addon: String, catalog: Catalog, genre: Option<String>) -> Self {
        let genre = genre.or_else(|| first_genre(&catalog));
        Self {
            addon,
            catalog,
            genre,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let name = cx
            .store
            .addons
            .iter()
            .find(|addon| addon.url == self.addon)
            .map(|addon| format!("from {}", addon.manifest.name));
        page::scroll(ui, |ui| {
            let head = page::heading(ui, &self.catalog.title(), name.as_deref());
            page::place_right(ui, head, |ui| {
                genres(ui, &self.catalog, &mut self.genre);
            });
            titles(ui, cx, &self.addon, &self.catalog, self.genre.as_deref());
        });
    }
}

/// What a catalog starts with that insists on a genre.
pub fn first_genre(catalog: &Catalog) -> Option<String> {
    let genres = catalog.genres().iter();
    genres
        .filter(|_| catalog.needs_genre())
        .take(1)
        .next()
        .cloned()
}

/// A menu with the genres of a catalog, if it has any.
pub fn genres(ui: &mut Ui, catalog: &Catalog, genre: &mut Option<String>) {
    if catalog.genres().is_empty() {
        return;
    }
    let mut choices: Vec<(Option<String>, String)> = Vec::new();
    if !catalog.needs_genre() {
        choices.push((None, "All genres".to_owned()));
    }
    let known = catalog.genres().iter();
    choices.extend(known.map(|genre| (Some(genre.clone()), genre.clone())));
    dropdown(ui, "Genre", genre, &choices);
}

/// Everything in a catalog. Further pages are asked for on the way down.
pub fn titles(ui: &mut Ui, cx: &mut Cx<'_>, addon: &str, catalog: &Catalog, genre: Option<&str>) {
    let shelf = cx.shelves.get(cx.work, addon, catalog, genre);
    let first = shelf.metas.first();
    let shape = first.map_or(PosterShape::Poster, |meta| meta.shape);
    if let Some(url) = first.and_then(|meta| meta.poster.as_deref()) {
        cx.ambient.follow(url);
    }
    if !shelf.metas.is_empty() {
        let mut stage = Stage {
            store: cx.store,
            images: cx.images,
            actions: cx.actions,
        };
        let group = Id::unique(("catalog", addon, &catalog.kind, &catalog.id));
        let count = shelf.metas.len();
        let below = tiles::grid(ui, &mut stage, group, shape, count, |index| {
            Tile::Meta(&shelf.metas[index])
        });
        if below < 3 {
            shelf.more(cx.work);
        }
    } else if shelf.is_loading() {
        tiles::waiting(ui, shape, 3);
    } else if shelf.problem.is_none() {
        notice(ui, "This catalog is empty", "Try another genre", None);
    }
    if let Some(problem) = shelf.problem.clone() {
        ui.add_space(24.0);
        let retry = Button::secondary("Try again");
        if notice(ui, &problem.0, "What is above stays", Some(retry)) {
            shelf.retry(cx.work);
        }
    }
    ui.add_space(24.0);
}
