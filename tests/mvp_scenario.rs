//! The MVP workflow end to end, through the same jobs the UI runs:
//! create a folder, rename it, copy into it, move out of it, refuse a
//! conflict, then trash. Everything happens in a temporary directory;
//! HOME and XDG_DATA_HOME point there too, so the real trash is untouched.
//!
//! GLib reads those variables once per process, so this file holds a
//! single test that sets them before any GIO call.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use ferrofiles::fs::{FsError, list_dir};
use ferrofiles::model::{SortOrder, visible_entries};
use ferrofiles::operations::{self, CancelToken, Job, JobEvent, JobReport};
use tempfile::TempDir;

/// Runs `job` on a worker thread, like the UI does, and waits for it.
fn run(job: Job) -> JobReport {
    let (sender, receiver) = std::sync::mpsc::channel();
    let handle = operations::spawn(
        move |cancel: &CancelToken, progress: &mut dyn FnMut(operations::Progress)| {
            operations::execute(&job, cancel, progress)
        },
        move |event| {
            if let JobEvent::Finished(report) = event {
                let _ = sender.send(report);
            }
        },
    )
    .unwrap();
    let report = receiver.recv().unwrap();
    handle.join();
    report
}

/// Visible names in `dir`, in the order the pane would show them.
fn shown(dir: &Path) -> Vec<String> {
    let listing = list_dir(dir).unwrap();
    visible_entries(&listing.entries, false, SortOrder::default())
        .iter()
        .map(|entry| entry.display_name().into_owned())
        .collect()
}

#[test]
fn mvp_workflow_in_a_test_folder() {
    let root = TempDir::new().unwrap();
    let data_home = root.path().join("data");
    fs::create_dir(&data_home).unwrap();
    // SAFETY: the only test in this binary, before any GIO call.
    unsafe {
        std::env::set_var("HOME", root.path());
        std::env::set_var("XDG_DATA_HOME", &data_home);
    }

    let left = root.path().join("left");
    let right = root.path().join("right");
    fs::create_dir(&left).unwrap();
    fs::create_dir(&right).unwrap();
    fs::write(left.join("report.txt"), "quarterly").unwrap();
    fs::write(left.join(".hidden"), "secret").unwrap();
    assert_eq!(shown(&left), ["report.txt"]);

    // F7: new folder on the right.
    let report = run(Job::CreateFolder {
        parent: right.clone(),
        name: OsString::from("New folder"),
    });
    assert!(report.is_success(), "{report:?}");

    // F2: rename it.
    let report = run(Job::Rename {
        path: right.join("New folder"),
        new_name: OsString::from("Archive"),
    });
    assert!(report.is_success(), "{report:?}");
    let archive = right.join("Archive");
    assert_eq!(shown(&right), ["Archive"]);

    // F5: copy the file into it; the original stays.
    let report = run(Job::Copy {
        sources: vec![left.join("report.txt")],
        destination: archive.clone(),
    });
    assert!(report.is_success(), "{report:?}");
    assert_eq!(fs::read(archive.join("report.txt")).unwrap(), b"quarterly");
    assert!(left.join("report.txt").exists());

    // F5 again: the copy exists, so nothing is overwritten.
    fs::write(left.join("report.txt"), "changed").unwrap();
    let report = run(Job::Copy {
        sources: vec![left.join("report.txt")],
        destination: archive.clone(),
    });
    assert!(matches!(
        report.errors().next(),
        Some(FsError::AlreadyExists { .. })
    ));
    assert_eq!(fs::read(archive.join("report.txt")).unwrap(), b"quarterly");

    // F6: move the whole folder to the left.
    let report = run(Job::Move {
        sources: vec![archive.clone()],
        destination: left.clone(),
    });
    assert!(report.is_success(), "{report:?}");
    assert!(!archive.exists());
    assert_eq!(shown(&left), ["Archive", "report.txt"]);

    // Delete: trash both; nothing is deleted permanently.
    let paths: Vec<PathBuf> = vec![left.join("Archive"), left.join("report.txt")];
    let report = run(Job::Trash { paths });
    assert!(report.is_success(), "{report:?}");
    assert!(shown(&left).is_empty());
    let trashed = data_home.join("Trash/files");
    assert_eq!(
        fs::read(trashed.join("Archive/report.txt")).unwrap(),
        b"quarterly"
    );
    assert_eq!(fs::read(trashed.join("report.txt")).unwrap(), b"changed");
    // The hidden file was never selected and is still there.
    assert!(left.join(".hidden").exists());
}
