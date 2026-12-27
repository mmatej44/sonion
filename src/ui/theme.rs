//! Every color, size and curve of the interface.
//!
//! The picture of a film lights the whole room, so surfaces are white with little opacity, and what
//! is behind them comes through.

use std::sync::{Arc, OnceLock};

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke,
    TextStyle, Theme, Vec2,
    style::{ScrollFadeStyle, ScrollStyle, WidgetVisuals},
};

const fn white(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
}

/// Behind everything, until a picture lights the room.
pub const WALL: Color32 = Color32::from_rgb(0x12, 0x0d, 0x0a);
/// The most light a wall may give back, so that text on it stays readable. Relative luminance.
pub const WALL_LIGHT: f32 = 0.05;

// Surfaces, from quiet to loud.
pub const CARD: Color32 = white(18);
pub const RAISED: Color32 = white(33);
/// A raised surface under the pointer.
pub const LIFTED: Color32 = white(51);
/// Glass, where the graphics card cannot make any.
pub const PANE: Color32 = Color32::from_rgb(0x2a, 0x24, 0x20);
pub const HAIRLINE: Color32 = white(24);
/// The edge that catches light on an active row.
pub const HIGHLIGHT: Color32 = white(36);

// Text.
pub const TEXT: Color32 = Color32::WHITE;
pub const SECONDARY: Color32 = white(206);
/// Captions and icons. On raised surfaces use [`SECONDARY`], which stays readable there.
pub const MUTED: Color32 = white(170);
/// Text on white and on the lamp color.
pub const INK: Color32 = Color32::from_rgb(0x16, 0x12, 0x10);

/// The lamp: progress, the cue mark, the star of a rating, the stream that play takes and
/// keyboard focus. Nothing else.
pub const LAMP: Color32 = Color32::from_rgb(0xf6, 0xbb, 0x3f);
/// The badge on what came out lately.
pub const FRESH: Color32 = Color32::from_rgb(0xe6, 0x0a, 0x14);
pub const NEGATIVE: Color32 = Color32::from_rgb(0xff, 0xa6, 0xa2);

// Shape.
/// The menu on top, and where pages begin below it.
pub const BAR: f32 = 52.0;
pub const BAR_TOP: f32 = 16.0;
pub const TOP: f32 = BAR_TOP + BAR + 24.0;
/// Pages stop growing here, so lines on a television stay readable.
pub const PAGE_WIDTH: f32 = 2200.0;
pub const CONTROL: f32 = 40.0;
/// Buttons are round at their ends.
pub const PILL: u8 = 20;
/// Rows, menus and posters.
pub const RADIUS: u8 = 12;
pub const CARD_RADIUS: u8 = 16;
pub const HERO_RADIUS: u8 = 28;
pub const SMALL_RADIUS: u8 = 4;
pub const ICON: f32 = 18.0;

// Time, in seconds.
pub const QUICK: f32 = 0.16;
pub const ENTER: f32 = 0.42;
/// How long one picture takes to make room for the next.
pub const DISSOLVE: f32 = 0.9;

/// A text style: size, line height and face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub size: f32,
    pub line: f32,
    face: Face,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Face {
    /// Manrope, in two weights.
    Text,
    Strong,
    /// Manrope with figures that line up.
    Figures,
    /// Space Grotesk, for names and headings.
    Display,
}

impl Type {
    /// The name of a film when there is no logo for it.
    pub const DISPLAY: Self = Self::new(44.0, 48.0, Face::Display);
    pub const TITLE: Self = Self::new(28.0, 36.0, Face::Display);
    pub const HEADING: Self = Self::new(22.0, 28.0, Face::Display);
    pub const SECTION: Self = Self::new(17.0, 24.0, Face::Display);
    pub const BODY: Self = Self::new(14.0, 20.0, Face::Text);
    pub const STRONG: Self = Self::new(14.0, 20.0, Face::Strong);
    pub const SMALL: Self = Self::new(13.0, 20.0, Face::Text);
    pub const CAPTION: Self = Self::new(13.0, 20.0, Face::Strong);
    pub const META: Self = Self::new(12.0, 16.0, Face::Text);
    pub const BADGE: Self = Self::new(10.0, 12.0, Face::Strong);
    /// Resolutions, sizes and times, which have to line up.
    pub const FIGURE: Self = Self::new(13.0, 20.0, Face::Figures);
    pub const FIGURE_SMALL: Self = Self::new(12.0, 16.0, Face::Figures);

    const fn new(size: f32, line: f32, face: Face) -> Self {
        Self { size, line, face }
    }

    /// The same face in another size, for figures as tall as a poster.
    pub const fn sized(self, size: f32) -> Self {
        Self::new(size, size, self.face)
    }

    pub fn font(self) -> FontId {
        let family = match self.face {
            Face::Text => FontFamily::Proportional,
            Face::Strong => named(0),
            Face::Display => named(1),
            Face::Figures => FontFamily::Monospace,
        };
        FontId::new(self.size, family)
    }
}

fn named(index: usize) -> FontFamily {
    static NAMES: OnceLock<[Arc<str>; 2]> = OnceLock::new();
    let names = NAMES.get_or_init(|| ["strong".into(), "display".into()]);
    FontFamily::Name(names[index].clone())
}

/// The one curve everything moves on, `cubic-bezier(0.22, 1, 0.36, 1)`.
pub fn ease(progress: f32) -> f32 {
    let (x, bezier) = (progress.clamp(0.0, 1.0), |s: f32, a: f32, b: f32| {
        let rest = 1.0 - s;
        3.0 * rest * rest * s * a + 3.0 * rest * s * s * b + s * s * s
    });
    // The curve gives time and value for a hidden third number, so look that one up first.
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..18 {
        let middle = f32::midpoint(low, high);
        if bezier(middle, 0.22, 0.36) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    bezier(f32::midpoint(low, high), 1.0, 1.0)
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(Theme::Dark);
    ctx.global_style_mut(style);
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    let faces: [(&str, &'static [u8], FontFamily); 4] = [
        (
            "text",
            include_bytes!("../../assets/fonts/Manrope-Medium.ttf"),
            FontFamily::Proportional,
        ),
        (
            "strong",
            include_bytes!("../../assets/fonts/Manrope-SemiBold.ttf"),
            named(0),
        ),
        (
            "display",
            include_bytes!("../../assets/fonts/SpaceGrotesk-Bold.ttf"),
            named(1),
        ),
        (
            "figures",
            include_bytes!("../../assets/fonts/Manrope-Figures.ttf"),
            FontFamily::Monospace,
        ),
    ];
    for (name, bytes, family) in faces {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
        let mut chain = vec![name.to_owned()];
        // It has no Greek and no Cyrillic letters.
        if name == "display" {
            chain.push("strong".to_owned());
        }
        fonts.families.insert(family, chain);
    }
    fonts
}

fn style(style: &mut egui::Style) {
    style.text_styles = [
        (TextStyle::Heading, Type::HEADING.font()),
        (TextStyle::Body, Type::BODY.font()),
        (TextStyle::Button, Type::BODY.font()),
        (TextStyle::Small, Type::META.font()),
        (TextStyle::Monospace, Type::FIGURE.font()),
    ]
    .into();
    style.animation_time = QUICK;

    let spacing = &mut style.spacing;
    spacing.item_spacing = Vec2::ZERO;
    spacing.button_padding = Vec2::new(12.0, 8.0);
    spacing.interact_size = Vec2::new(CONTROL, CONTROL);
    spacing.menu_margin = Margin::same(6);
    spacing.scroll = ScrollStyle {
        bar_width: 8.0,
        floating_width: 4.0,
        floating_allocated_width: 0.0,
        bar_inner_margin: 4.0,
        bar_outer_margin: 4.0,
        foreground_color: false,
        fade: ScrollFadeStyle {
            strength: 0.0,
            size: 0.0,
        },
        ..ScrollStyle::floating()
    };

    let interaction = &mut style.interaction;
    interaction.selectable_labels = false;
    interaction.tooltip_delay = 0.4;

    let visuals = &mut style.visuals;
    visuals.panel_fill = WALL;
    visuals.window_fill = PANE;
    visuals.window_stroke = Stroke::new(1.0, HAIRLINE);
    visuals.window_corner_radius = CARD_RADIUS.into();
    visuals.menu_corner_radius = CARD_RADIUS.into();
    visuals.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    visuals.popup_shadow = visuals.window_shadow;
    visuals.extreme_bg_color = CARD;
    visuals.faint_bg_color = CARD;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = Color32::from_white_alpha(72);
    visuals.selection.stroke = Stroke::new(1.0, TEXT);
    visuals.text_cursor.stroke = Stroke::new(1.5, TEXT);
    visuals.hyperlink_color = TEXT;
    let quiet = |fill: Color32| WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: Stroke::NONE,
        corner_radius: RADIUS.into(),
        fg_stroke: Stroke::new(1.0, TEXT),
        expansion: 0.0,
    };
    visuals.widgets.noninteractive = WidgetVisuals {
        bg_stroke: Stroke::new(1.0, HAIRLINE),
        ..quiet(CARD)
    };
    // These also color the scroll bars.
    visuals.widgets.inactive = quiet(LIFTED);
    visuals.widgets.hovered = quiet(Color32::from_white_alpha(84));
    visuals.widgets.active = quiet(Color32::from_white_alpha(112));
    visuals.widgets.open = quiet(LIFTED);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curve_starts_fast_and_lands_softly() {
        assert!(ease(0.0).abs() < 1e-3);
        assert!((ease(1.0) - 1.0).abs() < 1e-3);
        assert!(ease(0.25) > 0.6);
        let steps: Vec<f32> = (0..=50_u8).map(|n| ease(f32::from(n) / 50.0)).collect();
        assert!(steps.windows(2).all(|pair| pair[0] <= pair[1] + 1e-4));
    }

    /// Relative luminance, as WCAG defines it.
    fn light(color: Color32) -> f32 {
        let [r, g, b, _] = egui::Rgba::from(color).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        // The brightest wall there may be, and the darkest one.
        let bright = (0..=255)
            .rev()
            .map(Color32::from_gray)
            .find(|gray| light(*gray) <= WALL_LIGHT)
            .expect("a gray");
        for wall in [bright, WALL, Color32::BLACK] {
            for surface in [Color32::TRANSPARENT, CARD] {
                let surface = wall.blend(surface);
                for text in [TEXT, SECONDARY, MUTED, LAMP, NEGATIVE] {
                    let contrast = contrast(surface.blend(text), surface);
                    assert!(contrast >= 4.5, "{text:?} on {surface:?}: {contrast}");
                }
            }
            let raised = wall.blend(RAISED);
            for text in [TEXT, SECONDARY] {
                let contrast = contrast(raised.blend(text), raised);
                assert!(contrast >= 4.5, "{text:?} on {raised:?}: {contrast}");
            }
        }
        for button in [TEXT, LAMP] {
            assert!(contrast(INK, button) >= 4.5);
        }
        assert!(contrast(TEXT, FRESH) >= 4.5);
        assert!(contrast(TEXT, PANE) >= 4.5);
    }
}
