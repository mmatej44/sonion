//! Titles as posters and as wide cards, alone and in grids.

use eframe::egui::{
    Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind,
    Ui, WidgetInfo, pos2, vec2,
};

use super::{
    Action, Destination, duration,
    icons::{Icon, Shade, shade},
    page,
    theme::{FRESH, MUTED, RADIUS, SECONDARY, SMALL_RADIUS, TEXT, Type},
    widgets::{
        choice, context_menu, cue_mark, focus_ring, hover, layout, mix, picture, placeholder,
        pressable, progress, rating, shadow, write,
    },
};
use crate::{
    addon::{Meta, PosterShape, manifest::kind_single},
    images::{Fit, Images, Shown},
    store::{MY_LIST, Store, Title, Unfinished},
};

pub const GAP: f32 = 16.0;
const LINE_GAP: f32 = 28.0;
/// The name and the facts under a picture.
pub const CAPTION: f32 = 8.0 + 20.0 + 16.0;

/// The parts of the app that tiles use. Borrowed one by one, so the titles themselves may
/// come from another part.
pub struct Stage<'a> {
    pub store: &'a Store,
    pub images: &'a mut Images,
    pub actions: &'a mut Vec<Action>,
}

/// What a tile needs to know about a title.
#[derive(Clone, Copy)]
pub enum Tile<'a> {
    Meta(&'a Meta),
    Title(&'a Title),
    Unfinished(&'a Unfinished),
}

impl Tile<'_> {
    pub fn id(&self) -> &str {
        match self {
            Self::Meta(meta) => &meta.id,
            Self::Title(title) => &title.id,
            Self::Unfinished(unfinished) => &unfinished.title.id,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Meta(meta) => &meta.name,
            Self::Title(title) => &title.name,
            Self::Unfinished(unfinished) => &unfinished.title.name,
        }
    }

    pub fn poster(&self) -> Option<&str> {
        match self {
            Self::Meta(meta) => meta.poster.as_deref(),
            Self::Title(title) => title.poster.as_deref(),
            Self::Unfinished(unfinished) => unfinished.title.poster.as_deref(),
        }
    }

    /// A wide picture without the poster's text: the episode's own if there is one.
    pub fn still(&self) -> Option<&str> {
        match self {
            Self::Meta(meta) => meta.background.as_deref(),
            Self::Title(title) => title.background.as_deref(),
            Self::Unfinished(unfinished) => unfinished
                .part
                .thumbnail
                .as_deref()
                .or(unfinished.title.background.as_deref()),
        }
    }

    fn logo(&self) -> Option<&str> {
        match self {
            Self::Meta(meta) => meta.logo.as_deref(),
            Self::Title(title) => title.logo.as_deref(),
            Self::Unfinished(unfinished) => unfinished.title.logo.as_deref(),
        }
    }

    fn released(&self) -> Option<&str> {
        match self {
            Self::Meta(meta) => meta.released.as_deref(),
            Self::Title(title) => title.released.as_deref(),
            Self::Unfinished(unfinished) => unfinished.title.released.as_deref(),
        }
    }

    fn rating(&self) -> Option<&str> {
        match self {
            Self::Meta(meta) => meta.rating.as_deref(),
            Self::Title(title) => title.rating.as_deref(),
            Self::Unfinished(unfinished) => unfinished.title.rating.as_deref(),
        }
    }

    fn kind(&self) -> &str {
        match self {
            Self::Meta(meta) => &meta.kind,
            Self::Title(title) => &title.kind,
            Self::Unfinished(unfinished) => &unfinished.title.kind,
        }
    }

    pub fn title(&self) -> Title {
        match self {
            Self::Meta(meta) => Title::from(*meta),
            Self::Title(title) => (*title).clone(),
            Self::Unfinished(unfinished) => unfinished.title.clone(),
        }
    }

    fn is_fresh(&self) -> bool {
        matches!(self, Self::Meta(meta) if meta.is_fresh())
    }
}

/// Where to go on, like `S2 E4, 24 min left`.
pub fn status(unfinished: &Unfinished) -> String {
    let left = unfinished.minutes_left().map(|minutes| {
        if unfinished.position > 0.0 {
            format!("{} left", duration(minutes))
        } else {
            duration(minutes)
        }
    });
    match (unfinished.part.code(), left) {
        (Some(code), Some(left)) => format!("{code}, {left}"),
        (code, left) => code.or(left).unwrap_or_default(),
    }
}

/// How many tiles go next to each other, and how wide each is to fill the line.
pub fn columns(width: f32, shape: PosterShape) -> (usize, f32) {
    let least = match shape {
        PosterShape::Poster | PosterShape::Square => (width * 0.115).clamp(140.0, 236.0),
        PosterShape::Landscape => (width * 0.225).clamp(232.0, 440.0),
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a handful"
    )]
    let count = (((width + GAP) / (least + GAP)).floor() as usize).max(1);
    #[expect(clippy::cast_precision_loss, reason = "a handful")]
    let tile = (width - GAP * (count - 1) as f32) / count as f32;
    (count, tile)
}

pub fn tile_height(width: f32, shape: PosterShape) -> f32 {
    (width / shape.ratio()).round() + CAPTION
}

/// Every tile, line under line. Only draws what can be seen. Returns how many lines are
/// left below the visible part, so the caller knows when to load more.
///
/// `group` tells the tiles apart from the same titles elsewhere on the page.
pub fn grid<'a>(
    ui: &mut Ui,
    stage: &mut Stage<'_>,
    group: Id,
    shape: PosterShape,
    count: usize,
    tile: impl Fn(usize) -> Tile<'a>,
) -> usize {
    let (across, width) = columns(ui.available_width(), shape);
    let height = tile_height(width, shape);
    let lines = count.div_ceil(across);
    #[expect(clippy::cast_precision_loss, reason = "not that many")]
    let total = (lines as f32 * (height + LINE_GAP) - LINE_GAP).max(0.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), total), Sense::hover());
    let seen = ui.clip_rect();
    let mut below = 0;
    for line in 0..lines {
        let first = cell(rect, 0, line, width, height);
        if first.top() > seen.bottom() {
            below = lines - line;
            break;
        }
        // Shadows reach a little further than the tiles.
        if first.bottom() + LINE_GAP < seen.top() {
            continue;
        }
        for column in 0..across {
            let index = line * across + column;
            if index < count {
                let place = cell(rect, column, line, width, height);
                if paint(ui, stage, group, place, shape, tile(index)) {
                    page::reveal(ui, place);
                }
            }
        }
    }
    below
}

/// Empty frames where tiles are about to be.
pub fn waiting(ui: &mut Ui, shape: PosterShape, lines: usize) {
    let (across, width) = columns(ui.available_width(), shape);
    let height = tile_height(width, shape);
    for line in 0..lines {
        if line > 0 {
            ui.add_space(LINE_GAP);
        }
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        for column in 0..across {
            let place = cell(rect, column, 0, width, height);
            let art = Rect::from_min_size(place.min, vec2(width, height - CAPTION));
            placeholder(ui, art, RADIUS);
        }
    }
}

#[expect(clippy::cast_precision_loss, reason = "rows and columns of posters")]
fn cell(rect: Rect, column: usize, line: usize, width: f32, height: f32) -> Rect {
    Rect::from_min_size(
        pos2(
            rect.left() + column as f32 * (width + GAP),
            rect.top() + line as f32 * (height + LINE_GAP),
        ),
        vec2(width, height),
    )
}

/// One title. True when the keyboard just got to it.
pub fn paint(
    ui: &mut Ui,
    stage: &mut Stage<'_>,
    group: Id,
    rect: Rect,
    shape: PosterShape,
    tile: Tile<'_>,
) -> bool {
    // The same title may be in several groups on a page.
    let id = group.with(tile.id());
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, tile.name()));
    if response.clicked() {
        stage
            .actions
            .push(Action::Go(Destination::title(tile.title())));
    }

    let art = Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() - CAPTION));
    let hover = hover(ui, &response);
    pressable(ui, &response, rect, |ui| {
        shadow(ui, art, RADIUS, 1.0);
        if shape == PosterShape::Landscape {
            still(ui, stage, art, tile);
        } else {
            poster(ui, stage, art, tile);
        }
        if hover > 0.0 {
            ui.painter().rect(
                art,
                RADIUS,
                Color32::from_white_alpha(16).gamma_multiply(hover),
                Stroke::new(1.5, Color32::from_white_alpha(150).gamma_multiply(hover)),
                StrokeKind::Inside,
            );
        }
        if tile.is_fresh() {
            badge(ui, art.min + vec2(8.0, 8.0), "New release");
        }
        caption(ui, rect.with_min_y(art.bottom() + 8.0), tile, hover);
    });
    focus_ring(ui, &response, art, RADIUS);
    menu(stage, &response, tile);
    response.gained_focus()
}

fn poster(ui: &mut Ui, stage: &mut Stage<'_>, art: Rect, tile: Tile<'_>) {
    let shown = tile.poster().map_or(Shown::Missing, |url| {
        stage.images.get(ui.ctx(), url, art.size(), Fit::Cover)
    });
    picture(ui, art, RADIUS, shown);
    if matches!(shown, Shown::Missing) {
        let width = art.width() - 24.0;
        let name = layout(ui, tile.name(), Type::CAPTION, SECONDARY, width, 5);
        ui.painter()
            .galley(art.min + vec2(12.0, 12.0), name, SECONDARY);
    }
    if stage.store.unfinished(tile.id()).is_some() {
        cue_mark(ui, pos2(art.right() - 15.0, art.top() + 15.0), 1.0);
    }
}

/// A wide picture with the lettering of the title on it.
fn still(ui: &mut Ui, stage: &mut Stage<'_>, art: Rect, tile: Tile<'_>) {
    let shown = tile
        .still()
        .or(tile.poster())
        .map_or(Shown::Missing, |url| {
            stage.images.get(ui.ctx(), url, art.size(), Fit::Cover)
        });
    picture(ui, art, RADIUS, shown);
    // An episode's own picture says more than the name of the series.
    let is_episode =
        matches!(tile, Tile::Unfinished(unfinished) if unfinished.part.thumbnail.is_some());
    if !is_episode {
        lettering(ui, stage, art, tile);
    }
    if let Tile::Unfinished(unfinished) = tile
        && unfinished.fraction() > 0.0
    {
        let inside = art.shrink(12.0);
        let line = inside.with_min_y(inside.bottom() - 4.0);
        let corners = CornerRadius::from(RADIUS);
        let lower = art.with_min_y(art.bottom() - 48.0);
        let round = CornerRadius {
            nw: 0,
            ne: 0,
            ..corners
        };
        let dark = Color32::from_black_alpha(150);
        shade(ui.painter(), lower, round, Shade::Down, dark);
        progress(ui, line, unfinished.fraction());
    }
}

fn lettering(ui: &mut Ui, stage: &mut Stage<'_>, art: Rect, tile: Tile<'_>) {
    let most = vec2(art.width() * 0.44, art.height() * 0.36);
    let logo = tile
        .logo()
        .map(|url| stage.images.get(ui.ctx(), url, most, Fit::Contain));
    let left = art.left() + (art.width() * 0.05).round();
    let dark = Color32::from_black_alpha(140);
    let side = art.with_max_x(art.left() + art.width() * 0.7);
    let round = CornerRadius {
        ne: 0,
        se: 0,
        ..CornerRadius::from(RADIUS)
    };
    match logo {
        // Dark lettering cannot be read on most pictures.
        Some(Shown::Ready(logo)) if logo.luma > 0.2 => {
            shade(ui.painter(), side, round, Shade::Left, dark);
            let size = logo.size * (most.x / logo.size.x).min(most.y / logo.size.y);
            let corner = pos2(left, art.center().y - size.y / 2.0);
            ui.painter().image(
                logo.texture,
                Rect::from_min_size(corner, size),
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                Color32::WHITE.gamma_multiply(logo.opacity),
            );
        }
        Some(Shown::Loading) => {}
        _ => {
            shade(ui.painter(), side, round, Shade::Left, dark);
            let name = layout(ui, tile.name(), Type::SECTION, TEXT, art.width() * 0.5, 3);
            let at = pos2(left, art.center().y - name.size().y / 2.0);
            ui.painter().galley(at, name, TEXT);
        }
    }
}

/// The small red label of something that came out lately.
fn badge(ui: &Ui, at: Pos2, label: &str) {
    let text = layout(ui, label, Type::BADGE, TEXT, 200.0, 1);
    let rect = Rect::from_min_size(at, vec2((text.size().x + 14.0).round(), 20.0));
    ui.painter().rect_filled(rect, SMALL_RADIUS, FRESH);
    ui.painter()
        .galley(rect.center() - text.size() / 2.0, text, TEXT);
}

fn caption(ui: &Ui, rect: Rect, tile: Tile<'_>, hover: f32) {
    let name = layout(ui, tile.name(), Type::CAPTION, TEXT, rect.width(), 1);
    ui.painter().galley(rect.min, name, TEXT);
    let color = mix(MUTED, SECONDARY, hover);
    let mut x = rect.left();
    let y = rect.top() + 20.0;
    if let Tile::Unfinished(unfinished) = tile {
        let status = layout(ui, status(unfinished), Type::META, color, rect.width(), 1);
        ui.painter().galley(pos2(x, y), status, color);
        return;
    }
    if let Some(stars) = tile.rating() {
        x = rating(ui, pos2(x, y), stars, Type::FIGURE_SMALL) + 8.0;
    }
    let kind = kind_single(tile.kind());
    for fact in tile.released().into_iter().chain([kind.as_str()]) {
        // Half a word is worse than none.
        let fact = layout(ui, fact, Type::META, color, f32::INFINITY, 1);
        if x + fact.size().x > rect.right() + 1.0 {
            break;
        }
        let end = x + fact.size().x;
        ui.painter().galley(pos2(x, y), fact, color);
        x = end + 8.0;
    }
}

/// What a right click on a title offers.
fn menu(stage: &mut Stage<'_>, response: &Response, tile: Tile<'_>) {
    context_menu(response, 248.0, |ui| {
        if is_on_list(ui, MY_LIST, stage.store.is_saved(tile.id())) {
            stage.actions.push(Action::Save(tile.title()));
        }
        for list in &stage.store.lists {
            if is_on_list(ui, &list.name, list.has(tile.id())) {
                stage
                    .actions
                    .push(Action::Enlist(list.name.clone(), tile.title()));
            }
        }
        if stage.store.unfinished(tile.id()).is_some()
            && choice(ui, "Remove from Continue watching", Some(Icon::Close))
        {
            stage.actions.push(Action::Dismiss(tile.id().to_owned()));
        }
    });
}

/// A row that puts something on a list or takes it off. True when it was used.
pub fn is_on_list(ui: &mut Ui, list: &str, is_on: bool) -> bool {
    let (label, icon) = if is_on {
        (format!("Remove from {list}"), Icon::Check)
    } else {
        (format!("Add to {list}"), Icon::Plus)
    };
    choice(ui, &label, Some(icon))
}

/// The place of a title in a list of ten, as tall as its poster allows.
pub fn numeral(ui: &Ui, art: Rect, left: f32, rank: usize) {
    let height = art.height() * 0.74;
    let style = Type::DISPLAY.sized(height);
    let color = Color32::from_white_alpha(58);
    let text = layout(ui, rank.to_string(), style, color, f32::INFINITY, 1);
    // The last digit goes a little behind the poster.
    let right = art.left() + art.width() * 0.09;
    let x = (right - text.size().x).max(left - art.width() * 0.04);
    // Figures stand on a line that is a fifth of their size above the end of the text.
    let at = pos2(x, art.bottom() - text.size().y + height * 0.14);
    write(ui, at, rank.to_string(), style, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fill_the_line() {
        for width in [320.0, 896.0, 1200.0, 1536.0, 2200.0] {
            for shape in [PosterShape::Poster, PosterShape::Landscape] {
                let (count, tile) = columns(width, shape);
                #[expect(clippy::cast_precision_loss, reason = "a handful")]
                let used = tile * count as f32 + GAP * (count - 1) as f32;
                assert!((used - width).abs() < 0.01, "{width}: {used}");
                assert!(tile >= 140.0);
            }
        }
        assert_eq!(columns(1200.0, PosterShape::Poster).0, 7);
        assert_eq!(columns(1200.0, PosterShape::Landscape).0, 4);
        assert_eq!(columns(100.0, PosterShape::Poster).0, 1);
    }
}
