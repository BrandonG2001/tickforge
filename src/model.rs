//! Core data model: task lists, tasks, steps, and the queries that build each view.
//!
//! Everything here is pure data and logic with no UI or file-system access, which keeps it
//! easy to unit test.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::num::NonZeroU16;

use jiff::civil::{Date, DateTime, Weekday};
use jiff::{Span, Timestamp};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::theme::ThemeChoice;

// A child module in `src/model/sync.rs`. Child modules can see their parent's private fields,
// which the merge needs, while code outside `model` still cannot.
mod sync;

pub use sync::{DeviceId, ParseDeviceIdError};
use sync::{ListStamps, TaskStamps, Tombstone};

/// Current on-disk format version, stored so future releases can migrate old files.
///
/// * 1 - first release
/// * 2 - manual task order (`Task::position`) and a sort order per list and smart view
/// * 3 - repeating tasks (`Task::recurrence`) and reminders (`Task::reminder`)
/// * 4 - device sync: ids unique across devices, a stamp per field, and deletion records
pub const FORMAT_VERSION: u32 = 4;

/// Name given to the built-in list that cannot be deleted.
const INBOX_NAME: &str = "Tasks";

/// Unique identifier of a [`Task`].
///
/// A "newtype" wrapper: a zero-cost struct around `u64` so the compiler refuses to mix up
/// task ids and list ids (Python's `NewType`, but enforced at compile time).
/// `#[serde(transparent)]` stores it in JSON as a plain number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaskId(u64);

/// Unique identifier of a [`TaskList`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ListId(u64);

/// Errors produced by operations on [`TodoData`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelError {
    /// The referenced list does not exist.
    #[error("list {0:?} does not exist")]
    ListNotFound(ListId),
    /// The referenced task does not exist.
    #[error("task {0:?} does not exist")]
    TaskNotFound(TaskId),
    /// A task with this id is already present (it was restored twice).
    #[error("task {0:?} already exists")]
    TaskExists(TaskId),
    /// The built-in "Tasks" list cannot be removed.
    #[error("the default list cannot be deleted")]
    InboxNotDeletable,
    /// A reorder referred to a row or task that is not there (the view was out of date).
    #[error("cannot move a task to or from a row that does not exist")]
    MoveOutOfRange,
}

/// A sub-item of a task (Microsoft To Do calls these "steps").
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Step {
    /// Text of the step.
    pub title: String,
    /// Whether the step has been ticked off.
    pub done: bool,
}

/// How a task repeats. Completing a repeating task adds a fresh copy due on the next date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Recurrence {
    /// Every day.
    Daily,
    /// Monday to Friday.
    Weekdays,
    /// Every 7 days.
    Weekly,
    /// Same day every month (the 31st falls back to the month's last day).
    Monthly,
    /// Same date every year (29 February falls back to the 28th in other years).
    Yearly,
    /// Every this many days.
    EveryDays(NonZeroU16),
}

impl Recurrence {
    /// The fixed choices offered in the UI, in menu order (custom day counts come after).
    pub const PRESETS: [Self; 5] = [
        Self::Daily,
        Self::Weekdays,
        Self::Weekly,
        Self::Monthly,
        Self::Yearly,
    ];

    /// Human readable label.
    ///
    /// # Returns
    ///
    /// A borrowed constant for the presets; only a custom day count allocates a string
    /// (`Cow` holds either, like returning `str` or a new string in Python)
    pub fn label(self) -> Cow<'static, str> {
        match self {
            Self::Daily => Cow::Borrowed("Daily"),
            Self::Weekdays => Cow::Borrowed("Weekdays"),
            Self::Weekly => Cow::Borrowed("Weekly"),
            Self::Monthly => Cow::Borrowed("Monthly"),
            Self::Yearly => Cow::Borrowed("Yearly"),
            Self::EveryDays(days) => Cow::Owned(format!("Every {days} days")),
        }
    }

    /// The due date of the next occurrence: the first date in the series that comes after
    /// both `anchor` and `today`, so finishing an overdue task never creates another overdue
    /// one, and finishing early moves on by exactly one step.
    ///
    /// Monthly and yearly dates are counted from `anchor` rather than from the previous
    /// occurrence, so a task due on the 31st returns to the 31st after a short month.
    ///
    /// # Arguments
    ///
    /// * `anchor` - The current due date (or today, for a task without one)
    /// * `today` - Current local date
    ///
    /// # Returns
    ///
    /// The next date, or `None` past the last date jiff supports (year 9999)
    ///
    /// # Examples
    ///
    /// ```
    /// use jiff::civil::date;
    /// use tickforge::model::Recurrence;
    ///
    /// // A weekly task due on Monday 5 Jan 2026, finished late on Wednesday the 14th.
    /// let next = Recurrence::Weekly.next_after(date(2026, 1, 5), date(2026, 1, 14));
    /// assert_eq!(next, Some(date(2026, 1, 19)));
    /// ```
    pub fn next_after(self, anchor: Date, today: Date) -> Option<Date> {
        let step_days = match self {
            Self::Daily => 1,
            Self::Weekly => 7,
            Self::EveryDays(days) => i64::from(days.get()),
            Self::Weekdays => return next_weekday(anchor.max(today)),
            Self::Monthly => {
                return first_step_after(anchor, today, |steps| Span::new().try_months(steps));
            }
            Self::Yearly => {
                return first_step_after(anchor, today, |steps| Span::new().try_years(steps));
            }
        };
        // Fixed-length steps: jump straight to the right one instead of counting up to it.
        let behind = today.since(anchor).ok()?.get_days().max(0);
        let steps = i64::from(behind) / step_days + 1;
        anchor
            .checked_add(Span::new().try_days(steps * step_days).ok()?)
            .ok()
    }
}

/// First Monday-to-Friday date strictly after `date`.
fn next_weekday(date: Date) -> Option<Date> {
    let mut next = date.tomorrow().ok()?;
    while matches!(next.weekday(), Weekday::Saturday | Weekday::Sunday) {
        next = next.tomorrow().ok()?;
    }
    Some(next)
}

/// First `anchor + n units` (n = 1, 2, ...) that is after `today`, for calendar units whose
/// length varies (months, years).
///
/// # Arguments
///
/// * `anchor` - Start of the series
/// * `today` - The result must be later than this
/// * `units` - Builds the span for `n` units, e.g. `|n| Span::new().try_months(n)`
fn first_step_after(
    anchor: Date,
    today: Date,
    units: impl Fn(i64) -> Result<Span, jiff::Error>,
) -> Option<Date> {
    // `1..` is an endless range; it ends when a date is found or the calendar runs out.
    (1..)
        .map(|steps| units(steps).and_then(|span| anchor.checked_add(span)).ok())
        .find(|next| next.is_none_or(|date| date > today))
        .flatten()
}

/// A reminder at a local wall-clock time.
///
/// Stored as local time rather than an instant, so "9:00" stays 9:00 across daylight-saving
/// changes and when travelling, like an alarm clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminder {
    /// When to remind, in local time.
    pub at: DateTime,
    /// Whether the notification has been shown.
    #[serde(default)]
    pub notified: bool,
}

impl Reminder {
    /// A reminder at `at` that has not been shown yet.
    ///
    /// # Arguments
    ///
    /// * `at` - Local date and time to remind at
    pub fn new(at: DateTime) -> Self {
        Self {
            at,
            notified: false,
        }
    }
}

/// A single to-do item.
///
/// Identity fields and the completion state are private so their invariants (a stable id and a
/// completion timestamp that is present exactly when the task is done) cannot be broken.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    id: TaskId,
    list_id: ListId,
    created_at: Timestamp,
    completed_at: Option<Timestamp>,
    /// Manual-order key: higher shows first. Unique across all tasks, so one order works in
    /// every list and smart view.
    #[serde(default)]
    position: u64,
    /// Text shown in the task list.
    pub title: String,
    /// Free-form notes.
    #[serde(default)]
    pub notes: String,
    /// Starred / flagged as important.
    #[serde(default)]
    pub important: bool,
    /// The day this task was added to "My Day". It only counts as in My Day on that date,
    /// which gives the daily reset behaviour without any background job.
    #[serde(default)]
    pub my_day: Option<Date>,
    /// Optional due date.
    #[serde(default)]
    pub due: Option<Date>,
    /// How the task repeats, if it does (see [`TodoData::set_task_done`]).
    #[serde(default)]
    pub recurrence: Option<Recurrence>,
    /// When to show a notification about this task, if ever.
    #[serde(default)]
    pub reminder: Option<Reminder>,
    /// Checklist of steps.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// When each field last changed, for merging with other devices.
    #[serde(default)]
    stamps: TaskStamps,
}

impl Task {
    /// The task's unique id.
    pub fn id(&self) -> TaskId {
        self.id
    }

    /// The list this task belongs to.
    pub fn list_id(&self) -> ListId {
        self.list_id
    }

    /// When the task was created.
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// Manual-order key; tasks with a higher position show first in [`SortOrder::Manual`].
    pub fn position(&self) -> u64 {
        self.position
    }

    /// When the task was completed, or `None` while it is still open.
    pub fn completed_at(&self) -> Option<Timestamp> {
        self.completed_at
    }

    /// Whether the task is completed.
    pub fn is_done(&self) -> bool {
        self.completed_at.is_some()
    }

    /// Mark the task done or not done.
    ///
    /// # Arguments
    ///
    /// * `done` - The new completion state
    /// * `now` - Timestamp recorded as the completion time when `done` is `true`
    pub fn set_done(&mut self, done: bool, now: Timestamp) {
        // Keep the original completion time if it is already done.
        self.completed_at = match (done, self.completed_at) {
            (true, Some(existing)) => Some(existing),
            (true, None) => Some(now),
            (false, _) => None,
        };
    }

    /// Whether the task is in "My Day" for the given date.
    ///
    /// # Arguments
    ///
    /// * `today` - Current local date; a task added to My Day on another day does not count
    pub fn is_in_my_day(&self, today: Date) -> bool {
        self.my_day == Some(today)
    }

    /// Whether the task is open and its due date is before `today`.
    ///
    /// # Arguments
    ///
    /// * `today` - Current local date
    pub fn is_overdue(&self, today: Date) -> bool {
        !self.is_done() && self.due.is_some_and(|due| due < today)
    }

    /// Number of completed steps.
    pub fn steps_done(&self) -> usize {
        self.steps.iter().filter(|step| step.done).count()
    }

    /// Whether the title, notes, or any step contains `needle_lower`, ignoring case.
    ///
    /// # Arguments
    ///
    /// * `needle_lower` - Search text that has already been lowercased by the caller
    ///
    /// # Returns
    ///
    /// `true` if any of the task's text fields contains the search text
    pub fn matches_query(&self, needle_lower: &str) -> bool {
        contains_ignore_case(&self.title, needle_lower)
            || contains_ignore_case(&self.notes, needle_lower)
            || self
                .steps
                .iter()
                .any(|step| contains_ignore_case(&step.title, needle_lower))
    }
}

/// A named, user-created list of tasks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskList {
    id: ListId,
    /// Display name of the list.
    pub name: String,
    /// How this list's tasks are ordered (read and changed through [`TodoData::sort_for`]).
    #[serde(default)]
    sort: SortOrder,
    /// When each field last changed, for merging with other devices.
    #[serde(default)]
    stamps: ListStamps,
}

impl TaskList {
    /// The list's unique id.
    pub fn id(&self) -> ListId {
        self.id
    }
}

/// How tasks are ordered inside a view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SortOrder {
    /// The user's own order, set by dragging tasks. New tasks go on top.
    #[default]
    Manual,
    /// Newest first.
    Created,
    /// Earliest due date first; tasks without a due date last.
    DueDate,
    /// Important tasks first.
    Importance,
    /// Case-insensitive A to Z by title.
    Alphabetical,
}

impl SortOrder {
    /// All variants, in the order shown in the UI.
    pub const ALL: [Self; 5] = [
        Self::Manual,
        Self::Created,
        Self::DueDate,
        Self::Importance,
        Self::Alphabetical,
    ];

    /// Human readable label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual (drag)",
            Self::Created => "Creation date",
            Self::DueDate => "Due date",
            Self::Importance => "Importance",
            Self::Alphabetical => "Alphabetical",
        }
    }

    /// Sort task indices in place. Ties fall back to newest-first so the order is total.
    ///
    /// # Arguments
    ///
    /// * `tasks` - The tasks the indices refer to
    /// * `indices` - Positions in `tasks`, already newest-first (the `Created` order)
    fn sort_indices(self, tasks: &[Task], indices: &mut [usize]) {
        // Tuples compare element by element (like Python), and `Reverse` flips one element's
        // order, so `Reverse(id)` puts the newest (highest id) first on ties.
        match self {
            Self::Manual => {
                indices.sort_unstable_by_key(|&index| {
                    let task = &tasks[index];
                    (Reverse(task.position), Reverse(task.id))
                });
            }
            Self::Created => {}
            // `Option` orders `None` first, so sort on "is none" first to push undated last.
            Self::DueDate => indices.sort_unstable_by_key(|&index| {
                let task = &tasks[index];
                (task.due.is_none(), task.due, Reverse(task.id))
            }),
            Self::Importance => indices.sort_unstable_by_key(|&index| {
                let task = &tasks[index];
                (Reverse(task.important), Reverse(task.id))
            }),
            Self::Alphabetical => sort_by_title_ignore_case(tasks, indices),
        }
    }
}

/// Sort key for one task's lowercased title, which lives at `start..end` in a shared buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TitleKey {
    /// First 8 key bytes packed big-endian, so comparing these integers orders like comparing
    /// the bytes. Most comparisons are settled by this one cheap integer compare.
    prefix: u64,
    start: usize,
    end: usize,
    /// Position of the task in the task slice.
    index: usize,
}

/// Sort task indices A to Z by case-insensitive title, newest first on ties.
///
/// Each title is lowercased once (O(n)) rather than in every comparison (O(n log n)), like
/// Python's `sorted(key=...)`. All lowercased titles share one buffer, so building the keys
/// costs a single allocation instead of one `String` per task.
///
/// # Arguments
///
/// * `tasks` - The tasks the indices refer to
/// * `indices` - Positions in `tasks` to reorder
fn sort_by_title_ignore_case(tasks: &[Task], indices: &mut [usize]) {
    let capacity = indices.iter().map(|&index| tasks[index].title.len()).sum();
    let mut buffer = String::with_capacity(capacity);
    let mut keys: Vec<TitleKey> = indices
        .iter()
        .map(|&index| {
            let start = buffer.len();
            let title = &tasks[index].title;
            if title.is_ascii() {
                buffer.push_str(title);
                buffer[start..].make_ascii_lowercase();
            } else {
                buffer.extend(title.chars().flat_map(char::to_lowercase));
            }
            TitleKey {
                prefix: key_prefix(&buffer.as_bytes()[start..]),
                start,
                end: buffer.len(),
                index,
            }
        })
        .collect();

    // UTF-8 byte order equals code point order, so comparing bytes matches comparing text.
    // Tasks are stored in id order, so a higher index is a newer task and sorts first on ties.
    let bytes = buffer.as_bytes();
    keys.sort_unstable_by(|a, b| {
        a.prefix
            .cmp(&b.prefix)
            .then_with(|| bytes[a.start..a.end].cmp(&bytes[b.start..b.end]))
            .then(b.index.cmp(&a.index))
    });
    for (slot, key) in indices.iter_mut().zip(keys) {
        *slot = key.index;
    }
}

/// Pack up to the first 8 bytes of `key` into a big-endian `u64`, zero-padded.
///
/// Zero is the smallest byte, so a shorter key packs to a value no larger than any key it is
/// a prefix of, and the packed integers order exactly like the byte strings (up to ties).
fn key_prefix(key: &[u8]) -> u64 {
    let mut prefix = [0u8; 8];
    let length = key.len().min(prefix.len());
    prefix[..length].copy_from_slice(&key[..length]);
    u64::from_be_bytes(prefix)
}

/// Sort order of each smart view (user lists keep theirs on [`TaskList`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartViewSorts {
    /// My Day.
    pub my_day: SortOrder,
    /// Important.
    pub important: SortOrder,
    /// Planned.
    pub planned: SortOrder,
    /// All.
    pub all: SortOrder,
    /// Completed.
    pub completed: SortOrder,
}

impl SmartViewSorts {
    /// The same order for every smart view except Planned, which stays by due date.
    fn uniform(sort: SortOrder) -> Self {
        Self {
            my_day: sort,
            important: sort,
            planned: SortOrder::DueDate,
            all: sort,
            completed: sort,
        }
    }

    /// The order of a smart view, or `None` for a user list.
    fn get(mut self, view: View) -> Option<SortOrder> {
        // `self` is a copy here (the type is `Copy`), so borrowing it mutably changes nothing.
        self.slot_mut(view).copied()
    }

    /// The slot for a smart view, or `None` for a user list.
    fn slot_mut(&mut self, view: View) -> Option<&mut SortOrder> {
        match view {
            View::MyDay => Some(&mut self.my_day),
            View::Important => Some(&mut self.important),
            View::Planned => Some(&mut self.planned),
            View::All => Some(&mut self.all),
            View::Completed => Some(&mut self.completed),
            View::List(_) => None,
        }
    }
}

impl Default for SmartViewSorts {
    fn default() -> Self {
        Self::uniform(SortOrder::default())
    }
}

/// Persisted user preferences.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Colour theme.
    pub theme: ThemeChoice,
    /// UI zoom factor (1.0 = 100%).
    pub zoom: f32,
    /// Sort order of each smart view.
    pub view_sorts: SmartViewSorts,
    /// Closing the window hides it to the tray (when there is one) so reminders keep working.
    pub close_to_tray: bool,
    /// The single, global sort order of format 1 files: read once for migration, never written.
    #[serde(rename = "sort", skip_serializing)]
    legacy_sort: Option<SortOrder>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            zoom: 1.0,
            view_sorts: SmartViewSorts::default(),
            close_to_tray: true,
            legacy_sort: None,
        }
    }
}

/// A view shown in the main pane: either a smart list or a user list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Tasks added to My Day today.
    MyDay,
    /// Tasks flagged important.
    Important,
    /// Tasks with a due date.
    Planned,
    /// Every task.
    All,
    /// Completed tasks only.
    Completed,
    /// One user list.
    List(ListId),
}

impl View {
    /// The smart (built-in, cross-list) views, in sidebar order.
    pub const SMART: [Self; 5] = [
        Self::MyDay,
        Self::Important,
        Self::Planned,
        Self::All,
        Self::Completed,
    ];

    /// Whether `task` belongs in this view (ignoring completion state).
    ///
    /// # Arguments
    ///
    /// * `task` - Task to test
    /// * `today` - Current local date (for My Day)
    pub fn matches(self, task: &Task, today: Date) -> bool {
        match self {
            Self::MyDay => task.is_in_my_day(today),
            Self::Important => task.important,
            Self::Planned => task.due.is_some(),
            Self::All => true,
            Self::Completed => task.is_done(),
            Self::List(id) => task.list_id == id,
        }
    }
}

/// Task indices for one view, split into the main section and the collapsible
/// "Completed" section.
///
/// Indices refer to [`TodoData::tasks`] and stay valid until a task is removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewTasks {
    /// Tasks shown in the main section.
    pub primary: Vec<usize>,
    /// Completed tasks shown in the collapsible section.
    pub completed: Vec<usize>,
}

/// Number of open tasks per view, shown as badges in the sidebar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewCounts {
    /// Open tasks in My Day.
    pub my_day: usize,
    /// Open important tasks.
    pub important: usize,
    /// Open tasks with a due date.
    pub planned: usize,
    /// All open tasks.
    pub all: usize,
    /// Completed tasks.
    pub completed: usize,
    /// Open tasks per list, aligned with [`TodoData::lists`].
    pub per_list: Vec<usize>,
}

impl ViewCounts {
    /// Badge count for a view.
    ///
    /// # Arguments
    ///
    /// * `view` - View whose count is wanted
    /// * `data` - The data these counts were built from (to find a list's position)
    ///
    /// # Returns
    ///
    /// The number of open tasks (completed tasks for [`View::Completed`]); 0 for an unknown list
    pub fn get(&self, view: View, data: &TodoData) -> usize {
        match view {
            View::MyDay => self.my_day,
            View::Important => self.important,
            View::Planned => self.planned,
            View::All => self.all,
            View::Completed => self.completed,
            View::List(id) => data
                .list_index(id)
                .and_then(|index| self.per_list.get(index).copied())
                .unwrap_or(0),
        }
    }
}

/// All persisted application data.
///
/// Tasks and lists are kept sorted by id, so lookups can use binary search (O(log n)) with no
/// extra index. A new id is above every existing one, so new items are simply appended; items
/// merged in from other devices are slotted into place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TodoData {
    format_version: u32,
    inbox: ListId,
    lists: Vec<TaskList>,
    tasks: Vec<Task>,
    /// Deleted lists and tasks, sorted by id, so other devices delete them too.
    #[serde(default)]
    deleted_lists: Vec<Tombstone<ListId>>,
    #[serde(default)]
    deleted_tasks: Vec<Tombstone<TaskId>>,
    #[serde(default)]
    settings: Settings,
    /// The device this copy lives on (see [`Self::set_device`]); not saved, because the file
    /// may be read on other devices.
    #[serde(skip)]
    device: DeviceId,
}

/// The inbox's id. Every device starts with it, so their inboxes merge into one list.
const INBOX_ID: ListId = ListId(1);

impl Default for TodoData {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            inbox: INBOX_ID,
            lists: vec![TaskList {
                id: INBOX_ID,
                name: INBOX_NAME.to_owned(),
                sort: SortOrder::default(),
                stamps: ListStamps::default(),
            }],
            tasks: Vec::new(),
            deleted_lists: Vec::new(),
            deleted_tasks: Vec::new(),
            settings: Settings::default(),
            device: DeviceId::default(),
        }
    }
}

impl TodoData {
    /// On-disk format version this data was loaded with (or [`FORMAT_VERSION`] for new data).
    pub fn format_version(&self) -> u32 {
        self.format_version
    }

    /// Id of the built-in default list.
    pub fn inbox(&self) -> ListId {
        self.inbox
    }

    /// All lists, ordered by creation.
    pub fn lists(&self) -> &[TaskList] {
        &self.lists
    }

    /// All tasks, ordered by creation.
    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    /// Mutable access to all tasks.
    ///
    /// Returns a slice rather than the `Vec` so callers can edit tasks but not add, remove or
    /// reorder them, which keeps the sorted-by-id invariant intact.
    pub fn tasks_mut(&mut self) -> &mut [Task] {
        &mut self.tasks
    }

    /// User preferences.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Mutable user preferences.
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// Position of a list in [`Self::lists`], found by binary search in O(log n).
    ///
    /// # Arguments
    ///
    /// * `id` - List to look up
    ///
    /// # Returns
    ///
    /// The index, or `None` if no list has this id
    pub fn list_index(&self, id: ListId) -> Option<usize> {
        // `.ok()` turns the `Result<found, insert_position>` into an `Option<found>`.
        self.lists.binary_search_by_key(&id, TaskList::id).ok()
    }

    /// Display name of a list.
    ///
    /// # Arguments
    ///
    /// * `id` - List to look up
    ///
    /// # Returns
    ///
    /// The name, borrowed from the data (no copy), or `None` if the list does not exist
    pub fn list_name(&self, id: ListId) -> Option<&str> {
        self.list_index(id)
            .map(|index| self.lists[index].name.as_str())
    }

    /// Position of a task in [`Self::tasks`], found by binary search in O(log n).
    ///
    /// # Arguments
    ///
    /// * `id` - Task to look up
    ///
    /// # Returns
    ///
    /// The index, or `None` if no task has this id
    pub fn task_index(&self, id: TaskId) -> Option<usize> {
        self.tasks.binary_search_by_key(&id, Task::id).ok()
    }

    /// Create a new list.
    ///
    /// # Arguments
    ///
    /// * `name` - Display name of the list
    ///
    /// # Returns
    ///
    /// The id of the new list
    pub fn add_list(&mut self, name: &str) -> ListId {
        let id = ListId(self.new_id());
        self.lists.push(TaskList {
            id,
            name: name.to_owned(),
            sort: SortOrder::default(),
            stamps: ListStamps::default(),
        });
        id
    }

    /// Sort order used by a view.
    ///
    /// # Arguments
    ///
    /// * `view` - Smart view or user list
    ///
    /// # Returns
    ///
    /// The view's order; the default order for a list that does not exist
    pub fn sort_for(&self, view: View) -> SortOrder {
        match view {
            View::List(id) => self
                .list_index(id)
                .map_or_else(SortOrder::default, |index| self.lists[index].sort),
            View::MyDay | View::Important | View::Planned | View::All | View::Completed => {
                self.settings.view_sorts.get(view).unwrap_or_default()
            }
        }
    }

    /// Change the sort order of one view.
    ///
    /// # Arguments
    ///
    /// * `view` - Smart view or user list
    /// * `sort` - New order
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::ListNotFound`] if `view` is a list that does not exist.
    pub fn set_sort(&mut self, view: View, sort: SortOrder) -> Result<(), ModelError> {
        let slot = match view {
            View::List(id) => {
                let index = self.list_index(id).ok_or(ModelError::ListNotFound(id))?;
                &mut self.lists[index].sort
            }
            View::MyDay | View::Important | View::Planned | View::All | View::Completed => self
                .settings
                .view_sorts
                .slot_mut(view)
                .expect("every smart view has a sort slot"),
        };
        *slot = sort;
        Ok(())
    }

    /// Drag-and-drop in manual order: move the task shown at row `from` to row `to`.
    ///
    /// Only the tasks in rows `from..=to` change position: they swap their existing
    /// position keys among themselves, so keys never run out and tasks outside this view keep
    /// their place relative to each other.
    ///
    /// # Arguments
    ///
    /// * `shown` - Indices into [`Self::tasks`] in the order the rows are shown (top first)
    /// * `from` - Row of the dragged task
    /// * `to` - Row it was dropped on; it takes that row's place
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::MoveOutOfRange`] if a row or task index does not exist.
    ///
    /// # Examples
    ///
    /// ```
    /// use jiff::Timestamp;
    /// use tickforge::model::TodoData;
    ///
    /// let mut data = TodoData::default();
    /// let inbox = data.inbox();
    /// for title in ["a", "b", "c"] {
    ///     data.add_task(inbox, title, Timestamp::UNIX_EPOCH)?;
    /// }
    /// // Manual order is newest first: c, b, a (indices 2, 1, 0). Drag "c" to the bottom.
    /// data.move_shown_task(&[2, 1, 0], 0, 2)?;
    /// let top = data.tasks().iter().max_by_key(|task| task.position()).map(|task| &task.title);
    /// assert_eq!(top.map(String::as_str), Some("b"));
    /// # Ok::<(), tickforge::model::ModelError>(())
    /// ```
    pub fn move_shown_task(
        &mut self,
        shown: &[usize],
        from: usize,
        to: usize,
    ) -> Result<(), ModelError> {
        let rows = shown
            .get(from.min(to)..=from.max(to))
            .ok_or(ModelError::MoveOutOfRange)?;
        let mut new_order = rows.to_vec();
        // Lift the dragged row out and put it back at the other end of the range.
        if from < to {
            new_order.rotate_left(1);
        } else {
            new_order.rotate_right(1);
        }
        let mut positions = rows
            .iter()
            .map(|&index| self.tasks.get(index).map(|task| task.position))
            .collect::<Option<Vec<u64>>>()
            .ok_or(ModelError::MoveOutOfRange)?;
        positions.sort_unstable_by_key(|&position| Reverse(position));
        for (index, position) in new_order.into_iter().zip(positions) {
            self.tasks[index].position = position;
        }
        Ok(())
    }

    /// Rename a list.
    ///
    /// # Arguments
    ///
    /// * `id` - List to rename
    /// * `name` - New display name
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::ListNotFound`] if `id` does not exist.
    pub fn rename_list(&mut self, id: ListId, name: &str) -> Result<(), ModelError> {
        let index = self.list_index(id).ok_or(ModelError::ListNotFound(id))?;
        name.clone_into(&mut self.lists[index].name);
        Ok(())
    }

    /// Delete a list and every task in it.
    ///
    /// # Arguments
    ///
    /// * `id` - List to delete
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::InboxNotDeletable`] for the default list and
    /// [`ModelError::ListNotFound`] if `id` does not exist.
    pub fn remove_list(&mut self, id: ListId) -> Result<(), ModelError> {
        if id == self.inbox {
            return Err(ModelError::InboxNotDeletable);
        }
        let index = self.list_index(id).ok_or(ModelError::ListNotFound(id))?;
        self.lists.remove(index);
        self.tasks.retain(|task| task.list_id != id);
        Ok(())
    }

    /// Create a new open task.
    ///
    /// # Arguments
    ///
    /// * `list_id` - List that will own the task
    /// * `title` - Task text
    /// * `now` - Creation timestamp
    ///
    /// # Returns
    ///
    /// A mutable reference to the new task so callers can set extra fields (e.g. My Day)
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::ListNotFound`] if `list_id` does not exist.
    ///
    /// # Examples
    ///
    /// ```
    /// use jiff::Timestamp;
    /// use tickforge::model::TodoData;
    ///
    /// let mut data = TodoData::default();
    /// let inbox = data.inbox();
    /// let task = data.add_task(inbox, "Buy milk", Timestamp::UNIX_EPOCH)?;
    /// task.important = true;
    /// assert_eq!(data.tasks().len(), 1);
    /// # Ok::<(), tickforge::model::ModelError>(())
    /// ```
    pub fn add_task(
        &mut self,
        list_id: ListId,
        title: &str,
        now: Timestamp,
    ) -> Result<&mut Task, ModelError> {
        if self.list_index(list_id).is_none() {
            return Err(ModelError::ListNotFound(list_id));
        }
        let id = TaskId(self.new_id());
        self.tasks.push(Task {
            id,
            list_id,
            created_at: now,
            completed_at: None,
            // New ids carry the current time and positions are only ever swapped between
            // tasks, so a new id is above every position in use: the new task goes on top of
            // the manual order.
            position: id.0,
            title: title.to_owned(),
            notes: String::new(),
            important: false,
            my_day: None,
            due: None,
            recurrence: None,
            reminder: None,
            steps: Vec::new(),
            stamps: TaskStamps::default(),
        });
        // `push` cannot leave the vector empty, so `last_mut` always succeeds.
        Ok(self
            .tasks
            .last_mut()
            .expect("vector is non-empty right after push"))
    }

    /// Delete a task.
    ///
    /// # Arguments
    ///
    /// * `id` - Task to delete
    ///
    /// # Returns
    ///
    /// The removed task (ownership moves to the caller, who may simply drop it)
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::TaskNotFound`] if `id` does not exist.
    pub fn remove_task(&mut self, id: TaskId) -> Result<Task, ModelError> {
        let index = self.task_index(id).ok_or(ModelError::TaskNotFound(id))?;
        Ok(self.tasks.remove(index))
    }

    /// Complete or reopen a task. Completing a repeating task adds its next occurrence.
    ///
    /// The next occurrence copies the title, notes, importance, list and steps (all
    /// unticked), is due on [`Recurrence::next_after`] the old due date, and takes over the
    /// recurrence. The finished task stops repeating, so reopening and completing it again
    /// never adds a second copy.
    ///
    /// # Arguments
    ///
    /// * `id` - Task to change
    /// * `done` - The new completion state
    /// * `now` - Completion time (and creation time of the next occurrence)
    /// * `today` - Current local date, so the next occurrence is never already overdue
    ///
    /// # Returns
    ///
    /// The id of the next occurrence, if one was added. It is appended, so the indices of
    /// existing tasks stay valid.
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::TaskNotFound`] if `id` does not exist.
    pub fn set_task_done(
        &mut self,
        id: TaskId,
        done: bool,
        now: Timestamp,
        today: Date,
    ) -> Result<Option<TaskId>, ModelError> {
        let index = self.task_index(id).ok_or(ModelError::TaskNotFound(id))?;
        let task = &mut self.tasks[index];
        let finishing = done && !task.is_done();
        task.set_done(done, now);
        let Some(recurrence) = task.recurrence.filter(|_| finishing) else {
            return Ok(None);
        };
        task.recurrence = None;
        let anchor = task.due.unwrap_or(today);
        let Some(next_due) = recurrence.next_after(anchor, today) else {
            // Past year 9999 the series simply ends.
            return Ok(None);
        };
        let template = task.clone();
        // The reminder moves by as many days as the due date, keeping its time of day.
        let next_reminder = template.reminder.and_then(|reminder| {
            let days = next_due.since(anchor).ok()?;
            reminder.at.checked_add(days).ok().map(Reminder::new)
        });

        let next = self.add_task(template.list_id, &template.title, now)?;
        next.notes = template.notes;
        next.important = template.important;
        next.due = Some(next_due);
        next.recurrence = Some(recurrence);
        next.reminder = next_reminder;
        next.steps = template
            .steps
            .into_iter()
            .map(|step| Step {
                done: false,
                ..step
            })
            .collect();
        Ok(Some(next.id))
    }

    /// Earliest reminder of an open task that has not been shown yet.
    ///
    /// # Returns
    ///
    /// Its local time, or `None` if no reminder is waiting
    pub fn next_reminder(&self) -> Option<DateTime> {
        self.tasks
            .iter()
            .filter(|task| !task.is_done())
            .filter_map(|task| task.reminder.filter(|reminder| !reminder.notified))
            .map(|reminder| reminder.at)
            .min()
    }

    /// Mark every waiting reminder that is due at `now` as shown.
    ///
    /// Reminders missed while the app was not running are due too, so each is shown once
    /// at the next start.
    ///
    /// # Arguments
    ///
    /// * `now` - Current local date and time
    ///
    /// # Returns
    ///
    /// Indices into [`Self::tasks`] of the tasks to notify about (empty, without allocating,
    /// when none are due)
    pub fn take_due_reminders(&mut self, now: DateTime) -> Vec<usize> {
        let mut due = Vec::new();
        for (index, task) in self.tasks.iter_mut().enumerate() {
            if task.is_done() {
                continue;
            }
            if let Some(reminder) = &mut task.reminder
                && !reminder.notified
                && reminder.at <= now
            {
                reminder.notified = true;
                due.push(index);
            }
        }
        due
    }

    /// Put back a task returned by [`Self::remove_task`], for undo.
    ///
    /// The task keeps its id and is inserted at its sorted position, so the sorted-by-id
    /// invariant holds and it reappears exactly where it was.
    ///
    /// # Arguments
    ///
    /// * `task` - The removed task (ownership moves back into the data)
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::ListNotFound`] if its list was deleted in the meantime and
    /// [`ModelError::TaskExists`] if a task with its id is already present.
    pub fn restore_task(&mut self, task: Task) -> Result<(), ModelError> {
        if self.list_index(task.list_id).is_none() {
            return Err(ModelError::ListNotFound(task.list_id));
        }
        // `Err(position)` is where the id would go to keep the vector sorted.
        match self.tasks.binary_search_by_key(&task.id, Task::id) {
            Ok(_) => Err(ModelError::TaskExists(task.id)),
            Err(position) => {
                self.tasks.insert(position, task);
                Ok(())
            }
        }
    }

    /// Move a task to another list.
    ///
    /// # Arguments
    ///
    /// * `task` - Task to move
    /// * `list` - Destination list
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::TaskNotFound`] or [`ModelError::ListNotFound`] if either id does
    /// not exist.
    pub fn move_task(&mut self, task: TaskId, list: ListId) -> Result<(), ModelError> {
        if self.list_index(list).is_none() {
            return Err(ModelError::ListNotFound(list));
        }
        let index = self
            .task_index(task)
            .ok_or(ModelError::TaskNotFound(task))?;
        self.tasks[index].list_id = list;
        Ok(())
    }

    /// Collect the tasks to display for a view, reusing `out`'s allocations.
    ///
    /// # Arguments
    ///
    /// * `view` - Which view to build
    /// * `query_lower` - Lowercased search text; when non-empty, searches every task instead
    /// * `today` - Current local date (for My Day)
    /// * `sort` - Ordering to apply, normally [`Self::sort_for`] the view
    /// * `out` - Destination, cleared first
    pub fn collect_view(
        &self,
        view: View,
        query_lower: &str,
        today: Date,
        sort: SortOrder,
        out: &mut ViewTasks,
    ) {
        out.primary.clear();
        out.completed.clear();
        let searching = !query_lower.is_empty();
        // Important and Planned hide finished work; Completed shows only finished work.
        let keep_completed = searching || !matches!(view, View::Important | View::Planned);

        // Iterating in reverse yields newest-first, which is already the `Created` order.
        for (index, task) in self.tasks.iter().enumerate().rev() {
            let included = if searching {
                task.matches_query(query_lower)
            } else {
                view.matches(task, today)
            };
            if !included {
                continue;
            }
            match (task.is_done(), view) {
                (true, View::Completed) if !searching => out.primary.push(index),
                (true, _) if keep_completed => out.completed.push(index),
                (true, _) => {}
                (false, _) => out.primary.push(index),
            }
        }

        sort.sort_indices(&self.tasks, &mut out.primary);
        sort.sort_indices(&self.tasks, &mut out.completed);
    }

    /// Count open tasks per view in a single pass, reusing `out`'s allocations.
    ///
    /// # Arguments
    ///
    /// * `today` - Current local date (for My Day)
    /// * `out` - Destination, overwritten
    pub fn count_views(&self, today: Date, out: &mut ViewCounts) {
        let mut per_list = std::mem::take(&mut out.per_list);
        per_list.clear();
        per_list.resize(self.lists.len(), 0);
        *out = ViewCounts {
            per_list,
            ..ViewCounts::default()
        };

        for task in &self.tasks {
            if task.is_done() {
                out.completed += 1;
                continue;
            }
            out.all += 1;
            out.my_day += usize::from(task.is_in_my_day(today));
            out.important += usize::from(task.important);
            out.planned += usize::from(task.due.is_some());
            if let Some(index) = self.list_index(task.list_id) {
                out.per_list[index] += 1;
            }
        }
    }

    /// Repair data loaded from disk: restore sorting, upgrade older formats, make sure the
    /// inbox exists, and move orphaned tasks into it.
    pub(crate) fn normalize(&mut self) {
        self.lists.sort_unstable_by_key(TaskList::id);
        self.lists.dedup_by_key(|list| list.id);
        self.tasks.sort_unstable_by_key(Task::id);
        self.tasks.dedup_by_key(|task| task.id);
        self.sort_tombstones();
        self.migrate();
        self.repair();
    }

    /// Make sure the inbox exists and every task's list does.
    fn repair(&mut self) {
        if self.list_index(self.inbox).is_none() {
            self.inbox = self.add_list(INBOX_NAME);
        }
        // Borrow the two fields separately: the borrow checker allows reading `lists` while
        // mutating `tasks` because they are distinct fields (a method call on `self` would
        // borrow the whole struct and be rejected).
        let (lists, inbox) = (&self.lists, self.inbox);
        for task in &mut self.tasks {
            if lists
                .binary_search_by_key(&task.list_id, TaskList::id)
                .is_err()
            {
                task.list_id = inbox;
            }
        }
    }

    /// Upgrade data written in an older format to [`FORMAT_VERSION`], step by step.
    fn migrate(&mut self) {
        if self.format_version < 2 {
            // Manual order starts as newest first, so nothing moves until the user drags.
            for task in &mut self.tasks {
                task.position = task.id.0;
            }
            // The one global sort becomes every view's own sort (Planned always used due date).
            let sort = self.settings.legacy_sort.unwrap_or(SortOrder::Created);
            for list in &mut self.lists {
                list.sort = sort;
            }
            self.settings.view_sorts = SmartViewSorts::uniform(sort);
        }
        // Format 3 only added the optional `recurrence` and `reminder` fields, so 2 -> 3
        // converts nothing; the bump just stops older releases from re-saving and dropping them.
        if self.format_version < 4 {
            // Counting ids would clash between devices. Stamps start unset (see `set_device`).
            self.assign_sync_ids();
        }
        self.settings.legacy_sort = None;
        self.format_version = FORMAT_VERSION;
    }
}

/// Case-insensitive substring test.
///
/// Uses an allocation-free byte comparison when both strings are ASCII (the common case) and
/// falls back to full Unicode lowercasing otherwise.
///
/// # Arguments
///
/// * `haystack` - Text to search in
/// * `needle_lower` - Already-lowercased text to search for
///
/// # Returns
///
/// `true` if `haystack` contains `needle_lower` (an empty needle always matches)
///
/// # Examples
///
/// ```
/// use tickforge::model::contains_ignore_case;
///
/// assert!(contains_ignore_case("Buy MILK", "milk"));
/// assert!(!contains_ignore_case("Buy bread", "milk"));
/// ```
pub fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        return haystack
            .as_bytes()
            .windows(needle_lower.len())
            .any(|window| window.eq_ignore_ascii_case(needle_lower.as_bytes()));
    }
    haystack.to_lowercase().contains(needle_lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> Date {
        text.parse().expect("valid test date")
    }

    fn sample() -> (TodoData, ListId) {
        let mut data = TodoData::default();
        let work = data.add_list("Work");
        let now = Timestamp::UNIX_EPOCH;
        let inbox = data.inbox();
        data.add_task(inbox, "banana", now).expect("inbox exists");
        let task = data.add_task(work, "Apple", now).expect("list exists");
        task.important = true;
        task.due = Some(date("2026-01-05"));
        let task = data.add_task(work, "cherry", now).expect("list exists");
        task.due = Some(date("2026-01-01"));
        task.my_day = Some(date("2026-01-03"));
        let task = data
            .add_task(inbox, "done thing", now)
            .expect("inbox exists");
        task.set_done(true, now);
        (data, work)
    }

    fn titles(data: &TodoData, indices: &[usize]) -> Vec<String> {
        indices
            .iter()
            .map(|&index| data.tasks()[index].title.clone())
            .collect()
    }

    #[test]
    fn default_data_has_inbox() {
        let data = TodoData::default();

        assert_eq!(data.lists().len(), 1);
        assert_eq!(data.list_name(data.inbox()), Some(INBOX_NAME));
    }

    #[test]
    fn ids_are_unique_and_sorted() {
        let (data, _) = sample();

        let ids: Vec<_> = data.tasks().iter().map(Task::id).collect();

        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(
            data.lists()
                .iter()
                .all(|list| ids.iter().all(|t| t.0 != list.id().0))
        );
    }

    #[test]
    fn add_task_to_missing_list_fails() {
        let mut data = TodoData::default();

        let result = data.add_task(ListId(999), "x", Timestamp::UNIX_EPOCH);

        assert_eq!(result.err(), Some(ModelError::ListNotFound(ListId(999))));
    }

    #[test]
    fn set_done_keeps_first_completion_time() {
        let (mut data, _) = sample();
        let later = Timestamp::from_second(100).expect("valid timestamp");
        let task = &mut data.tasks_mut()[3];

        task.set_done(true, later);

        assert_eq!(task.completed_at(), Some(Timestamp::UNIX_EPOCH));
        task.set_done(false, later);
        assert!(!task.is_done());
    }

    #[test]
    fn overdue_requires_open_task_with_past_due_date() {
        let (mut data, _) = sample();
        let today = date("2026-01-03");

        assert!(data.tasks()[2].is_overdue(today));
        assert!(!data.tasks()[1].is_overdue(today));
        data.tasks_mut()[2].set_done(true, Timestamp::UNIX_EPOCH);
        assert!(!data.tasks()[2].is_overdue(today));
    }

    #[test]
    fn remove_list_deletes_its_tasks() {
        let (mut data, work) = sample();

        data.remove_list(work).expect("list exists");

        assert_eq!(data.tasks().len(), 2);
        assert_eq!(data.list_index(work), None);
    }

    #[test]
    fn inbox_cannot_be_removed() {
        let mut data = TodoData::default();

        let result = data.remove_list(data.inbox());

        assert_eq!(result, Err(ModelError::InboxNotDeletable));
    }

    #[test]
    fn rename_and_move() {
        let (mut data, work) = sample();
        let task = data.tasks()[0].id();

        data.rename_list(work, "Job").expect("list exists");
        data.move_task(task, work).expect("both exist");

        assert_eq!(data.list_name(work), Some("Job"));
        assert_eq!(data.tasks()[0].list_id(), work);
        assert_eq!(
            data.move_task(task, ListId(999)),
            Err(ModelError::ListNotFound(ListId(999)))
        );
    }

    #[test]
    fn remove_task_by_id() {
        let (mut data, _) = sample();
        let id = data.tasks()[1].id();

        let removed = data.remove_task(id).expect("task exists");

        assert_eq!(removed.title, "Apple");
        assert_eq!(data.task_index(id), None);
        assert_eq!(data.remove_task(id), Err(ModelError::TaskNotFound(id)));
    }

    #[test]
    fn restore_task_puts_it_back_in_place() {
        let (mut data, _) = sample();
        let before = data.clone();
        let id = data.tasks()[1].id();
        let removed = data.remove_task(id).expect("task exists");

        data.restore_task(removed.clone())
            .expect("restore succeeds");

        assert_eq!(data, before);
        assert_eq!(data.restore_task(removed), Err(ModelError::TaskExists(id)));
    }

    #[test]
    fn restore_task_into_deleted_list_fails() {
        let mut data = TodoData::default();
        let list = data.add_list("Errands");
        let id = data
            .add_task(list, "Post office", Timestamp::UNIX_EPOCH)
            .expect("list exists")
            .id();
        let removed = data.remove_task(id).expect("task exists");
        data.remove_list(list).expect("list exists");

        assert_eq!(
            data.restore_task(removed),
            Err(ModelError::ListNotFound(list))
        );
        assert!(data.tasks().is_empty());
    }

    #[test]
    fn list_view_splits_open_and_completed_newest_first() {
        let (data, _) = sample();
        let mut out = ViewTasks::default();

        data.collect_view(
            View::List(data.inbox()),
            "",
            date("2026-01-03"),
            SortOrder::Created,
            &mut out,
        );

        assert_eq!(titles(&data, &out.primary), ["banana"]);
        assert_eq!(titles(&data, &out.completed), ["done thing"]);
    }

    #[test]
    fn planned_view_sorts_by_due_date_and_hides_completed() {
        let (data, _) = sample();
        let mut out = ViewTasks::default();

        data.collect_view(
            View::Planned,
            "",
            date("2026-01-03"),
            data.sort_for(View::Planned),
            &mut out,
        );

        assert_eq!(titles(&data, &out.primary), ["cherry", "Apple"]);
        assert!(out.completed.is_empty());
    }

    #[test]
    fn my_day_only_matches_today() {
        let (data, _) = sample();
        let mut out = ViewTasks::default();

        data.collect_view(
            View::MyDay,
            "",
            date("2026-01-03"),
            SortOrder::Created,
            &mut out,
        );
        assert_eq!(titles(&data, &out.primary), ["cherry"]);

        data.collect_view(
            View::MyDay,
            "",
            date("2026-01-04"),
            SortOrder::Created,
            &mut out,
        );
        assert!(out.primary.is_empty());
    }

    #[test]
    fn completed_view_lists_done_tasks_in_primary() {
        let (data, _) = sample();
        let mut out = ViewTasks::default();

        data.collect_view(
            View::Completed,
            "",
            date("2026-01-03"),
            SortOrder::Created,
            &mut out,
        );

        assert_eq!(titles(&data, &out.primary), ["done thing"]);
        assert!(out.completed.is_empty());
    }

    #[test]
    fn search_spans_all_lists_and_steps() {
        let (mut data, _) = sample();
        data.tasks_mut()[0].steps.push(Step {
            title: "peel the CHERRY".to_owned(),
            done: false,
        });
        let mut out = ViewTasks::default();

        data.collect_view(
            View::Important,
            "cherry",
            date("2026-01-03"),
            SortOrder::Created,
            &mut out,
        );

        assert_eq!(titles(&data, &out.primary), ["cherry", "banana"]);
    }

    #[test]
    fn sort_orders() {
        let (data, _) = sample();
        let mut out = ViewTasks::default();
        let today = date("2026-01-03");

        data.collect_view(View::All, "", today, SortOrder::Alphabetical, &mut out);
        assert_eq!(titles(&data, &out.primary), ["Apple", "banana", "cherry"]);

        data.collect_view(View::All, "", today, SortOrder::Importance, &mut out);
        assert_eq!(titles(&data, &out.primary), ["Apple", "cherry", "banana"]);

        data.collect_view(View::All, "", today, SortOrder::DueDate, &mut out);
        assert_eq!(titles(&data, &out.primary), ["cherry", "Apple", "banana"]);
    }

    #[test]
    fn next_after_fixed_steps() {
        let monday = date("2026-01-05");
        let every_three = Recurrence::EveryDays(NonZeroU16::new(3).expect("non-zero"));

        // Finished early: exactly one step on.
        assert_eq!(
            Recurrence::Daily.next_after(monday, date("2026-01-01")),
            Some(date("2026-01-06"))
        );
        // Finished on the day.
        assert_eq!(
            Recurrence::Weekly.next_after(monday, monday),
            Some(date("2026-01-12"))
        );
        // Finished late: the first date in the series after today, keeping the weekday.
        assert_eq!(
            Recurrence::Weekly.next_after(monday, date("2026-01-14")),
            Some(date("2026-01-19"))
        );
        assert_eq!(
            Recurrence::Daily.next_after(monday, date("2026-01-20")),
            Some(date("2026-01-21"))
        );
        assert_eq!(
            every_three.next_after(monday, date("2026-01-09")),
            Some(date("2026-01-11"))
        );
    }

    #[test]
    fn next_after_weekdays_skips_weekend() {
        let friday = date("2026-01-09");

        assert_eq!(
            Recurrence::Weekdays.next_after(friday, friday),
            Some(date("2026-01-12"))
        );
        assert_eq!(
            Recurrence::Weekdays.next_after(friday, date("2026-01-10")),
            Some(date("2026-01-12"))
        );
    }

    #[test]
    fn next_after_calendar_units_keep_the_day() {
        let end_of_january = date("2026-01-31");
        let leap_day = date("2028-02-29");

        assert_eq!(
            Recurrence::Monthly.next_after(end_of_january, end_of_january),
            Some(date("2026-02-28"))
        );
        // Counted from the anchor, so the 31st comes back after a short month.
        assert_eq!(
            Recurrence::Monthly.next_after(end_of_january, date("2026-03-01")),
            Some(date("2026-03-31"))
        );
        assert_eq!(
            Recurrence::Yearly.next_after(leap_day, leap_day),
            Some(date("2029-02-28"))
        );
        assert_eq!(
            Recurrence::Yearly.next_after(leap_day, date("2031-06-01")),
            Some(date("2032-02-29"))
        );
    }

    #[test]
    fn next_after_ends_at_the_calendar_limit() {
        let last_day = date("9999-12-31");

        assert_eq!(Recurrence::Daily.next_after(last_day, last_day), None);
        assert_eq!(Recurrence::Monthly.next_after(last_day, last_day), None);
        assert_eq!(Recurrence::Weekdays.next_after(last_day, last_day), None);
    }

    #[test]
    fn completing_a_repeating_task_adds_the_next_one() {
        let (mut data, work) = sample();
        let today = date("2026-01-06");
        let now = Timestamp::from_second(100).expect("valid timestamp");
        let task = &mut data.tasks_mut()[1];
        let id = task.id();
        task.recurrence = Some(Recurrence::Weekly);
        task.notes = "bring bags".to_owned();
        task.steps = vec![Step {
            title: "list".to_owned(),
            done: true,
        }];

        let next_id = data
            .set_task_done(id, true, now, today)
            .expect("task exists")
            .expect("repeats");

        let finished = &data.tasks()[data.task_index(id).expect("still there")];
        assert!(finished.is_done());
        assert_eq!(finished.recurrence, None);
        let next = &data.tasks()[data.task_index(next_id).expect("added")];
        assert_eq!(next.title, "Apple");
        assert_eq!(next.list_id(), work);
        assert_eq!(next.notes, "bring bags");
        assert!(next.important && !next.is_done());
        assert_eq!(next.due, Some(date("2026-01-12")));
        assert_eq!(next.recurrence, Some(Recurrence::Weekly));
        assert!(next.steps.iter().all(|step| !step.done));
    }

    #[test]
    fn reopening_and_completing_again_adds_no_second_copy() {
        let (mut data, _) = sample();
        let today = date("2026-01-06");
        let id = data.tasks()[0].id();
        data.tasks_mut()[0].recurrence = Some(Recurrence::Daily);
        let now = Timestamp::UNIX_EPOCH;

        let first = data.set_task_done(id, true, now, today);
        let reopened = data.set_task_done(id, false, now, today);
        let again = data.set_task_done(id, true, now, today);

        assert!(matches!(first, Ok(Some(_))));
        assert_eq!(reopened, Ok(None));
        assert_eq!(again, Ok(None));
        assert_eq!(data.tasks().len(), 5);
        assert_eq!(
            data.set_task_done(TaskId(999), true, now, today),
            Err(ModelError::TaskNotFound(TaskId(999)))
        );
    }

    #[test]
    fn repeating_task_without_due_date_counts_from_today() {
        let mut data = TodoData::default();
        let inbox = data.inbox();
        let task = data
            .add_task(inbox, "Water plants", Timestamp::UNIX_EPOCH)
            .expect("inbox exists");
        task.recurrence = Some(Recurrence::Daily);
        let id = task.id();

        let next = data
            .set_task_done(id, true, Timestamp::UNIX_EPOCH, date("2026-03-10"))
            .expect("task exists")
            .expect("repeats");

        let next = &data.tasks()[data.task_index(next).expect("added")];
        assert_eq!(next.due, Some(date("2026-03-11")));
    }

    fn date_time(text: &str) -> DateTime {
        text.parse().expect("valid test date and time")
    }

    #[test]
    fn due_reminders_fire_once_for_open_tasks_only() {
        let (mut data, _) = sample();
        let tasks = data.tasks_mut();
        tasks[0].reminder = Some(Reminder::new(date_time("2026-01-03T09:00")));
        tasks[1].reminder = Some(Reminder::new(date_time("2026-01-03T18:00")));
        tasks[3].reminder = Some(Reminder::new(date_time("2026-01-01T09:00")));

        assert_eq!(data.next_reminder(), Some(date_time("2026-01-03T09:00")));
        let early = data.take_due_reminders(date_time("2026-01-03T08:59"));
        let first = data.take_due_reminders(date_time("2026-01-03T12:00"));
        let again = data.take_due_reminders(date_time("2026-01-03T12:00"));

        assert!(early.is_empty());
        assert_eq!(first, [0], "the done task's reminder is skipped");
        assert!(again.is_empty());
        assert_eq!(data.next_reminder(), Some(date_time("2026-01-03T18:00")));
    }

    #[test]
    fn repeating_task_reminder_moves_with_the_due_date() {
        let (mut data, _) = sample();
        let task = &mut data.tasks_mut()[1];
        let id = task.id();
        task.recurrence = Some(Recurrence::Weekly);
        task.reminder = Some(Reminder {
            at: date_time("2026-01-05T08:30"),
            notified: true,
        });

        let next = data
            .set_task_done(id, true, Timestamp::UNIX_EPOCH, date("2026-01-05"))
            .expect("task exists")
            .expect("repeats");

        let next = &data.tasks()[data.task_index(next).expect("added")];
        assert_eq!(
            next.reminder,
            Some(Reminder::new(date_time("2026-01-12T08:30")))
        );
    }

    #[test]
    fn recurrence_labels() {
        let custom = Recurrence::EveryDays(NonZeroU16::new(10).expect("non-zero"));

        assert_eq!(custom.label(), "Every 10 days");
        assert!(matches!(Recurrence::Daily.label(), Cow::Borrowed("Daily")));
    }

    #[test]
    fn manual_order_starts_newest_first() {
        let (data, _) = sample();
        let mut manual = ViewTasks::default();
        let mut created = ViewTasks::default();
        let today = date("2026-01-03");

        data.collect_view(View::All, "", today, SortOrder::Manual, &mut manual);
        data.collect_view(View::All, "", today, SortOrder::Created, &mut created);

        assert_eq!(manual, created);
    }

    /// Titles of the open tasks in `view`, in manual order, plus their indices.
    fn manual_rows(data: &TodoData, view: View) -> (Vec<String>, Vec<usize>) {
        let mut out = ViewTasks::default();
        data.collect_view(view, "", date("2026-01-03"), SortOrder::Manual, &mut out);
        (titles(data, &out.primary), out.primary)
    }

    #[test]
    fn move_shown_task_down_and_up() {
        let (mut data, _) = sample();
        let (before, rows) = manual_rows(&data, View::All);
        assert_eq!(before, ["cherry", "Apple", "banana"]);

        data.move_shown_task(&rows, 0, 2).expect("rows exist");
        let (after_down, rows) = manual_rows(&data, View::All);
        data.move_shown_task(&rows, 2, 0).expect("rows exist");

        assert_eq!(after_down, ["Apple", "banana", "cherry"]);
        assert_eq!(manual_rows(&data, View::All).0, before);
    }

    #[test]
    fn move_in_one_list_keeps_order_elsewhere() {
        let (mut data, work) = sample();
        let (_, rows) = manual_rows(&data, View::List(work));

        data.move_shown_task(&rows, 0, 1).expect("rows exist");

        assert_eq!(manual_rows(&data, View::List(work)).0, ["Apple", "cherry"]);
        assert_eq!(
            manual_rows(&data, View::All).0,
            ["Apple", "cherry", "banana"]
        );
    }

    #[test]
    fn new_task_goes_on_top_after_reordering() {
        let (mut data, _) = sample();
        let (_, rows) = manual_rows(&data, View::All);
        data.move_shown_task(&rows, 2, 0).expect("rows exist");

        let inbox = data.inbox();
        data.add_task(inbox, "fig", Timestamp::UNIX_EPOCH)
            .expect("inbox exists");

        assert_eq!(manual_rows(&data, View::All).0[0], "fig");
    }

    #[test]
    fn move_shown_task_out_of_range_fails() {
        let (mut data, _) = sample();
        let before = data.clone();

        assert_eq!(
            data.move_shown_task(&[0, 1], 0, 2),
            Err(ModelError::MoveOutOfRange)
        );
        assert_eq!(
            data.move_shown_task(&[0, 99], 0, 1),
            Err(ModelError::MoveOutOfRange)
        );
        assert_eq!(data, before);
    }

    #[test]
    fn each_view_keeps_its_own_sort() {
        let (mut data, work) = sample();

        data.set_sort(View::List(work), SortOrder::Alphabetical)
            .expect("list exists");
        data.set_sort(View::MyDay, SortOrder::Importance)
            .expect("smart views always exist");

        assert_eq!(data.sort_for(View::List(work)), SortOrder::Alphabetical);
        assert_eq!(data.sort_for(View::List(data.inbox())), SortOrder::Manual);
        assert_eq!(data.sort_for(View::MyDay), SortOrder::Importance);
        assert_eq!(data.sort_for(View::All), SortOrder::Manual);
        assert_eq!(data.sort_for(View::Planned), SortOrder::DueDate);
        assert_eq!(
            data.set_sort(View::List(ListId(999)), SortOrder::Created),
            Err(ModelError::ListNotFound(ListId(999)))
        );
    }

    #[test]
    fn format_1_file_is_migrated() {
        let (data, _) = sample();
        let mut json = serde_json::to_value(&data).expect("serialize");
        json["format_version"] = 1.into();
        json["settings"]["sort"] = "Alphabetical".into();
        let settings = json["settings"].as_object_mut().expect("settings object");
        settings.remove("view_sorts");
        for item in json["lists"].as_array_mut().expect("lists array") {
            item.as_object_mut().expect("list object").remove("sort");
        }
        for item in json["tasks"].as_array_mut().expect("tasks array") {
            item.as_object_mut()
                .expect("task object")
                .remove("position");
        }
        let mut migrated: TodoData = serde_json::from_value(json).expect("format 1 parses");

        migrated.normalize();

        assert_eq!(migrated.format_version(), FORMAT_VERSION);
        assert_eq!(
            manual_rows(&migrated, View::All).0,
            ["cherry", "Apple", "banana"],
            "manual order starts out newest first"
        );
        // Format 4 gave the list a new id.
        let work = migrated
            .lists()
            .iter()
            .find(|list| list.name == "Work")
            .expect("list kept")
            .id();
        assert_eq!(migrated.sort_for(View::List(work)), SortOrder::Alphabetical);
        assert_eq!(migrated.sort_for(View::All), SortOrder::Alphabetical);
        assert_eq!(migrated.sort_for(View::Planned), SortOrder::DueDate);
        assert!(
            migrated
                .tasks()
                .iter()
                .all(|task| migrated.list_index(task.list_id()).is_some()),
            "tasks follow their list to its new id"
        );
        let saved = serde_json::to_value(&migrated).expect("serialize");
        assert!(
            saved["settings"].get("sort").is_none(),
            "old field is not written back"
        );
    }

    #[test]
    fn counts_open_tasks_per_view() {
        let (data, work) = sample();
        let mut counts = ViewCounts::default();

        data.count_views(date("2026-01-03"), &mut counts);

        assert_eq!(counts.all, 3);
        assert_eq!(counts.completed, 1);
        assert_eq!(counts.my_day, 1);
        assert_eq!(counts.important, 1);
        assert_eq!(counts.planned, 2);
        assert_eq!(counts.get(View::List(data.inbox()), &data), 1);
        assert_eq!(counts.get(View::List(work), &data), 2);
    }

    #[test]
    fn normalize_repairs_orphans() {
        let (mut data, work) = sample();
        data.lists.retain(|list| list.id != work);

        data.normalize();

        assert!(
            data.tasks()
                .iter()
                .all(|task| task.list_id() == data.inbox())
        );
    }

    #[test]
    fn normalize_recreates_missing_inbox() {
        let mut data = TodoData::default();
        data.lists.clear();

        data.normalize();

        assert_eq!(data.list_name(data.inbox()), Some(INBOX_NAME));
    }

    #[test]
    fn alphabetical_sort_handles_long_prefixes_ties_and_unicode() {
        let mut data = TodoData::default();
        let inbox = data.inbox();
        for title in [
            "groceries: milk",
            "Groceries: bread",
            "groceries",
            "Écrire",
            "écrire",
            "zebra",
        ] {
            data.add_task(inbox, title, Timestamp::UNIX_EPOCH)
                .expect("inbox exists");
        }
        let mut out = ViewTasks::default();

        data.collect_view(
            View::All,
            "",
            date("2026-01-03"),
            SortOrder::Alphabetical,
            &mut out,
        );

        // Equal lowercased titles keep newest first ("écrire" was added after "Écrire").
        assert_eq!(
            titles(&data, &out.primary),
            [
                "groceries",
                "Groceries: bread",
                "groceries: milk",
                "zebra",
                "écrire",
                "Écrire"
            ]
        );
    }

    #[test]
    fn key_prefix_orders_like_bytes() {
        let keys: [&[u8]; 5] = [b"", b"a", b"ab", b"abcdefgh", b"abcdefghz"];

        let prefixes: Vec<u64> = keys.iter().map(|key| key_prefix(key)).collect();

        assert!(prefixes.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(prefixes[3], prefixes[4], "only 8 bytes are packed");
    }

    #[test]
    fn view_counts_for_unknown_list_is_zero() {
        let (data, _) = sample();
        let mut counts = ViewCounts::default();
        data.count_views(date("2026-01-03"), &mut counts);

        let count = counts.get(View::List(ListId(999)), &data);

        assert_eq!(count, 0);
    }

    #[test]
    fn sort_labels_are_unique() {
        let mut labels: Vec<_> = SortOrder::ALL.iter().map(|sort| sort.label()).collect();

        labels.sort_unstable();
        labels.dedup();

        assert_eq!(labels.len(), SortOrder::ALL.len());
    }

    #[test]
    fn contains_ignore_case_handles_ascii_and_unicode() {
        assert!(contains_ignore_case("Buy MILK", "milk"));
        assert!(!contains_ignore_case("Buy bread", "milk"));
        assert!(contains_ignore_case("anything", ""));
        assert!(contains_ignore_case("Straße ÜBER", "über"));
        assert!(!contains_ignore_case("ab", "abc"));
    }
}
