//! Loading and saving [`TodoData`] as JSON.
//!
//! Saves are atomic: data is written to a temporary file, flushed to disk, then renamed over the
//! real file, so a crash or power loss mid-save can never leave a half-written data file.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use directories::ProjectDirs;
use jiff::Timestamp;
use serde::Deserialize;
use thiserror::Error;

use crate::model::{FORMAT_VERSION, TodoData};

/// File name of the data file.
const DATA_FILE: &str = "todo.json";

/// If a file with this name sits next to the executable, data is stored beside it in a `data`
/// folder instead of the per-user OS data directory (portable mode, e.g. on a USB stick).
pub const PORTABLE_MARKER: &str = "portable";

/// Errors from reading or writing the data file.
#[derive(Debug, Error)]
pub enum StoreError {
    /// No per-user data directory could be determined for this platform.
    #[error("could not determine a data directory for this user")]
    NoDataDir,
    /// The running executable's location could not be determined.
    #[error("could not locate the running executable: {0}")]
    ExeLocation(#[source] io::Error),
    /// Reading the file failed.
    #[error("failed to read {path}: {source}")]
    Read {
        /// File that could not be read.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: io::Error,
    },
    /// Writing the file failed.
    #[error("failed to write {path}: {source}")]
    Write {
        /// File that could not be written.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: io::Error,
    },
    /// The file exists but is not valid data.
    #[error("{path} is not a valid data file: {source}")]
    Parse {
        /// File that failed to parse.
        path: PathBuf,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },
    /// The data could not be serialized.
    #[error("failed to serialize data: {0}")]
    Serialize(#[source] serde_json::Error),
    /// The file was written by a newer release using a format this release doesn't know.
    #[error(
        "{path} uses data format {found}, but this version of Tickforge only reads up to \
         format {FORMAT_VERSION}; please update Tickforge"
    )]
    UnsupportedVersion {
        /// File with the newer format.
        path: PathBuf,
        /// Format version found in the file.
        found: u32,
    },
}

/// Modification time and size of the data file at one moment (see [`Store::stamp`]).
///
/// The size is included because some file systems record times only to the second or two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    modified: SystemTime,
    len: u64,
}

/// Why the data file is being moved aside (see [`Store::set_aside`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetAside {
    /// It could not be parsed.
    Corrupt,
    /// Another program changed it while this app had unsaved changes.
    Conflict,
}

/// Only the version field of a data file. Serde skips every other field, so this parses even
/// when the rest of the file uses a layout this release doesn't understand.
#[derive(Deserialize)]
struct FormatHeader {
    format_version: u32,
}

/// Handle to the JSON data file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    /// Create a store backed by an explicit file path.
    ///
    /// # Arguments
    ///
    /// * `path` - Location of the JSON data file. `impl Into<PathBuf>` accepts anything
    ///   convertible to an owned path (`&str`, `String`, `&Path`, `PathBuf`), much like a
    ///   Python function accepting `str | os.PathLike`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Find the data file location: portable folder if the marker file exists next to the
    /// executable, otherwise the OS per-user data directory
    /// (`%APPDATA%\tickforge\data` on Windows, `~/.local/share/tickforge` on Linux).
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ExeLocation`] if the executable path is unavailable, or
    /// [`StoreError::NoDataDir`] if the OS provides no home/data directory.
    pub fn locate() -> Result<Self, StoreError> {
        let exe = std::env::current_exe().map_err(StoreError::ExeLocation)?;
        if let Some(exe_dir) = exe.parent()
            && exe_dir.join(PORTABLE_MARKER).is_file()
        {
            return Ok(Self::new(exe_dir.join("data").join(DATA_FILE)));
        }
        let dirs = ProjectDirs::from("", "", "tickforge").ok_or(StoreError::NoDataDir)?;
        Ok(Self::new(dirs.data_dir().join(DATA_FILE)))
    }

    /// Path of the data file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load data from disk. A missing file is not an error: it yields fresh default data.
    ///
    /// # Returns
    ///
    /// The loaded data, repaired (re-sorted, orphaned tasks moved to the inbox) so its
    /// invariants hold even if the file was edited by hand
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Read`] if the file exists but cannot be read,
    /// [`StoreError::UnsupportedVersion`] if a newer release wrote it, or
    /// [`StoreError::Parse`] if its contents are invalid.
    pub fn load(&self) -> Result<TodoData, StoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(TodoData::default());
            }
            Err(source) => {
                return Err(StoreError::Read {
                    path: self.path.clone(),
                    source,
                });
            }
        };
        let parsed = serde_json::from_slice::<TodoData>(&bytes);
        // A file from a newer release must never be repaired or re-saved here, whether or not
        // it happens to fit today's layout: saving would silently drop the fields we don't know.
        // Only a failed full parse pays for the second, one-field pass.
        let file_version = match &parsed {
            Ok(data) => Some(data.format_version()),
            Err(_) => serde_json::from_slice::<FormatHeader>(&bytes)
                .ok()
                .map(|header| header.format_version),
        };
        if let Some(found) = file_version.filter(|&version| version > FORMAT_VERSION) {
            return Err(StoreError::UnsupportedVersion {
                path: self.path.clone(),
                found,
            });
        }
        let mut data = parsed.map_err(|source| StoreError::Parse {
            path: self.path.clone(),
            source,
        })?;
        data.normalize();
        Ok(data)
    }

    /// Atomically write data to disk, creating parent folders as needed.
    ///
    /// # Arguments
    ///
    /// * `data` - Data to persist
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Serialize`] if encoding fails or [`StoreError::Write`] if any
    /// file-system step fails.
    pub fn save(&self, data: &TodoData) -> Result<(), StoreError> {
        // `?` returns early with the error if the expression is an `Err` (like re-raising),
        // and `map_err` first converts the library's error into our own `StoreError`.
        let json = serde_json::to_vec_pretty(data).map_err(StoreError::Serialize)?;
        let temp = self.path.with_extension("json.tmp");
        self.write_atomic(&temp, &json)
            .map_err(|source| StoreError::Write {
                path: self.path.clone(),
                source,
            })
    }

    /// When and at what size the data file was last written, to tell another program's
    /// change from our own save.
    ///
    /// # Returns
    ///
    /// The stamp, or `None` if the file does not exist or cannot be inspected
    pub fn stamp(&self) -> Option<FileStamp> {
        let metadata = fs::metadata(&self.path).ok()?;
        Some(FileStamp {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
        })
    }

    /// Move the data file aside so it is never overwritten, returning its new path.
    ///
    /// # Arguments
    ///
    /// * `reason` - Why, which also names the backup file
    /// * `now` - Used to build a unique backup file name
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Write`] if the rename fails.
    pub fn set_aside(&self, reason: SetAside, now: Timestamp) -> Result<PathBuf, StoreError> {
        let label = match reason {
            SetAside::Corrupt => "corrupt",
            SetAside::Conflict => "conflict",
        };
        let backup = self
            .path
            .with_extension(format!("{label}-{}.json", now.as_second()));
        fs::rename(&self.path, &backup).map_err(|source| StoreError::Write {
            path: backup.clone(),
            source,
        })?;
        Ok(backup)
    }

    fn write_atomic(&self, temp: &Path, bytes: &[u8]) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        // The block scope closes the file before the rename (required on Windows).
        {
            let mut file = fs::File::create(temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        // `rename` replaces an existing destination atomically on Windows and Unix.
        fs::rename(temp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().expect("create temp dir");
        let store = Store::new(dir.path().join("nested").join(DATA_FILE));
        (dir, store)
    }

    #[test]
    fn missing_file_loads_defaults() {
        let (_dir, store) = temp_store();

        let data = store.load().expect("missing file is fine");

        assert_eq!(data, TodoData::default());
    }

    #[test]
    fn save_then_load_round_trips() {
        let (_dir, store) = temp_store();
        let mut data = TodoData::default();
        let inbox = data.inbox();
        let task = data
            .add_task(inbox, "Ünïcode task", Timestamp::UNIX_EPOCH)
            .expect("inbox exists");
        task.due = Some("2026-03-01".parse().expect("valid date"));
        data.add_list("Groceries");

        store.save(&data).expect("save succeeds");
        let loaded = store.load().expect("load succeeds");

        assert_eq!(loaded, data);
        assert!(!store.path().with_extension("json.tmp").exists());
    }

    #[test]
    fn stamp_tracks_writes() {
        let (_dir, store) = temp_store();
        assert_eq!(store.stamp(), None);

        store.save(&TodoData::default()).expect("save");
        let first = store.stamp();
        let mut data = TodoData::default();
        data.add_list("Longer file");
        store.save(&data).expect("save");

        assert!(first.is_some());
        assert_ne!(store.stamp(), first);
    }

    #[test]
    fn conflict_copy_is_named_for_its_reason() {
        let (_dir, store) = temp_store();
        store.save(&TodoData::default()).expect("save");

        let backup = store
            .set_aside(SetAside::Conflict, Timestamp::UNIX_EPOCH)
            .expect("set aside succeeds");

        assert!(backup.ends_with("todo.conflict-0.json"));
        assert!(backup.is_file() && !store.path().exists());
    }

    #[test]
    fn corrupt_file_is_reported_and_quarantined() {
        let (_dir, store) = temp_store();
        fs::create_dir_all(store.path().parent().expect("has parent")).expect("mkdir");
        fs::write(store.path(), b"{ not json").expect("write corrupt file");

        let error = store.load().expect_err("corrupt file must fail");
        let backup = store
            .set_aside(SetAside::Corrupt, Timestamp::UNIX_EPOCH)
            .expect("set aside succeeds");

        assert!(matches!(error, StoreError::Parse { .. }));
        assert!(!store.path().exists());
        assert_eq!(fs::read(backup).expect("backup readable"), b"{ not json");
    }

    /// Write `json` as the data file.
    fn write_data_file(store: &Store, json: &serde_json::Value) {
        fs::create_dir_all(store.path().parent().expect("has parent")).expect("mkdir");
        fs::write(store.path(), json.to_string()).expect("write data file");
    }

    #[test]
    fn newer_version_with_known_layout_is_refused() {
        let (_dir, store) = temp_store();
        let mut json = serde_json::to_value(TodoData::default()).expect("serialize");
        json["format_version"] = (FORMAT_VERSION + 1).into();
        write_data_file(&store, &json);

        let error = store.load().expect_err("newer file must be refused");

        assert!(matches!(
            error,
            StoreError::UnsupportedVersion { found, .. } if found == FORMAT_VERSION + 1
        ));
    }

    #[test]
    fn newer_version_with_unknown_layout_is_refused_not_corrupt() {
        let (_dir, store) = temp_store();
        let json = serde_json::json!({
            "format_version": FORMAT_VERSION + 1,
            "items": ["a layout this release doesn't know"],
        });
        write_data_file(&store, &json);

        let error = store.load().expect_err("newer file must be refused");

        assert!(matches!(error, StoreError::UnsupportedVersion { .. }));
    }

    #[test]
    fn current_version_loads() {
        let (_dir, store) = temp_store();
        let json = serde_json::to_value(TodoData::default()).expect("serialize");
        write_data_file(&store, &json);

        let data = store.load().expect("current format loads");

        assert_eq!(data.format_version(), FORMAT_VERSION);
    }
}
