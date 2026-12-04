//! Notices when another program changes the data file, such as a sync tool updating
//! `todo.json` in portable mode.
//!
//! The OS reports changes (inotify on Linux, ReadDirectoryChangesW on Windows), so nothing is
//! polled: an event just raises a flag and wakes the egui loop, which then compares the file
//! with what it last loaded or saved.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::Context;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};

/// Watches one file. Watching stops when this is dropped.
#[derive(Debug)]
pub struct FileWatcher {
    /// Kept only so the OS watch stays alive.
    _watcher: RecommendedWatcher,
    /// Set by the watcher thread, cleared by [`Self::take_changed`]. An atomic flag is a
    /// lock-free bool that threads can share safely.
    changed: Arc<AtomicBool>,
}

impl FileWatcher {
    /// Start watching `path`.
    ///
    /// The folder is watched rather than the file, because saves (ours and most other
    /// programs') replace the file with a renamed copy, which ends a watch on the file itself.
    ///
    /// # Arguments
    ///
    /// * `path` - File to watch; its folder is created if needed
    /// * `ctx` - egui context to wake when the file changes
    ///
    /// # Errors
    ///
    /// Returns an error if the folder cannot be created or the OS refuses the watch.
    pub fn new(path: &Path, ctx: &Context) -> notify::Result<Self> {
        let folder = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        let file_name: Option<OsString> = path.file_name().map(ToOwned::to_owned);
        let changed = Arc::new(AtomicBool::new(false));
        let (flag, ctx) = (Arc::clone(&changed), ctx.clone());
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            // Errors (such as an overflowing event queue) carry no path; checking the file on
            // the next change covers them.
            let Ok(event) = event else {
                return;
            };
            let touches_file = event
                .paths
                .iter()
                .any(|changed_path| changed_path.file_name() == file_name.as_deref());
            if touches_file {
                flag.store(true, Ordering::Release);
                ctx.request_repaint();
            }
        })?;
        watcher.watch(folder, RecursiveMode::NonRecursive)?;
        Ok(Self {
            _watcher: watcher,
            changed,
        })
    }

    /// Whether the file changed since the last call (clears the flag).
    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    /// Wait up to two seconds for the watcher to report a change.
    fn wait_for_change(watcher: &FileWatcher) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if watcher.take_changed() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn reports_writes_to_the_file_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("data").join("todo.json");
        let watcher = FileWatcher::new(&path, &Context::default()).expect("watch starts");
        assert!(!watcher.take_changed());

        fs::write(dir.path().join("data").join("other.txt"), "x").expect("write other");
        let other_reported = wait_for_change(&watcher);
        fs::write(&path, "{}").expect("write data file");
        let data_reported = wait_for_change(&watcher);

        assert!(!other_reported, "other files in the folder are ignored");
        assert!(data_reported);
    }
}
