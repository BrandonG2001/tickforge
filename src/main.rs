//! Desktop entry point.

// Release builds on Windows are GUI apps: this attribute stops a console window from opening
// alongside the app. Debug builds keep the console for error output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Context as _, anyhow};
use eframe::egui::{IconData, ViewportBuilder};
use tickforge::app::TodoApp;
use tickforge::store::Store;
use tickforge::tray::Tray;

/// The window/taskbar icon, compiled into the binary.
///
/// `include_bytes!` reads the file at compile time and embeds it as a `&'static [u8]`, so the
/// executable needs no separate asset files at runtime.
const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn main() -> anyhow::Result<()> {
    let store = Store::locate().context("could not find where to store tasks")?;
    let icon = load_icon()?;
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Tickforge")
            .with_app_id("tickforge")
            .with_icon(icon.clone())
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Tickforge",
        options,
        // The closure runs once, on the main thread, after the window exists. The tray is made
        // here because Windows delivers its events through this thread's event loop.
        Box::new(move |creation| {
            let ctx = &creation.egui_ctx;
            let tray = Tray::new(ctx, &icon);
            Ok(Box::new(TodoApp::new(ctx, store).with_tray(tray)))
        }),
    )
    // eframe's error type is not thread-safe, so convert it into a message for `anyhow`.
    .map_err(|error| anyhow!("failed to start the window: {error}"))
}

/// Decode the embedded PNG into the RGBA pixels the window system expects.
///
/// # Errors
///
/// Returns an error if the embedded PNG is invalid.
fn load_icon() -> anyhow::Result<IconData> {
    eframe::icon_data::from_png_bytes(ICON_PNG).context("embedded app icon is not a valid PNG")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_decodes_to_square_rgba() {
        let icon = load_icon().expect("icon decodes");

        assert_eq!(icon.width, icon.height);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
    }
}
