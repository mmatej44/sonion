//! Titles and their episodes.

use chrono::{DateTime, Local, TimeDelta, Utc};
use serde::Deserialize;

use super::{lenient, stream::Stream};

/// A film, a series or anything else an add-on lists.
///
/// Catalogs send a short version of this, the details page asks for the full one.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(from = "RawMeta")]
pub struct Meta {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub poster: Option<String>,
    pub shape: PosterShape,
    pub background: Option<String>,
    pub logo: Option<String>,
    pub description: Option<String>,
    /// The year, or the years a series ran.
    pub released: Option<String>,
    /// The day it came out, or its first episode did.
    pub premiere: Option<DateTime<Utc>>,
    pub rating: Option<String>,
    pub minutes: Option<u32>,
    pub genres: Vec<String>,
    pub cast: Vec<String>,
    pub directors: Vec<String>,
    pub videos: Vec<Video>,
    /// A YouTube id.
    pub trailer: Option<String>,
    /// What to ask streams for when the title has no episodes.
    pub default_video: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PosterShape {
    #[default]
    Poster,
    Landscape,
    Square,
}

impl PosterShape {
    /// Width divided by height.
    pub fn ratio(self) -> f32 {
        match self {
            Self::Poster => 2.0 / 3.0,
            Self::Landscape => 16.0 / 9.0,
            Self::Square => 1.0,
        }
    }
}

/// An episode, or a single video of a channel.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(from = "RawVideo")]
pub struct Video {
    pub id: String,
    pub title: Option<String>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub released: Option<DateTime<Utc>>,
    pub overview: Option<String>,
    pub thumbnail: Option<String>,
    /// Some add-ons send the streams along with the episode.
    pub streams: Vec<Stream>,
}

impl Video {
    /// Like `S2 E4`, or nothing for videos outside of seasons.
    pub fn code(&self) -> Option<String> {
        episode_code(self.season, self.episode)
    }

    pub fn is_upcoming(&self) -> bool {
        self.released.is_some_and(|released| released > Utc::now())
    }

    /// Like `21 Jan 2008`.
    pub fn release_day(&self) -> Option<String> {
        let released = self.released?.with_timezone(&Local);
        Some(released.format("%-d %b %Y").to_string())
    }
}

pub fn episode_code(season: Option<i64>, episode: Option<i64>) -> Option<String> {
    match (season, episode) {
        (Some(0), Some(episode)) => Some(format!("Special {episode}")),
        (Some(season), Some(episode)) => Some(format!("S{season} E{episode}")),
        (None, Some(episode)) => Some(format!("E{episode}")),
        _ => None,
    }
}

impl Meta {
    /// The seasons in watching order, with the specials last.
    pub fn seasons(&self) -> Vec<i64> {
        let mut seasons: Vec<i64> = self
            .videos
            .iter()
            .filter_map(|video| video.season)
            .collect();
        seasons.sort_unstable_by_key(|season| if *season == 0 { i64::MAX } else { *season });
        seasons.dedup();
        seasons
    }

    /// The episode that comes after `id`. Specials are never next.
    pub fn after(&self, id: &str) -> Option<&Video> {
        let position = self.videos.iter().position(|video| video.id == id)?;
        self.videos[position + 1..]
            .iter()
            .find(|video| video.season != Some(0))
            .filter(|video| !video.is_upcoming())
    }

    /// Whether it came out within the last two months.
    pub fn is_fresh(&self) -> bool {
        self.premiere.is_some_and(|day| {
            let age = Utc::now() - day;
            age >= TimeDelta::zero() && age < TimeDelta::days(60)
        })
    }

    /// Whether this is watched episode by episode.
    pub fn has_episodes(&self) -> bool {
        !self.videos.is_empty() && self.default_video.is_none()
    }

    /// The id to ask streams for when there are no episodes to pick from.
    pub fn single_video(&self) -> &str {
        self.default_video.as_deref().unwrap_or(&self.id)
    }

    /// Fills gaps from the short version a catalog sent earlier.
    pub fn or(mut self, short: &Self) -> Self {
        fn fill<T: Clone>(slot: &mut Option<T>, other: &Option<T>) {
            if slot.is_none() {
                slot.clone_from(other);
            }
        }
        fill(&mut self.poster, &short.poster);
        fill(&mut self.background, &short.background);
        fill(&mut self.logo, &short.logo);
        fill(&mut self.description, &short.description);
        fill(&mut self.released, &short.released);
        fill(&mut self.premiere, &short.premiere);
        fill(&mut self.rating, &short.rating);
        fill(&mut self.minutes, &short.minutes);
        if self.name.is_empty() {
            self.name.clone_from(&short.name);
        }
        if self.genres.is_empty() {
            self.genres.clone_from(&short.genres);
        }
        self
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawMeta {
    #[serde(deserialize_with = "lenient::text")]
    id: Option<String>,
    #[serde(rename = "type", deserialize_with = "lenient::or_default")]
    kind: String,
    #[serde(deserialize_with = "lenient::text")]
    name: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    poster: Option<String>,
    #[serde(deserialize_with = "lenient::or_default")]
    poster_shape: PosterShape,
    #[serde(deserialize_with = "lenient::text")]
    background: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    logo: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    description: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    release_info: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    year: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    released: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    imdb_rating: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    runtime: Option<String>,
    #[serde(deserialize_with = "lenient::texts")]
    genres: Vec<String>,
    #[serde(deserialize_with = "lenient::texts")]
    genre: Vec<String>,
    #[serde(deserialize_with = "lenient::texts")]
    cast: Vec<String>,
    #[serde(deserialize_with = "lenient::texts")]
    director: Vec<String>,
    #[serde(deserialize_with = "lenient::list")]
    links: Vec<RawLink>,
    #[serde(deserialize_with = "lenient::list")]
    videos: Vec<Video>,
    #[serde(deserialize_with = "lenient::list")]
    trailer_streams: Vec<RawTrailer>,
    #[serde(deserialize_with = "lenient::list")]
    trailers: Vec<RawTrailer>,
    #[serde(deserialize_with = "lenient::or_default")]
    behavior_hints: RawMetaHints,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RawLink {
    #[serde(deserialize_with = "lenient::text")]
    name: Option<String>,
    #[serde(deserialize_with = "lenient::or_default")]
    category: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawTrailer {
    #[serde(deserialize_with = "lenient::text")]
    yt_id: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    source: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawMetaHints {
    #[serde(deserialize_with = "lenient::text")]
    default_video_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawVideo {
    #[serde(deserialize_with = "lenient::text")]
    id: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    title: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    name: Option<String>,
    #[serde(deserialize_with = "lenient::number")]
    season: Option<i64>,
    #[serde(deserialize_with = "lenient::number")]
    episode: Option<i64>,
    #[serde(deserialize_with = "lenient::number")]
    number: Option<i64>,
    #[serde(deserialize_with = "lenient::text")]
    released: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    first_aired: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    overview: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    description: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    thumbnail: Option<String>,
    #[serde(deserialize_with = "lenient::list")]
    streams: Vec<Stream>,
}

impl From<RawMeta> for Meta {
    fn from(raw: RawMeta) -> Self {
        // Newer add-ons only send people and genres as links.
        let linked = |category: &str| -> Vec<String> {
            raw.links
                .iter()
                .filter(|link| link.category.eq_ignore_ascii_case(category))
                .filter_map(|link| link.name.clone())
                .collect()
        };
        let or_linked = |list: Vec<String>, category: &str| {
            if list.is_empty() {
                linked(category)
            } else {
                list
            }
        };

        let mut videos: Vec<Video> = raw
            .videos
            .into_iter()
            .filter(|video| !video.id.is_empty())
            .collect();
        // Specials go last, and a stable sort keeps the add-on's order for everything else.
        videos.sort_by_key(|video| {
            let season = match video.season {
                Some(0) => i64::MAX,
                other => other.unwrap_or(0),
            };
            (season, video.episode.unwrap_or(0))
        });

        let genres = if raw.genres.is_empty() {
            raw.genre
        } else {
            raw.genres
        };
        let trailer = raw
            .trailer_streams
            .iter()
            .chain(&raw.trailers)
            .find_map(|trailer| trailer.yt_id.clone().or_else(|| trailer.source.clone()));

        Self {
            genres: or_linked(genres, "genres"),
            cast: or_linked(raw.cast, "cast"),
            directors: or_linked(raw.director, "directors"),
            id: raw.id.unwrap_or_default(),
            kind: raw.kind,
            name: raw.name.unwrap_or_default(),
            poster: raw.poster,
            shape: raw.poster_shape,
            background: raw.background,
            logo: raw.logo,
            description: raw.description,
            released: raw
                .release_info
                .or(raw.year)
                .map(|years| years.trim_end_matches(['-', '–']).to_owned())
                .filter(|years| !years.is_empty()),
            premiere: raw.released.as_deref().and_then(day),
            rating: raw
                .imdb_rating
                .filter(|rating| rating.parse::<f32>().is_ok_and(|rating| rating > 0.0)),
            minutes: raw.runtime.as_deref().and_then(minutes_from),
            videos,
            trailer,
            default_video: raw.behavior_hints.default_video_id,
        }
    }
}

impl From<RawVideo> for Video {
    fn from(raw: RawVideo) -> Self {
        let released = raw.released.or(raw.first_aired);
        Self {
            id: raw.id.unwrap_or_default(),
            title: raw.title.or(raw.name),
            season: raw.season,
            episode: raw.episode.or(raw.number),
            released: released.as_deref().and_then(day),
            overview: raw.overview.or(raw.description),
            thumbnail: raw.thumbnail,
            streams: raw.streams,
        }
    }
}

fn day(text: &str) -> Option<DateTime<Utc>> {
    let time = DateTime::parse_from_rfc3339(text).ok()?;
    Some(time.with_timezone(&Utc))
}

/// Reads runtimes like `148 min`, `2h 28min`, `1 h 30 m` and `148`.
fn minutes_from(text: &str) -> Option<u32> {
    let (mut hours, mut minutes, mut number) = (0, 0, String::new());
    let mut unit_seen = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        let value: u32 = number.parse().unwrap_or(0);
        number.clear();
        match c.to_ascii_lowercase() {
            'h' => hours = value,
            'm' => minutes = value,
            // Seconds and anything unknown end the part we understand.
            _ => break,
        }
        unit_seen = true;
        while chars.peek().is_some_and(|c| c.is_alphabetic() || *c == '.') {
            chars.next();
        }
    }
    if !unit_seen {
        minutes = number.parse().ok()?;
    }
    let total = hours * 60 + minutes;
    (total > 0).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Reply {
        meta: Meta,
    }

    #[test]
    fn reads_a_film_from_cinemeta() {
        let reply: Reply =
            serde_json::from_str(include_str!("../../tests/fixtures/meta-sintel.json"))
                .expect("meta");
        let meta = reply.meta;
        assert_eq!(
            (meta.name.as_str(), meta.kind.as_str()),
            ("Sintel", "movie")
        );
        assert_eq!(meta.minutes, Some(14));
        assert_eq!(meta.rating.as_deref(), Some("7.6"));
        assert_eq!(meta.directors, ["Colin Levy"]);
        assert_eq!(meta.trailer.as_deref(), Some("ac7KhViaVqc"));
        assert!(!meta.has_episodes());
        assert_eq!(meta.single_video(), "tt1727587");
    }

    #[test]
    fn new_titles_are_new_for_a_while() {
        let came = |days: i64| {
            let day = (Utc::now() - TimeDelta::days(days)).to_rfc3339();
            let json = format!(r#"{{"id":"a","name":"A","released":"{day}"}}"#);
            serde_json::from_str::<Meta>(&json)
                .expect("meta")
                .is_fresh()
        };
        assert!(came(3) && came(58));
        // Not yet out, or out for long.
        assert!(!came(-5) && !came(70));
        assert!(!Meta::default().is_fresh());
    }

    #[test]
    fn a_null_director_does_not_lose_the_series() {
        let meta: Meta = serde_json::from_str(
            r#"{"id":"tt1","type":"series","name":"A","director":null,"imdbRating":8,
                "runtime":null,"year":"2008–","links":[{"name":"Jane Doe","category":"Cast"}]}"#,
        )
        .expect("meta");
        assert_eq!(meta.rating.as_deref(), Some("8"));
        assert_eq!(meta.released.as_deref(), Some("2008"));
        assert_eq!(meta.cast, ["Jane Doe"]);
    }

    #[test]
    fn episodes_run_in_order_with_specials_last() {
        let meta: Meta = serde_json::from_str(
            r#"{"id":"s","type":"series","name":"S","videos":[
                {"id":"s:0:1","season":0,"episode":1,"title":"Making of"},
                {"id":"s:1:2","season":1,"number":2,"name":"Two"},
                {"id":"s:2:1","season":"2","episode":"1"},
                {"id":"s:1:1","season":1,"episode":1,"firstAired":"2008-01-21T05:00:00.000Z"},
                {"title":"no id"}]}"#,
        )
        .expect("meta");
        let ids: Vec<&str> = meta.videos.iter().map(|video| video.id.as_str()).collect();
        assert_eq!(ids, ["s:1:1", "s:1:2", "s:2:1", "s:0:1"]);
        assert_eq!(meta.seasons(), [1, 2, 0]);
        assert_eq!(
            meta.after("s:1:2").map(|video| video.id.as_str()),
            Some("s:2:1")
        );
        assert_eq!(meta.after("s:2:1"), None);
        assert!(meta.has_episodes());
        assert_eq!(meta.videos[1].title.as_deref(), Some("Two"));
        assert_eq!(meta.videos[3].code().as_deref(), Some("Special 1"));
        assert!(meta.videos[0].released.is_some());
    }

    #[test]
    fn unaired_episodes_are_not_next() {
        let meta: Meta = serde_json::from_str(
            r#"{"id":"s","type":"series","name":"S","videos":[
                {"id":"s:1:1","season":1,"episode":1},
                {"id":"s:1:2","season":1,"episode":2,"released":"2999-01-01T00:00:00Z"}]}"#,
        )
        .expect("meta");
        assert!(meta.videos[1].is_upcoming());
        assert_eq!(meta.after("s:1:1"), None);
    }

    #[test]
    fn runtimes_in_every_spelling() {
        assert_eq!(minutes_from("148 min"), Some(148));
        assert_eq!(minutes_from("2h 28min"), Some(148));
        assert_eq!(minutes_from("1 h 30 m"), Some(90));
        assert_eq!(minutes_from("96"), Some(96));
        assert_eq!(minutes_from("2h"), Some(120));
        assert_eq!(minutes_from("N/A"), None);
        assert_eq!(minutes_from("0 min"), None);
    }
}
