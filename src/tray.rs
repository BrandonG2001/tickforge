//! Tray icon with "Open Tickforge" and "Quit", so the app keeps running (and reminding) after
//! its window is closed.

use std::fmt;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{Context, IconData};
use thiserror::Error;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// Menu item ids.
const SHOW_ID: &str = "show";
const QUIT_ID: &str = "quit";

/// What the user asked for from the tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    /// Show and focus the window.
    Show,
    /// Exit the app for real.
    Quit,
}

/// Errors creating the tray icon.
#[derive(Debug, Error)]
pub enum TrayError {
    /// The window icon could not be converted for the tray.
    #[error("the tray icon image is invalid: {0}")]
    Icon(#[from] tray_icon::BadIcon),
    /// The tray menu could not be built.
    #[error("could not build the tray menu: {0}")]
    Menu(#[from] tray_icon::menu::Error),
    /// The system has no tray, or refused the icon.
    #[error("could not create the tray icon: {0}")]
    Tray(#[from] tray_icon::Error),
}

/// The tray icon and the commands it sends. The icon disappears when this is dropped.
pub struct Tray {
    /// Kept only so the icon stays alive; `None` for the fake used in tests.
    _icon: Option<TrayIcon>,
    commands: Receiver<TrayCommand>,
}

impl fmt::Debug for Tray {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `TrayIcon` has no `Debug`, so print only the type name.
        formatter.debug_struct("Tray").finish_non_exhaustive()
    }
}

impl Tray {
    /// Show the tray icon. Clicking it or picking "Open Tickforge" sends [`TrayCommand::Show`];
    /// "Quit" sends [`TrayCommand::Quit`]. Each command also wakes the egui loop, so it is
    /// handled even while the window is hidden.
    ///
    /// Call on the main thread (Windows delivers tray events through its event loop).
    ///
    /// # Arguments
    ///
    /// * `ctx` - egui context to wake when a command arrives
    /// * `icon` - Image for the tray, the same as the window icon
    ///
    /// # Errors
    ///
    /// Returns a [`TrayError`] if the icon, the menu or the tray itself cannot be created
    /// (for example, a Linux desktop without a status-notifier tray).
    pub fn new(ctx: &Context, icon: &IconData) -> Result<Self, TrayError> {
        let menu = Menu::new();
        menu.append(&MenuItem::with_id(SHOW_ID, "Open Tickforge", true, None))?;
        menu.append(&MenuItem::with_id(QUIT_ID, "Quit", true, None))?;

        let (sender, commands) = mpsc::channel();
        let (menu_sender, menu_ctx) = (sender.clone(), ctx.clone());
        // The menu library stores its handler behind an `Arc` (a shared, reference-counted
        // pointer). The handler it returns, the previous one, is not needed.
        let _previous = MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some(command) = command_for_menu_item(event.id.as_ref()) {
                send(&menu_sender, &menu_ctx, command);
            }
        })));
        let click_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                send(&sender, &click_ctx, TrayCommand::Show);
            }
        }));

        let image = tray_icon::Icon::from_rgba(icon.rgba.clone(), icon.width, icon.height)?;
        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Tickforge")
            .with_icon(image)
            .build()?;
        Ok(Self {
            _icon: Some(tray_icon),
            commands,
        })
    }

    /// The next command from the tray, without waiting.
    pub fn try_command(&self) -> Option<TrayCommand> {
        self.commands.try_recv().ok()
    }

    /// A tray with no icon, driven by the returned sender (for tests).
    #[cfg(test)]
    pub(crate) fn fake() -> (Sender<TrayCommand>, Self) {
        let (sender, commands) = mpsc::channel();
        let tray = Self {
            _icon: None,
            commands,
        };
        (sender, tray)
    }
}

/// Queue a command for the app and wake it up.
fn send(sender: &Sender<TrayCommand>, ctx: &Context, command: TrayCommand) {
    // Sending only fails once the app is gone, when there is nobody left to tell.
    if sender.send(command).is_ok() {
        ctx.request_repaint();
    }
}

/// The command for a tray menu item id, if it is one of ours.
fn command_for_menu_item(id: &str) -> Option<TrayCommand> {
    match id {
        SHOW_ID => Some(TrayCommand::Show),
        QUIT_ID => Some(TrayCommand::Quit),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_map_to_commands() {
        assert_eq!(command_for_menu_item(SHOW_ID), Some(TrayCommand::Show));
        assert_eq!(command_for_menu_item(QUIT_ID), Some(TrayCommand::Quit));
        assert_eq!(command_for_menu_item("other"), None);
    }

    #[test]
    fn fake_tray_delivers_commands_in_order() {
        let (sender, tray) = Tray::fake();

        sender.send(TrayCommand::Show).expect("tray alive");
        sender.send(TrayCommand::Quit).expect("tray alive");

        assert_eq!(tray.try_command(), Some(TrayCommand::Show));
        assert_eq!(tray.try_command(), Some(TrayCommand::Quit));
        assert_eq!(tray.try_command(), None);
    }
}
