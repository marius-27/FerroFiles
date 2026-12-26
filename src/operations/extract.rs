//! Extracting an archive into a new folder.
//!
//! Everything is written into a hidden, private folder next to the target,
//! which gets its final name only when complete. A failed or cancelled
//! extraction therefore leaves nothing, and nothing that exists is touched.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::io::Errno;

use super::job::{CancelToken, JobReport, Outcome, Progress};
use super::transfer::{CHUNK_SIZE, Created, Meter, Step, Stop, io_failure, record_stop};
use crate::archive::{
    Archive, ArchiveEntry, ArchiveKind, ArchiveProblem, Limits, clean_mode, list, open_archive,
    read_problem,
};
use crate::fs::{FsError, rename_noreplace};

/// Extracts `archive` as the new folder `target`, which must not exist.
pub fn extract_archive(
    archive: &Path,
    target: &Path,
    limits: Limits,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(Progress),
) -> JobReport {
    let mut report = JobReport::default();
    let mut meter = Meter::new(cancel, progress);
    meter.emit(archive, true);
    match extract(archive, target, limits, cancel, &mut meter) {
        Ok(()) => report.outcomes.push(Outcome::Done {
            path: target.to_path_buf(),
        }),
        Err(stop) => record_stop(&mut report, archive, stop),
    }
    report
}

fn extract(
    path: &Path,
    target: &Path,
    limits: Limits,
    cancel: &CancelToken,
    meter: &mut Meter<'_>,
) -> Step<()> {
    let mut archive = open_archive(path)?;
    // Checked again here: the file may have changed since it was shown.
    let contents = list(&mut archive, path, limits, cancel)?.ok_or(Stop::Cancelled)?;
    let folder = target.parent().ok_or_else(|| {
        Stop::Failed(FsError::Unsupported {
            path: target.to_path_buf(),
            what: "extracting to this location",
        })
    })?;
    if fs::symlink_metadata(target).is_ok() {
        // Early, friendly refusal; the last step is exclusive anyway.
        return Err(Stop::Failed(FsError::AlreadyExists {
            path: target.to_path_buf(),
        }));
    }
    if let Ok(disk) = rustix::fs::statvfs(folder) {
        let free = disk.f_bavail.saturating_mul(disk.f_frsize);
        if contents.size > free {
            let needed = contents.size;
            return Err(Stop::Failed(FsError::Archive {
                path: path.to_path_buf(),
                problem: ArchiveProblem::NoSpace { needed, free },
            }));
        }
    }

    meter.set_total(Some(contents.size));
    let staging = create_staging(folder)?;
    let mut created = Created::default();
    created.record(staging.clone(), true);
    let result = write_entries(
        &mut archive,
        path,
        &contents.entries,
        &staging,
        &mut created,
        meter,
    )
    .and_then(|()| meter.check())
    .and_then(|()| publish_folder(&staging, target));
    if result.is_err() {
        created.undo();
    }
    result
}

/// A new, empty folder in `folder` that only the user can enter.
pub(crate) fn create_staging(folder: &Path) -> Step<PathBuf> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    for _ in 0..16 {
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!(".ferrofiles-{}-{number}.extracting", std::process::id());
        let path = folder.join(name);
        match DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_failure(folder)(error)),
        }
    }
    Err(io_failure(folder)(io::Error::other(
        "could not create a temporary folder",
    )))
}

fn write_entries(
    archive: &mut Archive,
    path: &Path,
    entries: &[ArchiveEntry],
    staging: &Path,
    created: &mut Created,
    meter: &mut Meter<'_>,
) -> Step<()> {
    for entry in entries {
        meter.check()?;
        let target = staging.join(&entry.path);
        let folder = match entry.kind {
            ArchiveKind::Folder => Some(target.as_path()),
            _ => target.parent(),
        };
        if let Some(folder) = folder {
            create_folders(staging, folder, created)?;
        }
        match &entry.kind {
            ArchiveKind::Folder => {}
            ArchiveKind::File => write_file(archive, path, entry, &target, created, meter)?,
            ArchiveKind::Link(link) => {
                std::os::unix::fs::symlink(link, &target).map_err(io_failure(&target))?;
                created.record(target, false);
            }
        }
    }
    // Once for all files, which is much faster than after each.
    let folder = File::open(staging).map_err(io_failure(staging))?;
    rustix::fs::syncfs(&folder).map_err(|errno| io_failure(staging)(io::Error::from(errno)))?;
    // Their dates and permissions last: adding files changes the former.
    for entry in entries.iter().rev() {
        if entry.kind == ArchiveKind::Folder {
            let folder = staging.join(&entry.path);
            let opened = File::open(&folder).map_err(io_failure(&folder))?;
            let mode = Permissions::from_mode(clean_mode(entry.mode, true));
            opened.set_permissions(mode).map_err(io_failure(&folder))?;
            if let Some(modified) = entry.modified {
                let _ = opened.set_modified(modified);
            }
        }
    }
    Ok(())
}

/// Creates `folder` and its missing parents below `staging`. All of them
/// are real folders: the archive was checked not to go through links.
fn create_folders(staging: &Path, folder: &Path, created: &mut Created) -> Step<()> {
    let mut missing = Vec::new();
    let mut current = folder;
    while current != staging && fs::symlink_metadata(current).is_err() {
        missing.push(current.to_path_buf());
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent;
    }
    for path in missing.into_iter().rev() {
        DirBuilder::new()
            .mode(0o755)
            .create(&path)
            .map_err(io_failure(&path))?;
        created.record(path, true);
    }
    Ok(())
}

fn write_file(
    archive: &mut Archive,
    path: &Path,
    entry: &ArchiveEntry,
    target: &Path,
    created: &mut Created,
    meter: &mut Meter<'_>,
) -> Step<()> {
    let damaged = |detail: String| {
        Stop::Failed(FsError::Archive {
            path: path.to_path_buf(),
            problem: ArchiveProblem::Damaged(detail),
        })
    };
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)
        .map_err(io_failure(target))?;
    created.record(target.to_path_buf(), false);

    let mut input = archive
        .by_index(entry.index)
        .map_err(|error| damaged(error.to_string()))?;
    let mut buffer = vec![0; CHUNK_SIZE];
    let mut written = 0u64;
    loop {
        meter.check()?;
        // The checksum is verified when the end is reached.
        let read = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(Stop::Failed(read_problem(path, error))),
        };
        written += read as u64;
        if written > entry.size {
            return Err(damaged(format!(
                "“{}” is larger than it says",
                entry.path.display()
            )));
        }
        output
            .write_all(&buffer[..read])
            .map_err(io_failure(target))?;
        meter.add(read as u64, target);
    }
    if written != entry.size {
        return Err(damaged(format!("“{}” is incomplete", entry.path.display())));
    }
    let mode = Permissions::from_mode(clean_mode(entry.mode, false));
    output.set_permissions(mode).map_err(io_failure(target))?;
    if let Some(modified) = entry.modified {
        // Best effort: some filesystems cannot store the time.
        let _ = output.set_modified(modified);
    }
    Ok(())
}

/// Gives the finished folder its final name without replacing anything.
pub(crate) fn publish_folder(staging: &Path, target: &Path) -> Step<()> {
    // Like any new folder, instead of private.
    fs::set_permissions(staging, Permissions::from_mode(0o755)).map_err(io_failure(staging))?;
    match rename_noreplace(staging, target) {
        Ok(()) => Ok(()),
        Err(Errno::INVAL | Errno::NOSYS) => {
            // No RENAME_NOREPLACE here. Claim the name with a new, empty
            // folder: a plain rename replaces that, but nothing with
            // contents.
            fs::create_dir(target).map_err(io_failure(target))?;
            fs::rename(staging, target).map_err(|error| {
                let _ = fs::remove_dir(target);
                io_failure(target)(error)
            })
        }
        Err(errno) => Err(io_failure(target)(errno.into())),
    }
}
