//! Reading and writing one settings file.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Settings read from a file. They are always usable: if the file is
/// missing or invalid, `value` is the default.
#[derive(Debug)]
pub struct Loaded<T> {
    pub value: T,
    /// Why the file was ignored. A missing file is normal, not a problem.
    pub problem: Option<String>,
}

pub fn load<T: DeserializeOwned + Default>(path: &Path) -> Loaded<T> {
    let result = match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|error| {
            let reason = error.message().trim().to_owned();
            format!("{} is not valid ({reason})", path.display())
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(format!("{} cannot be read ({error})", path.display())),
    };
    match result {
        Ok(value) => Loaded {
            value,
            problem: None,
        },
        Err(problem) => Loaded {
            value: T::default(),
            problem: Some(problem),
        },
    }
}

/// Replaces the file atomically: a crash leaves the old or the new content,
/// never half of it. A file that could not be understood is first kept as
/// `<name>.invalid`, since it may hold settings the user typed by hand.
pub fn save<T: Serialize + DeserializeOwned>(path: &Path, value: &T) -> io::Result<()> {
    replace(path, value, true)
}

/// Like [`save`], but does not wait for the disk, so it is quick enough to
/// call often. For files whose loss in a power cut does not matter.
pub fn save_unsynced<T: Serialize + DeserializeOwned>(path: &Path, value: &T) -> io::Result<()> {
    replace(path, value, false)
}

fn replace<T: Serialize + DeserializeOwned>(path: &Path, value: &T, sync: bool) -> io::Result<()> {
    let text = toml::to_string(value).map_err(io::Error::other)?;
    // Follow a link (common for settings kept in a dotfiles folder) instead
    // of replacing it with a regular file.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
    fs::create_dir_all(folder)?;

    let invalid = match fs::read(&path) {
        Ok(bytes) => std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| toml::from_str::<T>(text).ok())
            .is_none(),
        Err(_) => false,
    };
    if invalid {
        fs::rename(&path, with_suffix(&path, ".invalid"))?;
    }

    let temporary = with_suffix(&path, &format!(".{}.tmp", std::process::id()));
    let written = write_new(&temporary, &text, sync).and_then(|()| fs::rename(&temporary, &path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write_new(path: &Path, text: &str, sync: bool) -> io::Result<()> {
    // Left by a crashed run that had the same process id.
    let _ = fs::remove_file(path);
    // Folder names are private: only the user may read the file.
    let mut file: File = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    if sync {
        file.sync_all()?;
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}
