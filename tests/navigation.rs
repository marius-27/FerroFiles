//! Pane navigation scenarios, driven the same way the UI drives them:
//! list the folder first, then update the pane state only on success.
//! Everything runs inside temporary directories.

use std::fs;
use std::path::{Path, PathBuf};

use ferrofiles::fs::list_dir;
use ferrofiles::model::{NavKind, PaneState, RequestTracker, resolve_input};
use tempfile::TempDir;

/// What FilePane does: read the folder, then complete or fail.
fn open(state: &mut PaneState, dir: &Path, kind: NavKind) -> bool {
    match list_dir(dir) {
        Ok(_) => {
            state.complete(dir.to_path_buf(), kind);
            true
        }
        Err(_) => {
            state.fail(dir, kind);
            false
        }
    }
}

fn back(state: &mut PaneState) -> bool {
    let target = state
        .back_target()
        .map(Path::to_path_buf)
        .expect("back target");
    open(state, &target, NavKind::Back)
}

fn tree() -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("a");
    let b = a.join("b");
    let c = tmp.path().join("c");
    fs::create_dir_all(&b).unwrap();
    fs::create_dir(&c).unwrap();
    (tmp, a, b, c)
}

#[test]
fn two_panes_keep_independent_state_and_history() {
    let (_tmp, a, b, c) = tree();
    let mut left = PaneState::new();
    let mut right = PaneState::new();

    assert!(open(&mut left, &a, NavKind::Visit));
    assert!(open(&mut left, &b, NavKind::Visit));
    assert!(open(&mut right, &c, NavKind::Visit));

    assert_eq!(left.current(), Some(b.as_path()));
    assert_eq!(left.back_target(), Some(a.as_path()));
    assert_eq!(right.current(), Some(c.as_path()));
    assert_eq!(right.back_target(), None);

    assert!(back(&mut left));
    assert_eq!(left.current(), Some(a.as_path()));
    assert_eq!(
        right.current(),
        Some(c.as_path()),
        "right pane is untouched"
    );
}

#[test]
fn failed_navigation_keeps_the_current_folder() {
    let (tmp, a, _b, _c) = tree();
    let mut state = PaneState::new();
    assert!(open(&mut state, &a, NavKind::Visit));

    let missing = tmp.path().join("missing");
    assert!(!open(&mut state, &missing, NavKind::Visit));
    assert_eq!(state.current(), Some(a.as_path()));
    assert_eq!(state.back_target(), None, "failure adds no history entry");

    let file = tmp.path().join("file.txt");
    fs::write(&file, b"x").unwrap();
    assert!(!open(&mut state, &file, NavKind::Visit));
    assert_eq!(state.current(), Some(a.as_path()));
}

#[test]
fn back_skips_a_folder_deleted_meanwhile() {
    let (_tmp, a, b, c) = tree();
    let mut state = PaneState::new();
    for dir in [&a, &b, &c] {
        assert!(open(&mut state, dir, NavKind::Visit));
    }

    fs::remove_dir(&b).unwrap();
    assert!(!back(&mut state), "b no longer exists");
    assert_eq!(state.current(), Some(c.as_path()));

    assert!(back(&mut state), "next Back goes past the deleted folder");
    assert_eq!(state.current(), Some(a.as_path()));
    assert_eq!(state.forward_target(), Some(c.as_path()));
}

#[test]
fn going_up_and_forward_again() {
    let (_tmp, a, b, _c) = tree();
    let mut state = PaneState::new();
    assert!(open(&mut state, &b, NavKind::Visit));

    let parent = state.parent().unwrap();
    assert_eq!(parent, a);
    assert!(open(&mut state, &parent, NavKind::Visit));
    assert!(back(&mut state));
    assert_eq!(state.current(), Some(b.as_path()));

    let forward = state.forward_target().map(Path::to_path_buf).unwrap();
    assert!(open(&mut state, &forward, NavKind::Forward));
    assert_eq!(state.current(), Some(a.as_path()));
}

#[test]
fn delayed_result_does_not_replace_newer_navigation() {
    let (_tmp, a, _b, c) = tree();
    let mut state = PaneState::new();
    let mut requests = RequestTracker::new();

    // The user opens `a`, then `c` before `a` has finished loading.
    let slow = requests.begin();
    let fast = requests.begin();

    // `c` finishes first and is applied.
    if requests.finish(fast) {
        assert!(open(&mut state, &c, NavKind::Visit));
    }
    // `a` arrives late and must be ignored.
    if requests.finish(slow) {
        open(&mut state, &a, NavKind::Visit);
    }

    assert_eq!(state.current(), Some(c.as_path()));
    assert_eq!(state.back_target(), None);
}

#[test]
fn typed_relative_path_opens_inside_current_folder() {
    let (tmp, a, b, _c) = tree();
    let mut state = PaneState::new();
    assert!(open(&mut state, &a, NavKind::Visit));

    let target = resolve_input("b/../b", state.current().unwrap(), tmp.path()).unwrap();
    assert_eq!(target, b);
    assert!(open(&mut state, &target, NavKind::Visit));
    assert_eq!(state.back_target(), Some(a.as_path()));
}
