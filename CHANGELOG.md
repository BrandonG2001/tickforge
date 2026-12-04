# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Sync between computers through any shared folder (Syncthing, Dropbox, OneDrive), with no
  server. Each computer writes only its own file, `todo.<device id>.json`, and merges the
  others' as soon as the sync tool brings them in. Merging is per field: edits to different
  parts of one task on two computers both survive, the later edit wins only when the same field
  changed on both, and deletions (and undoing them) carry over. Clocks don't need to agree.

### Changed

- Data format 4. Task and list ids are now unique across computers, every field records when it
  last changed, and deleted items are remembered so other computers delete them too. On first
  start, `todo.json` is read into this computer's new file and then left alone. Separate
  `todo.json` files from different computers can be brought together this way without
  overwriting each other. Releases before this one refuse format 4 files.
- Theme, zoom and the smart lists' sort orders stay per computer; your own lists' sort orders
  are shared.

### Removed

- Conflict copies (`todo.conflict-<n>.json`). Merging replaces them.

## [0.3.0] - 2026-12-03

### Added

- Undo for deleting a task: an "Undo" bar appears for 8 seconds after a delete, and Ctrl+Z
  (when no text box is focused) brings the task back with its steps and notes, in its old place.
- Manual order: a new "Manual (drag)" sort, now the default for new lists, where tasks can be
  dragged into your own order. New tasks go on top.
- Each list and smart list keeps its own sort order instead of one global setting.
- Linux desktop integration: the Linux release archive includes `tickforge.desktop`, the icon,
  and an `install.sh` that adds Tickforge to the application menu for the current user.

- Repeating tasks: daily, weekdays, weekly, monthly, yearly, or every N days. Completing one adds
  the next occurrence (steps unticked), due on the first date in the series after today, so an
  overdue task never comes back already overdue. Monthly tasks on the 31st return to the 31st
  after a short month.
- Reminders: give a task a date and time to get a desktop notification (D-Bus on Linux, a toast
  on Windows) and a banner in the app. Reminders missed while the app was closed are shown at the
  next start. A repeating task's reminder moves along with its due date.
- Tray icon: closing the window hides Tickforge to the tray so reminders keep firing; the tray
  menu has "Open Tickforge" and "Quit". A "Keep running in tray" checkbox turns this off. On
  Linux the tray talks D-Bus directly, so it needs no GTK or appindicator libraries.
- Import from Microsoft To Do: "Import from Microsoft To Do..." reads Microsoft Graph JSON
  (lists, tasks, steps, notes, importance, due dates, completion, reminders, and the repeats
  Tickforge can express). `scripts/export-ms-todo.ps1` saves that JSON for you.
- Reload on outside changes: when another program (such as a sync tool) changes `todo.json`,
  Tickforge reloads it. If you had unsaved edits, yours are kept and the other version is saved
  beside it as a conflict copy.

### Fixed

- The due-date button no longer shows an empty box where its calendar icon should be.

### Changed

- Data format 3 adds repeats and reminders, so files saved by this release are refused by
  earlier ones instead of losing them.
- Data format 2. Files from 0.2.0 and earlier upgrade automatically on first load: every list and
  smart list takes the old global sort (Planned stays by due date), and manual order starts as
  newest first, so nothing looks different until you drag a task. Once saved, the file can no
  longer be opened by 0.2.0, which refuses it with an "update Tickforge" message.
- The Planned list's sort can now be changed; it defaults to due date.

## [0.2.0] - 2026-11-25

### Added

- Dual MIT OR Apache-2.0 license (`LICENSE-MIT`, `LICENSE-APACHE`).
- Data files written by a newer release are refused with a clear "please update" message and
  left untouched, and saving is turned off for that session, so an older release can never
  drop data it doesn't understand.
- Release workflow: pushing a `v*` tag builds portable archives for Windows x64, Linux x64, and
  Linux ARM64 and publishes them as a GitHub release.
- CI job that checks the project still builds with the minimum supported Rust version (1.95).
- App icon, embedded in the Windows executable and used as the window and taskbar icon on all
  platforms.
- Headless GUI tests with `egui_kittest` covering adding tasks, keyboard shortcuts, smart-list
  behaviour, Ctrl+scroll zoom, themes, and the delete confirmation dialog.
- Criterion performance benchmarks with a 1 ms budget per query at 10,000 tasks.
- GitHub Actions CI on Windows x64, Linux x64, and Linux ARM64, with warnings treated as errors.

### Changed

- Alphabetical sorting is about 24 times faster (12.7 ms down to 0.56 ms for 10,000 tasks).
  Each title is now lowercased once instead of on every comparison.
- Sidebar rows with no count no longer allocate a string every frame.

### Fixed

- Screen readers can now name the Sort, Theme, and List dropdowns, the task checkboxes, the
  step checkboxes, and the importance star.

## [0.1.0] - 2026-11-25

### Added

- Desktop app built with egui for Windows and Linux (x64 and ARM64).
- Smart lists: My Day (resets daily), Important, Planned, All, and Completed, with counts.
- User lists that can be created, renamed, and deleted; the built-in Tasks list is permanent.
- Tasks with steps, notes, due dates (calendar picker and quick shortcuts), importance, and
  My Day membership; overdue dates are highlighted.
- Search across titles, notes, and steps in every list.
- Sorting by creation date, due date, importance, or title.
- Dark (default), Light, Dark blue, and Gray themes.
- Ctrl+scroll and Ctrl+Plus/Minus zoom, remembered between sessions.
- Automatic, atomic JSON saving with corrupt-file backup, plus a portable mode.
