//! Create, rename and job tests. Everything writes only inside temporary
//! directories.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::sync::mpsc;
use std::time::Duration;

use ferrofiles::fs::{FsError, NameProblem, create_dir, rename};
use ferrofiles::operations::{self, CancelToken, Job, JobEvent, Outcome};
use tempfile::TempDir;

fn name(text: &str) -> &OsStr {
    OsStr::new(text)
}

// --- create_dir ---------------------------------------------------------

#[test]
fn creates_a_folder_and_returns_its_path() {
    let tmp = TempDir::new().unwrap();
    let path = create_dir(tmp.path(), name("New folder")).unwrap();
    assert_eq!(path, tmp.path().join("New folder"));
    assert!(path.is_dir());
}

#[test]
fn creation_never_replaces_existing_entries() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir(tmp.path().join("taken")).unwrap();
    fs::write(tmp.path().join("file"), b"keep me").unwrap();

    let err = create_dir(tmp.path(), name("taken")).unwrap_err();
    assert!(matches!(err, FsError::AlreadyExists { .. }), "{err:?}");

    let err = create_dir(tmp.path(), name("file")).unwrap_err();
    assert!(matches!(err, FsError::AlreadyExists { .. }), "{err:?}");
    assert_eq!(fs::read(tmp.path().join("file")).unwrap(), b"keep me");
}

#[test]
fn creation_rejects_invalid_names_without_touching_disk() {
    let tmp = TempDir::new().unwrap();
    for (bad, problem) in [
        ("", NameProblem::Empty),
        (".", NameProblem::DotOrDotDot),
        ("..", NameProblem::DotOrDotDot),
        ("a/b", NameProblem::ContainsSlash),
        ("../escape", NameProblem::ContainsSlash),
    ] {
        let err = create_dir(tmp.path(), name(bad)).unwrap_err();
        assert!(
            matches!(err, FsError::InvalidName { problem: p, .. } if p == problem),
            "{bad:?}: {err:?}"
        );
    }
    let nul = create_dir(tmp.path(), OsStr::from_bytes(b"a\0b")).unwrap_err();
    assert!(matches!(nul, FsError::InvalidName { .. }));

    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    assert!(!tmp.path().parent().unwrap().join("escape").exists());
}

#[test]
fn creates_non_utf8_names_exactly() {
    let tmp = TempDir::new().unwrap();
    let raw = OsStr::from_bytes(b"dosar-\xe9");
    let path = create_dir(tmp.path(), raw).unwrap();
    assert_eq!(path.file_name().unwrap().as_bytes(), b"dosar-\xe9");
    assert!(path.is_dir());
}

#[test]
fn creation_in_missing_parent_fails() {
    let tmp = TempDir::new().unwrap();
    let err = create_dir(&tmp.path().join("missing"), name("x")).unwrap_err();
    assert!(matches!(err, FsError::NotFound { .. }), "{err:?}");
}

// --- rename -------------------------------------------------------------

#[test]
fn renames_a_file_and_keeps_its_content() {
    let tmp = TempDir::new().unwrap();
    let old = tmp.path().join("draft.txt");
    fs::write(&old, b"content").unwrap();

    let new = rename(&old, name("final.txt")).unwrap();
    assert_eq!(new, tmp.path().join("final.txt"));
    assert!(!old.exists());
    assert_eq!(fs::read(&new).unwrap(), b"content");
}

#[test]
fn rename_never_overwrites_files_or_folders() {
    let tmp = TempDir::new().unwrap();
    let source = tmp.path().join("source");
    fs::write(&source, b"source").unwrap();
    fs::write(tmp.path().join("target"), b"target").unwrap();
    fs::create_dir(tmp.path().join("folder")).unwrap();

    for existing in ["target", "folder"] {
        let err = rename(&source, name(existing)).unwrap_err();
        assert!(matches!(err, FsError::AlreadyExists { .. }), "{err:?}");
    }
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert_eq!(fs::read(tmp.path().join("target")).unwrap(), b"target");
    assert!(tmp.path().join("folder").is_dir());
}

#[test]
fn renaming_to_the_same_name_is_a_no_op() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("same");
    fs::write(&path, b"x").unwrap();
    assert_eq!(rename(&path, name("same")).unwrap(), path);
    assert_eq!(fs::read(&path).unwrap(), b"x");
}

#[test]
fn renames_folders_with_their_contents() {
    let tmp = TempDir::new().unwrap();
    let old = tmp.path().join("old");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("inside.txt"), b"x").unwrap();

    let new = rename(&old, name("new")).unwrap();
    assert!(new.join("inside.txt").is_file());
}

#[test]
fn renames_the_link_not_its_target() {
    let tmp = TempDir::new().unwrap();
    let target = tmp.path().join("target.txt");
    fs::write(&target, b"x").unwrap();
    let link = tmp.path().join("link");
    symlink(&target, &link).unwrap();

    let renamed = rename(&link, name("renamed-link")).unwrap();
    assert!(
        fs::symlink_metadata(&renamed)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(target.is_file(), "the target keeps its name");

    // Broken links can be renamed too.
    let broken = tmp.path().join("broken");
    symlink(tmp.path().join("missing"), &broken).unwrap();
    assert!(rename(&broken, name("still-broken")).is_ok());
}

#[test]
fn rename_rejects_invalid_names_and_missing_sources() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("file");
    fs::write(&path, b"x").unwrap();

    for bad in ["", ".", "..", "sub/dir", "../outside"] {
        let err = rename(&path, name(bad)).unwrap_err();
        assert!(
            matches!(err, FsError::InvalidName { .. }),
            "{bad:?}: {err:?}"
        );
    }
    assert!(path.exists());

    let err = rename(&tmp.path().join("missing"), name("x")).unwrap_err();
    assert!(matches!(err, FsError::NotFound { .. }), "{err:?}");
}

#[test]
fn renames_to_and_from_non_utf8_names() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("plain");
    fs::write(&path, b"x").unwrap();

    let raw = OsStr::from_bytes(b"caf\xe9");
    let renamed = rename(&path, raw).unwrap();
    assert_eq!(renamed.file_name().unwrap().as_bytes(), b"caf\xe9");

    let back = rename(&renamed, name("plain-again")).unwrap();
    assert!(back.is_file());
}

// --- jobs ---------------------------------------------------------------

#[test]
fn cancelled_job_does_nothing() {
    let tmp = TempDir::new().unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();

    let job = Job::CreateFolder {
        parent: tmp.path().to_path_buf(),
        name: "never".into(),
    };
    let report = operations::execute(&job, &cancel, &mut |_| {});

    assert!(report.cancelled);
    assert!(!report.is_success());
    assert!(matches!(report.outcomes[0], Outcome::Cancelled { .. }));
    assert!(!tmp.path().join("never").exists());
}

#[test]
fn failed_job_reports_the_error_per_entry() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir(tmp.path().join("taken")).unwrap();
    let job = Job::CreateFolder {
        parent: tmp.path().to_path_buf(),
        name: "taken".into(),
    };
    let report = operations::execute(&job, &CancelToken::new(), &mut |_| {});

    assert!(!report.is_success());
    let errors: Vec<_> = report.errors().collect();
    assert_eq!(errors.len(), 1);
    assert!(matches!(errors[0], FsError::AlreadyExists { .. }));
}

#[test]
fn jobs_run_on_a_worker_and_report_back() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("a.txt");
    fs::write(&file, b"x").unwrap();
    let job = Job::Rename {
        path: file.clone(),
        new_name: "b.txt".into(),
    };

    let (tx, rx) = mpsc::channel();
    let handle = operations::spawn(
        move |cancel, progress| operations::execute(&job, cancel, progress),
        move |event| {
            let _ = tx.send(event);
        },
    )
    .unwrap();

    let mut progress_events = 0;
    let report = loop {
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            JobEvent::Progress(_) => progress_events += 1,
            JobEvent::Finished(report) => break report,
        }
    };
    handle.join();

    assert!(report.is_success());
    assert!(progress_events > 0);
    assert_eq!(
        report.done_paths().next(),
        Some(tmp.path().join("b.txt").as_path())
    );
    assert!(!file.exists());
}
