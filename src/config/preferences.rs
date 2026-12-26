use serde::{Deserialize, Serialize};

use crate::model::ViewOptions;

/// What the user chose in the Preferences window (`config.toml`). Missing
/// settings get their default, so older files keep working.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Reopen the tabs and window size of the last session at startup.
    pub restore_session: bool,
    /// How new tabs show their folder.
    pub new_tabs: ViewOptions,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            restore_session: true,
            new_tabs: ViewOptions::default(),
        }
    }
}

impl Preferences {
    pub const FILE_NAME: &str = "config.toml";
}
