//! What the pages have in common: a column to line up with, and a heading.

use eframe::egui::{
    Align, Context, Frame, Id, Layout, Margin, Rect, ScrollArea, Sense, Ui, UiBuilder, Vec2, pos2,
    vec2,
};

use super::{
    theme::{CARD, CARD_RADIUS, CONTROL, PAGE_WIDTH, SECONDARY, TEXT, TOP, Type},
    widgets::{PILLS, layout, write},
};

/// The space at both sides of a page. It grows with the window.
pub fn margin(width: f32) -> f32 {
    let share = (width * 0.032 / 4.0).round() * 4.0;
    let rest = ((width - PAGE_WIDTH) / 2.0).round();
    share.clamp(24.0, 72.0).max(rest)
}

/// How much larger everything is in a large window, so that it does not get lost in there. Takes
/// the size the window has without that.
pub fn zoom(window: Vec2) -> f32 {
    const LARGE: Vec2 = vec2(2048.0, 1080.0);
    let zoom = (window.x / LARGE.x).min(window.y / LARGE.y);
    // In steps, because all letters are drawn anew for each of them.
    ((zoom * 20.0).floor() / 20.0).clamp(1.0, 3.0)
}

/// A page that scrolls. It begins below the menu, and goes on behind it.
pub fn scroll<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    scroll_from(ui, TOP, contents)
}

/// Like [`scroll`], for a page that begins somewhere else.
pub fn scroll_from<R>(ui: &mut Ui, top: f32, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            column(ui, |ui| {
                ui.add_space(top);
                let result = contents(ui);
                ui.add_space(24.0);
                result
            })
        })
        .inner
}

/// The column that everything on a page lines up with.
pub fn column<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let window = ui.available_width();
    let side = margin(window);
    let left = ui.max_rect().left() + side;
    let size = vec2(window - 2.0 * side, f32::INFINITY);
    let rect = Rect::from_min_size(pos2(left, ui.cursor().top()), size);
    ui.scope_builder(UiBuilder::new().max_rect(rect), contents)
        .inner
}

/// The space between the edge of a card and the rows on it.
pub const CARD_SIDE: f32 = 20.0;

/// Rows that belong together, on a card.
pub fn card<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(CARD)
        .corner_radius(CARD_RADIUS)
        .inner_margin(Margin::symmetric(20, 0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            contents(ui)
        })
        .inner
}

/// Whether nothing is above this row on its card. All others have a line between them.
pub fn is_first(ui: &Ui, row: Rect) -> bool {
    row.top() < ui.max_rect().top() + 1.0
}

/// Scrolls until this can be seen, and is not below the menu. For what the keyboard is on.
pub fn reveal(ui: &Ui, rect: Rect) {
    let clear = rect.with_min_y(rect.top() - TOP);
    ui.scroll_to_rect(clear.with_max_y(rect.bottom() + 24.0), None);
}

fn free() -> Id {
    Id::unique("kept free")
}

/// Keeps messages away from something at the lower edge of the window, for this frame.
pub fn keep_free(ctx: &Context, height: f32) {
    ctx.data_mut(|data| data.insert_temp(free(), height));
}

pub fn take_kept_free(ctx: &Context) -> f32 {
    ctx.data_mut(|data| data.remove_temp(free()))
        .unwrap_or_default()
}

/// Puts widgets at a fixed place. What follows stays where it was.
pub fn place<R>(ui: &mut Ui, rect: Rect, layout: Layout, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
    contents(&mut child)
}

/// Like [`place`], from the right edge towards the left.
pub fn place_right<R>(ui: &mut Ui, rect: Rect, contents: impl FnOnce(&mut Ui) -> R) -> R {
    place(ui, rect, Layout::right_to_left(Align::Center), contents)
}

/// Pills to choose from, on more than one line if they have to. Leaves some room at the end of
/// the first line, and returns that line.
pub fn choices(ui: &mut Ui, end: f32, contents: impl FnOnce(&mut Ui)) -> Rect {
    let line = ui.available_rect_before_wrap();
    let line = line.with_max_y(line.top() + PILLS);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = PILLS;
        ui.set_max_width(line.width() - end);
        ui.horizontal_wrapped(contents);
    });
    line
}

/// The title of a page, with a quieter note behind it. Returns the line it is on.
pub fn heading(ui: &mut Ui, title: &str, note: Option<&str>) -> Rect {
    let width = ui.available_width();
    let galley = layout(ui, title, Type::TITLE, TEXT, width * 0.7, 1);
    let (rect, _) = ui.allocate_exact_size(vec2(width, CONTROL), Sense::hover());
    let top = rect.center().y - galley.size().y / 2.0;
    let end = rect.left() + galley.size().x;
    ui.painter().galley(pos2(rect.left(), top), galley, TEXT);
    if let Some(note) = note {
        // On the baseline of the title, not in its middle.
        write(
            ui,
            pos2(end + 12.0, top + 11.0),
            note,
            Type::BODY,
            SECONDARY,
        );
    }
    ui.add_space(20.0);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_windows_get_large_letters() {
        for (window, wanted) in [
            (vec2(1280.0, 800.0), 1.0),
            (vec2(1920.0, 1040.0), 1.0),
            // With the bars of the system around it, and without them.
            (vec2(2560.0, 1360.0), 1.25),
            (vec2(2560.0, 1440.0), 1.25),
            (vec2(3840.0, 2080.0), 1.85),
            // A very wide one is not taller for that.
            (vec2(3440.0, 1360.0), 1.25),
        ] {
            assert!(
                (zoom(window) - wanted).abs() < 0.001,
                "{window:?}: {}",
                zoom(window)
            );
        }
    }

    #[test]
    fn margins_grow_with_the_window() {
        assert!((margin(960.0) - 32.0).abs() < 0.01);
        assert!((margin(1280.0) - 40.0).abs() < 0.01);
        assert!((margin(1920.0) - 60.0).abs() < 0.01);
        // Beyond this the page stays as it is and the margin takes the rest.
        assert!((margin(3840.0) - (3840.0 - PAGE_WIDTH) / 2.0).abs() < 0.01);
        assert!((margin(400.0) - 24.0).abs() < 0.01);
    }
}
