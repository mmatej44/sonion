//! Tells what went wrong, to people and to those who help them.
//!
//! A program for Windows has no terminal to complain to. There, what would go to the terminal goes
//! to `log.txt` next to the downloads, and a failure that ends the program shows up in a box.

use std::path::Path;

use eframe::glow::{self, HasContext as _};
use tracing_subscriber::{EnvFilter, fmt::writer::BoxMakeWriter};

/// Starts keeping track, in `folder` if there is no terminal.
pub fn start(folder: &Path) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("sonion=info,warn,librqbit=error"));
    let file = if cfg!(all(windows, not(debug_assertions))) {
        log(folder)
    } else {
        None
    };
    let writer = match file {
        Some(file) => BoxMakeWriter::new(file),
        None => BoxMakeWriter::new(std::io::stderr),
    };
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .init();
    system::watch();
}

/// Carries on with the last log, unless that has grown too long.
fn log(folder: &Path) -> Option<std::sync::Mutex<std::fs::File>> {
    const LONGEST: u64 = 1024 * 1024;
    std::fs::create_dir_all(folder).ok()?;
    let path = folder.join("log.txt");
    if std::fs::metadata(&path).is_ok_and(|file| file.len() > LONGEST) {
        // Another window may still write to it, then it can wait.
        let _ = std::fs::remove_file(&path);
    }
    let file = std::fs::File::options()
        .create(true)
        .append(true)
        .open(path);
    file.ok().map(std::sync::Mutex::new)
}

/// Notes who draws the window, which is where most trouble on other computers comes from.
pub fn graphics(cc: &eframe::CreationContext<'_>) {
    let Some(gl) = &cc.gl else { return };
    let ask = |what| {
        // SAFETY: the context of the window is current while the program is being created.
        unsafe { gl.get_parameter_string(what) }
    };
    let (driver, version) = (ask(glow::RENDERER), ask(glow::VERSION));
    tracing::info!(
        "sonion {}, drawn by {driver}, OpenGL {version}",
        env!("CARGO_PKG_VERSION")
    );
}

/// The program could not start. In a terminal, it is enough that it says so when it ends.
pub fn failure(err: &anyhow::Error) {
    if cfg!(windows) {
        tracing::error!("{err:#}");
        system::show(&explain(&format!("{err:#}")));
    }
}

/// Puts what to do about it first, if there is something.
fn explain(problem: &str) -> String {
    let problem = problem.trim_end_matches(['.', ' ']);
    let is_about_drawing = ["glutin", "opengl", "wgl"]
        .iter()
        .any(|word| problem.to_lowercase().contains(word));
    if is_about_drawing {
        format!(
            "sonion draws with OpenGL and did not find a version that works. It comes with \
             the driver of the graphics card. Install the newest driver from Intel, AMD or \
             NVIDIA, then start sonion again.\n\nIn detail: {problem}."
        )
    } else {
        format!("sonion cannot start: {problem}.")
    }
}

#[cfg(windows)]
mod system {
    use std::{ffi::c_void, panic, ptr::null_mut, thread};

    const ICON_ERROR: u32 = 0x10;
    const SET_FOREGROUND: u32 = 0x1_0000;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
    }

    pub fn show(text: &str) {
        let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
        let (text, title) = (wide(text), wide("sonion"));
        // SAFETY: both strings end with a zero and outlive the call. There is no owner window.
        unsafe {
            MessageBoxW(
                null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                ICON_ERROR | SET_FOREGROUND,
            )
        };
    }

    /// Shows the panics that end the program. Those of other threads only fail one task.
    pub fn watch() {
        let usual = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            tracing::error!("{info}");
            usual(info);
            if thread::current().name() == Some("main") {
                let text =
                    format!("sonion has to close, because of a mistake in the program.\n\n{info}");
                // Not here, where the box would run the window's own events once more.
                let _ = thread::spawn(move || show(&text)).join();
            }
        }));
    }
}

#[cfg(not(windows))]
mod system {
    pub fn show(_text: &str) {}

    pub fn watch() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_to_do_about_missing_drivers() {
        let text = explain("the window could not be opened: egui_glow requires opengl 2.0+. ");
        assert!(text.starts_with("sonion draws with OpenGL"));
        assert!(text.ends_with(
            "In detail: the window could not be opened: egui_glow requires opengl 2.0+."
        ));
        assert_eq!(
            explain("cannot write to the settings: Access is denied. (os error 5)"),
            "sonion cannot start: cannot write to the settings: Access is denied. (os error 5)."
        );
    }
}
