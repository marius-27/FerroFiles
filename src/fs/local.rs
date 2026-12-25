use std::ffi::OsString;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

use super::FsError;
use crate::model::{EntryKind, FileEntry, LinkTarget, is_hidden_name};

/// Result of reading one directory.
#[derive(Debug, Default)]
pub struct DirListing {
    /// Entries in the order the OS returned them (unsorted).
    pub entries: Vec<FileEntry>,
    /// Entries that could not be read, e.g. deleted while listing.
    /// They do not make the whole listing fail.
    pub errors: Vec<FsError>,
}

/// Lists the direct children of `dir` without following symbolic links.
///
/// Fails only when the directory itself cannot be opened.
pub fn list_dir(dir: &Path) -> Result<DirListing, FsError> {
    let read_dir = std::fs::read_dir(dir).map_err(|err| FsError::from_io(dir, err))?;
    let mut listing = DirListing::default();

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

fn entry_from_metadata(path: PathBuf, name: OsString, metadata: &Metadata) -> FileEntry {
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
