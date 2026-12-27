//! Titles by genre, and the lists that are neither movies nor series.

use eframe::egui::Ui;

use super::{Cx, browse, home, page, widgets::pills};
use crate::addon::{Catalog, manifest::kind_plural};

#[derive(Default)]
pub struct DiscoverPage {
    kind: Option<String>,
}

impl DiscoverPage {
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let lists: Vec<(String, Catalog)> = home::browsable(cx.store).collect();
        let mut kinds: Vec<&str> = Vec::new();
        for (_, catalog) in &lists {
            if !kinds.contains(&catalog.kind.as_str()) {
                kinds.push(&catalog.kind);
            }
        }
        page::scroll(ui, |ui| {
            let Some(first) = kinds.first() else {
                browse::nothing(ui, cx, "movie");
                return;
            };
            let known = self.kind.take().filter(|kind| kinds.contains(&&**kind));
            let mut kind = known.unwrap_or_else(|| (*first).to_owned());
            let choices: Vec<_> = kinds
                .iter()
                .map(|kind| {
                    // The same word as in the menu.
                    let label = if *kind == "series" {
                        "TV".to_owned()
                    } else {
                        kind_plural(kind)
                    };
                    ((*kind).to_owned(), label)
                })
                .collect();
            page::choices(ui, 0.0, |ui| {
                pills(ui, &mut kind, &choices);
            });
            ui.add_space(32.0);

            let lists = lists.iter().filter(|(_, catalog)| catalog.kind == kind);
            for (addon, catalog, genre) in lines(lists) {
                let name = genre.map_or_else(|| catalog.title(), str::to_owned);
                // The first line lights the room.
                let shelf = cx.shelves.known(addon, catalog, genre);
                let poster = shelf.and_then(|shelf| shelf.metas.first()?.poster.as_deref());
                if let Some(poster) = poster.filter(|_| ui.min_rect().height() < 200.0) {
                    cx.ambient.follow(poster);
                }
                home::line(ui, cx, addon, catalog, genre, &name, false);
            }
            self.kind = Some(kind);
        });
    }
}

/// A line for every genre of the first list that has some, and one for each list that has none.
fn lines<'a>(
    lists: impl Iterator<Item = &'a (String, Catalog)>,
) -> Vec<(&'a str, &'a Catalog, Option<&'a str>)> {
    let mut lines = Vec::new();
    let mut has_genres = false;
    for (addon, catalog) in lists {
        // Years are no genres, even if a list calls them that.
        let is_genre = |genre: &&String| genre.parse::<u32>().is_err();
        let genres: Vec<&String> = catalog.genres().iter().filter(is_genre).collect();
        if genres.is_empty() {
            if catalog.genres().is_empty() {
                lines.push((addon.as_str(), catalog, None));
            }
        } else if !has_genres {
            has_genres = true;
            lines.extend(
                genres
                    .into_iter()
                    .map(|genre| (addon.as_str(), catalog, Some(genre.as_str()))),
            );
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(json: &str) -> (String, Catalog) {
        let catalog = serde_json::from_str(json).expect("catalog");
        ("https://a.example/manifest.json".to_owned(), catalog)
    }

    #[test]
    fn genres_come_from_one_list_only() {
        let lists = [
            list(
                r#"{"type":"movie","id":"year","extra":[{"name":"genre","options":["2026"],"isRequired":true}]}"#,
            ),
            list(
                r#"{"type":"movie","id":"top","extra":[{"name":"genre","options":["Action","Drama"]}]}"#,
            ),
            list(
                r#"{"type":"movie","id":"rated","extra":[{"name":"genre","options":["Action"]}]}"#,
            ),
            list(r#"{"type":"movie","id":"mine","name":"Mine"}"#),
        ];
        let lines: Vec<_> = lines(lists.iter())
            .into_iter()
            .map(|(_, catalog, genre)| (catalog.id.as_str(), genre))
            .collect();
        assert_eq!(
            lines,
            [
                ("top", Some("Action")),
                ("top", Some("Drama")),
                ("mine", None)
            ]
        );
    }
}
