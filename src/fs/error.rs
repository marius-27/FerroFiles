use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use super::names::NameProblem;
use crate::archive::ArchiveProblem;

/// Errors from filesystem access, always tied to the path involved.
#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("{} does not exist", path.display())]
    NotFound { path: PathBuf },

    #[error("permission denied: {}", path.display())]
    PermissionDenied { path: PathBuf },

    #[error("{} is not a directory", path.display())]
    NotADirectory { path: PathBuf },

    #[error("{} already exists", path.display())]
    AlreadyExists { path: PathBuf },

    #[error("{} is already in this folder", path.display())]
    SameLocation { path: PathBuf },

    #[error("cannot put {} inside itself ({})", folder.display(), destination.display())]
    DestinationInsideSource {
        folder: PathBuf,
        destination: PathBuf,
    },

    /// A copy finished but does not match what was planned (e.g. the source
    /// changed meanwhile); the source was kept.
    #[error("the copy at {} does not match the original; the original was kept", path.display())]
    VerificationFailed { path: PathBuf },

    /// Something changed the source while it was being moved, so it was not
    /// removed: the copy may lack the change.
    #[error("{} changed while it was being moved; both the original and the copy were kept", path.display())]
    SourceChanged { path: PathBuf },

    /// A move copied everything, but the original could not be fully removed.
    #[error("moved a copy, but {} could not be removed: {source}", path.display())]
    SourceNotRemoved {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    /// The operation cannot be done safely here, so it is refused.
    #[error("{what} is not supported for {}", path.display())]
    Unsupported { path: PathBuf, what: &'static str },

    #[error("{}: {problem}", path.display())]
    Archive {
        path: PathBuf,
        problem: ArchiveProblem,
    },

    #[error("invalid name “{}”: {problem}", name.to_string_lossy())]
    InvalidName {
        name: OsString,
        problem: NameProblem,
    },

    #[error("I/O error at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl FsError {
    /// Classifies an `io::Error` that happened while accessing `path`.
    pub fn from_io(path: &Path, source: io::Error) -> Self {
        let path = path.to_path_buf();
        match source.kind() {
            io::ErrorKind::NotFound => Self::NotFound { path },
            io::ErrorKind::PermissionDenied => Self::PermissionDenied { path },
            io::ErrorKind::NotADirectory => Self::NotADirectory { path },
            io::ErrorKind::AlreadyExists => Self::AlreadyExists { path },
            _ => Self::Io { path, source },
        }
    }

    /// The path the error refers to; for an invalid name, the name itself.
    pub fn path(&self) -> &Path {
        match self {
            Self::NotFound { path }
            | Self::PermissionDenied { path }
            | Self::NotADirectory { path }
            | Self::AlreadyExists { path }
            | Self::SameLocation { path }
            | Self::DestinationInsideSource { folder: path, .. }
            | Self::Unsupported { path, .. }
            | Self::Archive { path, .. }
            | Self::VerificationFailed { path }
            | Self::SourceChanged { path }
            | Self::SourceNotRemoved { path, .. }
            | Self::Io { path, .. } => path,
            Self::InvalidName { name, .. } => Path::new(name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_known_io_error_kinds() {
        let path = Path::new("/some/path");
        let err = |kind| FsError::from_io(path, io::Error::from(kind));

        assert!(matches!(
            err(io::ErrorKind::NotFound),
            FsError::NotFound { .. }
        ));
        assert!(matches!(
            err(io::ErrorKind::PermissionDenied),
            FsError::PermissionDenied { .. }
        ));
        assert!(matches!(
            err(io::ErrorKind::NotADirectory),
            FsError::NotADirectory { .. }
        ));
        assert!(matches!(
            err(io::ErrorKind::Interrupted),
            FsError::Io { .. }
        ));
        assert_eq!(err(io::ErrorKind::NotFound).path(), path);
    }
}
