//! Settings kept between runs, as TOML files. The caller chooses the
//! folders, so tests never touch the user's own files. Nothing secret
//! belongs here: the files are plain text.

mod preferences;
mod store;

pub use preferences::Preferences;
pub use store::{Loaded, load, save};
