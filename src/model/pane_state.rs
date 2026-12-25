use std::path::{Component, Path, PathBuf};

/// Navigation state of one pane, independent of GTK.
#[derive(Debug, Default, Clone)]
pub struct PaneState {
    current: Option<PathBuf>,
}

impl PaneState {
    pub fn new() -> Self {
        Self::default()
    }

    /// The folder currently shown, once a navigation has succeeded.
    pub fn current(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    /// Parent of the current folder. Lexical: symbolic links are not resolved,
    /// so going up from a linked folder returns to where the link lives.
    pub fn parent(&self) -> Option<PathBuf> {
        self.current()?.parent().map(Path::to_path_buf)
    }

    /// Records a navigation that succeeded. A failed navigation must not call
    /// this, so the pane keeps showing the previous folder.
    pub fn complete(&mut self, dir: PathBuf) {
        self.current = Some(dir);
    }
}

/// Turns text typed in the path bar into a path: `~` means `home`, relative
/// input is resolved against `current`, and `.`/`..` are removed lexically.
/// Returns `None` for empty input.
pub fn resolve_input(input: &str, current: &Path, home: &Path) -> Option<PathBuf> {
    if input.is_empty() {
        return None;
    }
    let path = if input == "~" {
        home.to_path_buf()
    } else if let Some(rest) = input.strip_prefix("~/") {
        home.join(rest)
    } else {
        // Joining an absolute path replaces `current` entirely.
        current.join(input)
    };
    Some(normalize(&path))
}

fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_without_a_folder() {
        let state = PaneState::new();
        assert_eq!(state.current(), None);
        assert_eq!(state.parent(), None);
    }

    #[test]
    fn parent_is_lexical_and_stops_at_root() {
        let mut state = PaneState::new();
        state.complete(PathBuf::from("/home/ana/link-to-elsewhere"));
        assert_eq!(state.parent(), Some(PathBuf::from("/home/ana")));

        state.complete(PathBuf::from("/"));
        assert_eq!(state.parent(), None);
    }

    #[test]
    fn resolves_typed_paths() {
        let current = Path::new("/home/ana/Projects");
        let home = Path::new("/home/ana");
        let resolve = |input| resolve_input(input, current, home);

        assert_eq!(resolve(""), None);
        assert_eq!(resolve("/etc"), Some(PathBuf::from("/etc")));
        assert_eq!(resolve("~"), Some(PathBuf::from("/home/ana")));
        assert_eq!(resolve("~/Music"), Some(PathBuf::from("/home/ana/Music")));
        assert_eq!(
            resolve("app/src"),
            Some(PathBuf::from("/home/ana/Projects/app/src"))
        );
        assert_eq!(
            resolve("../Music/./x"),
            Some(PathBuf::from("/home/ana/Music/x"))
        );
        assert_eq!(resolve("/../.."), Some(PathBuf::from("/")));
        assert_eq!(
            resolve(" spaced name "),
            Some(PathBuf::from("/home/ana/Projects/ spaced name "))
        );
    }
}
