//! Line icons from Lucide, drawn at exactly the size they are shown.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use anyhow::{Context as _, Result};
use eframe::egui::{
    self, Color32, ColorImage, IconData, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions,
    pos2, vec2,
};
use resvg::{tiny_skia, usvg};

macro_rules! icons {
    ($($name:ident = $file:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon {
            /// The mark of the app.
            Mark,
            $($name,)*
        }

        impl Icon {
            #[cfg(test)]
            const ALL: &[Self] = &[Self::Mark, $(Self::$name,)*];

            fn source(self) -> &'static str {
                match self {
                    Self::Mark => include_str!("../../assets/mark.svg"),
                    $(Self::$name => include_str!(concat!("../../assets/icons/", $file, ".svg")),)*
                }
            }
        }
    };
}

icons! {
    ArrowDown = "arrow-down",
    ArrowLeft = "arrow-left",
    ArrowUp = "arrow-up",
    Audio = "audio-lines",
    Back10 = "rotate-ccw",
    Check = "check",
    ChevronDown = "chevron-down",
    ChevronLeft = "chevron-left",
    ChevronRight = "chevron-right",
    Clapperboard = "clapperboard",
    Close = "x",
    Copy = "copy",
    Enlist = "list-plus",
    External = "external-link",
    Forward10 = "rotate-cw",
    Gear = "settings",
    Info = "info",
    Maximize = "maximize",
    Minimize = "minimize",
    Minus = "minus",
    More = "ellipsis",
    Next = "skip-forward",
    Pause = "pause",
    Play = "play",
    Plug = "plug",
    Plus = "plus",
    Search = "search",
    Sliders = "sliders-horizontal",
    Star = "star",
    Subtitles = "captions",
    Trash = "trash-2",
    Volume = "volume-2",
    VolumeLow = "volume-1",
    VolumeOff = "volume-x",
}

type Cache = Arc<Mutex<HashMap<(Icon, u32), TextureHandle>>>;

impl Icon {
    /// Paints the icon with its middle at `center`.
    pub fn paint(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        let ctx = painter.ctx();
        let scale = ctx.pixels_per_point();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "small"
        )]
        let pixels = (size * scale).round().max(1.0) as u32;
        let cache = ctx.data_mut(|data| data.get_temp_mut_or_default::<Cache>(Id::NULL).clone());
        let texture = {
            let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache
                .entry((self, pixels))
                .or_insert_with(|| {
                    let image = self.draw(pixels).unwrap_or_else(|err| {
                        tracing::error!("{self:?} cannot be drawn: {err:#}");
                        ColorImage::filled([1, 1], Color32::TRANSPARENT)
                    });
                    ctx.load_texture(format!("{self:?}"), image, TextureOptions::LINEAR)
                })
                .id()
        };
        // On whole pixels, or thin lines turn into grey smears.
        #[expect(clippy::cast_precision_loss, reason = "small")]
        let side = pixels as f32 / scale;
        let corner = (center - vec2(side, side) / 2.0).to_vec2() * scale;
        let corner = pos2(corner.x.round() / scale, corner.y.round() / scale);
        painter.image(
            texture,
            Rect::from_min_size(corner, vec2(side, side)),
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            color,
        );
    }

    fn draw(self, pixels: u32) -> Result<ColorImage> {
        // Lines keep about the same weight at every size. Solid shapes for what plays.
        let mut source = self
            .source()
            .replace("currentColor", "#fff")
            .replace("stroke-width=\"2\"", "stroke-width=\"1.75\"");
        if matches!(self, Self::Play | Self::Pause | Self::Next | Self::Star) {
            source = source.replace("fill=\"none\"", "fill=\"#fff\"");
        }
        let canvas = render(&source, pixels)?;
        let pixels = canvas
            .pixels()
            .iter()
            .map(|pixel| Color32::from_white_alpha(pixel.alpha()))
            .collect();
        Ok(ColorImage::new(
            [canvas.width() as usize, canvas.height() as usize],
            pixels,
        ))
    }
}

/// The icon of the window.
pub fn window_icon() -> Result<IconData> {
    let canvas = render(include_str!("../../assets/sonion.svg"), 256)?;
    let (width, height) = (canvas.width(), canvas.height());
    let rgba = canvas
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    Ok(IconData {
        rgba,
        width,
        height,
    })
}

fn render(source: &str, pixels: u32) -> Result<tiny_skia::Pixmap> {
    let tree = usvg::Tree::from_str(
        source,
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )?;
    let mut canvas = tiny_skia::Pixmap::new(pixels, pixels).context("no size")?;
    #[expect(clippy::cast_precision_loss, reason = "small")]
    let scale = pixels as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut canvas.as_mut(),
    );
    Ok(canvas)
}

/// Where a gradient gets darker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shade {
    Down,
    Up,
    Left,
}

/// Darkens a picture towards one side, so text on it can be read.
///
/// The gradient is a texture, because only then it can have round corners.
pub fn shade(
    painter: &Painter,
    rect: Rect,
    radius: impl Into<egui::CornerRadius>,
    side: Shade,
    color: Color32,
) {
    type Cached = Arc<Mutex<HashMap<Shade, TextureHandle>>>;
    const STEPS: u8 = 64;
    let ctx = painter.ctx();
    let cache = ctx.data_mut(|data| data.get_temp_mut_or_default::<Cached>(Id::NULL).clone());
    let texture = cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(side)
        .or_insert_with(|| {
            let mut pixels: Vec<Color32> = (0..STEPS)
                .map(|step| {
                    let t = f32::from(step) / f32::from(STEPS - 1);
                    // Slow at both ends, so no edge shows where it begins.
                    let smooth = t * t * (3.0 - 2.0 * t);
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a byte"
                    )]
                    Color32::from_white_alpha((smooth * 255.0).round() as u8)
                })
                .collect();
            if side != Shade::Down {
                pixels.reverse();
            }
            let steps = usize::from(STEPS);
            let size = if side == Shade::Left {
                [steps, 1]
            } else {
                [1, steps]
            };
            ctx.load_texture(
                "shade",
                ColorImage::new(size, pixels),
                TextureOptions::LINEAR,
            )
        })
        .id();
    painter.add(
        egui::epaint::RectShape::filled(rect, radius, color)
            .with_texture(texture, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_can_be_drawn() {
        for icon in Icon::ALL {
            let image = icon.draw(18).expect("icon");
            assert_eq!(image.resolution(), [18, 18]);
            let visible = image
                .pixels()
                .iter()
                .filter(|pixel| pixel.a() > 128)
                .count();
            assert!(visible > 10, "{icon:?} is empty");
        }
        let icon = window_icon().expect("window icon");
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
