//! Desktop notifications for reminders.
//!
//! The app talks to a [`Notifier`] trait object rather than the OS directly, so tests can swap
//! in a fake that just records what would have been shown.

use std::fmt;
use std::thread;

use notify_rust::Notification;

/// Something that can show a reminder to the user.
///
/// `fmt::Debug` is a supertrait so the app, which derives `Debug`, can hold a
/// `Box<dyn Notifier>` (a Python "protocol" checked at compile time).
pub trait Notifier: fmt::Debug {
    /// Show a reminder for a task.
    ///
    /// # Arguments
    ///
    /// * `task_title` - Title of the task the reminder is for
    fn notify(&self, task_title: &str);
}

/// Shows reminders as operating-system notifications (D-Bus on Linux, toasts on Windows).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DesktopNotifier;

impl Notifier for DesktopNotifier {
    fn notify(&self, task_title: &str) {
        let mut notification = Notification::new();
        notification
            .appname("Tickforge")
            .summary("Reminder")
            .body(task_title);
        // Showing can block on D-Bus, so do it off the UI thread. A missing notification
        // service is not an error worth interrupting the user for: the app also shows the
        // reminder in its own banner.
        thread::spawn(move || notification.show().map(drop));
    }
}
