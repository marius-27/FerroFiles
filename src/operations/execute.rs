//! The concrete filesystem jobs and how they run.

use std::ffi::OsString;
use std::path::PathBuf;

use super::job::{CancelToken, JobReport, Outcome, Progress};
use crate::fs;

/// A filesystem job, described with plain data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    CreateFolder { parent: PathBuf, name: OsString },
    Rename { path: PathBuf, new_name: OsString },
}

impl Job {
    /// The path the job is about, for reports.
    pub fn target(&self) -> PathBuf {
        match self {
            Self::CreateFolder { parent, name } => parent.join(name),
            Self::Rename { path, .. } => path.clone(),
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

    progress(Progress {
        done: 0,
        total: Some(1),
    });
    let result = match job {
        Job::CreateFolder { parent, name } => fs::create_dir(parent, name),
        Job::Rename { path, new_name } => fs::rename(path, new_name),
    };
    progress(Progress {
        done: 1,
        total: Some(1),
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
