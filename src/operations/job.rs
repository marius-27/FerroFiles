//! Data exchanged between the UI and background jobs. Only plain Rust
//! types: a job never holds GTK objects.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::fs::FsError;

/// How far a job has got. `total` is `None` when it is not known yet
/// (e.g. while a folder tree is still being measured).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
    /// The item being processed, when there is one.
    pub current: Option<PathBuf>,
}

impl Progress {
    /// Fraction between 0 and 1, when the total is known.
    pub fn fraction(&self) -> Option<f64> {
        match self.total {
            Some(0) => Some(1.0),
            Some(total) => Some((self.done as f64 / total as f64).min(1.0)),
            None => None,
        }
    }
}

/// What happened to one item of a job.
#[derive(Debug)]
pub enum Outcome {
    /// The item was processed; `path` is where it ended up.
    Done {
        path: PathBuf,
    },
    Failed {
        path: PathBuf,
        error: FsError,
    },
    /// Not attempted because the job was cancelled first.
    Cancelled {
        path: PathBuf,
    },
}

/// Final result of a job, item by item, so a partial result is visible.
#[derive(Debug, Default)]
pub struct JobReport {
    pub outcomes: Vec<Outcome>,
    pub cancelled: bool,
}

impl JobReport {
    /// True only if nothing failed and the job was not cancelled.
    pub fn is_success(&self) -> bool {
        !self.cancelled
            && self
                .outcomes
                .iter()
                .all(|outcome| matches!(outcome, Outcome::Done { .. }))
    }

    /// Paths of the items that were processed.
    pub fn done_paths(&self) -> impl Iterator<Item = &Path> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            Outcome::Done { path } => Some(path.as_path()),
            _ => None,
        })
    }

    pub fn errors(&self) -> impl Iterator<Item = &FsError> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            Outcome::Failed { error, .. } => Some(error),
            _ => None,
        })
    }
}

/// Message from a running job to whoever started it.
#[derive(Debug)]
pub enum JobEvent {
    Progress(Progress),
    Finished(JobReport),
}

/// Shared flag for cooperative cancellation: the job checks it between
/// steps and stops cleanly; nothing is interrupted halfway.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_success_requires_all_done_and_no_cancel() {
        let mut report = JobReport::default();
        report.outcomes.push(Outcome::Done { path: "/a".into() });
        assert!(report.is_success());

        report
            .outcomes
            .push(Outcome::Cancelled { path: "/b".into() });
        assert!(!report.is_success());
        assert_eq!(report.done_paths().count(), 1);

        let cancelled = JobReport {
            outcomes: vec![],
            cancelled: true,
        };
        assert!(
            !cancelled.is_success(),
            "a cancelled job is never a success"
        );
    }

    #[test]
    fn cancel_token_is_shared_between_clones() {
        let token = CancelToken::new();
        let worker_side = token.clone();
        assert!(!worker_side.is_cancelled());
        token.cancel();
        assert!(worker_side.is_cancelled());
    }

    #[test]
    fn progress_fraction() {
        let p = |done, total| Progress {
            done,
            total,
            current: None,
        };
        assert_eq!(p(5, Some(10)).fraction(), Some(0.5));
        assert_eq!(p(0, Some(0)).fraction(), Some(1.0));
        assert_eq!(p(3, None).fraction(), None);
        assert_eq!(p(12, Some(10)).fraction(), Some(1.0));
    }
}
