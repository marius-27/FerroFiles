//! Everything the Properties window shows about one entry. Read-only:
//! nothing here changes permissions or ownership.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gio::prelude::*;

use super::FsError;
use super::local::entry_from_metadata;
use crate::model::FileEntry;

#[derive(Debug, Clone)]
pub struct Details {
    /// As in the file list: for links, size and date are the target's.
    pub entry: FileEntry,
    /// Permission bits of the entry itself (for a link, of its target).
    /// `None` for a broken link: a link has no permissions of its own.
    pub mode: Option<u32>,
    /// Names from the system's user database, or numbers if unknown there.
    /// They belong to the same file as `mode`, or to a broken link itself.
    pub owner: String,
    pub group: String,
    pub accessed: Option<SystemTime>,
    pub created: Option<SystemTime>,
    /// Where a symbolic link points, exactly as stored in it.
    pub link_target: Option<PathBuf>,
    /// Direct children of a folder, hidden ones included.
    pub children: Option<usize>,
}

/// Reads the details of `path`. May block, so call it off the main thread.
pub fn read_details(path: &Path) -> Result<Details, FsError> {
    let own = std::fs::symlink_metadata(path).map_err(|err| FsError::from_io(path, err))?;
    let name = path.file_name().unwrap_or(path.as_os_str());
    let entry = entry_from_metadata(path.to_path_buf(), name.to_os_string(), &own);

    let is_link = own.file_type().is_symlink();
    let target = if is_link {
        std::fs::metadata(path).ok()
    } else {
        None
    };
    let broken = is_link && target.is_none();
    let shown = target.as_ref().unwrap_or(&own);

    // GIO asks the system for the names, including network accounts.
    let flags = if broken {
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS
    } else {
        gio::FileQueryInfoFlags::NONE
    };
    let names = gio::File::for_path(path)
        .query_info("owner::user,owner::group", flags, gio::Cancellable::NONE)
        .ok();
    let name_of = |attribute: &str, id: u32| {
        names
            .as_ref()
            .and_then(|info| info.attribute_string(attribute))
            .map_or_else(|| id.to_string(), String::from)
    };

    Ok(Details {
        mode: (!broken).then_some(shown.mode() & 0o7777),
        owner: name_of("owner::user", shown.uid()),
        group: name_of("owner::group", shown.gid()),
        accessed: shown.accessed().ok(),
        created: shown.created().ok(),
        link_target: is_link.then(|| std::fs::read_link(path).ok()).flatten(),
        children: entry
            .leads_to_dir()
            .then(|| std::fs::read_dir(path).ok().map(Iterator::count))
            .flatten(),
        entry,
    })
}
