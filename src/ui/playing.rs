//! The screen while something plays.

use std::process::Child;

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Id, Key, Layout, Modifiers, Rect, ScrollArea, Sense,
    Ui, Vec2, ViewportCommand, WidgetInfo, pos2, vec2,
};

use super::{
    Cx, Request, clock, ends_at,
    glass::{self, Look, Pane},
    icons::{Icon, Shade, shade},
    page,
    settings::SCALES,
    theme::{
        BAR, BAR_TOP, CONTROL, ENTER, HAIRLINE, HERO_RADIUS, LAMP, PANE, PILL, QUICK, RADIUS,
        SECONDARY, SMALL_RADIUS, TEXT, Type, WALL, ease,
    },
    widgets::{
        Button, branch, cue_mark, focus_ring, hover, icon_button, layout, option, panel, picture,
        segments, write,
    },
};
use crate::{
    addon::{
        Source, Stream, Subtitle,
        stream::{Before, others, pick},
    },
    awake::Awake,
    images::{Fit, Shown},
    language,
    player::{
        Canvas, Player, Track, Video,
        external::{self, Order},
        mpv,
    },
    store::{Part, PlayerChoice, Unfinished},
    torrent::{Opened, Options, Stats},
    work::Load,
};

/// How long the controls stay after the pointer rests, in seconds.
const STAY: f64 = 2.5;
/// How long before the end the next episode is announced, in seconds.
const CUE: f64 = 30.0;
/// How often the position is remembered, in seconds.
const NOTE: f64 = 5.0;
/// The glass with the controls, how far it is from the edges, and the widest it gets.
const PANEL: f32 = 96.0;
const APART: f32 = 24.0;
const WIDEST: f32 = 1480.0;
/// From a button of the controls up to a panel that opens above them.
const ABOVE: f32 = 54.0;
/// After this long without a picture, there is a way to pick something else.
const DOUBT: f64 = 15.0;
/// After this long without anybody who shares it, the next best stream gets its chance.
const DESERTED: f64 = 7.0;

pub struct Playing {
    request: Request,
    phase: Phase,
    /// When this phase began.
    since: f64,
    player: Option<Player>,
    /// The torrent behind the stream, and how it is doing.
    torrent: Option<(String, Stats)>,
    /// Whether another stream was tried before, and nobody was there.
    is_second_try: bool,
    checked: f64,
    /// Subtitles that add-ons were asked for, with the name of the add-on.
    offers: Vec<(String, Load<Vec<Subtitle>>)>,
    subtitles: Vec<Offer>,
    /// Whether subtitles were picked, by the user or for them.
    has_subtitles: bool,
    /// The language that is open in the subtitle menu.
    language: Option<String>,
    /// The language the subtitles were to have when the film started. Choosing another one does
    /// not shuffle the menu.
    wanted: String,
    next: Option<Part>,
    /// Streams of the next episode, asked for shortly before it begins.
    upcoming: Vec<Load<Vec<Stream>>>,
    is_next_declined: bool,
    /// Where the user drags the position to.
    drag: Option<f64>,
    /// When the picture stopped for lack of data.
    stalled: Option<f64>,
    moved: f64,
    noted: f64,
    /// How much of the picture is covered from below, so subtitles stand above that.
    covered: f32,
    /// The upper edge of the panel for subtitles, while it is open.
    panel: Option<f32>,
    was_fullscreen: bool,
    awake: Option<Awake>,
}

/// Subtitles from the web.
struct Offer {
    subtitle: Subtitle,
    /// The language in words.
    language: String,
    /// Who has them.
    source: String,
}

enum Phase {
    /// Looks for streams of the next episode.
    Finding,
    /// The torrent looks for people who share it.
    Opening(Load<Opened>),
    /// In this window.
    Here,
    /// In another program.
    Elsewhere(&'static str, Child),
    /// What went wrong, what to do about it, and the button that leads there.
    Failed(String, String, &'static str),
}

impl Playing {
    pub fn new(ui: &Ui, cx: &mut Cx<'_>, canvas: &Canvas, request: Request) -> Self {
        let now = ui.input(|input| input.time);
        let mut playing = Self {
            next: following(&request),
            request,
            phase: Phase::Finding,
            since: now,
            player: None,
            torrent: None,
            is_second_try: false,
            checked: 0.0,
            offers: Vec::new(),
            subtitles: Vec::new(),
            has_subtitles: false,
            language: None,
            wanted: cx.store.settings.subtitle_language.clone(),
            upcoming: Vec::new(),
            is_next_declined: false,
            drag: None,
            stalled: None,
            moved: now,
            noted: now,
            covered: 0.0,
            panel: None,
            was_fullscreen: is_fullscreen(ui),
            awake: None,
        };
        playing.begin(ui, cx, canvas);
        playing
    }

    /// Starts the stream of the request.
    fn begin(&mut self, ui: &Ui, cx: &mut Cx<'_>, canvas: &Canvas) {
        self.since = ui.input(|input| input.time);
        self.offers.clear();
        self.subtitles = offered(self.request.stream.subtitles.clone(), "With the stream");
        self.has_subtitles = false;
        self.language = None;
        self.upcoming.clear();
        self.is_next_declined = false;
        self.drag = None;

        let before = self.torrent.take().map(|(hash, _)| hash);
        let engine = &cx.work.engine;
        match &self.request.stream.source {
            Source::Url(url) => {
                engine.want(None);
                let url = url.clone();
                self.open(ui, cx, canvas, &url);
                self.ask_for_subtitles(cx, None);
            }
            Source::Torrent(torrent) => {
                engine.want(Some(&torrent.hash));
                self.torrent = Some((torrent.hash.clone(), Stats::default()));
                let limit = cx.store.settings.upload_kilobytes.saturating_mul(1024);
                let options = Options {
                    upload_limit: std::num::NonZeroU32::new(limit),
                    dht: true,
                };
                // Finding people takes a moment, and so does opening the player for the first time.
                cx.work.spawner.detach(async {
                    let load = || drop(mpv::availability());
                    let _ = tokio::task::spawn_blocking(load).await;
                });
                let (engine, torrent) = (engine.clone(), torrent.clone());
                self.phase = Phase::Opening(
                    cx.work
                        .spawner
                        .load(async move { engine.open(&torrent, &options).await }),
                );
            }
            _ => self.fail("This stream does not play here", "It needs another program"),
        }
        // The previous episode may be from the same torrent, which then keeps running.
        if let Some(before) = before
            && self
                .torrent
                .as_ref()
                .is_none_or(|(hash, _)| *hash != before)
        {
            close_torrent(cx, before);
        }
    }

    /// Hands an address to the player of the user's choice.
    fn open(&mut self, ui: &Ui, cx: &mut Cx<'_>, canvas: &Canvas, url: &str) {
        self.since = ui.input(|input| input.time);
        let name = self.name();
        let others = external::installed();
        let wanted = match &cx.store.settings.player {
            PlayerChoice::Here => None,
            PlayerChoice::External(name) => others.iter().find(|other| other.name == name),
        };
        if wanted.is_none() {
            if self.player.is_none() {
                match Player::new(canvas, ui.ctx(), &cx.store.settings) {
                    Ok(player) => self.player = Some(player),
                    Err(err) => tracing::warn!("no playback in the window: {err:#}"),
                }
            }
            if let Some(player) = &mut self.player {
                player.open(&Video {
                    url,
                    title: &name,
                    start: self.request.position,
                    headers: &self.request.stream.headers,
                    is_local: self.torrent.is_some(),
                });
                self.phase = Phase::Here;
                self.awake = Some(Awake::new(&cx.work.spawner));
                return;
            }
        }
        // Without libmpv, any other player will do.
        let Some(other) = wanted.or(others.first()) else {
            let title = "This computer has no video player yet".to_owned();
            self.phase = Phase::Failed(title, MISSING.to_owned(), "Back");
            return;
        };
        let order = Order {
            url,
            title: &name,
            start: self.request.position,
            headers: &self.request.stream.headers,
        };
        match other.open(&order) {
            Ok(child) => self.phase = Phase::Elsewhere(other.name, child),
            Err(err) => {
                let title = format!("{} did not start", other.name);
                self.fail(&title, &err.to_string());
            }
        }
    }

    /// This stream does not work, but another one may.
    fn fail(&mut self, title: &str, body: &str) {
        self.phase = Phase::Failed(title.to_owned(), body.to_owned(), "Choose another stream");
    }

    /// Like `Sintel` or `The Show, S2 E4`.
    fn name(&self) -> String {
        match self.request.part.code() {
            Some(code) => format!("{}, {code}", self.request.title.name),
            None => self.request.title.name.clone(),
        }
    }

    /// Asks add-ons for subtitles. They match better when the file is known.
    fn ask_for_subtitles(&mut self, cx: &Cx<'_>, opened: Option<&Opened>) {
        let stream = &self.request.stream;
        let mut extra = Vec::new();
        if let Some(hash) = &stream.video_hash {
            extra.push(("videoHash", hash.clone()));
        }
        if let Some(size) = stream.video_size.or(opened.map(|opened| opened.bytes)) {
            extra.push(("videoSize", size.to_string()));
        }
        let file = stream
            .file
            .clone()
            .or(opened.map(|opened| opened.name.clone()));
        if let Some(file) = file {
            extra.push(("filename", file));
        }
        let kind = &self.request.title.kind;
        for addon in &cx.store.addons {
            if !addon
                .manifest
                .answers("subtitles", kind, &self.request.part.id)
            {
                continue;
            }
            let client = cx.work.client.clone();
            let (url, kind) = (addon.url.clone(), kind.clone());
            let (id, extra) = (self.request.part.id.clone(), extra.clone());
            let load = cx
                .work
                .spawner
                .load(async move { client.subtitles(&url, &kind, &id, &extra).await });
            self.offers.push((addon.manifest.name.clone(), load));
        }
    }

    /// Takes in everything that happened since the last frame. True when playback is over.
    fn check(&mut self, ui: &Ui, cx: &mut Cx<'_>, canvas: &Canvas) -> bool {
        let now = ui.input(|input| input.time);
        if let Some(player) = &mut self.player {
            player.check();
        }
        for (source, load) in &mut self.offers {
            if load.check()
                && let Load::Ready(subtitles) = load
            {
                self.subtitles
                    .extend(offered(std::mem::take(subtitles), source));
            }
        }
        if let Some((hash, stats)) = &mut self.torrent
            && now - self.checked > 0.5
        {
            self.checked = now;
            *stats = cx.work.engine.stats(hash).unwrap_or_default();
        }

        if self.is_deserted(now) {
            self.try_another(ui, cx, canvas);
        }
        match &mut self.phase {
            Phase::Opening(load) => {
                if load.check() {
                    match std::mem::replace(&mut self.phase, Phase::Finding) {
                        Phase::Opening(Load::Ready(opened)) => {
                            self.open(ui, cx, canvas, &opened.url);
                            self.ask_for_subtitles(cx, Some(&opened));
                        }
                        Phase::Opening(Load::Failed(problem)) => {
                            self.fail("This torrent does not start", &problem.0);
                            // One that is broken is no better than one that nobody shares.
                            self.try_another(ui, cx, canvas);
                        }
                        _ => {}
                    }
                }
            }
            Phase::Finding => self.find(ui, cx, canvas),
            Phase::Elsewhere(_, child) => {
                ui.ctx().request_repaint_after_secs(1.0);
                // Some players pass the video on to a window that is already open and end
                // right away. Then only the user can tell when it is over.
                let has_ended = matches!(child.try_wait(), Ok(Some(_)));
                return has_ended && now - self.since > 10.0;
            }
            Phase::Here => return self.follow(cx, now),
            Phase::Failed(..) => {}
        }
        false
    }

    /// Whether nobody seems to share this torrent. Those who picked it themselves may be patient,
    /// but whoever just pressed play wants to see the film.
    fn is_deserted(&self, now: f64) -> bool {
        let is_torrent = matches!(self.request.stream.source, Source::Torrent(_));
        let is_alone = match &self.phase {
            Phase::Opening(_) => true,
            Phase::Here => {
                let has_peers = |(_, stats): &(String, Stats)| stats.peers > 0 || stats.complete;
                let has_started = |player: &Player| player.state.has_started;
                !self.torrent.as_ref().is_some_and(has_peers)
                    && !self.player.as_ref().is_some_and(has_started)
            }
            Phase::Finding | Phase::Elsewhere(..) | Phase::Failed(..) => false,
        };
        is_torrent && is_alone && now - self.since > DESERTED
    }

    /// Plays the next best stream instead, if there is one.
    fn try_another(&mut self, ui: &Ui, cx: &mut Cx<'_>, canvas: &Canvas) {
        if self.request.others.is_empty() {
            return;
        }
        tracing::info!("this stream does not start, trying the next one");
        if let Some(player) = &mut self.player {
            player.stop();
        }
        self.request.stream = self.request.others.remove(0);
        self.is_second_try = true;
        self.begin(ui, cx, canvas);
    }

    /// Looks after a video in this window. True when it is over.
    fn follow(&mut self, cx: &mut Cx<'_>, now: f64) -> bool {
        let Some(player) = &self.player else {
            return true;
        };
        let state = player.state.clone();
        if let Some(problem) = state.problem {
            tracing::info!("the stream failed: {problem}");
            self.fail("This stream does not play", &problem);
            return false;
        }
        if !state.has_started {
            return false;
        }
        self.choose_subtitles(cx);
        if now - self.noted > NOTE && !state.is_paused {
            self.noted = now;
            self.note(cx);
        }
        let left = state.duration - state.position;
        let wants_next = self.next.is_some() && cx.store.settings.next_episode;
        if wants_next && left < CUE && state.duration > 4.0 * CUE && self.upcoming.is_empty() {
            self.look_ahead(cx);
        }
        if state.has_ended {
            self.note(cx);
            if wants_next && !self.is_next_declined {
                self.advance(cx, now);
                return false;
            }
            return true;
        }
        false
    }

    /// Remembers how far playback got.
    fn note(&self, cx: &mut Cx<'_>) {
        let Some(player) = &self.player else { return };
        let state = &player.state;
        let position = if state.has_ended {
            state.duration
        } else {
            state.position
        };
        cx.store
            .record(self.reached(position, state.duration), self.next.clone());
    }

    fn reached(&self, position: f64, duration: f64) -> Unfinished {
        let Before { mark, group } = self.request.stream.before();
        Unfinished {
            title: self.request.title.clone(),
            part: self.request.part.clone(),
            position,
            duration,
            mark,
            group,
            updated: 0,
        }
    }

    /// Turns subtitles on in the language from the settings, if the file has none itself.
    fn choose_subtitles(&mut self, cx: &Cx<'_>) {
        let wanted = &cx.store.settings.subtitle_language;
        let Some(player) = &self.player else { return };
        if self.has_subtitles || wanted.is_empty() || player.state.tracks.is_empty() {
            return;
        }
        if player.subtitles().any(|track| track.selected) {
            self.has_subtitles = true;
        } else if let Some(offer) = self
            .subtitles
            .iter()
            .find(|offer| language::is_same(&offer.subtitle.language, wanted))
        {
            let Subtitle { url, language, .. } = &offer.subtitle;
            player.add_subtitles(url, &offer.language, language);
            self.has_subtitles = true;
        }
    }

    // The next episode

    fn look_ahead(&mut self, cx: &Cx<'_>) {
        let Some(next) = &self.next else { return };
        let video = self
            .request
            .meta
            .as_ref()
            .and_then(|meta| meta.videos.iter().find(|video| video.id == next.id));
        if let Some(video) = video.filter(|video| !video.streams.is_empty()) {
            self.upcoming.push(Load::Ready(video.streams.clone()));
            return;
        }
        let kind = &self.request.title.kind;
        for addon in &cx.store.addons {
            if addon.manifest.answers("stream", kind, &next.id) {
                let client = cx.work.client.clone();
                let (url, kind, id) = (addon.url.clone(), kind.clone(), next.id.clone());
                self.upcoming.push(
                    cx.work
                        .spawner
                        .load(async move { client.streams(&url, &kind, &id).await }),
                );
            }
        }
    }

    /// Goes on with the next episode.
    fn advance(&mut self, cx: &Cx<'_>, now: f64) {
        if self.upcoming.is_empty() {
            self.look_ahead(cx);
        }
        let Some(next) = self.next.take() else { return };
        if let Some(player) = &mut self.player {
            player.stop();
        }
        self.request.position = cx.store.resume_position(&next.id);
        self.request.part = next;
        self.next = following(&self.request);
        self.phase = Phase::Finding;
        self.since = now;
    }

    fn find(&mut self, ui: &Ui, cx: &mut Cx<'_>, canvas: &Canvas) {
        for load in &mut self.upcoming {
            load.check();
        }
        let now = ui.input(|input| input.time);
        let is_waiting = self.upcoming.iter().any(Load::is_waiting);
        // One slow add-on should not hold up the evening.
        if is_waiting && now - self.since < 4.0 {
            ui.ctx().request_repaint_after_secs(0.25);
            return;
        }
        let streams = self.upcoming.iter().filter_map(Load::ready).flatten();
        let before = self.request.stream.before();
        let height = cx.store.settings.height;
        let chosen = pick(streams.clone(), height, &before).cloned();
        match chosen {
            Some(stream) => {
                let others = others(streams, height, &before, &stream);
                self.request.others = others.into_iter().cloned().collect();
                self.request.stream = stream;
                self.is_second_try = false;
                self.begin(ui, cx, canvas);
            }
            None if is_waiting => ui.ctx().request_repaint_after_secs(0.25),
            None => {
                let code = self.request.part.code().unwrap_or_default();
                let title = format!("No stream found for {code}");
                self.fail(&title, "Your add-ons came back empty");
            }
        }
    }

    // The screen

    /// Draws everything. True when the user leaves or playback is over.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, canvas: &Canvas) -> bool {
        let is_over = self.check(ui, cx, canvas) || self.shortcuts(ui, cx);
        let screen = ui.max_rect();
        ui.painter().rect_filled(screen, 0, Color32::BLACK);

        let has_started = matches!(self.phase, Phase::Here)
            && self
                .player
                .as_ref()
                .is_some_and(|player| player.state.has_started);
        if let (Phase::Here, Some(player)) = (&self.phase, &self.player) {
            player.paint(ui.painter(), screen);
        }

        // Under everything else: click to pause, twice for the whole screen.
        let video = ui.interact(screen, Id::unique("video"), Sense::click());
        if video.clicked() && has_started {
            self.toggle_pause(cx);
        }
        if video.double_clicked() {
            toggle_fullscreen(ui);
        }

        // The house lights go down, then the picture comes up.
        let lit = ui.ctx().animate_bool_with_time_and_easing(
            Id::unique("lit"),
            has_started,
            if has_started { 0.6 } else { 0.0 },
            ease,
        );
        if lit < 1.0 {
            self.cover(ui, cx, screen, 1.0 - lit);
        }

        let is_active = self.is_active(ui, has_started);
        let shown = ui.ctx().animate_bool_with_time_and_easing(
            Id::unique("controls"),
            is_active,
            QUICK,
            ease,
        );
        let covered = match self.panel.take() {
            Some(top) => ((screen.bottom() - top) / screen.height()).clamp(0.0, 0.8),
            None if is_active => covered_by_controls(screen.height()),
            None => 0.0,
        };
        if has_started && (self.covered - covered).abs() > 0.005 {
            self.covered = covered;
            if let Some(player) = &self.player {
                player.lift_subtitles(covered);
            }
        }
        if !is_active && has_started {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }
        let mut leaves = is_over;
        if shown > 0.0 {
            leaves |= self.head(ui, screen, shown);
            if has_started {
                self.controls(ui, cx, screen, shown);
            }
        }
        if has_started {
            self.waiting(ui, screen);
            self.announce(ui, cx, screen);
        }
        leaves |= self.wayout(ui, cx, screen);
        leaves
    }

    /// Whether the controls are up.
    fn is_active(&mut self, ui: &Ui, has_started: bool) -> bool {
        let (now, has_moved) = ui.input(|input| {
            let moved = input.pointer.delta().length() > 0.0 || input.pointer.any_down();
            (input.time, moved)
        });
        if has_moved {
            self.moved = now;
        }
        let is_paused = self
            .player
            .as_ref()
            .is_some_and(|player| player.state.is_paused);
        if is_paused {
            // The time it ends at moves on.
            ui.ctx().request_repaint_after_secs(15.0);
        }
        if !has_started || is_paused || egui::Popup::is_any_open(ui.ctx()) || self.drag.is_some() {
            return true;
        }
        let rest = self.moved + STAY - now;
        if rest > 0.0 {
            #[expect(clippy::cast_possible_truncation, reason = "a short time")]
            ui.ctx().request_repaint_after_secs(rest as f32);
        }
        rest > 0.0
    }

    fn toggle_pause(&mut self, cx: &mut Cx<'_>) {
        if let Some(player) = &mut self.player {
            player.toggle_pause();
        }
        self.note(cx);
    }

    /// Reads the keyboard. True when the user leaves.
    fn shortcuts(&mut self, ui: &Ui, cx: &mut Cx<'_>) -> bool {
        if egui::Popup::is_any_open(ui.ctx()) {
            return false;
        }
        let pressed = |key: Key| ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        if pressed(Key::F) || pressed(Key::F11) {
            toggle_fullscreen(ui);
        }
        if pressed(Key::Escape) {
            if is_fullscreen(ui) && !self.was_fullscreen {
                toggle_fullscreen(ui);
            } else {
                return true;
            }
        }
        let back = ui.input(|input| {
            input.pointer.button_pressed(egui::PointerButton::Extra1)
                || (input.modifiers.alt && input.key_pressed(Key::ArrowLeft))
        });
        if back {
            return true;
        }
        if pressed(Key::Space) || pressed(Key::K) {
            self.toggle_pause(cx);
        }
        if pressed(Key::N) && self.next.is_some() {
            self.note(cx);
            self.advance(cx, ui.input(|input| input.time));
        }
        let Some(player) = &mut self.player else {
            return false;
        };
        let steps = [
            (Key::ArrowLeft, -10.0),
            (Key::J, -10.0),
            (Key::ArrowRight, 10.0),
            (Key::L, 10.0),
        ];
        let mut acted = false;
        for (key, seconds) in steps {
            if pressed(key) {
                player.seek_by(seconds);
                acted = true;
            }
        }
        for (key, step) in [(Key::ArrowUp, 5.0), (Key::ArrowDown, -5.0)] {
            if pressed(key) {
                player.set_volume(player.state.volume + step);
                acted = true;
            }
        }
        if pressed(Key::M) {
            player.toggle_mute();
            acted = true;
        }
        if pressed(Key::A) {
            let tracks: Vec<&Track> = player.audio().collect();
            let current = tracks.iter().position(|track| track.selected).unwrap_or(0);
            if tracks.len() > 1 {
                let next = tracks[(current + 1) % tracks.len()];
                player.choose_audio(next.id);
                cx.store
                    .configure(|settings| settings.prefer_sound(&language_of(next)));
            }
        }
        if pressed(Key::S) {
            // Through all tracks, then off, then from the start.
            let current = player.subtitles().position(|track| track.selected);
            let next = current.map_or(0, |current| current + 1);
            let next = player.subtitles().nth(next);
            player.choose_subtitles(next.map(|track| track.id));
            self.has_subtitles = true;
            let language = next.map(language_of);
            cx.store
                .configure(|settings| settings.prefer_subtitles(language.as_deref()));
        }
        let scroll = ui.input(|input| input.smooth_scroll_delta().y);
        if scroll.abs() > 0.0 {
            player.set_volume(player.state.volume + f64::from(scroll) * 0.1);
            acted = true;
        }
        if acted {
            self.moved = ui.input(|input| input.time);
            remember_volume(cx, player);
        }
        false
    }

    /// What there is to see before the picture: the film's still in a dark room.
    fn cover(&self, ui: &mut Ui, cx: &mut Cx<'_>, screen: Rect, opacity: f32) {
        let painter = ui.painter();
        painter.rect_filled(screen, 0, WALL.gamma_multiply(opacity));
        let title = &self.request.title;
        let still = title.background.as_deref().or(title.poster.as_deref());
        let shown = still.map(|url| cx.images.get(ui.ctx(), url, screen.size(), Fit::Cover));
        if let Some(Shown::Ready(still)) = shown {
            let scale = (screen.width() / still.size.x).max(screen.height() / still.size.y);
            let part = screen.size() / (still.size * scale);
            let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
            // Bright for a moment, then dimmed while the audience waits.
            let age = ui.input(|input| input.time) - self.since;
            #[expect(clippy::cast_possible_truncation, reason = "a short time")]
            let dim = 0.55 - 0.33 * ease((age / 1.6).clamp(0.0, 1.0) as f32);
            if age < 1.6 {
                ui.ctx().request_repaint();
            }
            let tint = Color32::WHITE.gamma_multiply(dim * still.opacity * opacity);
            ui.painter().image(still.texture, screen, uv, tint);
        }

        let left = screen.left() + 48.0;
        let bottom = screen.bottom() - 48.0;
        let (status, detail) = self.status();
        let color = SECONDARY.gamma_multiply(opacity);
        let detail = layout(ui, detail, Type::BODY, color, screen.width() * 0.6, 2);
        let top = bottom - detail.size().y;
        ui.painter().galley(pos2(left, top), detail, color);
        write(
            ui,
            pos2(left, top - 32.0),
            status,
            Type::HEADING,
            TEXT.gamma_multiply(opacity),
        );
    }

    /// What the cover says, in one line and a quieter second one.
    fn status(&self) -> (String, String) {
        let name = self.name();
        let release = self.request.stream.release.name.clone();
        match &self.phase {
            Phase::Finding => (name, "Looking for a stream".to_owned()),
            Phase::Opening(_) if self.is_second_try => {
                (name, "Nobody was there, trying another stream".to_owned())
            }
            Phase::Opening(_) => (name, "Looking for people who share this".to_owned()),
            Phase::Here => match &self.torrent {
                Some((_, stats)) if stats.peers > 0 => (name, transfer(stats)),
                Some(_) => (name, "Connecting to people who share this".to_owned()),
                None => (name, format!("Loading {release}")),
            },
            Phase::Elsewhere(player, _) => (
                format!("{name} plays in {player}"),
                match &self.torrent {
                    Some(_) => "Keep this open while you watch".to_owned(),
                    None => "Come back here when you are done".to_owned(),
                },
            ),
            Phase::Failed(title, body, _) => (title.clone(), body.clone()),
        }
    }

    /// Buttons on the cover, for when there is something to decide. True to leave.
    fn wayout(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, screen: Rect) -> bool {
        let now = ui.input(|input| input.time);
        let has_started = self
            .player
            .as_ref()
            .is_some_and(|player| player.state.has_started);
        let waits = !matches!(self.phase, Phase::Here) || !has_started;
        let place = Rect::from_min_max(
            pos2(screen.left() + 48.0, screen.bottom() - 84.0),
            pos2(screen.right() - 48.0, screen.bottom() - 48.0),
        );
        match &self.phase {
            Phase::Failed(_, _, way) => {
                page::place_right(ui, place, |ui| ui.add(Button::primary(way)).clicked())
            }
            Phase::Elsewhere(..) => page::place_right(ui, place, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let is_done = ui.add(Button::primary("Done watching")).clicked();
                if is_done {
                    cx.store.finish(self.reached(0.0, 0.0), self.next.clone());
                }
                is_done || ui.add(Button::secondary("Stop")).clicked()
            }),
            _ if waits && (self.is_second_try || now - self.since > DOUBT) => {
                ui.ctx().request_repaint_after_secs(0.5);
                page::place_right(ui, place, |ui| {
                    let button = Button::secondary("Choose another stream");
                    ui.add(button).clicked()
                })
            }
            _ if waits => {
                ui.ctx().request_repaint_after_secs(0.5);
                false
            }
            _ => false,
        }
    }

    /// Title and way back. True when that was taken.
    fn head(&self, ui: &mut Ui, screen: Rect, opacity: f32) -> bool {
        let upper = screen.with_max_y(screen.top() + 140.0);
        let dark = Color32::from_black_alpha(110).gamma_multiply(opacity);
        shade(ui.painter(), upper, 0, Shade::Up, dark);

        let request = &self.request;
        let name = &request.title.name;
        let name = layout(ui, name, Type::SECTION, TEXT, screen.width() * 0.4, 1);
        let about = match (request.part.code(), &request.part.name) {
            (Some(code), Some(name)) => format!("{code}, {name}"),
            (Some(code), None) => code,
            _ => request.title.released.clone().unwrap_or_default(),
        };
        let about = layout(ui, about, Type::BODY, SECONDARY, screen.width() * 0.3, 1);
        let gap = if about.size().x > 0.0 { 12.0 } else { 0.0 };
        let start = 6.0 + CONTROL + 8.0;
        let width = start + name.size().x + gap + about.size().x + 24.0;
        let corner = screen.min + vec2(APART, BAR_TOP);
        let bar = Rect::from_min_size(corner, vec2(width.ceil(), BAR));
        glass_at(ui, bar, 26, opacity);
        ui.interact(bar, Id::unique("player bar"), Sense::click_and_drag());

        // While the picture is on its way, the cover says how it gets here.
        let is_seen = match &self.phase {
            Phase::Elsewhere(..) => true,
            _ => self
                .player
                .as_ref()
                .is_some_and(|player| player.state.has_started),
        };
        // Makes room for the cue mark near the end.
        let is_late = self.player.as_ref().is_some_and(|player| {
            self.next.is_some() && player.state.duration - player.state.position < CUE
        });
        let stats = self.torrent.as_ref().map(|(_, stats)| stats);
        let stats = stats.filter(|stats| !stats.complete && stats.peers > 0);

        ui.scope(|ui| {
            ui.set_opacity(opacity);
            if let Some(stats) = stats.filter(|_| is_seen && !is_late) {
                let text = layout(ui, transfer(stats), Type::SMALL, TEXT, 400.0, 1);
                let size = vec2(text.size().x + 32.0, 36.0);
                let place = pos2(screen.right() - APART, bar.center().y);
                let pill = Align2::RIGHT_CENTER.anchor_size(place, size);
                glass_at(ui, pill, 18, opacity);
                ui.painter()
                    .galley(pill.center() - text.size() / 2.0, text, TEXT);
            }
            let x = bar.left() + start;
            let middle = bar.center().y;
            let end = x + name.size().x + gap;
            let at = pos2(x, middle - name.size().y / 2.0);
            ui.painter().galley(at, name, TEXT);
            let at = pos2(end, middle - about.size().y / 2.0 + 1.0);
            ui.painter().galley(at, about, SECONDARY);
            let button = Rect::from_min_size(bar.min + vec2(6.0, 6.0), Vec2::splat(CONTROL));
            page::place(ui, button, Layout::left_to_right(Align::Center), |ui| {
                icon_button(ui, Icon::ArrowLeft, "Back").clicked()
            })
        })
        .inner
    }

    fn controls(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, screen: Rect, opacity: f32) {
        const SIDE: f32 = 28.0;
        let lower = screen.with_min_y(screen.bottom() - 220.0);
        let dark = Color32::from_black_alpha(110).gamma_multiply(opacity);
        shade(ui.painter(), lower, 0, Shade::Down, dark);

        let width = (screen.width() - 2.0 * APART).min(WIDEST);
        let bottom = screen.bottom() - APART + 12.0 * (1.0 - opacity);
        let place = pos2(screen.center().x, bottom);
        let panel = Align2::CENTER_BOTTOM.anchor_size(place, vec2(width, PANEL));
        glass_at(ui, panel, HERO_RADIUS, opacity);
        // A click that just misses a button should not stop the film.
        ui.interact(panel, Id::unique("player panel"), Sense::click_and_drag());

        let bar = Rect::from_min_max(
            pos2(panel.left() + SIDE, panel.top() + 24.0),
            pos2(panel.right() - SIDE, panel.top() + 28.0),
        );
        self.seek_bar(ui, cx, bar, opacity);

        // The icons line up with the ends of the bar, so their buttons reach out.
        let line = Rect::from_min_size(
            pos2(bar.left() - 11.0, panel.top() + 44.0),
            vec2(bar.width() + 22.0, CONTROL),
        );
        page::place(ui, line, Layout::left_to_right(Align::Center), |ui| {
            ui.set_opacity(opacity);
            self.transport(ui, cx);
        });
        page::place_right(ui, line, |ui| {
            ui.set_opacity(opacity);
            self.choices(ui, cx);
        });
    }

    fn seek_bar(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, bar: Rect, opacity: f32) {
        let Some(player) = &mut self.player else {
            return;
        };
        let duration = player.state.duration;
        let hit = bar.expand2(vec2(0.0, 12.0));
        let response = ui
            .interact(hit, Id::unique("seek"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::PointingHand);
        response
            .widget_info(|| WidgetInfo::slider(true, player.state.position, "Position in seconds"));
        if duration <= 0.0 {
            return;
        }
        let at = |x: f32| f64::from(((x - bar.left()) / bar.width()).clamp(0.0, 1.0)) * duration;
        #[expect(clippy::cast_possible_truncation, reason = "a place on the screen")]
        let x_of =
            |seconds: f64| bar.left() + bar.width() * (seconds / duration).clamp(0.0, 1.0) as f32;
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        if response.dragged()
            && let Some(pointer) = pointer
        {
            self.drag = Some(at(pointer.x));
        }
        let mut sought = false;
        if response.drag_stopped()
            && let Some(seconds) = self.drag.take()
        {
            player.seek_to(seconds, true);
            sought = true;
        } else if response.clicked()
            && let Some(pointer) = pointer
        {
            player.seek_to(at(pointer.x), true);
            sought = true;
        }

        let grown = hover(ui, &response).max(f32::from(u8::from(self.drag.is_some())));
        let track = bar.expand2(vec2(0.0, grown));
        let position = self.drag.unwrap_or(player.state.position);
        let painter = ui.painter();
        painter.rect_filled(
            track,
            3,
            Color32::from_white_alpha(50).gamma_multiply(opacity),
        );
        let ahead = track.with_max_x(x_of(player.state.buffered.max(position)));
        painter.rect_filled(
            ahead,
            3,
            Color32::from_white_alpha(70).gamma_multiply(opacity),
        );
        let done = track.with_max_x(x_of(position));
        painter.rect_filled(done, 3, LAMP.gamma_multiply(opacity));
        if grown > 0.0 {
            painter.circle_filled(
                pos2(x_of(position), bar.center().y),
                7.0 * grown,
                TEXT.gamma_multiply(opacity),
            );
        }
        focus_ring(ui, &response, track, 3);
        if let Some(pointer) = response
            .hover_pos()
            .or(pointer.filter(|_| self.drag.is_some()))
        {
            let text = clock(at(pointer.x));
            let galley = layout(ui, text, Type::FIGURE, TEXT, 120.0, 1);
            let half = galley.size().x / 2.0 + 8.0;
            let x = pointer.x.clamp(bar.left() + half, bar.right() - half);
            let label = Align2::CENTER_BOTTOM
                .anchor_size(pos2(x, bar.top() - 32.0), galley.size() + vec2(16.0, 6.0));
            ui.painter().rect_filled(label, RADIUS, PANE);
            ui.painter()
                .galley(label.center() - galley.size() / 2.0, galley, TEXT);
        }
        if sought {
            self.note(cx);
        }
    }

    fn transport(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let Some(player) = &mut self.player else {
            return;
        };
        let is_paused = player.state.is_paused;
        let (icon, name) = if is_paused {
            (Icon::Play, "Play")
        } else {
            (Icon::Pause, "Pause")
        };
        let toggled = icon_button(ui, icon, name).clicked();
        if icon_button(ui, Icon::Back10, "Back 10 seconds").clicked() {
            player.seek_by(-10.0);
        }
        if icon_button(ui, Icon::Forward10, "Forward 10 seconds").clicked() {
            player.seek_by(10.0);
        }
        ui.add_space(8.0);

        let volume = if player.state.is_muted {
            0.0
        } else {
            player.state.volume
        };
        let icon = match volume {
            0.0 => Icon::VolumeOff,
            ..50.0 => Icon::VolumeLow,
            _ => Icon::Volume,
        };
        let mut changed = false;
        let name = if player.state.is_muted {
            "Sound on"
        } else {
            "Sound off"
        };
        if icon_button(ui, icon, name).clicked() {
            player.toggle_mute();
            changed = true;
        }
        let (rect, response) = ui.allocate_exact_size(vec2(88.0, CONTROL), Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::slider(true, volume, "Volume"));
        let bar = Rect::from_center_size(rect.center(), vec2(72.0, 4.0));
        if (response.dragged() || response.clicked())
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let fraction = ((pointer.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
            player.set_volume(f64::from(fraction) * 100.0);
            changed = true;
        }
        #[expect(clippy::cast_possible_truncation, reason = "at most 100")]
        let x = bar.left() + bar.width() * (volume / 100.0) as f32;
        ui.painter()
            .rect_filled(bar, 2, Color32::from_white_alpha(56));
        ui.painter().rect_filled(bar.with_max_x(x), 2, TEXT);
        ui.painter()
            .circle_filled(pos2(x, bar.center().y), 5.0, TEXT);
        focus_ring(ui, &response, bar.expand(4.0), SMALL_RADIUS);
        response.on_hover_cursor(CursorIcon::PointingHand);

        ui.add_space(12.0);
        let position = self.drag.unwrap_or(player.state.position);
        let time = format!("{} / {}", clock(position), clock(player.state.duration));
        let (rect, _) = ui.allocate_exact_size(vec2(160.0, 20.0), Sense::hover());
        write(ui, rect.min, time, Type::FIGURE, TEXT);
        if changed {
            remember_volume(cx, player);
        }
        if toggled {
            self.toggle_pause(cx);
        }
    }

    /// From the right: whole screen, subtitles, sound, next episode, and when it ends.
    fn choices(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let (icon, name) = if is_fullscreen(ui) {
            (Icon::Minimize, "Leave full screen")
        } else {
            (Icon::Maximize, "Full screen")
        };
        if icon_button(ui, icon, name).clicked() {
            toggle_fullscreen(ui);
        }
        let button = icon_button(ui, Icon::Subtitles, "Subtitles");
        self.panel = panel(&button, 440.0, ABOVE, |ui| {
            self.subtitle_menu(ui, cx);
            ui.min_rect().top()
        });
        let least = covered_by_controls(ui.ctx().viewport_rect().height());
        if self.panel.is_some() != (self.covered > least + 0.005) {
            ui.ctx().request_repaint();
        }

        let Some(player) = &self.player else { return };
        let tracks: Vec<Track> = player.audio().cloned().collect();
        if tracks.len() > 1 {
            let button = icon_button(ui, Icon::Audio, "Sound");
            panel(&button, 280.0, ABOVE, |ui| {
                for track in &tracks {
                    if option(ui, &track.label(), track.selected) {
                        player.choose_audio(track.id);
                        cx.store
                            .configure(|settings| settings.prefer_sound(&language_of(track)));
                    }
                }
            });
        }
        let left = player.state.duration - player.state.position;
        if self.next.is_some() && icon_button(ui, Icon::Next, "Next episode").clicked() {
            self.note(cx);
            self.advance(cx, ui.input(|input| input.time));
        }
        ui.add_space(12.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "minutes"
        )]
        let end = format!("Ends at {}", ends_at((left.max(0.0) / 60.0).round() as u32));
        let galley = layout(ui, end, Type::SMALL, SECONDARY, 160.0, 1);
        let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
        ui.painter().galley(rect.min, galley, SECONDARY);
    }

    /// Languages on the left, what there is in the chosen one on the right.
    fn subtitle_menu(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        const HEIGHT: f32 = 264.0;
        let Some(player) = &self.player else { return };
        let tracks: Vec<Track> = player.subtitles().cloned().collect();
        let current = tracks.iter().find(|track| track.selected);
        let languages = languages(&tracks, &self.subtitles, &self.wanted);
        let language = self
            .language
            .clone()
            .or_else(|| current.map(language_of))
            .or_else(|| languages.first().cloned())
            .unwrap_or_default();

        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
        let middle = area.left() + 168.0;
        let left = area.with_max_x(middle);
        page::place(ui, left, Layout::top_down(Align::Min), |ui| {
            ScrollArea::vertical()
                .id_salt("languages")
                .auto_shrink(false)
                .show(ui, |ui| {
                    if option(ui, "Off", current.is_none()) {
                        player.choose_subtitles(None);
                        self.has_subtitles = true;
                        cx.store
                            .configure(|settings| settings.prefer_subtitles(None));
                    }
                    let used = current.map(language_of);
                    for name in &languages {
                        let is_on = used.as_ref() == Some(name);
                        if branch(ui, name, is_on, *name == language) {
                            self.language = Some(name.clone());
                        }
                    }
                });
        });
        ui.painter().vline(
            middle + 4.0,
            area.y_range(),
            egui::Stroke::new(1.0, HAIRLINE),
        );
        let right = area.with_min_x(middle + 8.0);
        page::place(ui, right, Layout::top_down(Align::Min), |ui| {
            ScrollArea::vertical()
                .id_salt("variants")
                .auto_shrink(false)
                .show(ui, |ui| {
                    if languages.is_empty() {
                        ui.add_space(8.0);
                        let text = if self.offers.iter().any(|(_, load)| load.is_waiting()) {
                            "Asking your add-ons"
                        } else {
                            "Neither the file nor your add-ons have subtitles"
                        };
                        let galley = layout(ui, text, Type::SMALL, SECONDARY, 220.0, 3);
                        let at = ui.cursor().min + vec2(10.0, 0.0);
                        ui.painter().galley(at, galley, SECONDARY);
                    }
                    let own = tracks
                        .iter()
                        .filter(|track| !track.external && language_of(track) == language);
                    for track in own {
                        let label = match &track.title {
                            Some(title) if *title != language => format!("In the file, {title}"),
                            _ => "In the file".to_owned(),
                        };
                        if option(ui, &label, track.selected) {
                            player.choose_subtitles(Some(track.id));
                            self.has_subtitles = true;
                            cx.store
                                .configure(|settings| settings.prefer_subtitles(Some(&language)));
                        }
                    }
                    let offers: Vec<&Offer> = self
                        .subtitles
                        .iter()
                        .filter(|offer| offer.language == language)
                        .collect();
                    for (index, offer) in offers.iter().enumerate() {
                        let label = if offers.len() > 1 {
                            format!("{}. {}", index + 1, offer.source)
                        } else {
                            offer.source.clone()
                        };
                        let Subtitle { url, language, .. } = &offer.subtitle;
                        let track = tracks
                            .iter()
                            .find(|track| track.external_filename.as_ref() == Some(url));
                        let is_on = track.is_some_and(|track| track.selected);
                        if option(ui, &label, is_on) {
                            match track {
                                Some(track) => player.choose_subtitles(Some(track.id)),
                                None => player.add_subtitles(url, &offer.language, language),
                            }
                            self.has_subtitles = true;
                            cx.store
                                .configure(|settings| settings.prefer_subtitles(Some(language)));
                        }
                    }
                });
        });

        // Size and timing, for what is on the screen now.
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
        ui.painter().hline(
            line.x_range(),
            line.top() + 4.5,
            egui::Stroke::new(1.0, HAIRLINE),
        );
        let line = Rect::from_min_max(pos2(line.left() + 4.0, line.top() + 12.0), line.max);
        page::place(ui, line, Layout::left_to_right(Align::Center), |ui| {
            let mut scale = cx.store.settings.subtitle_scale;
            if segments(ui, "Size", &mut scale, &SCALES) {
                player.set_subtitle_scale(scale);
                cx.store
                    .configure(|settings| settings.subtitle_scale = scale);
            }
        });
        page::place_right(ui, line, |ui| {
            let delay = player.state.subtitle_delay;
            if icon_button(ui, Icon::Plus, "Show subtitles later").clicked() {
                player.set_subtitle_delay(delay + 0.1);
            }
            let text = if delay.abs() < 0.05 {
                "0.0 s".to_owned()
            } else {
                format!("{delay:+.1} s")
            };
            let (rect, _) = ui.allocate_exact_size(vec2(56.0, 20.0), Sense::hover());
            let galley = layout(ui, text, Type::FIGURE, TEXT, 56.0, 1);
            let at = rect.center() - galley.size() / 2.0;
            ui.painter().galley(at, galley, TEXT);
            if icon_button(ui, Icon::Minus, "Show subtitles sooner").clicked() {
                player.set_subtitle_delay(delay - 0.1);
            }
            ui.add_space(4.0);
            let label = layout(ui, "Timing", Type::SMALL, SECONDARY, 80.0, 1);
            let (rect, _) = ui.allocate_exact_size(label.size(), Sense::hover());
            ui.painter().galley(rect.min, label, SECONDARY);
        });
    }

    /// Says why the picture stands still, when the user did not stop it.
    fn waiting(&mut self, ui: &Ui, screen: Rect) {
        const GRACE: f64 = 0.6;
        let Some(player) = &self.player else { return };
        let now = ui.input(|input| input.time);
        if player.state.is_waiting && !player.state.is_paused {
            self.stalled.get_or_insert(now);
            ui.ctx().request_repaint_after_secs(0.25);
        } else {
            self.stalled = None;
        }
        // Changing the sound also stops the picture for a moment, which needs no words.
        let is_waiting = self.stalled.is_some_and(|since| now - since > GRACE);
        let shown = ui.ctx().animate_bool_with_time_and_easing(
            Id::unique("waiting"),
            is_waiting,
            QUICK,
            ease,
        );
        if shown <= 0.0 {
            return;
        }
        let text = format!("Waiting for more, {:.0}%", player.state.filled);
        let text = layout(ui, text, Type::BODY, TEXT, 320.0, 1);
        let speed = self.torrent.as_ref().map(|(_, stats)| transfer(stats));
        let speed = layout(
            ui,
            speed.unwrap_or_default(),
            Type::BODY,
            SECONDARY,
            320.0,
            1,
        );
        let gap = if speed.size().x > 0.0 { 12.0 } else { 0.0 };
        let width = text.size().x + gap + speed.size().x;
        let rect = Rect::from_center_size(screen.center(), vec2(width + 32.0, 40.0));
        let mut at = pos2(rect.left() + 16.0, rect.center().y - text.size().y / 2.0);
        glass_at(ui, rect, PILL, shown);
        let painter = ui.painter();
        for (galley, color) in [(text, TEXT), (speed, SECONDARY)] {
            let width = galley.size().x;
            painter.galley_with_override_text_color(at, galley, color.gamma_multiply(shown));
            at.x += width + gap;
        }
    }

    /// Announces the next episode, with the mark a projectionist waits for.
    fn announce(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, screen: Rect) {
        let (Some(next), Some(player)) = (&self.next, &self.player) else {
            return;
        };
        let state = &player.state;
        let left = state.duration - state.position;
        let is_due = cx.store.settings.next_episode
            && !self.is_next_declined
            && state.duration > 4.0 * CUE
            && left < CUE;
        let shown =
            ui.ctx()
                .animate_bool_with_time_and_easing(Id::unique("next"), is_due, ENTER, ease);
        if shown <= 0.0 {
            return;
        }
        // Up here it stays clear of subtitles and controls.
        let line = screen.top() + BAR_TOP + BAR / 2.0;
        cue_mark(ui, pos2(screen.right() - APART - 7.0, line), shown);
        let size = vec2(440.0, 136.0);
        let top = screen.top() + BAR_TOP + BAR + 16.0 - 8.0 * (1.0 - shown);
        let card = Align2::RIGHT_TOP.anchor_size(pos2(screen.right() - APART, top), size);
        ui.interact(card, Id::unique("next card"), Sense::click());
        glass_at(ui, card, 20, shown);
        let still = Rect::from_min_size(card.min + vec2(12.0, 12.0), vec2(200.0, 112.0));
        let picture_url = next
            .thumbnail
            .as_deref()
            .or(self.request.title.background.as_deref());
        let image = picture_url.map_or(Shown::Missing, |url| {
            cx.images.get(ui.ctx(), url, still.size(), Fit::Cover)
        });
        let (mut now, mut never) = (false, false);
        page::place(ui, card, Layout::top_down(Align::Min), |ui| {
            ui.set_opacity(shown);
            picture(ui, still, 8, image);
            let at = still.right_top() + vec2(16.0, 0.0);
            let width = card.right() - 16.0 - at.x;
            let code = next.code().unwrap_or_else(|| "Next".to_owned());
            write(ui, at, code, Type::SMALL, SECONDARY);
            let name = next.name.clone().unwrap_or_default();
            let name = layout(ui, name, Type::STRONG, TEXT, width, 1);
            ui.painter().galley(at + vec2(0.0, 20.0), name, TEXT);
            let when = format!("Starts in {:.0} s", left.max(0.0).ceil());
            write(ui, at + vec2(0.0, 40.0), when, Type::SMALL, SECONDARY);
            let corner = pos2(at.x, still.bottom() - CONTROL);
            let buttons = Rect::from_min_max(corner, card.max - vec2(12.0, 12.0));
            page::place(ui, buttons, Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                now = ui.add(Button::primary("Play now")).clicked();
                never = ui.add(Button::quiet("Not now")).clicked();
            });
        });
        if now {
            self.note(cx);
            self.advance(cx, ui.input(|input| input.time));
        } else if never {
            self.is_next_declined = true;
        }
    }

    /// Puts everything away. Call it while the window's OpenGL context is current.
    pub fn close(mut self, ui: &Ui, cx: &mut Cx<'_>) {
        if is_fullscreen(ui) && !self.was_fullscreen {
            toggle_fullscreen(ui);
        }
        self.leave(cx);
    }

    /// The part of closing that also has to happen when the window goes away.
    pub fn leave(&mut self, cx: &mut Cx<'_>) -> Option<String> {
        if matches!(self.phase, Phase::Here) {
            self.note(cx);
        }
        if let Some(player) = self.player.take() {
            player.close();
        }
        self.awake = None;
        cx.work.engine.want(None);
        let torrent = self.torrent.take().map(|(hash, _)| hash);
        if let Some(hash) = torrent.clone() {
            close_torrent(cx, hash);
        }
        torrent
    }
}

#[cfg(target_os = "windows")]
const MISSING: &str = "The file libmpv-2.dll is missing next to sonion. Run the setup once more, or install VLC. Then play this again.";
#[cfg(target_os = "macos")]
const MISSING: &str = "Install mpv with Homebrew, or VLC. Then play this again.";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const MISSING: &str = "Install the library of mpv (the package is called libmpv2 or mpv-libs), or VLC. Then play this again.";

/// The part of the picture that the controls lie on.
fn covered_by_controls(height: f32) -> f32 {
    ((PANEL + APART + 12.0) / height.max(1.0)).clamp(0.0, 0.5)
}

/// Glass over the film.
fn glass_at(ui: &Ui, rect: Rect, radius: u8, opacity: f32) {
    let mut painter = ui.painter().clone();
    painter.set_opacity(opacity);
    glass::paint(&painter, &[Pane::new(rect, f32::from(radius))], Look::SHEET);
}

/// The episode after the one in the request.
fn following(request: &Request) -> Option<Part> {
    let meta = request.meta.as_ref()?;
    meta.after(&request.part.id).map(Part::from)
}

fn close_torrent(cx: &Cx<'_>, hash: String) {
    let engine = cx.work.engine.clone();
    let keep = u64::from(cx.store.settings.cache_gigabytes) * 1_000_000_000;
    cx.work
        .spawner
        .detach(async move { engine.close(&hash, keep).await });
}

fn remember_volume(cx: &mut Cx<'_>, player: &Player) {
    let (volume, muted) = (player.state.volume, player.state.is_muted);
    cx.store.configure(|settings| {
        settings.volume = volume.round();
        settings.muted = muted;
    });
}

fn is_fullscreen(ui: &Ui) -> bool {
    ui.input(|input| input.viewport().fullscreen.unwrap_or(false))
}

fn toggle_fullscreen(ui: &Ui) {
    let command = ViewportCommand::Fullscreen(!is_fullscreen(ui));
    ui.ctx().send_viewport_cmd(command);
}

/// Like `3.4 MB/s from 12 people`.
fn transfer(stats: &Stats) -> String {
    let people = match stats.peers {
        1 => "1 person".to_owned(),
        count => format!("{count} people"),
    };
    let speed = stats.speed / 1e6;
    if speed >= 0.95 {
        format!("{speed:.1} MB/s from {people}")
    } else {
        format!("{:.0} kB/s from {people}", stats.speed / 1e3)
    }
}

fn language_of(track: &Track) -> String {
    match (&track.lang, &track.title) {
        (Some(code), _) => language::name(code),
        // Files often name the language only in the title.
        (None, Some(title)) => {
            language::find(title).map_or_else(|| title.clone(), |language| language.name.to_owned())
        }
        (None, None) => language::name(""),
    }
}

fn offered(subtitles: Vec<Subtitle>, source: &str) -> Vec<Offer> {
    subtitles
        .into_iter()
        .map(|subtitle| Offer {
            language: language::name(&subtitle.language),
            source: source.to_owned(),
            subtitle,
        })
        .collect()
}

/// Every language there are subtitles in. The preferred one comes first, then English.
fn languages(tracks: &[Track], offers: &[Offer], preferred: &str) -> Vec<String> {
    let mut names: Vec<String> = tracks
        .iter()
        .map(language_of)
        .chain(offers.iter().map(|offer| offer.language.clone()))
        .collect();
    names.sort_unstable();
    names.dedup();
    let preferred = language::name(preferred);
    names.sort_by_key(|name| (*name != preferred, name != "English"));
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfers_read_well() {
        let stats = |speed, peers| Stats {
            peers,
            speed,
            complete: false,
        };
        assert_eq!(transfer(&stats(3_400_000.0, 12)), "3.4 MB/s from 12 people");
        assert_eq!(transfer(&stats(82_000.0, 1)), "82 kB/s from 1 person");
    }

    #[test]
    fn languages_come_in_a_useful_order() {
        let subtitle = |code: &str| Subtitle {
            language: code.into(),
            ..Subtitle::default()
        };
        let track = Track {
            title: Some("German".into()),
            ..Track::default()
        };
        let offers = offered(["ara", "eng", "cze", "eng"].map(subtitle).into(), "x");
        assert_eq!(
            languages(&[track], &offers, "cs"),
            ["Czech", "English", "Arabic", "German"]
        );
    }
}
