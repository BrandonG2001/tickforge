# Tickforge

A fast, local-first desktop to-do app written in Rust, built as a replacement for
Microsoft To Do. Your tasks live in one JSON file on your own machine. There's no account,
no cloud service, and no telemetry.

Runs on Windows x64 and Linux (x64 and ARM64).

## Features

- **Smart lists**
  - **My Day** for today's focus. It resets every day.
  - **Important**: tasks you've starred.
  - **Planned**: tasks with a due date, soonest first.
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
- If a task's due date has passed, the date shows in red.
- When you add a task from a smart list, it gets that list's property. For example, a task added
  in My Day goes into My Day.
- **Search** looks through task titles, notes, and steps in every list.
- **Sort** by creation date, due date, importance, or title.
- **Themes**: Dark (the default), Light, Dark blue, and Gray.
- **Zoom** with **Ctrl + mouse wheel**, or **Ctrl + Plus / Ctrl + Minus**. The app remembers your
  zoom level.
- **Safe saving**: the app saves automatically less than a second after each change, and again
  when you close it.
  - Each save writes a temporary file first and then swaps it into place, so a crash can't
    corrupt your data.
  - If the data file is ever unreadable, the app renames it and keeps it as a backup instead of
    overwriting it.

## Keyboard shortcuts

| Keys                     | Action               |
| ------------------------ | -------------------- |
| Ctrl+N                   | Focus "Add a task"   |
| Ctrl+F                   | Focus search         |
| Enter                    | Add the task / step / list being typed |
| Ctrl + wheel, Ctrl +/-   | Zoom in / out        |
| Ctrl+0                   | Reset zoom           |

## Where your data is stored

| Mode     | Location |
| -------- | -------- |
| Windows  | `%APPDATA%\tickforge\data\todo.json` |
| Linux    | `~/.local/share/tickforge/todo.json` |
| Portable | `data/todo.json` next to the executable |

**Portable mode** is on whenever a file named `portable` is in the same folder as the
executable. In that mode, your data is stored next to the app, which is handy for a USB stick or
a synced folder.

To back up your tasks, copy `todo.json`.

## Building

You need Rust 1.95 or newer.

```sh
cargo build --release          # binary in target/release/
cargo test                     # unit tests
cargo clippy --all-targets -- -D warnings
```

### Linux build dependencies

On Debian or Ubuntu, install the windowing and graphics development libraries first:

```sh
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev \
    libxi-dev libgl1-mesa-dev
```

ARM64 Linux, such as a Raspberry Pi 4 or 5, builds the same way. Run `cargo build --release`
on the device itself.

### Making a portable release

1. Build the app with `cargo build --release`.
2. Copy `target/release/tickforge` (on Windows, `tickforge.exe`) into an empty folder.
3. Put an empty file named `portable` in the same folder.
4. Zip the folder.

## Project layout

```
src/
  main.rs        window setup
  lib.rs         module list
  model.rs       tasks, lists, views, sorting, search (pure logic, heavily tested)
  store.rs       JSON load / atomic save / portable-mode detection
  theme.rs       colour themes
  widgets.rs     star toggle, sidebar rows, friendly dates
  app.rs         app state, caching, saving, zoom
  app/
    sidebar.rs   search box, smart views, lists
    tasks.rs     task list pane
    details.rs   task editor panel
```

## Not yet supported

These Microsoft To Do features aren't implemented:

- reminders and notifications
- repeating tasks
- sync between devices
- importing from Microsoft To Do
