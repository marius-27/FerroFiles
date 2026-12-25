use std::borrow::Cow;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::SystemTime;

/// What kind of filesystem object an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    /// Sockets, FIFOs, device nodes and anything else.
    Other,
}

/// One item of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// Full path; the source of truth for every operation.
    pub path: PathBuf,
    /// File name exactly as stored on disk (it may not be valid UTF-8).
    pub name: OsString,
    pub kind: EntryKind,
    /// Size in bytes; `None` for directories or when it is not known.
    pub size: Option<u64>,
    /// Last modification time, when the filesystem provides it.
    pub modified: Option<SystemTime>,
}

impl FileEntry {
    /// Name for display only: invalid UTF-8 is replaced with U+FFFD.
    /// Never use it to build paths.
    pub fn display_name(&self) -> Cow<'_, str> {
        self.name.to_string_lossy()
    }

    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Directory
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn display_name_is_lossy_but_name_is_preserved() {
        let raw = OsStr::from_bytes(b"caf\xe9.txt");
        let entry = FileEntry {
            path: PathBuf::from("/tmp").join(raw),
            name: raw.to_os_string(),
            kind: EntryKind::File,
            size: Some(0),
            modified: None,
        };

        assert_eq!(entry.display_name(), "caf\u{FFFD}.txt");
        assert_eq!(entry.name.as_bytes(), b"caf\xe9.txt");
    }
}
