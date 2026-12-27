//! A line of titles that goes on past the edge of the window.

use eframe::egui::{
    Id, Rect, ScrollArea, Sense, Ui, UiBuilder, Vec2, pos2,
    scroll_area::{ScrollBarVisibility, ScrollSource},
    style::ScrollAnimation,
    vec2,
};

use super::{
    icons::Icon,
    page,
    theme::{TEXT, Type},
    widgets::{Button, layout, round_button},
};

/// Shadows need this much room above and below.
const ROOM: f32 = 40.0;
/// The heading, and what is between it and the titles.
pub const HEAD: f32 = 32.0 + 12.0;
/// How long it takes to go on by a page.
const TURN: f32 = 0.5;

pub struct Strip<'a> {
    pub id: Id,
    pub title: &'a str,
    /// Whether there is more than this line can show.
    pub has_all: bool,
    pub count: usize,
    pub cell: Vec2,
    pub gap: f32,
}

/// What became of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Strolled {
    pub wants_all: bool,
    /// How many titles still wait on the right.
    pub ahead: usize,
}

/// Where a strip was in the frame before.
#[derive(Clone, Copy, Default)]
struct Place {
    offset: f32,
    most: f32,
}

impl Strip<'_> {
    /// Draws the titles that can be seen. `paint` says whether the keyboard just got to one.
    pub fn show(
        self,
        ui: &mut Ui,
        mut paint: impl FnMut(&mut Ui, usize, Rect) -> bool,
    ) -> Strolled {
        let mut strolled = Strolled::default();
        let last: Place = ui.data(|data| data.get_temp(self.id)).unwrap_or_default();
        let pitch = self.cell.x + self.gap;
        let mut turn = 0.0;

        let width = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(width, HEAD), Sense::hover());
        let line = head.with_max_y(head.top() + 32.0);
        let title = layout(ui, self.title, Type::HEADING, TEXT, width * 0.6, 1);
        let at = pos2(line.left(), line.center().y - title.size().y / 2.0);
        ui.painter().galley(at, title, TEXT);
        page::place_right(ui, line, |ui| {
            if last.most > 1.0 {
                // By as many titles as fit, so none is ever cut in half on the left.
                let whole = ((width + self.gap) / pitch).floor().max(1.0) * pitch;
                let is_on = last.offset < last.most - 1.0;
                if round_button(ui, Icon::ChevronRight, "Next titles", is_on).clicked() {
                    turn = whole;
                }
                ui.add_space(8.0);
                let is_on = last.offset > 1.0;
                if round_button(ui, Icon::ChevronLeft, "Titles before", is_on).clicked() {
                    turn = -whole;
                }
                ui.add_space(8.0);
            }
            if self.has_all {
                strolled.wants_all = ui.add(Button::quiet("See all").low()).clicked();
            }
        });

        let (place, _) = ui.allocate_exact_size(vec2(width, self.cell.y), Sense::hover());
        let window = ui.clip_rect();
        let view = Rect::from_x_y_ranges(window.x_range(), place.y_range());
        if !window.expand(ROOM).intersects(view) {
            strolled.ahead = self.count;
            return strolled;
        }
        let view = view.expand2(vec2(0.0, ROOM));
        let side = place.left() - view.left();
        #[expect(clippy::cast_precision_loss, reason = "not that many")]
        let total = 2.0 * side + self.count as f32 * pitch - self.gap;
        let mut focused = None;
        let mut child = ui.new_child(UiBuilder::new().id_salt(self.id).max_rect(view));
        let area = ScrollArea::horizontal()
            .id_salt("strip")
            .auto_shrink(false)
            .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
            .scroll_source(ScrollSource {
                scroll_bar: false,
                ..ScrollSource::default()
            })
            .show(&mut child, |ui| {
                if turn != 0.0 {
                    // Never between two titles, even when it is still on its way.
                    let start = ((last.offset + turn) / pitch).round() * pitch - last.offset;
                    let animation = ScrollAnimation::duration(TURN);
                    ui.scroll_with_delta_animation(vec2(-start, 0.0), animation);
                }
                let size = vec2(total.max(view.width()), view.height());
                let (inside, _) = ui.allocate_exact_size(size, Sense::hover());
                let seen = ui.clip_rect();
                for index in 0..self.count {
                    #[expect(clippy::cast_precision_loss, reason = "not that many")]
                    let left = inside.left() + side + index as f32 * pitch;
                    if left > seen.right() {
                        strolled.ahead = self.count - index;
                        break;
                    }
                    if left + self.cell.x < seen.left() {
                        continue;
                    }
                    let cell = Rect::from_min_size(pos2(left, inside.top() + ROOM), self.cell);
                    if paint(ui, index, cell) {
                        ui.scroll_to_rect(cell.expand2(vec2(side, 0.0)), None);
                        focused = Some(cell);
                    }
                }
            });
        // The scroll area above takes what is scrolled to inside of it, so ask once more.
        if let Some(cell) = focused {
            page::reveal(ui, cell.union(head));
        }
        let place = Place {
            offset: area.state.clamped_offset().x,
            most: (area.content_size.x - area.inner_rect.width()).max(0.0),
        };
        ui.data_mut(|data| data.insert_temp(self.id, place));
        strolled
    }
}

/// Whether something of this height at the cursor is worth getting ready.
pub fn is_near(ui: &Ui, height: f32) -> bool {
    const AHEAD: f32 = 320.0;
    let top = ui.cursor().top();
    let window = ui.clip_rect();
    top < window.bottom() + AHEAD && top + height > window.top() - AHEAD
}
