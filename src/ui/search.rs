//! Looks a name up in every catalog that can be searched.

use eframe::egui::{self, Id, Ui, vec2};

use super::{
    Cx, page,
    shelves::Shelf,
    strip::Strip,
    tiles::{self, Stage, Tile},
    widgets::{Button, notice, section},
};
use crate::addon::{PosterShape, manifest::kind_plural};

/// How long typing has to pause before add-ons are asked, in seconds.
const PAUSE: f64 = 0.35;

#[derive(Default)]
pub struct SearchPage {
    query: String,
    /// When to ask, while the user is still typing.
    due: Option<f64>,
    /// What the results below are for.
    asked: String,
    results: Vec<Results>,
}

struct Results {
    title: String,
    shelf: Shelf,
    is_open: bool,
}

impl SearchPage {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn ask(&mut self, ctx: &egui::Context, query: &str) {
        if self.query == query {
            return;
        }
        query.clone_into(&mut self.query);
        self.due = Some(ctx.input(|input| input.time) + PAUSE);
    }

    fn start(&mut self, cx: &Cx<'_>) {
        self.due = None;
        self.asked.clone_from(&self.query);
        // Letting go of the old results also stops requests that are still running.
        self.results = cx
            .store
            .addons
            .iter()
            .flat_map(|addon| {
                let catalogs = addon.manifest.catalogs.iter();
                catalogs
                    .filter(|catalog| catalog.is_searchable())
                    .map(move |catalog| (addon, catalog))
            })
            .map(|(addon, catalog)| Results {
                title: format!(
                    "{} from {}",
                    kind_plural(&catalog.kind),
                    addon.manifest.name
                ),
                shelf: Shelf::open(cx.work, &addon.url, catalog, None, Some(&self.asked)),
                is_open: false,
            })
            .collect();
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if let Some(due) = self.due {
            let wait = due - ui.input(|input| input.time);
            if wait <= 0.0 {
                self.start(cx);
            } else {
                #[expect(clippy::cast_possible_truncation, reason = "a short time")]
                ui.ctx().request_repaint_after_secs(wait as f32);
            }
        }

        page::scroll(ui, |ui| {
            page::heading(ui, "Search", Some(&format!("for {}", self.query)));
            let mut found = 0;
            let mut waiting = self.due.is_some();
            for results in &mut self.results {
                let shelf = &mut results.shelf;
                shelf.check();
                found += shelf.metas.len();
                waiting |= shelf.is_loading();
                if shelf.metas.is_empty() {
                    if let Some(problem) = shelf.problem.clone() {
                        section(ui, &results.title);
                        let retry = Button::secondary("Try again");
                        if notice(
                            ui,
                            &problem.0,
                            "Other add-ons may still answer",
                            Some(retry),
                        ) {
                            shelf.retry(cx.work);
                        }
                        ui.add_space(40.0);
                    }
                    continue;
                }

                let shape = shelf.metas[0].shape;
                let (across, width) = tiles::columns(ui.available_width(), shape);
                let mut stage = Stage {
                    store: cx.store,
                    images: cx.images,
                    actions: cx.actions,
                };
                let id = Id::unique(("results", &results.title));
                let count = shelf.metas.len();
                if results.is_open {
                    section(ui, &results.title);
                    tiles::grid(ui, &mut stage, id, shape, count, |index| {
                        Tile::Meta(&shelf.metas[index])
                    });
                } else {
                    let strip = Strip {
                        id,
                        title: &results.title,
                        has_all: count > across,
                        count,
                        cell: vec2(width, tiles::tile_height(width, shape)),
                        gap: tiles::GAP,
                    };
                    let strolled = strip.show(ui, |ui, index, rect| {
                        let tile = Tile::Meta(&shelf.metas[index]);
                        tiles::paint(ui, &mut stage, id, rect, shape, tile)
                    });
                    results.is_open = strolled.wants_all;
                }
                ui.add_space(40.0);
            }

            if found == 0 && waiting {
                tiles::waiting(ui, PosterShape::Poster, 2);
            } else if found == 0 && self.results.is_empty() {
                notice(
                    ui,
                    "No add-on here can search",
                    "Cinemeta can, and is on the list of official add-ons",
                    None,
                );
            } else if found == 0 {
                notice(
                    ui,
                    &format!("Nothing found for {}", self.asked),
                    "Try fewer words, or the original title",
                    None,
                );
            }
        });
    }
}
