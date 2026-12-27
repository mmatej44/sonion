//! The large card at the top of Home. It goes through a few titles by itself.

use eframe::egui::{
    Align, Color32, CornerRadius, CursorIcon, Id, Layout, Pos2, Rect, Role, Sense, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::{
    Action, Cx, Destination,
    icons::{Icon, Shade, shade},
    motion, page,
    theme::{DISSOLVE, HERO_RADIUS, LIFTED, TEXT, Type},
    widgets::{
        Button, bare_picture, facts, focus_ring, hover, layout, mix, picture, placeholder,
        pressable, shadow, write,
    },
};
use crate::{
    images::{Fit, Shown},
    store::Title,
};

/// How long each title stays, in seconds.
const STAY: f32 = 9.0;
/// The line that counts this is that much shorter than the small picture it is on.
const LINE_GAPS: f32 = 20.0;
const THUMB_GAP: f32 = 8.0;
const PAUSE: f32 = 32.0;

/// A title worth a large picture.
pub struct Pick {
    pub title: Title,
    /// Where it was found, like `#3 in popular movies`.
    pub place: String,
    /// Year, kind and genres.
    pub facts: Vec<String>,
    pub about: Option<String>,
}

#[derive(Default)]
pub struct Hero {
    at: usize,
    /// The pictures on top of each other, the one that came last on top.
    layers: Vec<Layer>,
    /// Whose words are there.
    words: Layer,
    /// How long the current one has been here.
    stayed: f32,
    seen: f64,
    is_paused: bool,
}

/// One of the titles, and how far it has come in, from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Layer {
    index: usize,
    amount: f32,
}

/// How tall the card is, so that the next line of titles still shows below it.
pub fn height(window: Vec2, width: f32, top: f32) -> f32 {
    let room = window.y - top - 136.0;
    room.min(width * 0.5625).max(360.0).round()
}

impl Hero {
    fn turn_to(&mut self, index: usize) {
        if index != self.at {
            self.at = index;
            self.layers.push(Layer { index, amount: 0.0 });
        }
        self.stayed = 0.0;
    }

    /// Shows this one and no other, without a way in.
    fn stand(&mut self, index: usize) {
        self.at = index;
        self.words = Layer { index, amount: 1.0 };
        self.layers = vec![self.words];
    }

    /// Goes on with what changes. Someone may choose the next one before the last one is all
    /// there, so everything goes on from where it is. True while there is something left to do.
    fn go_in(&mut self, time: f32) -> bool {
        let mut covered = 0;
        for (place, layer) in self.layers.iter_mut().enumerate() {
            layer.amount = (layer.amount + time / DISSOLVE).min(1.0);
            if layer.amount >= 1.0 {
                covered = place;
            }
        }
        self.layers.drain(..covered);
        // The old words are gone before the new ones come.
        if self.words.index == self.at {
            self.words.amount = (self.words.amount + time / (0.6 * DISSOLVE)).min(1.0);
        } else {
            self.words.amount -= time / (0.4 * DISSOLVE);
            if self.words.amount <= 0.0 {
                self.words = Layer {
                    index: self.at,
                    amount: 0.0,
                };
            }
        }
        self.layers.len() > 1 || self.words.amount < 1.0
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, picks: &[Pick], height: f32) {
        let width = ui.available_width();
        let (frame, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let Some(count) = picks.len().checked_sub(1) else {
            placeholder(ui, frame, HERO_RADIUS);
            return;
        };
        // At the start, and when there are fewer than before.
        if self.layers.is_empty() || self.layers.iter().any(|layer| layer.index > count) {
            self.stand(self.at.min(count));
        }
        if self.go_in(motion::step(ui.ctx())) {
            ui.ctx().request_repaint();
        }

        let pick = &picks[self.at];
        let details = Action::Go(Destination::title(pick.title.clone()));
        let response = ui
            .interact(frame, Id::unique("hero"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &pick.title.name));
        if response.clicked() {
            cx.actions.push(details);
        }
        self.pictures(ui, cx, picks, frame);

        let side = (width * 0.036).clamp(24.0, 56.0).round();
        let inside = frame.shrink2(vec2(side, 36.0));
        let mut rests = self.buttons(ui, cx, pick, inside);
        let words = inside.with_max_y(inside.bottom() - 40.0 - 24.0);
        self.words(ui, cx, picks, words);
        if count > 0 {
            rests |= self.thumbs(ui, cx, picks, inside);
        }
        focus_ring(ui, &response, frame, HERO_RADIUS);
        self.go_on(ui, cx, picks, frame, inside, rests);
    }

    /// Counts the time, and turns to the next one when it is up.
    fn go_on(
        &mut self,
        ui: &Ui,
        cx: &mut Cx<'_>,
        picks: &[Pick],
        frame: Rect,
        inside: Rect,
        rests: bool,
    ) {
        let (now, has_focus) = ui.input(|input| (input.time, input.focused));
        #[expect(clippy::cast_possible_truncation, reason = "a short time")]
        let time = (now - self.seen).min(0.25) as f32;
        self.seen = now;
        let seen = ui.clip_rect().intersect(frame).height() / frame.height();
        if self.is_paused || rests || !has_focus || seen < 0.4 || picks.len() < 2 {
            return;
        }
        let next = (self.at + 1) % picks.len();
        let is_ready = |shown: Shown| !matches!(shown, Shown::Loading);
        if !is_ready(large(ui, cx, &picks[self.at], frame)) {
            return;
        }
        self.stayed += time;
        if self.stayed >= STAY && is_ready(large(ui, cx, &picks[next], frame)) {
            self.turn_to(next);
        }
        // Not before the line is longer by a pixel, because nothing else changes until then.
        let line = (thumb(inside).x - LINE_GAPS) * ui.ctx().pixels_per_point();
        ui.ctx().request_repaint_after_secs(STAY / line.max(1.0));
    }

    fn pictures(&self, ui: &Ui, cx: &mut Cx<'_>, picks: &[Pick], frame: Rect) {
        shadow(ui, frame, HERO_RADIUS, 1.0);
        for (place, layer) in self.layers.iter().enumerate() {
            let shown = large(ui, cx, &picks[layer.index], frame);
            if place == 0 {
                picture(ui, frame, HERO_RADIUS, shown);
            } else {
                bare_picture(ui, frame, HERO_RADIUS, shown, smooth(layer.amount));
            }
        }
        if let Some(url) = &picks[self.at].title.background {
            cx.ambient.follow(url);
        }

        // Dark where the words are, and as it is everywhere else.
        let round = CornerRadius::from(HERO_RADIUS);
        let lower = frame.with_min_y(frame.top() + frame.height() * 0.38);
        let corners = CornerRadius {
            nw: 0,
            ne: 0,
            ..round
        };
        let dark = Color32::from_black_alpha(178);
        shade(ui.painter(), lower, corners, Shade::Down, dark);
        let left = frame.with_max_x(frame.left() + frame.width() * 0.56);
        let corners = CornerRadius {
            ne: 0,
            se: 0,
            ..round
        };
        let dark = Color32::from_black_alpha(150);
        shade(ui.painter(), left, corners, Shade::Left, dark);
        ui.painter().rect_stroke(
            frame,
            HERO_RADIUS,
            Stroke::new(1.0, Color32::from_white_alpha(30)),
            StrokeKind::Inside,
        );
    }

    /// True while the pointer is on them. Nothing should change under it.
    fn buttons(&self, ui: &mut Ui, cx: &mut Cx<'_>, pick: &Pick, inside: Rect) -> bool {
        let line = inside.with_min_y(inside.bottom() - 40.0);
        page::place(ui, line, Layout::left_to_right(Align::Center), |ui| {
            let has_begun = cx
                .store
                .unfinished(&pick.title.id)
                .is_some_and(|unfinished| unfinished.position > 0.0);
            let label = if has_begun { "Resume" } else { "Play" };
            let play = ui.add(Button::primary(label).icon(Icon::Play));
            if play.clicked() {
                cx.actions.push(Action::Go(Destination::Title {
                    title: pick.title.clone(),
                    play: true,
                }));
            }
            ui.add_space(12.0);
            let more = ui.add(Button::secondary("More info").icon(Icon::Info));
            if more.clicked() {
                cx.actions
                    .push(Action::Go(Destination::title(pick.title.clone())));
            }
            play.hovered() || more.hovered()
        })
    }

    fn words(&self, ui: &mut Ui, cx: &mut Cx<'_>, picks: &[Pick], inside: Rect) {
        let pick = &picks[self.words.index];
        ui.scope(|ui| {
            ui.multiply_opacity(smooth(self.words.amount));
            let width = (inside.width() * 0.42).clamp(320.0, 500.0);
            let left = inside.left();
            let mut bottom = inside.bottom();
            if let Some(about) = &pick.about {
                let about = layout(ui, about, Type::STRONG, TEXT, width, 2);
                bottom -= about.size().y;
                ui.painter().galley(pos2(left, bottom), about, TEXT);
                bottom -= 12.0;
            }
            bottom -= 20.0;
            facts(
                ui,
                pos2(left, bottom),
                pick.title.rating.as_deref(),
                &pick.facts,
            );
            bottom -= 10.0 + 20.0;
            write(ui, pos2(left, bottom), &pick.place, Type::STRONG, TEXT);
            bottom -= 20.0;

            // The film's own lettering if it can be read here, and plain type if not.
            let most = vec2(
                (inside.width() * 0.3).clamp(220.0, 420.0),
                (inside.height() * 0.26).clamp(72.0, 150.0),
            );
            let logo = pick
                .title
                .logo
                .as_deref()
                .map(|url| cx.images.get(ui.ctx(), url, most, Fit::Contain));
            match logo {
                Some(Shown::Ready(logo)) if logo.luma > 0.2 => {
                    let size = logo.size * (most.x / logo.size.x).min(most.y / logo.size.y);
                    let place = Rect::from_min_size(pos2(left, bottom - size.y), size);
                    let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                    let tint = Color32::WHITE.gamma_multiply(logo.opacity);
                    ui.painter().image(logo.texture, place, whole, tint);
                }
                Some(Shown::Loading) => {}
                _ => {
                    let name = &pick.title.name;
                    let name = layout(ui, name, Type::DISPLAY, TEXT, inside.width() * 0.6, 2);
                    let at = pos2(left, bottom - name.size().y);
                    ui.painter().galley(at, name, TEXT);
                }
            }
        });
    }

    /// The titles to choose from, and a button that stops them. True while the pointer is there.
    fn thumbs(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, picks: &[Pick], inside: Rect) -> bool {
        const RADIUS: u8 = 10;
        let size = thumb(inside);
        let width = size.x;
        let middle = inside.bottom() - 20.0;
        let mut rests = false;

        let center = pos2(inside.right() - PAUSE / 2.0, middle);
        let circle = Rect::from_center_size(center, Vec2::splat(PAUSE));
        let (name, icon) = if self.is_paused {
            ("Go on", Icon::Play)
        } else {
            ("Pause", Icon::Pause)
        };
        let response = ui
            .interact(circle, Id::unique("hero pause"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        if response.clicked() {
            self.is_paused = !self.is_paused;
        }
        let light = hover(ui, &response);
        pressable(ui, &response, circle, |ui| {
            let fill = mix(LIFTED, Color32::from_white_alpha(84), light);
            ui.painter().circle_filled(center, PAUSE / 2.0, fill);
            icon.paint(ui.painter(), center, 14.0, TEXT);
        });
        focus_ring(ui, &response, circle, 16);

        #[expect(clippy::cast_precision_loss, reason = "five")]
        let mut left = circle.left() - 12.0 - picks.len() as f32 * (width + THUMB_GAP) + THUMB_GAP;
        for (index, pick) in picks.iter().enumerate() {
            let thumb = Rect::from_min_size(pos2(left, middle - size.y / 2.0), size);
            left += width + THUMB_GAP;
            let response = ui
                .interact(thumb, Id::unique(("hero thumb", index)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let is_here = index == self.at;
            response.widget_info(|| {
                WidgetInfo::selected(Role::RadioButton, true, is_here, &pick.title.name)
            });
            if response.clicked() {
                self.turn_to(index);
            }
            rests |= response.hovered();
            let light = hover(ui, &response);
            pressable(ui, &response, thumb, |ui| {
                let shown = pick
                    .title
                    .background
                    .as_deref()
                    .map(|url| cx.images.get(ui.ctx(), url, size, Fit::Cover));
                picture(ui, thumb, RADIUS, shown.unwrap_or(Shown::Missing));
                let painter = ui.painter();
                if is_here {
                    let edge = Stroke::new(2.0, TEXT);
                    painter.rect_stroke(thumb, RADIUS, edge, StrokeKind::Outside);
                    let track = Rect::from_min_max(
                        pos2(thumb.left() + LINE_GAPS / 2.0, thumb.bottom() - 9.0),
                        pos2(thumb.right() - LINE_GAPS / 2.0, thumb.bottom() - 6.0),
                    );
                    painter.rect_filled(track, 2, Color32::from_white_alpha(90));
                    let done = (self.stayed / STAY).clamp(0.0, 1.0);
                    let done = track.with_max_x(track.left() + track.width() * done);
                    painter.rect_filled(done, 2, TEXT);
                } else {
                    let dim = Color32::from_black_alpha(120).gamma_multiply(1.0 - light);
                    painter.rect_filled(thumb, RADIUS, dim);
                }
            });
            focus_ring(ui, &response, thumb, RADIUS);
        }
        rests
    }
}

/// The size of a small picture, on a card with that much room.
fn thumb(inside: Rect) -> Vec2 {
    let width = ((inside.width() * 0.062) / 4.0).round() * 4.0;
    let width = width.clamp(72.0, 100.0);
    vec2(width, (width * 0.5625).round())
}

/// The picture in the size of the card.
fn large(ui: &Ui, cx: &mut Cx<'_>, pick: &Pick, frame: Rect) -> Shown {
    let Some(url) = pick.title.background.as_deref() else {
        return Shown::Missing;
    };
    cx.images.get(ui.ctx(), url, frame.size(), Fit::Cover)
}

fn smooth(progress: f32) -> f32 {
    let t = progress.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_line_shows_below_the_card() {
        for window in [
            vec2(960.0, 600.0),
            vec2(1280.0, 800.0),
            vec2(1920.0, 1080.0),
        ] {
            let width = window.x - 2.0 * page::margin(window.x);
            let height = height(window, width, 92.0);
            assert!(92.0 + height < window.y - 60.0, "{window:?}: {height}");
            assert!(height >= 360.0);
        }
        // Never taller than the picture is.
        assert!(height(vec2(1000.0, 2000.0), 936.0, 92.0) <= 527.0);
    }

    #[test]
    fn turning_starts_the_clock_again() {
        let mut hero = Hero::default();
        hero.stand(0);
        hero.stayed = 5.0;
        hero.turn_to(2);
        assert_eq!((hero.at, hero.layers.len()), (2, 2));
        assert!(hero.stayed.abs() < f32::EPSILON);
        assert!(hero.go_in(DISSOLVE / 2.0));
        assert!(!hero.go_in(DISSOLVE));
        // The one that is already there does not come in again.
        hero.turn_to(2);
        assert_eq!(
            hero.layers,
            [Layer {
                index: 2,
                amount: 1.0
            }]
        );
    }

    #[test]
    fn choosing_quickly_does_not_make_anything_jump() {
        let mut hero = Hero::default();
        hero.stand(0);
        hero.turn_to(1);
        hero.go_in(DISSOLVE / 4.0);
        let (half, words) = (hero.layers[1], hero.words);
        assert!(half.amount > 0.0 && half.amount < 1.0);
        hero.turn_to(2);
        hero.go_in(0.0);
        assert_eq!((hero.layers[1], hero.words), (half, words));

        // The one in between goes on coming in, below the last one.
        hero.go_in(DISSOLVE * 0.8);
        let indexes: Vec<usize> = hero.layers.iter().map(|layer| layer.index).collect();
        assert_eq!(indexes, [1, 2]);
        assert_eq!(hero.words.index, 2, "nobody saw the words in between");
        hero.go_in(DISSOLVE);
        assert_eq!(hero.layers.len(), 1);
    }
}
