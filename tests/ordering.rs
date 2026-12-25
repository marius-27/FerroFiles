//! Ordering and visibility rules on real listings in temporary directories.

use std::collections::HashSet;
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::{Duration, SystemTime};

use ferrofiles::fs::list_dir;
use ferrofiles::model::{
    FileEntry, SortDirection, SortKey, SortOrder, positions_of, sort_entries, visible_entries,
};
use tempfile::TempDir;

const ASC: SortDirection = SortDirection::Ascending;
const DESC: SortDirection = SortDirection::Descending;

fn entries(dir: &Path) -> Vec<FileEntry> {
    let listing = list_dir(dir).unwrap();
    assert!(listing.errors.is_empty());
    listing.entries
}

fn names(entries: &[FileEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|e| e.display_name().into_owned())
        .collect()
}

fn sorted(dir: &Path, key: SortKey, direction: SortDirection) -> Vec<String> {
    let mut list = entries(dir);
    sort_entries(&mut list, SortOrder::new(key, direction));
    names(&list)
}

fn write(dir: &Path, name: &str, bytes: usize) {
    fs::write(dir.join(name), vec![b'x'; bytes]).unwrap();
}

fn set_age(path: &Path, seconds_ago: u64) {
    let time = SystemTime::now() - Duration::from_secs(seconds_ago);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

#[test]
fn folders_come_first_in_both_directions() {
    let tmp = TempDir::new().unwrap();
    write(tmp.path(), "a.txt", 1);
    write(tmp.path(), "z.txt", 1);
    fs::create_dir(tmp.path().join("m-folder")).unwrap();
    fs::create_dir(tmp.path().join("b-folder")).unwrap();

    assert_eq!(
        sorted(tmp.path(), SortKey::Name, ASC),
        ["b-folder", "m-folder", "a.txt", "z.txt"]
    );
    assert_eq!(
        sorted(tmp.path(), SortKey::Name, DESC),
        ["m-folder", "b-folder", "z.txt", "a.txt"]
    );
}

#[test]
fn names_use_natural_case_insensitive_order() {
    let tmp = TempDir::new().unwrap();
    for name in ["file10.txt", "File2.txt", "file1.txt", "apple.txt"] {
        write(tmp.path(), name, 1);
    }
    assert_eq!(
        sorted(tmp.path(), SortKey::Name, ASC),
        ["apple.txt", "file1.txt", "File2.txt", "file10.txt"]
    );
}

#[test]
fn size_order_puts_unknown_sizes_last_both_ways() {
    let tmp = TempDir::new().unwrap();
    write(tmp.path(), "small", 10);
    write(tmp.path(), "big", 5000);
    write(tmp.path(), "medium", 300);
    symlink(tmp.path().join("missing"), tmp.path().join("broken-link")).unwrap();

    assert_eq!(
        sorted(tmp.path(), SortKey::Size, ASC),
        ["small", "medium", "big", "broken-link"]
    );
    assert_eq!(
        sorted(tmp.path(), SortKey::Size, DESC),
        ["big", "medium", "small", "broken-link"]
    );
}

#[test]
fn equal_sizes_tie_break_by_name() {
    let tmp = TempDir::new().unwrap();
    for name in ["c", "a", "b"] {
        write(tmp.path(), name, 42);
    }
    assert_eq!(sorted(tmp.path(), SortKey::Size, ASC), ["a", "b", "c"]);
    assert_eq!(
        sorted(tmp.path(), SortKey::Size, DESC),
        ["a", "b", "c"],
        "ties read A→Z even when sizes are descending"
    );
}

#[test]
fn modified_order_follows_timestamps() {
    let tmp = TempDir::new().unwrap();
    for (name, age) in [("old", 3000), ("new", 10), ("middle", 600)] {
        write(tmp.path(), name, 1);
        set_age(&tmp.path().join(name), age);
    }
    assert_eq!(
        sorted(tmp.path(), SortKey::Modified, ASC),
        ["old", "middle", "new"]
    );
    assert_eq!(
        sorted(tmp.path(), SortKey::Modified, DESC),
        ["new", "middle", "old"]
    );
}

#[test]
fn type_order_groups_by_extension() {
    let tmp = TempDir::new().unwrap();
    for name in ["b.txt", "a.rs", "README", "c.RS", "a.txt"] {
        write(tmp.path(), name, 1);
    }
    assert_eq!(
        sorted(tmp.path(), SortKey::Type, ASC),
        ["README", "a.rs", "c.RS", "a.txt", "b.txt"]
    );
}

#[test]
fn order_does_not_depend_on_input_order() {
    let tmp = TempDir::new().unwrap();
    for name in ["Readme", "readme", "README", "notes"] {
        write(tmp.path(), name, 1);
    }
    let order = SortOrder::new(SortKey::Name, ASC);

    let mut forward = entries(tmp.path());
    let mut backward = forward.clone();
    backward.reverse();
    sort_entries(&mut forward, order);
    sort_entries(&mut backward, order);

    assert_eq!(names(&forward), names(&backward));
    assert_eq!(names(&forward)[0], "notes");
}

#[test]
fn hidden_entries_are_filtered_only_in_the_view() {
    let tmp = TempDir::new().unwrap();
    write(tmp.path(), ".env", 1);
    fs::create_dir(tmp.path().join(".config")).unwrap();
    write(tmp.path(), "visible.txt", 1);
    let all = entries(tmp.path());
    let order = SortOrder::default();

    assert_eq!(names(&visible_entries(&all, false, order)), ["visible.txt"]);
    assert_eq!(
        names(&visible_entries(&all, true, order)),
        [".config", ".env", "visible.txt"]
    );
    assert_eq!(
        entries(tmp.path()).len(),
        3,
        "filtering never touches the disk"
    );
}

#[test]
fn selection_follows_paths_after_reordering() {
    let tmp = TempDir::new().unwrap();
    for (name, size) in [("a", 300), ("b", 100), ("c", 200)] {
        write(tmp.path(), name, size);
    }
    write(tmp.path(), ".hidden", 1);
    let all = entries(tmp.path());

    let by_name = visible_entries(&all, false, SortOrder::new(SortKey::Name, ASC));
    let selected: HashSet<_> = [tmp.path().join("a"), tmp.path().join("c")].into();
    assert_eq!(positions_of(&selected, &by_name), [0, 2]);

    // After sorting by size (b, c, a) the same files are at new positions.
    let by_size = visible_entries(&all, false, SortOrder::new(SortKey::Size, ASC));
    assert_eq!(names(&by_size), ["b", "c", "a"]);
    assert_eq!(positions_of(&selected, &by_size), [1, 2]);

    // Showing hidden files shifts positions again; paths still match.
    let with_hidden = visible_entries(&all, true, SortOrder::new(SortKey::Name, ASC));
    assert_eq!(positions_of(&selected, &with_hidden), [1, 3]);

    // A selected file that is gone is simply not selected.
    let gone: HashSet<_> = [tmp.path().join("deleted")].into();
    assert!(positions_of(&gone, &by_name).is_empty());
}
