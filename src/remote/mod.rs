//! Files on other computers.
//!
//! Remote paths are their own type, never a `PathBuf`: nothing written for
//! local files can be run on one by mistake. What a remote place can do is
//! described by [`Capabilities`], and transfers only use the [`Backend`]
//! interface, so they can be tested without a network.

pub mod askpass;
mod path;
mod sftp;
mod transfer;
mod wire;

use std::fmt;
use std::time::SystemTime;

pub use path::RemotePath;
pub use sftp::{Server, Sftp, SshOptions};
pub use transfer::{RemoteReport, download, upload};

use crate::operations::CancelToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteKind {
    Folder,
    File,
    /// Never followed.
    Link,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub path: RemotePath,
    pub kind: RemoteKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Unix permissions, if the server tells.
    pub mode: Option<u32>,
}

/// Where a backend differs from local folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Removed items can be restored.
    pub trash: bool,
    /// Changes made by others are noticed without reloading.
    pub watch: bool,
    /// Written data can be forced to the disk before it is reported done.
    pub sync: bool,
}

/// Permissions and date to give a finished file or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attributes {
    pub mode: u32,
    pub modified: Option<SystemTime>,
}

/// Receives a part of a file and its position.
pub type Sink<'a> = dyn FnMut(u64, &[u8]) -> Result<(), RemoteError> + 'a;
/// Fills the buffer with the next part of a file; 0 at the end.
pub type Source<'a> = dyn FnMut(&mut [u8]) -> Result<usize, RemoteError> + 'a;

/// A place with files. No method replaces anything that exists.
pub trait Backend {
    fn capabilities(&self) -> Capabilities;
    /// Operations started later stop with `Cancelled` once `cancel` is set.
    fn set_cancel(&mut self, cancel: CancelToken);
    /// The folder to show first.
    fn home(&mut self) -> Result<RemotePath, RemoteError>;
    /// Entries whose names cannot be used are left out and counted.
    fn list(&mut self, folder: &RemotePath) -> Result<(Vec<RemoteEntry>, usize), RemoteError>;
    /// Describes `path` itself, not what a link leads to.
    fn metadata(&mut self, path: &RemotePath) -> Result<RemoteEntry, RemoteError>;
    fn read_link(&mut self, path: &RemotePath) -> Result<Vec<u8>, RemoteError>;
    fn read(&mut self, path: &RemotePath, sink: &mut Sink<'_>) -> Result<(), RemoteError>;
    /// Creates a file only its owner can use until `attributes` are set at
    /// the end. An incomplete file is left for the caller to remove.
    fn write_new(
        &mut self,
        path: &RemotePath,
        source: &mut Source<'_>,
        attributes: Attributes,
    ) -> Result<(), RemoteError>;
    /// Creates a folder only its owner can use.
    fn create_folder(&mut self, path: &RemotePath) -> Result<(), RemoteError>;
    fn create_link(&mut self, path: &RemotePath, target: &[u8]) -> Result<(), RemoteError>;
    fn set_attributes(
        &mut self,
        path: &RemotePath,
        attributes: Attributes,
    ) -> Result<(), RemoteError>;
    /// Fails if `to` exists.
    fn rename(&mut self, from: &RemotePath, to: &RemotePath) -> Result<(), RemoteError>;
    fn remove_file(&mut self, path: &RemotePath) -> Result<(), RemoteError>;
    /// Only an empty folder.
    fn remove_folder(&mut self, path: &RemotePath) -> Result<(), RemoteError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteError {
    NotFound,
    PermissionDenied,
    AlreadyExists,
    Unsupported(&'static str),
    /// The server refused, in its own words.
    Refused(String),
    /// The user did not accept the server's key.
    HostKeyNotAccepted,
    /// The key is not the one known from before: maybe another server.
    HostKeyChanged,
    LoginFailed(String),
    Disconnected(String),
    Cancelled,
    /// A file changed while it was being transferred.
    Changed(String),
    /// A problem on this computer.
    Local(String),
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("it does not exist on the server"),
            Self::PermissionDenied => f.write_str("the server denied permission"),
            Self::AlreadyExists => f.write_str("the name already exists at the destination"),
            Self::Unsupported(what) => write!(f, "{what} is not supported"),
            Self::Refused(text) => write!(f, "the server refused: {text}"),
            Self::HostKeyNotAccepted => f.write_str("the server's key was not accepted"),
            Self::HostKeyChanged => f.write_str(
                "the server's key is not the one known from before. Somebody may be \
                 intercepting the connection, or the server was reinstalled. If you are sure, \
                 remove the old key with “ssh-keygen -R <server>”",
            ),
            Self::LoginFailed(text) => write!(f, "could not log in: {text}"),
            Self::Disconnected(text) if text.is_empty() => {
                f.write_str("the connection to the server was lost")
            }
            Self::Disconnected(text) => write!(f, "no connection to the server: {text}"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Changed(name) => write!(f, "“{name}” changed during the transfer"),
            Self::Local(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for RemoteError {}

impl From<crate::fs::FsError> for RemoteError {
    fn from(error: crate::fs::FsError) -> Self {
        match error {
            crate::fs::FsError::AlreadyExists { .. } => Self::AlreadyExists,
            error => Self::Local(error.to_string()),
        }
    }
}
