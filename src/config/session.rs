use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::model::ViewOptions;

/// More tabs than anyone opens; keeps a damaged file from opening thousands.
const MAX_TABS: usize = 50;

/// What was open when the window was last used (`session.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub active_side: usize,
    pub window: WindowState,
    /// Left, then right.
    pub sides: Vec<SideState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
            maximized: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SideState {
    pub active_tab: usize,
    pub tabs: Vec<TabState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabState {
    #[serde(serialize_with = "write_path", deserialize_with = "read_path")]
    pub folder: PathBuf,
    #[serde(default)]
    pub view: ViewOptions,
}

impl Session {
    pub const FILE_NAME: &str = "session.toml";

    /// The same session with only usable values: the file may be old,
    /// damaged or edited by hand. Whether folders still exist is checked
    /// when they are opened, in the background.
    #[must_use]
    pub fn cleaned(mut self) -> Self {
        self.window.width = self.window.width.clamp(600, 16_384);
        self.window.height = self.window.height.clamp(400, 16_384);
        self.sides.truncate(2);
        self.active_side = self.active_side.min(1);
        for side in &mut self.sides {
            side.tabs.retain(|tab| tab.folder.is_absolute());
            side.tabs.truncate(MAX_TABS);
            side.active_tab = side.active_tab.min(side.tabs.len().saturating_sub(1));
        }
        self
    }
}

/// TOML text is UTF-8 but Linux paths may not be; those are stored as bytes.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredPath {
    Text(String),
    Bytes(Vec<u8>),
}

fn write_path<S: Serializer>(path: &std::path::Path, serializer: S) -> Result<S::Ok, S::Error> {
    match path.to_str() {
        Some(text) => StoredPath::Text(text.to_owned()),
        None => StoredPath::Bytes(path.as_os_str().as_bytes().to_vec()),
    }
    .serialize(serializer)
}

fn read_path<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
    Ok(match StoredPath::deserialize(deserializer)? {
        StoredPath::Text(text) => PathBuf::from(text),
        StoredPath::Bytes(bytes) => PathBuf::from(OsString::from_vec(bytes)),
    })
}
