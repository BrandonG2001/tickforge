//! A local-first desktop to-do app: lists, My Day, important and planned tasks, steps, notes
//! and due dates, stored as a JSON file on your machine.
//!
//! The binary in `main.rs` only launches the window; everything else lives in this library so
//! it can be unit tested.

pub mod app;
pub mod import;
pub mod model;
pub mod notifier;
pub mod store;
pub mod theme;
pub mod tray;
pub mod watcher;
pub mod widgets;
