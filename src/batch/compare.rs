//! Comparing the entries of two folders, without changing anything.
//!
//! Listings alone can prove that two files differ (another size), never that
//! they are the same: equal size and date are reported as just that. Only
//! [`same_content`], run on request, reads both files and compares every
//! byte, which unlike comparing hashes also needs no trust in a hash.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use rustix::fs::OFlags;

use crate::fs::FsError;
use crate::model::{EntryKind, FileEntry};
use crate::operations::CancelToken;

/// What the listings say about a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    OnlyLeft,
    OnlyRight,
    /// For example a file and a folder.
    DifferentKind,
    DifferentSize,
    /// Files of the same size; `same_date` allows for the two-second steps
    /// of FAT. The content may still differ.
    SameSize {
        same_date: bool,
    },
    /// Folders, links and special files on both sides: what is in them or
    /// where they lead is not compared.
    NotCompared,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparedEntry {
    pub name: OsString,
    pub left: Option<FileEntry>,
    pub right: Option<FileEntry>,
    pub result: Comparison,
}

/// Pairs the entries of two folders by exact name, sorted by name.
pub fn compare_entries(left: &[FileEntry], right: &[FileEntry]) -> Vec<ComparedEntry> {
    type Sides<'a> = (Option<&'a FileEntry>, Option<&'a FileEntry>);
    let mut names: BTreeMap<&OsStr, Sides<'_>> = BTreeMap::new();
    for entry in left {
        names.entry(&entry.name).or_default().0 = Some(entry);
    }
    for entry in right {
        names.entry(&entry.name).or_default().1 = Some(entry);
    }
    names
        .into_iter()
        .map(|(name, (left, right))| ComparedEntry {
            name: name.to_os_string(),
            left: left.cloned(),
            right: right.cloned(),
            result: match (left, right) {
                (Some(left), Some(right)) => compare(left, right),
                (Some(_), None) => Comparison::OnlyLeft,
                _ => Comparison::OnlyRight,
            },
        })
        .collect()
}

fn compare(left: &FileEntry, right: &FileEntry) -> Comparison {
    match (left.kind, right.kind) {
        (EntryKind::File, EntryKind::File) if left.size != right.size => Comparison::DifferentSize,
        (EntryKind::File, EntryKind::File) => Comparison::SameSize {
            same_date: same_date(left.modified, right.modified),
        },
        (EntryKind::Directory, EntryKind::Directory)
        | (EntryKind::Symlink(_), EntryKind::Symlink(_))
        | (EntryKind::Other, EntryKind::Other) => Comparison::NotCompared,
        _ => Comparison::DifferentKind,
    }
}

fn same_date(left: Option<SystemTime>, right: Option<SystemTime>) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    let apart = left
        .duration_since(right)
        .unwrap_or_else(|error| error.duration());
    apart < Duration::from_secs(2)
}

/// Reads two regular files and tells whether every byte is the same.
/// `None` if cancelled. Links are not followed.
pub fn same_content(
    left: &Path,
    right: &Path,
    cancel: &CancelToken,
) -> Result<Option<bool>, FsError> {
    const BLOCK: usize = 256 * 1024;
    let (mut left_file, mut right_file) = (open(left)?, open(right)?);
    let (mut left_block, mut right_block) = (vec![0; BLOCK], vec![0; BLOCK]);
    loop {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let left_length = fill(&mut left_file, &mut left_block, left)?;
        let right_length = fill(&mut right_file, &mut right_block, right)?;
        if left_block[..left_length] != right_block[..right_length] {
            return Ok(Some(false));
        }
        if left_length < BLOCK {
            return Ok(Some(true));
        }
    }
}

/// Refuses what is not a regular file any more, instead of waiting for a
/// pipe that nobody writes to.
fn open(path: &Path) -> Result<File, FsError> {
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)
        .map_err(|error| FsError::from_io(path, error))?;
    let metadata = file
        .metadata()
        .map_err(|error| FsError::from_io(path, error))?;
    if !metadata.is_file() {
        return Err(FsError::Unsupported {
            path: path.to_path_buf(),
            what: "comparing anything but files",
        });
    }
    Ok(file)
}

/// Reads until `block` is full or the file ends.
fn fill(file: &mut File, block: &mut [u8], path: &Path) -> Result<usize, FsError> {
    let mut length = 0;
    while length < block.len() {
        match file.read(&mut block[length..]) {
            Ok(0) => break,
            Ok(count) => length += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(FsError::from_io(path, error)),
        }
    }
    Ok(length)
}
