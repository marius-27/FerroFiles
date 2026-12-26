//! Reading archives. Only ZIP is supported; other formats are recognised
//! by their content and named in the error.
//!
//! An archive is untrusted: [`read_archive`] checks every name, link and
//! size before anything is extracted, and refuses the whole archive if one
//! entry is unsafe, rather than extracting the rest and hiding the problem.

mod entries;
mod format;

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

pub(crate) use entries::{Archive, clean_mode, list, open_archive, read_problem};
pub use entries::{ArchiveContents, ArchiveEntry, ArchiveKind, Limits, read_archive};

/// Why an archive cannot be read, extracted or created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveProblem {
    /// A known format that is not supported, such as "7z".
    Format(&'static str),
    NotAnArchive,
    Damaged(String),
    Encrypted,
    /// Compressed with a method other than "deflate" or none.
    Method(String),
    /// The entry would end up outside the destination or replace another.
    Unsafe {
        entry: String,
        reason: &'static str,
    },
    TooManyEntries {
        limit: usize,
    },
    /// Would not fit on the disk.
    NoSpace {
        needed: u64,
        free: u64,
    },
    /// Expands far more than real files do.
    Bomb {
        size: u64,
    },
    /// ZIP names are UTF-8 here; others would come back changed.
    NameNotUtf8(OsString),
    /// A file changed while it was being added.
    Changed(PathBuf),
}

impl fmt::Display for ArchiveProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use crate::format::format_size;
        match self {
            Self::Format(name) => write!(f, "{name} archives are not supported, only ZIP"),
            Self::NotAnArchive => f.write_str("this is not a ZIP archive"),
            Self::Damaged(detail) => write!(f, "the archive is damaged ({detail})"),
            Self::Encrypted => f.write_str("archives with a password are not supported"),
            Self::Method(method) => write!(f, "the compression method {method} is not supported"),
            Self::Unsafe { entry, reason } => {
                write!(f, "the archive is not safe to extract: “{entry}” {reason}")
            }
            Self::TooManyEntries { limit } => {
                write!(f, "the archive has more than {limit} entries")
            }
            Self::NoSpace { needed, free } => write!(
                f,
                "the contents need {}, but only {} are free",
                format_size(*needed),
                format_size(*free)
            ),
            Self::Bomb { size } => write!(
                f,
                "the archive is suspicious: it would expand to {}",
                format_size(*size)
            ),
            Self::NameNotUtf8(name) => write!(
                f,
                "the name “{}” is not valid UTF-8 and cannot be stored in a ZIP archive",
                name.to_string_lossy()
            ),
            Self::Changed(path) => {
                write!(f, "{} changed while it was being added", path.display())
            }
        }
    }
}
