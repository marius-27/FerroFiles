//! Folder watching, burst coalescing and minimal list updates.
//! Everything runs inside temporary directories.

use std::cell::Cell;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ferrofiles::fs::{DirWatch, dir_modified, list_dir};
use ferrofiles::model::{
    FileEntry, RefreshTimer, SortDirection, SortKey, SortOrder, list_changes, visible_entries,
};
use gio::glib::MainContext;
use tempfile::TempDir;

const LONG: Duration = Duration::from_secs(10);

/// Runs `context` until `done` or the time is up; returns `done`.
fn run_until(context: &MainContext, limit: Duration, done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while !done() && Instant::now() < deadline {
        if !context.iteration(false) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    done()
}

fn counting_watch(dir: &Path) -> (DirWatch, Rc<Cell<usize>>) {
    let events = Rc::new(Cell::new(0));
    let counter = events.clone();
    let watch = DirWatch::start(dir, move || counter.set(counter.get() + 1)).unwrap();
    (watch, events)
}

#[test]
fn reports_changes_made_by_others() {
    let context = MainContext::new();
    context
        .with_thread_default(|| {
            let tmp = TempDir::new().unwrap();
            let (_watch, events) = counting_watch(tmp.path());
            let file = tmp.path().join("file");
            let renamed = tmp.path().join("renamed");
            let steps: [(&str, &dyn Fn()); 4] = [
                ("create", &|| fs::write(&file, "1").unwrap()),
                ("change", &|| fs::write(&file, "22").unwrap()),
                ("rename", &|| fs::rename(&file, &renamed).unwrap()),
                ("delete", &|| fs::remove_file(&renamed).unwrap()),
            ];
            for (what, step) in steps {
                // Late events of the previous step must not count.
                run_until(&context, Duration::from_millis(100), || false);
                events.set(0);
                step();
                assert!(run_until(&context, LONG, || events.get() > 0), "{what}");
            }
        })
        .unwrap();
}

#[test]
fn a_folder_opened_through_a_link_is_watched() {
    let context = MainContext::new();
    context
        .with_thread_default(|| {
            let tmp = TempDir::new().unwrap();
            let real = tmp.path().join("real");
            let link = tmp.path().join("link");
            fs::create_dir(&real).unwrap();
            symlink(&real, &link).unwrap();
            let (_watch, events) = counting_watch(&link);
            fs::write(real.join("file"), "").unwrap();
            assert!(run_until(&context, LONG, || events.get() > 0));
        })
        .unwrap();
}

#[test]
fn a_dropped_watch_reports_nothing_not_even_queued_events() {
    let context = MainContext::new();
    context
        .with_thread_default(|| {
            let tmp = TempDir::new().unwrap();
            let (old, stale) = counting_watch(tmp.path());
            let (_new, current) = counting_watch(tmp.path());
            fs::write(tmp.path().join("a"), "").unwrap();
            std::thread::sleep(Duration::from_millis(100));
            drop(old);
            fs::write(tmp.path().join("b"), "").unwrap();
            assert!(run_until(&context, LONG, || current.get() > 1));
            assert_eq!(stale.get(), 0);
        })
        .unwrap();
}

#[test]
fn a_burst_becomes_one_refresh() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut timer = RefreshTimer::default();
    assert_eq!(timer.due_in(start), None);

    for ms in 0..100 {
        timer.changed(at(ms));
    }
    assert_eq!(timer.due_in(at(99)), Some(RefreshTimer::QUIET));
    assert_eq!(timer.due_in(at(399)), Some(Duration::ZERO));
    timer.clear();
    assert_eq!(timer.due_in(at(400)), None);
}

#[test]
fn endless_changes_refresh_at_a_bounded_rate() {
    let start = Instant::now();
    let mut timer = RefreshTimer::default();
    let mut refreshes = 0;
    // One event every 10 ms for 20 s.
    for ms in (0..20_000).step_by(10) {
        let now = start + Duration::from_millis(ms);
        timer.changed(now);
        if timer.due_in(now) == Some(Duration::ZERO) {
            refreshes += 1;
            timer.clear();
        }
    }
    assert_eq!(refreshes, 9, "about one every two seconds, never none");
}

#[test]
fn listing_shows_whether_the_folder_changed_since() {
    let tmp = TempDir::new().unwrap();
    let listing = list_dir(tmp.path()).unwrap();
    assert!(listing.modified.is_some());
    assert_eq!(listing.modified, dir_modified(tmp.path()));
    std::thread::sleep(Duration::from_millis(20));
    fs::write(tmp.path().join("new"), "").unwrap();
    assert_ne!(listing.modified, dir_modified(tmp.path()));
}

/// Applies the changes like the list view does; returns their number.
fn update(old: &[FileEntry], new: &[FileEntry]) -> usize {
    let changes = list_changes(&old.iter().collect::<Vec<_>>(), new);
    let mut list = old.to_vec();
    for change in &changes {
        let end = change.position + change.removed;
        list.splice(change.position..end, new[change.added.clone()].to_vec());
    }
    assert_eq!(list, new);
    changes.len()
}

fn sorted(dir: &Path, key: SortKey) -> Vec<FileEntry> {
    let order = SortOrder::new(key, SortDirection::Ascending);
    visible_entries(&list_dir(dir).unwrap().entries, false, order)
}

#[test]
fn only_changed_rows_are_replaced() {
    let tmp = TempDir::new().unwrap();
    let path = |name: &str| tmp.path().join(name);
    for name in ["b", "d", "f", "h"] {
        fs::write(path(name), "").unwrap();
    }
    let before = sorted(tmp.path(), SortKey::Name);
    assert_eq!(update(&before, &before), 0);

    fs::write(path("a"), "").unwrap(); // first
    fs::write(path("d"), "longer").unwrap(); // changed in place
    fs::remove_file(path("h")).unwrap(); // last
    let after = sorted(tmp.path(), SortKey::Name);
    let old: Vec<_> = before.iter().collect();
    let changes = list_changes(&old, &after);
    let sizes: Vec<_> = changes
        .iter()
        .map(|c| (c.position, c.removed, c.added.len()))
        .collect();
    assert_eq!(sizes, [(0, 0, 1), (2, 1, 1), (4, 1, 0)]);
    update(&before, &after);

    // A file that grows moves when sorting by size.
    let by_size = sorted(tmp.path(), SortKey::Size);
    fs::write(path("a"), "the longest of all").unwrap();
    assert_eq!(update(&by_size, &sorted(tmp.path(), SortKey::Size)), 2);
}

#[test]
fn unrelated_reordered_or_empty_lists_are_handled() {
    let (one, two) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    for index in 0..300 {
        fs::write(
            one.path().join(format!("{index:03}")),
            "x".repeat(300 - index),
        )
        .unwrap();
        fs::write(two.path().join(format!("{index:03}")), "").unwrap();
    }
    let by_name = sorted(one.path(), SortKey::Name);
    assert_eq!(update(&by_name, &sorted(one.path(), SortKey::Size)), 1);
    assert_eq!(update(&by_name, &sorted(two.path(), SortKey::Name)), 1);
    assert_eq!(update(&by_name, &[]), 1);
    assert_eq!(update(&[], &by_name), 1);
    assert_eq!(update(&[], &[]), 0);

    // Every other file gone: too many separate changes to do one by one.
    let half: Vec<_> = by_name.iter().step_by(2).cloned().collect();
    assert_eq!(update(&by_name, &half), 1);
}
