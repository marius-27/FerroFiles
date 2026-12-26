//! Measurements, not pass/fail tests. Run them with
//! `cargo test --release --test performance -- --ignored --nocapture`.
//! Everything runs inside temporary directories.

use std::fs;
use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

use ferrofiles::fs::list_dir;
use ferrofiles::model::{SortDirection, SortKey, SortOrder, list_changes, visible_entries};
use ferrofiles::operations::{CancelToken, Job, MoveOptions, execute, move_entries};
use tempfile::TempDir;

/// Best of a few runs, in milliseconds.
fn measure(what: &str, runs: usize, mut action: impl FnMut()) {
    let best = (0..runs)
        .map(|_| {
            let start = Instant::now();
            action();
            start.elapsed().as_secs_f64() * 1e3
        })
        .fold(f64::INFINITY, f64::min);
    println!("{what:<36} {best:>9.2} ms");
}

fn fill(dir: &Path, count: usize) {
    fs::create_dir(dir).unwrap();
    for index in 0..count {
        let name = format!("file {:06}.txt", index * 7919 % count);
        fs::write(dir.join(name), "x".repeat(index % 50)).unwrap();
    }
}

#[test]
#[ignore = "measurement"]
fn measure_listing_and_sorting() {
    for count in [1_000, 10_000, 100_000] {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("many");
        fill(&dir, count);
        println!("-- {count} entries");
        measure("list", 5, || {
            black_box(list_dir(&dir).unwrap());
        });
        let entries = list_dir(&dir).unwrap().entries;
        for key in [SortKey::Name, SortKey::Size, SortKey::Type] {
            let order = SortOrder::new(key, SortDirection::Ascending);
            measure(&format!("filter and sort by {key:?}"), 5, || {
                black_box(visible_entries(&entries, false, order));
            });
        }
        let old = visible_entries(&entries, false, SortOrder::default());
        let mut new = old.clone();
        new.remove(count / 2);
        let old: Vec<_> = old.iter().collect();
        measure("find what changed", 5, || {
            black_box(list_changes(&old, &new));
        });
    }
}

/// On the disk that holds the build folder, not in memory.
#[test]
#[ignore = "measurement"]
fn measure_copying_small_files() {
    let tmp = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let source = tmp.path().join("many");
    let destination = tmp.path().join("to");
    fill(&source, 2_000);
    fs::create_dir(&destination).unwrap();
    measure("copy 2000 small files", 1, || {
        let job = Job::Copy {
            sources: vec![source.clone()],
            destination: destination.clone(),
        };
        assert!(execute(&job, &CancelToken::new(), &mut |_| {}).is_success());
    });
    fs::remove_dir_all(destination.join("many")).unwrap();
    measure("move them as if to another disk", 1, || {
        let options = MoveOptions {
            simulate_cross_device: true,
        };
        let sources = [source.clone()];
        let cancel = CancelToken::new();
        let report = move_entries(&sources, &destination, &cancel, &mut |_| {}, options);
        assert!(report.is_success());
    });
}
