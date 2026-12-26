//! Applying a batch rename plan.
//!
//! - Order: an entry is renamed only after the one that has its new name, so
//!   chains (a→b, b→c) work. In a cycle (a→b, b→a) one entry waits under a
//!   temporary name.
//! - Nothing is ever replaced: each step refuses an existing name, even one
//!   that appeared after the plan was made.
//! - A failure does not stop the others, except those that need the name of
//!   the entry that failed; they fail too and keep their names. What was
//!   renamed stays renamed: there is no undo, the report says what was done.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::job::{CancelToken, JobReport, Outcome, Progress};
use crate::fs::{FsError, rename};

pub(crate) fn rename_all(
    folder: &Path,
    renames: &[(OsString, OsString)],
    cancel: &CancelToken,
    progress: &mut dyn FnMut(Progress),
) -> JobReport {
    let total = renames.len() as u64;
    let mut report = JobReport::default();
    for group in groups(renames) {
        if cancel.is_cancelled() {
            report.cancelled = true;
            for (from, _) in group.items {
                let path = folder.join(from);
                report.outcomes.push(Outcome::Cancelled { path });
            }
            continue;
        }
        progress(Progress {
            done: report.outcomes.len() as u64,
            total: Some(total),
            current: group.items.first().map(|(from, _)| folder.join(from)),
        });
        // Not interrupted inside a group: it could leave a temporary name.
        if group.cycle {
            rename_cycle(folder, &group.items, &mut report);
        } else {
            for (from, to) in group.items {
                record(&mut report, folder, from, rename(&folder.join(from), to));
            }
        }
    }
    progress(Progress {
        done: total,
        total: Some(total),
        current: None,
    });
    report
}

/// Renames that depend on each other, in the order to do them.
struct Group<'a> {
    items: Vec<(&'a OsStr, &'a OsStr)>,
    cycle: bool,
}

fn groups(renames: &[(OsString, OsString)]) -> Vec<Group<'_>> {
    let by_source: HashMap<&OsStr, usize> = index(renames.iter().map(|(from, _)| from));
    let by_target: HashMap<&OsStr, usize> = index(renames.iter().map(|(_, to)| to));
    let mut seen = vec![false; renames.len()];
    let mut groups = Vec::new();

    // Starting from `first`, follow the entries that wait for each name.
    let mut follow = |first: usize, cycle: bool| {
        let mut items = Vec::new();
        let mut next = Some(first);
        while let Some(current) = next.filter(|&i| !seen[i]) {
            seen[current] = true;
            let (from, to) = &renames[current];
            items.push((from.as_os_str(), to.as_os_str()));
            next = by_target.get(from.as_os_str()).copied();
        }
        if !items.is_empty() {
            groups.push(Group { items, cycle });
        }
    };
    for (position, (_, to)) in renames.iter().enumerate() {
        if !by_source.contains_key(to.as_os_str()) {
            follow(position, false);
        }
    }
    // Every entry left waits for another one: these are cycles.
    for position in 0..renames.len() {
        follow(position, true);
    }
    groups
}

fn index<'a>(names: impl Iterator<Item = &'a OsString>) -> HashMap<&'a OsStr, usize> {
    names
        .enumerate()
        .map(|(position, name)| (name.as_os_str(), position))
        .collect()
}

/// The first entry waits under a temporary name while the others move on.
fn rename_cycle(folder: &Path, items: &[(&OsStr, &OsStr)], report: &mut JobReport) {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let Some(((first, target), others)) = items.split_first() else {
        return;
    };
    let number = COUNTER.fetch_add(1, Ordering::Relaxed);
    let waiting = format!(".ferrofiles-{}-{number}.renaming", std::process::id());
    let waiting = match rename(&folder.join(first), waiting.as_ref()) {
        Ok(path) => path,
        Err(error) => {
            // The others would fail one by one, each blocked by the next.
            let blocked = |name: &OsStr| FsError::AlreadyExists {
                path: folder.join(name),
            };
            record(report, folder, first, Err(error));
            for (from, to) in others {
                record(report, folder, from, Err(blocked(to)));
            }
            return;
        }
    };
    for (from, to) in others {
        record(report, folder, from, rename(&folder.join(from), to));
    }
    let result = rename(&waiting, target).map_err(|error| {
        // Give the old name back if it is still free. If not, the error
        // names the temporary file, so that it can be found.
        match rename(&waiting, first) {
            Ok(_) => error,
            Err(_) => FsError::Io {
                path: waiting.clone(),
                source: std::io::Error::other(format!("left under this temporary name: {error}")),
            },
        }
    });
    record(report, folder, first, result);
}

fn record(report: &mut JobReport, folder: &Path, from: &OsStr, result: Result<PathBuf, FsError>) {
    report.outcomes.push(match result {
        Ok(path) => Outcome::Done { path },
        Err(error) => Outcome::Failed {
            path: folder.join(from),
            error,
        },
    });
}
