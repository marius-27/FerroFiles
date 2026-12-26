//! Filesystem jobs that run outside the UI thread.

mod batch_rename;
mod execute;
mod extract;
mod job;
mod pack;
mod transfer;
mod worker;

pub use execute::{Job, execute};
pub use extract::extract_archive;
pub(crate) use extract::{create_staging, publish_folder};
pub use job::{CancelToken, JobEvent, JobReport, Outcome, Progress};
pub use pack::create_archive;
pub(crate) use transfer::{
    Created, Item, Meter, Plan, Stop, Version, create_temp_file, open_source, plan, publish,
};
pub use transfer::{MoveOptions, copy_entries, move_entries};
pub use worker::{JobHandle, spawn};
