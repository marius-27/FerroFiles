use std::borrow::Cow;
use std::ffi::OsStr;
use std::fmt;
use std::os::unix::ffi::OsStrExt;

use crate::fs::validate_name;

/// An absolute path on a server: bytes, with "/" between names.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RemotePath(Vec<u8>);

impl RemotePath {
    pub fn root() -> Self {
        Self(b"/".to_vec())
    }

    /// `None` unless `path` is absolute and without NUL or "..".
    pub fn new(path: &[u8]) -> Option<Self> {
        if !path.starts_with(b"/") {
            return None;
        }
        let mut result = Self::root();
        for part in path.split(|&byte| byte == b'/') {
            if !matches!(part, b"" | b".") {
                result = result.join(part)?;
            }
        }
        Some(result)
    }

    /// `None` if `name` is not exactly one usable name. Servers are not
    /// trusted to send only such names.
    pub fn join(&self, name: &[u8]) -> Option<Self> {
        validate_name(OsStr::from_bytes(name)).ok()?;
        let mut path = self.0.clone();
        if path != b"/" {
            path.push(b'/');
        }
        path.extend_from_slice(name);
        Some(Self(path))
    }

    pub fn parent(&self) -> Option<Self> {
        let slash = self.0.iter().rposition(|&byte| byte == b'/')?;
        match slash {
            0 if self.0.len() == 1 => None,
            0 => Some(Self::root()),
            _ => Some(Self(self.0[..slash].to_vec())),
        }
    }

    /// The last name; empty for the root.
    pub fn name(&self) -> &[u8] {
        let start = self.0.iter().rposition(|&byte| byte == b'/');
        &self.0[start.map_or(0, |slash| slash + 1)..]
    }

    /// For display only.
    pub fn display_name(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(self.name())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.0))
    }
}

impl fmt::Debug for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_taken_apart_and_joined() {
        let path = RemotePath::new(b"/home//user/./x").unwrap();
        assert_eq!(path.to_string(), "/home/user/x");
        assert_eq!(path.name(), b"x");
        let up = path.parent().unwrap().parent().unwrap().parent().unwrap();
        assert_eq!(up, RemotePath::root());
        assert_eq!(up.parent(), None);
        assert_eq!(up.join(b"etc").unwrap().to_string(), "/etc");
    }

    #[test]
    fn names_that_would_lead_elsewhere_are_refused() {
        let root = RemotePath::root();
        for name in [&b""[..], b".", b"..", b"a/b", b"/etc", b"a\0b"] {
            assert_eq!(root.join(name), None, "{name:?}");
        }
        assert_eq!(RemotePath::new(b"relative"), None);
        assert_eq!(RemotePath::new(b"/a/../b"), None);
    }
}
