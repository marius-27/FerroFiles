//! Comparing two folders: what listings can tell, and reading contents.
//! Everything runs inside temporary directories.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ferrofiles::batch::{ComparedEntry, Comparison, compare_entries, same_content};
use ferrofiles::fs::{FsError, list_dir};
use ferrofiles::operations::CancelToken;
use tempfile::TempDir;

fn sides() -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let (left, right) = (tmp.path().join("left"), tmp.path().join("right"));
    fs::create_dir(&left).unwrap();
    fs::create_dir(&right).unwrap();
    (tmp, left, right)
}

fn compare(left: &Path, right: &Path) -> Vec<ComparedEntry> {
    compare_entries(
        &list_dir(left).unwrap().entries,
        &list_dir(right).unwrap().entries,
    )
}

fn results(left: &Path, right: &Path) -> Vec<(String, Comparison)> {
    compare(left, right)
        .into_iter()
        .map(|entry| (entry.name.into_string().unwrap(), entry.result))
        .collect()
}

fn write_dated(path: &Path, content: &str, seconds: u64) {
    fs::write(path, content).unwrap();
    let date = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(date)
        .unwrap();
}

#[test]
fn every_outcome_of_a_listing() {
    let (_tmp, left, right) = sides();
    fs::write(left.join("a-left"), "").unwrap();
    fs::write(right.join("b-right"), "").unwrap();
    fs::write(left.join("c-size"), "1").unwrap();
    fs::write(right.join("c-size"), "22").unwrap();
    fs::write(left.join("d-kind"), "").unwrap();
    fs::create_dir(right.join("d-kind")).unwrap();
    write_dated(&left.join("e-date"), "x", 1_000_000);
    write_dated(&right.join("e-date"), "x", 1_000_001);
    write_dated(&left.join("f-other-date"), "x", 1_000_000);
    write_dated(&right.join("f-other-date"), "x", 1_000_002);
    fs::create_dir(left.join("g-folder")).unwrap();
    fs::create_dir(right.join("g-folder")).unwrap();
    std::os::unix::fs::symlink("c-size", left.join("h-link")).unwrap();
    fs::copy(left.join("c-size"), right.join("h-link")).unwrap();
    // Names are compared exactly.
    fs::write(left.join("i-Case"), "").unwrap();
    fs::write(right.join("i-case"), "").unwrap();

    let expected = [
        ("a-left", Comparison::OnlyLeft),
        ("b-right", Comparison::OnlyRight),
        ("c-size", Comparison::DifferentSize),
        ("d-kind", Comparison::DifferentKind),
        ("e-date", Comparison::SameSize { same_date: true }),
        ("f-other-date", Comparison::SameSize { same_date: false }),
        ("g-folder", Comparison::NotCompared),
        ("h-link", Comparison::DifferentKind),
        ("i-Case", Comparison::OnlyLeft),
        ("i-case", Comparison::OnlyRight),
    ];
    let expected: Vec<_> = expected.map(|(n, r)| (n.to_owned(), r)).into();
    assert_eq!(results(&left, &right), expected);
}

#[test]
fn equal_size_and_date_do_not_mean_equal_content() {
    let (_tmp, left, right) = sides();
    let (a, b) = (left.join("file"), right.join("file"));
    write_dated(&a, "abc", 1_000_000);
    write_dated(&b, "abd", 1_000_000);
    let result = &compare(&left, &right)[0].result;
    assert_eq!(*result, Comparison::SameSize { same_date: true });
    let read = |a: &Path, b: &Path| same_content(a, b, &CancelToken::new()).unwrap();
    assert_eq!(read(&a, &b), Some(false));
    write_dated(&b, "abc", 5);
    assert_eq!(read(&a, &b), Some(true));
    assert_eq!(fs::read(&a).unwrap(), b"abc", "comparing only reads");
}

#[test]
fn contents_are_compared_to_the_last_byte() {
    let (_tmp, left, right) = sides();
    let (a, b) = (left.join("file"), right.join("file"));
    let read = || same_content(&a, &b, &CancelToken::new()).unwrap();
    // Around the size of the blocks read at once.
    for size in [0, 1, 256 * 1024 - 1, 256 * 1024, 256 * 1024 + 1, 600_000] {
        let mut content = vec![7u8; size];
        fs::write(&a, &content).unwrap();
        fs::write(&b, &content).unwrap();
        assert_eq!(read(), Some(true), "{size}");
        content.push(0);
        fs::write(&b, &content).unwrap();
        assert_eq!(read(), Some(false), "{size}: one is longer");
        content.pop();
        if let Some(last) = content.last_mut() {
            *last = 8;
            fs::write(&b, &content).unwrap();
            assert_eq!(read(), Some(false), "{size}: last byte");
        }
    }
}

#[test]
fn reading_reports_problems_and_can_be_cancelled() {
    let (_tmp, left, right) = sides();
    let (a, b) = (left.join("file"), right.join("file"));
    fs::write(&a, "x").unwrap();
    let token = CancelToken::new();
    let missing = same_content(&a, &b, &token);
    assert!(matches!(missing, Err(FsError::NotFound { .. })));

    // A file replaced by a pipe or a link since the listing.
    let status = std::process::Command::new("mkfifo").arg(&b).status();
    assert!(status.unwrap().success());
    let pipe = same_content(&a, &b, &token);
    assert!(matches!(pipe, Err(FsError::Unsupported { .. })));
    fs::remove_file(&b).unwrap();
    std::os::unix::fs::symlink(&a, &b).unwrap();
    assert!(same_content(&a, &b, &token).is_err());

    fs::remove_file(&b).unwrap();
    fs::write(&b, "x").unwrap();
    token.cancel();
    assert_eq!(same_content(&a, &b, &token).unwrap(), None);
}
