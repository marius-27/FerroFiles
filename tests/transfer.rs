//! Copy and move tests. Everything writes only inside temporary
//! directories.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use ferrofiles::fs::FsError;
use ferrofiles::operations::{
    CancelToken, JobReport, MoveOptions, Outcome, Progress, copy_entries, move_entries,
};
use tempfile::TempDir;

/// `src/` and `dst/` folders inside a fresh temporary directory.
struct Folders {
    _root: TempDir,
    src: PathBuf,
    dst: PathBuf,
}

fn folders() -> Folders {
    let root = TempDir::new().unwrap();
    let src = root.path().join("src");
    let dst = root.path().join("dst");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    Folders {
        _root: root,
        src,
        dst,
    }
}

/// A small tree: tree/{a.txt, empty.txt, link -> a.txt, sub/b.bin}.
fn make_tree(parent: &Path) -> PathBuf {
    let tree = parent.join("tree");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::write(tree.join("a.txt"), "alpha").unwrap();
    fs::write(tree.join("empty.txt"), "").unwrap();
    fs::write(tree.join("sub/b.bin"), vec![7u8; 300_000]).unwrap();
    symlink("a.txt", tree.join("link")).unwrap();
    tree
}

fn assert_tree(tree: &Path) {
    assert_eq!(fs::read(tree.join("a.txt")).unwrap(), b"alpha");
    assert_eq!(fs::read(tree.join("empty.txt")).unwrap(), b"");
    assert_eq!(
        fs::read(tree.join("sub/b.bin")).unwrap(),
        vec![7u8; 300_000]
    );
    assert_eq!(
        fs::read_link(tree.join("link")).unwrap(),
        Path::new("a.txt")
    );
}

fn copy(sources: &[PathBuf], destination: &Path) -> JobReport {
    copy_entries(sources, destination, &CancelToken::new(), &mut |_| {})
}

fn move_with(sources: &[PathBuf], destination: &Path, cross_device: bool) -> JobReport {
    let options = MoveOptions {
        simulate_cross_device: cross_device,
    };
    move_entries(
        sources,
        destination,
        &CancelToken::new(),
        &mut |_| {},
        options,
    )
}

fn only_error(report: &JobReport) -> &FsError {
    let errors: Vec<_> = report.errors().collect();
    assert_eq!(errors.len(), 1, "{report:?}");
    errors[0]
}

/// Names in `dir`, including hidden ones, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

// --- copy ---------------------------------------------------------------

#[test]
fn copies_an_empty_file() {
    let f = folders();
    fs::write(f.src.join("empty"), "").unwrap();
    let report = copy(&[f.src.join("empty")], &f.dst);
    assert!(report.is_success(), "{report:?}");
    assert_eq!(fs::read(f.dst.join("empty")).unwrap(), b"");
}

#[test]
fn copies_a_tree_recursively_keeping_links_and_source() {
    let f = folders();
    let tree = make_tree(&f.src);
    let report = copy(std::slice::from_ref(&tree), &f.dst);
    assert!(report.is_success(), "{report:?}");
    assert_tree(&f.dst.join("tree"));
    assert_tree(&tree);
}

#[test]
fn copy_keeps_folder_permissions() {
    let f = folders();
    let tree = make_tree(&f.src);
    fs::set_permissions(tree.join("sub"), fs::Permissions::from_mode(0o750)).unwrap();
    assert!(copy(&[tree], &f.dst).is_success());
    let mode = fs::metadata(f.dst.join("tree/sub"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o750);
}

#[test]
fn copy_refuses_existing_target_without_touching_it() {
    let f = folders();
    fs::write(f.src.join("note.txt"), "new").unwrap();
    fs::write(f.dst.join("note.txt"), "old").unwrap();
    let report = copy(&[f.src.join("note.txt")], &f.dst);
    assert!(matches!(only_error(&report), FsError::AlreadyExists { .. }));
    assert_eq!(fs::read(f.dst.join("note.txt")).unwrap(), b"old");
    assert_eq!(names(&f.dst), ["note.txt"]);
}

#[test]
fn conflict_on_one_item_does_not_stop_the_others() {
    let f = folders();
    fs::write(f.src.join("a"), "a").unwrap();
    fs::write(f.src.join("b"), "b").unwrap();
    fs::write(f.dst.join("a"), "old").unwrap();
    let report = copy(&[f.src.join("a"), f.src.join("b")], &f.dst);
    assert_eq!(report.done_paths().count(), 1);
    assert_eq!(report.errors().count(), 1);
    assert_eq!(fs::read(f.dst.join("b")).unwrap(), b"b");
}

#[test]
fn copy_into_the_same_folder_is_refused() {
    let f = folders();
    fs::write(f.src.join("a"), "a").unwrap();
    let report = copy(&[f.src.join("a")], &f.src);
    assert!(matches!(only_error(&report), FsError::SameLocation { .. }));
}

#[test]
fn copy_into_itself_or_a_descendant_is_refused() {
    let f = folders();
    let tree = make_tree(&f.src);
    for destination in [tree.clone(), tree.join("sub")] {
        let report = copy(std::slice::from_ref(&tree), &destination);
        assert!(
            matches!(only_error(&report), FsError::DestinationInsideSource { .. }),
            "{report:?}"
        );
    }
    assert_eq!(names(&tree.join("sub")), ["b.bin"]);
}

#[test]
fn descendant_check_sees_through_symlinked_destinations() {
    let f = folders();
    let tree = make_tree(&f.src);
    // dst/alias -> src/tree/sub: still inside the source.
    symlink(tree.join("sub"), f.dst.join("alias")).unwrap();
    let report = copy(&[tree], &f.dst.join("alias"));
    assert!(matches!(
        only_error(&report),
        FsError::DestinationInsideSource { .. }
    ));
}

#[test]
fn symlink_to_a_folder_is_copied_as_a_link() {
    let f = folders();
    let tree = make_tree(&f.src);
    symlink(&tree, f.src.join("shortcut")).unwrap();
    assert!(copy(&[f.src.join("shortcut")], &f.dst).is_success());
    let copied = f.dst.join("shortcut");
    assert!(
        fs::symlink_metadata(&copied)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_link(copied).unwrap(), tree);
}

#[test]
fn special_files_fail_the_whole_entry_before_writing() {
    let f = folders();
    let tree = make_tree(&f.src);
    let socket = std::os::unix::net::UnixListener::bind(tree.join("sock")).unwrap();
    let report = copy(&[tree], &f.dst);
    assert!(matches!(only_error(&report), FsError::Unsupported { .. }));
    assert!(names(&f.dst).is_empty());
    drop(socket);
}

#[test]
fn progress_reaches_the_total() {
    let f = folders();
    let tree = make_tree(&f.src);
    let mut last: Option<Progress> = None;
    let report = copy_entries(&[tree], &f.dst, &CancelToken::new(), &mut |progress| {
        last = Some(progress)
    });
    assert!(report.is_success());
    let last = last.unwrap();
    assert_eq!(last.total, Some(300_005));
    assert_eq!(last.done, 300_005);
}

/// Progress callback that cancels once some bytes were copied. Waiting
/// longer than the 50 ms report interval makes the next report come from
/// the middle of the copy instead of after it.
fn cancel_mid_copy(cancel: &CancelToken, progress: &Progress) {
    if progress.done > 0 {
        cancel.cancel();
    }
    std::thread::sleep(std::time::Duration::from_millis(60));
}

#[test]
fn cancel_during_copy_removes_the_partial_tree() {
    let f = folders();
    let tree = make_tree(&f.src);
    let cancel = CancelToken::new();
    let report = copy_entries(
        std::slice::from_ref(&tree),
        &f.dst,
        &cancel,
        &mut |progress| cancel_mid_copy(&cancel, &progress),
    );
    assert!(report.cancelled, "{report:?}");
    assert_eq!(report.done_paths().count(), 0);
    assert!(names(&f.dst).is_empty(), "left: {:?}", names(&f.dst));
    assert_tree(&tree);
}

#[test]
fn cancel_marks_remaining_sources_cancelled() {
    let f = folders();
    for name in ["a", "b", "c"] {
        fs::write(f.src.join(name), name).unwrap();
    }
    let cancel = CancelToken::new();
    let sources = [f.src.join("a"), f.src.join("b"), f.src.join("c")];
    let report = copy_entries(&sources, &f.dst, &cancel, &mut |_| cancel.cancel());
    assert!(report.cancelled);
    assert_eq!(report.outcomes.len(), 3);
    assert!(
        report
            .outcomes
            .iter()
            .all(|outcome| matches!(outcome, Outcome::Cancelled { .. }))
    );
    assert!(names(&f.dst).is_empty());
}

// --- move ---------------------------------------------------------------

#[test]
fn move_on_one_filesystem_renames() {
    let f = folders();
    let tree = make_tree(&f.src);
    let report = move_with(std::slice::from_ref(&tree), &f.dst, false);
    assert!(report.is_success(), "{report:?}");
    assert_tree(&f.dst.join("tree"));
    assert!(!tree.exists());
}

#[test]
fn move_refuses_existing_target_and_keeps_both() {
    let f = folders();
    fs::write(f.src.join("a"), "new").unwrap();
    fs::write(f.dst.join("a"), "old").unwrap();
    for cross_device in [false, true] {
        let report = move_with(&[f.src.join("a")], &f.dst, cross_device);
        assert!(matches!(only_error(&report), FsError::AlreadyExists { .. }));
        assert_eq!(fs::read(f.src.join("a")).unwrap(), b"new");
        assert_eq!(fs::read(f.dst.join("a")).unwrap(), b"old");
    }
}

#[test]
fn move_into_a_descendant_is_refused() {
    let f = folders();
    let tree = make_tree(&f.src);
    let report = move_with(std::slice::from_ref(&tree), &tree.join("sub"), false);
    assert!(matches!(
        only_error(&report),
        FsError::DestinationInsideSource { .. }
    ));
    assert_tree(&tree);
}

#[test]
fn cross_device_move_copies_verifies_then_removes_source() {
    let f = folders();
    let tree = make_tree(&f.src);
    let report = move_with(std::slice::from_ref(&tree), &f.dst, true);
    assert!(report.is_success(), "{report:?}");
    assert_tree(&f.dst.join("tree"));
    assert!(!tree.exists());
    assert!(names(&f.src).is_empty());
}

#[test]
fn cancelled_cross_device_move_keeps_the_source() {
    let f = folders();
    let tree = make_tree(&f.src);
    let cancel = CancelToken::new();
    let options = MoveOptions {
        simulate_cross_device: true,
    };
    let sources = std::slice::from_ref(&tree);
    let report = move_entries(
        sources,
        &f.dst,
        &cancel,
        &mut |progress| cancel_mid_copy(&cancel, &progress),
        options,
    );
    assert!(report.cancelled);
    assert_tree(&tree);
    assert!(names(&f.dst).is_empty());
}

/// Running as root ignores permissions, so the removal cannot be made to fail.
fn running_as_root() -> bool {
    let probe = TempDir::new().unwrap();
    let locked = probe.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let writable = fs::write(locked.join("x"), "").is_ok();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    writable
}

#[test]
fn failed_source_removal_is_reported_and_copy_is_kept() {
    if running_as_root() {
        eprintln!("skipped: running as root");
        return;
    }
    let f = folders();
    fs::write(f.src.join("a"), "alpha").unwrap();
    // The source folder is read-only, so "a" cannot be removed from it.
    fs::set_permissions(&f.src, fs::Permissions::from_mode(0o555)).unwrap();
    let report = move_with(&[f.src.join("a")], &f.dst, true);
    fs::set_permissions(&f.src, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(matches!(
        only_error(&report),
        FsError::SourceNotRemoved { .. }
    ));
    assert_eq!(report.done_paths().count(), 0);
    assert_eq!(fs::read(f.src.join("a")).unwrap(), b"alpha");
    assert_eq!(fs::read(f.dst.join("a")).unwrap(), b"alpha");
}
