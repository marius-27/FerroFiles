//! Moving entries to the desktop trash through GIO.
//!
//! GIO implements the freedesktop.org trash: the home trash for files on
//! the home filesystem, a `.Trash-$UID` folder at the top of other mounts.
//! It never deletes: when no trash can be used, the call fails and the
//! entry stays where it is.

use std::io;
use std::path::Path;

use gio::prelude::*;

use super::FsError;

/// Moves `path` (a file, folder or link; links are not followed) to the
/// trash. Fails with `Unsupported` where the filesystem has no usable
/// trash; the entry is then left untouched.
pub fn trash(path: &Path) -> Result<(), FsError> {
    // Read the entry without following links, so a missing path gives a
    // clear error and a link is trashed as itself.
    std::fs::symlink_metadata(path).map_err(|source| FsError::from_io(path, source))?;
    if path.parent().is_none() {
        return Err(FsError::Unsupported {
            path: path.to_path_buf(),
            what: "moving the root folder to the trash",
        });
    }

    let file = gio::File::for_path(path);
    file.trash(gio::Cancellable::NONE)
        .map_err(|error| map_error(path, &error))
}

fn map_error(path: &Path, error: &gio::glib::Error) -> FsError {
    let path = path.to_path_buf();
    match error.kind::<gio::IOErrorEnum>() {
        Some(gio::IOErrorEnum::NotFound) => FsError::NotFound { path },
        Some(gio::IOErrorEnum::PermissionDenied) => FsError::PermissionDenied { path },
        Some(gio::IOErrorEnum::NotSupported) => FsError::Unsupported {
            path,
            what: "moving to the trash on this filesystem",
        },
        _ => FsError::Io {
            path,
            source: io::Error::other(error.message().to_owned()),
        },
    }
}
