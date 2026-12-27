//! Plays a video inside the window.

pub mod external;
pub mod mpv;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context as _, Result};
use eframe::{
    egui::{self, Rect},
    egui_glow, glow,
};
use glow::HasContext as _;
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle};
use serde::Deserialize;

use crate::{language, store::Settings};
use mpv::{Event, GlLoader, Kind, Mpv, Value};

/// What the player needs from the window it draws in.
#[derive(Clone)]
pub struct Canvas {
    loader: Option<GlLoader>,
    display: Option<Display>,
}

/// A display handle is a pointer that stays valid as long as the window does.
#[derive(Clone, Copy)]
struct Display(RawDisplayHandle);

impl Canvas {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            loader: cc.get_proc_address.clone(),
            display: cc
                .display_handle()
                .ok()
                .map(|handle| Display(handle.as_raw())),
        }
    }
}

/// Playback as it is right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// In seconds.
    pub position: f64,
    pub duration: f64,
    pub is_paused: bool,
    /// Whether there is a picture yet.
    pub has_started: bool,
    /// Waiting for more of the file.
    pub is_waiting: bool,
    /// How much of what it waits for is there, in percent.
    pub filled: f64,
    /// Up to where the file has been read ahead.
    pub buffered: f64,
    pub volume: f64,
    pub is_muted: bool,
    pub tracks: Vec<Track>,
    pub has_ended: bool,
    pub problem: Option<String>,
    /// Seconds by which subtitles are shifted.
    pub subtitle_delay: f64,
}

/// A picture, sound or subtitle track.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct Track {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub lang: Option<String>,
    pub title: Option<String>,
    pub selected: bool,
    pub external: bool,
    pub external_filename: Option<String>,
    pub codec: Option<String>,
    pub demux_channel_count: Option<i64>,
    pub forced: bool,
}

impl Track {
    /// Like `English, Director's commentary, 5.1`.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        parts.extend(self.lang.as_deref().map(language::name));
        if let Some(title) = &self.title
            && !parts.iter().any(|part| part.eq_ignore_ascii_case(title))
        {
            parts.push(title.clone());
        }
        if parts.is_empty() {
            parts.push(format!("Track {}", self.id));
        }
        parts.extend(
            self.demux_channel_count
                .and_then(|channels| match channels {
                    6 => Some("5.1".to_owned()),
                    8 => Some("7.1".to_owned()),
                    _ => None,
                }),
        );
        parts.join(", ")
    }
}

/// What to play.
pub struct Video<'a> {
    pub url: &'a str,
    pub title: &'a str,
    /// Where to start, in seconds.
    pub start: f64,
    pub headers: &'a [(String, String)],
    /// Whether it comes from the disk of this computer, as torrents do.
    pub is_local: bool,
}

pub struct Player {
    /// Shared with the paint callback. Empty once the player has been closed.
    mpv: Arc<Mutex<Option<Mpv>>>,
    pub state: State,
}

impl Player {
    pub fn new(canvas: &Canvas, ctx: &egui::Context, settings: &Settings) -> Result<Self> {
        let loader = canvas
            .loader
            .clone()
            .context("the window does not draw with OpenGL")?;
        let languages = |code: &str| {
            language::find(code).map_or_else(|| code.to_owned(), language::Language::codes)
        };
        let audio = languages(&settings.audio_language);
        let subtitles = languages(&settings.subtitle_language);
        let volume = settings.volume.to_string();
        let scale = settings.subtitle_scale.to_string();
        let yes_or_no = |value: bool| if value { "yes" } else { "no" };
        let options = [
            // Only what this app asks for: no files, scripts or keys of the user's own mpv.
            ("config", "no"),
            ("load-scripts", "no"),
            // The scripts mpv brings along. Their names differ from version to version.
            ("load-stats-overlay", "no"),
            ("load-osd-console", "no"),
            ("load-console", "no"),
            ("load-auto-profiles", "no"),
            ("load-select", "no"),
            ("load-positioning", "no"),
            ("load-commands", "no"),
            ("load-context-menu", "no"),
            ("ytdl", "no"),
            ("osc", "no"),
            ("osd-level", "0"),
            ("terminal", "no"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("input-media-keys", "no"),
            ("audio-client-name", "sonion"),
            (
                "hwdec",
                if settings.hardware_decoding {
                    "auto-safe"
                } else {
                    "no"
                },
            ),
            // Filters that take 4 pixels, or the graphics card's own. mpv keeps the weights of
            // a filter in rows of 4 and leaves what is not used as it was in memory. With its
            // default of 6, that remainder can turn the whole picture black.
            ("scale", "catmull_rom"),
            ("cscale", "catmull_rom"),
            ("dscale", "bilinear"),
            // The window waits for the display, so mpv should not aim ahead of it as well.
            ("video-timing-offset", "0"),
            ("idle", "yes"),
            ("keep-open", "yes"),
            ("cache", "yes"),
            // After running dry, one longer pause is better than many short ones.
            ("cache-pause-wait", "4"),
            ("network-timeout", "60"),
            ("sub-auto", "no"),
            // Calmer than mpv's own look, and clear of the picture's edge.
            ("sub-font-size", "42"),
            ("sub-border-size", "2.2"),
            ("sub-margin-y", "30"),
            ("sub-scale", &scale),
            ("alang", &audio),
            ("slang", &subtitles),
            // Without a wish there are no subtitles, not even ones the file suggests.
            (
                "sid",
                if settings.subtitle_language.is_empty() {
                    "no"
                } else {
                    "auto"
                },
            ),
            ("volume", &volume),
            ("volume-max", "100"),
            ("mute", yes_or_no(settings.muted)),
        ];
        let wake = ctx.clone();
        let display = canvas.display.map(|Display(handle)| handle);
        let mpv = Mpv::new(&options, loader, display, move || wake.request_repaint())?;
        for name in [
            "time-pos",
            "duration",
            "cache-buffering-state",
            "demuxer-cache-time",
            "volume",
            "sub-delay",
        ] {
            mpv.observe(name, Kind::Double);
        }
        for name in ["pause", "paused-for-cache", "mute", "eof-reached"] {
            mpv.observe(name, Kind::Flag);
        }
        for name in ["track-list", "hwdec-current"] {
            mpv.observe(name, Kind::Text);
        }
        Ok(Self {
            mpv: Arc::new(Mutex::new(Some(mpv))),
            state: State {
                volume: settings.volume,
                is_muted: settings.muted,
                ..State::default()
            },
        })
    }

    fn lock(&self) -> MutexGuard<'_, Option<Mpv>> {
        self.mpv.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn command(&self, arguments: &[&str]) {
        if let Some(mpv) = self.lock().as_ref() {
            mpv.command(arguments);
        }
    }

    fn set(&self, name: &str, value: &str) {
        if let Some(mpv) = self.lock().as_ref() {
            mpv.set(name, value);
        }
    }

    pub fn open(&mut self, video: &Video<'_>) {
        self.state = State {
            volume: self.state.volume,
            is_muted: self.state.is_muted,
            ..State::default()
        };
        self.command(&["change-list", "http-header-fields", "clr", ""]);
        for (name, value) in video.headers {
            let header = format!("{name}: {value}");
            self.command(&["change-list", "http-header-fields", "append", &header]);
        }
        // How much of the film is kept in memory, ahead of what is shown and behind it. What is on
        // the disk need not be there twice.
        let (ahead, behind) = if video.is_local {
            ("40MiB", "12MiB")
        } else {
            ("128MiB", "32MiB")
        };
        self.set("demuxer-max-bytes", ahead);
        self.set("demuxer-max-back-bytes", behind);
        self.set("force-media-title", video.title);
        self.set("start", &format!("{:.1}", video.start.max(0.0)));
        self.set("pause", "no");
        self.set("sub-delay", "0");
        self.command(&["loadfile", video.url, "replace"]);
    }

    /// Stops the video, but stays ready for the next one.
    pub fn stop(&mut self) {
        self.state.has_started = false;
        self.state.has_ended = false;
        self.command(&["stop"]);
    }

    /// Takes in what mpv has to say. Call it on every frame.
    pub fn check(&mut self) {
        loop {
            let event = self.lock().as_mut().and_then(Mpv::poll);
            match event {
                Some(event) => self.state.apply(event),
                None => return,
            }
        }
    }

    pub fn toggle_pause(&mut self) {
        self.set("pause", if self.state.is_paused { "no" } else { "yes" });
    }

    /// Goes to a point in time. While the user still drags, close is good enough.
    pub fn seek_to(&mut self, seconds: f64, is_final: bool) {
        let how = if is_final {
            "absolute+exact"
        } else {
            "absolute+keyframes"
        };
        self.command(&["seek", &format!("{seconds:.2}"), how]);
        self.state.position = seconds;
        self.state.has_ended = false;
    }

    pub fn seek_by(&mut self, seconds: f64) {
        let end = (self.state.duration - 1.0).max(0.0);
        self.seek_to((self.state.position + seconds).clamp(0.0, end), true);
    }

    pub fn set_volume(&mut self, volume: f64) {
        let volume = volume.clamp(0.0, 100.0);
        self.state.volume = volume;
        self.set("volume", &format!("{volume:.0}"));
        if volume > 0.0 && self.state.is_muted {
            self.toggle_mute();
        }
    }

    pub fn toggle_mute(&mut self) {
        self.state.is_muted = !self.state.is_muted;
        self.set("mute", if self.state.is_muted { "yes" } else { "no" });
    }

    pub fn audio(&self) -> impl Iterator<Item = &Track> {
        self.state
            .tracks
            .iter()
            .filter(|track| track.kind == "audio")
    }

    pub fn subtitles(&self) -> impl Iterator<Item = &Track> {
        self.state.tracks.iter().filter(|track| track.kind == "sub")
    }

    pub fn choose_audio(&self, id: i64) {
        self.set("aid", &id.to_string());
    }

    pub fn choose_subtitles(&self, id: Option<i64>) {
        self.set(
            "sid",
            &id.map_or_else(|| "no".to_owned(), |id| id.to_string()),
        );
    }

    /// Loads subtitles from the web and shows them.
    pub fn add_subtitles(&self, url: &str, title: &str, language: &str) {
        self.command(&["sub-add", url, "select", title, language]);
    }

    pub fn set_subtitle_scale(&self, scale: f32) {
        self.set("sub-scale", &scale.to_string());
    }

    pub fn set_subtitle_delay(&self, seconds: f64) {
        self.set("sub-delay", &format!("{seconds:.1}"));
    }

    /// Moves subtitles up while something covers the lower part of the picture. `covered` is
    /// the share of its height, from 0 to 1.
    pub fn lift_subtitles(&self, covered: f32) {
        self.set("sub-pos", &format!("{:.0}", (1.0 - covered) * 100.0));
    }

    /// Draws the current picture with black bars around it.
    pub fn paint(&self, painter: &egui::Painter, rect: Rect) {
        let mpv = self.mpv.clone();
        let draw = move |info: egui::PaintCallbackInfo, painter: &egui_glow::Painter| {
            let gl = painter.gl();
            // SAFETY: changes plain state of the context on the thread that owns it. egui sets
            // everything it needs again afterwards.
            let target = unsafe {
                // mpv expects the defaults of OpenGL. With egui's blending left on, whatever
                // was in the memory of mpv's own buffers would shine through, or turn all black.
                gl.disable(glow::BLEND);
                gl.disable(glow::SCISSOR_TEST);
                gl.use_program(None);
                gl.bind_vertex_array(None);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING)
            };
            #[expect(clippy::cast_possible_wrap, reason = "sizes of a window")]
            let (width, height) = (info.screen_size_px[0] as i32, info.screen_size_px[1] as i32);
            if let Some(mpv) = mpv.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
                mpv.draw(target, width, height);
            }
        };
        painter.add(egui::PaintCallback {
            rect,
            callback: Arc::new(egui_glow::CallbackFn::new(draw)),
        });
    }

    /// Ends playback. Only call this where the window's OpenGL context is current, because
    /// mpv cleans up after itself there.
    pub fn close(self) {
        self.lock().take();
    }
}

impl State {
    fn apply(&mut self, event: Event) {
        match event {
            Event::Loaded => self.problem = None,
            Event::Restarted => self.has_started = true,
            Event::Ended => self.has_ended = true,
            Event::Failed(reason) => self.problem = Some(reason),
            Event::Shutdown => self.problem = Some("The player has stopped".to_owned()),
            Event::Property(name, value) => self.set(&name, value),
        }
    }

    fn set(&mut self, name: &str, value: Value) {
        match (name, value) {
            ("time-pos", Value::Double(seconds)) => self.position = seconds.max(0.0),
            ("duration", Value::Double(seconds)) => self.duration = seconds.max(0.0),
            ("cache-buffering-state", Value::Double(percent)) => self.filled = percent,
            ("demuxer-cache-time", Value::Double(seconds)) => self.buffered = seconds,
            ("demuxer-cache-time", Value::None) => self.buffered = 0.0,
            ("volume", Value::Double(volume)) => self.volume = volume,
            ("sub-delay", Value::Double(seconds)) => self.subtitle_delay = seconds,
            ("pause", Value::Flag(is_paused)) => self.is_paused = is_paused,
            ("paused-for-cache", Value::Flag(is_waiting)) => self.is_waiting = is_waiting,
            ("mute", Value::Flag(is_muted)) => self.is_muted = is_muted,
            ("eof-reached", Value::Flag(has_ended)) => self.has_ended = has_ended,
            ("track-list", Value::Text(json)) => match serde_json::from_str(&json) {
                Ok(tracks) => self.tracks = tracks,
                Err(err) => tracing::warn!("cannot read the tracks: {err}"),
            },
            // Only of interest when a film stutters.
            ("hwdec-current", Value::Text(way)) => match &*way {
                "no" => tracing::info!("the processor decodes the picture"),
                way => tracing::info!("the graphics card decodes the picture, by way of {way}"),
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_have_readable_names() {
        let mut state = State::default();
        let json = r#"[
            {"id":1,"type":"video","codec":"h264","selected":true},
            {"id":1,"type":"audio","lang":"eng","demux-channel-count":6,"selected":true},
            {"id":2,"type":"audio","lang":"cze","title":"Dabing"},
            {"id":1,"type":"sub","title":"English","lang":"en"},
            {"id":2,"type":"sub","external":true,"external-filename":"https://a.example/1.srt"}
        ]"#;
        state.apply(Event::Property(
            "track-list".into(),
            Value::Text(json.into()),
        ));
        let labels: Vec<String> = state.tracks.iter().map(Track::label).collect();
        assert_eq!(
            labels,
            [
                "Track 1",
                "English, 5.1",
                "Czech, Dabing",
                "English",
                "Track 2"
            ]
        );
    }

    #[test]
    fn follows_what_mpv_reports() {
        let mut state = State::default();
        for (name, value) in [
            ("duration", Value::Double(888.0)),
            ("time-pos", Value::Double(12.5)),
            ("paused-for-cache", Value::Flag(true)),
            ("cache-buffering-state", Value::Double(40.0)),
            ("unheard-of", Value::Flag(true)),
            ("track-list", Value::Text("nonsense".into())),
        ] {
            state.apply(Event::Property(name.into(), value));
        }
        assert!((state.duration - 888.0).abs() < 1e-9 && (state.position - 12.5).abs() < 1e-9);
        assert!(state.is_waiting && !state.has_started);
        state.apply(Event::Restarted);
        assert!(state.has_started);
        state.apply(Event::Failed("no such file".into()));
        assert_eq!(state.problem.as_deref(), Some("no such file"));
    }
}
