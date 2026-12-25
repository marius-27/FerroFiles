//! Trash tests. HOME and XDG_DATA_HOME point into a temporary directory,
//! so GIO uses a home trash there and the user's real trash is never
//! touched. (GIO picks the home trash only for files on the same
//! filesystem as HOME.)
//!
//! GLib reads these variables once per process, so this file holds a
//! single test that sets them before any GIO call.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use ferrofiles::fs::{FsError, trash};
use ferrofiles::operations::{CancelToken, Job, Outcome, execute};
use tempfile::TempDir;

/// The original path GIO recorded in the `.trashinfo` file for `name`.
fn recorded_path(trash_dir: &Path, name: &str) -> String {
    let info = fs::read_to_string(trash_dir.join(format!("info/{name}.trashinfo"))).unwrap();
    info.lines()
        .find_map(|line| line.strip_prefix("Path="))
        .unwrap()
        .to_owned()
}

#[test]
fn trash_moves_entries_into_the_trash() {
    let root = TempDir::new().unwrap();
    let data_home = root.path().join("data");
    fs::create_dir(&data_home).unwrap();
    // SAFETY: this is the only test in this binary, so no other thread
    // reads the environment concurrently; it runs before any GIO call.
    unsafe {
        std::env::set_var("HOME", root.path());
        std::env::set_var("XDG_DATA_HOME", &data_home);
    }
    let trash_dir = data_home.join("Trash");

    let work = root.path().join("work");
    fs::create_dir_all(work.join("folder/inner")).unwrap();
    fs::write(work.join("note.txt"), "keep me").unwrap();
    fs::write(work.join("folder/inner/x"), "x").unwrap();
    fs::write(work.join("target.txt"), "target").unwrap();
    symlink("target.txt", work.join("link")).unwrap();

    // A file: gone from its folder, content intact in the trash.
    trash(&work.join("note.txt")).unwrap();
    assert!(!work.join("note.txt").exists());
    assert_eq!(
        fs::read(trash_dir.join("files/note.txt")).unwrap(),
        b"keep me"
    );
    assert!(recorded_path(&trash_dir, "note.txt").ends_with("/work/note.txt"));

    // A folder with contents.
    trash(&work.join("folder")).unwrap();
    assert!(!work.join("folder").exists());
    assert!(trash_dir.join("files/folder/inner/x").exists());

    // A link is trashed as itself; its target stays.
    trash(&work.join("link")).unwrap();
    assert!(fs::symlink_metadata(work.join("link")).is_err());
    assert_eq!(fs::read(work.join("target.txt")).unwrap(), b"target");

    // Missing paths are reported, not ignored.
    let error = trash(&work.join("missing")).unwrap_err();
    assert!(matches!(error, FsError::NotFound { .. }), "{error:?}");

    // The job: one outcome per path, a failure does not stop the others.
    fs::write(work.join("a"), "a").unwrap();
    let job = Job::Trash {
        paths: vec![
            work.join("a"),
            work.join("missing"),
            work.join("target.txt"),
        ],
    };
    let report = execute(&job, &CancelToken::new(), &mut |_| {});
    assert_eq!(report.done_paths().count(), 2);
    assert!(matches!(
        report.outcomes[1],
        Outcome::Failed {
            error: FsError::NotFound { .. },
            ..
        }
    ));
    assert!(!work.join("a").exists() && !work.join("target.txt").exists());

    // A cancelled job trashes nothing.
    fs::write(work.join("b"), "b").unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let job = Job::Trash {
        paths: vec![work.join("b")],
    };
    let report = execute(&job, &cancel, &mut |_| {});
    assert!(report.cancelled);
    assert!(work.join("b").exists());
}
