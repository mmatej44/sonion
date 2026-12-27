//! The small parts every screen is made of.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Event, FocusDirection, Frame, Galley,
    Id, Margin, Popup, PopupCloseBehavior, Pos2, Rect, RectAlign, Response, Role, ScrollArea,
    Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2, Widget, WidgetInfo,
    emath::TSTransform,
    epaint::{RectShape, Shadow},
    pos2,
    style::ScrollAnimation,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use crate::images::Shown;

use super::{
    glass::{self, Pane},
    icons::Icon,
    theme::{
        CARD, CARD_RADIUS, CONTROL, HAIRLINE, HIGHLIGHT, ICON, INK, LAMP, LIFTED, MUTED, PILL,
        QUICK, RADIUS, RAISED, SECONDARY, TEXT, Type, ease,
    },
};

/// Rows and buttons in tight places.
pub const LOW: f32 = 32.0;
/// How tall pills are, and with them everything else in their line.
pub const PILLS: f32 = 36.0;
/// A translucent button under the pointer.
const LIT: Color32 = Color32::from_rgba_premultiplied(72, 72, 72, 72);
/// A white button under the pointer.
const PAPER: Color32 = Color32::from_gray(0xe2);

// Text

/// Lays out text that ends with an ellipsis when it does not fit.
pub fn layout(
    ui: &Ui,
    text: impl AsRef<str>,
    style: Type,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: width.max(0.0),
            max_rows: rows,
            break_anywhere: rows == 1,
            ..TextWrapping::default()
        },
        break_on_newline: rows != 1,
        ..LayoutJob::default()
    };
    let format = TextFormat {
        line_height: Some(style.line),
        ..TextFormat::simple(style.font(), color)
    };
    job.append(text.as_ref(), 0.0, format);
    ui.painter().layout_job(job)
}

/// Text on one line, wherever it is needed. Returns the space it took.
pub fn write(ui: &Ui, at: Pos2, text: impl AsRef<str>, style: Type, color: Color32) -> Rect {
    let galley = layout(ui, text, style, color, f32::INFINITY, 1);
    let rect = Rect::from_min_size(at, galley.size());
    ui.painter().galley(at, galley, color);
    rect
}

/// Text on one line that ends at `at`.
pub fn write_right(ui: &Ui, at: Pos2, text: impl AsRef<str>, style: Type, color: Color32) -> Rect {
    let galley = layout(ui, text, style, color, f32::INFINITY, 1);
    let corner = at - vec2(galley.size().x, 0.0);
    let rect = Rect::from_min_size(corner, galley.size());
    ui.painter().galley(corner, galley, color);
    rect
}

/// A piece of text that takes part in the layout.
pub fn text(ui: &mut Ui, text: impl AsRef<str>, style: Type, color: Color32) -> Response {
    let width = ui.available_width();
    paragraph(ui, text, style, color, width, usize::MAX)
}

pub fn paragraph(
    ui: &mut Ui,
    text: impl AsRef<str>,
    style: Type,
    color: Color32,
    width: f32,
    rows: usize,
) -> Response {
    let galley = layout(ui, &text, style, color, width, rows);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text.as_ref()));
    response
}

/// The heading of a group within a page.
pub fn section(ui: &mut Ui, title: impl AsRef<str>) -> Response {
    let response = text(ui, title, Type::SECTION, TEXT);
    ui.add_space(12.0);
    response
}

// Feedback

/// How far the pointer or the keyboard is on something, from 0 to 1.
pub fn hover(ui: &Ui, response: &Response) -> f32 {
    let active = response.hovered() || is_focused(response);
    ui.ctx()
        .animate_bool_with_time_and_easing(response.id.with("hover"), active, QUICK, ease)
}

/// Whether the keyboard got here. A click also gives focus, but needs no ring.
pub fn is_focused(response: &Response) -> bool {
    response
        .focused_via()
        .is_some_and(|direction| direction != FocusDirection::None)
}

pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if is_focused(response) {
        ui.painter().rect_stroke(
            rect.expand(3.0),
            CornerRadius::same(radius + 3),
            Stroke::new(2.0, LAMP),
            StrokeKind::Inside,
        );
    }
}

/// Everything painted inside gives in a little while the mouse button is down.
pub fn pressable<R>(
    ui: &mut Ui,
    response: &Response,
    rect: Rect,
    paint: impl FnOnce(&mut Ui) -> R,
) -> R {
    let down = response.is_pointer_button_down_on() && response.hovered();
    let press =
        ui.ctx()
            .animate_bool_with_time_and_easing(response.id.with("press"), down, QUICK, ease);
    if press <= 0.0 {
        return paint(ui);
    }
    let scale = 1.0 - 0.02 * press;
    let center = rect.center().to_vec2();
    let transform = TSTransform::new(center * (1.0 - scale), scale);
    ui.with_visual_transform(transform, paint).inner
}

pub fn mix(from: Color32, to: Color32, amount: f32) -> Color32 {
    from.lerp_to_gamma(to, amount)
}

// Buttons

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    Primary,
    Secondary,
    Quiet,
}

#[must_use = "nothing shows until it is added"]
pub struct Button<'a> {
    label: &'a str,
    icon: Option<Icon>,
    trailing: Option<Icon>,
    look: Look,
    height: f32,
    enabled: bool,
}

impl<'a> Button<'a> {
    fn new(label: &'a str, look: Look) -> Self {
        Self {
            label,
            icon: None,
            trailing: None,
            look,
            height: CONTROL,
            enabled: true,
        }
    }

    /// The one thing a screen is there for.
    pub fn primary(label: &'a str) -> Self {
        Self::new(label, Look::Primary)
    }

    pub fn secondary(label: &'a str) -> Self {
        Self::new(label, Look::Secondary)
    }

    pub fn quiet(label: &'a str) -> Self {
        Self::new(label, Look::Quiet)
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// For lines that are no higher than a heading.
    pub fn low(self) -> Self {
        self.height(LOW)
    }

    fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn trailing(mut self, icon: Icon) -> Self {
        self.trailing = Some(icon);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl Button<'_> {
    const GAP: f32 = 8.0;

    /// The room to the left and to the right of the text.
    fn sides(&self) -> [f32; 2] {
        let glyph = |icon: Option<Icon>| icon.map_or(0.0, |_| ICON + Self::GAP);
        // An icon looks lighter than text, so its side gets a little less room.
        let side = if self.height >= CONTROL {
            20.0
        } else if self.height > LOW {
            16.0
        } else {
            14.0
        };
        let left = if self.icon.is_some() {
            side - 3.0
        } else {
            side
        };
        let right = if self.trailing.is_some() {
            side - 6.0
        } else {
            side
        };
        [left + glyph(self.icon), glyph(self.trailing) + right]
    }

    fn text(&self, ui: &Ui) -> Arc<Galley> {
        layout(ui, self.label, Type::STRONG, Color32::PLACEHOLDER, 480.0, 1)
    }

    /// How wide it is going to be.
    pub fn width(&self, ui: &Ui) -> f32 {
        let [left, right] = self.sides();
        (left + self.text(ui).size().x + right).ceil()
    }
}

impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        const GAP: f32 = Button::GAP;
        let galley = self.text(ui);
        let [left, _] = self.sides();
        let width = self.width(ui);
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, self.height), sense);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, self.enabled, self.label));
        if !ui.is_rect_visible(rect) {
            return response;
        }

        let hover = hover(ui, &response);
        let (fill, ink) = match self.look {
            Look::Primary => (mix(TEXT, PAPER, hover), INK),
            Look::Secondary => (mix(LIFTED, LIT, hover), TEXT),
            Look::Quiet => (RAISED.gamma_multiply(hover), mix(SECONDARY, TEXT, hover)),
        };
        let fade = if self.enabled { 1.0 } else { 0.4 };
        pressable(ui, &response, rect, |ui| {
            let painter = ui.painter();
            painter.rect_filled(rect, self.height / 2.0, fill.gamma_multiply(fade));
            let ink = ink.gamma_multiply(fade);
            let x = rect.left() + left;
            if let Some(icon) = self.icon {
                let center = pos2(x - GAP - ICON / 2.0, rect.center().y);
                icon.paint(painter, center, ICON, ink);
            }
            let top = rect.center().y - galley.size().y / 2.0;
            let end = x + galley.size().x;
            painter.galley_with_override_text_color(pos2(x, top), galley, ink);
            if let Some(icon) = self.trailing {
                let center = pos2(end + GAP + ICON / 2.0, rect.center().y);
                icon.paint(painter, center, ICON, ink.gamma_multiply(0.7));
            }
        });
        focus_ring(ui, &response, rect, PILL);
        response.on_hover_cursor(CursorIcon::PointingHand)
    }
}

/// A button on a round piece of the wall, for turning pages. Off when there is nothing to turn.
pub fn round_button(ui: &mut Ui, icon: Icon, name: &str, is_on: bool) -> Response {
    let sense = if is_on {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(LOW), sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, is_on, name));
    let hover = hover(ui, &response) * f32::from(u8::from(is_on));
    let on = ui
        .ctx()
        .animate_bool_with_time_and_easing(response.id.with("on"), is_on, QUICK, ease);
    pressable(ui, &response, rect, |ui| {
        ui.painter()
            .circle_filled(rect.center(), LOW / 2.0, mix(RAISED, LIT, hover));
        let color = TEXT.gamma_multiply(0.36 + 0.64 * on);
        icon.paint(ui.painter(), rect.center(), ICON, color);
    });
    focus_ring(ui, &response, rect, 16);
    if is_on {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// One of a few pills next to each other. The one that is on is white.
pub fn pill(ui: &mut Ui, label: &str, icon: Option<Icon>, is_on: bool) -> Response {
    const SIDE: f32 = 16.0;
    const GAP: f32 = 8.0;
    let galley = layout(ui, label, Type::CAPTION, Color32::PLACEHOLDER, 320.0, 1);
    let glyph = if icon.is_some() {
        ICON + GAP - 4.0
    } else {
        0.0
    };
    let size = vec2((galley.size().x + glyph + 2.0 * SIDE).ceil(), PILLS);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_on, label));
    let on = ui
        .ctx()
        .animate_bool_with_time_and_easing(response.id.with("on"), is_on, QUICK, ease);
    let hover = hover(ui, &response);
    pressable(ui, &response, rect, |ui| {
        let fill = mix(mix(RAISED, LIFTED, hover), TEXT, on);
        ui.painter().rect_filled(rect, PILLS / 2.0, fill);
        let ink = mix(TEXT, INK, on);
        let mut x = rect.left() + SIDE;
        if let Some(icon) = icon {
            let center = pos2(x - 4.0 + ICON / 2.0, rect.center().y);
            icon.paint(ui.painter(), center, ICON, ink);
            x += glyph;
        }
        let at = pos2(x, rect.center().y - galley.size().y / 2.0);
        ui.painter()
            .galley_with_override_text_color(at, galley, ink);
    });
    focus_ring(ui, &response, rect, 18);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Pills to choose from, on more than one line if they have to. True when the choice changed.
pub fn pills<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, choices: &[(T, String)]) -> bool {
    let mut changed = false;
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    for (choice, label) in choices {
        let is_on = value == choice;
        if pill(ui, label, None, is_on).clicked() && !is_on {
            *value = choice.clone();
            changed = true;
        }
    }
    changed
}

/// A button that only has an icon. The name shows up under the pointer.
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(CONTROL), Sense::click());
    paint_icon_button(ui, rect, &response, icon, name);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(name)
}

pub fn paint_icon_button(ui: &mut Ui, rect: Rect, response: &Response, icon: Icon, name: &str) {
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let hover = hover(ui, response);
    pressable(ui, response, rect, |ui| {
        ui.painter()
            .rect_filled(rect, PILL, RAISED.gamma_multiply(hover));
        icon.paint(
            ui.painter(),
            rect.center(),
            ICON,
            mix(SECONDARY, TEXT, hover),
        );
    });
    focus_ring(ui, response, rect, PILL);
}

/// A few choices next to each other, one of which is on. True when that changed.
pub fn segments<T: PartialEq + Clone>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    choices: &[(T, &str)],
) -> bool {
    const INSET: f32 = 3.0;
    let galleys: Vec<_> = choices
        .iter()
        .map(|(_, label)| layout(ui, label, Type::SMALL, Color32::PLACEHOLDER, 200.0, 1))
        .collect();
    let widths: Vec<f32> = galleys
        .iter()
        .map(|galley| (galley.size().x + 24.0).ceil())
        .collect();
    let size = vec2(widths.iter().sum::<f32>() + 2.0 * INSET, CONTROL);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, PILL, CARD);

    let mut changed = false;
    let mut x = rect.left() + INSET;
    for (((choice, label), galley), width) in choices.iter().zip(galleys).zip(widths) {
        let cell = Rect::from_min_size(
            pos2(x, rect.top() + INSET),
            vec2(width, CONTROL - 2.0 * INSET),
        );
        x += width;
        let response = ui
            .interact(cell, ui.scope_id().with((name, *label)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let is_on = value == choice;
        response.widget_info(|| {
            WidgetInfo::selected(Role::RadioButton, true, is_on, format!("{name} {label}"))
        });
        if response.clicked() && !is_on {
            *value = choice.clone();
            changed = true;
        }
        let on =
            ui.ctx()
                .animate_bool_with_time_and_easing(response.id.with("on"), is_on, QUICK, ease);
        let hover = hover(ui, &response);
        let inner = PILL - 3;
        ui.painter()
            .rect_filled(cell, inner, LIFTED.gamma_multiply(on));
        let color = mix(SECONDARY, TEXT, hover.max(on));
        let corner = cell.center() - galley.size() / 2.0;
        ui.painter()
            .galley_with_override_text_color(corner, galley, color);
        focus_ring(ui, &response, cell, inner);
    }
    changed
}

/// An on and off switch. True when it was changed.
pub fn switch(ui: &mut Ui, name: &str, on: &mut bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(40.0, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let state = *on;
    response.widget_info(|| WidgetInfo::selected(Role::Switch, true, state, name));
    let amount =
        ui.ctx()
            .animate_bool_with_time_and_easing(response.id.with("on"), *on, QUICK, ease);
    let hover = hover(ui, &response);
    let track = mix(mix(RAISED, LIFTED, hover), TEXT, amount);
    let edge = Stroke::new(1.0, HAIRLINE);
    ui.painter().rect(rect, 12, track, edge, StrokeKind::Inside);
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, amount);
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), 8.0, mix(SECONDARY, INK, amount));
    focus_ring(ui, &response, rect, 12);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

// Menus

/// Opens under a button, in line with its left edge. The rows inside are [`choice`]s.
pub fn menu<R>(button: &Response, width: f32, rows: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    popup(Popup::menu(button).gap(4.0), width, rows)
}

/// Like [`menu`], but in line with the right edge of the button.
pub fn menu_right<R>(button: &Response, width: f32, rows: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let popup = Popup::menu(button).gap(4.0).align(RectAlign::BOTTOM_END);
    self::popup(popup, width, rows)
}

/// Like a menu, but `gap` away and open for as long as things in it are used.
pub fn panel<R>(
    button: &Response,
    width: f32,
    gap: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let popup = Popup::menu(button)
        .gap(gap)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    self::popup(popup, width, contents)
}

/// Opens where something was clicked with the right button.
pub fn context_menu<R>(
    response: &Response,
    width: f32,
    rows: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    popup(Popup::context_menu(response), width, rows)
}

fn popup<R>(popup: Popup<'_>, width: f32, rows: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    const INSET: i8 = 6;
    let frame = Frame::NONE.inner_margin(Margin::same(INSET));
    let response = popup.width(width).frame(frame).show(|ui| {
        let inset = f32::from(INSET);
        ui.set_width(width - 2.0 * inset);
        // Glass lies under the rows, but they say how large it is.
        let pane = ui.painter().add(Shape::Noop);
        let result = rows(ui);
        sheet(ui, pane, ui.min_rect().expand(inset), CARD_RADIUS);
        result
    });
    response.map(|response| response.inner)
}

/// Puts a sheet of glass where a shape was held free for it.
pub fn sheet(ui: &Ui, place: egui::layers::ShapeIdx, rect: Rect, radius: u8) {
    let pane = Pane::new(rect, f32::from(radius));
    let look = glass::Look::SHEET;
    let shape = glass::shape(ui.ctx(), &[pane], look, ui.painter().opacity());
    ui.painter().set(place, shape);
}

/// A row in a menu, which closes with it.
pub fn choice(ui: &mut Ui, label: &str, icon: Option<Icon>) -> bool {
    let clicked = entry(ui, label, icon, false, false).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// A row in a panel. The one in use has a check mark.
pub fn option(ui: &mut Ui, label: &str, is_on: bool) -> bool {
    entry(ui, label, None, is_on, false).clicked()
}

/// A row that opens more next to it. The open one is lit, the one in use has a check mark.
pub fn branch(ui: &mut Ui, label: &str, is_on: bool, is_open: bool) -> bool {
    entry(ui, label, None, is_on, is_open).clicked()
}

fn entry(ui: &mut Ui, label: &str, icon: Option<Icon>, is_on: bool, is_lit: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_on, label));
    let hover = hover(ui, &response).max(f32::from(u8::from(is_lit)));
    ui.painter()
        .rect_filled(rect, RADIUS - 2, RAISED.gamma_multiply(hover));
    let mut x = rect.left() + 10.0;
    let color = mix(SECONDARY, TEXT, hover.max(f32::from(u8::from(is_on))));
    if let Some(icon) = icon {
        let center = pos2(x + ICON / 2.0, rect.center().y);
        icon.paint(ui.painter(), center, ICON, color);
        x += ICON + 10.0;
    }
    let end = if is_on {
        rect.right() - 36.0
    } else {
        rect.right() - 10.0
    };
    let galley = layout(ui, label, Type::SMALL, color, end - x, 1);
    let top = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(pos2(x, top), galley, color);
    if is_on {
        Icon::Check.paint(
            ui.painter(),
            pos2(rect.right() - 10.0 - ICON / 2.0, rect.center().y),
            ICON,
            TEXT,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A button that shows what is chosen and opens a menu to change it. Typing a letter in the
/// menu goes to the first choice that starts with it.
pub fn dropdown<T: PartialEq + Clone>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    choices: &[(T, String)],
) -> bool {
    let current = choices
        .iter()
        .find(|(choice, _)| choice == value)
        .map_or("", |(_, label)| label.as_str());
    let button = ui
        .add(
            Button::secondary(current)
                .trailing(Icon::ChevronDown)
                .height(ui.spacing().interact_size.y),
        )
        .on_hover_text(name);
    let pass = ui.ctx().cumulative_pass_nr();
    let opened = button.id.with("opened");
    if button.clicked() {
        ui.data_mut(|data| data.insert_temp(opened, pass));
    }
    // It takes a moment until the menu knows how tall it is.
    let is_new = ui
        .data(|data| data.get_temp::<u64>(opened))
        .is_some_and(|opened| pass <= opened + 2);
    let mut changed = false;
    let rows = |ui: &mut Ui| {
        let typed = ui.input(|input| {
            input.events.iter().find_map(|event| match event {
                Event::Text(text) => Some(text.to_lowercase()),
                _ => None,
            })
        });
        let found = typed.and_then(|typed| {
            choices
                .iter()
                .position(|(_, label)| label.to_lowercase().starts_with(&typed))
        });
        ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for (index, (option, label)) in choices.iter().enumerate() {
                let is_on = option == value;
                let is_lit = ui.memory(|memory| memory.has_focus(ui.next_auto_id()));
                let row = entry(ui, label, None, is_on, is_lit);
                if row.clicked() {
                    changed = !is_on;
                    *value = option.clone();
                    ui.close();
                }
                if found == Some(index) {
                    row.request_focus();
                }
                if found == Some(index) || (is_new && is_on) {
                    let still = ScrollAnimation::none();
                    ui.scroll_to_rect_animation(row.rect, Some(Align::Center), still);
                }
            }
        });
    };
    if ui.layout().prefer_right_to_left() {
        menu_right(&button, 240.0, rows);
    } else {
        menu(&button, 240.0, rows);
    }
    changed
}

// Rows

/// The surface of a row in a list, and whether it was clicked.
pub fn row(ui: &mut Ui, id: Id, rect: Rect, is_on: bool, radius: u8) -> Response {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let hover = hover(ui, &response);
    let on = ui
        .ctx()
        .animate_bool_with_time_and_easing(response.id.with("on"), is_on, QUICK, ease);
    let fill = mix(CARD.gamma_multiply(hover), mix(RAISED, LIFTED, hover), on);
    ui.painter().rect_filled(rect, radius, fill);
    if on > 0.0 {
        top_light(ui, rect, radius, on);
    }
    focus_ring(ui, &response, rect, radius);
    response
}

/// The upper edge of something raised, catching a little light.
fn top_light(ui: &Ui, rect: Rect, radius: u8, amount: f32) {
    let radius = f32::from(radius);
    ui.painter().hline(
        rect.left() + radius..=rect.right() - radius,
        rect.top() + 0.5,
        Stroke::new(1.0, HIGHLIGHT.gamma_multiply(amount)),
    );
}

pub fn hairline(ui: &Ui, x: std::ops::RangeInclusive<f32>, y: f32) {
    ui.painter().hline(x, y, Stroke::new(1.0, HAIRLINE));
}

// Input

/// A line of text to type into.
pub fn field(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    hint: &str,
    icon: Option<Icon>,
    width: f32,
) -> Response {
    let height = ui.spacing().interact_size.y;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let has_focus = ui.memory(|memory| memory.has_focus(id));
    let focus =
        ui.ctx()
            .animate_bool_with_time_and_easing(id.with("focus"), has_focus, QUICK, ease);
    let edge = Stroke::new(1.0, mix(HAIRLINE, MUTED, focus));
    ui.painter().rect(
        rect,
        PILL,
        mix(CARD, RAISED, focus),
        edge,
        StrokeKind::Inside,
    );
    let mut left = rect.left() + 16.0;
    if let Some(icon) = icon {
        let color = mix(MUTED, SECONDARY, focus);
        let center = pos2(left + ICON / 2.0, rect.center().y);
        icon.paint(ui.painter(), center, ICON, color);
        left += ICON + 10.0;
    }
    let clear = if value.is_empty() { 0.0 } else { 24.0 };
    let inner = Rect::from_min_max(
        pos2(left, rect.top()),
        pos2(rect.right() - 12.0 - clear, rect.bottom()),
    );
    let edit = TextEdit::singleline(value)
        .id(id)
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .font(Type::BODY.font())
        .text_color(TEXT)
        .hint_text(egui::RichText::new(hint).color(MUTED))
        .align(Align2::LEFT_CENTER)
        .desired_width(inner.width());
    // In a place of its own, so that what follows lines up with the box and not with the text.
    let response = ui
        .new_child(UiBuilder::new().max_rect(inner))
        .put(inner, edit);

    // The whole box takes the click, not only the text in it.
    let around = ui.interact(rect, id.with("box"), Sense::click());
    if around.clicked() {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    around.on_hover_cursor(CursorIcon::Text);
    if clear > 0.0 {
        let cross = Rect::from_center_size(
            pos2(rect.right() - 18.0, rect.center().y),
            Vec2::splat(24.0),
        );
        let button = ui
            .interact(cross, id.with("clear"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        button.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Clear"));
        let color = mix(MUTED, TEXT, hover(ui, &button));
        Icon::Close.paint(ui.painter(), cross.center(), ICON, color);
        if button.clicked() {
            value.clear();
            ui.memory_mut(|memory| memory.request_focus(id));
            let mut response = response;
            response.mark_changed();
            return response;
        }
    }
    response
}

/// A key on the keyboard. Returns where it ended up.
pub fn keycap(ui: &Ui, right: Pos2, label: &str) -> Rect {
    let galley = layout(ui, label, Type::FIGURE_SMALL, SECONDARY, 100.0, 1);
    let size = vec2((galley.size().x + 12.0).max(20.0), 20.0);
    let rect = Align2::RIGHT_CENTER.anchor_size(right, size);
    ui.painter().rect(
        rect,
        5,
        RAISED,
        Stroke::new(1.0, HAIRLINE),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, SECONDARY);
    rect
}

// Marks

/// The mark a projectionist waits for in the corner of the picture: something follows.
pub fn cue_mark(ui: &Ui, center: Pos2, opacity: f32) {
    let painter = ui.painter();
    painter.circle_filled(
        center,
        7.0,
        Color32::from_black_alpha(150).gamma_multiply(opacity),
    );
    painter.circle_filled(center, 4.0, LAMP.gamma_multiply(opacity));
}

/// How much of something is behind you.
pub fn progress(ui: &Ui, rect: Rect, fraction: f32) {
    let painter = ui.painter();
    painter.rect_filled(rect, 2, Color32::from_white_alpha(56));
    let done = Rect::from_min_size(rect.min, vec2(rect.width() * fraction, rect.height()));
    painter.rect_filled(done, 2, LAMP);
}

/// Something that is still on its way. It holds the place and keeps still.
pub fn placeholder(ui: &Ui, rect: Rect, radius: impl Into<CornerRadius>) {
    ui.painter().rect_filled(rect, radius, CARD);
}

/// A picture with round corners and a fine edge, on top of its placeholder.
pub fn picture(ui: &Ui, rect: Rect, radius: impl Into<CornerRadius>, shown: Shown) {
    let radius = radius.into();
    if shown.picture().is_none_or(|picture| picture.opacity < 1.0) {
        placeholder(ui, rect, radius);
    }
    bare_picture(ui, rect, radius, shown, 1.0);
    ui.painter()
        .rect_stroke(rect, radius, Stroke::new(1.0, HAIRLINE), StrokeKind::Inside);
}

/// Only the picture, for one that comes in over another.
pub fn bare_picture(
    ui: &Ui,
    rect: Rect,
    radius: impl Into<CornerRadius>,
    shown: Shown,
    opacity: f32,
) {
    let Some(picture) = shown.picture() else {
        return;
    };
    let tint = Color32::WHITE.gamma_multiply(picture.opacity * opacity);
    ui.painter().add(
        RectShape::filled(rect, radius, tint)
            .with_texture(picture.texture, cover(picture.size, rect.size())),
    );
}

/// What a picture throws on the wall behind it.
pub fn shadow(ui: &Ui, rect: Rect, radius: impl Into<CornerRadius>, amount: f32) {
    let shadow = Shadow {
        offset: [0, 8],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(130).gamma_multiply(amount),
    };
    ui.painter().add(shadow.as_shape(rect, radius));
}

/// Text that says how good something is, after a star. Returns where it ends.
pub fn rating(ui: &Ui, at: Pos2, rating: &str, style: Type) -> f32 {
    let size = style.size;
    let middle = at.y + style.line / 2.0;
    Icon::Star.paint(ui.painter(), pos2(at.x + size / 2.0, middle), size, LAMP);
    let text = write(ui, pos2(at.x + size + 4.0, at.y), rating, style, TEXT);
    text.right()
}

/// A rating and a few facts in a line, with dots between them.
pub fn facts(ui: &Ui, at: Pos2, stars: Option<&str>, facts: &[String]) {
    const STYLE: Type = Type::STRONG;
    let mut x = at.x;
    let mut is_first = true;
    if let Some(stars) = stars {
        x = rating(ui, at, stars, STYLE);
        is_first = false;
    }
    for fact in facts {
        if !is_first {
            let dot = pos2(x + 10.0, at.y + STYLE.line / 2.0);
            ui.painter().circle_filled(dot, 1.5, SECONDARY);
            x += 20.0;
        }
        is_first = false;
        x = write(ui, pos2(x, at.y), fact, STYLE, TEXT).right();
    }
}

/// The middle part of a picture that has the proportions of the space for it.
fn cover(picture: Vec2, space: Vec2) -> Rect {
    let full = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    if picture.min_elem() <= 0.0 || space.min_elem() <= 0.0 {
        return full;
    }
    let (have, want) = (picture.x / picture.y, space.x / space.y);
    if have > want {
        Rect::from_center_size(full.center(), vec2(want / have, 1.0))
    } else {
        let height = have / want;
        // Matches how pictures are cut when they are decoded: more from below than above.
        Rect::from_min_size(pos2(0.0, (1.0 - height) / 3.0), vec2(1.0, height))
    }
}

/// A line that says something is missing or went wrong, and what to do about it.
pub fn notice(ui: &mut Ui, title: &str, body: &str, action: Option<Button<'_>>) -> bool {
    let mut clicked = false;
    ui.vertical(|ui| {
        text(ui, title, Type::STRONG, TEXT);
        ui.add_space(4.0);
        let width = ui.available_width().min(520.0);
        paragraph(ui, body, Type::BODY, SECONDARY, width, 4);
        if let Some(action) = action {
            ui.add_space(16.0);
            clicked = ui.add(action).clicked();
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_cover_their_space() {
        let same = cover(vec2(300.0, 450.0), vec2(144.0, 216.0));
        assert!((same.width() - 1.0).abs() < 1e-5 && (same.height() - 1.0).abs() < 1e-5);
        let wide = cover(vec2(200.0, 100.0), vec2(100.0, 100.0));
        assert!((wide.width() - 0.5).abs() < 1e-5 && (wide.left() - 0.25).abs() < 1e-5);
        let tall = cover(vec2(100.0, 200.0), vec2(100.0, 100.0));
        assert!((tall.height() - 0.5).abs() < 1e-5 && tall.top() < 0.2);
    }
}
