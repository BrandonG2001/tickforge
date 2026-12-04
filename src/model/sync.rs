//! Merging the copies of the data that several devices keep (data format 4).
//!
//! Each device writes only its own file into a shared folder that a sync tool (Syncthing,
//! Dropbox, OneDrive) copies between computers, and merges the other devices' files into its
//! own data. No two devices ever write the same file, so the sync tool never has a conflict.
//!
//! How a merge decides:
//!
//! * Every field of a task or list carries a [`Stamp`] saying when it last changed and on which
//!   device. For each field the newer stamp wins, so editing the title on one computer and the
//!   due date on another keeps both edits.
//! * Deleting an item leaves a [`Tombstone`]. It removes the item on every device, unless the
//!   item was restored (undo) after the delete.
//! * The UI never sets stamps. [`TodoData::stamp_changes`] compares the data with a snapshot
//!   taken at the last save or merge and stamps every field that differs.
//!
//! A merge gives the same result whichever order devices read each other's files in, and
//! merging the same file twice changes nothing, so every device ends up with the same data.

use std::cmp::Reverse;
use std::fmt;
use std::str::FromStr;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{ListId, Task, TaskId, TaskList, TodoData};

/// Low bits of every [`Stamp`] and every new id, which hold the device's tag. The bits above
/// count milliseconds since 1970 and last until the year 2527.
const TAG_BITS: u32 = 20;
/// Mask selecting the tag bits.
const TAG_MASK: u64 = (1 << TAG_BITS) - 1;
/// Largest millisecond count that fits above the tag bits.
const MAX_MILLIS: u64 = u64::MAX >> TAG_BITS;

/// Identifies one installation of Tickforge, and names its data file in the shared folder.
///
/// Written as 16 hexadecimal digits.
///
/// # Examples
///
/// ```
/// use tickforge::model::DeviceId;
///
/// let device: DeviceId = "00000000000000ff".parse()?;
/// assert_eq!(device.get(), 255);
/// assert_eq!(device.to_string(), "00000000000000ff");
/// # Ok::<(), tickforge::model::ParseDeviceIdError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DeviceId(u64);

impl DeviceId {
    /// Wrap a raw device number, normally a random one made on first start.
    ///
    /// # Arguments
    ///
    /// * `raw` - The device number
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw device number.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// The part of the device number stamped into edits and ids.
    fn tag(self) -> u64 {
        self.0 & TAG_MASK
    }
}

/// `Display` is Rust's `__str__`: it also gives the type a `.to_string()` method.
impl fmt::Display for DeviceId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:016x}", self.0)
    }
}

/// A device id that is not exactly 16 hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("a device id must be exactly 16 hexadecimal digits")]
pub struct ParseDeviceIdError;

/// `FromStr` is what `"...".parse::<DeviceId>()` calls.
impl FromStr for DeviceId {
    type Err = ParseDeviceIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // The digit check also rejects the `+` sign that `from_str_radix` would accept.
        if text.len() != 16 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ParseDeviceIdError);
        }
        u64::from_str_radix(text, 16)
            .map(Self)
            .map_err(|_| ParseDeviceIdError)
    }
}

/// When a field last changed and on which device: milliseconds since 1970 in the high bits and
/// the device's tag in the low bits, so comparing two stamps as numbers compares their times
/// and breaks ties between devices.
///
/// Zero means "never stamped" (data from before format 4, or not saved yet).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub(super) struct Stamp(u64);

impl Stamp {
    /// Stamp for a change made at `now` on the device with `tag`.
    ///
    /// The result is always newer than `previous`, even when `previous` came from a device
    /// whose clock runs ahead, so a local edit always beats the value it replaced.
    fn after(previous: Self, now: Timestamp, tag: u64) -> Self {
        // A clock set before 1970 counts as 1970 rather than wrapping around.
        let millis = u64::try_from(now.as_millisecond())
            .unwrap_or(0)
            .min(MAX_MILLIS);
        let past_previous = (previous.0 >> TAG_BITS).saturating_add(1).min(MAX_MILLIS);
        Self((millis.max(past_previous) << TAG_BITS) | tag)
    }
}

/// Per-field stamps of a [`Task`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct TaskStamps {
    /// When the task was created or last restored, which decides against a tombstone.
    alive: Stamp,
    list: Stamp,
    done: Stamp,
    position: Stamp,
    title: Stamp,
    notes: Stamp,
    important: Stamp,
    my_day: Stamp,
    due: Stamp,
    recurrence: Stamp,
    reminder: Stamp,
    steps: Stamp,
}

impl TaskStamps {
    /// Mutable references to every stamp. Destructuring names each field, so adding a field
    /// without listing it here is a compile error.
    fn all_mut(&mut self) -> [&mut Stamp; 12] {
        let Self {
            alive,
            list,
            done,
            position,
            title,
            notes,
            important,
            my_day,
            due,
            recurrence,
            reminder,
            steps,
        } = self;
        [
            alive, list, done, position, title, notes, important, my_day, due, recurrence,
            reminder, steps,
        ]
    }
}

/// Per-field stamps of a [`TaskList`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ListStamps {
    /// When the list was created or last restored, which decides against a tombstone.
    alive: Stamp,
    name: Stamp,
    sort: Stamp,
}

impl ListStamps {
    /// Mutable references to every stamp (see [`TaskStamps::all_mut`]).
    fn all_mut(&mut self) -> [&mut Stamp; 3] {
        let Self { alive, name, sort } = self;
        [alive, name, sort]
    }
}

/// Record that an item was deleted, kept so other devices delete it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Tombstone<Id> {
    id: Id,
    at: Stamp,
}

/// What stamping and merging need from tasks and lists.
trait Synced: Clone {
    /// The item's id type.
    type Id: Copy + Ord;

    /// The item's id.
    fn key(&self) -> Self::Id;

    /// When the item was created or last restored.
    fn alive(&self) -> Stamp;

    /// Mutable references to every stamp of the item.
    fn stamps_mut(&mut self) -> impl IntoIterator<Item = &mut Stamp>;

    /// Re-stamp each field that differs from `old`, returning whether any did.
    fn stamp_changes(&mut self, old: &Self, now: Timestamp, tag: u64) -> bool;

    /// Take each field whose stamp in `theirs` is newer, returning whether any was.
    fn take_newer(&mut self, theirs: &Self) -> bool;
}

/// Re-stamp a field whose value changed.
///
/// # Returns
///
/// Whether `value` differs from `old`
fn restamp<T: PartialEq>(value: &T, old: &T, stamp: &mut Stamp, now: Timestamp, tag: u64) -> bool {
    let changed = value != old;
    if changed {
        *stamp = Stamp::after(*stamp, now, tag);
    }
    changed
}

/// Raise `stamp` to `other` if `other` is newer.
///
/// # Returns
///
/// Whether `stamp` changed
fn raise(stamp: &mut Stamp, other: Stamp) -> bool {
    let newer = other > *stamp;
    if newer {
        *stamp = other;
    }
    newer
}

/// Replace a field with another device's value when that value is newer.
///
/// # Returns
///
/// Whether `theirs` was taken
fn take_if_newer<T: Clone>(ours: &mut T, our_stamp: &mut Stamp, theirs: &T, stamp: Stamp) -> bool {
    let newer = stamp > *our_stamp;
    if newer {
        // `clone_from` reuses `ours`' existing allocation (e.g. a `String`'s buffer).
        ours.clone_from(theirs);
        *our_stamp = stamp;
    }
    newer
}

impl Synced for Task {
    type Id = TaskId;

    fn key(&self) -> TaskId {
        self.id
    }

    fn alive(&self) -> Stamp {
        self.stamps.alive
    }

    fn stamps_mut(&mut self) -> impl IntoIterator<Item = &mut Stamp> {
        self.stamps.all_mut()
    }

    fn stamp_changes(&mut self, old: &Self, now: Timestamp, tag: u64) -> bool {
        // Borrowing `self.stamps` mutably while reading other fields of `self` is allowed
        // because they are different fields.
        let stamps = &mut self.stamps;
        // `|` rather than `||` so every field is checked, not just up to the first change.
        restamp(&self.list_id, &old.list_id, &mut stamps.list, now, tag)
            | restamp(
                &self.completed_at,
                &old.completed_at,
                &mut stamps.done,
                now,
                tag,
            )
            | restamp(
                &self.position,
                &old.position,
                &mut stamps.position,
                now,
                tag,
            )
            | restamp(&self.title, &old.title, &mut stamps.title, now, tag)
            | restamp(&self.notes, &old.notes, &mut stamps.notes, now, tag)
            | restamp(
                &self.important,
                &old.important,
                &mut stamps.important,
                now,
                tag,
            )
            | restamp(&self.my_day, &old.my_day, &mut stamps.my_day, now, tag)
            | restamp(&self.due, &old.due, &mut stamps.due, now, tag)
            | restamp(
                &self.recurrence,
                &old.recurrence,
                &mut stamps.recurrence,
                now,
                tag,
            )
            | restamp(
                &self.reminder,
                &old.reminder,
                &mut stamps.reminder,
                now,
                tag,
            )
            | restamp(&self.steps, &old.steps, &mut stamps.steps, now, tag)
    }

    fn take_newer(&mut self, theirs: &Self) -> bool {
        let (ours, stamps) = (&mut self.stamps, &theirs.stamps);
        raise(&mut ours.alive, stamps.alive)
            | take_if_newer(
                &mut self.list_id,
                &mut ours.list,
                &theirs.list_id,
                stamps.list,
            )
            | take_if_newer(
                &mut self.completed_at,
                &mut ours.done,
                &theirs.completed_at,
                stamps.done,
            )
            | take_if_newer(
                &mut self.position,
                &mut ours.position,
                &theirs.position,
                stamps.position,
            )
            | take_if_newer(
                &mut self.title,
                &mut ours.title,
                &theirs.title,
                stamps.title,
            )
            | take_if_newer(
                &mut self.notes,
                &mut ours.notes,
                &theirs.notes,
                stamps.notes,
            )
            | take_if_newer(
                &mut self.important,
                &mut ours.important,
                &theirs.important,
                stamps.important,
            )
            | take_if_newer(
                &mut self.my_day,
                &mut ours.my_day,
                &theirs.my_day,
                stamps.my_day,
            )
            | take_if_newer(&mut self.due, &mut ours.due, &theirs.due, stamps.due)
            | take_if_newer(
                &mut self.recurrence,
                &mut ours.recurrence,
                &theirs.recurrence,
                stamps.recurrence,
            )
            | take_if_newer(
                &mut self.reminder,
                &mut ours.reminder,
                &theirs.reminder,
                stamps.reminder,
            )
            | take_if_newer(
                &mut self.steps,
                &mut ours.steps,
                &theirs.steps,
                stamps.steps,
            )
    }
}

impl Synced for TaskList {
    type Id = ListId;

    fn key(&self) -> ListId {
        self.id
    }

    fn alive(&self) -> Stamp {
        self.stamps.alive
    }

    fn stamps_mut(&mut self) -> impl IntoIterator<Item = &mut Stamp> {
        self.stamps.all_mut()
    }

    fn stamp_changes(&mut self, old: &Self, now: Timestamp, tag: u64) -> bool {
        let stamps = &mut self.stamps;
        restamp(&self.name, &old.name, &mut stamps.name, now, tag)
            | restamp(&self.sort, &old.sort, &mut stamps.sort, now, tag)
    }

    fn take_newer(&mut self, theirs: &Self) -> bool {
        let (ours, stamps) = (&mut self.stamps, &theirs.stamps);
        raise(&mut ours.alive, stamps.alive)
            | take_if_newer(&mut self.name, &mut ours.name, &theirs.name, stamps.name)
            | take_if_newer(&mut self.sort, &mut ours.sort, &theirs.sort, stamps.sort)
    }
}

/// Stamp the changes to one kind of item since `baseline`, adding tombstones for deletions,
/// and bring `baseline` up to date.
///
/// Both vectors are sorted by id, so one pass over each finds every change in O(n). The
/// baseline is updated where it is: only changed items are copied, and added or deleted ones
/// are inserted or removed.
///
/// # Returns
///
/// Whether anything changed
fn stamp_items<T: Synced>(
    items: &mut [T],
    tombstones: &mut Vec<Tombstone<T::Id>>,
    baseline: &mut Vec<T>,
    now: Timestamp,
    tag: u64,
) -> bool {
    let mut changed = false;
    let deleted = |old: &T| Tombstone {
        id: old.key(),
        at: Stamp::after(old.alive(), now, tag),
    };
    let mut removed = Vec::new();
    let mut added = Vec::new();
    // `next` walks the baseline alongside the items.
    let mut next = 0;
    for item in items.iter_mut() {
        // Baseline items with a smaller id are no longer in the data: they were deleted.
        while next < baseline.len() && baseline[next].key() < item.key() {
            removed.push(deleted(&baseline[next]));
            next += 1;
        }
        if next < baseline.len() && baseline[next].key() == item.key() {
            if item.stamp_changes(&baseline[next], now, tag) {
                changed = true;
                // `clone_from` reuses the old copy's allocations where it can.
                baseline[next].clone_from(item);
            }
            next += 1;
            continue;
        }
        // A new item, or one restored by undo, which must outlive its own tombstone.
        let previous = match tombstones.binary_search_by_key(&item.key(), |tomb| tomb.id) {
            Ok(index) => tombstones.remove(index).at,
            Err(_) => Stamp::default(),
        };
        let at = Stamp::after(previous, now, tag);
        item.stamps_mut().into_iter().for_each(|stamp| *stamp = at);
        added.push(item.clone());
        changed = true;
    }
    removed.extend(baseline[next..].iter().map(deleted));
    if !removed.is_empty() {
        // `removed` is in id order, so it can be binary searched.
        baseline.retain(|old| {
            removed
                .binary_search_by_key(&old.key(), |tomb| tomb.id)
                .is_err()
        });
    }
    if !added.is_empty() {
        baseline.extend(added);
        // New ids are the highest, so this usually finds the vector already sorted.
        baseline.sort_by_key(T::key);
    }
    if !removed.is_empty() {
        changed = true;
        tombstones.extend(removed);
        tombstones.sort_unstable_by_key(|tomb| tomb.id);
    }
    changed
}

/// Merge `theirs` into `ours`, both sorted by `key`, in place.
///
/// One pass over each side merges the shared items (O(n + m)). Items only they have are
/// appended and the vector re-sorted; Rust's stable sort finds the two sorted runs and merges
/// them in linear time.
///
/// # Arguments
///
/// * `ours` - Our items, updated to the merged items
/// * `theirs` - The other device's items
/// * `key` - Sort key of an item
/// * `combine` - Merges their copy of an item into ours; returns whether ours changed
/// * `keep` - Whether an item belongs in the result
///
/// # Returns
///
/// Whether `ours` changed
fn merge_sorted<T: Clone, K: Ord>(
    ours: &mut Vec<T>,
    theirs: &[T],
    key: impl Fn(&T) -> K,
    mut combine: impl FnMut(&mut T, &T) -> bool,
    keep: impl Fn(&T) -> bool,
) -> bool {
    let mut changed = false;
    let mut added = Vec::new();
    let mut their_items = theirs.iter().peekable();
    for item in ours.iter_mut() {
        // `peekable` lets the loop look at their next item without consuming it, and
        // `next_if` consumes it only when the condition holds.
        while let Some(new) = their_items.next_if(|new| key(new) < key(item)) {
            added.push(new);
        }
        if let Some(same) = their_items.next_if(|same| key(same) == key(item)) {
            changed |= combine(item, same);
        }
    }
    added.extend(their_items);

    let before = ours.len();
    ours.retain(|item| keep(item));
    changed |= ours.len() != before;
    let before = ours.len();
    ours.extend(added.into_iter().filter(|new| keep(new)).cloned());
    if ours.len() != before {
        changed = true;
        ours.sort_by_key(key);
    }
    changed
}

/// Merge another device's items and tombstones of one kind into ours.
///
/// # Returns
///
/// Whether anything of ours changed
fn merge_items<T: Synced>(
    ours: &mut Vec<T>,
    our_tombs: &mut Vec<Tombstone<T::Id>>,
    theirs: &[T],
    their_tombs: &[Tombstone<T::Id>],
) -> bool {
    let mut changed = merge_sorted(
        our_tombs,
        their_tombs,
        |tomb| tomb.id,
        |ours, theirs| raise(&mut ours.at, theirs.at),
        |_| true,
    );
    // An item survives unless it was deleted after it was last created or restored.
    let tombs = &*our_tombs;
    changed |= merge_sorted(ours, theirs, T::key, T::take_newer, |item| {
        match tombs.binary_search_by_key(&item.key(), |tomb| tomb.id) {
            Ok(index) => tombs[index].at <= item.alive(),
            Err(_) => true,
        }
    });
    // A tombstone older than the item it names was undone by a restore: drop it.
    our_tombs.retain(|tomb| ours.binary_search_by_key(&tomb.id, T::key).is_err());
    changed
}

/// FNV-1a hash: tiny, and unlike `std`'s hasher guaranteed to give the same result in every
/// build, which ids derived on different devices rely on.
fn stable_hash(parts: &[&[u8]]) -> u64 {
    parts
        .iter()
        .flat_map(|part| part.iter())
        .fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

/// Id built like a new id: `millis` in the high bits and a hash of `parts` in the tag bits.
fn derived_id(millis: u64, parts: &[&[u8]]) -> u64 {
    (millis.min(MAX_MILLIS) << TAG_BITS) | (stable_hash(parts) & TAG_MASK)
}

/// Turn `(new id, old id)` pairs, in old-id order, into unique new ids: equal new ids are
/// bumped by one in a fixed order, so every device that converts the same file gets the
/// same ids.
///
/// # Returns
///
/// The unique new ids, still in old-id order
fn unique_ids(mut pairs: Vec<(u64, u64)>) -> Vec<u64> {
    pairs.sort_unstable();
    for index in 1..pairs.len() {
        if pairs[index].0 <= pairs[index - 1].0 {
            pairs[index].0 = pairs[index - 1].0.saturating_add(1);
        }
    }
    // Back to old-id order, matching the items the old ids came from.
    pairs.sort_unstable_by_key(|&(_, old)| old);
    pairs.into_iter().map(|(new, _)| new).collect()
}

impl TodoData {
    /// Say which device this data lives on, so the edits and ids it makes are tagged with it.
    ///
    /// Data that was never stamped (from before format 4) gets the oldest possible stamp from
    /// this device: any real edit beats it, and when two devices bring in different versions
    /// of the same old file, every device picks the same winner.
    ///
    /// # Arguments
    ///
    /// * `device` - This installation's id
    pub fn set_device(&mut self, device: DeviceId) {
        self.device = device;
        let oldest = Stamp(device.tag());
        let unset = |stamp: &mut Stamp| {
            if *stamp == Stamp::default() {
                *stamp = oldest;
            }
        };
        for list in &mut self.lists {
            list.stamps_mut().into_iter().for_each(unset);
        }
        for task in &mut self.tasks {
            task.stamps_mut().into_iter().for_each(unset);
        }
    }

    /// Stamp every change made since `baseline`, the data as it was at the last save or merge,
    /// and bring `baseline` up to date.
    ///
    /// Call this before saving and before merging. Merge every other device's file into both
    /// the data and the baseline, so merged edits are not mistaken for local ones later.
    ///
    /// # Arguments
    ///
    /// * `baseline` - The data at the last save or merge; it becomes a copy of the data
    /// * `now` - Time of the changes
    ///
    /// # Returns
    ///
    /// Whether anything changed since `baseline`
    ///
    /// # Examples
    ///
    /// ```
    /// use jiff::Timestamp;
    /// use tickforge::model::TodoData;
    ///
    /// let mut data = TodoData::default();
    /// let mut baseline = data.clone();
    /// let inbox = data.inbox();
    /// data.add_task(inbox, "Buy milk", Timestamp::now())?;
    ///
    /// assert!(data.stamp_changes(&mut baseline, Timestamp::now()));
    /// assert_eq!(baseline.tasks(), data.tasks());
    /// assert!(!data.stamp_changes(&mut baseline, Timestamp::now()));
    /// # Ok::<(), tickforge::model::ModelError>(())
    /// ```
    pub fn stamp_changes(&mut self, baseline: &mut TodoData, now: Timestamp) -> bool {
        let tag = self.device.tag();
        // Both calls run (`|`, not `||`).
        let changed = stamp_items(
            &mut self.lists,
            &mut self.deleted_lists,
            &mut baseline.lists,
            now,
            tag,
        ) | stamp_items(
            &mut self.tasks,
            &mut self.deleted_tasks,
            &mut baseline.tasks,
            now,
            tag,
        );
        if changed {
            baseline.deleted_lists.clone_from(&self.deleted_lists);
            baseline.deleted_tasks.clone_from(&self.deleted_tasks);
        }
        changed
    }

    /// Merge another device's data into this one, field by field (see the module docs).
    ///
    /// Stamp local changes with [`Self::stamp_changes`] first, so they compete fairly.
    /// Settings are not merged: theme, zoom and smart-list sorts belong to each device.
    ///
    /// # Arguments
    ///
    /// * `other` - The other device's data
    ///
    /// # Returns
    ///
    /// Whether this data changed
    pub fn merge(&mut self, other: &TodoData) -> bool {
        let changed = merge_items(
            &mut self.lists,
            &mut self.deleted_lists,
            &other.lists,
            &other.deleted_lists,
        ) | merge_items(
            &mut self.tasks,
            &mut self.deleted_tasks,
            &other.tasks,
            &other.deleted_tasks,
        );
        if changed {
            // A task added on one device to a list deleted on another lands in the inbox.
            self.repair();
        }
        changed
    }

    /// Sort the tombstones by id, keeping only the newest one per id (for hand-edited files).
    pub(super) fn sort_tombstones(&mut self) {
        fn tidy<Id: Copy + Ord>(tombs: &mut Vec<Tombstone<Id>>) {
            tombs.sort_unstable_by_key(|tomb| (tomb.id, Reverse(tomb.at)));
            // Like Python's `itertools.groupby` keeping each group's first item.
            tombs.dedup_by_key(|tomb| tomb.id);
        }
        tidy(&mut self.deleted_lists);
        tidy(&mut self.deleted_tasks);
    }

    /// A new id: the current time in milliseconds tagged with this device, and always above
    /// every existing id, so new items keep the vectors sorted when appended.
    pub(super) fn new_id(&self) -> u64 {
        let newest = self
            .lists
            .last()
            .map(|list| list.id.0)
            .max(self.tasks.last().map(|task| task.id.0))
            .unwrap_or(0);
        Stamp::after(Stamp(newest), Timestamp::now(), self.device.tag()).0
    }

    /// Replace the counting ids of format 3 and earlier with ids that are unique across
    /// devices.
    ///
    /// The new ids depend only on the data, so devices that convert copies of the same synced
    /// file agree on them, while separate files that happen to reuse the same small numbers
    /// get different ids and merge without overwriting each other. A task's id keeps its
    /// creation time, so the "Created" order stays the same.
    pub(super) fn assign_sync_ids(&mut self) {
        let inbox = self.inbox;
        let list_ids = unique_ids(
            self.lists
                .iter()
                .map(|list| {
                    let old = list.id.0;
                    let new = if list.id == inbox {
                        old
                    } else {
                        derived_id(old, &[&old.to_le_bytes(), list.name.as_bytes()])
                    };
                    (new, old)
                })
                .collect(),
        );
        let task_ids = unique_ids(
            self.tasks
                .iter()
                .map(|task| {
                    let millis = u64::try_from(task.created_at.as_millisecond()).unwrap_or(0);
                    let created = task.created_at.as_nanosecond().to_le_bytes();
                    let old = task.id.0;
                    (derived_id(millis, &[&old.to_le_bytes(), &created]), old)
                })
                .collect(),
        );

        // `lists` is sorted by old id, so this table is too and can be binary searched.
        let renamed: Vec<(ListId, ListId)> = self
            .lists
            .iter()
            .zip(&list_ids)
            .map(|(list, &new)| (list.id, ListId(new)))
            .collect();
        for (list, &(_, new)) in self.lists.iter_mut().zip(&renamed) {
            list.id = new;
        }
        for (task, new) in self.tasks.iter_mut().zip(task_ids) {
            task.id = TaskId(new);
            if let Ok(index) = renamed.binary_search_by_key(&task.list_id, |&(old, _)| old) {
                task.list_id = renamed[index].1;
            }
        }
        if let Ok(index) = renamed.binary_search_by_key(&inbox, |&(old, _)| old) {
            self.inbox = renamed[index].1;
        }
        self.lists.sort_unstable_by_key(TaskList::id);
        self.tasks.sort_unstable_by_key(Task::id);
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::Date;

    use super::*;
    use crate::model::{SortOrder, View};

    /// A moment `seconds` after a fixed start time.
    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + seconds).expect("valid test time")
    }

    fn date(text: &str) -> Date {
        text.parse().expect("valid test date")
    }

    /// Two devices that start from the same saved data, each with its own baseline.
    struct Pair {
        laptop: TodoData,
        laptop_base: TodoData,
        desktop: TodoData,
        desktop_base: TodoData,
    }

    impl Pair {
        /// Both devices hold one task, "Report", saved and synced.
        fn new() -> (Self, TaskId) {
            let mut laptop = TodoData::default();
            laptop.set_device(DeviceId::new(1));
            let inbox = laptop.inbox();
            let id = laptop
                .add_task(inbox, "Report", at(0))
                .expect("inbox exists")
                .id();
            let mut pair = Self {
                laptop_base: TodoData::default(),
                desktop: TodoData::default(),
                desktop_base: TodoData::default(),
                laptop,
            };
            pair.desktop.set_device(DeviceId::new(2));
            pair.laptop_base.set_device(DeviceId::new(1));
            pair.desktop_base.set_device(DeviceId::new(2));
            pair.save_laptop(at(1));
            pair.sync();
            (pair, id)
        }

        fn save_laptop(&mut self, now: Timestamp) {
            self.laptop.stamp_changes(&mut self.laptop_base, now);
        }

        fn save_desktop(&mut self, now: Timestamp) {
            self.desktop.stamp_changes(&mut self.desktop_base, now);
        }

        /// Each device reads the other's file, merging it into its data and its baseline the
        /// way the app does.
        fn sync(&mut self) {
            let (laptop_file, desktop_file) = (self.laptop.clone(), self.desktop.clone());
            for (data, base, file) in [
                (&mut self.laptop, &mut self.laptop_base, &desktop_file),
                (&mut self.desktop, &mut self.desktop_base, &laptop_file),
            ] {
                data.merge(file);
                base.merge(file);
                assert_eq!(base.tasks(), data.tasks(), "baseline follows the merge");
                assert_eq!(base.lists(), data.lists(), "baseline follows the merge");
            }
        }

        fn laptop_task(&mut self, id: TaskId) -> &mut Task {
            let index = self.laptop.task_index(id).expect("task on laptop");
            &mut self.laptop.tasks_mut()[index]
        }

        fn desktop_task(&mut self, id: TaskId) -> &mut Task {
            let index = self.desktop.task_index(id).expect("task on desktop");
            &mut self.desktop.tasks_mut()[index]
        }

        /// Both devices hold the same tasks and lists.
        fn assert_converged(&self) {
            assert_eq!(self.laptop.tasks(), self.desktop.tasks());
            assert_eq!(self.laptop.lists(), self.desktop.lists());
        }
    }

    #[test]
    fn device_id_parses_only_sixteen_hex_digits() {
        assert_eq!("00000000000000ff".parse(), Ok(DeviceId::new(255)));
        assert_eq!("FFFFFFFFFFFFFFFF".parse(), Ok(DeviceId::new(u64::MAX)));
        assert_eq!("ff".parse::<DeviceId>(), Err(ParseDeviceIdError));
        assert_eq!(
            "+00000000000000f".parse::<DeviceId>(),
            Err(ParseDeviceIdError)
        );
        assert_eq!(
            "conflict-0000000".parse::<DeviceId>(),
            Err(ParseDeviceIdError)
        );
        assert_eq!(DeviceId::new(255).to_string(), "00000000000000ff");
    }

    #[test]
    fn stamp_after_beats_a_clock_that_runs_ahead() {
        let ahead = Stamp::after(Stamp::default(), at(3600), 2);

        let local = Stamp::after(ahead, at(0), 1);

        assert!(local > ahead);
        assert_eq!(local.0 & TAG_MASK, 1);
    }

    #[test]
    fn stamp_after_saturates_instead_of_overflowing() {
        let last = Stamp(u64::MAX);

        let next = Stamp::after(last, at(0), 3);

        assert_eq!(next.0 >> TAG_BITS, MAX_MILLIS);
    }

    #[test]
    fn edits_to_different_fields_both_survive() {
        let (mut pair, id) = Pair::new();
        pair.laptop_task(id).title = "Quarterly report".to_owned();
        pair.save_laptop(at(10));
        pair.desktop_task(id).due = Some(date("2027-01-15"));
        pair.save_desktop(at(20));

        pair.sync();

        let task = pair.laptop_task(id);
        assert_eq!(task.title, "Quarterly report");
        assert_eq!(task.due, Some(date("2027-01-15")));
        pair.assert_converged();
    }

    #[test]
    fn same_field_keeps_the_later_edit() {
        let (mut pair, id) = Pair::new();
        pair.desktop_task(id).notes = "later".to_owned();
        pair.save_desktop(at(20));
        pair.laptop_task(id).notes = "earlier".to_owned();
        pair.save_laptop(at(10));

        pair.sync();

        assert_eq!(pair.laptop_task(id).notes, "later");
        pair.assert_converged();
    }

    #[test]
    fn delete_beats_a_concurrent_edit() {
        let (mut pair, id) = Pair::new();
        pair.laptop.remove_task(id).expect("task exists");
        pair.save_laptop(at(10));
        pair.desktop_task(id).important = true;
        pair.save_desktop(at(20));

        pair.sync();

        assert_eq!(pair.laptop.task_index(id), None);
        assert_eq!(pair.desktop.task_index(id), None);
        pair.assert_converged();
    }

    #[test]
    fn undoing_a_delete_brings_the_task_back_everywhere() {
        let (mut pair, id) = Pair::new();
        let removed = pair.laptop.remove_task(id).expect("task exists");
        pair.save_laptop(at(10));
        pair.sync();
        assert_eq!(pair.desktop.task_index(id), None);

        pair.laptop.restore_task(removed).expect("list exists");
        pair.save_laptop(at(20));
        pair.sync();

        assert!(pair.desktop.task_index(id).is_some());
        assert!(pair.laptop.deleted_tasks.is_empty());
        pair.assert_converged();
    }

    #[test]
    fn new_tasks_from_both_devices_are_kept() {
        let (mut pair, _) = Pair::new();
        let inbox = pair.laptop.inbox();
        pair.laptop
            .add_task(inbox, "From laptop", at(10))
            .expect("inbox exists");
        pair.save_laptop(at(10));
        pair.desktop
            .add_task(inbox, "From desktop", at(10))
            .expect("inbox exists");
        pair.save_desktop(at(10));

        pair.sync();

        let mut titles: Vec<&str> = pair
            .laptop
            .tasks()
            .iter()
            .map(|t| t.title.as_str())
            .collect();
        titles.sort_unstable();
        assert_eq!(titles, ["From desktop", "From laptop", "Report"]);
        pair.assert_converged();
    }

    #[test]
    fn merging_again_changes_nothing() {
        let (mut pair, id) = Pair::new();
        pair.laptop_task(id).title = "Edited".to_owned();
        pair.save_laptop(at(10));
        let laptop_file = pair.laptop.clone();

        assert!(pair.desktop.merge(&laptop_file));
        assert!(!pair.desktop.merge(&laptop_file));
        let desktop_file = pair.desktop.clone();
        assert!(
            !pair.laptop.merge(&desktop_file),
            "no echo back to the laptop"
        );
    }

    #[test]
    fn merge_order_does_not_matter() {
        let (mut pair, id) = Pair::new();
        pair.laptop_task(id).title = "Laptop".to_owned();
        pair.save_laptop(at(10));
        pair.desktop_task(id).title = "Desktop".to_owned();
        pair.desktop_task(id).important = true;
        pair.save_desktop(at(10));
        let mut third = TodoData::default();
        third.set_device(DeviceId::new(3));

        let mut laptop_first = third.clone();
        laptop_first.merge(&pair.laptop);
        laptop_first.merge(&pair.desktop);
        let mut desktop_first = third;
        desktop_first.merge(&pair.desktop);
        desktop_first.merge(&pair.laptop);

        assert_eq!(laptop_first.tasks(), desktop_first.tasks());
    }

    #[test]
    fn list_deleted_on_one_device_keeps_tasks_added_on_another() {
        let (mut pair, _) = Pair::new();
        let work = pair.laptop.add_list("Work");
        pair.save_laptop(at(5));
        pair.sync();
        pair.laptop.remove_list(work).expect("list exists");
        pair.save_laptop(at(10));
        let added = pair
            .desktop
            .add_task(work, "Late addition", at(20))
            .expect("list exists on desktop")
            .id();
        pair.save_desktop(at(20));

        pair.sync();

        let inbox = pair.laptop.inbox();
        assert_eq!(pair.laptop.list_index(work), None);
        assert_eq!(pair.laptop_task(added).list_id(), inbox);
        assert_eq!(pair.desktop_task(added).list_id(), inbox);
    }

    #[test]
    fn list_rename_and_sort_merge_per_field() {
        let (mut pair, _) = Pair::new();
        let work = pair.laptop.add_list("Work");
        pair.save_laptop(at(5));
        pair.sync();
        let index = pair.laptop.list_index(work).expect("list exists");
        pair.laptop.lists[index].name = "Job".to_owned();
        pair.save_laptop(at(10));
        pair.desktop
            .set_sort(View::List(work), SortOrder::Alphabetical)
            .expect("list exists");
        pair.save_desktop(at(20));

        pair.sync();

        assert_eq!(pair.desktop.list_name(work), Some("Job"));
        assert_eq!(
            pair.laptop.sort_for(View::List(work)),
            SortOrder::Alphabetical
        );
        pair.assert_converged();
    }

    #[test]
    fn unsaved_edit_after_merging_a_future_stamp_still_wins() {
        let (mut pair, id) = Pair::new();
        // The desktop's clock runs an hour ahead.
        pair.desktop_task(id).title = "Desktop".to_owned();
        pair.save_desktop(at(3600));
        pair.sync();
        pair.laptop_task(id).title = "Laptop, later".to_owned();
        pair.save_laptop(at(60));

        pair.sync();

        assert_eq!(pair.desktop_task(id).title, "Laptop, later");
    }

    #[test]
    fn new_ids_stay_sorted_and_unique() {
        let mut data = TodoData::default();
        data.set_device(DeviceId::new(7));
        let inbox = data.inbox();

        let ids: Vec<u64> = (0..100)
            .map(|_| data.add_task(inbox, "t", at(0)).expect("inbox").id().0)
            .collect();

        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(ids.iter().all(|id| id & TAG_MASK == 7));
    }

    /// Format 3 data with the given titles in one extra list, ids counting from 2.
    fn format_3_data(titles: &[&str], created: Timestamp) -> TodoData {
        let mut data = TodoData::default();
        let list = ListId(2);
        data.lists.push(TaskList {
            id: list,
            name: "Work".to_owned(),
            sort: SortOrder::Manual,
            stamps: ListStamps::default(),
        });
        for (old_id, title) in (3..).zip(titles) {
            let task = data.add_task(list, title, created).expect("list exists");
            task.id = TaskId(old_id);
            task.position = old_id;
        }
        data
    }

    #[test]
    fn converting_the_same_file_twice_gives_the_same_ids() {
        let mut first = format_3_data(&["a", "b"], at(0));
        let mut second = first.clone();

        first.assign_sync_ids();
        second.assign_sync_ids();

        assert_eq!(first.tasks(), second.tasks());
        assert_eq!(first.lists(), second.lists());
        assert_eq!(first.inbox(), ListId(1));
    }

    #[test]
    fn separate_files_get_separate_ids() {
        let mut laptop = format_3_data(&["laptop task"], at(0));
        let mut desktop = format_3_data(&["desktop task"], at(1));
        desktop.lists[1].name = "Home".to_owned();

        laptop.assign_sync_ids();
        desktop.assign_sync_ids();
        laptop.set_device(DeviceId::new(1));
        desktop.set_device(DeviceId::new(2));
        laptop.merge(&desktop);

        assert_eq!(laptop.tasks().len(), 2);
        assert_eq!(laptop.lists().len(), 3);
        assert!(
            laptop
                .tasks()
                .iter()
                .all(|task| laptop.list_index(task.list_id()).is_some())
        );
    }

    #[test]
    fn converted_ids_are_unique_even_when_created_together() {
        let titles: Vec<String> = (0..2000).map(|index| format!("task {index}")).collect();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        let mut data = format_3_data(&titles, at(0));

        data.assign_sync_ids();

        assert!(
            data.tasks()
                .windows(2)
                .all(|pair| pair[0].id() < pair[1].id())
        );
        let list = data.lists()[1].id();
        assert!(data.tasks().iter().all(|task| task.list_id() == list));
    }
}
