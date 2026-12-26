//! Questions from `ssh`: passwords, passphrases and unknown server keys.
//!
//! `ssh` runs the program named in `SSH_ASKPASS` and reads its output. That
//! program is FerroFiles itself, which passes the question on to the window
//! through a socket in a folder only the user can enter. Answers are never
//! stored, logged, or put on a command line or in the environment.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::io::{self, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Set for `ssh`; makes FerroFiles act as the program that answers.
pub const SOCKET_VARIABLE: &str = "FERROFILES_ASKPASS";

const MAX_QUESTION: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// Whether to trust a server never seen before; the text has its key's
    /// fingerprint. The answer is "yes" or nothing.
    TrustServer(String),
    /// A password or passphrase.
    Secret(String),
}

impl Question {
    fn new(text: String) -> Self {
        // ssh words it so, and passes nothing else to tell them apart.
        if text.contains("(yes/no") {
            Self::TrustServer(text)
        } else {
            Self::Secret(text)
        }
    }
}

/// Answers questions until dropped.
pub(super) struct Listener {
    folder: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Listener {
    /// `answer` runs on another thread and may wait for the user; `None`
    /// refuses.
    pub(super) fn start(
        answer: impl Fn(Question) -> Option<String> + Send + 'static,
    ) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let base = base
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let folder = base.join(format!("ferrofiles-ask-{}-{number}", std::process::id()));
        // Exclusive: fails if somebody else made it.
        DirBuilder::new().mode(0o700).create(&folder)?;
        let listener = Self {
            folder,
            stop: Arc::default(),
        };
        let socket = UnixListener::bind(listener.socket())?;
        let stop = listener.stop.clone();
        std::thread::Builder::new()
            .name("ferrofiles-askpass".into())
            .spawn(move || {
                for stream in socket.incoming() {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    // A failed exchange counts as no answer for ssh.
                    let _ = stream.and_then(|stream| reply(stream, &answer));
                }
            })?;
        Ok(listener)
    }

    pub(super) fn socket(&self) -> PathBuf {
        self.folder.join("socket")
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wakes the thread, which then sees that it should stop.
        let _ = UnixStream::connect(self.socket());
        let _ = fs::remove_file(self.socket());
        let _ = fs::remove_dir(&self.folder);
    }
}

fn reply(mut stream: UnixStream, answer: &impl Fn(Question) -> Option<String>) -> io::Result<()> {
    let mut text = Vec::new();
    (&mut stream).take(MAX_QUESTION).read_to_end(&mut text)?;
    let text = String::from_utf8_lossy(&text).trim().to_owned();
    if let Some(answer) = answer(Question::new(text)) {
        stream.write_all(b"+")?;
        stream.write_all(answer.as_bytes())?;
    }
    Ok(())
}

/// What FerroFiles does when `ssh` runs it: ask, print the answer. `false`
/// if there is none.
pub fn ask(socket: &OsStr, question: &OsStr) -> bool {
    let exchange = || -> io::Result<Option<Vec<u8>>> {
        let mut stream = UnixStream::connect(Path::new(socket))?;
        stream.write_all(question.as_encoded_bytes())?;
        stream.shutdown(std::net::Shutdown::Write)?;
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer)?;
        Ok(answer.strip_prefix(b"+").map(<[u8]>::to_vec))
    };
    let Ok(Some(mut answer)) = exchange() else {
        return false;
    };
    answer.push(b'\n');
    io::stdout().write_all(&answer).is_ok()
}
