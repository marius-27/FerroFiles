//! Copying between this computer and a [`Backend`].
//!
//! The rules of local copies hold here too: links are copied as links,
//! everything is written under a hidden temporary name and gets its real
//! one only when complete, nothing is replaced, and what was written is
//! removed again after a failure. The server is not trusted: its names were
//! checked by [`RemotePath`], its sizes are limits, and its permissions are
//! reduced to harmless ones.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, Permissions};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::{Attributes, Backend, RemoteEntry, RemoteError, RemoteKind, RemotePath};
use crate::archive::clean_mode;
use crate::operations::{CancelToken, Progress};
use crate::operations::{
    Created, Item, Meter, Plan, Stop, Version, create_staging, create_temp_file, open_source, plan,
    publish, publish_folder,
};

/// A folder that never ends must not fill the memory.
const MAX_ENTRIES: usize = 1_000_000;

/// What happened to each item, by name.
#[derive(Debug, Default)]
pub struct RemoteReport {
    pub done: usize,
    pub failed: Vec<(String, RemoteError)>,
    pub cancelled: bool,
    /// Local paths that were created by a download.
    pub created: Vec<PathBuf>,
}

impl RemoteReport {
    /// One line, e.g. `Downloaded 2 of 3 items. “x”: already exists`.
    pub fn summary(&self, verb: &str, total: usize) -> String {
        let noun = if total == 1 { "item" } else { "items" };
        let mut text = format!("{verb} {} of {total} {noun}.", self.done);
        if self.cancelled {
            text.push_str(" Cancelled.");
        }
        if let Some((name, error)) = self.failed.first() {
            text.push_str(&format!(" “{name}”: {error}"));
            if self.failed.len() > 1 {
                text.push_str(&format!(" (and {} more errors)", self.failed.len() - 1));
            }
        }
        text
    }

    /// Notes a failure; `false` if there is no point in going on.
    fn fail(&mut self, name: String, error: RemoteError) -> bool {
        if error == RemoteError::Cancelled {
            self.cancelled = true;
            return false;
        }
        let lost = matches!(error, RemoteError::Disconnected(_));
        self.failed.push((name, error));
        !lost
    }
}

impl From<Stop> for RemoteError {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Cancelled => Self::Cancelled,
            Stop::Failed(error) => error.into(),
        }
    }
}

fn local(path: &Path, error: std::io::Error) -> RemoteError {
    crate::fs::FsError::from_io(path, error).into()
}

/// Everything below a remote entry, each with its path relative to it.
struct RemoteTree {
    root: RemoteEntry,
    items: Vec<(PathBuf, RemoteEntry)>,
    bytes: u64,
}

fn walk(
    backend: &mut dyn Backend,
    source: &RemotePath,
    meter: &mut Meter<'_>,
) -> Result<RemoteTree, RemoteError> {
    let root = backend.metadata(source)?;
    let mut tree = RemoteTree {
        root: root.clone(),
        items: Vec::new(),
        bytes: 0,
    };
    let mut pending = vec![(PathBuf::new(), root)];
    while let Some((relative, entry)) = pending.pop() {
        meter.check()?;
        match entry.kind {
            RemoteKind::Folder => {
                let (children, unusable) = backend.list(&entry.path)?;
                if unusable > 0 {
                    let text = format!("{} has names that cannot be used", entry.path);
                    return Err(RemoteError::Refused(text));
                }
                if tree.items.len() + pending.len() + children.len() > MAX_ENTRIES {
                    return Err(RemoteError::Unsupported("a folder with so many entries"));
                }
                for child in children {
                    let name = OsStr::from_bytes(child.path.name());
                    pending.push((relative.join(name), child));
                }
            }
            RemoteKind::File => tree.bytes = tree.bytes.saturating_add(entry.size),
            RemoteKind::Link => {}
            RemoteKind::Other => {
                return Err(RemoteError::Unsupported("transferring special files"));
            }
        }
        tree.items.push((relative, entry));
    }
    Ok(tree)
}

/// Copies each remote source into the local folder `destination`.
pub fn download(
    backend: &mut dyn Backend,
    sources: &[RemotePath],
    destination: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(Progress),
) -> RemoteReport {
    backend.set_cancel(cancel.clone());
    let mut meter = Meter::new(cancel, progress);
    let mut report = RemoteReport::default();
    let mut trees = Vec::new();
    for source in sources {
        let target = destination.join(OsStr::from_bytes(source.name()));
        meter.emit(&target, true);
        let tree = if source.name().is_empty() {
            Err(RemoteError::Unsupported("downloading the whole server"))
        } else if fs::symlink_metadata(&target).is_ok() {
            // Early; the last step is exclusive anyway.
            Err(RemoteError::AlreadyExists)
        } else {
            walk(backend, source, &mut meter)
        };
        match tree {
            Ok(tree) => trees.push((tree, target)),
            Err(error) => {
                if !report.fail(source.display_name().into_owned(), error) {
                    return report;
                }
            }
        }
    }
    let total: u64 = trees
        .iter()
        .fold(0, |sum, (tree, _)| sum.saturating_add(tree.bytes));
    if let Ok(disk) = rustix::fs::statvfs(destination)
        && total > disk.f_bavail.saturating_mul(disk.f_frsize)
    {
        let text = "There is not enough free space on this computer".to_owned();
        report.fail(destination.display().to_string(), RemoteError::Local(text));
        return report;
    }
    meter.set_total(Some(total));
    for (tree, target) in trees {
        let name = tree.root.path.display_name().into_owned();
        let result = download_tree(backend, &tree, &target, &mut meter);
        // Always report the state after each item, however fast it was.
        meter.emit(&target, true);
        match result {
            Ok(()) => {
                report.done += 1;
                report.created.push(target);
            }
            Err(error) => {
                if !report.fail(name, error) {
                    break;
                }
            }
        }
    }
    report
}

fn download_tree(
    backend: &mut dyn Backend,
    tree: &RemoteTree,
    target: &Path,
    meter: &mut Meter<'_>,
) -> Result<(), RemoteError> {
    let folder = target.parent().unwrap_or(target);
    match tree.root.kind {
        RemoteKind::Folder => {
            let staging = create_staging(folder)?;
            let mut created = Created::default();
            created.record(staging.clone(), true);
            let result = download_items(backend, tree, &staging, &mut created, meter)
                .and_then(|()| Ok(meter.check()?))
                .and_then(|()| Ok(publish_folder(&staging, target)?));
            if result.is_err() {
                created.undo();
            }
            result
        }
        RemoteKind::Link => {
            let link = backend.read_link(&tree.root.path)?;
            std::os::unix::fs::symlink(OsStr::from_bytes(&link), target)
                .map_err(|error| local(target, error))
        }
        _ => {
            let (temp_path, mut output) = create_temp_file(folder)?;
            let result = download_file(backend, &tree.root, &mut output, target, meter)
                .and_then(|()| output.sync_all().map_err(|error| local(target, error)))
                .and_then(|()| Ok(publish(&temp_path, target)?));
            if result.is_err() {
                let _ = fs::remove_file(&temp_path);
            }
            result
        }
    }
}

fn download_items(
    backend: &mut dyn Backend,
    tree: &RemoteTree,
    staging: &Path,
    created: &mut Created,
    meter: &mut Meter<'_>,
) -> Result<(), RemoteError> {
    // The first item is the folder itself, which is the staging folder.
    for (relative, entry) in tree.items.iter().skip(1) {
        meter.check()?;
        let target = staging.join(relative);
        match entry.kind {
            RemoteKind::Folder => {
                DirBuilder::new()
                    .mode(0o700)
                    .create(&target)
                    .map_err(|error| local(&target, error))?;
                created.record(target, true);
            }
            RemoteKind::Link => {
                let link = backend.read_link(&entry.path)?;
                std::os::unix::fs::symlink(OsStr::from_bytes(&link), &target)
                    .map_err(|error| local(&target, error))?;
                created.record(target, false);
            }
            _ => {
                let mut output =
                    File::create_new(&target).map_err(|error| local(&target, error))?;
                created.record(target.clone(), false);
                download_file(backend, entry, &mut output, &target, meter)?;
            }
        }
    }
    let opened = File::open(staging).map_err(|error| local(staging, error))?;
    rustix::fs::syncfs(&opened).map_err(|errno| local(staging, errno.into()))?;
    for (relative, entry) in tree.items.iter().skip(1).rev() {
        if entry.kind == RemoteKind::Folder {
            let target = staging.join(relative);
            let folder = File::open(&target).map_err(|error| local(&target, error))?;
            finish(&folder, entry, true).map_err(|error| local(&target, error))?;
        }
    }
    Ok(())
}

fn finish(file: &File, entry: &RemoteEntry, folder: bool) -> std::io::Result<()> {
    file.set_permissions(Permissions::from_mode(clean_mode(entry.mode, folder)))?;
    if let Some(modified) = entry.modified {
        // Best effort: some filesystems cannot store the time.
        let _ = file.set_modified(modified);
    }
    Ok(())
}

fn download_file(
    backend: &mut dyn Backend,
    entry: &RemoteEntry,
    output: &mut File,
    target: &Path,
    meter: &mut Meter<'_>,
) -> Result<(), RemoteError> {
    let changed = || RemoteError::Changed(entry.path.display_name().into_owned());
    let mut received = 0u64;
    backend.read(&entry.path, &mut |offset, data| {
        let length = data.len() as u64;
        received += length;
        // More than announced, and maybe more than fits.
        if received > entry.size || offset.saturating_add(length) > entry.size {
            return Err(changed());
        }
        output
            .write_all_at(data, offset)
            .map_err(|error| local(target, error))?;
        meter.add(length, target);
        Ok(meter.check()?)
    })?;
    let after = backend.metadata(&entry.path)?;
    if received != entry.size || after.size != entry.size || after.modified != entry.modified {
        return Err(changed());
    }
    finish(output, entry, false).map_err(|error| local(target, error))
}

/// Copies each local source into the remote folder `destination`.
pub fn upload(
    backend: &mut dyn Backend,
    sources: &[PathBuf],
    destination: &RemotePath,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(Progress),
) -> RemoteReport {
    backend.set_cancel(cancel.clone());
    let mut meter = Meter::new(cancel, progress);
    let mut report = RemoteReport::default();
    let mut plans = Vec::new();
    for source in sources {
        meter.emit(source, true);
        let name = source.file_name().unwrap_or_default();
        let planned = match destination.join(name.as_bytes()) {
            None => Err(RemoteError::Unsupported("uploading this folder")),
            Some(target) => match backend.metadata(&target) {
                Ok(_) => Err(RemoteError::AlreadyExists),
                Err(RemoteError::NotFound) => plan(source, PathBuf::new(), &meter)
                    .map(|plan| (plan, target))
                    .map_err(RemoteError::from),
                Err(error) => Err(error),
            },
        };
        match planned {
            Ok(planned) => plans.push(planned),
            Err(error) => {
                if !report.fail(name.to_string_lossy().into_owned(), error) {
                    return report;
                }
            }
        }
    }
    meter.set_total(Some(plans.iter().map(|(plan, _)| plan.bytes).sum()));
    for (plan, target) in plans {
        let result = upload_plan(backend, &plan, &target, destination, &mut meter);
        meter.emit(&plan.source, true);
        match result {
            Ok(()) => report.done += 1,
            Err(error) => {
                if !report.fail(target.display_name().into_owned(), error) {
                    break;
                }
            }
        }
    }
    report
}

fn upload_plan(
    backend: &mut dyn Backend,
    plan: &Plan,
    target: &RemotePath,
    destination: &RemotePath,
    meter: &mut Meter<'_>,
) -> Result<(), RemoteError> {
    // Random: the server may be used from several computers, and a failed
    // upload removes this name.
    let number = RandomState::new().build_hasher().finish();
    let staging = format!(".ferrofiles-{number:016x}.part");
    let staging = destination
        .join(staging.as_bytes())
        .ok_or(RemoteError::Unsupported("uploading here"))?;

    let mut created = Vec::new();
    let result = upload_items(backend, plan, &staging, &mut created, meter)
        .and_then(|()| Ok(meter.check()?))
        .and_then(|()| backend.rename(&staging, target));
    let Err(error) = result else { return Ok(()) };
    // Clean up even if the user cancelled.
    backend.set_cancel(CancelToken::new());
    let mut left = false;
    for (path, folder) in created.iter().rev() {
        let removed = if *folder {
            backend.remove_folder(path)
        } else {
            backend.remove_file(path)
        };
        left |= !matches!(removed, Ok(()) | Err(RemoteError::NotFound));
    }
    match error {
        RemoteError::Disconnected(text) if left => Err(RemoteError::Disconnected(format!(
            "{text}. An incomplete “{}” may be left there",
            staging.display_name()
        ))),
        error => Err(error),
    }
}

fn upload_items(
    backend: &mut dyn Backend,
    plan: &Plan,
    staging: &RemotePath,
    created: &mut Vec<(RemotePath, bool)>,
    meter: &mut Meter<'_>,
) -> Result<(), RemoteError> {
    let remote = |relative: &Path| {
        relative
            .iter()
            .try_fold(staging.clone(), |path, name| path.join(name.as_bytes()))
            .ok_or(RemoteError::Unsupported("this name"))
    };
    for item in &plan.items {
        meter.check()?;
        match item {
            Item::Folder { relative, .. } => {
                let path = remote(relative)?;
                backend.create_folder(&path)?;
                created.push((path, true));
            }
            Item::Link { relative, target } => {
                let path = remote(relative)?;
                backend.create_link(&path, target.as_os_str().as_bytes())?;
                created.push((path, false));
            }
            Item::File { relative, version } => {
                let path = remote(relative)?;
                let source = if relative.as_os_str().is_empty() {
                    plan.source.clone()
                } else {
                    plan.source.join(relative)
                };
                // Before it exists: it may be created and then fail.
                created.push((path.clone(), false));
                upload_file(backend, &source, *version, &path, meter)?;
            }
        }
    }
    for item in plan.items.iter().rev() {
        if let Item::Folder { relative, mode } = item {
            let attributes = Attributes {
                mode: *mode,
                modified: None,
            };
            backend.set_attributes(&remote(relative)?, attributes)?;
        }
    }
    Ok(())
}

fn upload_file(
    backend: &mut dyn Backend,
    source: &Path,
    version: Version,
    target: &RemotePath,
    meter: &mut Meter<'_>,
) -> Result<(), RemoteError> {
    let mut input = open_source(source)?;
    let changed = || {
        let name = source.file_name().unwrap_or_default();
        RemoteError::Changed(name.to_string_lossy().into_owned())
    };
    let metadata = input.metadata().map_err(|error| local(source, error))?;
    if Version::of(&metadata) != version {
        return Err(changed());
    }
    let attributes = Attributes {
        mode: metadata.permissions().mode() & 0o777,
        modified: metadata.modified().ok(),
    };
    let mut sent = 0u64;
    let mut read = |buffer: &mut [u8]| {
        meter.check()?;
        let length = loop {
            match input.read(buffer) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                result => break result.map_err(|error| local(source, error))?,
            }
        };
        sent += length as u64;
        meter.add(length as u64, source);
        Ok(length)
    };
    backend.write_new(target, &mut read, attributes)?;
    let after = input.metadata().map_err(|error| local(source, error))?;
    if sent != version.size || Version::of(&after) != version {
        return Err(changed());
    }
    if backend.metadata(target)?.size != sent {
        return Err(RemoteError::Refused("the copy is incomplete".into()));
    }
    Ok(())
}
