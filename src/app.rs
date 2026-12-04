//! Application state and the [`eframe::App`] implementation.
//!
//! The UI is "immediate mode": egui calls [`eframe::App::ui`] every frame and the code
//! simply redraws everything from the current state. To keep frames cheap, the filtered and
//! sorted task list and the sidebar counts are cached and only rebuilt when the data, view,
//! sort order, search text or date actually change.

// Submodules live in `src/app/*.rs`. Each adds more `impl TodoApp` blocks, so one type's
// methods can be split across files (Python would need mixins for this).
mod details;
mod sidebar;
mod tasks;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context, Key, Modifiers, Ui, ViewportCommand};
use jiff::civil::{Date, DateTime};
use jiff::{Timestamp, Zoned};

use crate::import::{ImportContext, import_ms_todo};
use crate::model::{ListId, SortOrder, Task, TaskId, TodoData, View, ViewCounts, ViewTasks};
use crate::notifier::{DesktopNotifier, Notifier};
use crate::store::{self, FileStamp, Store, StoreError};
use crate::theme::ThemeChoice;
use crate::tray::{Tray, TrayCommand, TrayError};
use crate::watcher::FileWatcher;

/// Longest wait between reminder checks, so a clock change (sleep, time zone) is noticed.
const REMINDER_POLL: Duration = Duration::from_secs(60);

/// Wait this long after the first unsaved change before writing to disk, so bursts of edits
/// (such as typing) become one write.
const SAVE_DELAY: Duration = Duration::from_millis(750);

/// How long a deleted task can be brought back with "Undo" or Ctrl+Z.
const UNDO_WINDOW: Duration = Duration::from_secs(8);

/// Allowed zoom range.
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 3.0;

/// Side panel width limits, in points and as a share of the window width.
const SIDEBAR_MIN: f32 = 160.0;
const SIDEBAR_MAX_SHARE: f32 = 0.3;
const DETAILS_MIN: f32 = 240.0;
const DETAILS_MAX_SHARE: f32 = 0.4;

/// A destructive action waiting for the user to confirm it in a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confirm {
    DeleteTask(TaskId),
    DeleteList(ListId),
}

/// A just-deleted task that can still be restored.
#[derive(Debug, Clone, PartialEq)]
struct PendingUndo {
    task: Task,
    expires: Instant,
}

/// Text typed into the various "add" boxes but not yet submitted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Drafts {
    task: String,
    list: String,
    step: String,
}

/// Inputs that determine the contents of the cached view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ViewKey {
    revision: u64,
    today: Date,
    view: View,
    sort: SortOrder,
}

/// Cached result of [`TodoData::collect_view`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ViewCache {
    key: Option<ViewKey>,
    /// Search text the cache was built with (compared separately to avoid cloning per frame).
    query: String,
    tasks: ViewTasks,
}

/// Cached result of [`TodoData::count_views`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CountsCache {
    key: Option<(u64, Date)>,
    counts: ViewCounts,
}

/// The running application.
#[derive(Debug)]
pub struct TodoApp {
    data: TodoData,
    store: Store,
    /// `false` when loading failed in a way where saving could destroy the user's data.
    saving_enabled: bool,
    /// When the oldest unsaved change happened, if any.
    dirty_since: Option<Instant>,
    /// Bumped on every data change; invalidates the caches.
    revision: u64,
    /// Message shown in a banner at the top of the window.
    notice: Option<String>,
    today: Date,
    view: View,
    selected: Option<TaskId>,
    search: String,
    drafts: Drafts,
    renaming: Option<(ListId, String)>,
    confirm: Option<Confirm>,
    undo: Option<PendingUndo>,
    focus_new_task: bool,
    focus_search: bool,
    applied_theme: Option<ThemeChoice>,
    view_cache: ViewCache,
    counts_cache: CountsCache,
    /// Earliest waiting reminder, cached per data revision.
    next_reminder: Option<(u64, Option<DateTime>)>,
    notifier: Box<dyn Notifier>,
    /// `None` when the system has no tray; closing the window then quits.
    tray: Option<Tray>,
    /// Set by the tray's "Quit", so the next close request really closes.
    quitting: bool,
    /// Reports other devices' files changing; `None` if the OS refused.
    watcher: Option<FileWatcher>,
    /// The data as of the last save or merge, to find the edits made since (see
    /// [`TodoData::stamp_changes`]).
    baseline: TodoData,
    /// Each other device's file as it was when last merged, so unchanged files are skipped.
    peer_stamps: HashMap<PathBuf, FileStamp>,
}

impl TodoApp {
    /// Create the app, loading saved data from `store` and merging other devices' files.
    ///
    /// Load failures never lose data: a corrupt file is renamed aside and a fresh list is
    /// started (other devices' files then fill it back in); if the file cannot even be read,
    /// saving is disabled for the session.
    ///
    /// # Arguments
    ///
    /// * `ctx` - egui context, used to restore the saved zoom level
    /// * `store` - Where data is loaded from and saved to
    pub fn new(ctx: &Context, store: Store) -> Self {
        let (data, saving_enabled, notice) = load_or_recover(&store);
        ctx.set_zoom_factor(data.settings().zoom.clamp(MIN_ZOOM, MAX_ZOOM));
        let today = Zoned::now().date();
        let inbox = data.inbox();
        let watcher = FileWatcher::new(store.path(), ctx);
        let mut app = Self {
            baseline: data.clone(),
            data,
            store,
            saving_enabled,
            dirty_since: None,
            revision: 0,
            notice,
            today,
            view: View::List(inbox),
            selected: None,
            search: String::new(),
            drafts: Drafts::default(),
            renaming: None,
            confirm: None,
            undo: None,
            focus_new_task: false,
            focus_search: false,
            applied_theme: None,
            view_cache: ViewCache::default(),
            counts_cache: CountsCache::default(),
            next_reminder: None,
            notifier: Box::new(DesktopNotifier),
            tray: None,
            quitting: false,
            watcher: None,
            peer_stamps: HashMap::new(),
        };
        match watcher {
            Ok(watcher) => app.watcher = Some(watcher),
            Err(error) => app.add_notice(&format!(
                "Tasks synced in from other computers won't be picked up until a restart: \
                 {error}."
            )),
        }
        app.merge_peers();
        app
    }

    /// Merge in the other devices' files that changed since they were last read.
    ///
    /// Local edits are stamped first, so they compete with the other devices' edits field by
    /// field. If anything came in, the result is saved, which is how it reaches devices that
    /// have not seen it yet.
    fn merge_peers(&mut self) {
        if !self.saving_enabled {
            return;
        }
        let mut stamped = false;
        let mut changed = false;
        for path in self.store.peers() {
            let Some(stamp) = FileStamp::of(&path).filter(|stamp| {
                // `get` returns `Option<&FileStamp>`, so compare against a reference.
                self.peer_stamps.get(&path) != Some(stamp)
            }) else {
                continue;
            };
            match store::load_file(&path) {
                Ok(Some(peer)) => {
                    if !stamped {
                        self.data
                            .stamp_changes(&mut self.baseline, Timestamp::now());
                        stamped = true;
                    }
                    changed |= self.data.merge(&peer);
                    // The baseline equals the data here, so the same merge keeps them equal.
                    self.baseline.merge(&peer);
                }
                // Deleted since it was listed.
                Ok(None) => {}
                // Probably caught mid-write (or locked) by the sync tool: its final write
                // raises another change event, which tries again.
                Err(StoreError::Parse { .. } | StoreError::Read { .. }) => continue,
                Err(error) => self.add_notice(&format!(
                    "{error}. Tasks from that computer are left out until this one is updated."
                )),
            }
            self.peer_stamps.insert(path, stamp);
        }
        if !changed {
            return;
        }
        if let View::List(id) = self.view
            && self.data.list_index(id).is_none()
        {
            self.view = View::List(self.data.inbox());
        }
        self.selected = self
            .selected
            .filter(|&id| self.data.task_index(id).is_some());
        self.mark_changed();
    }

    /// Attach the tray icon, or explain in the banner why there is none.
    ///
    /// # Arguments
    ///
    /// * `tray` - The created tray, or why it could not be created
    pub fn with_tray(mut self, tray: Result<Tray, TrayError>) -> Self {
        match tray {
            Ok(tray) => self.tray = Some(tray),
            Err(error) => self.add_notice(&format!(
                "No tray icon ({error}), so closing the window quits and reminders stop."
            )),
        }
        self
    }

    /// Show `message` in the banner, after any message already there.
    fn add_notice(&mut self, message: &str) {
        self.notice = Some(match self.notice.take() {
            Some(existing) => format!("{existing} {message}"),
            None => message.to_owned(),
        });
    }

    /// Import a Microsoft To Do export and show what was added.
    ///
    /// # Arguments
    ///
    /// * `path` - The export file; its name becomes the list name for plain task pages
    fn import_file(&mut self, path: &Path) {
        // `to_string_lossy` borrows when the name is valid Unicode and copies only otherwise.
        let list_name = path
            .file_stem()
            .map_or(Cow::Borrowed("Imported"), |stem| stem.to_string_lossy());
        let now = Zoned::now();
        let context = ImportContext {
            fallback_list_name: &list_name,
            now: &now,
        };
        let result = fs::read(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                import_ms_todo(&mut self.data, &bytes, &context).map_err(|error| error.to_string())
            });
        let summary = match result {
            Ok(summary) => summary,
            Err(error) => {
                self.notice = Some(format!("Could not import {}: {error}", path.display()));
                return;
            }
        };
        let mut message = format!(
            "Imported {} tasks and {} new lists from Microsoft To Do.",
            summary.tasks, summary.lists
        );
        if summary.repeats_dropped > 0 {
            message.push_str(&format!(
                " {} repeat patterns have no Tickforge equivalent and were left off.",
                summary.repeats_dropped
            ));
        }
        self.notice = Some(message);
        if let Some(list) = summary.first_list {
            self.select_view(View::List(list));
        }
        self.mark_changed();
    }

    /// Act on "Open" / "Quit" from the tray.
    fn handle_tray_commands(&mut self, ctx: &Context) {
        while let Some(command) = self.tray.as_ref().and_then(Tray::try_command) {
            match command {
                TrayCommand::Show => {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                TrayCommand::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    /// Turn closing the window into hiding it, while a tray icon can bring it back.
    fn close_to_tray(&self, ctx: &Context) {
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        if close_requested
            && self.tray.is_some()
            && self.data.settings().close_to_tray
            && !self.quitting
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    /// Show every reminder that is due, then sleep until the next one.
    fn fire_reminders(&mut self, ctx: &Context) {
        let next = match self.next_reminder {
            Some((revision, next)) if revision == self.revision => next,
            _ => {
                let next = self.data.next_reminder();
                self.next_reminder = Some((self.revision, next));
                next
            }
        };
        let Some(next) = next else {
            return;
        };
        let now = Zoned::now().datetime();
        if next > now {
            let wait = now.duration_until(next).unsigned_abs();
            ctx.request_repaint_after(wait.min(REMINDER_POLL));
            return;
        }

        let due = self.data.take_due_reminders(now);
        let titles: Vec<&str> = due
            .iter()
            .map(|&index| self.data.tasks()[index].title.as_str())
            .collect();
        for title in &titles {
            self.notifier.notify(title);
        }
        let message = format!("Reminder: {}", titles.join(", "));
        self.add_notice(&message);
        self.mark_changed();
        ctx.request_repaint();
    }

    /// Record a change to tasks or lists: invalidates caches and schedules a save.
    fn mark_changed(&mut self) {
        self.revision += 1;
        self.mark_dirty();
    }

    /// Schedule a save without invalidating caches (for settings-only changes).
    fn mark_dirty(&mut self) {
        // `get_or_insert_with` keeps the existing time if one is already set.
        self.dirty_since.get_or_insert_with(Instant::now);
    }

    fn save_now(&mut self) {
        self.dirty_since = None;
        if !self.saving_enabled {
            return;
        }
        self.data
            .stamp_changes(&mut self.baseline, Timestamp::now());
        if let Err(error) = self.store.save(&self.data) {
            self.notice = Some(format!("Could not save your tasks: {error}"));
        }
    }

    fn select_view(&mut self, view: View) {
        self.view = view;
        self.search.clear();
        self.selected = None;
    }

    fn select_task(&mut self, id: TaskId) {
        if self.selected != Some(id) {
            self.selected = Some(id);
            self.drafts.step.clear();
        }
    }

    /// Display name for a view.
    fn view_title(&self, view: View) -> &str {
        match view {
            View::MyDay => "My Day",
            View::Important => "Important",
            View::Planned => "Planned",
            View::All => "All",
            View::Completed => "Completed",
            View::List(id) => self.data.list_name(id).unwrap_or("Tasks"),
        }
    }

    fn is_searching(&self) -> bool {
        !self.search.trim().is_empty()
    }

    /// Apply Ctrl+scroll zoom and persist zoom changes from any source (including the built-in
    /// Ctrl+Plus / Ctrl+Minus shortcuts).
    fn sync_zoom(&mut self, ctx: &Context) {
        let delta = ctx.input(|input| input.zoom_delta());
        if delta != 1.0 {
            ctx.set_zoom_factor((ctx.zoom_factor() * delta).clamp(MIN_ZOOM, MAX_ZOOM));
        }
        let zoom = ctx.zoom_factor();
        if zoom != self.data.settings().zoom {
            self.data.settings_mut().zoom = zoom;
            self.mark_dirty();
        }
    }

    fn sync_theme(&mut self, ctx: &Context) {
        let theme = self.data.settings().theme;
        if self.applied_theme != Some(theme) {
            theme.apply(ctx);
            self.applied_theme = Some(theme);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        // A focused text box has its own Ctrl+Z, so leave the key to it.
        let undo_allowed = self.undo.is_some() && !ctx.egui_wants_keyboard_input();
        let mut undo_requested = false;
        ctx.input_mut(|input| {
            if input.consume_key(Modifiers::COMMAND, Key::N) {
                self.focus_new_task = true;
            }
            if input.consume_key(Modifiers::COMMAND, Key::F) {
                self.focus_search = true;
            }
            undo_requested = undo_allowed && input.consume_key(Modifiers::COMMAND, Key::Z);
        });
        if undo_requested {
            self.undo_delete();
        }
    }

    /// Complete or reopen a task; completing a repeating one adds its next occurrence.
    fn set_done(&mut self, id: TaskId, done: bool) {
        if let Err(error) = self
            .data
            .set_task_done(id, done, Timestamp::now(), self.today)
        {
            self.notice = Some(error.to_string());
        }
        self.mark_changed();
    }

    /// Put the pending deleted task back and select it.
    fn undo_delete(&mut self) {
        let Some(pending) = self.undo.take() else {
            return;
        };
        let id = pending.task.id();
        match self.data.restore_task(pending.task) {
            Ok(()) => {
                self.select_task(id);
                self.mark_changed();
            }
            Err(error) => self.notice = Some(format!("Could not undo: {error}")),
        }
    }

    /// Bottom bar offering to undo the last delete until [`UNDO_WINDOW`] runs out.
    fn undo_toast(&mut self, ui: &mut Ui) {
        let Some(pending) = &self.undo else {
            return;
        };
        let Some(remaining) = pending.expires.checked_duration_since(Instant::now()) else {
            self.undo = None;
            return;
        };
        // Wake up when the window closes so the bar disappears without user input.
        ui.ctx().request_repaint_after(remaining);
        let mut clicked = false;
        egui::Panel::bottom("undo").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Deleted \"{}\"", pending.task.title));
                clicked = ui.button("Undo").on_hover_text("Ctrl+Z").clicked();
            });
        });
        if clicked {
            self.undo_delete();
        }
    }

    /// Rebuild the cached view and counts only if something they depend on changed.
    fn refresh_caches(&mut self) {
        let key = ViewKey {
            revision: self.revision,
            today: self.today,
            view: self.view,
            sort: self.data.sort_for(self.view),
        };
        let cache = &mut self.view_cache;
        if cache.key != Some(key) || cache.query != self.search {
            cache.key = Some(key);
            self.search.clone_into(&mut cache.query);
            let query_lower = self.search.trim().to_lowercase();
            self.data.collect_view(
                key.view,
                &query_lower,
                key.today,
                key.sort,
                &mut cache.tasks,
            );
        }

        let counts_key = Some((self.revision, self.today));
        if self.counts_cache.key != counts_key {
            self.counts_cache.key = counts_key;
            self.data
                .count_views(self.today, &mut self.counts_cache.counts);
        }
    }

    fn notice_banner(&mut self, ui: &mut Ui) {
        let Some(message) = &self.notice else {
            return;
        };
        let mut dismissed = false;
        egui::Panel::top("notice").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(ui.visuals().warn_fg_color, message);
                dismissed = ui.button("Dismiss").clicked();
            });
        });
        if dismissed {
            self.notice = None;
        }
    }

    /// Show the confirmation dialog, applying the action when confirmed. Runs after all panels
    /// so removing items never invalidates indices mid-frame.
    fn confirm_dialog(&mut self, ctx: &Context) {
        let Some(confirm) = self.confirm else {
            return;
        };
        let (title, detail) = match confirm {
            Confirm::DeleteTask(id) => {
                let name = self
                    .data
                    .task_index(id)
                    .map_or("", |index| self.data.tasks()[index].title.as_str());
                (
                    format!("Delete \"{name}\"?"),
                    "You can undo this for a few seconds afterwards.",
                )
            }
            Confirm::DeleteList(id) => (
                format!("Delete list \"{}\"?", self.data.list_name(id).unwrap_or("")),
                "The list and all of its tasks will be permanently deleted.",
            ),
        };

        let mut decision = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm_dialog")).show(ctx, |ui| {
            ui.heading(title);
            ui.label(detail);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Delete").clicked() {
                    decision = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    decision = Some(false);
                }
            });
        });
        if modal.should_close() {
            decision.get_or_insert(false);
        }

        match decision {
            Some(true) => self.apply_confirmed(confirm),
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn apply_confirmed(&mut self, confirm: Confirm) {
        self.confirm = None;
        let result = match confirm {
            Confirm::DeleteTask(id) => self.data.remove_task(id).map(|task| {
                // A newer delete replaces the older one: only the last delete is undoable.
                self.undo = Some(PendingUndo {
                    task,
                    expires: Instant::now() + UNDO_WINDOW,
                });
            }),
            Confirm::DeleteList(id) => {
                if self.view == View::List(id) {
                    self.view = View::List(self.data.inbox());
                }
                // The pending task's list is going away, so it can no longer be restored.
                self.undo = self
                    .undo
                    .take()
                    .filter(|pending| pending.task.list_id() != id);
                self.data.remove_list(id)
            }
        };
        if let Err(error) = result {
            self.notice = Some(error.to_string());
        }
        // Drop the selection if its task no longer exists.
        self.selected = self
            .selected
            .filter(|&id| self.data.task_index(id).is_some());
        self.mark_changed();
    }
}

impl eframe::App for TodoApp {
    /// Runs every frame, even while the window is hidden: tray commands, closing to the tray,
    /// reminders, and debounced saving.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.handle_tray_commands(ctx);
        self.close_to_tray(ctx);
        if self.watcher.as_ref().is_some_and(FileWatcher::take_changed) {
            self.merge_peers();
        }
        self.fire_reminders(ctx);
        let Some(since) = self.dirty_since else {
            return;
        };
        let closing = ctx.input(|input| input.viewport().close_requested());
        let elapsed = since.elapsed();
        if closing || elapsed >= SAVE_DELAY {
            self.save_now();
        } else {
            ctx.request_repaint_after(SAVE_DELAY - elapsed);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // `Context` is a cheap reference-counted handle, so cloning it is just a pointer copy.
        let ctx = ui.ctx().clone();
        self.today = Zoned::now().date();
        self.sync_zoom(&ctx);
        self.sync_theme(&ctx);
        self.handle_shortcuts(&ctx);
        self.refresh_caches();
        let revision_before = self.revision;

        self.notice_banner(ui);
        self.undo_toast(ui);
        // Cap side panels to a share of the window so the task list stays usable when zoomed.
        let width = ui.available_width();
        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(240.0)
            .size_range(SIDEBAR_MIN..=(width * SIDEBAR_MAX_SHARE).max(SIDEBAR_MIN))
            .show(ui, |ui| self.sidebar(ui));

        match self.selected.and_then(|id| self.data.task_index(id)) {
            Some(index) => {
                egui::Panel::right("details")
                    .resizable(true)
                    .default_size(330.0)
                    .size_range(DETAILS_MIN..=(width * DETAILS_MAX_SHARE).max(DETAILS_MIN))
                    .show(ui, |ui| self.details(ui, index));
            }
            None => self.selected = None,
        }

        egui::CentralPanel::default().show(ui, |ui| self.task_pane(ui));
        self.confirm_dialog(&ctx);

        // Edits made this frame are drawn from the cache on the next frame; ask for one now.
        if self.revision != revision_before {
            ctx.request_repaint();
        }
    }
}

/// Load data, turning failures into a safe starting state plus a message for the user.
///
/// # Returns
///
/// The data, whether saving is safe, and an optional notice to display.
fn load_or_recover(store: &Store) -> (TodoData, bool, Option<String>) {
    let (mut data, saving_enabled, notice) = match store.load() {
        Ok(data) => (data, true, None),
        Err(error) => {
            let (saving_enabled, notice) = match &error {
                StoreError::Parse { path, .. } => match store::set_aside(path, Timestamp::now()) {
                    Ok(backup) => (
                        true,
                        format!(
                            "{error}. It was moved to {} and a new list was started.",
                            backup.display()
                        ),
                    ),
                    Err(backup_error) => (
                        false,
                        format!("{error}. {backup_error}. Changes will not be saved."),
                    ),
                },
                _ => (
                    false,
                    format!("{error}. Changes will not be saved this session."),
                ),
            };
            (TodoData::default(), saving_enabled, Some(notice))
        }
    };
    data.set_device(store.device());
    (data, saving_enabled, notice)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use eframe::egui::{Event, MouseWheelUnit, Theme, vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::model::{DeviceId, Recurrence, Reminder};

    const ADD_TASK_HINT: &str = "+ Add a task (Ctrl+N)";

    fn store_in(dir: &tempfile::TempDir) -> Store {
        Store::new(dir.path(), DeviceId::new(1))
    }

    /// Run the real app headlessly (no window or GPU), backed by a throwaway data file.
    fn app_harness(dir: &tempfile::TempDir) -> Harness<'static, TodoApp> {
        let store = store_in(dir);
        Harness::builder()
            .with_size(vec2(1100.0, 720.0))
            .build_eframe(|creation| TodoApp::new(&creation.egui_ctx, store))
    }

    /// Type `title` into the "Add a task" box and press Enter.
    fn add_task_via_ui(harness: &mut Harness<'_, TodoApp>, title: &str) {
        harness
            .get_by(|node| node.placeholder() == Some(ADD_TASK_HINT))
            .focus();
        harness.run();
        harness
            .get_by(|node| node.placeholder() == Some(ADD_TASK_HINT))
            .type_text(title);
        harness.key_press(Key::Enter);
        harness.run();
    }

    /// A task row's title text (not its checkbox, which shares the accessible name).
    fn task_label<'tree>(
        harness: &'tree Harness<'_, TodoApp>,
        // kittest's search closure must live as long as the returned node, and it holds `title`.
        title: &'tree str,
    ) -> egui_kittest::Node<'tree> {
        harness.get_by(|node| {
            // egui stores a plain label's text as its accessibility "value".
            node.role() == egui::Role::Label && node.value().as_deref() == Some(title)
        })
    }

    /// Click a task row to open its details.
    fn open_task(harness: &mut Harness<'_, TodoApp>, title: &str) {
        task_label(harness, title).click();
        harness.run();
    }

    /// Drag the row titled `from` with the mouse and drop it on the row titled `to`.
    fn drag_row(harness: &mut Harness<'_, TodoApp>, from: &str, to: &str) {
        let start = task_label(harness, from).rect().center();
        let end = task_label(harness, to).rect().center();
        harness.hover_at(start);
        harness.run();
        harness.drag_at(start);
        harness.run();
        // Move in steps, like a real mouse, so egui sees the drag start and then travel.
        for step in 1..=5 {
            harness.hover_at(start.lerp(end, step as f32 / 5.0));
            harness.run();
        }
        harness.drop_at(end);
        harness.run();
    }

    /// Titles of the open tasks, top to bottom, as currently shown.
    fn shown_titles(harness: &Harness<'_, TodoApp>) -> Vec<String> {
        let app = harness.state();
        app.view_cache
            .tasks
            .primary
            .iter()
            .map(|&index| app.data.tasks()[index].title.clone())
            .collect()
    }

    /// Fresh app with "first", "second", "third" added (shown newest first).
    fn app_with_three_tasks(dir: &tempfile::TempDir) -> Harness<'static, TodoApp> {
        let mut harness = app_harness(dir);
        harness.run();
        for title in ["first", "second", "third"] {
            add_task_via_ui(&mut harness, title);
        }
        harness
    }

    #[test]
    fn dragging_a_row_reorders_tasks_in_manual_order() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_with_three_tasks(&dir);
        assert_eq!(shown_titles(&harness), ["third", "second", "first"]);

        drag_row(&mut harness, "third", "first");

        assert_eq!(shown_titles(&harness), ["second", "first", "third"]);
    }

    /// Records reminders instead of showing them. `Arc<Mutex<..>>` lets the test keep a
    /// handle to the same list the app writes to.
    #[derive(Debug, Clone, Default)]
    struct RecordingNotifier(Arc<Mutex<Vec<String>>>);

    impl Notifier for RecordingNotifier {
        fn notify(&self, task_title: &str) {
            self.0
                .lock()
                .expect("not poisoned")
                .push(task_title.to_owned());
        }
    }

    #[test]
    fn due_reminder_is_shown_once_and_marked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        add_task_via_ui(&mut harness, "Call the bank");
        let shown = RecordingNotifier::default();
        let app = harness.state_mut();
        app.notifier = Box::new(shown.clone());
        let past = Zoned::now().datetime().yesterday().expect("valid date");
        app.data.tasks_mut()[0].reminder = Some(Reminder::new(past));
        app.mark_changed();

        harness.run();
        harness.run();

        assert_eq!(*shown.0.lock().expect("not poisoned"), ["Call the bank"]);
        let app = harness.state();
        assert!(app.data.tasks()[0].reminder.is_some_and(|r| r.notified));
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|text| text.contains("Call the bank"))
        );
    }

    #[test]
    fn future_reminder_is_not_shown_yet() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        add_task_via_ui(&mut harness, "Call the bank");
        let shown = RecordingNotifier::default();
        let app = harness.state_mut();
        app.notifier = Box::new(shown.clone());
        let later = Zoned::now().datetime().tomorrow().expect("valid date");
        app.data.tasks_mut()[0].reminder = Some(Reminder::new(later));
        app.mark_changed();

        harness.run();

        assert!(shown.0.lock().expect("not poisoned").is_empty());
        assert_eq!(
            harness.state().next_reminder,
            Some((harness.state().revision, Some(later)))
        );
    }

    #[test]
    fn importing_a_file_adds_tasks_and_shows_their_list() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        let path = dir.path().join("Groceries.json");
        fs::write(
            &path,
            r#"{"value": [{"title": "Eggs"}, {"title": "Flour"}]}"#,
        )
        .expect("write export");

        harness.state_mut().import_file(&path);
        harness.run();

        let app = harness.state();
        let View::List(list) = app.view else {
            panic!("an imported list should be shown, got {:?}", app.view);
        };
        assert_eq!(app.data.list_name(list), Some("Groceries"));
        assert_eq!(app.data.tasks().len(), 2);
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|text| text.contains("2 tasks"))
        );
    }

    #[test]
    fn importing_a_bad_file_explains_and_changes_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        let path = dir.path().join("notes.json");
        fs::write(&path, "not json").expect("write file");

        harness.state_mut().import_file(&path);

        let app = harness.state();
        assert!(app.data.tasks().is_empty());
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|text| text.starts_with("Could not import"))
        );
    }

    /// Save `titles` as tasks in the file of another device, `device`, in the app's folder.
    fn write_peer(dir: &tempfile::TempDir, device: u64, titles: &[&str]) {
        let mut data = TodoData::default();
        data.set_device(DeviceId::new(device));
        let mut baseline = data.clone();
        let inbox = data.inbox();
        for title in titles {
            data.add_task(inbox, title, Timestamp::now())
                .expect("inbox exists");
        }
        data.stamp_changes(&mut baseline, Timestamp::now());
        Store::new(dir.path(), DeviceId::new(device))
            .save(&data)
            .expect("save peer file");
    }

    /// An app whose merges are driven by hand: the real watcher would race the test.
    fn app_without_watcher(dir: &tempfile::TempDir) -> Harness<'static, TodoApp> {
        let mut harness = app_harness(dir);
        harness.state_mut().watcher = None;
        harness.run();
        harness
    }

    #[test]
    fn tasks_from_another_device_are_merged_in_and_saved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_without_watcher(&dir);
        write_peer(&dir, 2, &["From my phone"]);

        harness.state_mut().merge_peers();
        harness.run();

        assert_eq!(shown_titles(&harness), ["From my phone"]);
        let app = harness.state();
        assert!(
            app.dirty_since.is_some(),
            "merged tasks are saved for other devices"
        );
    }

    #[test]
    fn peer_files_present_at_start_are_merged() {
        let dir = tempfile::tempdir().expect("temp dir");
        write_peer(&dir, 2, &["Waiting already"]);

        let mut harness = app_harness(&dir);
        harness.run();

        assert_eq!(shown_titles(&harness), ["Waiting already"]);
    }

    #[test]
    fn unsaved_edit_and_another_devices_edit_both_survive() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_without_watcher(&dir);
        add_task_via_ui(&mut harness, "Typed here");
        assert!(harness.state().dirty_since.is_some());
        write_peer(&dir, 2, &["From my phone"]);

        harness.state_mut().merge_peers();
        harness.state_mut().save_now();

        let saved = harness.state().store.load().expect("ours saved");
        let mut titles: Vec<&str> = saved.tasks().iter().map(|t| t.title.as_str()).collect();
        titles.sort_unstable();
        assert_eq!(titles, ["From my phone", "Typed here"]);
    }

    #[test]
    fn unchanged_files_are_not_merged_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_without_watcher(&dir);
        write_peer(&dir, 2, &["Once"]);
        harness.state_mut().merge_peers();
        harness.state_mut().save_now();
        let before = harness.state().revision;

        harness.state_mut().merge_peers();

        assert_eq!(harness.state().revision, before);
        assert!(harness.state().dirty_since.is_none());
        assert!(harness.state().notice.is_none());
    }

    #[test]
    fn file_from_a_newer_release_is_reported_and_left_out() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_without_watcher(&dir);
        fs::write(
            dir.path().join("todo.00000000000000ff.json"),
            br#"{"format_version": 999}"#,
        )
        .expect("write peer");

        harness.state_mut().merge_peers();

        let app = harness.state();
        assert!(app.data.tasks().is_empty());
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|text| text.contains("left out until this one is updated"))
        );
    }

    #[test]
    fn tray_quit_lets_the_window_close() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        let (sender, tray) = Tray::fake();
        harness.state_mut().tray = Some(tray);
        harness.run();
        assert!(!harness.state().quitting);

        sender.send(TrayCommand::Quit).expect("app alive");
        harness.run();

        assert!(harness.state().quitting);
    }

    #[test]
    fn tray_failure_is_explained_in_the_banner() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store_in(&dir);
        let error = TrayError::Icon(
            tray_icon::Icon::from_rgba(Vec::new(), 1, 1).expect_err("empty image is invalid"),
        );

        let harness = Harness::builder()
            .build_eframe(|creation| TodoApp::new(&creation.egui_ctx, store).with_tray(Err(error)));

        let app = harness.state();
        assert!(app.tray.is_none());
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|text| text.contains("closing"))
        );
    }

    #[test]
    fn tray_setting_only_shows_with_a_tray() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        assert!(harness.query_by_label("Keep running in tray").is_none());

        harness.state_mut().tray = Some(Tray::fake().1);
        harness.run();
        harness.get_by_label("Keep running in tray").click();
        harness.run();

        assert!(!harness.state().data.settings().close_to_tray);
    }

    #[test]
    fn picking_a_repeat_sets_it_and_a_due_date() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        add_task_via_ui(&mut harness, "Water plants");
        open_task(&mut harness, "Water plants");

        harness.get_by_label("Repeat").click();
        harness.run();
        harness.get_by_label("Daily").click();
        harness.run();

        let app = harness.state();
        let task = &app.data.tasks()[0];
        assert_eq!(task.recurrence, Some(Recurrence::Daily));
        assert_eq!(task.due, Some(app.today));
    }

    #[test]
    fn completing_a_repeating_task_row_adds_the_next_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        add_task_via_ui(&mut harness, "Water plants");
        let today = harness.state().today;
        let task = &mut harness.state_mut().data.tasks_mut()[0];
        task.recurrence = Some(Recurrence::Daily);
        task.due = Some(today);
        harness.state_mut().mark_changed();
        harness.run();

        harness
            .get_by_role_and_label(egui::Role::CheckBox, "Water plants")
            .click();
        harness.run();

        let tasks = harness.state().data.tasks();
        assert_eq!(tasks.len(), 2);
        assert!(tasks[0].is_done());
        assert!(!tasks[1].is_done());
        assert_eq!(tasks[1].due, today.tomorrow().ok());
        assert_eq!(shown_titles(&harness), ["Water plants"]);
    }

    #[test]
    fn rows_do_not_drag_in_other_sort_orders() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_with_three_tasks(&dir);
        let inbox = View::List(harness.state().data.inbox());
        harness
            .state_mut()
            .data
            .set_sort(inbox, SortOrder::Created)
            .expect("inbox exists");
        harness.run();

        drag_row(&mut harness, "third", "first");

        assert_eq!(shown_titles(&harness), ["third", "second", "first"]);
    }

    /// Add a task, open it, and delete it through the confirmation dialog.
    fn add_and_delete_task(harness: &mut Harness<'_, TodoApp>, title: &str) -> TaskId {
        add_task_via_ui(harness, title);
        open_task(harness, title);
        let id = harness.state().data.tasks()[0].id();
        harness.get_by_label("Delete task").click();
        harness.run();
        harness.get_by_label("Delete").click();
        harness.run();
        assert!(harness.state().data.tasks().is_empty());
        id
    }

    #[test]
    fn undo_button_restores_deleted_task() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        let id = add_and_delete_task(&mut harness, "Old chore");

        harness.get_by_label("Undo").click();
        harness.run();

        let app = harness.state();
        assert_eq!(app.data.task_index(id), Some(0));
        assert_eq!(app.selected, Some(id));
        assert!(app.undo.is_none());
        assert!(harness.query_by_label("Undo").is_none());
    }

    #[test]
    fn ctrl_z_restores_deleted_task() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        let id = add_and_delete_task(&mut harness, "Old chore");

        harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        harness.run();

        assert_eq!(harness.state().data.task_index(id), Some(0));
    }

    #[test]
    fn undo_offer_expires() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        add_and_delete_task(&mut harness, "Old chore");
        assert!(harness.query_by_label("Undo").is_some());

        if let Some(pending) = harness.state_mut().undo.as_mut() {
            pending.expires = Instant::now();
        }
        harness.run();

        assert!(harness.state().undo.is_none());
        assert!(harness.query_by_label("Undo").is_none());
        assert!(harness.state().data.tasks().is_empty());
    }

    #[test]
    fn deleting_the_list_drops_the_undo_offer() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        let list = harness.state_mut().data.add_list("Errands");
        harness.state_mut().select_view(View::List(list));
        harness.state_mut().mark_changed();
        harness.run();
        add_and_delete_task(&mut harness, "Post office");

        harness
            .state_mut()
            .apply_confirmed(Confirm::DeleteList(list));
        harness.run();

        assert!(harness.state().undo.is_none());
    }

    #[test]
    fn starts_dark_with_inbox_selected() {
        let dir = tempfile::tempdir().expect("temp dir");

        let mut harness = app_harness(&dir);
        harness.run();

        assert_eq!(harness.ctx.theme(), Theme::Dark);
        let app = harness.state();
        assert_eq!(app.view, View::List(app.data.inbox()));
    }

    #[test]
    fn typing_a_task_and_pressing_enter_adds_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();

        add_task_via_ui(&mut harness, "Buy milk");

        let data = &harness.state().data;
        assert_eq!(data.tasks().len(), 1);
        assert_eq!(data.tasks()[0].title, "Buy milk");
        assert_eq!(data.tasks()[0].list_id(), data.inbox());
    }

    #[test]
    fn ctrl_n_focuses_the_add_task_box() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();

        harness.key_press_modifiers(Modifiers::COMMAND, Key::N);
        harness.run();

        assert!(
            harness
                .get_by(|node| node.placeholder() == Some(ADD_TASK_HINT))
                .is_focused()
        );
    }

    #[test]
    fn task_added_in_important_view_is_starred() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();

        harness.get_by_label("Important").click();
        harness.run();
        add_task_via_ui(&mut harness, "Call the bank");

        let app = harness.state();
        assert_eq!(app.view, View::Important);
        assert!(app.data.tasks()[0].important);
    }

    #[test]
    fn ctrl_scroll_zooms_and_is_remembered() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();

        harness.event_modifiers(
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0.0, 1.0),
                modifiers: Modifiers::COMMAND,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
            },
            Modifiers::COMMAND,
        );
        harness.run();

        let zoom = harness.ctx.zoom_factor();
        assert!(zoom > 1.0, "zoom should grow, got {zoom}");
        assert_eq!(harness.state().data.settings().zoom, zoom);
    }

    #[test]
    fn changing_theme_setting_restyles_the_ui() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();

        harness.state_mut().data.settings_mut().theme = ThemeChoice::Light;
        harness.run();

        assert_eq!(harness.ctx.theme(), Theme::Light);
    }

    #[test]
    fn deleting_a_task_asks_for_confirmation() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut harness = app_harness(&dir);
        harness.run();
        add_task_via_ui(&mut harness, "Old chore");

        open_task(&mut harness, "Old chore");
        assert!(
            !harness.state().data.tasks()[0].is_done(),
            "row click must not complete it"
        );
        harness
            .get_by(|node| node.placeholder() == Some("+ Add step"))
            .focus();
        harness.run();
        harness
            .get_by(|node| node.placeholder() == Some("+ Add step"))
            .type_text("First step");
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(harness.state().data.tasks()[0].steps.len(), 1);
        harness.get_by_label("Delete task").click();
        harness.run();
        assert_eq!(
            harness.state().data.tasks().len(),
            1,
            "not deleted before confirming"
        );
        harness.get_by_label("Delete").click();
        harness.run();

        let app = harness.state();
        assert!(app.data.tasks().is_empty());
        assert_eq!(app.selected, None);
    }

    #[test]
    fn recover_from_missing_file() {
        let dir = tempfile::tempdir().expect("temp dir");

        let (data, saving, notice) = load_or_recover(&store_in(&dir));

        let mut expected = TodoData::default();
        expected.set_device(DeviceId::new(1));
        assert_eq!(data, expected);
        assert!(saving);
        assert!(notice.is_none());
    }

    #[test]
    fn recover_from_corrupt_file_keeps_a_backup() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store_in(&dir);
        fs::write(store.path(), b"garbage").expect("write file");

        let (_, saving, notice) = load_or_recover(&store);

        assert!(saving);
        assert!(notice.is_some_and(|text| text.contains("moved to")));
        let backups = fs::read_dir(dir.path()).expect("list dir").count();
        assert_eq!(backups, 1);
        assert!(!store.path().exists());
    }

    #[test]
    fn newer_format_disables_saving_and_leaves_file_untouched() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store_in(&dir);
        let contents = br#"{"format_version": 999, "future": true}"#;
        fs::write(store.path(), contents).expect("write file");

        let (_, saving, notice) = load_or_recover(&store);

        assert!(!saving);
        assert!(notice.is_some_and(|text| text.contains("update Tickforge")));
        assert_eq!(fs::read(store.path()).expect("file still there"), contents);
    }

    #[test]
    fn unreadable_path_disables_saving() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::new(dir.path(), DeviceId::new(1));
        // A directory where the file should be cannot be read as a file.
        fs::create_dir(store.path()).expect("make a directory in its place");

        let (_, saving, notice) = load_or_recover(&store);

        assert!(!saving);
        assert!(notice.is_some());
    }
}
