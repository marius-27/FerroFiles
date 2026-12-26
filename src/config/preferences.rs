use serde::{Deserialize, Serialize};

use crate::model::ViewOptions;

/// What the user chose in the Preferences window (`config.toml`). Missing
/// settings get their default, so older files keep working.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// How new tabs show their folder.
    pub new_tabs: ViewOptions,
}

impl Preferences {
    pub const FILE_NAME: &str = "config.toml";
}
