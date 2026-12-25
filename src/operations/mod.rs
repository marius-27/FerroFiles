//! Filesystem jobs that run outside the UI thread.

mod job;
mod worker;

pub use job::{CancelToken, JobEvent, JobReport, Outcome, Progress};
pub use worker::{JobHandle, spawn};
