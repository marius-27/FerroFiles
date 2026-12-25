//! Runs a job on its own thread. The job reports through a callback that
//! receives [`JobEvent`]s; the UI turns those into main-loop messages.

use std::io;
use std::thread::JoinHandle;

use super::job::{CancelToken, JobEvent, JobReport, Progress};

/// Handle to a running job.
#[derive(Debug)]
pub struct JobHandle {
    cancel: CancelToken,
    thread: JoinHandle<()>,
}

impl JobHandle {
    /// Asks the job to stop at its next check. It still sends `Finished`.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// Waits for the worker thread to end (used by tests).
    pub fn join(self) {
        let _ = self.thread.join();
    }
}

/// Starts `work` on a new thread. `work` gets the cancel token and a
/// progress callback, and returns the report. `on_event` receives every
/// progress update and, last, exactly one `Finished` — also when the work
/// panics, so the caller is never left waiting.
pub fn spawn<W, E>(work: W, on_event: E) -> io::Result<JobHandle>
where
    W: FnOnce(&CancelToken, &mut dyn FnMut(Progress)) -> JobReport + Send + 'static,
    E: FnMut(JobEvent) + Send + 'static,
{
    let cancel = CancelToken::new();
    let token = cancel.clone();

    let thread = std::thread::Builder::new()
        .name("ferrofiles-job".into())
        .spawn(move || {
            let mut on_event = on_event;
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut report_progress = |progress| on_event(JobEvent::Progress(progress));
                work(&token, &mut report_progress)
            }));
            let report = result.unwrap_or_else(|_| JobReport {
                outcomes: Vec::new(),
                // Treated as not completed: never reported as a success.
                cancelled: true,
            });
            on_event(JobEvent::Finished(report));
        })?;

    Ok(JobHandle { cancel, thread })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::operations::Outcome;

    fn collect(rx: &mpsc::Receiver<JobEvent>) -> (Vec<Progress>, JobReport) {
        let mut progress = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(5)).expect("job event") {
                JobEvent::Progress(p) => progress.push(p),
                JobEvent::Finished(report) => return (progress, report),
            }
        }
    }

    #[test]
    fn reports_progress_then_finishes() {
        let (tx, rx) = mpsc::channel();
        let handle = spawn(
            |_, progress| {
                for done in 1..=3 {
                    progress(Progress {
                        done,
                        total: Some(3),
                        current: None,
                    });
                }
                JobReport {
                    outcomes: vec![Outcome::Done { path: "/x".into() }],
                    cancelled: false,
                }
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

        let (progress, report) = collect(&rx);
        handle.join();
        assert_eq!(progress.len(), 3);
        assert_eq!(progress[2].done, 3);
        assert!(report.is_success());
    }

    #[test]
    fn cancellation_is_cooperative() {
        let (tx, rx) = mpsc::channel();
        let (started_tx, started_rx) = mpsc::channel();
        let handle = spawn(
            move |cancel, _| {
                let _ = started_tx.send(());
                while !cancel.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                JobReport {
                    outcomes: Vec::new(),
                    cancelled: true,
                }
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        handle.cancel();
        let (_, report) = collect(&rx);
        assert!(report.cancelled);
        assert!(!report.is_success());
    }

    #[test]
    fn panicking_work_still_finishes_without_success() {
        let (tx, rx) = mpsc::channel();
        // The panic message printed during this test is expected.
        let handle = spawn(
            |_, _| panic!("simulated failure"),
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();
        let (_, report) = collect(&rx);
        handle.join();
        assert!(!report.is_success());
    }
}
