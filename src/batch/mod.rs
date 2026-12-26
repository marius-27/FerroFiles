//! Tools that work on many entries at once.

mod rename;

pub use rename::{BatchItem, BatchPlan, Planned, RenameProblem, RenameRule, plan_renames};
