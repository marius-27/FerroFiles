use std::ffi::OsStr;
use std::fmt;

/// Why a name cannot be used for a new or renamed entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    /// "." and ".." refer to existing directories.
    DotOrDotDot,
    /// A "/" would turn the name into a path with several components.
    ContainsSlash,
    ContainsNul,
    /// Linux filesystems allow at most 255 bytes.
    TooLong,
}

impl fmt::Display for NameProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "the name is empty",
            Self::DotOrDotDot => "“.” and “..” are reserved",
            Self::ContainsSlash => "the name cannot contain “/”",
            Self::ContainsNul => "the name cannot contain a NUL character",
            Self::TooLong => "the name is too long",
        })
    }
}

/// Checks that `name` is exactly one path component that can be created.
/// Leading/trailing spaces are allowed: they are valid on Linux.
pub fn validate_name(name: &OsStr) -> Result<(), NameProblem> {
    let bytes = name.as_encoded_bytes();
    if bytes.is_empty() {
        Err(NameProblem::Empty)
    } else if bytes == b"." || bytes == b".." {
        Err(NameProblem::DotOrDotDot)
    } else if bytes.contains(&b'/') {
        Err(NameProblem::ContainsSlash)
    } else if bytes.contains(&0) {
        Err(NameProblem::ContainsNul)
    } else if bytes.len() > 255 {
        Err(NameProblem::TooLong)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn accepts_single_components() {
        for name in ["notes", ".hidden", "with space ", "țară", "...", "a.b.c"] {
            assert_eq!(validate_name(OsStr::new(name)), Ok(()), "{name}");
        }
        assert_eq!(validate_name(OsStr::from_bytes(b"caf\xe9")), Ok(()));
    }

    #[test]
    fn rejects_unusable_names() {
        let check = |name: &[u8]| validate_name(OsStr::from_bytes(name));
        assert_eq!(check(b""), Err(NameProblem::Empty));
        assert_eq!(check(b"."), Err(NameProblem::DotOrDotDot));
        assert_eq!(check(b".."), Err(NameProblem::DotOrDotDot));
        assert_eq!(check(b"a/b"), Err(NameProblem::ContainsSlash));
        assert_eq!(check(b"/"), Err(NameProblem::ContainsSlash));
        assert_eq!(check(b"a\0b"), Err(NameProblem::ContainsNul));
        assert_eq!(check(&[b'a'; 255]), Ok(()));
        assert_eq!(check(&[b'a'; 256]), Err(NameProblem::TooLong));
    }
}
