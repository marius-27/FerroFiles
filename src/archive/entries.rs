//! Listing a ZIP archive and checking that it is safe to extract.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use gio::glib;
use rustix::fs::OFlags;
use zip::result::ZipError;
use zip::{CompressionMethod, ZipArchive};

use super::{ArchiveProblem, format};
use crate::fs::{FsError, validate_name};
use crate::operations::CancelToken;

/// What an archive may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub entries: usize,
    /// How many times larger than the archive its contents may be, once
    /// they exceed `always_allowed`.
    pub ratio: u64,
    pub always_allowed: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 200_000,
            ratio: 200,
            always_allowed: 1 << 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveKind {
    Folder,
    File,
    /// Checked to stay inside the extracted folder.
    Link(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Relative, made only of normal components.
    pub path: PathBuf,
    pub kind: ArchiveKind,
    /// As the archive says; extraction refuses to write more.
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Unix permissions, if the archive has them.
    pub mode: Option<u32>,
    /// Position in the archive.
    pub(crate) index: usize,
}

/// An archive whose every entry was found safe to extract.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveContents {
    pub entries: Vec<ArchiveEntry>,
    /// Size of all files once extracted.
    pub size: u64,
}

/// Links are short; anything longer than a path can be is not one.
const MAX_LINK: u64 = 4096;

/// Lists and checks the archive at `path`. `None` if cancelled.
pub fn read_archive(
    path: &Path,
    limits: Limits,
    cancel: &CancelToken,
) -> Result<Option<ArchiveContents>, FsError> {
    let mut archive = open_archive(path)?;
    list(&mut archive, path, limits, cancel)
}

fn problem(path: &Path, problem: ArchiveProblem) -> FsError {
    FsError::Archive {
        path: path.to_path_buf(),
        problem,
    }
}

pub(crate) type Archive = ZipArchive<BufReader<File>>;

pub(crate) fn open_archive(path: &Path) -> Result<Archive, FsError> {
    let from_io = |error| FsError::from_io(path, error);
    let mut file = OpenOptions::new()
        .read(true)
        // Does not wait if this turns out to be a pipe.
        .custom_flags(OFlags::NONBLOCK.bits() as i32)
        .open(path)
        .map_err(from_io)?;
    if !file.metadata().map_err(from_io)?.is_file() {
        return Err(problem(path, ArchiveProblem::NotAnArchive));
    }
    let mut head = Vec::new();
    (&mut file)
        .take(format::HEAD as u64)
        .read_to_end(&mut head)
        .map_err(from_io)?;
    format::check(&head).map_err(|found| problem(path, found))?;
    file.seek(SeekFrom::Start(0)).map_err(from_io)?;
    ZipArchive::new(BufReader::new(file)).map_err(|error| zip_problem(path, error))
}

fn zip_problem(path: &Path, error: ZipError) -> FsError {
    match error {
        ZipError::Io(error) => read_problem(path, error),
        ZipError::CompressionMethodNotSupported(method) => {
            problem(path, ArchiveProblem::Method(method.to_string()))
        }
        ZipError::InvalidPassword => problem(path, ArchiveProblem::Encrypted),
        error => problem(path, ArchiveProblem::Damaged(error.to_string())),
    }
}

/// A failure while reading from an archive: bad data, unless the disk
/// itself reported an error.
pub(crate) fn read_problem(path: &Path, error: io::Error) -> FsError {
    if error.raw_os_error().is_some() {
        FsError::from_io(path, error)
    } else {
        problem(path, ArchiveProblem::Damaged(error.to_string()))
    }
}

pub(crate) fn list(
    archive: &mut Archive,
    path: &Path,
    limits: Limits,
    cancel: &CancelToken,
) -> Result<Option<ArchiveContents>, FsError> {
    let fail = |found| problem(path, found);
    if archive.len() > limits.entries {
        return Err(fail(ArchiveProblem::TooManyEntries {
            limit: limits.entries,
        }));
    }
    if archive.has_duplicate_names() {
        return Err(fail(ArchiveProblem::Damaged(
            "several entries have the same name".into(),
        )));
    }

    let mut contents = ArchiveContents::default();
    for index in 0..archive.len() {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let zip_failure = |error| zip_problem(path, error);
        let (mut entry, link) = {
            let data = archive.by_index_data(index).map_err(zip_failure)?;
            // Many programs write UTF-8 without saying so.
            let name = match std::str::from_utf8(data.name_raw()) {
                Ok(name) => name.to_owned(),
                Err(_) => data.name().map_err(zip_failure)?.into_owned(),
            };
            if data.encrypted() {
                return Err(fail(ArchiveProblem::Encrypted));
            }
            let method = data.compression();
            if !matches!(
                method,
                CompressionMethod::Stored | CompressionMethod::Deflated
            ) {
                return Err(fail(ArchiveProblem::Method(method.to_string())));
            }
            let mode = data.unix_mode();
            let refuse = |reason| {
                fail(ArchiveProblem::Unsafe {
                    entry: name.clone(),
                    reason,
                })
            };
            check_type(mode).map_err(refuse)?;
            let entry = ArchiveEntry {
                path: safe_path(&name).map_err(refuse)?,
                kind: if data.is_dir() {
                    ArchiveKind::Folder
                } else {
                    ArchiveKind::File
                },
                size: data.size(),
                modified: data.last_modified().and_then(system_time),
                mode,
                index,
            };
            (entry, data.is_symlink())
        };
        // "./" stands for the archive itself.
        if entry.path.as_os_str().is_empty() {
            continue;
        }
        if link {
            let target = read_link(archive, index, path)?;
            check_link(&entry.path, &target).map_err(|reason| {
                fail(ArchiveProblem::Unsafe {
                    entry: entry.path.to_string_lossy().into_owned(),
                    reason,
                })
            })?;
            entry.kind = ArchiveKind::Link(target);
        }
        match entry.kind {
            ArchiveKind::File => contents.size = contents.size.saturating_add(entry.size),
            _ => entry.size = 0,
        }
        contents.entries.push(entry);
    }

    check_tree(&contents.entries).map_err(fail)?;
    let packed = std::fs::metadata(path)
        .map_err(|error| FsError::from_io(path, error))?
        .len();
    if contents.size > limits.always_allowed && contents.size > packed.saturating_mul(limits.ratio)
    {
        return Err(fail(ArchiveProblem::Bomb {
            size: contents.size,
        }));
    }
    Ok(Some(contents))
}

/// Device nodes, pipes and sockets are not extracted.
fn check_type(mode: Option<u32>) -> Result<(), &'static str> {
    match mode.unwrap_or(0) & 0o170_000 {
        // Nothing said, a folder, a file or a link.
        0 | 0o040_000 | 0o100_000 | 0o120_000 => Ok(()),
        _ => Err("is a special file"),
    }
}

/// The entry name as a relative path without "..", or why it is refused.
/// Backslashes are ordinary characters on Linux and stay in the name.
fn safe_path(name: &str) -> Result<PathBuf, &'static str> {
    if name.is_empty() {
        return Err("has no name");
    }
    if name.starts_with('/') {
        return Err("has an absolute path");
    }
    let mut path = PathBuf::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err("leads outside the folder"),
            _ if validate_name(part.as_ref()).is_err() => return Err("has an invalid name"),
            _ => path.push(part),
        }
    }
    Ok(path)
}

/// Accepts links that stay inside the extracted folder. ".." may only come
/// first: after a folder name it could go up from wherever another link
/// leads, which the text of this link does not show.
fn check_link(link: &Path, target: &Path) -> Result<(), &'static str> {
    const OUTSIDE: &str = "is a link that leads outside the folder";
    let bytes = target.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.contains(&0) {
        return Err("is an invalid link");
    }
    let mut depth = link.components().count() - 1;
    let mut inside = false;
    for component in target.components() {
        match component {
            Component::Normal(_) => inside = true,
            Component::CurDir => {}
            Component::ParentDir if !inside && depth > 0 => depth -= 1,
            _ => return Err(OUTSIDE),
        }
    }
    Ok(())
}

fn read_link(archive: &mut Archive, index: usize, path: &Path) -> Result<PathBuf, FsError> {
    let file = archive
        .by_index(index)
        .map_err(|error| zip_problem(path, error))?;
    let mut target = Vec::new();
    file.take(MAX_LINK + 1)
        .read_to_end(&mut target)
        .map_err(|error| read_problem(path, error))?;
    if target.len() as u64 > MAX_LINK {
        let detail = "a link is too long".to_owned();
        return Err(problem(path, ArchiveProblem::Damaged(detail)));
    }
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&target)))
}

/// No path may be used twice, except a folder listed again, and nothing may
/// be placed below a file or through a link.
fn check_tree(entries: &[ArchiveEntry]) -> Result<(), ArchiveProblem> {
    let refuse = |path: &Path, reason| ArchiveProblem::Unsafe {
        entry: path.to_string_lossy().into_owned(),
        reason,
    };
    // Path → whether it is a folder.
    let mut seen: HashMap<&Path, bool> = HashMap::new();
    for entry in entries {
        let folder = entry.kind == ArchiveKind::Folder;
        if let Some(earlier) = seen.insert(&entry.path, folder)
            && !(earlier && folder)
        {
            return Err(refuse(&entry.path, "is in the archive twice"));
        }
    }
    for entry in entries {
        let mut parent = entry.path.parent();
        while let Some(path) = parent.filter(|path| !path.as_os_str().is_empty()) {
            if seen.get(path) == Some(&false) {
                return Err(refuse(
                    &entry.path,
                    "is inside something that is not a folder",
                ));
            }
            parent = path.parent();
        }
    }
    Ok(())
}

/// Permissions to give an extracted entry: no setuid and the like, not
/// writable by others, and always usable by its owner.
pub(crate) fn clean_mode(mode: Option<u32>, folder: bool) -> u32 {
    let (default, owner) = if folder {
        (0o755, 0o700)
    } else {
        (0o644, 0o600)
    };
    match mode.map(|mode| mode & 0o777) {
        Some(mode) if mode != 0 => (mode & 0o755) | owner,
        _ => default,
    }
}

/// ZIP dates are local time without a time zone, in steps of two seconds.
fn system_time(date: zip::DateTime) -> Option<SystemTime> {
    let local = glib::DateTime::from_local(
        date.year().into(),
        date.month().into(),
        date.day().into(),
        date.hour().into(),
        date.minute().into(),
        date.second().into(),
    )
    .ok()?;
    let seconds = u64::try_from(local.to_unix()).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_names_are_refused() {
        for name in ["", "/etc/passwd", "../x", "a/../../x", "a/..", "a\0b"] {
            assert!(safe_path(name).is_err(), "{name:?}");
        }
        assert!(safe_path(&"x".repeat(256)).is_err());
        for (name, path) in [
            ("a/b.txt", "a/b.txt"),
            ("./a//b/", "a/b"),
            ("...", "..."),
            ("..\\x", "..\\x"),
            ("C:/x", "C:/x"),
        ] {
            assert_eq!(safe_path(name), Ok(PathBuf::from(path)));
        }
    }

    #[test]
    fn links_must_stay_inside() {
        let check = |link: &str, target: &str| check_link(link.as_ref(), target.as_ref()).is_ok();
        assert!(check("link", "file"));
        assert!(check("a/b/link", "../../file"));
        assert!(check("a/link", "./b/c"));
        for (link, target) in [
            ("link", "/etc/passwd"),
            ("link", "../file"),
            ("a/link", "../../file"),
            // Harmless as text, but "b" may be a link that leads up.
            ("a/link", "b/../c"),
            ("link", ""),
        ] {
            assert!(!check(link, target), "{link} → {target}");
        }
    }

    #[test]
    fn modes_are_cleaned() {
        assert_eq!(clean_mode(Some(0o104_777), false), 0o755);
        assert_eq!(clean_mode(Some(0o100_444), false), 0o644);
        assert_eq!(clean_mode(Some(0o040_555), true), 0o755);
        assert_eq!(clean_mode(None, false), 0o644);
        assert_eq!(clean_mode(Some(0), true), 0o755);
    }
}
