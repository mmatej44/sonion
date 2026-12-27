//! Streams and subtitles, and which stream to pick when the user does not.

use std::cmp::Reverse;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::{lenient, release::Release};

/// One way to play a title.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "RawStream")]
pub struct Stream {
    pub source: Source,
    pub release: Release,
    /// Streams of different episodes that belong together share this.
    pub group: Option<String>,
    pub file: Option<String>,
    /// OpenSubtitles hash and size of the file, to find subtitles that are in sync.
    pub video_hash: Option<String>,
    pub video_size: Option<u64>,
    /// Headers the server insists on.
    pub headers: Vec<(String, String)>,
    pub subtitles: Vec<Subtitle>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Url(String),
    Torrent(Torrent),
    /// A YouTube id.
    YouTube(String),
    /// A page to open in the browser, or in the app when it is a `stremio://` link.
    External(String),
    /// Archives, Usenet and whatever comes next.
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Torrent {
    /// 40 hexadecimal digits.
    pub hash: String,
    /// Which file to play. Without it, the largest video.
    pub file: Option<usize>,
    pub trackers: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Subtitle {
    #[serde(deserialize_with = "lenient::text")]
    pub id: Option<String>,
    #[serde(deserialize_with = "lenient::or_default")]
    pub url: String,
    #[serde(rename = "lang", deserialize_with = "lenient::or_default")]
    pub language: String,
}

/// What was played before, so that playing goes on with the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Before {
    /// The file, see [`Stream::mark`].
    pub mark: Option<String>,
    /// What streams of the other episodes have in common with it.
    pub group: Option<String>,
}

impl Stream {
    /// Recognizes the same file when the add-ons are asked again. Links may be new by then.
    pub fn mark(&self) -> Option<String> {
        match &self.source {
            Source::Torrent(Torrent { hash, file, .. }) => Some(match file {
                Some(file) => format!("{hash}/{file}"),
                None => hash.clone(),
            }),
            Source::Url(url) => Some(self.file.clone().unwrap_or_else(|| {
                let path = url.split(['?', '#']).next().unwrap_or_default();
                let last = path.rsplit('/').next().unwrap_or_default();
                format!("{} {last}", self.release.name)
            })),
            Source::YouTube(_) | Source::External(_) | Source::Unsupported => None,
        }
    }

    pub fn before(&self) -> Before {
        Before {
            mark: self.mark(),
            group: self.group.clone(),
        }
    }

    /// Whether it plays in the player, rather than in a browser or not at all.
    pub fn is_playable(&self) -> bool {
        matches!(self.source, Source::Url(_) | Source::Torrent(_))
    }

    /// Whether both come from the same place, so that one is no way out if the other fails.
    fn is_from_the_same(&self, other: &Self) -> bool {
        match (&self.source, &other.source) {
            (Source::Torrent(one), Source::Torrent(other)) => one.hash == other.hash,
            (one, other) => one == other,
        }
    }

    /// Whether the picture needs Dolby Vision, which most displays cannot show correctly.
    fn needs_dolby_vision(&self) -> bool {
        self.release.dolby_vision && self.release.hdr.is_none()
    }

    /// How well the stream suits someone who wants `wanted` lines. Higher is better.
    ///
    /// The add-on's own order breaks ties, so its ranking is respected.
    fn rank(&self, wanted: u32, before: &Before) -> impl Ord + use<> {
        let release = &self.release;
        let is_same_file = before.mark.is_some() && self.mark() == before.mark;
        let is_torrent = matches!(self.source, Source::Torrent(_));
        // The next episode of a pack, which is connected already.
        let is_same_torrent = match (&self.source, &before.mark) {
            (Source::Torrent(torrent), Some(mark)) => mark.starts_with(&torrent.hash),
            _ => false,
        };
        // Unknown seeds count as alive, a known zero does not.
        let starts = !is_torrent || release.seeds != Some(0);
        let is_healthy = !is_torrent || release.seeds.is_none_or(|seeds| seeds >= 3);
        let seeds = if is_torrent {
            release.seeds.unwrap_or(0)
        } else {
            0
        };
        let height = release.height.unwrap_or(480);
        let gigabytes = release.bytes.unwrap_or(0) / 1_000_000_000;
        let sensible = match height {
            1441.. => 30,
            1000..=1440 => 14,
            _ => 5,
        };
        (
            is_same_file,
            !release.is_recording && release.cached != Some(false),
            starts,
            is_same_torrent,
            before.group.is_some() && self.group == before.group,
            is_healthy,
            !self.needs_dolby_vision(),
            // The wanted height first, then the closest below it, then anything above.
            height <= wanted,
            if height <= wanted {
                i64::from(height)
            } else {
                -i64::from(height)
            },
            gigabytes <= sensible,
            // Between equals, a direct link starts sooner than a torrent.
            !is_torrent,
            seeds,
        )
    }
}

/// The stream to start when the user just presses play.
///
/// What was played `before` decides first, so a film goes on with its file and a series keeps
/// its release.
pub fn pick<'a>(
    streams: impl IntoIterator<Item = &'a Stream>,
    wanted: u32,
    before: &Before,
) -> Option<&'a Stream> {
    streams
        .into_iter()
        .filter(|stream| stream.is_playable())
        .enumerate()
        .max_by_key(|(index, stream)| (stream.rank(wanted, before), Reverse(*index)))
        .map(|(_, stream)| stream)
}

/// What to try if the one from [`pick`] does not start, the best first. Seeds are often counted
/// long ago, so nobody may be there any more.
pub fn others<'a>(
    streams: impl IntoIterator<Item = &'a Stream>,
    wanted: u32,
    before: &Before,
    picked: &Stream,
) -> Vec<&'a Stream> {
    const MOST: usize = 3;
    let mut streams: Vec<&Stream> = streams
        .into_iter()
        .filter(|stream| stream.is_playable() && stream.release.seeds != Some(0))
        .collect();
    streams.sort_by_cached_key(|stream| Reverse(stream.rank(wanted, before)));
    let mut others: Vec<&Stream> = Vec::new();
    for stream in streams {
        let is_known = |other: &Stream| stream.is_from_the_same(other);
        if others.len() < MOST && !is_known(picked) && !others.iter().any(|other| is_known(other)) {
            others.push(stream);
        }
    }
    others
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawStream {
    #[serde(deserialize_with = "lenient::text")]
    name: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    title: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    description: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    url: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    info_hash: Option<String>,
    #[serde(deserialize_with = "lenient::number")]
    file_idx: Option<i64>,
    #[serde(deserialize_with = "lenient::texts")]
    sources: Vec<String>,
    #[serde(deserialize_with = "lenient::text")]
    yt_id: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    external_url: Option<String>,
    #[serde(deserialize_with = "lenient::list")]
    subtitles: Vec<Subtitle>,
    #[serde(deserialize_with = "lenient::or_default")]
    behavior_hints: RawHints,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawHints {
    #[serde(deserialize_with = "lenient::text")]
    binge_group: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    filename: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    video_hash: Option<String>,
    #[serde(deserialize_with = "lenient::number")]
    video_size: Option<i64>,
    #[serde(deserialize_with = "lenient::or_default")]
    proxy_headers: RawProxyHeaders,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RawProxyHeaders {
    #[serde(deserialize_with = "lenient::or_default")]
    request: Map<String, Value>,
}

impl From<RawStream> for Stream {
    fn from(raw: RawStream) -> Self {
        let trackers: Vec<String> = raw
            .sources
            .iter()
            .filter_map(|source| source.strip_prefix("tracker:"))
            .map(str::to_owned)
            .collect();
        let file = raw.file_idx.and_then(|index| usize::try_from(index).ok());

        let source = if let Some(hash) = raw.info_hash.as_deref().and_then(info_hash) {
            Source::Torrent(Torrent {
                hash,
                file,
                trackers,
            })
        } else if let Some(url) = raw.url {
            if let Some(torrent) = magnet(&url) {
                Source::Torrent(Torrent {
                    file: torrent.file.or(file),
                    ..torrent
                })
            } else if is_web(&url) {
                Source::Url(url)
            } else {
                Source::Unsupported
            }
        } else if let Some(id) = raw.yt_id {
            Source::YouTube(id)
        } else if let Some(url) = raw
            .external_url
            .filter(|url| is_web(url) || url.starts_with("stremio://"))
        {
            Source::External(url)
        } else {
            Source::Unsupported
        };

        let hints = raw.behavior_hints;
        let video_size = hints.video_size.and_then(|size| u64::try_from(size).ok());
        let details = raw.description.or(raw.title).unwrap_or_default();
        let mut release = Release::read(
            raw.name.as_deref().unwrap_or_default(),
            &details,
            hints.filename.as_deref(),
        );
        release.bytes = release.bytes.or(video_size);

        Self {
            source,
            release,
            group: hints.binge_group,
            file: hints.filename,
            video_hash: hints.video_hash,
            video_size,
            headers: hints
                .proxy_headers
                .request
                .into_iter()
                .filter_map(|(name, value)| Some((name, value.as_str()?.to_owned())))
                // A line break would let an add-on smuggle in further player options.
                .filter(|(name, value)| !format!("{name}{value}").contains(['\r', '\n']))
                .collect(),
            subtitles: raw
                .subtitles
                .into_iter()
                .filter(|subtitle| is_web(&subtitle.url))
                .collect(),
        }
    }
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Accepts the 40 digits of a hash and nothing else, since it ends up in paths and links.
fn info_hash(text: &str) -> Option<String> {
    let hash = text.trim().to_ascii_lowercase();
    (hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

fn magnet(url: &str) -> Option<Torrent> {
    let query = url.strip_prefix("magnet:?")?;
    let mut hash = None;
    let mut trackers = Vec::new();
    for (key, value) in query.split('&').filter_map(|pair| pair.split_once('=')) {
        match key {
            "xt" => hash = hash.or_else(|| info_hash(value.strip_prefix("urn:btih:")?)),
            "tr" => trackers.push(
                percent_encoding::percent_decode_str(value)
                    .decode_utf8_lossy()
                    .into_owned(),
            ),
            _ => {}
        }
    }
    Some(Torrent {
        hash: hash?,
        file: None,
        trackers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Reply {
        #[serde(deserialize_with = "lenient::list")]
        streams: Vec<Stream>,
    }

    fn sintel() -> Vec<Stream> {
        serde_json::from_str::<Reply>(include_str!("../../tests/fixtures/streams-sintel.json"))
            .expect("streams")
            .streams
    }

    fn read(json: &str) -> Stream {
        serde_json::from_str(json).expect("stream")
    }

    #[test]
    fn reads_torrentio() {
        let streams = sintel();
        assert_eq!(streams.len(), 12);
        let Source::Torrent(torrent) = &streams[0].source else {
            panic!("expected a torrent, got {:?}", streams[0].source);
        };
        assert_eq!(torrent.hash, "c334138ef5bfc2d568ea7324e0e2a3a7ec229bdd");
        assert_eq!(torrent.file, Some(0));
        assert_eq!(
            torrent.trackers,
            ["http://retracker.local/announce", "udp://opentor.org:2710"]
        );
        assert_eq!(streams[0].group.as_deref(), Some("torrentio|4k|x264"));
    }

    #[test]
    fn picks_the_wanted_height_with_live_seeds() {
        let streams = sintel();
        let heights = |wanted| {
            pick(&streams, wanted, &Before::default()).map(|stream| {
                (
                    stream.release.height.unwrap_or(0),
                    stream.release.seeds.unwrap_or(0),
                )
            })
        };
        assert_eq!(heights(1080), Some((1080, 3)));
        assert_eq!(heights(720), Some((720, 31)));
    }

    #[test]
    fn a_series_keeps_its_release() {
        let make = |seeds: u32, group: &str| {
            read(&format!(
                r#"{{"infoHash":"{}","title":"A 1080p\n👤 {seeds}","behaviorHints":{{"bingeGroup":"{group}"}}}}"#,
                "a".repeat(40)
            ))
        };
        let streams = [make(90, "x"), make(5, "y"), make(0, "z")];
        let group = |before: Option<&str>| {
            let before = Before {
                mark: None,
                group: before.map(str::to_owned),
            };
            pick(&streams, 1080, &before).and_then(|stream| stream.group.clone())
        };
        assert_eq!(group(None).as_deref(), Some("x"));
        assert_eq!(group(Some("y")).as_deref(), Some("y"));
        // A dead torrent is no reason to stay in the group.
        assert_eq!(group(Some("z")).as_deref(), Some("x"));
    }

    #[test]
    fn playing_goes_on_with_the_same_file() {
        let torrent = |letter: &str, file: u8, height: u32, seeds: u32| {
            read(&format!(
                r#"{{"infoHash":"{}","fileIdx":{file},"title":"A {height}p\n👤 {seeds}","behaviorHints":{{"bingeGroup":"{height}"}}}}"#,
                letter.repeat(40)
            ))
        };
        let link = |address: &str| read(&format!(r#"{{"name":"D\n720p","url":"{address}"}}"#));
        let mark = |streams: &[Stream], before: &Stream| {
            pick(streams, 1080, &before.before()).and_then(Stream::mark)
        };

        // The user took a small one, and gets it again even when its seeds are gone.
        let small = torrent("b", 0, 480, 4);
        let again = [torrent("a", 0, 1080, 90), torrent("b", 0, 480, 0)];
        assert_eq!(mark(&again, &small), small.mark());

        // The next episode comes from the same pack, though more people share another one.
        let next = [torrent("a", 7, 480, 90), torrent("b", 1, 480, 4)];
        assert_eq!(mark(&next, &small), next[1].mark());

        // Links change from day to day, the file behind them does not.
        let link_before = link("https://a.example/day-1/Film.mkv?key=1");
        let links = [
            link("https://a.example/day-2/Other.mkv?key=2"),
            link("https://a.example/day-2/Film.mkv?key=2"),
        ];
        assert_eq!(mark(&links, &link_before), links[1].mark());
    }

    #[test]
    fn ready_links_win_and_keep_the_order_of_the_add_on() {
        let streams = [
            read(r#"{"url":"https://a/1","name":"[RD download] T\n1080p"}"#),
            read(r#"{"url":"https://a/2","name":"[RD+] T\n1080p"}"#),
            read(r#"{"url":"https://a/3","name":"[RD+] T\n1080p"}"#),
        ];
        let picked = pick(&streams, 1080, &Before::default()).map(|stream| stream.source.clone());
        assert_eq!(picked, Some(Source::Url("https://a/2".into())));
    }

    #[test]
    fn a_direct_link_does_not_beat_a_better_picture() {
        let hash = "a".repeat(40);
        let torrent = |seeds: u32| {
            read(&format!(
                r#"{{"name":"T\n1080p","title":"Film 1080p\n👤 {seeds} 💾 2 GB","infoHash":"{hash}"}}"#
            ))
        };
        let direct = |height: u32| {
            read(&format!(
                r#"{{"name":"D {height}p","url":"https://a/{height}"}}"#
            ))
        };
        let height = |streams: &[Stream]| {
            pick(streams, 1080, &Before::default()).and_then(|stream| stream.release.height)
        };
        assert_eq!(height(&[direct(480), torrent(50)]), Some(1080));
        // Hardly anyone shares this one, so the link that surely works is the better choice.
        assert_eq!(height(&[direct(720), torrent(1)]), Some(720));
        let both = [torrent(500), direct(1080)];
        assert_eq!(pick(&both, 1080, &Before::default()), Some(&both[1]));
    }

    #[test]
    fn there_is_a_way_out_of_a_dead_torrent() {
        let torrent = |letter: &str, file: u8, height: u32, seeds: u32| {
            read(&format!(
                r#"{{"infoHash":"{}","fileIdx":{file},"title":"A {height}p\n👤 {seeds}"}}"#,
                letter.repeat(40)
            ))
        };
        let streams = [
            torrent("a", 0, 1080, 90),
            torrent("a", 1, 1080, 80),
            torrent("b", 0, 720, 70),
            torrent("c", 0, 1080, 60),
            torrent("d", 0, 1080, 0),
            read(r#"{"externalUrl":"https://example.com"}"#),
        ];
        let before = Before::default();
        let picked = pick(&streams, 1080, &before).expect("a stream");
        assert_eq!(picked, &streams[0]);
        // Not another file of the same torrent, and not one that nobody shares either.
        let next = others(&streams, 1080, &before, picked);
        assert_eq!(next, [&streams[3], &streams[2]]);
        assert!(others(&streams[..2], 1080, &before, picked).is_empty());
    }

    #[test]
    fn nothing_playable_picks_nothing() {
        let streams = [read(r#"{"externalUrl":"https://example.com"}"#)];
        assert_eq!(pick(&streams, 1080, &Before::default()), None);
    }

    #[test]
    fn tells_sources_apart() {
        assert_eq!(
            read(r#"{"ytId":"abc"}"#).source,
            Source::YouTube("abc".into())
        );
        assert_eq!(
            read(r#"{"url":"file:///etc/passwd"}"#).source,
            Source::Unsupported
        );
        assert_eq!(
            read(r#"{"infoHash":"../../x"}"#).source,
            Source::Unsupported
        );
        assert_eq!(
            read(r#"{"externalUrl":"javascript:1"}"#).source,
            Source::Unsupported
        );
        assert_eq!(
            read(r#"{"nzbUrl":"https://a"}"#).source,
            Source::Unsupported
        );

        let hash = "C334138EF5BFC2D568EA7324E0E2A3A7EC229BDD";
        let stream = read(&format!(
            r#"{{"url":"magnet:?xt=urn:btih:{hash}&tr=udp%3A%2F%2Ft%3A80","fileIdx":2}}"#
        ));
        assert_eq!(
            stream.source,
            Source::Torrent(Torrent {
                hash: hash.to_lowercase(),
                file: Some(2),
                trackers: vec!["udp://t:80".into()],
            })
        );
    }

    #[test]
    fn headers_cannot_smuggle_lines() {
        let stream = read(
            r#"{"url":"https://a","behaviorHints":{"proxyHeaders":{"request":
                {"Referer":"https://b","X":"1\r\nY: 2","Z":3}}}}"#,
        );
        assert_eq!(
            stream.headers,
            [("Referer".to_owned(), "https://b".to_owned())]
        );
    }
}
