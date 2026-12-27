//! A small binding to libmpv, opened at run time.
//!
//! libmpv is loaded with `dlopen` instead of being linked, so sonion starts on
//! machines that do not have it and hands streams to an external player there.
//! Video is drawn with mpv's OpenGL render API straight into the app window, and
//! the interface is painted over it.

use std::{
    collections::VecDeque,
    ffi::{CStr, CString, c_char, c_double, c_int, c_void},
    path::PathBuf,
    ptr::{NonNull, null, null_mut},
    sync::{Arc, OnceLock},
};

use anyhow::{Context as _, Result, anyhow, bail};
use libloading::Library;
use raw_window_handle::RawDisplayHandle;

/// Looks up an OpenGL function in the context the window was created with.
pub type GlLoader = Arc<dyn Fn(&CStr) -> *const c_void + Send + Sync>;

/// Plain C declarations, taken from mpv's `client.h`, `render.h` and `render_gl.h`.
mod ffi {
    use super::{c_char, c_int, c_void};

    #[repr(C)]
    pub struct Handle {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct RenderContext {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct Event {
        pub id: c_int,
        pub error: c_int,
        pub userdata: u64,
        pub data: *mut c_void,
    }

    #[repr(C)]
    pub struct EventProperty {
        pub name: *const c_char,
        pub format: c_int,
        pub data: *mut c_void,
    }

    #[repr(C)]
    pub struct EventEndFile {
        pub reason: c_int,
        pub error: c_int,
    }

    #[repr(C)]
    pub struct EventLogMessage {
        pub prefix: *const c_char,
        pub level: *const c_char,
        pub text: *const c_char,
    }

    #[repr(C)]
    pub struct RenderParam {
        pub kind: c_int,
        pub data: *mut c_void,
    }

    #[repr(C)]
    pub struct OpenGlInitParams {
        pub get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
        pub ctx: *mut c_void,
        /// Only read by mpv API 1.x, where it has to be null.
        pub extra_exts: *const c_char,
    }

    #[repr(C)]
    pub struct OpenGlFbo {
        pub fbo: c_int,
        pub width: c_int,
        pub height: c_int,
        pub internal_format: c_int,
    }

    pub const FORMAT_NONE: c_int = 0;
    pub const FORMAT_STRING: c_int = 1;
    pub const FORMAT_FLAG: c_int = 3;
    pub const FORMAT_DOUBLE: c_int = 5;

    pub const EVENT_NONE: c_int = 0;
    pub const EVENT_SHUTDOWN: c_int = 1;
    pub const EVENT_LOG_MESSAGE: c_int = 2;
    pub const EVENT_END_FILE: c_int = 7;
    pub const EVENT_FILE_LOADED: c_int = 8;
    pub const EVENT_PLAYBACK_RESTART: c_int = 21;
    pub const EVENT_PROPERTY_CHANGE: c_int = 22;

    pub const END_FILE_EOF: c_int = 0;
    pub const END_FILE_ERROR: c_int = 4;

    pub const RENDER_INVALID: c_int = 0;
    pub const RENDER_API_TYPE: c_int = 1;
    pub const RENDER_OPENGL_INIT_PARAMS: c_int = 2;
    pub const RENDER_OPENGL_FBO: c_int = 3;
    pub const RENDER_FLIP_Y: c_int = 4;
    pub const RENDER_X11_DISPLAY: c_int = 8;
    pub const RENDER_WL_DISPLAY: c_int = 9;
    pub const RENDER_BLOCK_FOR_TARGET_TIME: c_int = 12;
}

type Callback = unsafe extern "C" fn(*mut c_void);

macro_rules! api {
    ($($field:ident = $symbol:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// The libmpv functions sonion calls.
        struct Api {
            $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            /// Keeps the functions above mapped.
            _library: Library,
        }

        impl Api {
            /// # Safety
            /// `library` has to be a real libmpv, whose symbols have these signatures.
            unsafe fn from_library(library: Library) -> Result<Self> {
                $(
                    // SAFETY: signature copied from mpv's headers, see the function docs.
                    let $field = unsafe {
                        *library
                            .get::<unsafe extern "C" fn($($arg),*) $(-> $ret)?>($symbol.as_bytes())
                            .with_context(|| format!("libmpv has no {}", $symbol))?
                    };
                )*
                Ok(Self { $($field,)* _library: library })
            }
        }
    };
}

api! {
    client_api_version = "mpv_client_api_version": fn() -> u32;
    create = "mpv_create": fn() -> *mut ffi::Handle;
    initialize = "mpv_initialize": fn(*mut ffi::Handle) -> c_int;
    terminate_destroy = "mpv_terminate_destroy": fn(*mut ffi::Handle);
    error_string = "mpv_error_string": fn(c_int) -> *const c_char;
    set_option_string = "mpv_set_option_string": fn(*mut ffi::Handle, *const c_char, *const c_char) -> c_int;
    set_property_async = "mpv_set_property_async": fn(*mut ffi::Handle, u64, *const c_char, c_int, *mut c_void) -> c_int;
    command_async = "mpv_command_async": fn(*mut ffi::Handle, u64, *const *const c_char) -> c_int;
    observe_property = "mpv_observe_property": fn(*mut ffi::Handle, u64, *const c_char, c_int) -> c_int;
    request_log_messages = "mpv_request_log_messages": fn(*mut ffi::Handle, *const c_char) -> c_int;
    wait_event = "mpv_wait_event": fn(*mut ffi::Handle, c_double) -> *mut ffi::Event;
    set_wakeup_callback = "mpv_set_wakeup_callback": fn(*mut ffi::Handle, Option<Callback>, *mut c_void);
    render_create = "mpv_render_context_create": fn(*mut *mut ffi::RenderContext, *mut ffi::Handle, *mut ffi::RenderParam) -> c_int;
    render_set_update_callback = "mpv_render_context_set_update_callback": fn(*mut ffi::RenderContext, Option<Callback>, *mut c_void);
    render_update = "mpv_render_context_update": fn(*mut ffi::RenderContext) -> u64;
    render = "mpv_render_context_render": fn(*mut ffi::RenderContext, *mut ffi::RenderParam) -> c_int;
    render_free = "mpv_render_context_free": fn(*mut ffi::RenderContext);
}

impl Api {
    /// Opens libmpv once for the whole process.
    fn get() -> Result<&'static Self> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(|| Self::open().map_err(|err| format!("{err:#}")))
            .as_ref()
            .map_err(|err| anyhow!("{err}"))
    }

    fn open() -> Result<Self> {
        for candidate in library_candidates() {
            // SAFETY: loading a shared library runs its initialisers. These names only
            // ever belong to libmpv, which has none with side effects we care about.
            let library = match unsafe { Library::new(&candidate) } {
                Ok(library) => library,
                Err(err) => {
                    // Worth a word only if it is there.
                    if candidate.is_file() {
                        tracing::warn!("{} cannot be opened: {err}", candidate.display());
                    }
                    continue;
                }
            };
            // SAFETY: the library was found under one of libmpv's names.
            let api = unsafe { Self::from_library(library) }
                .with_context(|| format!("{} is not usable", candidate.display()))?;
            // SAFETY: takes no arguments and only returns a constant.
            let version = unsafe { (api.client_api_version)() };
            let major = version >> 16;
            if !(1..=2).contains(&major) {
                bail!("libmpv has API version {major}, sonion knows 1 and 2");
            }
            tracing::debug!(library = %candidate.display(), major, "opened libmpv");
            return Ok(api);
        }
        bail!("libmpv was not found")
    }

    fn check(&self, code: c_int, what: &str) -> Result<()> {
        if code >= 0 {
            return Ok(());
        }
        bail!("{what}: {}", self.describe(code))
    }

    fn describe(&self, code: c_int) -> String {
        // SAFETY: returns a static string for every code, known or not.
        let text = unsafe { CStr::from_ptr((self.error_string)(code)) };
        text.to_string_lossy().into_owned()
    }
}

/// Where libmpv may be, most specific first: an explicit path, next to the app, the system.
fn library_candidates() -> Vec<PathBuf> {
    let names: &[&str] = if cfg!(target_os = "windows") {
        &["libmpv-2.dll", "mpv-2.dll", "mpv-1.dll"]
    } else if cfg!(target_os = "macos") {
        &["libmpv.2.dylib", "libmpv.dylib", "libmpv.1.dylib"]
    } else {
        &["libmpv.so.2", "libmpv.so.1", "libmpv.so"]
    };

    let mut found = Vec::new();
    if let Some(path) = std::env::var_os("SONION_LIBMPV") {
        found.push(PathBuf::from(path));
    }
    if let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
    {
        found.extend(names.iter().map(|name| folder.join(name)));
        if cfg!(target_os = "macos") {
            found.extend(
                names
                    .iter()
                    .map(|name| folder.join("../Frameworks").join(name)),
            );
        }
    }
    found.extend(names.iter().map(PathBuf::from));
    if cfg!(target_os = "macos") {
        // Homebrew's folders are not on the default search path of a bundled app.
        for folder in ["/opt/homebrew/lib", "/usr/local/lib"] {
            found.extend(names.iter().map(|name| PathBuf::from(folder).join(name)));
        }
    }
    found
}

/// Whether playback inside the window is possible, and if not, why.
pub fn availability() -> Result<()> {
    Api::get().map(|_| ())
}

/// A value mpv reported for an observed property.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// The property has no value right now, for example the duration before a file loads.
    None,
    Flag(bool),
    Double(f64),
    Text(String),
}

/// How to receive an observed property.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Flag,
    Double,
    /// Structured properties such as `track-list` arrive as JSON this way.
    Text,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The file is open and its tracks are known.
    Loaded,
    /// Playback started, or resumed after a seek.
    Restarted,
    /// The file ended by itself.
    Ended,
    /// The file could not be opened or decoded.
    Failed(String),
    Property(String, Value),
    /// The player core is gone.
    Shutdown,
}

/// Runs on an mpv thread, so it may only poke the interface.
type Notify = Box<dyn Fn() + Send + Sync>;

/// Boxed twice: mpv gets a thin pointer to the outer box.
struct Shared {
    notify: Notify,
}

/// A running player core with its render context.
///
/// Create, draw and drop it on the thread that owns the OpenGL context.
pub struct Mpv {
    api: &'static Api,
    handle: NonNull<ffi::Handle>,
    render: Option<NonNull<ffi::RenderContext>>,
    // Both are borrowed by mpv until the handles above are gone.
    _loader: Box<GlLoader>,
    _shared: Box<Shared>,
    /// What mpv complained about lately.
    clues: VecDeque<String>,
    /// A file that failed with this code, before it is clear why.
    failure: Option<c_int>,
}

// SAFETY: libmpv's client API is thread-safe. The render context has to stay on the GL
// thread, which the paint callback and `Drop` both run on.
unsafe impl Send for Mpv {}

impl Mpv {
    /// Starts a player core and attaches it to the current OpenGL context.
    ///
    /// `options` are mpv options set before start-up. `notify` is called from mpv's
    /// threads whenever there is an event or a new frame to draw.
    pub fn new(
        options: &[(&str, &str)],
        loader: GlLoader,
        display: Option<RawDisplayHandle>,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let api = Api::get()?;
        // SAFETY: no preconditions. Returns null when out of memory or on a non-C locale.
        let handle = NonNull::new(unsafe { (api.create)() }).context("mpv did not start")?;

        let mut mpv = Self {
            api,
            handle,
            render: None,
            _loader: Box::new(loader),
            _shared: Box::new(Shared {
                notify: Box::new(notify),
            }),
            clues: VecDeque::new(),
            failure: None,
        };

        // The render API only works with this output, so it is not up for configuration.
        mpv.set_option("vo", "libmpv")?;
        for (name, value) in options {
            if let Err(err) = mpv.set_option(name, value) {
                // Options come and go between mpv versions. None of them is worth failing for.
                tracing::debug!("{err:#}");
            }
        }

        // SAFETY: the handle is valid and not yet initialised.
        let code = unsafe { (api.initialize)(handle.as_ptr()) };
        api.check(code, "mpv did not start")?;

        let shared: *const Shared = &raw const *mpv._shared;
        // SAFETY: `shared` lives as long as the handle, which is destroyed first in `Drop`.
        unsafe {
            (api.request_log_messages)(handle.as_ptr(), c"warn".as_ptr());
            (api.set_wakeup_callback)(handle.as_ptr(), Some(on_update), shared as *mut c_void);
        }

        mpv.attach(display)?;
        Ok(mpv)
    }

    fn attach(&mut self, display: Option<RawDisplayHandle>) -> Result<()> {
        let mut init = ffi::OpenGlInitParams {
            get_proc_address: load_gl,
            ctx: (&raw const *self._loader) as *mut c_void,
            extra_exts: null(),
        };
        let mut params = vec![
            ffi::RenderParam {
                kind: ffi::RENDER_API_TYPE,
                data: c"opengl".as_ptr() as *mut c_void,
            },
            ffi::RenderParam {
                kind: ffi::RENDER_OPENGL_INIT_PARAMS,
                data: (&raw mut init).cast(),
            },
        ];
        // Lets mpv share decoded frames with the GPU directly instead of copying them.
        match display {
            Some(RawDisplayHandle::Xlib(x11)) => {
                if let Some(display) = x11.display {
                    params.push(ffi::RenderParam {
                        kind: ffi::RENDER_X11_DISPLAY,
                        data: display.as_ptr(),
                    });
                }
            }
            Some(RawDisplayHandle::Wayland(wayland)) => params.push(ffi::RenderParam {
                kind: ffi::RENDER_WL_DISPLAY,
                data: wayland.display.as_ptr(),
            }),
            _ => {}
        }
        params.push(end_of_params());

        let mut render = null_mut();
        // SAFETY: `params` is terminated and everything it points to outlives this call.
        // The loader is kept in the struct because mpv may call it later as well.
        let code = unsafe {
            (self.api.render_create)(&raw mut render, self.handle.as_ptr(), params.as_mut_ptr())
        };
        self.api.check(code, "mpv cannot draw in this window")?;
        let render = NonNull::new(render).context("mpv cannot draw in this window")?;
        self.render = Some(render);

        let shared: *const Shared = &raw const *self._shared;
        // SAFETY: `shared` outlives the render context, which `Drop` frees first.
        unsafe {
            (self.api.render_set_update_callback)(
                render.as_ptr(),
                Some(on_update),
                shared as *mut c_void,
            );
        }
        Ok(())
    }

    fn set_option(&self, name: &str, value: &str) -> Result<()> {
        let c_name = CString::new(name)?;
        let c_value = CString::new(value)?;
        // SAFETY: valid handle, both strings are copied by mpv.
        let code = unsafe {
            (self.api.set_option_string)(self.handle.as_ptr(), c_name.as_ptr(), c_value.as_ptr())
        };
        self.api.check(code, name)
    }

    /// Sends a command without waiting for it, so a stalled stream never blocks the interface.
    pub fn command(&self, args: &[&str]) {
        let Ok(args) = args
            .iter()
            .map(|arg| CString::new(*arg))
            .collect::<Result<Vec<_>, _>>()
        else {
            tracing::warn!("a player command contained a NUL byte");
            return;
        };
        let mut pointers: Vec<*const c_char> = args.iter().map(|arg| arg.as_ptr()).collect();
        pointers.push(null());
        // SAFETY: null-terminated array of valid strings, copied before the call returns.
        let code = unsafe { (self.api.command_async)(self.handle.as_ptr(), 0, pointers.as_ptr()) };
        if code < 0 {
            tracing::warn!("player command failed: {}", self.api.describe(code));
        }
    }

    /// Sets a property without waiting for it.
    pub fn set(&self, name: &str, value: &str) {
        let (Ok(name), Ok(value)) = (CString::new(name), CString::new(value)) else {
            return;
        };
        let mut pointer = value.as_ptr();
        // SAFETY: for the string format mpv expects a `char **` and copies what it points to.
        let code = unsafe {
            (self.api.set_property_async)(
                self.handle.as_ptr(),
                0,
                name.as_ptr(),
                ffi::FORMAT_STRING,
                (&raw mut pointer).cast(),
            )
        };
        if code < 0 {
            tracing::warn!("player property failed: {}", self.api.describe(code));
        }
    }

    pub fn set_flag(&self, name: &str, value: bool) {
        self.set(name, if value { "yes" } else { "no" });
    }

    /// Asks for an [`Event::Property`] now and on every change.
    pub fn observe(&self, name: &str, kind: Kind) {
        let Ok(name) = CString::new(name) else { return };
        let format = match kind {
            Kind::Flag => ffi::FORMAT_FLAG,
            Kind::Double => ffi::FORMAT_DOUBLE,
            Kind::Text => ffi::FORMAT_STRING,
        };
        // SAFETY: valid handle and string.
        unsafe { (self.api.observe_property)(self.handle.as_ptr(), 0, name.as_ptr(), format) };
    }

    /// The next waiting event, if there is one. Never blocks.
    pub fn poll(&mut self) -> Option<Event> {
        loop {
            // SAFETY: the event stays valid until the next call, and is read before that.
            let event = unsafe { &*(self.api.wait_event)(self.handle.as_ptr(), 0.0) };
            match event.id {
                // Messages come after all other events, so only now they are complete.
                ffi::EVENT_NONE => {
                    let code = self.failure.take()?;
                    let clues = self.clues.drain(..).collect::<Vec<_>>().join("\n");
                    let reason =
                        explain(&clues).map_or_else(|| self.api.describe(code), str::to_owned);
                    return Some(Event::Failed(reason));
                }
                ffi::EVENT_SHUTDOWN => return Some(Event::Shutdown),
                ffi::EVENT_FILE_LOADED => {
                    self.clues.clear();
                    return Some(Event::Loaded);
                }
                ffi::EVENT_PLAYBACK_RESTART => return Some(Event::Restarted),
                ffi::EVENT_LOG_MESSAGE => {
                    // SAFETY: this event always carries this struct with valid strings.
                    let (prefix, level, text) = unsafe {
                        let message = &*event.data.cast::<ffi::EventLogMessage>();
                        (
                            text_from(message.prefix),
                            text_from(message.level),
                            text_from(message.text),
                        )
                    };
                    let text = text.trim();
                    tracing::debug!(target: "mpv", "{prefix} {level}: {text}");
                    self.clues.push_back(text.to_owned());
                    if self.clues.len() > 12 {
                        self.clues.pop_front();
                    }
                }
                ffi::EVENT_END_FILE => {
                    // SAFETY: this event always carries this struct.
                    let end = unsafe { &*event.data.cast::<ffi::EventEndFile>() };
                    match end.reason {
                        ffi::END_FILE_EOF => return Some(Event::Ended),
                        ffi::END_FILE_ERROR => self.failure = Some(end.error),
                        _ => {}
                    }
                }
                ffi::EVENT_PROPERTY_CHANGE => {
                    // SAFETY: this event always carries this struct, and `data` matches `format`.
                    let (name, value) = unsafe {
                        let property = &*event.data.cast::<ffi::EventProperty>();
                        (text_from(property.name), read_value(property))
                    };
                    return Some(Event::Property(name, value));
                }
                _ => {}
            }
        }
    }

    /// Draws the current frame into a framebuffer of the current OpenGL context.
    pub fn draw(&self, fbo: i32, width: i32, height: i32) {
        let Some(render) = self.render else { return };
        let mut target = ffi::OpenGlFbo {
            fbo,
            width,
            height,
            internal_format: 0,
        };
        // OpenGL's default framebuffer starts at the bottom left.
        let mut flip: c_int = 1;
        // The window already waits for the display, mpv must not wait on top of that.
        let mut block: c_int = 0;
        let mut params = [
            ffi::RenderParam {
                kind: ffi::RENDER_OPENGL_FBO,
                data: (&raw mut target).cast(),
            },
            ffi::RenderParam {
                kind: ffi::RENDER_FLIP_Y,
                data: (&raw mut flip).cast(),
            },
            ffi::RenderParam {
                kind: ffi::RENDER_BLOCK_FOR_TARGET_TIME,
                data: (&raw mut block).cast(),
            },
            end_of_params(),
        ];
        // SAFETY: called on the GL thread with a terminated parameter list.
        unsafe {
            (self.api.render_update)(render.as_ptr());
            (self.api.render)(render.as_ptr(), params.as_mut_ptr());
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: mpv requires exactly this order, on the GL thread. After these calls no
        // mpv thread uses the callbacks or the loader any more.
        unsafe {
            (self.api.set_wakeup_callback)(self.handle.as_ptr(), None, null_mut());
            if let Some(render) = self.render.take() {
                (self.api.render_set_update_callback)(render.as_ptr(), None, null_mut());
                (self.api.render_free)(render.as_ptr());
            }
            (self.api.terminate_destroy)(self.handle.as_ptr());
        }
    }
}

/// Puts the usual reasons for a failure into words.
fn explain(clues: &str) -> Option<&'static str> {
    const REASONS: [(&[&str], &str); 6] = [
        (&["error 404", "error 410"], "The file is no longer there"),
        (
            &["error 401", "error 403"],
            "The server refuses to hand out the file",
        ),
        (
            &["error 429"],
            "The server asks for a break, try again in a minute",
        ),
        (
            &["server returned 5", "error 5"],
            "The server has a problem of its own, try again later",
        ),
        (
            &[
                "connection refused",
                "timed out",
                "failed to resolve",
                "unreachable",
                "no route",
            ],
            "The server does not answer",
        ),
        (
            &["recognize file format", "invalid data"],
            "What the server sent is not a video",
        ),
    ];
    let clues = clues.to_lowercase();
    REASONS
        .iter()
        .find(|(signs, _)| signs.iter().any(|sign| clues.contains(sign)))
        .map(|(_, reason)| *reason)
}

fn end_of_params() -> ffi::RenderParam {
    ffi::RenderParam {
        kind: ffi::RENDER_INVALID,
        data: null_mut(),
    }
}

/// # Safety
/// `text` has to be null or a valid C string.
unsafe fn text_from(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: checked above, the rest is up to the caller.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

/// # Safety
/// `property.data` has to match `property.format`, as mpv guarantees for its events.
unsafe fn read_value(property: &ffi::EventProperty) -> Value {
    if property.data.is_null() {
        return Value::None;
    }
    // SAFETY: see the function docs.
    unsafe {
        match property.format {
            ffi::FORMAT_FLAG => Value::Flag(*property.data.cast::<c_int>() != 0),
            ffi::FORMAT_DOUBLE => Value::Double(*property.data.cast::<c_double>()),
            ffi::FORMAT_STRING => Value::Text(text_from(*property.data.cast::<*const c_char>())),
            ffi::FORMAT_NONE => Value::None,
            other => {
                tracing::debug!("unexpected property format {other}");
                Value::None
            }
        }
    }
}

unsafe extern "C" fn on_update(shared: *mut c_void) {
    // SAFETY: set up in `Mpv::new`, valid until mpv is destroyed.
    let shared = unsafe { &*shared.cast::<Shared>() };
    (shared.notify)();
}

unsafe extern "C" fn load_gl(loader: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `loader` is the box kept in `Mpv`, `name` is a C string from mpv.
    unsafe {
        let loader = &*loader.cast::<GlLoader>();
        loader(CStr::from_ptr(name)) as *mut c_void
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_explained() {
        let reason = |clues: &str| explain(clues);
        assert_eq!(
            reason("http: HTTP error 404 Not Found\nFailed to open http://a/b"),
            Some("The file is no longer there")
        );
        assert_eq!(
            reason("tcp: Connection to tcp://a:1 failed: Connection refused"),
            Some("The server does not answer")
        );
        assert_eq!(
            reason("Failed to recognize file format."),
            Some("What the server sent is not a video")
        );
        assert_eq!(reason("Something new"), None);
    }
}
