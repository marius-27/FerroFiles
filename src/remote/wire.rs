//! The packets of SFTP version 3 (draft-ietf-secsh-filexfer-02), which is
//! what OpenSSH and nearly all other servers speak.

use std::io::{self, Read};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{RemoteError, RemoteKind};

pub(super) const INIT: u8 = 1;
pub(super) const VERSION: u8 = 2;
pub(super) const OPEN: u8 = 3;
pub(super) const CLOSE: u8 = 4;
pub(super) const READ: u8 = 5;
pub(super) const WRITE: u8 = 6;
pub(super) const LSTAT: u8 = 7;
pub(super) const SETSTAT: u8 = 9;
pub(super) const FSETSTAT: u8 = 10;
pub(super) const OPENDIR: u8 = 11;
pub(super) const READDIR: u8 = 12;
pub(super) const REMOVE: u8 = 13;
pub(super) const MKDIR: u8 = 14;
pub(super) const RMDIR: u8 = 15;
pub(super) const REALPATH: u8 = 16;
pub(super) const RENAME: u8 = 18;
pub(super) const READLINK: u8 = 19;
pub(super) const SYMLINK: u8 = 20;
pub(super) const STATUS: u8 = 101;
pub(super) const HANDLE: u8 = 102;
pub(super) const DATA: u8 = 103;
pub(super) const NAME: u8 = 104;
pub(super) const ATTRS: u8 = 105;
pub(super) const EXTENDED: u8 = 200;

pub(super) const OPEN_READ: u32 = 0x01;
/// Write, create, and fail if the file exists.
pub(super) const OPEN_NEW: u32 = 0x02 | 0x08 | 0x20;

pub(super) const STATUS_OK: u32 = 0;
pub(super) const STATUS_EOF: u32 = 1;

/// Larger packets are not legitimate: servers send at most 256 KiB.
const MAX_PACKET: usize = 300 * 1024;

const HAS_SIZE: u32 = 0x1;
const HAS_OWNER: u32 = 0x2;
const HAS_MODE: u32 = 0x4;
const HAS_TIMES: u32 = 0x8;
const HAS_EXTENDED: u32 = 0x8000_0000;

/// Builds a packet, with its length in front.
pub(super) struct Builder(Vec<u8>);

impl Builder {
    pub(super) fn new(kind: u8) -> Self {
        Self(vec![0, 0, 0, 0, kind])
    }

    pub(super) fn u32(mut self, value: u32) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub(super) fn u64(mut self, value: u64) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub(super) fn bytes(self, value: &[u8]) -> Self {
        // Never near 4 GiB: names, handles and blocks of files.
        let mut this = self.u32(value.len() as u32);
        this.0.extend_from_slice(value);
        this
    }

    pub(super) fn attributes(self, mode: Option<u32>, modified: Option<SystemTime>) -> Self {
        let seconds = modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|age| u32::try_from(age.as_secs()).ok());
        let mode_flag = if mode.is_some() { HAS_MODE } else { 0 };
        let time_flag = if seconds.is_some() { HAS_TIMES } else { 0 };
        let mut this = self.u32(mode_flag | time_flag);
        if let Some(mode) = mode {
            this = this.u32(mode);
        }
        if let Some(seconds) = seconds {
            // Accessed and modified.
            this = this.u32(seconds).u32(seconds);
        }
        this
    }

    pub(super) fn finish(mut self) -> Vec<u8> {
        let length = (self.0.len() - 4) as u32;
        self.0[..4].copy_from_slice(&length.to_be_bytes());
        self.0
    }
}

/// A received packet and how much of it was read.
#[derive(Debug)]
pub(super) struct Packet {
    pub(super) kind: u8,
    data: Vec<u8>,
    position: usize,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Attrs {
    pub(super) size: Option<u64>,
    pub(super) mode: Option<u32>,
    pub(super) modified: Option<SystemTime>,
}

impl Attrs {
    pub(super) fn kind(&self) -> RemoteKind {
        match self.mode.unwrap_or(0) & 0o170_000 {
            0o040_000 => RemoteKind::Folder,
            0o100_000 => RemoteKind::File,
            0o120_000 => RemoteKind::Link,
            _ => RemoteKind::Other,
        }
    }
}

impl Packet {
    pub(super) fn read_from(input: &mut impl Read) -> io::Result<Self> {
        let mut head = [0; 5];
        input.read_exact(&mut head)?;
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if length == 0 || length > MAX_PACKET {
            return Err(io::Error::other("the server did not answer as SFTP"));
        }
        let mut data = vec![0; length - 1];
        input.read_exact(&mut data)?;
        Ok(Self {
            kind: head[4],
            data,
            position: 0,
        })
    }

    fn take(&mut self, length: usize) -> Result<&[u8], RemoteError> {
        let end = self.position.checked_add(length);
        let part = end.and_then(|end| self.data.get(self.position..end));
        let part = part.ok_or_else(malformed)?;
        self.position += length;
        Ok(part)
    }

    pub(super) fn u32(&mut self) -> Result<u32, RemoteError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64, RemoteError> {
        Ok(u64::from(self.u32()?) << 32 | u64::from(self.u32()?))
    }

    pub(super) fn bytes(&mut self) -> Result<&[u8], RemoteError> {
        let length = self.u32()? as usize;
        self.take(length)
    }

    pub(super) fn at_end(&self) -> bool {
        self.position == self.data.len()
    }

    pub(super) fn attrs(&mut self) -> Result<Attrs, RemoteError> {
        let flags = self.u32()?;
        let mut attrs = Attrs::default();
        if flags & HAS_SIZE != 0 {
            attrs.size = Some(self.u64()?);
        }
        if flags & HAS_OWNER != 0 {
            self.take(8)?;
        }
        if flags & HAS_MODE != 0 {
            attrs.mode = Some(self.u32()?);
        }
        if flags & HAS_TIMES != 0 {
            self.u32()?;
            let seconds = self.u32()?;
            attrs.modified = Some(UNIX_EPOCH + Duration::from_secs(seconds.into()));
        }
        if flags & HAS_EXTENDED != 0 {
            for _ in 0..self.u32()? {
                self.bytes()?;
                self.bytes()?;
            }
        }
        Ok(attrs)
    }
}

pub(super) fn malformed() -> RemoteError {
    RemoteError::Refused("its answer makes no sense".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_survive_a_round_trip() {
        let date = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let bytes = Builder::new(ATTRS)
            .u32(7)
            .bytes(b"name")
            .attributes(Some(0o100_644), Some(date))
            .finish();
        let mut packet = Packet::read_from(&mut bytes.as_slice()).unwrap();
        assert_eq!(packet.kind, ATTRS);
        assert_eq!(packet.u32().unwrap(), 7);
        assert_eq!(packet.bytes().unwrap(), b"name");
        let attrs = packet.attrs().unwrap();
        assert_eq!(attrs.kind(), RemoteKind::File);
        assert_eq!(attrs.modified, Some(date));
        assert!(packet.at_end());
        assert!(packet.u32().is_err());
    }

    #[test]
    fn hostile_lengths_are_refused() {
        // More than the packet holds.
        let bytes = Builder::new(DATA).u32(u32::MAX).finish();
        let mut packet = Packet::read_from(&mut bytes.as_slice()).unwrap();
        assert!(packet.bytes().is_err());
        // A login message instead of SFTP looks like a huge packet.
        assert!(Packet::read_from(&mut &b"Welcome to the server"[..]).is_err());
        assert!(Packet::read_from(&mut &[0, 0, 0, 0, 1][..]).is_err());
    }
}
