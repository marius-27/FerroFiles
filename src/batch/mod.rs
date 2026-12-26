//! Tools that work on many entries at once.

mod compare;
mod rename;

pub use compare::{ComparedEntry, Comparison, compare_entries, same_content};
pub use rename::{BatchItem, BatchPlan, Planned, RenameProblem, RenameRule, plan_renames};
