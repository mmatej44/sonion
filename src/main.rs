//! Starts the window.

// No console next to the window on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{process::ExitCode, sync::Arc};

use anyhow::{Context as _, Result, anyhow};
use eframe::egui::ViewportBuilder;
use sonion::{
    links, memory, report,
    single::{self, Start},
    store::{Folders, Store},
    ui,
};

/// Takes the link of an add-on, the way a browser passes it on.
fn main() -> ExitCode {
    memory::give_back();
    let argument = std::env::args().nth(1);
    let done = match argument.as_deref() {
        Some("--version") => {
            println!("sonion {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        // The setup needs these two when it replaces or removes the program.
        Some(single::QUIT) => Folders::locate().and_then(|folders| single::quit(&folders.config)),
        Some("--forget-links") => links::turn(false),
        _ => open(argument).inspect_err(report::failure),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err:#}");
            ExitCode::FAILURE
        }
    }
}

fn open(link: Option<String>) -> Result<()> {
    let folders = Folders::locate()?;
    // Before anything else is written there.
    folders.move_in()?;
    report::start(&folders.cache);
    let Start::First(door) = single::start(&folders.config, link.as_deref())? else {
        return Ok(());
    };
    let store = Store::open(&folders.config);
    let viewport = ViewportBuilder::default()
        .with_title("sonion")
        .with_app_id("sonion")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([960.0, 600.0])
        .with_maximized(store.settings.is_maximized)
        .with_icon(Arc::new(
            ui::icons::window_icon().context("the icon is broken")?,
        ));
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..eframe::NativeOptions::default()
    };
    eframe::run_native(
        "sonion",
        options,
        Box::new(move |cc| {
            report::graphics(cc);
            Ok(Box::new(ui::App::new(cc, &folders, store, door, link)?))
        }),
    )
    .map_err(|err| anyhow!("the window could not be opened: {err}"))
}
