//! Desktop entry point.

// Release builds on Windows are GUI apps: this attribute stops a console window from opening
// alongside the app. Debug builds keep the console for error output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Context as _, anyhow};
use eframe::egui::ViewportBuilder;
use tickforge::app::TodoApp;
use tickforge::store::Store;

fn main() -> anyhow::Result<()> {
    let store = Store::locate().context("could not find where to store tasks")?;
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Tickforge")
            .with_app_id("tickforge")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Tickforge",
        options,
        // The closure runs once the window exists and builds the app from the egui context.
        Box::new(|creation| Ok(Box::new(TodoApp::new(&creation.egui_ctx, store)))),
    )
    // eframe's error type is not thread-safe, so convert it into a message for `anyhow`.
    .map_err(|error| anyhow!("failed to start the window: {error}"))
}
