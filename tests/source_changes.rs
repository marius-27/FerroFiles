//! Sources that another program changes while they are copied or moved.
//! Each test reproduces a defect that was fixed.
//! Everything runs inside temporary directories.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use ferrofiles::fs::FsError;
use ferrofiles::operations::{
    CancelToken, Job, JobReport, MoveOptions, Progress, execute, move_entries,
};
use tempfile::TempDir;

struct Folders {
    _tmp: TempDir,
    from: PathBuf,
    to: PathBuf,
}

fn folders() -> Folders {
    let tmp = TempDir::new().unwrap();
    let (from, to) = (tmp.path().join("from"), tmp.path().join("to"));
    fs::create_dir(&from).unwrap();
    fs::create_dir(&to).unwrap();
    Folders {
        _tmp: tmp,
        from,
        to,
    }
}

fn copy(source: &Path, destination: &Path, progress: &mut dyn FnMut(Progress)) -> JobReport {
    let job = Job::Copy {
        sources: vec![source.to_path_buf()],
        destination: destination.to_path_buf(),
    };
    execute(&job, &CancelToken::new(), progress)
}

/// A move that copies, verifies and removes, as between two disks.
fn move_between_disks(
    source: &Path,
    destination: &Path,
    progress: &mut dyn FnMut(Progress),
) -> JobReport {
    let options = MoveOptions {
        simulate_cross_device: true,
    };
    let sources = [source.to_path_buf()];
    move_entries(
        &sources,
        destination,
        &CancelToken::new(),
        progress,
        options,
    )
}

fn count(dir: &Path) -> usize {
    fs::read_dir(dir).unwrap().count()
}

/// Calls `action` with every progress report. The pause makes sure that no
/// report is skipped as too soon after the previous one.
fn slowly(mut action: impl FnMut(Progress)) -> impl FnMut(Progress) {
    move |progress| {
        action(progress);
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
}

/// Defect: the source was removed even if it had changed after it was
/// copied, losing the change.
#[test]
fn a_file_changed_during_a_move_is_not_removed() {
    for same_size in [false, true] {
        let f = folders();
        let tree = f.from.join("tree");
        fs::create_dir(&tree).unwrap();
        let edited = tree.join("a");
        fs::write(&edited, "draft").unwrap();
        fs::write(tree.join("b"), "other").unwrap();
        let new_text = if same_size {
            "FINAL"
        } else {
            "draft, continued"
        };

        let copied = f.to.join("tree/a");
        let mut changed = false;
        let mut progress = slowly(|_| {
            if copied.exists() && !changed {
                changed = true;
                fs::write(&edited, new_text).unwrap();
            }
        });
        let report = move_between_disks(&tree, &f.to, &mut progress);
        assert!(matches!(
            report.errors().next(),
            Some(FsError::SourceChanged { .. })
        ));
        assert_eq!(fs::read_to_string(&edited).unwrap(), new_text);
    }
}

/// Defect: opening a pipe waits for a writer, so the job hung for ever.
#[test]
fn a_file_replaced_by_a_pipe_or_link_during_a_copy_is_refused() {
    for replacement in ["pipe", "link"] {
        let f = folders();
        let tree = f.from.join("tree");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("a"), "first").unwrap();
        let swapped = tree.join("b");
        fs::write(&swapped, "second").unwrap();
        let secret = f.from.join("secret");
        fs::write(&secret, "secret").unwrap();

        let (send, receive) = std::sync::mpsc::channel();
        let (tree_in, to) = (tree.clone(), f.to.clone());
        std::thread::spawn(move || {
            let mut done = false;
            let mut progress = slowly(|p| {
                if p.done > 0 && !done {
                    done = true;
                    fs::remove_file(&swapped).unwrap();
                    if replacement == "pipe" {
                        let made = std::process::Command::new("mkfifo").arg(&swapped).status();
                        assert!(made.unwrap().success());
                    } else {
                        symlink(&secret, &swapped).unwrap();
                    }
                }
            });
            let _ = send.send(copy(&tree_in, &to, &mut progress));
        });
        let report = receive
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("the copy hangs on a {replacement}"));
        assert!(!report.is_success(), "{replacement}");
        assert_eq!(count(&f.to), 0);
    }
}

/// Removing one hard link changes the others' metadata; that must not look
/// like a change made by somebody else.
#[test]
fn hard_links_in_the_source_do_not_look_like_changes() {
    let f = folders();
    let tree = f.from.join("tree");
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("a"), "same").unwrap();
    fs::hard_link(tree.join("a"), tree.join("b")).unwrap();
    let report = move_between_disks(&tree, &f.to, &mut |_| {});
    assert!(report.is_success(), "{report:?}");
    assert!(!tree.exists());
}
