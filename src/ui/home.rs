//! Where the app starts: one large picture, what was left unfinished, and lines of titles.

use eframe::egui::{Id, Sense, Ui, vec2};

use super::{
    Action, Cx, Destination,
    hero::{self, Hero, Pick},
    icons::Icon,
    page,
    strip::{self, Strip},
    theme::{CARD, CARD_RADIUS, SECONDARY, TEXT, TOP, Type},
    tiles::{self, GAP, Stage, Tile},
    widgets::{Button, notice, section, write},
};
use crate::{
    addon::{Catalog, PosterShape, manifest::kind_single},
    store::{Store, Title},
};

/// How many titles the large card goes through.
const PICKS: usize = 5;
/// Between two lines of titles.
const APART: f32 = 40.0;

#[derive(Default)]
pub struct HomePage {
    hero: Hero,
}

impl HomePage {
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let window = ui.max_rect().size();
        page::scroll(ui, |ui| {
            let charts = charts(cx.store);
            let picks = picks(cx, &charts);
            let height = hero::height(window, ui.available_width(), TOP);
            self.hero.show(ui, cx, &picks, height);
            ui.add_space(APART - 4.0);

            let has_streams = |store: &Store| {
                let mut addons = store.addons.iter();
                addons.any(|addon| addon.manifest.provides("stream"))
            };
            if !has_streams(cx.store) {
                invitation(ui, cx);
                ui.add_space(APART);
            }
            unfinished(ui, cx);

            let lists: Vec<_> = browsable(cx.store).collect();
            for (addon, catalog) in &lists {
                let is_chart = charts.contains(&(addon.clone(), catalog.clone()));
                shelf(ui, cx, addon, catalog, is_chart);
            }
        });
    }
}

/// Every catalog that can be shown as a list, with the address of its add-on.
pub fn browsable(store: &Store) -> impl Iterator<Item = (String, Catalog)> + '_ {
    store.addons.iter().flat_map(|addon| {
        let catalogs = addon.manifest.catalogs.iter();
        catalogs
            .filter(|catalog| catalog.is_browsable())
            .map(|catalog| (addon.url.clone(), catalog.clone()))
    })
}

/// The first list of movies and the first of series, which is where the large card looks.
fn charts(store: &Store) -> Vec<(String, Catalog)> {
    ["movie", "series"]
        .into_iter()
        .filter_map(|kind| browsable(store).find(|(_, catalog)| catalog.kind == kind))
        .collect()
}

/// Whether the order of a list says something about its titles.
fn is_ranking(catalog: &Catalog) -> bool {
    let name = catalog.name.as_deref().unwrap_or_default().to_lowercase();
    ["popular", "top", "trending", "best"]
        .iter()
        .any(|word| name.contains(word))
}

/// The first titles of the charts, taking turns.
fn picks(cx: &mut Cx<'_>, charts: &[(String, Catalog)]) -> Vec<Pick> {
    let mut lists: Vec<Vec<Pick>> = Vec::new();
    for (addon, catalog) in charts {
        let list = catalog.title().to_lowercase();
        let is_ranking = is_ranking(catalog);
        let shelf = cx.shelves.get(cx.work, addon, catalog, None);
        let picks = shelf
            .metas
            .iter()
            .enumerate()
            .filter(|(_, meta)| meta.background.is_some())
            .take(PICKS)
            .map(|(index, meta)| Pick {
                title: Title::from(meta),
                place: if is_ranking {
                    format!("#{} in {list}", index + 1)
                } else {
                    catalog.title()
                },
                facts: meta
                    .released
                    .iter()
                    .chain([&kind_single(&meta.kind)])
                    .chain(meta.genres.iter().take(2))
                    .cloned()
                    .collect(),
                about: meta.description.clone(),
            })
            .collect();
        lists.push(picks);
    }
    let mut lists: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
    let mut picks = Vec::new();
    while picks.len() < PICKS {
        let before = picks.len();
        for list in &mut lists {
            picks.extend(list.next());
        }
        if picks.len() == before {
            break;
        }
    }
    picks.truncate(PICKS);
    picks
}

/// Shown until there is an add-on that finds streams.
fn invitation(ui: &mut Ui, cx: &mut Cx<'_>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 88.0), Sense::hover());
    ui.painter().rect_filled(rect, CARD_RADIUS, CARD);
    let inside = rect.shrink2(vec2(24.0, 20.0));
    write(
        ui,
        inside.min + vec2(0.0, 2.0),
        "Nothing here finds streams yet",
        Type::STRONG,
        TEXT,
    );
    write(
        ui,
        inside.min + vec2(0.0, 26.0),
        "Catalogs and subtitles are ready. Streams come from other add-ons, added by their link.",
        Type::SMALL,
        SECONDARY,
    );
    page::place_right(ui, inside, |ui| {
        let button = Button::secondary("Find an add-on").icon(Icon::Plus);
        if ui.add(button).clicked() {
            cx.actions.push(Action::Go(Destination::Addons(None)));
        }
    });
}

/// What was begun and not watched to the end.
fn unfinished(ui: &mut Ui, cx: &mut Cx<'_>) {
    let titles = &cx.store.history.unfinished;
    if titles.is_empty() {
        return;
    }
    let shape = PosterShape::Landscape;
    let width = tiles::columns(ui.available_width(), shape).1;
    let id = Id::unique("unfinished");
    let mut stage = Stage {
        store: cx.store,
        images: cx.images,
        actions: cx.actions,
    };
    let strip = Strip {
        id,
        title: "Continue watching",
        has_all: false,
        count: titles.len(),
        cell: vec2(width, tiles::tile_height(width, shape)),
        gap: GAP,
    };
    strip.show(ui, |ui, index, rect| {
        let tile = Tile::Unfinished(&titles[index]);
        tiles::paint(ui, &mut stage, id, rect, shape, tile)
    });
    ui.add_space(APART);
}

/// The beginning of a catalog.
fn shelf(ui: &mut Ui, cx: &mut Cx<'_>, addon: &str, catalog: &Catalog, is_chart: bool) {
    let has_numbers = is_chart && is_ranking(catalog);
    let title = if has_numbers {
        format!("Top 10 in {}", catalog.title().to_lowercase())
    } else {
        catalog.title()
    };
    line(ui, cx, addon, catalog, None, &title, has_numbers);
}

/// A strip with the titles of a catalog. They are asked for once it is about to be seen.
pub fn line(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    addon: &str,
    catalog: &Catalog,
    genre: Option<&str>,
    title: &str,
    has_numbers: bool,
) {
    let width = ui.available_width();
    let guess = tiles::columns(width, PosterShape::Poster).1;
    let guess = strip::HEAD + tiles::tile_height(guess, PosterShape::Poster) + APART;
    if !strip::is_near(ui, guess) {
        ui.add_space(guess);
        return;
    }
    let shelf = cx.shelves.get(cx.work, addon, catalog, genre);
    if shelf.metas.is_empty() && !shelf.is_loading() && shelf.problem.is_none() {
        return;
    }
    if let Some(problem) = shelf.problem.clone().filter(|_| shelf.metas.is_empty()) {
        section(ui, title);
        let retry = Button::secondary("Try again");
        if notice(
            ui,
            &problem.0,
            "The rest of the page still works",
            Some(retry),
        ) {
            shelf.retry(cx.work);
        }
        ui.add_space(APART);
        return;
    }

    let shape = shelf
        .metas
        .first()
        .map_or(PosterShape::Poster, |meta| meta.shape);
    let tile = tiles::columns(width, shape).1;
    let height = tiles::tile_height(tile, shape);
    // The numbers stand next to their posters.
    let before = if has_numbers {
        (tile * 0.5).round()
    } else {
        0.0
    };
    let is_waiting = shelf.metas.is_empty();
    let count = match (is_waiting, has_numbers) {
        (true, _) => 10,
        (false, true) => shelf.metas.len().min(10),
        (false, false) => shelf.metas.len(),
    };
    let id = Id::unique((addon, &catalog.kind, &catalog.id, genre));
    let mut stage = Stage {
        store: cx.store,
        images: cx.images,
        actions: cx.actions,
    };
    let strip = Strip {
        id,
        title,
        has_all: !is_waiting && shelf.metas.len() > 1,
        count,
        cell: vec2(before + tile, height),
        gap: GAP,
    };
    let strolled = strip.show(ui, |ui, index, rect| {
        let place = rect.with_min_x(rect.left() + before);
        let art = place.with_max_y(place.bottom() - tiles::CAPTION);
        if has_numbers {
            tiles::numeral(ui, art, rect.left(), index + 1);
        }
        match shelf.metas.get(index) {
            Some(meta) => tiles::paint(ui, &mut stage, id, place, shape, Tile::Meta(meta)),
            None => {
                super::widgets::placeholder(ui, art, super::theme::RADIUS);
                false
            }
        }
    });
    if strolled.wants_all {
        cx.actions.push(Action::Go(Destination::Catalog {
            addon: addon.to_owned(),
            catalog: catalog.clone(),
            genre: genre.map(str::to_owned),
        }));
    }
    if !has_numbers && strolled.ahead < 4 {
        shelf.more(cx.work);
    }
    ui.add_space(APART);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::default_addons;

    #[test]
    fn only_rankings_have_numbers() {
        let addons = default_addons();
        let named = |id: &str| {
            let mut catalogs = addons.iter().flat_map(|addon| &addon.manifest.catalogs);
            catalogs
                .find(|catalog| catalog.id == id)
                .expect("a catalog")
        };
        assert!(is_ranking(named("top")));
        assert!(!is_ranking(named("year")));
        assert!(!is_ranking(named("imdbRating")));
    }
}
