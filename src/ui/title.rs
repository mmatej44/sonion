//! A film or series: what it is, its episodes, and every stream the add-ons found.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CursorIcon, Id, Layout, Mesh, Pos2, Rect, Role, ScrollArea, Sense, Ui,
    UiBuilder, WidgetInfo, pos2, vec2,
};

use super::{
    Action, Cx, Destination, Request, duration, ends_at,
    glass::{self, Look, Pane},
    icons::Icon,
    motion::{self, Spring},
    page,
    theme::{BAR, BAR_TOP, CARD_RADIUS, ICON, LAMP, MUTED, RADIUS, SECONDARY, TEXT, TOP, Type},
    tiles::is_on_list,
    widgets::{
        Button, choice, context_menu, dropdown, facts, hairline, hover, icon_button, layout, menu,
        mix, notice, paragraph, picture, placeholder, progress, row, segments, write, write_right,
    },
};
use crate::{
    addon::{
        Client, Meta, Source, Stream, Video,
        client::Problem,
        manifest::kind_plural,
        stream::{Before, others, pick},
    },
    images::{Fit, Shown},
    store::{MY_LIST, Part, Title, Unfinished},
    work::Load,
};

/// Longer lines are hard to read.
const TEXT_WIDTH: f32 = 600.0;
/// The piece of glass that holds the button once the top of the page is scrolled away.
const TRAY: f32 = 64.0;
/// How far it is from the lower edge of the window.
const TRAY_UP: f32 = 24.0;
/// What the round corners of an episode leave for the picture inside of it.
const STILL_RADIUS: u8 = 8;

/// How long play waits for slower add-ons once there is something to play, in seconds.
const PATIENCE: f64 = 3.0;

pub struct TitlePage {
    title: Title,
    meta: Load<Meta>,
    details: Option<Arc<Meta>>,
    season: Option<i64>,
    /// What the streams below are for.
    part: Option<Part>,
    /// The episode to go on with and its release, as the store knows them.
    due: Option<(String, Before)>,
    found: Vec<Found>,
    sheet: Sheet,
    /// When play was pressed, while streams still come in.
    play: Option<f64>,
    /// How far the tray has come up, from 0 to 1.
    tray: Spring,
}

/// The streams of one add-on.
struct Found {
    addon: String,
    url: String,
    streams: Load<Vec<Stream>>,
}

/// How the list of streams is shown.
#[derive(Default)]
struct Sheet {
    order: Order,
    height: Option<u32>,
    from: Option<String>,
    /// Add-on and stream of every row.
    rows: Vec<(usize, usize)>,
    heights: Vec<u32>,
    /// Only torrents have seeds.
    has_seeds: bool,
    /// What play takes.
    chosen: Option<(usize, usize)>,
    /// It is the file from last time, so nothing that is still on its way can beat it.
    is_known: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Order {
    #[default]
    Quality,
    Size,
    Seeds,
}

impl TitlePage {
    pub fn new(cx: &mut Cx<'_>, title: Title, play: bool, now: f64) -> Self {
        let client = cx.work.client.clone();
        let addons: Vec<String> = cx
            .store
            .addons
            .iter()
            .filter(|addon| addon.manifest.answers("meta", &title.kind, &title.id))
            .map(|addon| addon.url.clone())
            .collect();
        let (kind, id) = (title.kind.clone(), title.id.clone());
        let meta = cx
            .work
            .spawner
            .load(async move { details(client, addons, &kind, &id).await });
        let mut page = Self {
            meta,
            details: None,
            season: None,
            part: None,
            due: due(cx, &title.id),
            found: Vec::new(),
            sheet: Sheet::default(),
            play: play.then_some(now),
            tray: Spring::default(),
            title,
        };
        // A film's streams do not depend on its details, so they need not wait for them.
        if page.title.kind == "movie" {
            let part = Part {
                id: page.title.id.clone(),
                ..Part::default()
            };
            page.choose(cx, part, &[]);
        }
        page
    }

    /// Asks every add-on for streams of an episode or film.
    fn choose(&mut self, cx: &Cx<'_>, part: Part, included: &[Stream]) {
        self.found.clear();
        if included.is_empty() {
            let kind = &self.title.kind;
            for addon in &cx.store.addons {
                if addon.manifest.answers("stream", kind, &part.id) {
                    let client = cx.work.client.clone();
                    let (url, kind, id) = (addon.url.clone(), kind.clone(), part.id.clone());
                    self.found.push(Found {
                        addon: addon.manifest.name.clone(),
                        url: addon.url.clone(),
                        streams: cx
                            .work
                            .spawner
                            .load(async move { client.streams(&url, &kind, &id).await }),
                    });
                }
            }
        } else {
            self.found.push(Found {
                addon: "This title".to_owned(),
                url: String::new(),
                streams: Load::Ready(included.to_vec()),
            });
        }
        self.part = Some(part);
        self.sheet.from = None;
        self.sheet.height = None;
        self.arrange(cx);
    }

    /// Takes in what arrived, and starts playing if that was asked for.
    fn check(&mut self, ui: &Ui, cx: &mut Cx<'_>) {
        if self.meta.check()
            && let Load::Ready(meta) = &self.meta
        {
            let meta = Arc::new(complete(meta.clone(), &self.title));
            self.title = Title::from(&*meta);
            cx.store.learn(&meta);
            self.details = Some(meta.clone());
            self.open(cx, &meta);
        }
        let mut arrived = false;
        for found in &mut self.found {
            arrived |= found.streams.check();
        }
        // Playback may have moved on to the next episode, or to another release.
        let due = due(cx, &self.title.id);
        if self.due != due {
            self.due = due;
            arrived = true;
            let current = self.part.as_ref().map(|part| part.id.as_str());
            if let Some(meta) = self.details.clone().filter(|meta| meta.has_episodes())
                && self.due.as_ref().map(|(id, _)| id.as_str()) != current
            {
                self.open(cx, &meta);
            }
        }
        if arrived {
            self.arrange(cx);
        }

        let Some(since) = self.play else { return };
        let is_waiting = self.meta.is_waiting() && self.part.is_none()
            || self.found.iter().any(|found| found.streams.is_waiting());
        let waited = ui.input(|input| input.time) - since;
        if let Some((addon, stream)) = self.sheet.chosen
            && (!is_waiting || self.sheet.is_known || waited > PATIENCE)
        {
            self.play = None;
            let others = self.others(cx, addon, stream);
            self.start(cx, addon, stream, others);
        } else if is_waiting {
            ui.ctx().request_repaint_after_secs(0.25);
        } else {
            self.play = None;
        }
    }

    /// Picks the episode to go on with, once the episodes are known.
    fn open(&mut self, cx: &Cx<'_>, meta: &Meta) {
        if !meta.has_episodes() {
            let id = meta.single_video();
            if self.part.as_ref().is_none_or(|part| part.id != id) {
                let video = meta.videos.iter().find(|video| video.id == id);
                let part = Part {
                    id: id.to_owned(),
                    ..video.map(Part::from).unwrap_or_default()
                };
                let streams = video.map(|video| video.streams.clone()).unwrap_or_default();
                self.choose(cx, part, &streams);
            }
            return;
        }
        let video = cx
            .store
            .unfinished(&meta.id)
            .and_then(|unfinished| {
                meta.videos
                    .iter()
                    .find(|video| video.id == unfinished.part.id)
            })
            .or_else(|| {
                meta.videos.iter().find(|video| {
                    video.season != Some(0)
                        && !video.is_upcoming()
                        && !cx.store.progress(&video.id).watched
                })
            })
            .or(meta.videos.first());
        if let Some(video) = video {
            self.season = video.season;
            self.choose(cx, Part::from(video), &video.streams);
        }
    }

    /// What was played of this title before.
    fn before(&self, cx: &Cx<'_>) -> Before {
        let unfinished = cx.store.unfinished(&self.title.id);
        unfinished.map(Unfinished::before).unwrap_or_default()
    }

    /// What play goes on with if its first choice does not start.
    fn others(&self, cx: &Cx<'_>, addon: usize, stream: usize) -> Vec<Stream> {
        let Some(picked) = self.stream((addon, stream)) else {
            return Vec::new();
        };
        let streams = self.found.iter().filter_map(|found| found.streams.ready());
        let height = cx.store.settings.height;
        others(streams.flatten(), height, &self.before(cx), picked)
            .into_iter()
            .cloned()
            .collect()
    }

    fn arrange(&mut self, cx: &Cx<'_>) {
        let before = self.before(cx);
        let lists: Vec<(&str, &[Stream])> = self
            .found
            .iter()
            .map(|found| {
                let streams = found.streams.ready().map_or(&[][..], Vec::as_slice);
                (found.addon.as_str(), streams)
            })
            .collect();
        self.sheet
            .arrange(&lists, cx.store.settings.height, &before);
    }

    fn stream(&self, (addon, stream): (usize, usize)) -> Option<&Stream> {
        self.found.get(addon)?.streams.ready()?.get(stream)
    }

    fn start(&self, cx: &mut Cx<'_>, addon: usize, stream: usize, others: Vec<Stream>) {
        let (Some(part), Some(stream)) = (&self.part, self.stream((addon, stream))) else {
            return;
        };
        cx.actions.push(Action::Play(Box::new(Request {
            title: self.title.clone(),
            meta: self.details.clone(),
            part: part.clone(),
            stream: stream.clone(),
            others,
            position: cx.store.resume_position(&part.id),
        })));
    }

    /// How long the chosen episode or film still runs.
    fn minutes(&self, cx: &Cx<'_>) -> Option<u32> {
        let part = self.part.as_ref()?;
        let progress = cx.store.progress(&part.id);
        if progress.duration > 0.0 {
            let left = progress.duration - cx.store.resume_position(&part.id);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "minutes"
            )]
            return Some((left / 60.0).ceil() as u32);
        }
        self.title.minutes
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        self.check(ui, cx);
        let content = ui.max_rect();
        let height = (content.width() * 0.45).clamp(420.0, 660.0);
        let height = height.min(content.height() * 0.8).max(360.0).round();
        let end = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // It begins at the edge of the window, behind the menu.
            let hero = Rect::from_min_size(ui.max_rect().min, vec2(content.width(), height));
            self.backdrop(ui, cx, hero);
            page::column(ui, |ui| {
                ui.add_space(height - 268.0);
                let end = self.head(ui, cx);
                ui.add_space(40.0);
                match self.details.clone() {
                    Some(meta) if meta.has_episodes() => self.series(ui, cx, &meta, content),
                    _ if self.part.is_some() => self.streams(ui, cx, true),
                    _ => self.missing(ui, cx),
                }
                ui.add_space(TRAY + TRAY_UP + 16.0);
                end
            })
        });

        // Once the menu covers the button.
        let is_past = end.inner < content.top() + BAR_TOP + BAR;
        let target = if is_past { 100.0 } else { 0.0 };
        // In hundredths, because springs rest once they are nearly there.
        if self.tray.follow(target, motion::step(ui.ctx()), 17.0, 0.82) {
            ui.ctx().request_repaint();
        }
        if self.tray.value > 0.5 {
            self.tray(ui, cx, content);
        }
    }

    /// What play is about to do, for when the button itself is out of sight.
    fn tray(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, content: Rect) {
        const SIDE: f32 = 24.0;
        let up = self.tray.value / 100.0;
        page::keep_free(ui.ctx(), (TRAY + 12.0) * up.min(1.0));
        let label = self.play_label(cx);
        let button = Button::primary(&label).icon(Icon::Play);
        let summary = self.summary(cx);
        let summary = summary.into_iter().map(|(text, _)| text);
        let summary = summary.collect::<Vec<_>>().join("  ");
        let room = (content.width() * 0.5).min(520.0);
        let name = layout(ui, &self.title.name, Type::STRONG, TEXT, room, 1);
        let summary = layout(ui, summary, Type::META, SECONDARY, room, 1);
        let words = name.size().x.max(summary.size().x);
        let width = SIDE + words + 24.0 + button.width(ui) + 12.0;

        let top = content.bottom() - (TRAY + TRAY_UP) * up;
        let left = (content.center().x - width / 2.0).round();
        let rect = Rect::from_min_size(pos2(left, top), vec2(width, TRAY));
        glass::paint(ui.painter(), &[Pane::new(rect, TRAY / 2.0)], Look::SHEET);
        // What is under it must not notice the pointer.
        ui.interact(rect, ui.scope_id().with("tray"), Sense::click_and_drag());
        let has_more = summary.size().x > 0.0;
        let first = rect.center().y - if has_more { 19.0 } else { 10.0 };
        ui.painter().galley(pos2(left + SIDE, first), name, TEXT);
        let second = pos2(left + SIDE, first + 22.0);
        ui.painter().galley(second, summary, SECONDARY);
        let place = rect.with_max_x(rect.right() - 12.0);
        page::place_right(ui, place, |ui| self.play_button(ui, cx));
    }

    /// The film's own picture. It dissolves into the wall that it lights itself, and is darker
    /// behind the text.
    fn backdrop(&self, ui: &Ui, cx: &mut Cx<'_>, hero: Rect) {
        let Some(url) = self.title.background.as_deref() else {
            if let Some(poster) = self.title.poster.as_deref() {
                cx.ambient.follow(poster);
            }
            return;
        };
        cx.ambient.follow(url);
        let shown = cx.images.get(ui.ctx(), url, hero.size(), Fit::Cover);
        let Shown::Ready(picture) = shown else {
            return;
        };
        let scale = (hero.width() / picture.size.x).max(hero.height() / picture.size.y);
        let part = hero.size() / (picture.size * scale);
        let uv = Rect::from_min_size(pos2((1.0 - part.x) / 2.0, (1.0 - part.y) / 3.0), part);
        let smooth = |from: f32, to: f32, at: f32| {
            let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let opacity = picture.opacity;
        let there = move |y: f32| (1.0 - smooth(0.42, 1.0, y)) * opacity;
        let mut mesh = Mesh::with_texture(picture.texture);
        gradient(&mut mesh, hero, uv, |at| {
            Color32::WHITE.gamma_multiply(there(at.y))
        });
        ui.painter().add(mesh);
        // The narrower the window, the more of the picture the text covers.
        let reach = ((page::margin(hero.width()) + TEXT_WIDTH) / hero.width() + 0.25).max(0.6);
        let mut mesh = Mesh::default();
        gradient(&mut mesh, hero, Rect::ZERO, |at| {
            let side = 0.72 * (1.0 - smooth(0.0, reach, at.x));
            let below = side * smooth(0.0, 0.5, at.y) + 0.3 * smooth(0.3, 0.8, at.y);
            // As light above as the menu needs.
            let dark = below.max(0.28 * (1.0 - smooth(0.0, 0.3, at.y)));
            Color32::from_black_alpha(255).gamma_multiply(dark.min(1.0) * there(at.y))
        });
        ui.painter().add(mesh);
    }

    /// Name, facts, description and the button to press. Returns where the button ends.
    fn head(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) -> f32 {
        const NAME: f32 = 112.0;
        let width = ui.available_width().min(TEXT_WIDTH);
        let (name, _) = ui.allocate_exact_size(vec2(width, NAME), Sense::hover());
        let logo = self.title.logo.as_deref().map(|url| {
            cx.images
                .get(ui.ctx(), url, vec2(360.0, NAME), Fit::Contain)
        });
        match logo {
            Some(Shown::Ready(logo)) if logo.luma > 0.2 => {
                let scale = (360.0 / logo.size.x).min(NAME / logo.size.y);
                let size = logo.size * scale;
                let corner = pos2(name.left(), name.bottom() - size.y);
                let place = Rect::from_min_size(corner, size);
                let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                let tint = Color32::WHITE.gamma_multiply(logo.opacity);
                ui.painter().image(logo.texture, place, full, tint);
            }
            Some(Shown::Loading) => {}
            _ => {
                let text = layout(ui, &self.title.name, Type::DISPLAY, TEXT, width, 2);
                let corner = pos2(name.left(), name.bottom() - text.size().y);
                ui.painter().galley(corner, text, TEXT);
            }
        }

        ui.add_space(20.0);
        self.facts(ui);
        let meta = self.details.clone();
        if let Some(text) = meta.as_ref().and_then(|meta| meta.description.as_deref()) {
            ui.add_space(12.0);
            paragraph(ui, text, Type::BODY, SECONDARY, width, 4);
        }
        if let Some(people) = meta.as_ref().and_then(|meta| people(meta)) {
            ui.add_space(8.0);
            paragraph(ui, people, Type::SMALL, MUTED, width, 1);
        }

        ui.add_space(20.0);
        let buttons = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            self.play_button(ui, cx);
            let is_saved = cx.store.is_saved(&self.title.id);
            let icon = if is_saved { Icon::Check } else { Icon::Plus };
            let name = if is_saved {
                "Take it off My List"
            } else {
                "Put it on My List"
            };
            let button = ui.add(Button::secondary(MY_LIST).icon(icon));
            if button.on_hover_text(name).clicked() {
                cx.actions.push(Action::Save(self.title.clone()));
            }
            if !cx.store.lists.is_empty() {
                let button = icon_button(ui, Icon::Enlist, "Other lists");
                menu(&button, 240.0, |ui| {
                    for list in &cx.store.lists {
                        if is_on_list(ui, &list.name, list.has(&self.title.id)) {
                            let title = self.title.clone();
                            cx.actions.push(Action::Enlist(list.name.clone(), title));
                        }
                    }
                });
            }
            if let Some(trailer) = meta.as_ref().and_then(|meta| meta.trailer.as_deref()) {
                let button = Button::quiet("Trailer").icon(Icon::Clapperboard);
                if ui
                    .add(button)
                    .on_hover_text("Opens in the browser")
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(youtube(trailer)));
                }
            }
        });
        ui.add_space(12.0);
        let (line, _) = ui.allocate_exact_size(vec2(width, Type::SMALL.line), Sense::hover());
        let mut at = line.min;
        for (text, color) in self.summary(cx) {
            at.x = write(ui, at, text, Type::SMALL, color).right() + 12.0;
        }
        buttons.response.rect.bottom()
    }

    fn facts(&self, ui: &mut Ui) {
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        let meta = self.details.as_deref();
        let minutes = meta.map_or(self.title.minutes, |meta| meta.minutes);
        let seasons = meta.map_or(0, |meta| {
            let seasons = meta.seasons();
            seasons.iter().filter(|season| **season != 0).count()
        });
        let mut list: Vec<String> = self.title.released.clone().into_iter().collect();
        list.extend(minutes.map(duration));
        list.extend(match seasons {
            0 => None,
            1 => Some("1 season".to_owned()),
            count => Some(format!("{count} seasons")),
        });
        if let Some(meta) = meta {
            list.extend(meta.genres.iter().take(3).cloned());
        }
        facts(ui, line.min, self.title.rating.as_deref(), &list);
    }

    fn play_label(&self, cx: &Cx<'_>) -> String {
        let is_started = self
            .part
            .as_ref()
            .is_some_and(|part| cx.store.resume_position(&part.id) > 0.0);
        let verb = if self.play.is_some() {
            "Finding a stream"
        } else if is_started {
            "Resume"
        } else {
            "Play"
        };
        match (self.part.as_ref().and_then(Part::code), self.play) {
            (Some(code), None) => format!("{verb} {code}"),
            _ => verb.to_owned(),
        }
    }

    fn play_button(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let label = self.play_label(cx);
        let is_waiting = self.part.is_none() && self.meta.is_waiting()
            || self.found.iter().any(|found| found.streams.is_waiting());
        let can_play = self.sheet.chosen.is_some() || is_waiting;
        let button = Button::primary(&label).icon(Icon::Play).enabled(can_play);
        if ui.add(button).clicked() {
            self.play = Some(ui.input(|input| input.time));
        }
    }

    /// What the button is about to play, and when that would be over.
    fn summary(&self, cx: &Cx<'_>) -> Vec<(String, Color32)> {
        let Some(stream) = self.sheet.chosen.and_then(|chosen| self.stream(chosen)) else {
            let is_waiting = self.found.iter().any(|found| found.streams.is_waiting());
            return is_waiting
                .then(|| (self.asking(), SECONDARY))
                .into_iter()
                .collect();
        };
        let release = &stream.release;
        let mut parts = Vec::new();
        parts.extend(release.height.map(resolution));
        parts.extend(release.medium.map(str::to_owned));
        parts.extend(release.bytes.map(size));
        if let (Source::Torrent(_), Some(seeds)) = (&stream.source, release.seeds) {
            parts.push(counted_seeds(seeds));
        }
        let end = self
            .minutes(cx)
            .map(|minutes| format!("Ends at {}", ends_at(minutes)));
        [(Some(parts.join(", ")), SECONDARY), (end, MUTED)]
            .into_iter()
            .filter_map(|(text, color)| Some((text.filter(|text| !text.is_empty())?, color)))
            .collect()
    }

    fn asking(&self) -> String {
        let names: Vec<&str> = self
            .found
            .iter()
            .filter(|found| found.streams.is_waiting())
            .map(|found| found.addon.as_str())
            .collect();
        format!("Asking {}", listing(&names))
    }

    /// Episodes on the left, the streams of the chosen one always in reach on the right.
    fn series(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, meta: &Meta, content: Rect) {
        const GAP: f32 = 32.0;
        let width = ui.available_width();
        let side = (width * 0.42).clamp(360.0, 480.0).round();
        let area = ui.cursor();
        let left = Rect::from_min_size(area.min, vec2(width - side - GAP, f32::INFINITY));

        let mut child = ui.new_child(egui::UiBuilder::new().id_salt("episodes").max_rect(left));
        self.episodes(&mut child, cx, meta);
        let bottom = child.min_rect().bottom();

        // Follows the page once its top would scroll out of sight.
        let top = area.top().max(content.top() + TOP);
        let height = (content.bottom() - top).max(240.0);
        let right = Rect::from_min_size(pos2(left.right() + GAP, top), vec2(side, height));
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt("streams").max_rect(right));
        self.streams(&mut child, cx, false);

        let rows = f32::from(u8::try_from(self.sheet.rows.len().min(6)).unwrap_or(6));
        let least = area.top() + 120.0 + rows * 68.0;
        let rect = Rect::from_min_max(area.min, pos2(area.left() + width, bottom.max(least)));
        ui.allocate_rect(rect, Sense::hover());
    }

    fn episodes(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, meta: &Meta) {
        let seasons = meta.seasons();
        if seasons.is_empty() {
            page_label(ui, &kind_plural(&meta.kind), "");
        } else {
            self.season_picker(ui, &seasons);
        }
        ui.add_space(12.0);
        let mut chosen = None;
        let mut start = false;
        for video in meta
            .videos
            .iter()
            .filter(|video| video.season == self.season)
        {
            let is_on = self.part.as_ref().is_some_and(|part| part.id == video.id);
            match episode(ui, cx, meta, video, is_on) {
                Some(Pressed::Row) if !is_on => chosen = Some(video),
                Some(Pressed::Play) => {
                    chosen = (!is_on).then_some(video);
                    start = true;
                }
                _ => {}
            }
            ui.add_space(4.0);
        }
        if let Some(video) = chosen {
            self.play = None;
            self.choose(cx, Part::from(video), &video.streams);
        }
        if start {
            self.play = Some(ui.input(|input| input.time));
        }
    }

    fn season_picker(&mut self, ui: &mut Ui, seasons: &[i64]) {
        const CELL: f32 = 36.0;
        const LABEL: f32 = 68.0;
        let corner = ui.cursor().min;
        write(ui, corner + vec2(0.0, 6.0), "Season", Type::SECTION, TEXT);
        // Those that do not fit go below the first season, not below the label.
        let seat = Rect::from_min_max(corner + vec2(LABEL, 0.0), ui.max_rect().max);
        let layout_of_tabs = Layout::left_to_right(Align::Min).with_main_wrap(true);
        ui.scope_builder(
            UiBuilder::new().max_rect(seat).layout(layout_of_tabs),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                for &season in seasons {
                    let text = if season == 0 {
                        "Specials".to_owned()
                    } else {
                        season.to_string()
                    };
                    let is_on = self.season == Some(season);
                    let galley = layout(ui, &text, Type::STRONG, Color32::PLACEHOLDER, 100.0, 1);
                    let width = (galley.size().x + 20.0).max(CELL);
                    let (rect, _) = ui.allocate_exact_size(vec2(width, CELL), Sense::hover());
                    let id = ui.scope_id().with(("season", season));
                    let response = row(ui, id, rect, is_on, 18);
                    response.widget_info(|| {
                        WidgetInfo::selected(Role::Tab, true, is_on, format!("Season {text}"))
                    });
                    let color = if is_on {
                        TEXT
                    } else {
                        mix(SECONDARY, TEXT, hover(ui, &response))
                    };
                    let corner = rect.center() - galley.size() / 2.0;
                    ui.painter()
                        .galley_with_override_text_color(corner, galley, color);
                    if response.clicked() {
                        self.season = Some(season);
                    }
                }
            },
        );
    }

    /// Everything the add-ons found, set like a sheet: the same fact in the same column.
    fn streams(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, is_wide: bool) {
        // Without a filter, the line below says why there are none.
        let note = match self.sheet.rows.len() {
            count if self.sheet.height.is_some() || self.sheet.from.is_some() => {
                format!("{count} match")
            }
            0 => String::new(),
            count => count.to_string(),
        };
        let top = ui.cursor().top();
        page_label(ui, "Streams", &note);
        if self.found.is_empty() {
            no_sources(ui, cx);
            return;
        }

        let mut changed = false;
        if self.sheet.heights.len() > 1 || self.found.len() > 1 {
            let tools = if is_wide {
                Rect::from_min_size(
                    pos2(ui.max_rect().left(), top),
                    vec2(ui.available_width(), 36.0),
                )
            } else {
                ui.add_space(8.0);
                ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover())
                    .0
            };
            let direction = if is_wide {
                Layout::right_to_left(Align::Center)
            } else {
                Layout::left_to_right(Align::Center)
            };
            changed = page::place(ui, tools, direction, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                self.sheet.tools(ui, &self.found, is_wide)
            });
        }
        if changed {
            self.arrange(cx);
        }
        ui.add_space(12.0);

        if is_wide {
            self.rows(ui, cx, true);
        } else {
            // Wide enough for the surfaces of the rows, and for the scroll bar beside the text.
            let area = Rect::from_min_max(ui.cursor().min, ui.max_rect().max)
                .expand2(vec2(Columns::PADDING, 0.0));
            page::place(ui, area, Layout::top_down(Align::Min), |ui| {
                ScrollArea::vertical()
                    .id_salt("sheet")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let inner = ui.max_rect().shrink2(vec2(Columns::PADDING, 0.0));
                        let inner = egui::UiBuilder::new().max_rect(inner);
                        ui.scope_builder(inner, |ui| {
                            self.rows(ui, cx, false);
                            ui.add_space(TRAY + TRAY_UP + 16.0);
                        });
                    });
            });
        }
    }

    fn rows(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, is_wide: bool) {
        let columns = Columns::new(ui.max_rect(), is_wide, self.sheet.has_seeds);
        if is_wide && !self.sheet.rows.is_empty() {
            columns.header(ui);
        }
        let height = if is_wide { 56.0 } else { 64.0 };
        let mut pressed = None;
        for &(addon, stream) in &self.sheet.rows {
            let (line, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            ui.add_space(4.0);
            let rect = line.expand2(vec2(Columns::PADDING, 0.0));
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let Some(found) = self.found.get(addon) else {
                continue;
            };
            let Some(entry) = found
                .streams
                .ready()
                .and_then(|streams| streams.get(stream))
            else {
                continue;
            };
            let id = ui.scope_id().with(("stream", addon, stream));
            let is_chosen = self.sheet.chosen == Some((addon, stream));
            if columns.stream(ui, id, rect, entry, &found.addon, is_chosen) {
                pressed = Some((addon, stream));
            }
        }
        if let Some((addon, stream)) = pressed {
            match self.stream((addon, stream)).map(|stream| &stream.source) {
                Some(Source::Url(_) | Source::Torrent(_)) => {
                    self.play = None;
                    self.start(cx, addon, stream, Vec::new());
                }
                Some(Source::YouTube(id)) => {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(youtube(id)));
                }
                Some(Source::External(url)) => {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                Some(Source::Unsupported) | None => {}
            }
        }

        // Add-ons that are still looking, and those that could not.
        let mut again = None;
        for (index, found) in self.found.iter().enumerate() {
            if let Load::Failed(problem) = &found.streams {
                ui.add_space(12.0);
                let title = format!("{} has a problem", found.addon);
                let retry = Button::secondary("Try again");
                if notice(ui, &title, &problem.0, Some(retry)) {
                    again = Some(index);
                }
            }
        }
        if let Some(index) = again
            && let Some(part) = &self.part
        {
            let client = cx.work.client.clone();
            let url = self.found[index].url.clone();
            let (kind, id) = (self.title.kind.clone(), part.id.clone());
            self.found[index].streams = cx
                .work
                .spawner
                .load(async move { client.streams(&url, &kind, &id).await });
        }
        let is_waiting = self.found.iter().any(|found| found.streams.is_waiting());
        if is_waiting && self.sheet.rows.is_empty() {
            for _ in 0..4 {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                placeholder(ui, rect, RADIUS);
                ui.add_space(4.0);
            }
        } else if is_waiting {
            ui.add_space(8.0);
            paragraph(
                ui,
                self.asking(),
                Type::SMALL,
                MUTED,
                ui.available_width(),
                1,
            );
        } else if self.sheet.rows.is_empty()
            && self
                .found
                .iter()
                .all(|found| found.streams.ready().is_some())
        {
            let names: Vec<&str> = self
                .found
                .iter()
                .map(|found| found.addon.as_str())
                .collect();
            let body = format!(
                "{} came back empty. Another add-on may know more.",
                listing(&names)
            );
            notice(ui, "No streams found", &body, None);
        }
    }

    /// Shown while details are on their way, or when nobody has any.
    fn missing(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if let Load::Failed(problem) = &self.meta {
            let retry = Button::secondary("Try again");
            if notice(ui, "The details are missing", &problem.0, Some(retry)) {
                let now = ui.input(|input| input.time);
                *self = Self::new(cx, self.title.clone(), false, now);
            }
            return;
        }
        for _ in 0..4 {
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 88.0), Sense::hover());
            placeholder(ui, rect, CARD_RADIUS);
            ui.add_space(4.0);
        }
    }
}

/// Fills a rectangle with colors that `color` gives for places from 0 to 1.
fn gradient(mesh: &mut Mesh, rect: Rect, uv: Rect, color: impl Fn(Pos2) -> Color32) {
    const STEPS: u8 = 16;
    let line = u32::from(STEPS) + 1;
    for y in 0..=STEPS {
        for x in 0..=STEPS {
            let at = pos2(f32::from(x), f32::from(y)) / f32::from(STEPS);
            mesh.vertices.push(egui::epaint::Vertex {
                pos: rect.lerp_inside(at.to_vec2()),
                uv: if uv == Rect::ZERO {
                    egui::epaint::WHITE_UV
                } else {
                    uv.lerp_inside(at.to_vec2())
                },
                color: color(at),
            });
            if x < STEPS && y < STEPS {
                let corner = u32::from(y) * line + u32::from(x);
                mesh.add_triangle(corner, corner + 1, corner + line);
                mesh.add_triangle(corner + 1, corner + line, corner + line + 1);
            }
        }
    }
}

impl Sheet {
    fn arrange(&mut self, lists: &[(&str, &[Stream])], wanted: u32, before: &Before) {
        let streams = || {
            lists.iter().enumerate().flat_map(|(addon, (name, list))| {
                list.iter()
                    .enumerate()
                    .map(move |(index, stream)| (addon, index, *name, stream))
            })
        };
        self.heights = streams()
            .filter_map(|(_, _, _, stream)| stream.release.height.map(picture_class))
            .collect();
        self.heights.sort_unstable_by(|a, b| b.cmp(a));
        self.heights.dedup();
        self.has_seeds = streams().any(|(_, _, _, stream)| stream.release.seeds.is_some());

        let mut rows: Vec<(usize, usize, &Stream)> = streams()
            .filter(|(_, _, name, stream)| {
                !matches!(stream.source, Source::Unsupported)
                    && self.height.is_none_or(|height| {
                        stream.release.height.map(picture_class) == Some(height)
                    })
                    && self.from.as_deref().is_none_or(|from| from == *name)
            })
            .map(|(addon, index, _, stream)| (addon, index, stream))
            .collect();
        // A stable sort, so the add-on's own order decides between equals.
        match self.order {
            Order::Quality => rows.sort_by_key(|(_, _, stream)| {
                std::cmp::Reverse(stream.release.height.map_or(0, picture_class))
            }),
            Order::Size => {
                rows.sort_by_key(|(_, _, stream)| std::cmp::Reverse(stream.release.bytes));
            }
            Order::Seeds => {
                rows.sort_by_key(|(_, _, stream)| std::cmp::Reverse(stream.release.seeds));
            }
        }
        self.rows = rows
            .iter()
            .map(|(addon, index, _)| (*addon, *index))
            .collect();

        let chosen = pick(streams().map(|(_, _, _, stream)| stream), wanted, before);
        self.is_known =
            before.mark.is_some() && chosen.is_some_and(|chosen| chosen.mark() == before.mark);
        self.chosen = chosen.and_then(|chosen| {
            streams()
                .find(|(_, _, _, stream)| std::ptr::eq(*stream, chosen))
                .map(|(addon, index, _, _)| (addon, index))
        });
    }

    /// Filters and order. True when one of them changed.
    fn tools(&mut self, ui: &mut Ui, found: &[Found], is_wide: bool) -> bool {
        let mut changed = false;
        let mut orders = vec![
            (Order::Quality, "Best picture".to_owned()),
            (Order::Size, "Largest file".to_owned()),
        ];
        if self.has_seeds || self.order == Order::Seeds {
            orders.push((Order::Seeds, "Most seeds".to_owned()));
        }
        let mut heights: Vec<(Option<u32>, String)> = vec![(None, "All".to_owned())];
        heights.extend(
            self.heights
                .iter()
                .filter(|height| **height >= 720)
                .take(4)
                .map(|height| (Some(*height), resolution(*height))),
        );
        let heights: Vec<(Option<u32>, &str)> = heights
            .iter()
            .map(|(height, label)| (*height, label.as_str()))
            .collect();

        let mut order = |ui: &mut Ui| {
            changed |= dropdown(ui, "Order", &mut self.order, &orders);
        };
        if is_wide {
            order(ui);
        }
        if is_wide && found.len() > 1 {
            let mut names = vec![(None, "All add-ons".to_owned())];
            names.extend(
                found
                    .iter()
                    .map(|found| (Some(found.addon.clone()), found.addon.clone())),
            );
            changed |= dropdown(ui, "Add-on", &mut self.from, &names);
        }
        if heights.len() > 2 {
            changed |= segments(ui, "Picture", &mut self.height, &heights);
        }
        if !is_wide {
            changed |= dropdown(ui, "Order", &mut self.order, &orders);
        }
        changed
    }
}

/// Where each fact of a stream goes.
struct Columns {
    quality: f32,
    name: f32,
    name_end: f32,
    size: f32,
    seeds: Option<f32>,
    from: f32,
    is_wide: bool,
}

impl Columns {
    /// How far the surface of a row reaches out, so the text in it lines up with the page.
    const PADDING: f32 = 12.0;

    fn new(rect: Rect, is_wide: bool, has_seeds: bool) -> Self {
        let (start, end) = (rect.left(), rect.right());
        if is_wide {
            let last = end - 184.0;
            let size = if has_seeds { last - 72.0 } else { last };
            Self {
                quality: start,
                name: start + 72.0,
                name_end: size - 96.0,
                size,
                seeds: has_seeds.then_some(last),
                from: end - 152.0,
                is_wide,
            }
        } else {
            Self {
                quality: start,
                name: start + 56.0,
                name_end: end - 88.0,
                size: end,
                seeds: Some(end),
                from: end,
                is_wide,
            }
        }
    }

    fn header(&self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let top = rect.top();
        write(ui, pos2(self.quality, top), "Picture", Type::META, MUTED);
        write(ui, pos2(self.name, top), "Release", Type::META, MUTED);
        write_right(ui, pos2(self.size, top), "Size", Type::META, MUTED);
        if let Some(seeds) = self.seeds {
            write_right(ui, pos2(seeds, top), "Seeds", Type::META, MUTED);
        }
        write(ui, pos2(self.from, top), "From", Type::META, MUTED);
        hairline(ui, rect.x_range().into(), rect.bottom() - 4.5);
    }

    /// Draws one stream. True when it was pressed.
    fn stream(
        &self,
        ui: &mut Ui,
        id: Id,
        rect: Rect,
        stream: &Stream,
        addon: &str,
        is_chosen: bool,
    ) -> bool {
        let release = &stream.release;
        let response = row(ui, id, rect, is_chosen, RADIUS);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &release.name));
        let hover = hover(ui, &response);
        let quiet = mix(MUTED, SECONDARY, hover.max(f32::from(u8::from(is_chosen))));
        let is_playable = stream.is_playable();

        if self.is_wide {
            // The stream that play takes shows it all the time, the others when asked.
            let shown = if is_chosen { 1.0 } else { hover };
            let icon = if is_playable {
                Icon::Play
            } else {
                Icon::External
            };
            let color = if is_chosen { LAMP } else { TEXT };
            icon.paint(
                ui.painter(),
                pos2(rect.right() - 20.0, rect.center().y),
                ICON,
                color.gamma_multiply(shown),
            );
        }
        // Without a single seed there is little hope, so such a row steps back.
        let ink = if release.seeds == Some(0) {
            quiet
        } else {
            TEXT
        };
        let mut facts = release.facts();
        if !release.languages.is_empty() {
            facts.push(listing(&release.languages));
        }
        if release.cached == Some(false) {
            facts.push("Not cached yet".to_owned());
        }
        if !is_playable {
            facts.insert(0, "Opens in the browser".to_owned());
        }

        // One line stands in the middle of the row, two share it.
        let middle = rect.center().y - 10.0;
        let upper = rect.center().y - 19.0;
        let lower = upper + 22.0;
        let has_more = !facts.is_empty() || !self.is_wide && release.seeds.is_some();
        let first = if has_more { upper } else { middle };
        let figures = if self.is_wide { middle } else { first };

        let width = self.name_end - self.name;
        let name = layout(ui, &release.name, Type::SMALL, ink, width, 1);
        let is_cut = name.elided;
        ui.painter().galley(pos2(self.name, first), name, ink);
        let facts = layout(ui, facts.join(", "), Type::META, quiet, width, 1);
        ui.painter().galley(pos2(self.name, lower), facts, quiet);
        if let Some(height) = release.height {
            write(
                ui,
                pos2(self.quality, figures),
                resolution(height),
                Type::FIGURE,
                ink,
            );
        }
        if let Some(bytes) = release.bytes {
            write_right(ui, pos2(self.size, figures), size(bytes), Type::FIGURE, ink);
        }
        if let (Some(seeds), Some(end)) = (release.seeds, self.seeds) {
            if self.is_wide {
                let text = thousands(seeds);
                write_right(ui, pos2(end, figures), text, Type::FIGURE, ink);
            } else {
                let text = counted_seeds(seeds);
                write_right(ui, pos2(end, lower), text, Type::META, quiet);
            }
        }
        if self.is_wide {
            let width = rect.right() - 36.0 - self.from;
            let source = layout(ui, addon, Type::SMALL, SECONDARY, width, 1);
            let top = if release.indexer.is_some() {
                upper
            } else {
                middle
            };
            ui.painter().galley(pos2(self.from, top), source, SECONDARY);
            if let Some(indexer) = &release.indexer {
                let indexer = layout(ui, indexer, Type::META, quiet, width, 1);
                ui.painter().galley(pos2(self.from, lower), indexer, quiet);
            }
        }

        context_menu(&response, 200.0, |ui| {
            if let Some(link) = link(stream)
                && choice(ui, "Copy link", Some(Icon::Copy))
            {
                ui.ctx().copy_text(link);
            }
        });
        let clicked = response.clicked();
        if is_cut {
            response.on_hover_text_at_pointer(&release.name);
        }
        clicked
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pressed {
    Row,
    Play,
}

/// One episode in the list.
fn episode(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    meta: &Meta,
    video: &Video,
    is_on: bool,
) -> Option<Pressed> {
    const PADDING: f32 = 8.0;
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 88.0), Sense::hover());
    // The surface reaches out, so the pictures line up with everything above them.
    let rect = line.expand2(vec2(PADDING, 0.0));
    let id = ui.scope_id().with(("episode", &video.id));
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let response = row(ui, id, rect, is_on, CARD_RADIUS);
    let name = video.title.clone().unwrap_or_else(|| {
        video
            .episode
            .map_or_else(|| meta.name.clone(), |number| format!("Episode {number}"))
    });
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_on, &name));
    let progress_of = cx.store.progress(&video.id);
    let is_upcoming = video.is_upcoming();

    let still = Rect::from_min_size(rect.min + vec2(PADDING, PADDING), vec2(128.0, 72.0));
    let shown = video
        .thumbnail
        .as_deref()
        .or(meta.background.as_deref())
        .map_or(Shown::Missing, |url| {
            cx.images.get(ui.ctx(), url, still.size(), Fit::Cover)
        });
    picture(ui, still, STILL_RADIUS, shown);
    if progress_of.watched || is_upcoming {
        ui.painter()
            .rect_filled(still, STILL_RADIUS, Color32::from_black_alpha(130));
    }
    let play = ui
        .interact(still, id.with("play"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    play.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Play {name}")));
    let glow = hover(ui, &play).max(0.6 * hover(ui, &response));
    if glow > 0.0 && !is_upcoming {
        ui.painter().circle_filled(
            still.center(),
            18.0,
            Color32::from_black_alpha(170).gamma_multiply(glow),
        );
        Icon::Play.paint(
            ui.painter(),
            still.center(),
            ICON,
            TEXT.gamma_multiply(glow),
        );
    } else if progress_of.watched {
        Icon::Check.paint(ui.painter(), still.center(), ICON, TEXT);
    }
    if progress_of.fraction() > 0.0 {
        let line = Rect::from_min_max(
            pos2(still.left() + 6.0, still.bottom() - 9.0),
            pos2(still.right() - 6.0, still.bottom() - 6.0),
        );
        progress(ui, line, progress_of.fraction());
    }

    let left = still.right() + 16.0;
    let width = line.right() - left;
    let title = video
        .episode
        .map_or_else(|| name.clone(), |number| format!("{number}. {name}"));
    let color = if is_upcoming { SECONDARY } else { TEXT };
    let title = layout(ui, title, Type::STRONG, color, width, 1);
    let day = video.release_day().map(|day| {
        if is_upcoming {
            format!("Airs {day}")
        } else {
            day
        }
    });
    let quiet = if is_on { SECONDARY } else { MUTED };
    let day = layout(ui, day.unwrap_or_default(), Type::META, quiet, width, 1);
    let about = layout(
        ui,
        video.overview.as_deref().unwrap_or_default(),
        Type::META,
        SECONDARY,
        width,
        2,
    );
    let has_about = video.overview.is_some();
    let total = 20.0 + 2.0 + 16.0 + if has_about { 4.0 + about.size().y } else { 0.0 };
    let mut top = rect.center().y - total / 2.0;
    ui.painter().galley(pos2(left, top), title, color);
    top += 22.0;
    ui.painter().galley(pos2(left, top), day, quiet);
    top += 20.0;
    if has_about {
        ui.painter().galley(pos2(left, top), about, SECONDARY);
    }

    context_menu(&response, 224.0, |ui| {
        let watched = progress_of.watched;
        let label = if watched {
            "Mark as not watched"
        } else {
            "Mark as watched"
        };
        if choice(ui, label, Some(Icon::Check)) {
            cx.store.set_watched(&video.id, !watched);
        }
        if choice(ui, "Mark all before as watched", None) {
            for earlier in meta.videos.iter().take_while(|other| other.id != video.id) {
                if earlier.season != Some(0) {
                    cx.store.set_watched(&earlier.id, true);
                }
            }
        }
    });
    if is_upcoming {
        return None;
    }
    if play.clicked() {
        Some(Pressed::Play)
    } else if response.clicked() {
        Some(Pressed::Row)
    } else {
        None
    }
}

/// The episode and the release the store would go on with.
fn due(cx: &Cx<'_>, title: &str) -> Option<(String, Before)> {
    let unfinished = cx.store.unfinished(title)?;
    Some((unfinished.part.id.clone(), unfinished.before()))
}

/// A heading with a count behind it.
fn page_label(ui: &mut Ui, title: &str, note: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
    let name = write(
        ui,
        pos2(rect.left(), rect.top() + 6.0),
        title,
        Type::SECTION,
        TEXT,
    );
    write(
        ui,
        pos2(name.right() + 8.0, rect.top() + 8.0),
        note,
        Type::FIGURE,
        MUTED,
    );
}

/// The first add-on that knows the title decides what it looks like.
async fn details(
    client: Client,
    addons: Vec<String>,
    kind: &str,
    id: &str,
) -> Result<Meta, Problem> {
    let mut problem = None;
    for addon in addons {
        match client.meta(&addon, kind, id).await {
            Ok(Some(meta)) => return Ok(meta),
            Ok(None) => {}
            Err(err) => problem = problem.or(Some(err)),
        }
    }
    Err(problem.unwrap_or_else(|| Problem("None of your add-ons knows this title".to_owned())))
}

/// Fills gaps in the details with what the catalog said.
fn complete(meta: Meta, title: &Title) -> Meta {
    meta.or(&Meta {
        id: title.id.clone(),
        kind: title.kind.clone(),
        name: title.name.clone(),
        poster: title.poster.clone(),
        background: title.background.clone(),
        logo: title.logo.clone(),
        released: title.released.clone(),
        minutes: title.minutes,
        ..Meta::default()
    })
}

fn people(meta: &Meta) -> Option<String> {
    let names = |people: &[String], count: usize| {
        listing(
            &people
                .iter()
                .take(count)
                .map(String::as_str)
                .collect::<Vec<_>>(),
        )
    };
    match (meta.directors.is_empty(), meta.cast.is_empty()) {
        (true, true) => None,
        (false, true) => Some(format!("Directed by {}", names(&meta.directors, 2))),
        (true, false) => Some(format!("With {}", names(&meta.cast, 3))),
        (false, false) => Some(format!(
            "Directed by {}, with {}",
            names(&meta.directors, 2),
            names(&meta.cast, 3)
        )),
    }
}

/// Like `Torrentio, Comet and MediaFusion`.
fn listing(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The usual size a picture belongs to. Wide films have fewer lines than their label says.
fn picture_class(height: u32) -> u32 {
    match height {
        1601.. => 2160,
        1201..=1600 => 1440,
        801..=1200 => 1080,
        577..=800 => 720,
        541..=576 => 576,
        361..=540 => 480,
        241..=360 => 360,
        _ => 240,
    }
}

/// How people call a picture of this height.
pub fn resolution(height: u32) -> String {
    match picture_class(height) {
        2160 => "4K".to_owned(),
        class => format!("{class}p"),
    }
}

pub fn size(bytes: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "rounded for display anyway")]
    let megabytes = bytes as f64 / 1e6;
    if megabytes >= 1000.0 {
        format!("{:.1} GB", megabytes / 1000.0)
    } else {
        format!("{megabytes:.0} MB")
    }
}

/// No add-on delivers streams for this. Says what to do about it.
fn no_sources(ui: &mut Ui, cx: &mut Cx<'_>) {
    ui.add_space(12.0);
    let has_any = cx
        .store
        .addons
        .iter()
        .any(|addon| addon.manifest.provides("stream"));
    let (title, body) = if has_any {
        (
            "None of your add-ons has streams for this",
            "They only know other kinds of titles",
        )
    } else {
        (
            "Nothing here finds streams yet",
            "Streams come from other add-ons, which you add by their link",
        )
    };
    let button = Button::secondary("Find an add-on").icon(Icon::Plus);
    if notice(ui, title, body, Some(button)) {
        cx.actions.push(Action::Go(Destination::Addons(None)));
    }
}

fn thousands(number: u32) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

fn counted_seeds(count: u32) -> String {
    match count {
        1 => "1 seed".to_owned(),
        count => format!("{} seeds", thousands(count)),
    }
}

fn youtube(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// The address of a stream, to use it somewhere else.
fn link(stream: &Stream) -> Option<String> {
    match &stream.source {
        Source::Url(url) | Source::External(url) => Some(url.clone()),
        Source::Torrent(torrent) => Some(format!("magnet:?xt=urn:btih:{}", torrent.hash)),
        Source::YouTube(id) => Some(youtube(id)),
        Source::Unsupported => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streams(json: &str) -> Vec<Stream> {
        serde_json::from_str(json).expect("streams")
    }

    #[test]
    fn figures_read_well() {
        assert_eq!(size(4_370_000_000), "4.4 GB");
        assert_eq!(size(850_400_000), "850 MB");
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(1204), "1,204");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(counted_seeds(1), "1 seed");
        assert_eq!(counted_seeds(1204), "1,204 seeds");
        assert_eq!(resolution(2160), "4K");
        assert_eq!(resolution(1080), "1080p");
        assert_eq!(resolution(1744), "4K");
        assert_eq!(resolution(816), "1080p");
        assert_eq!(resolution(576), "576p");
        assert_eq!(resolution(404), "480p");
        assert_eq!(resolution(240), "240p");
        assert_eq!(listing(&["a", "b", "c"]), "a, b and c");
        assert_eq!(listing(&["a"]), "a");
    }

    #[test]
    fn the_sheet_sorts_filters_and_chooses() {
        let hash = |letter: &str| letter.repeat(40);
        let first = streams(&format!(
            r#"[
                {{"name":"T\n1080p","title":"Film 1080p\n👤 10 💾 2 GB","infoHash":"{}"}},
                {{"name":"T\n4k","title":"Film 2160p\n👤 90 💾 20 GB","infoHash":"{}"}},
                {{"name":"T\n720p","title":"Film 720p\n👤 5 💾 1 GB","infoHash":"{}"}},
                {{"name":"Usenet","nzbUrl":"x"}}
            ]"#,
            hash("a"),
            hash("b"),
            hash("c")
        ));
        let second = streams(r#"[{"name":"Direct 1080p","url":"https://a.example/film.mkv"}]"#);
        let lists = [("One", first.as_slice()), ("Two", second.as_slice())];

        let mut sheet = Sheet::default();
        sheet.arrange(&lists, 1080, &Before::default());
        assert_eq!(sheet.rows, [(0, 1), (0, 0), (1, 0), (0, 2)]);
        assert_eq!(sheet.heights, [2160, 1080, 720]);
        assert!(sheet.has_seeds);
        assert_eq!(sheet.chosen, Some((1, 0)), "a direct link starts at once");

        sheet.order = Order::Seeds;
        sheet.arrange(&lists, 1080, &Before::default());
        assert_eq!(sheet.rows[..2], [(0, 1), (0, 0)]);
        sheet.height = Some(1080);
        sheet.from = Some("One".into());
        sheet.arrange(&lists, 2160, &Before::default());
        assert_eq!(sheet.rows, [(0, 0)]);
        // Filters are for looking, play still knows everything.
        assert_eq!(sheet.chosen, Some((0, 1)));
    }
}
