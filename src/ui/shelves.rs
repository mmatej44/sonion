//! Catalogs that were opened. Going back to one shows it right away.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use crate::{
    addon::{
        Catalog, Meta,
        client::{Page, Problem},
    },
    work::{Load, Work},
};

/// After this long a catalog is fetched again when it is opened.
const FRESH: Duration = Duration::from_secs(2 * 60 * 60);

/// A catalog with everything that was loaded of it so far.
pub struct Shelf {
    pub metas: Vec<Meta>,
    pub problem: Option<Problem>,
    addon: String,
    catalog: Catalog,
    genre: Option<String>,
    search: Option<String>,
    seen: HashSet<String>,
    /// How many titles came so far, which is where the next page starts.
    offset: usize,
    next: Option<Load<Page>>,
    is_complete: bool,
    opened: Instant,
}

impl Shelf {
    pub fn open(
        work: &Work,
        addon: &str,
        catalog: &Catalog,
        genre: Option<&str>,
        search: Option<&str>,
    ) -> Self {
        // Some catalogs insist on a genre, and list the usual one first.
        let genre = genre.map(str::to_owned).or_else(|| {
            catalog
                .genres()
                .first()
                .filter(|_| catalog.needs_genre())
                .cloned()
        });
        let mut shelf = Self {
            metas: Vec::new(),
            problem: None,
            addon: addon.to_owned(),
            catalog: catalog.clone(),
            genre,
            search: search.map(str::to_owned),
            seen: HashSet::new(),
            offset: 0,
            next: None,
            is_complete: false,
            opened: Instant::now(),
        };
        shelf.more(work);
        shelf
    }

    /// Asks for the next page, unless there is none or it is already on its way.
    pub fn more(&mut self, work: &Work) {
        if self.is_complete || self.next.is_some() || self.problem.is_some() {
            return;
        }
        let mut extra = Vec::new();
        if let Some(search) = &self.search {
            extra.push(("search", search.clone()));
        }
        if let Some(genre) = &self.genre {
            extra.push(("genre", genre.clone()));
        }
        if self.offset > 0 {
            extra.push(("skip", self.offset.to_string()));
        }
        let client = work.client.clone();
        let (addon, catalog) = (self.addon.clone(), self.catalog.clone());
        self.next = Some(
            work.spawner
                .load(async move { client.catalog(&addon, &catalog, &extra).await }),
        );
    }

    pub fn retry(&mut self, work: &Work) {
        self.problem = None;
        self.more(work);
    }

    /// Takes in what arrived.
    pub fn check(&mut self) {
        let Some(next) = &mut self.next else { return };
        if !next.check() {
            return;
        }
        match self.next.take() {
            Some(Load::Ready(page)) => self.add(page),
            Some(Load::Failed(problem)) => self.problem = Some(problem),
            _ => {}
        }
    }

    fn add(&mut self, page: Page) {
        self.offset += page.metas.len();
        let before = self.metas.len();
        for meta in page.metas {
            if self.seen.insert(meta.id.clone()) {
                self.metas.push(meta);
            }
        }
        // Add-ons that ignore the offset send the first page over and over.
        self.is_complete = self.metas.len() == before || !self.catalog.has_pages();
    }

    pub fn is_loading(&self) -> bool {
        self.next.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    addon: String,
    kind: String,
    catalog: String,
    genre: Option<String>,
}

impl Key {
    fn new(addon: &str, catalog: &Catalog, genre: Option<&str>) -> Self {
        Self {
            addon: addon.to_owned(),
            kind: catalog.kind.clone(),
            catalog: catalog.id.clone(),
            genre: genre.map(str::to_owned),
        }
    }
}

#[derive(Default)]
pub struct Shelves {
    open: HashMap<Key, Shelf>,
}

impl Shelves {
    pub fn get(
        &mut self,
        work: &Work,
        addon: &str,
        catalog: &Catalog,
        genre: Option<&str>,
    ) -> &mut Shelf {
        let key = Key::new(addon, catalog, genre);
        let shelf = self
            .open
            .entry(key)
            .or_insert_with(|| Shelf::open(work, addon, catalog, genre, None));
        shelf.check();
        shelf
    }

    /// A catalog that was opened before, without asking for anything.
    pub fn known(&self, addon: &str, catalog: &Catalog, genre: Option<&str>) -> Option<&Shelf> {
        self.open.get(&Key::new(addon, catalog, genre))
    }

    /// Forgets catalogs that may have changed by now. Call it between pages.
    pub fn forget_old(&mut self) {
        self.open.retain(|_, shelf| shelf.opened.elapsed() < FRESH);
    }

    /// Forgets the catalogs of an add-on, after it was set up again or failed.
    pub fn forget(&mut self, addon: &str) {
        self.open.retain(|key, _| key.addon != addon);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use eframe::egui;

    use super::*;
    use crate::torrent::Engine;

    fn page(ids: &[&str]) -> Page {
        Page {
            metas: ids
                .iter()
                .map(|id| Meta {
                    id: (*id).into(),
                    ..Meta::default()
                })
                .collect(),
        }
    }

    #[test]
    fn pages_add_up_without_repeats() {
        let work = Work::new(&egui::Context::default(), Engine::new(PathBuf::new())).expect("work");
        let catalog: Catalog =
            serde_json::from_str(r#"{"type":"movie","id":"top","extra":[{"name":"skip"}]}"#)
                .expect("catalog");
        // Port 9 answers nothing, and nothing here waits for it.
        let mut shelf = Shelf::open(
            &work,
            "http://127.0.0.1:9/manifest.json",
            &catalog,
            None,
            None,
        );
        assert!(shelf.is_loading());
        shelf.add(page(&["a", "b"]));
        shelf.add(page(&["b", "c"]));
        assert_eq!(shelf.metas.len(), 3);
        assert_eq!(shelf.offset, 4);
        assert!(!shelf.is_complete);
        shelf.add(page(&["b", "c"]));
        assert!(shelf.is_complete);
    }
}
