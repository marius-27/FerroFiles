//! The concrete filesystem jobs and how they run.

use std::ffi::OsString;
use std::path::PathBuf;

use super::job::{CancelToken, JobReport, Outcome, Progress};
use super::{batch_rename, extract, pack, transfer};
use crate::archive::Limits;
use crate::fs;

/// A filesystem job, described with plain data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    CreateFolder {
        parent: PathBuf,
        name: OsString,
    },
    Rename {
        path: PathBuf,
        new_name: OsString,
    },
    /// Rename several entries of `folder`, given as old and new names. Use
    /// [`plan_renames`](crate::batch::plan_renames) to make them.
    BatchRename {
        folder: PathBuf,
        renames: Vec<(OsString, OsString)>,
    },
    /// Copy every source into the `destination` folder.
    Copy {
        sources: Vec<PathBuf>,
        destination: PathBuf,
    },
    /// Move every source into the `destination` folder.
    Move {
        sources: Vec<PathBuf>,
        destination: PathBuf,
    },
    /// Extract a ZIP archive as the new folder `target`.
    Extract {
        archive: PathBuf,
        target: PathBuf,
    },
    /// Create the ZIP archive `target` from every source.
    CreateArchive {
        sources: Vec<PathBuf>,
        target: PathBuf,
    },
    /// Move every path to the desktop trash (never deletes permanently).
    Trash {
        paths: Vec<PathBuf>,
    },
}

impl Job {
    /// The path the job is about, for reports.
    pub fn target(&self) -> PathBuf {
        match self {
            Self::CreateFolder { parent, name } => parent.join(name),
            Self::Rename { path, .. } => path.clone(),
            Self::BatchRename { folder, .. } => folder.clone(),
            Self::Copy { destination, .. } | Self::Move { destination, .. } => destination.clone(),
            Self::Extract { target, .. } | Self::CreateArchive { target, .. } => target.clone(),
            Self::Trash { paths } => paths.first().cloned().unwrap_or_default(),
        }
    }
}

/// Runs `job` on the current thread. Meant to be called from a worker.
pub fn execute(job: &Job, cancel: &CancelToken, progress: &mut dyn FnMut(Progress)) -> JobReport {
    if cancel.is_cancelled() {
        return JobReport {
            outcomes: vec![Outcome::Cancelled { path: job.target() }],
            cancelled: true,
        };
    }

    let result = match job {
        Job::CreateFolder { parent, name } => fs::create_dir(parent, name),
        Job::Rename { path, new_name } => fs::rename(path, new_name),
        Job::BatchRename { folder, renames } => {
            return batch_rename::rename_all(folder, renames, cancel, progress);
        }
        Job::Copy {
            sources,
            destination,
        } => return transfer::copy_entries(sources, destination, cancel, progress),
        Job::Move {
            sources,
            destination,
        } => {
            let options = transfer::MoveOptions::default();
            return transfer::move_entries(sources, destination, cancel, progress, options);
        }
        Job::Extract { archive, target } => {
            let limits = Limits::default();
            return extract::extract_archive(archive, target, limits, cancel, progress);
        }
        Job::CreateArchive { sources, target } => {
            return pack::create_archive(sources, target, cancel, progress);
        }
        Job::Trash { paths } => return trash_entries(paths, cancel, progress),
    };
    progress(Progress {
        done: 1,
        total: Some(1),
        current: None,
    });

    let outcome = match result {
        Ok(path) => Outcome::Done { path },
        Err(error) => Outcome::Failed {
            path: job.target(),
            error,
        },
    };
    JobReport {
        outcomes: vec![outcome],
        cancelled: false,
    }
}

/// Trashes each path in turn, one outcome per path. Progress counts items.
/// A cancel stops before the next item; the rest are marked cancelled.
fn trash_entries(
    paths: &[PathBuf],
    cancel: &CancelToken,
    progress: &mut dyn FnMut(Progress),
) -> JobReport {
    let total = u64::try_from(paths.len()).unwrap_or(u64::MAX);
    let mut report = JobReport::default();
    for (done, path) in (0u64..).zip(paths) {
        if cancel.is_cancelled() {
            report.cancelled = true;
            report
                .outcomes
                .push(Outcome::Cancelled { path: path.clone() });
            continue;
        }
        progress(Progress {
            done,
            total: Some(total),
            current: Some(path.clone()),
        });
        report.outcomes.push(match fs::trash(path) {
            Ok(()) => Outcome::Done { path: path.clone() },
            Err(error) => Outcome::Failed {
                path: path.clone(),
                error,
            },
        });
    }
    if !report.cancelled {
        progress(Progress {
            done: total,
            total: Some(total),
            current: None,
        });
    }
    report
}
