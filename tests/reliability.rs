//! End-to-end scenarios where something unusual happens: strange names,
//! many or deep entries, and files that change or vanish during a job.
//! Everything runs inside temporary directories.

use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use ferrofiles::fs::{FsError, list_dir};
use ferrofiles::operations::{
    CancelToken, Job, JobReport, MoveOptions, Outcome, Progress, execute, move_entries,
};
use ferrofiles::search::{KindFilter, NamePattern, SearchQuery, search};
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

fn run(job: &Job) -> JobReport {
    execute(job, &CancelToken::new(), &mut |_| {})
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

fn strange_names() -> Vec<Vec<u8>> {
    vec![
        b" spaces around ".to_vec(),
        b"new\nline\ttab".to_vec(),
        b"-rf".to_vec(),
        b"--help".to_vec(),
        b"*?[a]{b}".to_vec(),
        b"back\\slash \"quotes' $HOME `id`;&|".to_vec(),
        b"%20%s%n".to_vec(),
        b"...".to_vec(),
        b"~".to_vec(),
        "e\u{301} é ș 日本 👩‍👩‍👧".into(),
        "\u{202e}txt.exe".into(),
        b"\xff\xfe\x01invalid".to_vec(),
        vec![b'x'; 255],
    ]
}

#[test]
fn strange_names_survive_every_operation() {
    let f = folders();
    let tree = f.from.join("tree");
    fs::create_dir(&tree).unwrap();
    let names = strange_names();
    for name in &names {
        let folder = tree.join(OsStr::from_bytes(name));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join(OsStr::from_bytes(name)), name).unwrap();
    }
    let assert_all = |tree: &Path| {
        assert_eq!(count(tree), names.len());
        for name in &names {
            let name_os = OsStr::from_bytes(name);
            assert_eq!(&fs::read(tree.join(name_os).join(name_os)).unwrap(), name);
        }
    };

    assert!(copy(&tree, &f.to, &mut |_| {}).is_success());
    assert_all(&f.to.join("tree"));
    assert_all(&tree);

    fs::remove_dir_all(f.to.join("tree")).unwrap();
    assert!(move_between_disks(&tree, &f.to, &mut |_| {}).is_success());
    assert_all(&f.to.join("tree"));
    assert!(!tree.exists());

    let moved = f.to.join("tree");
    let listing = list_dir(&moved).unwrap();
    assert!(listing.errors.is_empty());
    assert_eq!(listing.entries.len(), names.len());
    for (index, name) in names.iter().enumerate() {
        let renamed = Job::Rename {
            path: moved.join(OsStr::from_bytes(name)),
            new_name: format!("{index}").into(),
        };
        assert!(run(&renamed).is_success(), "{name:?}");
    }
}

#[test]
fn a_very_deep_tree_is_copied_moved_and_searched() {
    let f = folders();
    let top = f.from.join("top");
    let mut deepest = top.clone();
    for _ in 0..800 {
        deepest.push("d");
    }
    fs::create_dir_all(&deepest).unwrap();
    fs::write(deepest.join("treasure"), "gold").unwrap();
    let relative = deepest.strip_prefix(&f.from).unwrap().join("treasure");

    assert!(copy(&top, &f.to, &mut |_| {}).is_success());
    assert_eq!(fs::read(f.to.join(&relative)).unwrap(), b"gold");

    let query = SearchQuery {
        pattern: NamePattern::new("treasure").unwrap(),
        kind: KindFilter::Any,
        include_hidden: false,
    };
    let mut found = 0;
    search(&f.to, &query, &CancelToken::new(), &mut |batch| {
        found += batch.len();
    });
    assert_eq!(found, 1);

    fs::remove_dir_all(f.to.join("top")).unwrap();
    assert!(move_between_disks(&top, &f.to, &mut |_| {}).is_success());
    assert_eq!(fs::read(f.to.join(&relative)).unwrap(), b"gold");
    assert!(!top.exists());
}

#[test]
fn thousands_of_files_arrive_complete() {
    let f = folders();
    let tree = f.from.join("many");
    fs::create_dir(&tree).unwrap();
    for index in 0..3000 {
        fs::write(tree.join(format!("{index}")), format!("content {index}")).unwrap();
    }
    assert!(copy(&tree, &f.to, &mut |_| {}).is_success());
    let copied = f.to.join("many");
    assert_eq!(count(&copied), 3000);
    for index in (0..3000).step_by(97) {
        let content = fs::read_to_string(copied.join(format!("{index}"))).unwrap();
        assert_eq!(content, format!("content {index}"));
    }
}

#[test]
fn a_source_that_vanished_fails_alone() {
    let f = folders();
    fs::write(f.from.join("kept"), "k").unwrap();
    let sources = vec![f.from.join("vanished"), f.from.join("kept")];
    for (job, done) in [
        (
            Job::Copy {
                sources: sources.clone(),
                destination: f.to.clone(),
            },
            f.to.join("kept"),
        ),
        (
            Job::Trash {
                paths: vec![f.from.join("vanished")],
            },
            f.from.join("kept"),
        ),
    ] {
        let report = run(&job);
        assert!(!report.is_success());
        let errors: Vec<_> = report.errors().collect();
        assert!(matches!(errors[..], [FsError::NotFound { .. }]));
        assert!(done.exists());
    }
}

#[test]
fn a_file_that_vanishes_during_a_copy_undoes_that_copy() {
    let f = folders();
    let tree = f.from.join("tree");
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("a"), "first").unwrap();
    fs::write(tree.join("b"), "second").unwrap();
    let victim = tree.join("b");
    // The first reports come before anything is copied.
    let mut progress = slowly(|p| {
        if p.done > 0 {
            let _ = fs::remove_file(&victim);
        }
    });
    let report = copy(&tree, &f.to, &mut progress);
    assert!(matches!(
        report.errors().next(),
        Some(FsError::NotFound { .. })
    ));
    assert_eq!(count(&f.to), 0, "nothing partial stays");
    assert!(tree.join("a").exists());
}

#[test]
fn a_destination_that_vanishes_during_a_move_keeps_the_source() {
    let f = folders();
    let tree = f.from.join("tree");
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("a"), "first").unwrap();
    fs::write(tree.join("b"), "second").unwrap();
    let destination = f.to.clone();
    let mut progress = slowly(|p| {
        if p.done > 0 {
            let _ = fs::remove_dir_all(&destination);
        }
    });
    let report = move_between_disks(&tree, &f.to, &mut progress);
    assert!(!report.is_success());
    assert_eq!(fs::read(tree.join("a")).unwrap(), b"first");
    assert_eq!(fs::read(tree.join("b")).unwrap(), b"second");
}

#[test]
fn a_read_only_destination_fails_cleanly() {
    let f = folders();
    let file = f.from.join("file");
    fs::write(&file, "x").unwrap();
    fs::set_permissions(&f.to, fs::Permissions::from_mode(0o555)).unwrap();
    // Root ignores permissions; then there is nothing to test.
    let probe = f.to.join("probe");
    if fs::write(&probe, "").is_ok() {
        fs::remove_file(&probe).unwrap();
    } else {
        let report = copy(&file, &f.to, &mut |_| {});
        assert!(matches!(
            report.errors().next(),
            Some(FsError::PermissionDenied { .. })
        ));
        assert!(!move_between_disks(&file, &f.to, &mut |_| {}).is_success());
        assert!(file.exists());
    }
    fs::set_permissions(&f.to, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(count(&f.to), 0);
}

#[test]
fn a_real_move_between_two_filesystems() {
    // Usually a disk and a RAM disk; skipped where they are the same.
    let on_disk = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let Ok(in_memory) = TempDir::new_in("/dev/shm") else {
        return;
    };
    let device = |dir: &TempDir| fs::metadata(dir.path()).unwrap().dev();
    if device(&on_disk) == device(&in_memory) {
        return;
    }
    let tree = on_disk.path().join("tree");
    fs::create_dir(&tree).unwrap();
    let mut file = fs::File::create(tree.join("data")).unwrap();
    file.write_all(&vec![7; 3_000_000]).unwrap();
    drop(file);
    symlink("data", tree.join("link")).unwrap();
    let modified = fs::metadata(tree.join("data")).unwrap().modified().unwrap();

    let there = Job::Move {
        sources: vec![tree.clone()],
        destination: in_memory.path().to_path_buf(),
    };
    let report = run(&there);
    assert!(report.is_success(), "{report:?}");
    assert!(!tree.exists());
    let moved = in_memory.path().join("tree");
    assert_eq!(fs::read(moved.join("data")).unwrap(), vec![7; 3_000_000]);
    assert_eq!(
        fs::read_link(moved.join("link")).unwrap(),
        Path::new("data")
    );
    assert_eq!(
        fs::metadata(moved.join("data"))
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );
}

/// Needs a small filesystem that this test may fill up; see the README.
#[test]
#[ignore = "needs FERROFILES_SMALL_DISK"]
fn a_full_disk_leaves_nothing_partial() {
    let disk = PathBuf::from(std::env::var_os("FERROFILES_SMALL_DISK").expect("a folder"));
    let source = TempDir::new().unwrap();
    let tree = source.path().join("tree");
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("a"), "fits").unwrap();
    fs::write(tree.join("b"), vec![1; 64 * 1024 * 1024]).unwrap();
    for job in [
        Job::Copy {
            sources: vec![tree.clone()],
            destination: disk.clone(),
        },
        Job::Move {
            sources: vec![tree.clone()],
            destination: disk.clone(),
        },
    ] {
        let report = run(&job);
        assert!(matches!(report.outcomes[..], [Outcome::Failed { .. }]));
        assert_eq!(count(&disk), 0);
        assert_eq!(count(&tree), 2);
    }
}
