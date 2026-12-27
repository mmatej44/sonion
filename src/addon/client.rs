//! Talks to add-ons.

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, de::DeserializeOwned};

use super::{Catalog, Manifest, Meta, Stream, Subtitle, lenient};

/// What JavaScript's `encodeURIComponent` leaves alone. Add-ons are built against that.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// No honest answer is anywhere near this big.
const MAX_REPLY: usize = 24 * 1024 * 1024;

const MANIFEST: &str = "/manifest.json";

/// Something went wrong, in words meant for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem(pub String);

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Problem {}

type Result<T> = std::result::Result<T, Problem>;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    /// Going back and forth between titles does not ask for the same again.
    metas: Arc<Recent<Meta>>,
    streams: Arc<Recent<Vec<Stream>>>,
}

/// The last answers to a kind of question, by their address.
struct Recent<T>(Mutex<HashMap<String, (Instant, T)>>);

impl<T> Default for Recent<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T: Clone> Recent<T> {
    /// Links to streams are only good for a while, and new streams appear all the time.
    const FRESH: Duration = Duration::from_secs(5 * 60);
    const MOST: usize = 24;

    fn find(&self, url: &str, now: Instant) -> Option<T> {
        let answers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (since, answer) = answers.get(url)?;
        (now.saturating_duration_since(*since) < Self::FRESH).then(|| answer.clone())
    }

    fn keep(&self, url: String, answer: &T, now: Instant) {
        let mut answers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if answers.len() >= Self::MOST
            && let Some(oldest) = answers
                .iter()
                .min_by_key(|(_, (since, _))| *since)
                .map(|(url, _)| url.clone())
        {
            answers.remove(&oldest);
        }
        answers.insert(url, (now, answer.clone()));
    }
}

/// One page of a catalog.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Page {
    #[serde(deserialize_with = "lenient::list")]
    pub metas: Vec<Meta>,
}

/// An add-on listed in the directory of another one.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    #[serde(rename = "transportUrl")]
    pub url: String,
    pub manifest: Manifest,
}

impl Client {
    pub fn new() -> reqwest::Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("sonion/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            // Add-ons that search on demand can take a while.
            .timeout(Duration::from_secs(40))
            .build()?;
        Ok(Self {
            http,
            metas: Arc::default(),
            streams: Arc::default(),
        })
    }

    /// The plain HTTP client, for posters.
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub async fn manifest(&self, url: &str) -> Result<Manifest> {
        let manifest: Manifest = self
            .get(url)
            .await?
            .ok_or_else(|| Problem(format!("There is no add-on at {}", host_of(url))))?;
        if manifest.id.is_empty() || manifest.name.is_empty() {
            return Err(Problem(format!(
                "{} did not answer like a Stremio add-on",
                host_of(url)
            )));
        }
        Ok(manifest)
    }

    pub async fn catalog(
        &self,
        addon: &str,
        catalog: &Catalog,
        extra: &[(&str, String)],
    ) -> Result<Page> {
        let url = resource_url(addon, "catalog", &catalog.kind, &catalog.id, extra);
        let mut page: Page = self.get(&url).await?.unwrap_or_default();
        page.metas
            .retain(|meta| !meta.id.is_empty() && !meta.name.is_empty());
        for meta in &mut page.metas {
            if meta.kind.is_empty() {
                meta.kind.clone_from(&catalog.kind);
            }
        }
        Ok(page)
    }

    /// The full details of a title, or nothing if the add-on does not know it.
    pub async fn meta(&self, addon: &str, kind: &str, id: &str) -> Result<Option<Meta>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default, deserialize_with = "lenient::or_default")]
            meta: Option<Meta>,
        }
        let url = resource_url(addon, "meta", kind, id, &[]);
        if let Some(meta) = self.metas.find(&url, Instant::now()) {
            return Ok(Some(meta));
        }
        let reply: Option<Reply> = self.get(&url).await?;
        let meta = reply
            .and_then(|reply| reply.meta)
            .filter(|meta| !meta.id.is_empty() && !meta.name.is_empty());
        if let Some(meta) = &meta {
            self.metas.keep(url, meta, Instant::now());
        }
        Ok(meta)
    }

    pub async fn streams(&self, addon: &str, kind: &str, id: &str) -> Result<Vec<Stream>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default, deserialize_with = "lenient::list")]
            streams: Vec<Stream>,
        }
        let url = resource_url(addon, "stream", kind, id, &[]);
        if let Some(streams) = self.streams.find(&url, Instant::now()) {
            return Ok(streams);
        }
        let reply: Option<Reply> = self.get(&url).await?;
        let streams = reply.map(|reply| reply.streams).unwrap_or_default();
        // An add-on that found nothing may only have been busy.
        if !streams.is_empty() {
            self.streams.keep(url, &streams, Instant::now());
        }
        Ok(streams)
    }

    pub async fn subtitles(
        &self,
        addon: &str,
        kind: &str,
        id: &str,
        extra: &[(&str, String)],
    ) -> Result<Vec<Subtitle>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default, deserialize_with = "lenient::list")]
            subtitles: Vec<Subtitle>,
        }
        let url = resource_url(addon, "subtitles", kind, id, extra);
        let reply: Option<Reply> = self.get(&url).await?;
        Ok(reply.map(|reply| reply.subtitles).unwrap_or_default())
    }

    /// Add-ons that another add-on recommends.
    pub async fn directory(&self, addon: &str, catalog: &Catalog) -> Result<Vec<Listed>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default, deserialize_with = "lenient::list")]
            addons: Vec<Listed>,
        }
        let url = resource_url(addon, "addon_catalog", &catalog.kind, &catalog.id, &[]);
        let reply: Option<Reply> = self.get(&url).await?;
        let mut addons = reply.map(|reply| reply.addons).unwrap_or_default();
        // Older transports and add-ons on the user's own machine cannot be installed from here.
        addons.retain(|addon| {
            addon.url.starts_with("https://")
                && addon.url.ends_with(MANIFEST)
                && !addon.manifest.name.is_empty()
        });
        Ok(addons)
    }

    /// Fetches and reads JSON. Nothing at the address is `None`, not a failure.
    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<Option<T>> {
        let host = host_of(url);
        let failed = |err: reqwest::Error| {
            tracing::debug!(%url, "{err:?}");
            Problem(if err.is_timeout() {
                format!("{host} took too long to answer")
            } else {
                format!("Could not reach {host}")
            })
        };

        let mut response = self.http.get(url).send().await.map_err(failed)?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(Problem(match status.as_u16() {
                401 | 403 => format!("{host} refused the request"),
                429 => format!("{host} asks for a break, try again in a minute"),
                code => format!("{host} answered with error {code}"),
            }));
        }

        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > MAX_REPLY {
                return Err(Problem(format!("{host} sent far too much data")));
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map(Some).map_err(|err| {
            tracing::debug!(%url, "{err}");
            Problem(format!("{host} sent an answer that cannot be read"))
        })
    }
}

/// The address of a resource, next to the add-on's manifest.
fn resource_url(
    addon: &str,
    resource: &str,
    kind: &str,
    id: &str,
    extra: &[(&str, String)],
) -> String {
    let encode = |text: &str| utf8_percent_encode(text, COMPONENT).to_string();
    let mut path = format!("/{resource}/{}/{}", encode(kind), encode(id));
    for (index, (name, value)) in extra.iter().enumerate() {
        path.push(if index == 0 { '/' } else { '&' });
        path.push_str(&format!("{}={}", encode(name), encode(value)));
    }
    path.push_str(".json");
    // Replacing keeps a query behind the manifest, where some add-ons store a token.
    addon.replacen(MANIFEST, &path, 1)
}

/// The page where an add-on is set up, if it has one.
pub fn configure_url(addon: &str) -> String {
    addon.replacen(MANIFEST, "/configure", 1)
}

/// The host, as a short name for error messages.
pub fn host_of(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| "the add-on".to_owned())
}

/// Turns what a user pastes into the address of a manifest.
///
/// Accepts `stremio://` links, configuration pages and bare host names.
pub fn manifest_url(input: &str) -> Result<String> {
    let input = input.trim();
    let invalid = || Problem("That is not the link of an add-on".to_owned());
    if input.is_empty() || input.contains(char::is_whitespace) {
        return Err(invalid());
    }

    let is_local = |address: &str| {
        ["localhost", "127.0.0.1", "[::1]"]
            .iter()
            .any(|host| address.starts_with(host))
    };
    let full = if let Some(address) = input.strip_prefix("stremio://") {
        let scheme = if is_local(address) { "http" } else { "https" };
        format!("{scheme}://{address}")
    } else if input.contains("://") {
        input.to_owned()
    } else {
        let scheme = if is_local(input) { "http" } else { "https" };
        format!("{scheme}://{input}")
    };

    let mut url = Url::parse(&full).map_err(|_| invalid())?;
    let host = url.host_str().ok_or_else(invalid)?;
    if !matches!(url.scheme(), "http" | "https") || !(host.contains(['.', ':']) || is_local(host)) {
        return Err(invalid());
    }

    let path = url.path().trim_end_matches('/').to_owned();
    if !path.ends_with(MANIFEST) {
        let folder = path.strip_suffix("/configure").unwrap_or(&path);
        url.set_path(&format!("{folder}{MANIFEST}"));
    }
    url.set_fragment(None);
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_addresses_add_ons_expect() {
        let addon = "https://example.com/setup/manifest.json";
        assert_eq!(
            resource_url(addon, "stream", "series", "tt0903747:1:2", &[]),
            "https://example.com/setup/stream/series/tt0903747%3A1%3A2.json"
        );
        assert_eq!(
            resource_url(
                addon,
                "catalog",
                "movie",
                "top",
                &[("genre", "Sci-Fi & more".into()), ("skip", "100".into())]
            ),
            "https://example.com/setup/catalog/movie/top/genre=Sci-Fi%20%26%20more&skip=100.json"
        );
        assert_eq!(
            resource_url(
                "https://a.b/manifest.json?token=1",
                "meta",
                "movie",
                "x",
                &[]
            ),
            "https://a.b/meta/movie/x.json?token=1"
        );
        assert_eq!(configure_url(addon), "https://example.com/setup/configure");
    }

    #[test]
    fn answers_are_good_for_a_while() {
        let recent = Recent::default();
        let start = Instant::now();
        let later = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(recent.find("a", start), None);
        recent.keep("a".to_owned(), &1, start);
        assert_eq!(recent.find("a", later(200)), Some(1));
        assert_eq!(recent.find("a", later(301)), None);
        recent.keep("a".to_owned(), &2, later(301));
        assert_eq!(recent.find("a", later(302)), Some(2));
        // The oldest makes room.
        for n in 0..Recent::<u64>::MOST as u64 {
            recent.keep(n.to_string(), &n, later(400 + n));
        }
        assert_eq!(recent.find("a", later(425)), None);
        assert_eq!(recent.find("0", later(425)), Some(0));
        let count = recent.0.lock().expect("not poisoned").len();
        assert_eq!(count, Recent::<u64>::MOST);
    }

    #[test]
    fn accepts_what_people_paste() {
        let expected = "https://torrentio.strem.fun/providers=yts%7Csort=size/manifest.json";
        for input in [
            "https://torrentio.strem.fun/providers=yts%7Csort=size/manifest.json",
            "stremio://torrentio.strem.fun/providers=yts%7Csort=size/manifest.json",
            "https://torrentio.strem.fun/providers=yts%7Csort=size/configure",
            "  torrentio.strem.fun/providers=yts%7Csort=size/ ",
        ] {
            assert_eq!(manifest_url(input).as_deref(), Ok(expected), "{input}");
        }
        assert_eq!(
            manifest_url("torrentio.strem.fun").as_deref(),
            Ok("https://torrentio.strem.fun/manifest.json")
        );
        assert_eq!(
            manifest_url("127.0.0.1:7000").as_deref(),
            Ok("http://127.0.0.1:7000/manifest.json")
        );
        assert_eq!(
            manifest_url("http://192.168.1.4:7000/manifest.json").as_deref(),
            Ok("http://192.168.1.4:7000/manifest.json")
        );
    }

    #[test]
    fn rejects_everything_else() {
        for input in [
            "",
            "   ",
            "torrentio",
            "file:///etc/passwd",
            "two words.com",
            "https://",
        ] {
            assert!(manifest_url(input).is_err(), "{input:?}");
        }
    }
}
