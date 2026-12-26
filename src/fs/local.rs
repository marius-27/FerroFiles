use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::FsError;
use super::names::validate_name;
use crate::model::{EntryKind, FileEntry, LinkTarget, is_hidden_name};

/// Result of reading one directory.
#[derive(Debug, Default)]
pub struct DirListing {
    /// Entries in the order the OS returned them (unsorted).
    pub entries: Vec<FileEntry>,
    /// Entries that could not be read, e.g. deleted while listing.
    /// They do not make the whole listing fail.
    pub errors: Vec<FsError>,
    /// The folder's own modification time just before it was read. If it is
    /// different later, entries were added, removed or renamed since.
    pub modified: Option<SystemTime>,
}

pub fn dir_modified(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).ok()?.modified().ok()
}

/// Lists the direct children of `dir` without following symbolic links.
///
/// Fails only when the directory itself cannot be opened.
pub fn list_dir(dir: &Path) -> Result<DirListing, FsError> {
    let modified = dir_modified(dir);
    let read_dir = std::fs::read_dir(dir).map_err(|err| FsError::from_io(dir, err))?;
    let mut listing = DirListing {
        modified,
        ..DirListing::default()
    };

    for item in read_dir {
        let dir_entry = match item {
            Ok(dir_entry) => dir_entry,
            Err(err) => {
                listing.errors.push(FsError::from_io(dir, err));
                continue;
            }
        };

        let path = dir_entry.path();
        // DirEntry::metadata does not follow symbolic links.
        match dir_entry.metadata() {
            Ok(metadata) => {
                let entry = entry_from_metadata(path, dir_entry.file_name(), &metadata);
                listing.entries.push(entry);
            }
            Err(err) => listing.errors.push(FsError::from_io(&path, err)),
        }
    }

    Ok(listing)
}

/// Lists `dir` or, if it no longer exists, its nearest ancestor that does.
/// Returns the folder that was tried last along with its result. Other
/// errors, such as missing permission, are reported for `dir` itself.
pub fn list_nearest_dir(dir: &Path) -> (PathBuf, Result<DirListing, FsError>) {
    let mut dir = dir;
    loop {
        let result = list_dir(dir);
        match (&result, dir.parent()) {
            (Err(FsError::NotFound { .. } | FsError::NotADirectory { .. }), Some(parent)) => {
                dir = parent;
            }
            _ => return (dir.to_path_buf(), result),
        }
    }
}

/// Creates the folder `name` inside `parent` and returns its path.
///
/// `name` must be a single valid component. `mkdir` is exclusive: if
/// anything already exists there it fails with `AlreadyExists`, so nothing
/// is ever replaced and there is no check-then-create race.
pub fn create_dir(parent: &Path, name: &OsStr) -> Result<PathBuf, FsError> {
    validate_name(name).map_err(|problem| FsError::InvalidName {
        name: name.to_os_string(),
        problem,
    })?;
    let path = parent.join(name);
    std::fs::create_dir(&path).map_err(|err| FsError::from_io(&path, err))?;
    Ok(path)
}

/// Renames the entry at `path` to `new_name` in the same folder and returns
/// the new path. Symbolic links are renamed themselves, never followed.
///
/// Never replaces an existing entry: it uses Linux `renameat2` with
/// `RENAME_NOREPLACE`, which refuses atomically if the destination exists.
/// If the filesystem does not support that flag the rename is refused
/// (`Unsupported`) rather than falling back to an overwriting rename.
pub fn rename(path: &Path, new_name: &OsStr) -> Result<PathBuf, FsError> {
    validate_name(new_name).map_err(|problem| FsError::InvalidName {
        name: new_name.to_os_string(),
        problem,
    })?;
    let Some(parent) = path.parent().filter(|_| path.file_name().is_some()) else {
        return Err(FsError::Unsupported {
            path: path.to_path_buf(),
            what: "renaming this folder",
        });
    };

    let new_path = parent.join(new_name);
    if new_path == path {
        // Same name: nothing to do, and not a conflict with itself.
        return Ok(new_path);
    }

    use rustix::io::Errno;
    match rename_noreplace(path, &new_path) {
        Ok(()) => Ok(new_path),
        Err(Errno::EXIST) => Err(FsError::AlreadyExists { path: new_path }),
        Err(Errno::INVAL | Errno::NOSYS) => Err(FsError::Unsupported {
            path: path.to_path_buf(),
            what: "renaming without overwriting",
        }),
        Err(errno) => Err(FsError::from_io(path, errno.into())),
    }
}

/// `renameat2(from, to, RENAME_NOREPLACE)`: moves `from` to `to` only if
/// nothing exists at `to`, atomically. Errors: `EXIST` (destination taken),
/// `XDEV` (different filesystems), `INVAL`/`NOSYS` (flag not supported).
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> Result<(), rustix::io::Errno> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
}

pub(super) fn entry_from_metadata(path: PathBuf, name: OsString, metadata: &Metadata) -> FileEntry {
    let hidden = is_hidden_name(&name);

    if metadata.file_type().is_symlink() {
        // Size and date describe the target, as most file managers show them.
        // A missing target or a loop makes std::fs::metadata fail: broken link.
        let target = std::fs::metadata(&path).ok();
        let link_target = match &target {
            Some(meta) if meta.is_dir() => LinkTarget::Directory,
            Some(meta) if meta.is_file() => LinkTarget::File,
            Some(_) => LinkTarget::Other,
            None => LinkTarget::Broken,
        };
        let shown = target.as_ref().unwrap_or(metadata);

        return FileEntry {
            path,
            name,
            kind: EntryKind::Symlink(link_target),
            size: (link_target == LinkTarget::File).then_some(shown.len()),
            modified: shown.modified().ok(),
            hidden,
        };
    }

    let kind = if metadata.is_dir() {
        EntryKind::Directory
    } else if metadata.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };

    FileEntry {
        path,
        name,
        kind,
        size: (kind == EntryKind::File).then_some(metadata.len()),
        modified: metadata.modified().ok(),
        hidden,
    }
}
