//! SFTP through the system's `ssh` program.
//!
//! Encryption, server keys (`known_hosts`), logins, agents and the user's
//! `~/.ssh/config` are all left to OpenSSH; this only speaks the file
//! protocol over its input and output. No command is ever run on the
//! server: only its "sftp" subsystem is requested.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io::{BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::askpass::{Listener, Question, SOCKET_VARIABLE};
use super::wire::{self, Attrs, Builder, Packet, malformed};
use super::{
    Attributes, Backend, Capabilities, RemoteEntry, RemoteError, RemotePath, Sink, Source,
};
use crate::operations::CancelToken;

/// Every server must accept blocks of this size.
const BLOCK: usize = 32 * 1024;
/// Requests sent before waiting for the first answer. One at a time would
/// be very slow over long distances.
const WINDOW: usize = 32;
/// ssh itself notices a dead connection after about 45 seconds.
const SILENCE: Duration = Duration::from_secs(90);

/// Where to connect. The name may also be an alias in `~/.ssh/config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

impl Server {
    /// Reads "host", "user@host", "user@host:port" or "user@[ipv6]:port".
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix("sftp://").unwrap_or(text);
        let text = text.strip_suffix('/').unwrap_or(text);
        let (user, place) = match text.rsplit_once('@') {
            Some((user, place)) => (Some(user.to_owned()), place),
            None => (None, text),
        };
        let (host, port) = if let Some(rest) = place.strip_prefix('[') {
            let (host, rest) = rest.split_once(']')?;
            match rest {
                "" => (host, None),
                _ => (host, Some(rest.strip_prefix(':')?)),
            }
        } else {
            match place.split_once(':') {
                // Several colons without brackets: an IPv6 address.
                Some((_, rest)) if rest.contains(':') => (place, None),
                Some((host, port)) => (host, Some(port)),
                None => (place, None),
            }
        };
        let port = match port {
            Some(port) => Some(port.parse().ok().filter(|&port| port != 0)?),
            None => None,
        };
        // Nothing that ssh could take for an option or a shell could act on
        // in the user's own configuration.
        let plain = |text: &str, extra: &str| {
            !text.is_empty()
                && !text.starts_with('-')
                && text
                    .chars()
                    .all(|c| c.is_alphanumeric() || extra.contains(c))
        };
        if !plain(host, ".-_:%") || !user.as_deref().is_none_or(|user| plain(user, ".-_+@\\$")) {
            return None;
        }
        Some(Self {
            user,
            host: host.to_owned(),
            port,
        })
    }
}

/// How to run `ssh`.
#[derive(Debug, Clone)]
pub struct SshOptions {
    /// The program that passes on questions: FerroFiles itself.
    pub askpass: PathBuf,
    /// Placed first, for example `-F file`. Used by tests.
    pub arguments: Vec<OsString>,
}

pub struct Sftp {
    process: Child,
    /// `None` once the connection is given up.
    input: Option<ChildStdin>,
    packets: Receiver<Result<Packet, String>>,
    messages: Arc<Mutex<Vec<u8>>>,
    messages_reader: JoinHandle<()>,
    next_id: u32,
    /// Answers that came before they were waited for.
    early: HashMap<u32, Packet>,
    /// Requests nobody waits for any more.
    abandoned: HashSet<u32>,
    can_sync: bool,
    cancel: CancelToken,
}

impl Sftp {
    /// Connects and logs in. `answer` is asked for passwords and about
    /// unknown servers, on another thread; a server whose key changed is
    /// always refused.
    pub fn connect(
        server: &Server,
        options: &SshOptions,
        cancel: CancelToken,
        answer: impl Fn(Question) -> Option<String> + Send + 'static,
    ) -> Result<Self, RemoteError> {
        let failed = |what: &str, error: std::io::Error| {
            RemoteError::Local(format!("Cannot start {what}: {error}"))
        };
        let questions = Listener::start(answer).map_err(|e| failed("the login dialog", e))?;
        let mut command = Command::new("ssh");
        command.args(&options.arguments);
        // The first value wins, so these come before the user's own.
        for option in [
            "StrictHostKeyChecking=ask",
            "ConnectTimeout=20",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
            "NumberOfPasswordPrompts=3",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ClearAllForwardings=yes",
            "PermitLocalCommand=no",
            "RemoteCommand=none",
            "RequestTTY=no",
            // Would stay behind in the background.
            "ControlMaster=no",
        ] {
            command.arg("-o").arg(option);
        }
        if let Some(user) = &server.user {
            command.arg("-l").arg(user);
        }
        if let Some(port) = server.port {
            command.arg("-p").arg(port.to_string());
        }
        command.args(["-s", "--", &server.host, "sftp"]);
        let mut process = command
            .env("SSH_ASKPASS", &options.askpass)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(SOCKET_VARIABLE, questions.socket())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| failed("the “ssh” program", error))?;

        let (sender, packets) = sync_channel(WINDOW);
        let output = process.stdout.take();
        let errors = process.stderr.take();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let kept = messages.clone();
        let threads = std::thread::Builder::new()
            .name("ferrofiles-sftp".into())
            .spawn(move || {
                let Some(output) = output else { return };
                let mut output = BufReader::with_capacity(4 * BLOCK, output);
                loop {
                    let packet = Packet::read_from(&mut output).map_err(|error| {
                        // The end is explained by what ssh printed.
                        let ended = error.kind() == std::io::ErrorKind::UnexpectedEof;
                        if ended {
                            String::new()
                        } else {
                            error.to_string()
                        }
                    });
                    let last = packet.is_err();
                    if sender.send(packet).is_err() || last {
                        break;
                    }
                }
            })
            .and_then(|_| {
                std::thread::Builder::new()
                    .name("ferrofiles-ssh-messages".into())
                    .spawn(move || {
                        if let Some(errors) = errors {
                            collect(errors, &kept);
                        }
                    })
            });
        let messages_reader = match threads {
            Ok(thread) => thread,
            Err(error) => {
                let _ = process.kill();
                let _ = process.wait();
                return Err(failed("a thread", error));
            }
        };
        let mut sftp = Self {
            input: process.stdin.take(),
            process,
            packets,
            messages,
            messages_reader,
            next_id: 0,
            early: HashMap::new(),
            abandoned: HashSet::new(),
            can_sync: false,
            cancel,
        };
        sftp.send(Builder::new(wire::INIT).u32(3))?;
        // The user may take any time to answer; ssh limits the rest.
        let mut version = sftp.receive(None)?;
        if version.kind != wire::VERSION || version.u32()? < 3 {
            return Err(malformed());
        }
        while !version.at_end() {
            let name = version.bytes()?.to_vec();
            let value = version.bytes()?;
            sftp.can_sync |= name == b"fsync@openssh.com" && value == b"1";
        }
        Ok(sftp)
    }

    fn send(&mut self, packet: Builder) -> Result<(), RemoteError> {
        let sent = match &mut self.input {
            Some(input) => input.write_all(&packet.finish()).is_ok(),
            None => false,
        };
        if sent { Ok(()) } else { Err(self.lost("")) }
    }

    /// Sends a request, whose packet starts with a number that its answer
    /// repeats.
    fn request(
        &mut self,
        kind: u8,
        fill: impl FnOnce(Builder) -> Builder,
    ) -> Result<u32, RemoteError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.send(fill(Builder::new(kind).u32(id)))?;
        Ok(id)
    }

    /// The next packet of any kind.
    fn receive(&mut self, limit: Option<Duration>) -> Result<Packet, RemoteError> {
        let start = Instant::now();
        loop {
            match self.packets.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(packet)) => return Ok(packet),
                Ok(Err(problem)) => return Err(self.lost(&problem)),
                Err(RecvTimeoutError::Disconnected) => return Err(self.lost("")),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.cancel.is_cancelled() {
                return Err(RemoteError::Cancelled);
            }
            if limit.is_some_and(|limit| start.elapsed() > limit) {
                return Err(self.lost("the server does not answer"));
            }
        }
    }

    fn answer(&mut self, id: u32) -> Result<Packet, RemoteError> {
        if let Some(packet) = self.early.remove(&id) {
            return Ok(packet);
        }
        loop {
            let mut packet = match self.receive(Some(SILENCE)) {
                Ok(packet) => packet,
                Err(error) => {
                    self.abandoned.insert(id);
                    return Err(error);
                }
            };
            let found = packet.u32()?;
            if found == id {
                return Ok(packet);
            }
            if !self.abandoned.remove(&found) {
                if self.early.len() > 2 * WINDOW {
                    return Err(malformed());
                }
                self.early.insert(found, packet);
            }
        }
    }

    /// An answer that must be of `kind`, or tells what went wrong.
    fn expect(&mut self, id: u32, kind: u8) -> Result<Packet, RemoteError> {
        let mut packet = self.answer(id)?;
        if packet.kind == kind {
            return Ok(packet);
        }
        match status(&mut packet)? {
            (wire::STATUS_OK | wire::STATUS_EOF, _) => Err(malformed()),
            (code, text) => Err(refusal(code, text)),
        }
    }

    /// For requests answered only by success or failure.
    fn done(&mut self, id: u32) -> Result<(), RemoteError> {
        match status(&mut self.answer(id)?)? {
            (wire::STATUS_OK, _) => Ok(()),
            (code, text) => Err(refusal(code, text)),
        }
    }

    fn simple(&mut self, kind: u8, path: &RemotePath) -> Result<(), RemoteError> {
        let id = self.request(kind, |packet| packet.bytes(path.as_bytes()))?;
        self.done(id)
    }

    fn handle(&mut self, id: u32) -> Result<Vec<u8>, RemoteError> {
        Ok(self.expect(id, wire::HANDLE)?.bytes()?.to_vec())
    }

    fn close(&mut self, handle: &[u8]) -> Result<(), RemoteError> {
        let id = self.request(wire::CLOSE, |packet| packet.bytes(handle))?;
        self.done(id)
    }

    /// Closes after a failure, without waiting for the answer.
    fn abandon(&mut self, handle: &[u8], waiting: impl Iterator<Item = u32>) {
        self.abandoned.extend(waiting);
        if let Ok(id) = self.request(wire::CLOSE, |packet| packet.bytes(handle)) {
            self.abandoned.insert(id);
        }
    }

    /// Ends the connection and finds out why it broke.
    fn lost(&mut self, problem: &str) -> RemoteError {
        self.input = None;
        // ssh ends by itself when the server is gone; give it a moment to
        // say why.
        let deadline = Instant::now() + Duration::from_secs(1);
        while !self.messages_reader.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
        let messages = self.messages.lock().unwrap_or_else(PoisonError::into_inner);
        explain(&String::from_utf8_lossy(&messages), problem)
    }

    fn read_blocks(
        &mut self,
        handle: &[u8],
        size: u64,
        waiting: &mut VecDeque<(u32, u64, usize)>,
        sink: &mut Sink<'_>,
    ) -> Result<(), RemoteError> {
        let mut next = 0u64;
        let mut ended = false;
        loop {
            if self.cancel.is_cancelled() {
                return Err(RemoteError::Cancelled);
            }
            // Past the expected end only one block is asked for, to see
            // that the file really ends there.
            while !ended && waiting.len() < WINDOW && (next < size || waiting.is_empty()) {
                let id = self.request(wire::READ, |packet| {
                    packet.bytes(handle).u64(next).u32(BLOCK as u32)
                })?;
                waiting.push_back((id, next, BLOCK));
                next += BLOCK as u64;
            }
            let Some(&(id, offset, length)) = waiting.front() else {
                return Ok(());
            };
            let mut packet = self.answer(id)?;
            waiting.pop_front();
            if packet.kind != wire::DATA {
                match status(&mut packet)? {
                    (wire::STATUS_EOF, _) => {
                        ended = true;
                        continue;
                    }
                    (code, text) => return Err(refusal(code, text)),
                }
            }
            let data = packet.bytes()?;
            if data.is_empty() || data.len() > length {
                return Err(malformed());
            }
            sink(offset, data)?;
            let missing = length - data.len();
            if missing > 0 {
                // Allowed in the middle of a file, too: ask for the rest.
                let offset = offset + data.len() as u64;
                let id = self.request(wire::READ, |packet| {
                    packet.bytes(handle).u64(offset).u32(missing as u32)
                })?;
                waiting.push_front((id, offset, missing));
            }
        }
    }

    fn write_blocks(
        &mut self,
        handle: &[u8],
        waiting: &mut VecDeque<u32>,
        source: &mut Source<'_>,
    ) -> Result<(), RemoteError> {
        let mut block = vec![0; BLOCK];
        let mut offset = 0u64;
        loop {
            if self.cancel.is_cancelled() {
                return Err(RemoteError::Cancelled);
            }
            let length = source(&mut block)?;
            if length > 0 {
                let id = self.request(wire::WRITE, |packet| {
                    packet.bytes(handle).u64(offset).bytes(&block[..length])
                })?;
                waiting.push_back(id);
                offset += length as u64;
            }
            while waiting.len() >= WINDOW || (length == 0 && !waiting.is_empty()) {
                let id = waiting[0];
                let result = self.done(id);
                waiting.pop_front();
                result?;
            }
            if length == 0 {
                return Ok(());
            }
        }
    }

    fn list_open(
        &mut self,
        handle: &[u8],
        folder: &RemotePath,
    ) -> Result<(Vec<RemoteEntry>, usize), RemoteError> {
        let mut entries = Vec::new();
        let mut unusable = 0;
        loop {
            if self.cancel.is_cancelled() {
                return Err(RemoteError::Cancelled);
            }
            let id = self.request(wire::READDIR, |packet| packet.bytes(handle))?;
            let mut packet = self.answer(id)?;
            if packet.kind != wire::NAME {
                return match status(&mut packet)? {
                    (wire::STATUS_EOF, _) => Ok((entries, unusable)),
                    (code, text) => Err(refusal(code, text)),
                };
            }
            for _ in 0..packet.u32()? {
                let name = packet.bytes()?.to_vec();
                packet.bytes()?; // The same as a line of "ls -l".
                let attrs = packet.attrs()?;
                if name == b"." || name == b".." {
                    continue;
                }
                match folder.join(&name) {
                    Some(path) => entries.push(entry(path, &attrs)),
                    None => unusable += 1,
                }
            }
        }
    }
}

impl Drop for Sftp {
    fn drop(&mut self) {
        self.input = None;
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Backend for Sftp {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            trash: false,
            watch: false,
            sync: self.can_sync,
        }
    }

    fn set_cancel(&mut self, cancel: CancelToken) {
        self.cancel = cancel;
    }

    fn home(&mut self) -> Result<RemotePath, RemoteError> {
        let id = self.request(wire::REALPATH, |packet| packet.bytes(b"."))?;
        let mut packet = self.expect(id, wire::NAME)?;
        packet.u32()?;
        RemotePath::new(packet.bytes()?).ok_or_else(malformed)
    }

    fn list(&mut self, folder: &RemotePath) -> Result<(Vec<RemoteEntry>, usize), RemoteError> {
        let id = self.request(wire::OPENDIR, |packet| packet.bytes(folder.as_bytes()))?;
        let handle = self.handle(id)?;
        let result = self.list_open(&handle, folder);
        self.abandon(&handle, std::iter::empty());
        result
    }

    fn metadata(&mut self, path: &RemotePath) -> Result<RemoteEntry, RemoteError> {
        let id = self.request(wire::LSTAT, |packet| packet.bytes(path.as_bytes()))?;
        let attrs = self.expect(id, wire::ATTRS)?.attrs()?;
        Ok(entry(path.clone(), &attrs))
    }

    fn read_link(&mut self, path: &RemotePath) -> Result<Vec<u8>, RemoteError> {
        let id = self.request(wire::READLINK, |packet| packet.bytes(path.as_bytes()))?;
        let mut packet = self.expect(id, wire::NAME)?;
        packet.u32()?;
        Ok(packet.bytes()?.to_vec())
    }

    fn read(&mut self, path: &RemotePath, sink: &mut Sink<'_>) -> Result<(), RemoteError> {
        let size = self.metadata(path)?.size;
        let id = self.request(wire::OPEN, |packet| {
            packet
                .bytes(path.as_bytes())
                .u32(wire::OPEN_READ)
                .attributes(None, None)
        })?;
        let handle = self.handle(id)?;
        let mut waiting = VecDeque::new();
        let result = self.read_blocks(&handle, size, &mut waiting, sink);
        self.abandon(&handle, waiting.iter().map(|&(id, _, _)| id));
        result
    }

    fn write_new(
        &mut self,
        path: &RemotePath,
        source: &mut Source<'_>,
        attributes: Attributes,
    ) -> Result<(), RemoteError> {
        let id = self.request(wire::OPEN, |packet| {
            packet
                .bytes(path.as_bytes())
                .u32(wire::OPEN_NEW)
                .attributes(Some(0o600), None)
        })?;
        let handle = self.handle(id)?;
        let mut waiting = VecDeque::new();
        let result = self
            .write_blocks(&handle, &mut waiting, source)
            .and_then(|()| {
                let id = self.request(wire::FSETSTAT, |packet| {
                    packet
                        .bytes(&handle)
                        .attributes(Some(attributes.mode), attributes.modified)
                })?;
                self.done(id)
            })
            .and_then(|()| {
                if !self.can_sync {
                    return Ok(());
                }
                let id = self.request(wire::EXTENDED, |packet| {
                    packet.bytes(b"fsync@openssh.com").bytes(&handle)
                })?;
                self.done(id)
            });
        if let Err(error) = result {
            self.abandon(&handle, waiting.into_iter());
            return Err(error);
        }
        // Some servers report a full disk only here.
        self.close(&handle)
    }

    fn create_folder(&mut self, path: &RemotePath) -> Result<(), RemoteError> {
        let id = self.request(wire::MKDIR, |packet| {
            packet.bytes(path.as_bytes()).attributes(Some(0o700), None)
        })?;
        self.done(id)
    }

    fn create_link(&mut self, path: &RemotePath, target: &[u8]) -> Result<(), RemoteError> {
        // OpenSSH has the two the other way round than the specification,
        // and others follow it.
        let id = self.request(wire::SYMLINK, |packet| {
            packet.bytes(target).bytes(path.as_bytes())
        })?;
        self.done(id)
    }

    fn set_attributes(
        &mut self,
        path: &RemotePath,
        attributes: Attributes,
    ) -> Result<(), RemoteError> {
        let id = self.request(wire::SETSTAT, |packet| {
            packet
                .bytes(path.as_bytes())
                .attributes(Some(attributes.mode), attributes.modified)
        })?;
        self.done(id)
    }

    fn rename(&mut self, from: &RemotePath, to: &RemotePath) -> Result<(), RemoteError> {
        // Version 3 forbids replacing, but servers then only say "failure".
        let id = self.request(wire::RENAME, |packet| {
            packet.bytes(from.as_bytes()).bytes(to.as_bytes())
        })?;
        match self.done(id) {
            Err(RemoteError::Refused(_)) if self.metadata(to).is_ok() => {
                Err(RemoteError::AlreadyExists)
            }
            result => result,
        }
    }

    fn remove_file(&mut self, path: &RemotePath) -> Result<(), RemoteError> {
        self.simple(wire::REMOVE, path)
    }

    fn remove_folder(&mut self, path: &RemotePath) -> Result<(), RemoteError> {
        self.simple(wire::RMDIR, path)
    }
}

fn entry(path: RemotePath, attrs: &Attrs) -> RemoteEntry {
    RemoteEntry {
        path,
        kind: attrs.kind(),
        size: attrs.size.unwrap_or(0),
        modified: attrs.modified,
        mode: attrs.mode,
    }
}

fn status(packet: &mut Packet) -> Result<(u32, String), RemoteError> {
    if packet.kind != wire::STATUS {
        return Err(malformed());
    }
    let code = packet.u32()?;
    // Old servers leave the text out.
    let text = packet.bytes().unwrap_or_default();
    Ok((code, String::from_utf8_lossy(text).into_owned()))
}

fn refusal(code: u32, text: String) -> RemoteError {
    match code {
        2 => RemoteError::NotFound,
        3 => RemoteError::PermissionDenied,
        8 => RemoteError::Unsupported("this on the server"),
        _ if text.is_empty() => RemoteError::Refused(format!("error {code}")),
        _ => RemoteError::Refused(text),
    }
}

/// Keeps the last few KiB of what ssh prints.
fn collect(mut errors: impl Read, kept: &Mutex<Vec<u8>>) {
    const KEEP: usize = 8 * 1024;
    let mut buffer = [0; 1024];
    while let Ok(length @ 1..) = errors.read(&mut buffer) {
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.extend_from_slice(&buffer[..length]);
        let excess = kept.len().saturating_sub(KEEP);
        kept.drain(..excess);
    }
}

/// Finds the reason for a lost connection in what ssh printed.
fn explain(messages: &str, problem: &str) -> RemoteError {
    if messages.contains("IDENTIFICATION HAS CHANGED") {
        return RemoteError::HostKeyChanged;
    }
    if messages.contains("Host key verification failed") {
        return RemoteError::HostKeyNotAccepted;
    }
    let last = messages
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty() && !line.starts_with("Warning: Permanently added"));
    match last {
        Some(line) if line.contains("Permission denied") => {
            RemoteError::LoginFailed(line.to_owned())
        }
        Some(line) if line.contains("Too many authentication failures") => {
            RemoteError::LoginFailed(line.to_owned())
        }
        Some(line) if problem.is_empty() => RemoteError::Disconnected(line.to_owned()),
        _ => RemoteError::Disconnected(problem.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_read_and_dangerous_ones_refused() {
        let server = |user: Option<&str>, host: &str, port| {
            Some(Server {
                user: user.map(str::to_owned),
                host: host.to_owned(),
                port,
            })
        };
        assert_eq!(
            Server::parse("example.org"),
            server(None, "example.org", None)
        );
        assert_eq!(
            Server::parse(" me@nas:2222 "),
            server(Some("me"), "nas", Some(2222))
        );
        assert_eq!(
            Server::parse("sftp://me@nas/"),
            server(Some("me"), "nas", None)
        );
        assert_eq!(Server::parse("[::1]:22"), server(None, "::1", Some(22)));
        assert_eq!(
            Server::parse("me@fe80::1"),
            server(Some("me"), "fe80::1", None)
        );
        for text in [
            "",
            "me@",
            "@host",
            "-oProxyCommand=x",
            "me@-oProxyCommand=x",
            "-l@host",
            "host;id",
            "$(id)",
            "a b",
            "host:0",
            "host:99999",
            "host/folder",
        ] {
            assert_eq!(Server::parse(text), None, "{text:?}");
        }
    }
}
