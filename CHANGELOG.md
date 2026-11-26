# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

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
