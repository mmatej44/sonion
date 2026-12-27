//! The menu on top. It is a piece of glass: pages scroll below it, and a drop of the same glass
//! travels to the tab you go to.

use eframe::egui::{
    Align2, Area, Color32, Context, CursorIcon, Frame, Id, LayerId, Margin, Order, Rect, Response,
    RichText, Role, Sense, TextEdit, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use super::{
    Action, Destination,
    glass::{self, Look, Pane},
    icons::Icon,
    motion::{self, Spring},
    page,
    theme::{BAR, BAR_TOP, ICON, MUTED, SECONDARY, TEXT, Type},
    widgets::{focus_ring, hover, layout, mix, pressable},
};

/// The space around the drop. What is left is its height.
const INSET: f32 = 8.0;
const CELL: f32 = BAR - 2.0 * INSET;
const GAP: f32 = 4.0;
/// Room on both sides of a label.
const SIDE: f32 = 14.0;
/// The tools while nobody searches, and the most they may take.
const CLOSED: f32 = 2.0 * CELL + 2.0 * INSET + GAP;
const OPEN: f32 = 340.0;

const TABS: [(Destination, &str); 6] = [
    (Destination::Home, "Home"),
    (Destination::Movies, "Movies"),
    (Destination::Shows, "TV"),
    (Destination::Discover, "Discover"),
    (Destination::List, "My List"),
    (Destination::Addons(None), "Add-ons"),
];

/// Where a place is in the menu, counted from the left.
pub fn position(place: &Destination) -> Option<usize> {
    if matches!(place, Destination::Settings) {
        return Some(TABS.len());
    }
    TABS.iter().position(|(tab, _)| tab == place)
}

fn search_field() -> Id {
    Id::unique("search")
}

pub struct Bar {
    /// Both ends of the drop. Each is pulled on its own, so the drop gets longer on the way.
    ends: [Spring; 2],
    /// How far the drop is off the bar, from 0 to 1.
    lift: f32,
    /// How well the drop can be seen. While searching there is none.
    shown: f32,
    /// How far the tabs have moved to make room for the way back.
    back: Spring,
    /// How wide the tools are.
    tools: Spring,
    is_searching: bool,
    /// The cursor should go into the search field as soon as that is there.
    wants_cursor: bool,
    is_new: bool,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            ends: [Spring::default(); 2],
            lift: 0.0,
            shown: 0.0,
            back: Spring::default(),
            tools: Spring::at(CLOSED),
            is_searching: false,
            wants_cursor: false,
            is_new: true,
        }
    }
}

impl Bar {
    /// Opens the search field and puts the cursor in it.
    pub fn search(&mut self, ctx: &Context) {
        self.wants_cursor = true;
        ctx.request_repaint();
    }

    /// Draws the menu. True when the search text changed.
    pub fn show(
        &mut self,
        ctx: &Context,
        window: Rect,
        place: Option<&Destination>,
        has_back: bool,
        query: &mut String,
        actions: &mut Vec<Action>,
    ) -> bool {
        let time = motion::step(ctx);
        let side = page::margin(window.width());
        let line = window.top() + BAR_TOP;
        let mut marked = None;

        let room = if has_back { BAR + INSET } else { 0.0 };
        let mut moves = self.back.follow(room, time, 20.0, 0.85);
        let start = window.left() + side;
        let end = area(ctx, "tabs", pos2(start, line), |ui| {
            let bar = self.tabs(ui, pos2(start, line), place, &mut marked, actions);
            bar.right()
        });

        // While someone searches, no tab is where they are.
        self.is_searching = self.wants_cursor
            || !query.is_empty()
            || ctx.memory(|memory| memory.has_focus(search_field()));
        let most = (window.right() - side - end - 2.0 * INSET).clamp(CLOSED, OPEN);
        let wide = if self.is_searching { most } else { CLOSED };
        moves |= self.tools.follow(wide, time, 21.0, 0.86);
        let corner = pos2(window.right() - side - self.tools.value, line);
        let typed = area(ctx, "tools", corner, |ui| {
            let bar = Rect::from_min_size(corner, vec2(self.tools.value, BAR));
            let typed = self.tools(ui, bar, place, query, &mut marked, actions);
            moves |= self.travel(marked, time);
            typed
        });
        if self.lift > 0.01 {
            // It lies on both parts of the menu, whichever of them was clicked last.
            let layer = LayerId::new(Order::Middle, Id::unique("drop"));
            let drop = self.drop(line).expand2(vec2(6.0, 12.0) * self.lift);
            let mut painter = ctx.layer_painter(layer);
            painter.set_opacity(self.lift * self.shown);
            let pane = Pane::new(drop, drop.height() / 2.0);
            glass::paint(&painter, &[pane], Look::DROP);
        }
        if moves {
            ctx.request_repaint();
        }
        typed
    }

    /// Where the drop is now.
    fn drop(&self, line: f32) -> Rect {
        let [left, right] = self.ends.map(|end| end.value);
        Rect::from_min_max(pos2(left, line + INSET), pos2(right, line + INSET + CELL))
    }

    /// Takes the drop further to where it belongs. True while something moves.
    fn travel(&mut self, marked: Option<Rect>, time: f32) -> bool {
        let is_seen = marked.is_some();
        let mut moves = false;
        if let Some(marked) = marked {
            let ends = [marked.left(), marked.right()];
            if self.is_new || self.shown <= 0.0 {
                self.ends = ends.map(Spring::at);
            }
            // The end in front is pulled harder.
            let goes_right = marked.center().x > self.drop(0.0).center().x;
            let pulls = if goes_right {
                [15.0, 21.0]
            } else {
                [21.0, 15.0]
            };
            for ((end, target), pull) in self.ends.iter_mut().zip(ends).zip(pulls) {
                moves |= end.follow(target, time, pull, 0.78);
            }
        }
        self.is_new = false;
        let far = marked.map_or(0.0, |marked| {
            let drop = self.drop(0.0);
            (drop.left() - marked.left())
                .abs()
                .max((drop.right() - marked.right()).abs())
        });
        let is_up = moves && far > 3.0;
        let (lift, speed) = if is_up { (1.0, 26.0) } else { (0.0, 11.0) };
        moves |= ease(&mut self.lift, lift, time * speed);
        let shown = if is_seen { 1.0 } else { 0.0 };
        moves |= ease(&mut self.shown, shown, time * 16.0);
        moves
    }

    /// The drop at rest is a flat mark on the glass, on the part of the menu it is over.
    fn mark(&self, ui: &Ui, bar: Rect) {
        let drop = self.drop(bar.top());
        let amount = self.shown * (1.0 - self.lift);
        if amount > 0.0 && bar.contains(drop.center()) {
            let fill = Color32::from_white_alpha(46).gamma_multiply(amount);
            ui.painter().rect_filled(drop, CELL / 2.0, fill);
        }
    }

    fn tabs(
        &self,
        ui: &mut Ui,
        corner: eframe::egui::Pos2,
        place: Option<&Destination>,
        marked: &mut Option<Rect>,
        actions: &mut Vec<Action>,
    ) -> Rect {
        let name = layout(ui, "sonion", Type::SECTION, TEXT, f32::INFINITY, 1);
        let labels =
            TABS.map(|(_, label)| layout(ui, label, Type::STRONG, Color32::PLACEHOLDER, 200.0, 1));
        let widths = labels
            .each_ref()
            .map(|label| (label.size().x + 2.0 * SIDE).ceil());
        let brand = 18.0 + 22.0 + 8.0 + name.size().x.ceil() + 14.0;
        #[expect(clippy::cast_precision_loss, reason = "six")]
        let tabs = widths.iter().sum::<f32>() + GAP * (TABS.len() - 1) as f32;
        let size = vec2(brand + tabs + INSET, BAR);
        let bar = Rect::from_min_size(corner + vec2(self.back.value, 0.0), size);
        let way = Rect::from_min_size(corner, Vec2::splat(BAR));
        let out = (self.back.value / (BAR + INSET)).clamp(0.0, 1.0);

        // The way back starts out as the end of the bar and comes off like a drop.
        let mut panes = vec![Pane::new(bar, BAR / 2.0)];
        if out > 0.02 {
            panes.push(Pane::new(way, BAR / 2.0));
        }
        let look = Look::BAR.merging(24.0 * 4.0 * out * (1.0 - out));
        glass::paint(ui.painter(), &panes, look);
        // Nothing below it gets a click.
        ui.allocate_rect(bar.union(way), Sense::click_and_drag());

        if out > 0.02 {
            let id = ui.scope_id().with("back");
            let sense = if out > 0.5 {
                Sense::click()
            } else {
                Sense::hover()
            };
            let response = ui.interact(way, id, sense);
            tool(ui, way, &response, Icon::ArrowLeft, "Back", false, out);
            if response.clicked() {
                actions.push(Action::Back);
            }
            response.on_hover_text("Back");
        }

        self.mark(ui, bar);
        let middle = bar.center().y;
        let home = Rect::from_min_size(
            bar.min + vec2(INSET, INSET),
            vec2(brand - INSET - 6.0, CELL),
        );
        let response = ui
            .interact(home, ui.scope_id().with("brand"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if response.clicked() {
            actions.push(Action::Go(Destination::Home));
        }
        let mark = pos2(bar.left() + 18.0 + 11.0, middle);
        Icon::Mark.paint(ui.painter(), mark, 22.0, TEXT);
        let at = pos2(mark.x + 11.0 + 8.0, middle - name.size().y / 2.0);
        ui.painter().galley(at, name, TEXT);

        let mut x = bar.left() + brand;
        for (((tab, name), label), width) in TABS.into_iter().zip(labels).zip(widths) {
            let cell = Rect::from_min_size(pos2(x, bar.top() + INSET), vec2(width, CELL));
            x += width + GAP;
            let is_here = place == Some(&tab);
            if is_here {
                *marked = Some(cell);
            }
            let response = ui
                .interact(cell, ui.scope_id().with(name), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            response.widget_info(|| WidgetInfo::selected(Role::Tab, true, is_here, name));
            let hover = hover(ui, &response);
            let resting = Color32::from_white_alpha(18).gamma_multiply(hover);
            if !is_here {
                ui.painter().rect_filled(cell, CELL / 2.0, resting);
            }
            let color = if is_here {
                TEXT
            } else {
                mix(Color32::from_white_alpha(224), TEXT, hover)
            };
            pressable(ui, &response, cell, |ui| {
                let at = cell.center() - label.size() / 2.0;
                ui.painter()
                    .galley_with_override_text_color(at, label, color);
            });
            focus_ring(ui, &response, cell, 18);
            if response.clicked() {
                actions.push(Action::Go(tab));
            }
        }
        bar
    }

    /// Search and settings. True when the search text changed.
    fn tools(
        &mut self,
        ui: &mut Ui,
        bar: Rect,
        place: Option<&Destination>,
        query: &mut String,
        marked: &mut Option<Rect>,
        actions: &mut Vec<Action>,
    ) -> bool {
        glass::paint(ui.painter(), &[Pane::new(bar, BAR / 2.0)], Look::BAR);
        ui.allocate_rect(bar, Sense::click_and_drag());
        let cell = |right: f32| {
            let corner = pos2(right - CELL, bar.top() + INSET);
            Rect::from_min_size(corner, Vec2::splat(CELL))
        };
        let gear = cell(bar.right() - INSET);
        let glass = cell(bar.left() + INSET + CELL);
        let is_settings = matches!(place, Some(Destination::Settings));
        if is_settings {
            *marked = Some(gear);
        }
        self.mark(ui, bar);

        let response = ui.interact(glass, ui.scope_id().with("search"), Sense::click());
        tool(ui, glass, &response, Icon::Search, "Search", false, 1.0);
        if response.clicked() {
            self.search(ui.ctx());
        }
        if !self.is_searching {
            response.on_hover_text("Search, or press /");
        }

        let mut typed = false;
        let inner = Rect::from_min_max(
            pos2(glass.right() + 2.0, bar.top()),
            pos2(gear.left() - GAP, bar.bottom()),
        );
        if self.is_searching || inner.width() > 24.0 {
            typed = self.field(ui, inner, query);
        }

        let response = ui.interact(gear, ui.scope_id().with("settings"), Sense::click());
        tool(
            ui,
            gear,
            &response,
            Icon::Gear,
            "Settings",
            is_settings,
            1.0,
        );
        if response.clicked() {
            actions.push(Action::Go(Destination::Settings));
        }
        response.on_hover_text("Settings");
        typed
    }

    fn field(&mut self, ui: &mut Ui, rect: Rect, query: &mut String) -> bool {
        let clear = if query.is_empty() { 0.0 } else { 28.0 };
        let inner = rect.with_max_x((rect.right() - clear).max(rect.left() + 1.0));
        let open = ((self.tools.value - CLOSED) / 120.0).clamp(0.0, 1.0);
        let edit = TextEdit::singleline(query)
            .id(search_field())
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .font(Type::BODY.font())
            .text_color(TEXT)
            .hint_text(RichText::new("Search").color(MUTED))
            .align(Align2::LEFT_CENTER)
            .desired_width(inner.width());
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child.set_opacity(open);
        let field = child.put(inner, edit);
        // Only now, because a field lets go of the cursor when a click is somewhere else, and
        // the one that opened it was.
        if std::mem::take(&mut self.wants_cursor) {
            field.request_focus();
        }
        let mut changed = field.changed();
        if clear > 0.0 {
            let center = pos2(rect.right() - clear / 2.0, rect.center().y);
            let cross = Rect::from_center_size(center, Vec2::splat(28.0));
            let response = ui
                .interact(cross, ui.scope_id().with("clear"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Clear"));
            let color = mix(SECONDARY, TEXT, hover(ui, &response)).gamma_multiply(open);
            Icon::Close.paint(ui.painter(), center, ICON, color);
            if response.clicked() {
                query.clear();
                changed = true;
                self.wants_cursor = true;
            }
        }
        changed
    }
}

/// Goes on towards a target, fast first and slower the closer it gets. True while it moves.
fn ease(value: &mut f32, target: f32, amount: f32) -> bool {
    *value += (target - *value) * (1.0 - (-amount).exp());
    if (target - *value).abs() < 0.004 {
        *value = target;
        return false;
    }
    true
}

/// A round button that only has an icon.
fn tool(
    ui: &mut Ui,
    rect: Rect,
    response: &Response,
    icon: Icon,
    name: &str,
    is_here: bool,
    opacity: f32,
) {
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_here, name));
    let hover = hover(ui, response) * opacity;
    let inner = Rect::from_center_size(rect.center(), Vec2::splat(CELL));
    if response.hovered() {
        ui.set_cursor_icon(CursorIcon::PointingHand);
    }
    if !is_here {
        let fill = Color32::from_white_alpha(22).gamma_multiply(hover);
        ui.painter().rect_filled(inner, CELL / 2.0, fill);
    }
    pressable(ui, response, rect, |ui| {
        let color = mix(Color32::from_white_alpha(224), TEXT, hover).gamma_multiply(opacity);
        icon.paint(ui.painter(), rect.center(), ICON, color);
    });
    focus_ring(ui, response, inner, 18);
}

/// A layer above the pages, but below menus and messages.
fn area<R>(
    ctx: &Context,
    name: &str,
    corner: eframe::egui::Pos2,
    contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    Area::new(Id::unique(name))
        .order(Order::Middle)
        .movable(false)
        .constrain(false)
        .fade_in(false)
        .fixed_pos(corner)
        .show(ctx, contents)
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_know_their_order() {
        assert_eq!(position(&Destination::Home), Some(0));
        assert_eq!(position(&Destination::List), Some(4));
        assert_eq!(position(&Destination::Settings), Some(6));
        assert!(position(&Destination::Addons(Some("https://a.b".to_owned()))).is_none());
    }

    #[test]
    fn the_drop_gets_longer_on_its_way() {
        let cell = |left: f32| Rect::from_min_size(pos2(left, 0.0), vec2(70.0, CELL));
        let mut bar = Bar::default();
        bar.travel(Some(cell(0.0)), 1.0 / 60.0);
        assert!((bar.drop(0.0).width() - 70.0).abs() < 0.01);
        let (mut longest, mut highest, mut frames) = (0.0_f32, 0.0_f32, 0);
        while bar.travel(Some(cell(300.0)), 1.0 / 60.0) {
            longest = longest.max(bar.drop(0.0).width());
            highest = highest.max(bar.lift);
            frames += 1;
            assert!(frames < 90, "it never rests");
        }
        assert!(longest > 100.0, "{longest}");
        assert!(highest > 0.8, "{highest}");
        assert!((bar.drop(0.0).left() - 300.0).abs() < 0.01);
        assert!(bar.lift.abs() < f32::EPSILON);
    }
}
