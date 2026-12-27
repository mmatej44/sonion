//! What an add-on says about itself.

use serde::{Deserialize, Serialize};

use super::lenient;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Manifest {
    #[serde(deserialize_with = "lenient::or_default")]
    pub id: String,
    #[serde(deserialize_with = "lenient::or_default")]
    pub name: String,
    #[serde(deserialize_with = "lenient::text")]
    pub version: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    pub description: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    pub logo: Option<String>,
    #[serde(deserialize_with = "lenient::texts")]
    pub types: Vec<String>,
    #[serde(deserialize_with = "lenient::list")]
    pub resources: Vec<Resource>,
    #[serde(deserialize_with = "lenient::texts")]
    pub id_prefixes: Vec<String>,
    #[serde(deserialize_with = "lenient::list")]
    pub catalogs: Vec<Catalog>,
    #[serde(deserialize_with = "lenient::list")]
    pub addon_catalogs: Vec<Catalog>,
    #[serde(deserialize_with = "lenient::or_default")]
    pub behavior_hints: ManifestHints,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ManifestHints {
    #[serde(deserialize_with = "lenient::or_default")]
    pub adult: bool,
    #[serde(deserialize_with = "lenient::or_default")]
    pub p2p: bool,
    #[serde(deserialize_with = "lenient::or_default")]
    pub configurable: bool,
    #[serde(deserialize_with = "lenient::or_default")]
    pub configuration_required: bool,
}

/// Something an add-on can answer. Either a bare name, or a name with its own limits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Resource {
    Name(String),
    #[serde(rename_all = "camelCase")]
    Limited {
        name: String,
        #[serde(default, deserialize_with = "lenient::texts")]
        types: Vec<String>,
        #[serde(default, deserialize_with = "lenient::texts")]
        id_prefixes: Vec<String>,
    },
}

impl Resource {
    pub fn name(&self) -> &str {
        match self {
            Self::Name(name) | Self::Limited { name, .. } => name,
        }
    }
}

/// A list of titles an add-on offers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "RawCatalog", rename_all = "camelCase")]
pub struct Catalog {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    pub name: Option<String>,
    pub extra: Vec<Extra>,
}

/// A parameter of a catalog, such as a genre, a page offset or a search text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Extra {
    #[serde(deserialize_with = "lenient::or_default")]
    pub name: String,
    #[serde(rename = "isRequired", deserialize_with = "lenient::or_default")]
    pub required: bool,
    #[serde(deserialize_with = "lenient::texts")]
    pub options: Vec<String>,
}

/// A catalog as it is written in manifests, where older add-ons spell the extras differently.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawCatalog {
    #[serde(rename = "type", deserialize_with = "lenient::or_default")]
    kind: String,
    #[serde(deserialize_with = "lenient::or_default")]
    id: String,
    #[serde(deserialize_with = "lenient::text")]
    name: Option<String>,
    #[serde(deserialize_with = "lenient::list")]
    extra: Vec<Extra>,
    #[serde(deserialize_with = "lenient::texts")]
    extra_supported: Vec<String>,
    #[serde(deserialize_with = "lenient::texts")]
    extra_required: Vec<String>,
    #[serde(deserialize_with = "lenient::texts")]
    genres: Vec<String>,
}

impl From<RawCatalog> for Catalog {
    fn from(raw: RawCatalog) -> Self {
        let mut extra = raw.extra;
        for name in raw
            .extra_supported
            .into_iter()
            .chain(raw.extra_required.clone())
        {
            if !extra.iter().any(|known| known.name == name) {
                extra.push(Extra {
                    required: raw.extra_required.contains(&name),
                    name,
                    options: Vec::new(),
                });
            }
        }
        if let Some(genre) = extra.iter_mut().find(|extra| extra.name == "genre")
            && genre.options.is_empty()
        {
            genre.options = raw.genres;
        }
        Self {
            kind: raw.kind,
            id: raw.id,
            name: raw.name,
            extra,
        }
    }
}

impl Catalog {
    pub fn extra(&self, name: &str) -> Option<&Extra> {
        self.extra.iter().find(|extra| extra.name == name)
    }

    pub fn genres(&self) -> &[String] {
        self.extra("genre").map_or(&[], |genre| &genre.options)
    }

    /// Whether a genre has to be picked before the catalog answers.
    pub fn needs_genre(&self) -> bool {
        self.extra("genre").is_some_and(|genre| genre.required)
    }

    /// Whether the catalog can be shown as a list, with a genre filled in if it insists on one.
    pub fn is_browsable(&self) -> bool {
        self.extra
            .iter()
            .all(|extra| !extra.required || (extra.name == "genre" && !extra.options.is_empty()))
    }

    pub fn is_searchable(&self) -> bool {
        self.extra("search").is_some()
            && self
                .extra
                .iter()
                .all(|extra| !extra.required || extra.name == "search")
    }

    /// Whether further pages can be asked for with an offset.
    pub fn has_pages(&self) -> bool {
        self.extra("skip").is_some()
    }

    /// A name that reads well next to the catalogs of other add-ons, like "Popular movies".
    pub fn title(&self) -> String {
        let kind = kind_plural(&self.kind);
        let Some(name) = self.name.as_deref() else {
            return kind;
        };
        let lower = name.to_lowercase();
        let says_kind = [
            "movie", "film", "series", "show", "anime", "channel", "tv", "podcast",
        ]
        .iter()
        .any(|word| lower.contains(word));
        if says_kind {
            name.to_owned()
        } else {
            format!("{name} {}", kind.to_lowercase())
        }
    }
}

/// What a single title of a content type is called.
pub fn kind_single(kind: &str) -> String {
    match kind {
        "movie" => "Movie".into(),
        "tv" => "Live TV".into(),
        other => capitalized(other).unwrap_or_else(|| "Title".into()),
    }
}

/// The plural of a content type, for headings.
pub fn kind_plural(kind: &str) -> String {
    match kind {
        "movie" => "Movies".into(),
        "series" => "Series".into(),
        "channel" => "Channels".into(),
        "tv" => "Live TV".into(),
        "anime" => "Anime".into(),
        other => capitalized(other).unwrap_or_else(|| "Titles".into()),
    }
}

fn capitalized(word: &str) -> Option<String> {
    let mut chars = word.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

impl Manifest {
    /// Whether to ask this add-on for `resource` of the given title or episode.
    pub fn answers(&self, resource: &str, kind: &str, id: &str) -> bool {
        self.resources
            .iter()
            .filter(|known| known.name() == resource)
            .any(|known| {
                let (types, prefixes) = match known {
                    Resource::Name(_) => (&self.types, &self.id_prefixes),
                    Resource::Limited {
                        types, id_prefixes, ..
                    } => (
                        if types.is_empty() { &self.types } else { types },
                        if id_prefixes.is_empty() {
                            &self.id_prefixes
                        } else {
                            id_prefixes
                        },
                    ),
                };
                types.iter().any(|known| known == kind)
                    && (prefixes.is_empty() || prefixes.iter().any(|prefix| id.starts_with(prefix)))
            })
    }

    /// Whether the add-on offers `resource` at all.
    pub fn provides(&self, resource: &str) -> bool {
        match resource {
            "catalog" => !self.catalogs.is_empty(),
            other => self.resources.iter().any(|known| known.name() == other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Manifest {
        serde_json::from_str(json).expect("manifest")
    }

    #[test]
    fn reads_cinemeta() {
        let manifest = read(include_str!("../../assets/addons/cinemeta.json"));
        assert_eq!(manifest.name, "Cinemeta");
        assert!(manifest.answers("meta", "movie", "tt1727587"));
        assert!(!manifest.answers("meta", "movie", "kitsu:1"));
        assert!(!manifest.answers("stream", "movie", "tt1727587"));

        let popular = &manifest.catalogs[0];
        assert_eq!(popular.title(), "Popular movies");
        assert!(popular.is_browsable() && popular.is_searchable() && popular.has_pages());
        assert!(popular.genres().contains(&"Animation".to_owned()));
    }

    #[test]
    fn limits_on_a_resource_win_over_the_manifest() {
        let manifest = read(
            r#"{"id":"a","name":"A","types":["movie","series"],"idPrefixes":["tt"],
                "resources":[{"name":"stream","types":["anime"],"idPrefixes":["kitsu"]},"meta"]}"#,
        );
        assert!(manifest.answers("stream", "anime", "kitsu:1"));
        assert!(!manifest.answers("stream", "movie", "tt1"));
        assert!(manifest.answers("meta", "movie", "tt1"));
    }

    #[test]
    fn no_prefixes_means_every_id() {
        let manifest = read(r#"{"id":"a","name":"A","types":["movie"],"resources":["stream"]}"#);
        assert!(manifest.answers("stream", "movie", "anything"));
    }

    #[test]
    fn older_catalogs_keep_their_extras() {
        let catalog: Catalog = serde_json::from_str(
            r#"{"type":"movie","id":"year","name":"New","genres":["2026"],
                "extraSupported":["genre","skip"],"extraRequired":["genre"]}"#,
        )
        .expect("catalog");
        assert!(catalog.needs_genre() && catalog.is_browsable() && !catalog.is_searchable());
        assert_eq!(catalog.genres(), ["2026"]);
    }

    #[test]
    fn a_catalog_that_only_searches_is_not_browsable() {
        let catalog: Catalog = serde_json::from_str(
            r#"{"type":"movie","id":"find","extra":[{"name":"search","isRequired":true}]}"#,
        )
        .expect("catalog");
        assert!(catalog.is_searchable() && !catalog.is_browsable());
    }

    #[test]
    fn survives_wrong_types_and_round_trips() {
        let manifest = read(
            r#"{"id":"a","name":"A","version":2,"description":null,"types":"movie, series",
                "resources":["stream",42,{"nope":1}],"catalogs":null,"behaviorHints":[]}"#,
        );
        assert_eq!(manifest.types, ["movie", "series"]);
        assert_eq!(manifest.resources.len(), 1);
        let saved = serde_json::to_string(&manifest).expect("json");
        assert_eq!(read(&saved), manifest);

        let cinemeta = read(include_str!("../../assets/addons/cinemeta.json"));
        let saved = serde_json::to_string(&cinemeta).expect("json");
        assert_eq!(read(&saved), cinemeta);
    }

    #[test]
    fn titles_do_not_repeat_the_type() {
        let titled = |name: &str| Catalog {
            kind: "movie".into(),
            name: Some(name.into()),
            ..Catalog::default()
        };
        assert_eq!(titled("Popular").title(), "Popular movies");
        assert_eq!(titled("Top Movies").title(), "Top Movies");
        assert_eq!(
            Catalog {
                kind: "series".into(),
                ..Catalog::default()
            }
            .title(),
            "Series"
        );
    }
}
