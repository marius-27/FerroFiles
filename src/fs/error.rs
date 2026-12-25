use std::io;
use std::path::{Path, PathBuf};

/// Errors from filesystem access, always tied to the path involved.
#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("{} does not exist", path.display())]
    NotFound { path: PathBuf },

    #[error("permission denied: {}", path.display())]
    PermissionDenied { path: PathBuf },

    #[error("{} is not a directory", path.display())]
    NotADirectory { path: PathBuf },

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
            _ => Self::Io { path, source },
        }
    }

    /// The path the error refers to.
    pub fn path(&self) -> &Path {
        match self {
            Self::NotFound { path }
            | Self::PermissionDenied { path }
            | Self::NotADirectory { path }
            | Self::Io { path, .. } => path,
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
