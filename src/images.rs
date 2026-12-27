//! Posters, stills and logos: fetched once, kept on disk, and shown at the size they need.

use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{Context as _, Result, bail};
use eframe::egui::{
    self, Color32, ColorImage, Rgba, TextureHandle, TextureId, TextureOptions, Vec2,
};
use image::{
    ImageDecoder as _, ImageReader, Limits, RgbaImage,
    imageops::{self, FilterType},
};
use resvg::{tiny_skia, usvg};
use tokio::sync::Semaphore;

use crate::{
    ui::theme::{WALL, WALL_LIGHT},
    work::{Spawner, Task},
};

/// Textures beyond this make room for new ones, the ones not seen for longest first.
const MEMORY: usize = 96 * 1024 * 1024;
/// How much the folder may hold when the app starts.
const DISK: u64 = 256 * 1024 * 1024;
const MAX_BYTES: usize = 16 * 1024 * 1024;
/// How large the colors of a picture are kept. The graphics card makes them fill the window.
const GLOW: [u32; 2] = [96, 64];
/// Sizes are rounded up to this many pixels, so resizing the window does not decode every
/// picture again for each pixel it moves.
const STEP: u32 = 32;

/// How a picture fills the space it gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fit {
    /// Fills all of it and loses what does not fit.
    Cover,
    /// Shows everything, without empty edges.
    Contain,
    /// Only its colors: tiny, soft and dark enough to have text on it.
    Glow,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    url: String,
    width: u32,
    height: u32,
    fit: Fit,
}

enum Entry {
    /// On its way, and when somebody wanted to see it last.
    Waiting(Task<Result<Decoded>>, Seen),
    Ready(Ready),
    /// Asked again after a while, in case the network was down.
    Missing(f64),
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    frame: u64,
    time: f64,
}

impl Seen {
    /// Whether it was passed by in a hurry. On the page that is open, everything in sight is asked
    /// for on every frame.
    fn is_past(self, frame: u64, time: f64) -> bool {
        const PATIENCE: f64 = 0.5;
        self.frame + 2 < frame && self.time + PATIENCE < time
    }
}

struct Ready {
    texture: TextureHandle,
    luma: f32,
    /// When it was first shown, for fading in.
    shown: Option<f64>,
    used: u64,
}

struct Decoded {
    image: ColorImage,
    luma: f32,
}

/// A picture that can be painted now.
#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub texture: TextureId,
    /// In pixels of the picture itself.
    pub size: Vec2,
    /// Rises from 0 to 1 right after loading.
    pub opacity: f32,
    /// Average brightness of the visible parts, from 0 to 1.
    pub luma: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum Shown {
    Loading,
    Ready(Picture),
    Missing,
}

impl Shown {
    pub fn picture(self) -> Option<Picture> {
        match self {
            Self::Ready(picture) => Some(picture),
            _ => None,
        }
    }
}

pub struct Images {
    spawner: Spawner,
    http: reqwest::Client,
    folder: Arc<Path>,
    entries: HashMap<Key, Entry>,
    /// The last size that was ready for an address, shown until a new one is.
    latest: HashMap<String, Key>,
    bytes: usize,
    frame: u64,
    downloads: Arc<Semaphore>,
    decoders: Arc<Semaphore>,
}

impl Images {
    pub fn new(spawner: Spawner, http: reqwest::Client, folder: PathBuf) -> Self {
        let folder: Arc<Path> = folder.into();
        let tidy = folder.clone();
        spawner.detach(async move {
            let _ = tokio::task::spawn_blocking(move || trim(&tidy, DISK)).await;
        });
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        Self {
            spawner,
            http,
            folder,
            entries: HashMap::new(),
            latest: HashMap::new(),
            bytes: 0,
            frame: 0,
            downloads: Arc::new(Semaphore::new(12)),
            decoders: Arc::new(Semaphore::new(cores.clamp(1, 4))),
        }
    }

    /// Call once per frame. Lets go of pictures nobody has looked at for a while.
    pub fn next_frame(&mut self, time: f64) {
        self.frame += 1;
        // Those that are in sight now would have to wait for them.
        self.entries.retain(
            |_, entry| !matches!(entry, Entry::Waiting(_, seen) if seen.is_past(self.frame, time)),
        );
        if self.bytes <= MEMORY {
            return;
        }
        let mut unseen: Vec<(u64, Key)> = self
            .entries
            .iter()
            .filter_map(|(key, entry)| match entry {
                Entry::Ready(ready) if ready.used + 2 < self.frame => {
                    Some((ready.used, key.clone()))
                }
                _ => None,
            })
            .collect();
        unseen.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in unseen {
            // Some slack, so this does not run on every frame.
            if self.bytes <= MEMORY / 4 * 3 {
                break;
            }
            if let Some(Entry::Ready(ready)) = self.entries.remove(&key) {
                self.bytes -= ready.texture.byte_size();
            }
            if self.latest.get(&key.url) == Some(&key) {
                self.latest.remove(&key.url);
            }
        }
    }

    /// Whether any picture is on its way.
    pub fn is_busy(&self) -> bool {
        self.entries
            .values()
            .any(|entry| matches!(entry, Entry::Waiting(..)))
    }

    /// The picture behind an address, for a space of `size` points.
    pub fn get(&mut self, ctx: &egui::Context, url: &str, size: Vec2, fit: Fit) -> Shown {
        let scale = ctx.pixels_per_point();
        let key = Key {
            url: sharper(url, size.x * scale).into_owned(),
            width: bucket(size.x * scale),
            height: bucket(size.y * scale),
            fit,
        };
        self.find(ctx, key)
    }

    /// The colors of the picture behind an address, once they are there.
    pub fn glow(&mut self, ctx: &egui::Context, url: &str) -> Option<TextureId> {
        let [width, height] = GLOW;
        let key = Key {
            url: url.to_owned(),
            width,
            height,
            fit: Fit::Glow,
        };
        Some(self.find(ctx, key).picture()?.texture)
    }

    fn find(&mut self, ctx: &egui::Context, key: Key) -> Shown {
        let time = ctx.input(|input| input.time);
        let (url, fit) = (key.url.clone(), key.fit);
        let url = url.as_str();
        let seen = Seen {
            frame: self.frame,
            time,
        };
        if let Some(Entry::Waiting(task, _)) = self.entries.get_mut(&key)
            && let Some(result) = task.check()
        {
            let entry = match result {
                Ok(decoded) => {
                    // Pictures that replace another size of themselves do not fade.
                    let shown = self.latest.contains_key(url).then_some(f64::NEG_INFINITY);
                    let texture = ctx.load_texture(url, decoded.image, TextureOptions::LINEAR);
                    self.bytes += texture.byte_size();
                    if fit != Fit::Glow {
                        self.latest.insert(url.to_owned(), key.clone());
                    }
                    Entry::Ready(Ready {
                        texture,
                        luma: decoded.luma,
                        shown,
                        used: self.frame,
                    })
                }
                Err(err) => {
                    tracing::debug!(url, "no picture: {err:#}");
                    Entry::Missing(time + 60.0)
                }
            };
            self.entries.insert(key.clone(), entry);
        }

        match self.entries.get_mut(&key) {
            Some(Entry::Ready(ready)) => return Shown::Ready(ready.show(ctx, time, self.frame)),
            Some(Entry::Missing(until)) if time < *until => return Shown::Missing,
            Some(Entry::Waiting(_, last)) => *last = seen,
            Some(Entry::Missing(_)) | None => {
                let task = self.fetch(&key);
                self.entries.insert(key, Entry::Waiting(task, seen));
            }
        }
        // Better the wrong size for a moment than a gap.
        if let Some(Entry::Ready(ready)) = self
            .latest
            .get(url)
            .and_then(|other| self.entries.get_mut(other))
            .filter(|_| fit == Fit::Cover)
        {
            return Shown::Ready(ready.show(ctx, time, self.frame));
        }
        Shown::Loading
    }

    fn fetch(&self, key: &Key) -> Task<Result<Decoded>> {
        let key = key.clone();
        let path = self.folder.join(file_name(&key.url));
        let http = self.http.clone();
        let (downloads, decoders) = (self.downloads.clone(), self.decoders.clone());
        self.spawner.start(async move {
            let bytes = match tokio::fs::read(&path).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    let _turn = downloads.acquire().await?;
                    let bytes = download(&http, &key.url).await?;
                    if let Err(err) = keep(&path, &bytes).await {
                        tracing::debug!("cannot keep a picture: {err}");
                    }
                    bytes
                }
            };
            let _turn = decoders.acquire().await?;
            tokio::task::spawn_blocking(move || decode(&bytes, key.width, key.height, key.fit))
                .await?
        })
    }
}

impl Ready {
    fn show(&mut self, ctx: &egui::Context, time: f64, frame: u64) -> Picture {
        const FADE: f64 = 0.24;
        self.used = frame;
        let age = time - *self.shown.get_or_insert(time);
        if age < FADE {
            ctx.request_repaint();
        }
        #[expect(clippy::cast_possible_truncation, reason = "between 0 and 1")]
        let progress = (age / FADE).clamp(0.0, 1.0) as f32;
        Picture {
            texture: self.texture.id(),
            size: self.texture.resolution_vec2(),
            opacity: crate::ui::theme::ease(progress),
            luma: self.luma,
        }
    }
}

/// Catalogs link to small posters, which look soft where they get many pixels. The same place has
/// larger ones.
fn sharper(url: &str, pixels: f32) -> Cow<'_, str> {
    const SMALL: &str = "https://images.metahub.space/poster/small/";
    match url.strip_prefix(SMALL) {
        Some(rest) if pixels > 320.0 => {
            format!("https://images.metahub.space/poster/medium/{rest}").into()
        }
        _ => url.into(),
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a size on the screen"
)]
fn bucket(pixels: f32) -> u32 {
    (pixels.clamp(1.0, 4096.0).ceil() as u32).next_multiple_of(STEP)
}

/// A file name for an address. If the hash ever changes, pictures are fetched again.
fn file_name(url: &str) -> String {
    let hash = |salt: u8| {
        let mut hasher = DefaultHasher::new();
        salt.hash(&mut hasher);
        url.hash(&mut hasher);
        hasher.finish()
    };
    format!("{:016x}{:016x}", hash(0), hash(1))
}

async fn download(http: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        bail!("not a web address");
    }
    let mut response = http
        .get(url)
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            bail!("too large");
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        bail!("empty");
    }
    Ok(bytes)
}

async fn keep(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        tokio::fs::create_dir_all(folder).await?;
    }
    // Written aside first, so an interrupted download is never taken for a whole one.
    let draft = path.with_extension("new");
    tokio::fs::write(&draft, bytes).await?;
    tokio::fs::rename(&draft, path).await
}

fn decode(bytes: &[u8], width: u32, height: u32, fit: Fit) -> Result<Decoded> {
    let start = &bytes[..bytes.len().min(512)];
    let picture = if String::from_utf8_lossy(start).contains("<svg") || start.starts_with(b"<?xml")
    {
        let drawing = svg(bytes, width, height)?;
        if fit != Fit::Glow {
            return Ok(finish(&drawing));
        }
        drawing
    } else {
        raster(bytes)?
    };

    let picture = match fit {
        Fit::Cover => crop(picture, width, height),
        Fit::Contain => without_edges(picture),
        Fit::Glow => return Ok(finish(&glow(picture, width, height))),
    };
    let (w, h) = picture.dimensions();
    if w == 0 || h == 0 {
        bail!("nothing to see");
    }
    let scale = f64::min(
        f64::from(width) / f64::from(w),
        f64::from(height) / f64::from(h),
    );
    let picture = if scale < 1.0 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "smaller"
        )]
        let fitted = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        imageops::resize(&picture, fitted(w), fitted(h), FilterType::CatmullRom)
    } else {
        // Made larger by the graphics card, which costs nothing.
        picture
    };
    Ok(finish(&picture))
}

/// Reads a picture into premultiplied pixels, or edges would get a dark fringe when resized.
fn raster(bytes: &[u8]) -> Result<RgbaImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(10_000);
    limits.max_image_height = Some(10_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut picture = image::DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    let has_alpha = picture.color().has_alpha();
    let mut picture = picture.into_rgba8();
    if has_alpha {
        for pixel in picture.pixels_mut() {
            let [r, g, b, a] = pixel.0;
            #[expect(clippy::cast_possible_truncation, reason = "at most 255")]
            let times = |channel: u8| ((u16::from(channel) * u16::from(a) + 127) / 255) as u8;
            pixel.0 = [times(r), times(g), times(b), a];
        }
    }
    Ok(picture)
}

fn svg(bytes: &[u8], width: u32, height: u32) -> Result<RgbaImage> {
    // Pictures come from strangers, so they may not point at files on this computer.
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default(), &resolvers)?;
    #[expect(clippy::cast_precision_loss, reason = "a size on the screen")]
    let scale = f32::min(
        width as f32 / tree.size().width(),
        height as f32 / tree.size().height(),
    );
    let size = tree
        .size()
        .to_int_size()
        .scale_by(scale)
        .context("no size")?;
    let mut canvas = tiny_skia::Pixmap::new(size.width(), size.height()).context("no size")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut canvas.as_mut(),
    );
    RgbaImage::from_raw(canvas.width(), canvas.height(), canvas.take()).context("no pixels")
}

/// Cuts the middle out in the wanted proportions.
fn crop(picture: RgbaImage, width: u32, height: u32) -> RgbaImage {
    let (w, h) = picture.dimensions();
    let (cut_w, cut_h) = (
        w.min(u32::try_from(u64::from(h) * u64::from(width) / u64::from(height)).unwrap_or(w)),
        h.min(u32::try_from(u64::from(w) * u64::from(height) / u64::from(width)).unwrap_or(h)),
    );
    if (cut_w, cut_h) == (w, h) || cut_w == 0 || cut_h == 0 {
        return picture;
    }
    // Faces are in the upper part of a tall picture more often than in the lower one.
    imageops::crop_imm(&picture, (w - cut_w) / 2, (h - cut_h) / 3, cut_w, cut_h).to_image()
}

/// Cuts off the transparent border many logos come with, so they line up with text.
fn without_edges(picture: RgbaImage) -> RgbaImage {
    let (w, h) = picture.dimensions();
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (x, y, pixel) in picture.enumerate_pixels() {
        if pixel.0[3] > 12 {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if left >= right || top >= bottom || (left, top, right, bottom) == (0, 0, w, h) {
        return picture;
    }
    imageops::crop_imm(&picture, left, top, right - left, bottom - top).to_image()
}

/// What is left of a picture when it only lights a wall.
fn glow(picture: RgbaImage, width: u32, height: u32) -> RgbaImage {
    /// How far colors run into each other, compared to the width.
    const SOFT: f32 = 0.05;
    const DIM: f32 = 0.17;
    #[expect(clippy::cast_precision_loss, reason = "a tiny picture")]
    let soft = width as f32 * SOFT;
    let small = crop(picture, width, height);
    let small = imageops::resize(&small, width, height, FilterType::Triangle);
    let mut small = imageops::blur(&small, soft);
    for pixel in small.pixels_mut() {
        let [r, g, b, _] =
            Rgba::from(Color32::from_rgb(pixel.0[0], pixel.0[1], pixel.0[2])).to_array();
        let light = |r: f32, g: f32, b: f32| 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // Stronger colors, because so little of them is left.
        let gray = light(r, g, b);
        let [r, g, b] = [r, g, b].map(|channel| (gray + 1.35 * (channel - gray)).max(0.0) * DIM);
        // The brighter it is the more it gives in, and it never gets past the limit.
        let gray = light(r, g, b).max(1e-5);
        let held = WALL_LIGHT * (1.0 - (-gray / WALL_LIGHT).exp()) / gray;
        let [r, g, b, _] = Color32::from(Rgba::from_rgb(r * held, g * held, b * held)).to_array();
        // Not quite black where the picture is, so it still is a room.
        pixel.0 = [
            r.max(WALL.r() / 2),
            g.max(WALL.g() / 2),
            b.max(WALL.b() / 2),
            255,
        ];
    }
    small
}

fn finish(picture: &RgbaImage) -> Decoded {
    let (mut light, mut weight) = (0.0_f64, 0.0_f64);
    let pixels: Vec<Color32> = picture
        .pixels()
        .map(|pixel| {
            let [r, g, b, a] = pixel.0;
            light += 0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b);
            weight += f64::from(a);
            Color32::from_rgba_premultiplied(r, g, b, a)
        })
        .collect();
    #[expect(clippy::cast_possible_truncation, reason = "between 0 and 1")]
    let luma = if weight > 0.0 {
        (light / weight) as f32
    } else {
        0.0
    };
    let size = [picture.width() as usize, picture.height() as usize];
    Decoded {
        image: ColorImage::new(size, pixels),
        luma,
    }
}

/// Deletes the oldest files until the rest fits.
fn trim(folder: &Path, limit: u64) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((metadata.modified().ok()?, metadata.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, bytes, _)| bytes).sum();
    files.sort_unstable();
    for (_, bytes, path) in files {
        if total <= limit {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(picture: &RgbaImage) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        picture
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("png");
        bytes.into_inner()
    }

    #[test]
    fn posters_are_cut_to_shape() {
        let wide = RgbaImage::from_pixel(1280, 720, image::Rgba([200, 100, 50, 255]));
        let poster = decode(&png(&wide), 160, 224, Fit::Cover).expect("poster");
        assert_eq!(poster.image.resolution(), [160, 224]);
        assert_eq!(poster.image.pixels()[0], Color32::from_rgb(200, 100, 50));
        // Small pictures are not blown up here.
        let small = RgbaImage::from_pixel(80, 112, image::Rgba([1, 2, 3, 255]));
        let poster = decode(&png(&small), 160, 224, Fit::Cover).expect("poster");
        assert_eq!(poster.image.resolution(), [80, 112]);
    }

    #[test]
    fn logos_lose_their_empty_border() {
        let mut logo = RgbaImage::new(400, 200);
        for y in 80..120 {
            for x in 100..300 {
                logo.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let decoded = decode(&png(&logo), 416, 96, Fit::Contain).expect("logo");
        assert_eq!(decoded.image.resolution(), [200, 40]);
        assert!(decoded.luma > 0.99);
    }

    #[test]
    fn walls_stay_dark_enough_for_text() {
        for color in [
            [255, 255, 255, 255],
            [255, 240, 120, 255],
            [0, 255, 60, 255],
        ] {
            let bright = RgbaImage::from_pixel(320, 180, image::Rgba(color));
            let [width, height] = GLOW;
            let glow = decode(&png(&bright), width, height, Fit::Glow).expect("glow");
            assert_eq!(glow.image.resolution(), [96, 64]);
            for pixel in glow.image.pixels() {
                let [r, g, b, _] = Rgba::from(*pixel).to_array();
                let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                assert!(light <= WALL_LIGHT + 0.002, "{pixel:?} has {light}");
                assert!(light > 0.03, "{pixel:?} is too dark for {color:?}");
            }
        }
    }

    #[test]
    fn vector_logos_are_drawn_at_their_size() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 5">
            <rect width="10" height="5" fill="#000"/></svg>"##;
        let decoded = decode(svg, 96, 96, Fit::Contain).expect("svg");
        assert_eq!(decoded.image.resolution(), [96, 48]);
        assert!(decoded.luma < 0.01);
    }

    #[test]
    fn rubbish_is_no_picture() {
        assert!(decode(b"<html>404</html>", 32, 32, Fit::Cover).is_err());
        assert!(decode(b"", 32, 32, Fit::Cover).is_err());
        assert!(decode(&png(&RgbaImage::new(20, 20)), 32, 32, Fit::Contain).is_ok());
    }

    #[test]
    fn pictures_that_were_passed_by_make_way() {
        let seen = Seen {
            frame: 100,
            time: 10.0,
        };
        assert!(!seen.is_past(101, 10.1));
        // Fast screens draw a lot of frames in no time, and slow ones few.
        assert!(!seen.is_past(150, 10.2));
        assert!(!seen.is_past(101, 60.0), "nothing was drawn in between");
        assert!(seen.is_past(150, 10.6));
    }

    #[test]
    fn sizes_come_in_steps() {
        assert_eq!(bucket(144.0), 160);
        assert_eq!(bucket(160.0), 160);
        assert_eq!(bucket(160.5), 192);
        assert_ne!(file_name("https://a.b/1"), file_name("https://a.b/2"));
        assert_eq!(file_name("https://a.b/1").len(), 32);
    }
}
