//! Loading and saving [`TodoData`] as JSON.
//!
//! Each device writes only its own file, `todo.<device id>.json`, in the data folder. When that
//! folder is shared by a sync tool, the other devices' files appear beside it and are merged
//! in (see [`crate::model::TodoData::merge`]); no two devices ever write the same file.
//!
//! Saves are atomic: data is written to a temporary file, flushed to disk, then renamed over the
//! real file, so a crash or power loss mid-save can never leave a half-written data file.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use directories::ProjectDirs;
use jiff::Timestamp;
use serde::Deserialize;
use thiserror::Error;

use crate::model::{DeviceId, FORMAT_VERSION, TodoData};

/// The single data file used before device sync (format 3 and earlier). It is read once, to
/// start this device's own file, and never written again.
const LEGACY_FILE: &str = "todo.json";

/// Holds this installation's [`DeviceId`], in a folder that is never synced.
const DEVICE_ID_FILE: &str = "device-id";

/// Data files are named `todo.<16 hex digits>.json`.
const FILE_PREFIX: &str = "todo.";
const FILE_SUFFIX: &str = ".json";

/// If a file with this name sits next to the executable, data is stored beside it in a `data`
/// folder instead of the per-user OS data directory (portable mode, e.g. on a USB stick).
pub const PORTABLE_MARKER: &str = "portable";

/// Errors from reading or writing data files.
#[derive(Debug, Error)]
pub enum StoreError {
    /// No per-user data directory could be determined for this platform.
    #[error("could not determine a data directory for this user")]
    NoDataDir,
    /// The running executable's location could not be determined.
    #[error("could not locate the running executable: {0}")]
    ExeLocation(#[source] io::Error),
    /// The OS could not supply randomness for a new device id.
    #[error("could not create a device id: {0}")]
    Random(#[source] getrandom::Error),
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

/// Modification time and size of a file at one moment, to skip re-reading unchanged files.
///
/// The size is included because some file systems record times only to the second or two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    modified: SystemTime,
    len: u64,
}

impl FileStamp {
    /// The current stamp of a file.
    ///
    /// # Arguments
    ///
    /// * `path` - File to inspect
    ///
    /// # Returns
    ///
    /// The stamp, or `None` if the file does not exist or cannot be inspected
    pub fn of(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
        })
    }
}

/// Only the version field of a data file. Serde skips every other field, so this parses even
/// when the rest of the file uses a layout this release doesn't understand.
#[derive(Deserialize)]
struct FormatHeader {
    format_version: u32,
}

/// The data folder and this device's file in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    dir: PathBuf,
    path: PathBuf,
    device: DeviceId,
}

impl Store {
    /// Create a store for an explicit folder and device.
    ///
    /// # Arguments
    ///
    /// * `dir` - The data folder. `impl Into<PathBuf>` accepts anything convertible to an
    ///   owned path (`&str`, `String`, `&Path`, `PathBuf`), much like a Python function
    ///   accepting `str | os.PathLike`.
    /// * `device` - This installation's id, which names its file
    pub fn new(dir: impl Into<PathBuf>, device: DeviceId) -> Self {
        let dir = dir.into();
        let path = dir.join(format!("{FILE_PREFIX}{device}{FILE_SUFFIX}"));
        Self { dir, path, device }
    }

    /// Find the data folder and this installation's device id.
    ///
    /// The folder is the portable one if the marker file exists next to the executable,
    /// otherwise the OS per-user data directory (`%APPDATA%\tickforge\data` on Windows,
    /// `~/.local/share/tickforge` on Linux). The device id lives in a machine-local folder
    /// that sync tools leave alone (`%LOCALAPPDATA%\tickforge\data` on Windows,
    /// `~/.local/state/tickforge` on Linux) and is made on first start.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ExeLocation`] if the executable path is unavailable,
    /// [`StoreError::NoDataDir`] if the OS provides no home/data directory, or an error from
    /// [`load_or_create_device_id`].
    pub fn locate() -> Result<Self, StoreError> {
        let exe = std::env::current_exe().map_err(StoreError::ExeLocation)?;
        let dirs = ProjectDirs::from("", "", "tickforge").ok_or(StoreError::NoDataDir)?;
        let device_dir = dirs.state_dir().unwrap_or_else(|| dirs.data_local_dir());
        let device = load_or_create_device_id(&device_dir.join(DEVICE_ID_FILE))?;
        let data_dir = match exe.parent() {
            Some(exe_dir) if exe_dir.join(PORTABLE_MARKER).is_file() => exe_dir.join("data"),
            _ => dirs.data_dir().to_path_buf(),
        };
        Ok(Self::new(data_dir, device))
    }

    /// The data folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// This device's data file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// This installation's device id.
    pub fn device(&self) -> DeviceId {
        self.device
    }

    /// Load this device's data. Without its own file yet, it starts from the pre-sync
    /// `todo.json` if there is one, or else from fresh default data.
    ///
    /// # Returns
    ///
    /// The loaded data, repaired (re-sorted, orphaned tasks moved to the inbox) so its
    /// invariants hold even if the file was edited by hand
    ///
    /// # Errors
    ///
    /// Returns the errors of [`load_file`] for whichever file was read.
    pub fn load(&self) -> Result<TodoData, StoreError> {
        match load_file(&self.path)? {
            Some(data) => Ok(data),
            None => Ok(load_file(&self.dir.join(LEGACY_FILE))?.unwrap_or_default()),
        }
    }

    /// The other devices' data files in the folder.
    ///
    /// # Returns
    ///
    /// Their paths; none if the folder cannot be listed (it may not exist yet)
    pub fn peers(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            // `flatten` skips entries that failed to read, like a `try`/`continue`.
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| *path != self.path && path.file_name().is_some_and(is_data_file))
            .collect()
    }

    /// Atomically write this device's data, creating the folder as needed.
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
        self.write_atomic(&json)
            .map_err(|source| StoreError::Write {
                path: self.path.clone(),
                source,
            })
    }

    fn write_atomic(&self, bytes: &[u8]) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        // Named so it never looks like a data file to other devices.
        let temp = self.path.with_extension("json.tmp");
        // The block scope closes the file before the rename (required on Windows).
        {
            let mut file = fs::File::create(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        // `rename` replaces an existing destination atomically on Windows and Unix.
        fs::rename(&temp, &self.path)
    }
}

/// Whether a file name is a device's data file, `todo.<16 hex digits>.json`.
///
/// # Arguments
///
/// * `name` - File name without its folder
///
/// # Examples
///
/// ```
/// use std::ffi::OsStr;
/// use tickforge::store::is_data_file;
///
/// assert!(is_data_file(OsStr::new("todo.00000000000000ff.json")));
/// assert!(!is_data_file(OsStr::new("todo.json")));
/// assert!(!is_data_file(OsStr::new("todo.00000000000000ff.corrupt-1.json")));
/// ```
pub fn is_data_file(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(FILE_PREFIX)?.strip_suffix(FILE_SUFFIX))
        .is_some_and(|device| device.parse::<DeviceId>().is_ok())
}

/// Load one data file, from this device or another.
///
/// # Arguments
///
/// * `path` - The file
///
/// # Returns
///
/// The repaired data, or `None` if the file does not exist
///
/// # Errors
///
/// Returns [`StoreError::Read`] if the file exists but cannot be read,
/// [`StoreError::UnsupportedVersion`] if a newer release wrote it, or [`StoreError::Parse`]
/// if its contents are invalid.
pub fn load_file(path: &Path) -> Result<Option<TodoData>, StoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(StoreError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let parsed = serde_json::from_slice::<TodoData>(&bytes);
    // A file from a newer release must never be repaired or re-saved here, whether or not it
    // happens to fit today's layout: saving would silently drop the fields we don't know.
    // Only a failed full parse pays for the second, one-field pass.
    let file_version = match &parsed {
        Ok(data) => Some(data.format_version()),
        Err(_) => serde_json::from_slice::<FormatHeader>(&bytes)
            .ok()
            .map(|header| header.format_version),
    };
    if let Some(found) = file_version.filter(|&version| version > FORMAT_VERSION) {
        return Err(StoreError::UnsupportedVersion {
            path: path.to_path_buf(),
            found,
        });
    }
    let mut data = parsed.map_err(|source| StoreError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    data.normalize();
    Ok(Some(data))
}

/// Move an unreadable file aside so it is never overwritten, returning its new path.
///
/// # Arguments
///
/// * `path` - The file
/// * `now` - Used to build a unique backup file name
///
/// # Errors
///
/// Returns [`StoreError::Write`] if the rename fails.
pub fn set_aside(path: &Path, now: Timestamp) -> Result<PathBuf, StoreError> {
    let backup = path.with_extension(format!("corrupt-{}.json", now.as_second()));
    fs::rename(path, &backup).map_err(|source| StoreError::Write {
        path: backup.clone(),
        source,
    })?;
    Ok(backup)
}

/// Read this installation's device id, making and saving a random one the first time.
///
/// A missing or damaged file gets a new id. The old file's data is then simply another
/// device's file in the folder and is merged in, so nothing is lost.
///
/// # Arguments
///
/// * `path` - File holding the id
///
/// # Errors
///
/// Returns [`StoreError::Read`] or [`StoreError::Write`] if the file cannot be read or
/// written, or [`StoreError::Random`] if the OS has no randomness to offer.
pub fn load_or_create_device_id(path: &Path) -> Result<DeviceId, StoreError> {
    match fs::read_to_string(path) {
        Ok(text) => {
            if let Ok(device) = text.trim().parse() {
                return Ok(device);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(StoreError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    }
    let device = DeviceId::new(getrandom::u64().map_err(StoreError::Random)?);
    let write = || -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, device.to_string())
    };
    write().map_err(|source| StoreError::Write {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(device)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: DeviceId = DeviceId::new(0xabc);

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().expect("create temp dir");
        let store = Store::new(dir.path().join("nested"), DEVICE);
        (dir, store)
    }

    #[test]
    fn missing_file_loads_defaults() {
        let (_dir, store) = temp_store();

        let data = store.load().expect("missing file is fine");

        assert_eq!(data, TodoData::default());
    }

    #[test]
    fn file_is_named_after_the_device() {
        let (_dir, store) = temp_store();

        assert!(store.path().ends_with("todo.0000000000000abc.json"));
        assert!(is_data_file(store.path().file_name().expect("has name")));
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

    /// Write `json` to a file in the store's folder.
    fn write_file(store: &Store, name: &str, json: &serde_json::Value) -> PathBuf {
        fs::create_dir_all(store.dir()).expect("mkdir");
        let path = store.dir().join(name);
        fs::write(&path, json.to_string()).expect("write data file");
        path
    }

    #[test]
    fn first_start_after_upgrade_reads_the_old_file() {
        let (_dir, store) = temp_store();
        let mut json = serde_json::to_value(TodoData::default()).expect("serialize");
        json["format_version"] = 3.into();
        json["lists"][0]["name"] = "Old inbox".into();
        write_file(&store, LEGACY_FILE, &json);

        let data = store.load().expect("old file loads");

        assert_eq!(data.list_name(data.inbox()), Some("Old inbox"));
        assert_eq!(data.format_version(), FORMAT_VERSION);
    }

    #[test]
    fn own_file_wins_over_the_old_file() {
        let (_dir, store) = temp_store();
        let mut json = serde_json::to_value(TodoData::default()).expect("serialize");
        json["lists"][0]["name"] = "Old inbox".into();
        write_file(&store, LEGACY_FILE, &json);
        store.save(&TodoData::default()).expect("save");

        let data = store.load().expect("own file loads");

        assert_eq!(data.list_name(data.inbox()), Some("Tasks"));
    }

    #[test]
    fn peers_are_other_devices_data_files_only() {
        let (_dir, store) = temp_store();
        let json = serde_json::to_value(TodoData::default()).expect("serialize");
        store.save(&TodoData::default()).expect("save own file");
        let peer = write_file(&store, "todo.00000000000000ff.json", &json);
        for name in [
            LEGACY_FILE,
            "todo.00000000000000ff.corrupt-1.json",
            "todo.00000000000000ff.json.tmp",
            "notes.txt",
        ] {
            write_file(&store, name, &json);
        }

        assert_eq!(store.peers(), [peer]);
    }

    #[test]
    fn peers_of_a_missing_folder_is_empty() {
        let (_dir, store) = temp_store();

        assert!(store.peers().is_empty());
    }

    #[test]
    fn missing_file_is_none() {
        let (_dir, store) = temp_store();

        assert!(load_file(store.path()).expect("not an error").is_none());
    }

    #[test]
    fn stamp_tracks_writes() {
        let (_dir, store) = temp_store();
        assert_eq!(FileStamp::of(store.path()), None);

        store.save(&TodoData::default()).expect("save");
        let first = FileStamp::of(store.path());
        let mut data = TodoData::default();
        data.add_list("Longer file");
        store.save(&data).expect("save");

        assert!(first.is_some());
        assert_ne!(FileStamp::of(store.path()), first);
    }

    #[test]
    fn corrupt_file_is_reported_and_set_aside() {
        let (_dir, store) = temp_store();
        fs::create_dir_all(store.dir()).expect("mkdir");
        fs::write(store.path(), b"{ not json").expect("write corrupt file");

        let error = store.load().expect_err("corrupt file must fail");
        let backup = set_aside(store.path(), Timestamp::UNIX_EPOCH).expect("set aside succeeds");

        assert!(matches!(error, StoreError::Parse { .. }));
        assert!(backup.ends_with("todo.0000000000000abc.corrupt-0.json"));
        assert!(!store.path().exists());
        assert_eq!(fs::read(backup).expect("backup readable"), b"{ not json");
    }

    #[test]
    fn newer_version_with_known_layout_is_refused() {
        let (_dir, store) = temp_store();
        let mut json = serde_json::to_value(TodoData::default()).expect("serialize");
        json["format_version"] = (FORMAT_VERSION + 1).into();
        let path = write_file(&store, "todo.00000000000000ff.json", &json);

        let error = load_file(&path).expect_err("newer file must be refused");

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
        let path = write_file(&store, "todo.00000000000000ff.json", &json);

        let error = load_file(&path).expect_err("newer file must be refused");

        assert!(matches!(error, StoreError::UnsupportedVersion { .. }));
    }

    #[test]
    fn device_id_is_made_once_and_kept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("state").join(DEVICE_ID_FILE);

        let first = load_or_create_device_id(&path).expect("created");
        let second = load_or_create_device_id(&path).expect("read back");

        assert_eq!(first, second);
    }

    #[test]
    fn damaged_device_id_is_replaced() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(DEVICE_ID_FILE);
        fs::write(&path, "not an id").expect("write");

        let device = load_or_create_device_id(&path).expect("replaced");

        assert_eq!(
            fs::read_to_string(&path).expect("readable"),
            device.to_string()
        );
    }
}
