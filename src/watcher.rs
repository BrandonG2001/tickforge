//! Notices when a sync tool brings in another device's data file.
//!
//! The OS reports changes (inotify on Linux, ReadDirectoryChangesW on Windows), so nothing is
//! polled: an event just raises a flag and wakes the egui loop, which then merges the files
//! that changed.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::Context;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::store::is_data_file;

/// Watches the data folder for other devices' files. Watching stops when this is dropped.
#[derive(Debug)]
pub struct FileWatcher {
    /// Kept only so the OS watch stays alive.
    _watcher: RecommendedWatcher,
    /// Set by the watcher thread, cleared by [`Self::take_changed`]. An atomic flag is a
    /// lock-free bool that threads can share safely.
    changed: Arc<AtomicBool>,
}

impl FileWatcher {
    /// Start watching the folder that holds `own_file`.
    ///
    /// The folder is watched rather than single files, because saves (ours and most other
    /// programs') replace a file with a renamed copy, which ends a watch on the file itself.
    ///
    /// # Arguments
    ///
    /// * `own_file` - This device's data file; its folder is created if needed, and changes
    ///   to the file itself (our own saves) are ignored
    /// * `ctx` - egui context to wake when another device's file changes
    ///
    /// # Errors
    ///
    /// Returns an error if the folder cannot be created or the OS refuses the watch.
    pub fn new(own_file: &Path, ctx: &Context) -> notify::Result<Self> {
        let folder = own_file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        let own_name: Option<OsString> = own_file.file_name().map(ToOwned::to_owned);
        let changed = Arc::new(AtomicBool::new(false));
        let (flag, ctx) = (Arc::clone(&changed), ctx.clone());
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            // Errors (such as an overflowing event queue) carry no path; checking the files on
            // the next change covers them.
            let Ok(event) = event else {
                return;
            };
            let touches_peer = event.paths.iter().any(|path| {
                path.file_name()
                    .is_some_and(|name| Some(name) != own_name.as_deref() && is_data_file(name))
            });
            if touches_peer {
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

    /// Whether another device's file changed since the last call (clears the flag).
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
    fn reports_other_devices_files_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join("data");
        let own = folder.join("todo.0000000000000001.json");
        let watcher = FileWatcher::new(&own, &Context::default()).expect("watch starts");
        assert!(!watcher.take_changed());

        fs::write(folder.join("other.txt"), "x").expect("write other");
        fs::write(&own, "{}").expect("write own file");
        let others_reported = wait_for_change(&watcher);
        fs::write(folder.join("todo.0000000000000002.json"), "{}").expect("write peer");
        let peer_reported = wait_for_change(&watcher);

        assert!(
            !others_reported,
            "our own file and unrelated files are ignored"
        );
        assert!(peer_reported);
    }
}
