# Tickforge

A fast, local-first desktop to-do app written in Rust, built as a replacement for
Microsoft To Do. Your tasks live in JSON files on your own computers and sync through any
shared folder. There's no account, no cloud service, and no telemetry.

Runs on Windows x64 and Linux (x64 and ARM64).

## Features

- **Smart lists**
  - **My Day** for today's focus. It resets every day.
  - **Important**: tasks you've starred.
  - **Planned**: tasks with a due date, soonest first by default.
  - **All**: every task.
  - **Completed**: finished tasks.
- **Your own lists**: add, rename, and delete them. Right-click a list for options. The built-in
  **Tasks** list can't be deleted.
- **Tasks** can have:
  - steps (sub-items)
  - notes
  - a due date, picked from a calendar or with the Today / Tomorrow / Next week shortcuts
  - an importance star
  - a place in My Day
  - a repeat: daily, weekdays, weekly, monthly, yearly, or every N days. Completing a repeating
    task adds the next one, with its steps unticked, due on the next date after today.
  - a reminder at a date and time, shown as a desktop notification. A repeating task's reminder
    moves along with its due date.
- **Keeps running in the tray**: closing the window hides it to a tray icon so reminders still
  fire. Click the icon or pick **Open Tickforge** to bring the window back, and **Quit** to exit.
  Untick **Keep running in tray** to make closing the window quit instead. Reminders missed while
  Tickforge wasn't running are shown when it next starts. On GNOME, the tray icon needs the
  AppIndicator extension (installed by default on Ubuntu); without a tray, closing quits.
- If a task's due date has passed, the date shows in red.
- When you add a task from a smart list, it gets that list's property. For example, a task added
  in My Day goes into My Day.
- **Search** looks through task titles, notes, and steps in every list.
- **Sort** each list and smart list on its own: manual, creation date, due date, importance, or
  title. In **Manual** order (the default), drag tasks up and down to put them in your own order;
  new tasks go on top.
- **Themes**: Dark (the default), Light, Dark blue, and Gray.
- **Zoom** with **Ctrl + mouse wheel**, or **Ctrl + Plus / Ctrl + Minus**. The app remembers your
  zoom level.
- **Safe saving**: the app saves automatically less than a second after each change, and again
  when you close it.
  - Each save writes a temporary file first and then swaps it into place, so a crash can't
    corrupt your data.
  - If the data file is ever unreadable, the app renames it and keeps it as a backup instead of
    overwriting it.
- **Sync between computers** through a shared folder (Syncthing, Dropbox, OneDrive), merging
  edits field by field. See
  [Using Tickforge on several computers](#using-tickforge-on-several-computers).

## Keyboard shortcuts

| Keys                     | Action               |
| ------------------------ | -------------------- |
| Ctrl+N                   | Focus "Add a task"   |
| Ctrl+F                   | Focus search         |
| Ctrl+Z                   | Undo the last task delete (for 8 seconds) |
| Enter                    | Add the task / step / list being typed |
| Ctrl + wheel, Ctrl +/-   | Zoom in / out        |
| Ctrl+0                   | Reset zoom           |

## Where your data is stored

| Mode     | Folder |
| -------- | ------ |
| Windows  | `%APPDATA%\tickforge\data` |
| Linux    | `~/.local/share/tickforge` |
| Portable | `data` next to the executable |

Each computer saves its tasks in its own file in that folder, named after the computer's
device id: `todo.<16 hex digits>.json`. The id is made the first time Tickforge starts and
kept outside the data folder, so a sync tool never copies it:

| System  | Device id file |
| ------- | -------------- |
| Windows | `%LOCALAPPDATA%\tickforge\data\device-id` |
| Linux   | `~/.local/state/tickforge/device-id` |

**Portable mode** is on whenever a file named `portable` is in the same folder as the
executable. In that mode, your data is stored next to the app, which is handy for a USB stick or
a synced folder.

To back up your tasks, copy the data folder.

Tickforge 0.3 and earlier kept everything in one `todo.json`. On first start, Tickforge reads
that file into the new one and never changes it again, so you can delete it once every computer
runs the new version.

### Using Tickforge on several computers

Tickforge syncs through any folder that a sync tool (Syncthing, Dropbox, OneDrive, Nextcloud)
keeps in step between your computers. There's no server and no account.

1. Put Tickforge in portable mode inside the synced folder, or point the sync tool at the data
   folder above.
2. Start Tickforge on each computer.

Each computer writes only its own file, so the sync tool never has two versions of one file.
Tickforge reads the other computers' files as soon as the sync tool brings them in, and merges
them field by field:

- Edits to different parts of a task both survive. If you rename a task on your laptop and set
  its due date on your desktop, you get both.
- If the same field was changed on both computers before they synced, the later edit wins.
- A task deleted on one computer is deleted on the others, even if it was edited there in the
  meantime. Undoing the delete brings it back everywhere.
- A task added to a list that another computer deleted moves to **Tasks**.
- Theme, zoom and the smart lists' sort orders stay separate on each computer. The sort order
  of your own lists is shared.

Clocks don't need to agree. A computer whose clock runs ahead can't keep winning, because a new
edit always beats the value it replaces.

If one computer runs a newer Tickforge with a newer data format, the others show a message and
leave its tasks out until they are updated too.

## Importing from Microsoft To Do

1. Export your tasks with [`scripts/export-ms-todo.ps1`](scripts/export-ms-todo.ps1). It needs
   PowerShell 7.5 or later on Windows or Linux, and Microsoft's Graph sign-in module, installed
   once with `Install-Module Microsoft.Graph.Authentication -Scope CurrentUser`. Run
   `./export-ms-todo.ps1`, sign in when the browser opens (read-only access to your tasks), and
   it saves `ms-todo-export.json`.
2. In Tickforge, click **Import from Microsoft To Do...** at the bottom of the sidebar and pick
   that file.

Your To Do "Tasks" list goes into Tickforge's Tasks list; every other list is created new.
Titles, notes, steps, importance, due dates, completion, reminders and most repeats come across.
Repeats that Tickforge can't express (such as "the second Tuesday of every month") are left
off, and the import message says how many. "Flagged email" is skipped. Reminders already in the
past don't go off again.

A tasks page saved straight from Graph Explorer (`GET /me/todo/lists/{id}/tasks`) also works;
its tasks go into a new list named after the file.

## Adding Tickforge to the Linux application menu

The Linux release archive runs as-is in portable mode. To add Tickforge, with its icon, to the
GNOME or KDE application menu instead, run `./install.sh` from the unpacked folder. It installs
for your user only (no root): the app goes to `~/.local/bin` and keeps its data in
`~/.local/share/tickforge`. `./install.sh --uninstall` removes it again and keeps your tasks.

## Building

You need Rust 1.95 or newer.

```sh
cargo build --release          # binary in target/release/
cargo test                     # unit, GUI (egui_kittest) and doc tests
cargo bench                    # performance benchmarks (Criterion)
cargo clippy --all-targets -- -D warnings
```

The GUI tests drive the real app headlessly through its accessibility tree, so they need no
display and also catch controls that screen readers can't name.

GitHub Actions runs formatting, Clippy, tests, docs, and a benchmark build on Windows x64,
Linux x64, and Linux ARM64 for every push and pull request. Any warning fails the build.

### Performance

`cargo bench` times the queries the UI runs when the data, view, sort, or search changes, and
the work done for sync. The benchmarks use 10,000 tasks, far more than most people have. Each
has a budget of 1 ms, a small part of one 60 Hz frame (16.7 ms). Results are cached between
changes, so a normal frame doesn't run these queries at all.

| Benchmark (10,000 tasks)        | Time    |
| ------------------------------- | ------- |
| View, newest first              | 9 µs    |
| View, manual order              | 21 µs   |
| View, alphabetical              | 0.56 ms |
| Planned view (by due date)      | 88 µs   |
| One list, by importance         | 12 µs   |
| Search across all tasks         | 0.35 ms |
| Sidebar counts                  | 33 µs   |
| Next reminder to wait for       | 10 µs   |
| Save: stamp one edit            | 0.18 ms |
| Save: stamp one new task        | 0.26 ms |
| Merge a file with one edit      | 0.19 ms |
| Merge a file with one new task  | 0.26 ms |

Saving and merging don't run every frame: saving runs at most about once a second while you
edit, and merging runs when a sync tool brings in another computer's file.

These were measured on the development machine (Windows x64).

### App icon

The icon is in `assets/`. The build script (`build.rs`) embeds `icon.ico` into the Windows
`.exe`, and the app sets `icon.png` as the window and taskbar icon on every platform.

### Linux build dependencies

On Debian or Ubuntu, install the windowing and graphics development libraries first:

```sh
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev \
    libxi-dev libgl1-mesa-dev
```

ARM64 Linux, such as a Raspberry Pi 4 or 5, builds the same way. Run `cargo build --release`
on the device itself.

### Making a release

1. Move the `[Unreleased]` section of `CHANGELOG.md` under a new version heading, and set the
   same `version` in `Cargo.toml`.
2. Commit, then tag and push: `git tag v0.2.0 && git push origin v0.2.0`.

The release workflow then builds portable archives for Windows x64, Linux x64, and Linux ARM64
and publishes them as a GitHub release, using that version's changelog section as the notes.
It stops if the tag doesn't match `Cargo.toml` or the changelog has no section for it.

To make a portable build by hand, copy `target/release/tickforge` (on Windows,
`tickforge.exe`) into an empty folder next to an empty file named `portable`.

## Project layout

```
scripts/         export-ms-todo.ps1: saves Microsoft To Do data for importing
assets/          app icon (PNG for the window, ICO for the Windows exe), Linux menu entry
                 (tickforge.desktop) and its installer (install-linux.sh)
benches/
  model.rs       Criterion benchmarks for view building, counts, search, and sync
build.rs         embeds the icon into the Windows executable
src/
  main.rs        window setup and icon
  lib.rs         module list
  model.rs       tasks, lists, views, sorting, search, repeats, reminders (pure logic)
  model/
    sync.rs      per-field stamps, deletions and merging for device sync
  store.rs       per-device JSON files, atomic save, device id, portable mode
  import.rs      Microsoft To Do (Graph JSON) import
  notifier.rs    desktop notifications for reminders
  tray.rs        tray icon with Open / Quit
  watcher.rs     notices other devices' files arriving in the data folder
  theme.rs       colour themes
  widgets.rs     star toggle, sidebar rows, friendly dates
  app.rs         app state, caching, saving, merging, zoom, reminders
  app/
    sidebar.rs   search box, smart views, lists
    tasks.rs     task list pane
    details.rs   task editor panel
```

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT License](LICENSE-MIT),
at your option.
