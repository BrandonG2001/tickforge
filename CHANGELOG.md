# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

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
