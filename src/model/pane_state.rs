use std::path::{Component, Path, PathBuf};

/// How many folders the back history keeps.
const MAX_HISTORY: usize = 100;

/// Why a navigation happened; decides how history changes when it succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavKind {
    /// Opening a folder: becomes a new history entry.
    Visit,
    Back,
    Forward,
    /// Re-reading the current folder: history stays as it is.
    Reload,
    /// Re-reading it because something changed there, not on request: it
    /// must not disturb what the user is doing.
    AutoRefresh,
}

/// Navigation state of one pane, independent of GTK: the current folder
/// and its own back/forward history.
#[derive(Debug, Default, Clone)]
pub struct PaneState {
    current: Option<PathBuf>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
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

    /// Where Back would go.
    pub fn back_target(&self) -> Option<&Path> {
        self.back.last().map(PathBuf::as_path)
    }

    /// Where Forward would go.
    pub fn forward_target(&self) -> Option<&Path> {
        self.forward.last().map(PathBuf::as_path)
    }

    /// Records a navigation that succeeded. A failed navigation must call
    /// [`PaneState::fail`] instead, so the pane keeps the previous folder.
    pub fn complete(&mut self, dir: PathBuf, kind: NavKind) {
        let Some(current) = self.current.take() else {
            self.current = Some(dir);
            return;
        };

        match kind {
            NavKind::Back if self.back.last() == Some(&dir) => {
                self.back.pop();
                self.forward.push(current);
            }
            NavKind::Forward if self.forward.last() == Some(&dir) => {
                self.forward.pop();
                self.back.push(current);
            }
            // Reloading or re-opening the same folder adds no duplicate entry.
            _ if current == dir => {}
            _ => {
                self.back.push(current);
                if self.back.len() > MAX_HISTORY {
                    self.back.remove(0);
                }
                self.forward.clear();
            }
        }
        self.current = Some(dir);
    }

    /// Records a navigation that failed. The current folder stays; a Back or
    /// Forward target that no longer opens is dropped so the next step can
    /// go past it instead of failing again.
    pub fn fail(&mut self, dir: &Path, kind: NavKind) {
        let stack = match kind {
            NavKind::Back => &mut self.back,
            NavKind::Forward => &mut self.forward,
            NavKind::Visit | NavKind::Reload | NavKind::AutoRefresh => return,
        };
        if stack.last().map(PathBuf::as_path) == Some(dir) {
            stack.pop();
        }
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
        state.complete(PathBuf::from("/home/ana/link-to-elsewhere"), NavKind::Visit);
        assert_eq!(state.parent(), Some(PathBuf::from("/home/ana")));

        state.complete(PathBuf::from("/"), NavKind::Visit);
        assert_eq!(state.parent(), None);
    }

    fn visit(state: &mut PaneState, dir: &str) {
        state.complete(PathBuf::from(dir), NavKind::Visit);
    }

    #[test]
    fn back_and_forward_walk_the_history() {
        let mut state = PaneState::new();
        visit(&mut state, "/a");
        visit(&mut state, "/a/b");
        visit(&mut state, "/a/b/c");
        assert_eq!(state.back_target(), Some(Path::new("/a/b")));
        assert_eq!(state.forward_target(), None);

        state.complete(PathBuf::from("/a/b"), NavKind::Back);
        assert_eq!(state.current(), Some(Path::new("/a/b")));
        assert_eq!(state.back_target(), Some(Path::new("/a")));
        assert_eq!(state.forward_target(), Some(Path::new("/a/b/c")));

        state.complete(PathBuf::from("/a/b/c"), NavKind::Forward);
        assert_eq!(state.current(), Some(Path::new("/a/b/c")));
        assert_eq!(state.forward_target(), None);
    }

    #[test]
    fn visiting_clears_forward_history() {
        let mut state = PaneState::new();
        visit(&mut state, "/a");
        visit(&mut state, "/b");
        state.complete(PathBuf::from("/a"), NavKind::Back);
        visit(&mut state, "/c");
        assert_eq!(state.forward_target(), None);
        assert_eq!(state.back_target(), Some(Path::new("/a")));
    }

    #[test]
    fn same_folder_and_reload_add_no_entries() {
        let mut state = PaneState::new();
        visit(&mut state, "/a");
        visit(&mut state, "/b");
        visit(&mut state, "/b");
        state.complete(PathBuf::from("/b"), NavKind::Reload);
        assert_eq!(state.back_target(), Some(Path::new("/a")));
        state.complete(PathBuf::from("/a"), NavKind::Back);
        assert_eq!(state.back_target(), None);
    }

    #[test]
    fn failed_back_target_is_dropped() {
        let mut state = PaneState::new();
        visit(&mut state, "/a");
        visit(&mut state, "/gone");
        visit(&mut state, "/c");
        state.fail(Path::new("/gone"), NavKind::Back);
        assert_eq!(state.current(), Some(Path::new("/c")));
        assert_eq!(state.back_target(), Some(Path::new("/a")));
    }

    #[test]
    fn failed_visit_changes_nothing() {
        let mut state = PaneState::new();
        visit(&mut state, "/a");
        visit(&mut state, "/b");
        state.fail(Path::new("/locked"), NavKind::Visit);
        assert_eq!(state.current(), Some(Path::new("/b")));
        assert_eq!(state.back_target(), Some(Path::new("/a")));
    }

    #[test]
    fn history_is_bounded() {
        let mut state = PaneState::new();
        for i in 0..=MAX_HISTORY + 10 {
            visit(&mut state, &format!("/d{i}"));
        }
        let mut steps = 0;
        while let Some(target) = state.back_target().map(Path::to_path_buf) {
            state.complete(target, NavKind::Back);
            steps += 1;
        }
        assert_eq!(steps, MAX_HISTORY);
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
