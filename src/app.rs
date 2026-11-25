//! Application state and the [`eframe::App`] implementation.
//!
//! The UI is "immediate mode": egui calls [`eframe::App::ui`] every frame and the code
//! simply redraws everything from the current state. To keep frames cheap, the filtered and
//! sorted task list and the sidebar counts are cached and only rebuilt when the data, view,
//! sort order, search text or date actually change.

mod details;
mod sidebar;
mod tasks;

use std::time::{Duration, Instant};

use eframe::egui::{self, Context, Key, Modifiers, Ui};
use jiff::civil::Date;
use jiff::{Timestamp, Zoned};

use crate::model::{ListId, SortOrder, TaskId, TodoData, View, ViewCounts, ViewTasks};
use crate::store::{Store, StoreError};
use crate::theme::ThemeChoice;

/// Wait this long after the first unsaved change before writing to disk, so bursts of edits
/// (such as typing) become one write.
const SAVE_DELAY: Duration = Duration::from_millis(750);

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

/// Text typed into the various "add" boxes but not yet submitted.
#[derive(Debug, Default)]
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
#[derive(Debug, Default)]
struct ViewCache {
    key: Option<ViewKey>,
    /// Search text the cache was built with (compared separately to avoid cloning per frame).
    query: String,
    tasks: ViewTasks,
}

/// Cached result of [`TodoData::count_views`].
#[derive(Debug, Default)]
struct CountsCache {
    key: Option<(u64, Date)>,
    counts: ViewCounts,
}

/// The running application.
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
    focus_new_task: bool,
    focus_search: bool,
    applied_theme: Option<ThemeChoice>,
    view_cache: ViewCache,
    counts_cache: CountsCache,
}

impl TodoApp {
    /// Create the app, loading saved data from `store`.
    ///
    /// Load failures never lose data: a corrupt file is renamed aside and a fresh list is
    /// started; if the file cannot even be read, saving is disabled for the session.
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
        Self {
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
            focus_new_task: false,
            focus_search: false,
            applied_theme: None,
            view_cache: ViewCache::default(),
            counts_cache: CountsCache::default(),
        }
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
        ctx.input_mut(|input| {
            if input.consume_key(Modifiers::COMMAND, Key::N) {
                self.focus_new_task = true;
            }
            if input.consume_key(Modifiers::COMMAND, Key::F) {
                self.focus_search = true;
            }
        });
    }

    /// Rebuild the cached view and counts only if something they depend on changed.
    fn refresh_caches(&mut self) {
        let key = ViewKey {
            revision: self.revision,
            today: self.today,
            view: self.view,
            sort: self.data.settings().sort,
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
                    "This task will be permanently deleted.",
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
            Confirm::DeleteTask(id) => self.data.remove_task(id).map(drop),
            Confirm::DeleteList(id) => {
                if self.view == View::List(id) {
                    self.view = View::List(self.data.inbox());
                }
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
    /// Runs every frame, even while the window is hidden: handles debounced saving.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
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
    match store.load() {
        Ok(data) => (data, true, None),
        Err(error @ StoreError::Parse { .. }) => match store.quarantine(Timestamp::now()) {
            Ok(backup) => (
                TodoData::default(),
                true,
                Some(format!(
                    "{error}. It was moved to {} and a new list was started.",
                    backup.display()
                )),
            ),
            Err(backup_error) => (
                TodoData::default(),
                false,
                Some(format!(
                    "{error}. {backup_error}. Changes will not be saved."
                )),
            ),
        },
        Err(error) => (
            TodoData::default(),
            false,
            Some(format!("{error}. Changes will not be saved this session.")),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn store_in(dir: &tempfile::TempDir) -> Store {
        Store::new(dir.path().join("todo.json"))
    }

    #[test]
    fn recover_from_missing_file() {
        let dir = tempfile::tempdir().expect("temp dir");

        let (data, saving, notice) = load_or_recover(&store_in(&dir));

        assert_eq!(data, TodoData::default());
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
    fn unreadable_path_disables_saving() {
        let dir = tempfile::tempdir().expect("temp dir");
        // A directory where the file should be cannot be read as a file.
        let store = Store::new(dir.path());

        let (_, saving, notice) = load_or_recover(&store);

        assert!(!saving);
        assert!(notice.is_some());
    }
}
