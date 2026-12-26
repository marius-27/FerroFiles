//! Settings kept between runs, as TOML files. The caller chooses the
//! folders, so tests never touch the user's own files. Nothing secret
//! belongs here: the files are plain text.

mod preferences;
mod session;
mod store;

pub use preferences::Preferences;
pub use session::{Session, SideState, TabState, WindowState};
pub use store::{Loaded, load, save, save_unsynced};
