//! Search tests on temporary folder trees.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use ferrofiles::model::FileEntry;
use ferrofiles::operations::CancelToken;
use ferrofiles::search::{
    KindFilter, MAX_RESULTS, NamePattern, SearchQuery, SearchSummary, search,
};
use tempfile::TempDir;

fn query(pattern: &str) -> SearchQuery {
    SearchQuery {
        pattern: NamePattern::new(pattern).unwrap(),
        kind: KindFilter::Any,
        include_hidden: false,
    }
}

fn run(root: &Path, query: &SearchQuery) -> (Vec<FileEntry>, SearchSummary) {
    let mut found = Vec::new();
    let summary = search(root, query, &CancelToken::new(), &mut |batch| {
        found.extend(batch)
    });
    (found, summary)
}

/// Found paths relative to `root`, in the order they were reported.
fn relative(root: &Path, found: &[FileEntry]) -> Vec<String> {
    found
        .iter()
        .map(|entry| {
            entry
                .path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn touch(path: PathBuf) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "").unwrap();
}

#[test]
fn finds_nested_matches_shallowest_first() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    touch(root.join("a/b/c/report-deep.txt"));
    touch(root.join("a/report-mid.txt"));
    touch(root.join("report-top.txt"));
    touch(root.join("a/b/other.txt"));

    let (found, summary) = run(root, &query("REPORT"));
    assert_eq!(
        relative(root, &found),
        [
            "report-top.txt",
            "a/report-mid.txt",
            "a/b/c/report-deep.txt"
        ]
    );
    assert_eq!(summary.matches, 3);
    assert_eq!(summary.folders_searched, 4);
    assert!(!summary.cancelled && !summary.truncated);
}

#[test]
fn the_root_itself_is_not_a_result() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("photos");
    fs::create_dir(&root).unwrap();
    touch(root.join("photos-2026.jpg"));
    let (found, _) = run(&root, &query("photos"));
    assert_eq!(relative(&root, &found), ["photos-2026.jpg"]);
}

#[test]
fn wildcards_match_whole_names() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    touch(root.join("src/main.rs"));
    touch(root.join("src/main.rs.orig"));
    touch(root.join("notes.RS"));
    let (found, _) = run(root, &query("*.rs"));
    let mut names = relative(root, &found);
    names.sort();
    assert_eq!(names, ["notes.RS", "src/main.rs"]);
}

#[test]
fn kind_filter_selects_files_or_folders() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("music/live")).unwrap();
    touch(root.join("music/live.mp3"));

    let mut only_folders = query("live");
    only_folders.kind = KindFilter::Folders;
    assert_eq!(relative(root, &run(root, &only_folders).0), ["music/live"]);

    let mut only_files = query("live");
    only_files.kind = KindFilter::Files;
    assert_eq!(
        relative(root, &run(root, &only_files).0),
        ["music/live.mp3"]
    );
}

#[test]
fn hidden_entries_and_folders_are_skipped_unless_asked() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    touch(root.join(".config/app/settings.toml"));
    touch(root.join(".settings-backup"));
    touch(root.join("visible/settings.txt"));

    let (found, _) = run(root, &query("settings"));
    assert_eq!(relative(root, &found), ["visible/settings.txt"]);

    let mut with_hidden = query("settings");
    with_hidden.include_hidden = true;
    let mut names = relative(root, &run(root, &with_hidden).0);
    names.sort();
    assert_eq!(
        names,
        [
            ".config/app/settings.toml",
            ".settings-backup",
            "visible/settings.txt"
        ]
    );
}

#[test]
fn symlink_loops_end_and_links_are_not_followed() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    touch(root.join("dir/target.txt"));
    // A loop back to the root and a link to a folder outside it.
    symlink(&root, root.join("dir/loop")).unwrap();
    let outside = tmp.path().join("outside");
    touch(outside.join("target-outside.txt"));
    symlink(&outside, root.join("shortcut")).unwrap();

    let (found, summary) = run(&root, &query("t"));
    let names = relative(&root, &found);
    // The links match by name but nothing is found through them.
    assert!(names.contains(&"dir/target.txt".to_owned()), "{names:?}");
    assert!(names.contains(&"shortcut".to_owned()), "{names:?}");
    assert!(!names.iter().any(|name| name.contains("outside")));
    assert!(!names.iter().any(|name| name.starts_with("dir/loop/")));
    assert_eq!(summary.folders_searched, 2);
}

#[test]
fn unreadable_folders_are_counted_and_skipped() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    touch(root.join("locked/secret-match.txt"));
    touch(root.join("open/match.txt"));
    let locked = root.join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let (found, summary) = run(root, &query("match"));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    if summary.error_count == 0 {
        // root (or CAP_DAC_OVERRIDE) reads it anyway; nothing to check.
        eprintln!("skipped: running with privileges that bypass permissions");
        return;
    }
    assert_eq!(relative(root, &found), ["open/match.txt"]);
    assert_eq!(summary.error_count, 1);
    assert_eq!(summary.errors[0].path(), locked);
}

#[test]
fn cancel_before_start_finds_nothing() {
    let tmp = TempDir::new().unwrap();
    touch(tmp.path().join("match.txt"));
    let cancel = CancelToken::new();
    cancel.cancel();
    let mut batches = 0;
    let summary = search(tmp.path(), &query("match"), &cancel, &mut |_| batches += 1);
    assert!(summary.cancelled);
    assert_eq!((summary.matches, batches), (0, 0));
}

#[test]
fn cancel_during_search_stops_early() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    for folder in 0..20 {
        for file in 0..100 {
            touch(root.join(format!("f{folder:02}/item-{file:03}.txt")));
        }
    }
    let cancel = CancelToken::new();
    let mut reported = 0;
    let summary = search(root, &query("item"), &cancel, &mut |batch| {
        reported += batch.len();
        cancel.cancel();
    });
    assert!(summary.cancelled);
    assert!(summary.matches < 2_000, "{}", summary.matches);
    assert_eq!(reported, summary.matches);
}

#[test]
fn results_stop_at_the_limit() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    for folder in 0..11 {
        let dir = root.join(format!("d{folder:02}"));
        fs::create_dir(&dir).unwrap();
        for file in 0..1_000 {
            fs::write(dir.join(format!("x{file:04}")), "").unwrap();
        }
    }
    let (found, summary) = run(root, &query("x"));
    assert!(summary.truncated);
    assert_eq!(summary.matches, MAX_RESULTS);
    assert_eq!(found.len(), MAX_RESULTS);
}

#[test]
fn unicode_names_match_regardless_of_case() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    touch(root.join("Școală/Temă ÎNCĂRCATĂ.pdf"));
    let (found, _) = run(root, &query("încărcată"));
    assert_eq!(relative(root, &found), ["Școală/Temă ÎNCĂRCATĂ.pdf"]);
}
