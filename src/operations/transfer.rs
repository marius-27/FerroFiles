//! Copying (and later moving) entries between folders.
//!
//! Folders are copied recursively; symbolic links are copied as links and
//! never followed; special files are refused.
//!
//! Safety rules:
//! - every file is written to a hidden temporary file in the destination
//!   folder and published under its final name only when complete, with an
//!   atomic no-replace step, so nothing is ever overwritten and a partial
//!   copy never appears under the real name;
//! - on failure or cancellation only data created by this operation is
//!   removed; the source is never touched by a copy.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rustix::io::Errno;

use super::job::{CancelToken, JobReport, Outcome, Progress};
use crate::fs::{FsError, rename_noreplace};

const CHUNK_SIZE: usize = 1024 * 1024;
/// Progress is reported at most this often, so the UI is not flooded.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

/// Why a transfer step stopped early.
#[derive(Debug)]
pub(crate) enum Stop {
    Cancelled,
    Failed(FsError),
}

impl From<FsError> for Stop {
    fn from(error: FsError) -> Self {
        Self::Failed(error)
    }
}

pub(crate) type Step<T> = Result<T, Stop>;

fn io_failure(path: &Path) -> impl FnOnce(io::Error) -> Stop + '_ {
    move |error| Stop::Failed(FsError::from_io(path, error))
}

/// Counts transferred bytes, checks cancellation and throttles progress.
pub(crate) struct Meter<'a> {
    cancel: &'a CancelToken,
    report: &'a mut dyn FnMut(Progress),
    done: u64,
    total: Option<u64>,
    last_report: Option<Instant>,
}

impl<'a> Meter<'a> {
    pub(crate) fn new(cancel: &'a CancelToken, report: &'a mut dyn FnMut(Progress)) -> Self {
        Self {
            cancel,
            report,
            done: 0,
            total: None,
            last_report: None,
        }
    }

    pub(crate) fn set_total(&mut self, total: Option<u64>) {
        self.total = total;
    }

    pub(crate) fn check(&self) -> Step<()> {
        if self.cancel.is_cancelled() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(crate) fn add(&mut self, bytes: u64, current: &Path) {
        self.done = self.done.saturating_add(bytes);
        self.emit(current, false);
    }

    pub(crate) fn emit(&mut self, current: &Path, force: bool) {
        let now = Instant::now();
        let due = self
            .last_report
            .is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL);
        if force || due {
            self.last_report = Some(now);
            (self.report)(Progress {
                done: self.done,
                total: self.total,
                current: Some(current.to_path_buf()),
            });
        }
    }
}

/// Copies the regular file `source` to `target`, which must not exist.
pub(crate) fn copy_file(source: &Path, target: &Path, meter: &mut Meter<'_>) -> Step<()> {
    let mut input = File::open(source).map_err(io_failure(source))?;
    let metadata = input.metadata().map_err(io_failure(source))?;
    let folder = target.parent().ok_or_else(|| {
        Stop::Failed(FsError::Unsupported {
            path: target.to_path_buf(),
            what: "copying to this location",
        })
    })?;

    let (temp_path, mut output) = create_temp_file(folder)?;
    let result = write_and_publish(
        source,
        &mut input,
        &metadata,
        &temp_path,
        &mut output,
        target,
        meter,
    );
    if result.is_err() {
        // The temporary file belongs to this operation; the target was
        // never created, so nothing else is removed.
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn write_and_publish(
    source: &Path,
    input: &mut File,
    metadata: &fs::Metadata,
    temp_path: &Path,
    output: &mut File,
    target: &Path,
    meter: &mut Meter<'_>,
) -> Step<()> {
    let mut buffer = vec![0; CHUNK_SIZE];
    loop {
        meter.check()?;
        let read = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(io_failure(source)(error)),
        };
        output
            .write_all(&buffer[..read])
            .map_err(io_failure(temp_path))?;
        meter.add(read as u64, source);
    }

    // Plain permission bits only: setuid/setgid/sticky are not copied.
    let mode = metadata.permissions().mode() & 0o777;
    output
        .set_permissions(Permissions::from_mode(mode))
        .map_err(io_failure(temp_path))?;
    if let Ok(modified) = metadata.modified() {
        // Best effort: some filesystems cannot store the time.
        let _ = output.set_modified(modified);
    }
    output.sync_all().map_err(io_failure(temp_path))?;
    publish(temp_path, target)
}

/// Gives the finished temporary file its final name without replacing
/// anything that exists there.
fn publish(temp_path: &Path, target: &Path) -> Step<()> {
    match rename_noreplace(temp_path, target) {
        Ok(()) => Ok(()),
        Err(Errno::EXIST) => Err(Stop::Failed(FsError::AlreadyExists {
            path: target.to_path_buf(),
        })),
        Err(Errno::INVAL | Errno::NOSYS) => {
            // No RENAME_NOREPLACE here. link() also refuses an existing
            // name atomically; the temporary name is removed afterwards.
            match fs::hard_link(temp_path, target) {
                Ok(()) => {
                    let _ = fs::remove_file(temp_path);
                    Ok(())
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    Err(Stop::Failed(FsError::AlreadyExists {
                        path: target.to_path_buf(),
                    }))
                }
                Err(_) => Err(Stop::Failed(FsError::Unsupported {
                    path: target.to_path_buf(),
                    what: "copying without overwriting",
                })),
            }
        }
        Err(errno) => Err(Stop::Failed(FsError::from_io(target, errno.into()))),
    }
}

/// Creates a new, empty, hidden temporary file in `folder` (exclusively).
fn create_temp_file(folder: &Path) -> Step<(PathBuf, File)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    for _ in 0..16 {
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!(".ferrofiles-{}-{number}.part", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_failure(folder)(error)),
        }
    }
    Err(Stop::Failed(FsError::Io {
        path: folder.to_path_buf(),
        source: io::Error::other("could not create a temporary file"),
    }))
}

/// One thing to create at the destination, relative to the copied root
/// (an empty `relative` path is the root itself).
#[derive(Debug)]
enum Item {
    Folder { relative: PathBuf, mode: u32 },
    File { relative: PathBuf },
    Link { relative: PathBuf, target: PathBuf },
}

/// Everything a source contains, measured before anything is written.
#[derive(Debug)]
struct Plan {
    source: PathBuf,
    target: PathBuf,
    items: Vec<Item>,
    bytes: u64,
}

/// `base` joined with `relative`, where an empty `relative` means `base`.
fn join(base: &Path, relative: &Path) -> PathBuf {
    if relative.as_os_str().is_empty() {
        base.to_path_buf()
    } else {
        base.join(relative)
    }
}

/// Where `source` would go inside `destination`, refusing copies into the
/// same folder or into the source itself. Paths are canonicalized so that
/// symbolic links and `..` aliases are recognised.
fn check_destination(source: &Path, destination: &Path) -> Step<PathBuf> {
    let (Some(parent), Some(name)) = (source.parent(), source.file_name()) else {
        return Err(Stop::Failed(FsError::Unsupported {
            path: source.to_path_buf(),
            what: "copying this folder",
        }));
    };
    let source_parent = fs::canonicalize(parent).map_err(io_failure(parent))?;
    let destination_real = fs::canonicalize(destination).map_err(io_failure(destination))?;
    if destination_real == source_parent {
        return Err(Stop::Failed(FsError::SameLocation {
            path: source.to_path_buf(),
        }));
    }
    // The source itself is not resolved: a link is copied as a link, so only
    // a real folder can contain the destination.
    let source_real = source_parent.join(name);
    let is_folder = fs::symlink_metadata(source)
        .map_err(io_failure(source))?
        .is_dir();
    if is_folder && destination_real.starts_with(&source_real) {
        return Err(Stop::Failed(FsError::DestinationInsideSource {
            folder: source.to_path_buf(),
            destination: destination.to_path_buf(),
        }));
    }

    let target = destination.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        // Early, friendly refusal; creation below is exclusive anyway.
        return Err(Stop::Failed(FsError::AlreadyExists { path: target }));
    }
    Ok(target)
}

/// Walks `source` without following symbolic links. Unreadable folders and
/// special files make the whole source fail before anything is written.
fn plan(source: &Path, target: PathBuf, meter: &Meter<'_>) -> Step<Plan> {
    let mut plan = Plan {
        source: source.to_path_buf(),
        target,
        items: Vec::new(),
        bytes: 0,
    };
    // Depth-first walk with an explicit stack (no recursion limit).
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        meter.check()?;
        let path = join(source, &relative);
        let metadata = fs::symlink_metadata(&path).map_err(io_failure(&path))?;
        let kind = metadata.file_type();

        if kind.is_symlink() {
            let target = fs::read_link(&path).map_err(io_failure(&path))?;
            plan.items.push(Item::Link { relative, target });
        } else if kind.is_file() {
            plan.bytes = plan.bytes.saturating_add(metadata.len());
            plan.items.push(Item::File { relative });
        } else if kind.is_dir() {
            let mut children = Vec::new();
            for child in fs::read_dir(&path).map_err(io_failure(&path))? {
                let child = child.map_err(io_failure(&path))?;
                children.push(relative.join(child.file_name()));
            }
            // Reverse so the stack pops children in directory order.
            children.sort();
            pending.extend(children.into_iter().rev());
            plan.items.push(Item::Folder {
                relative,
                mode: metadata.permissions().mode() & 0o777,
            });
        } else {
            return Err(Stop::Failed(FsError::Unsupported {
                path,
                what: "copying special files (sockets, pipes, devices)",
            }));
        }
    }
    Ok(plan)
}

/// What this operation created, so a failed copy can be undone without
/// touching anything else.
#[derive(Default)]
struct Created {
    paths: Vec<(PathBuf, bool)>,
}

impl Created {
    fn record(&mut self, path: PathBuf, is_folder: bool) {
        self.paths.push((path, is_folder));
    }

    /// Removes created entries in reverse order. `remove_dir` only removes
    /// empty folders, so data that appeared from elsewhere is never deleted.
    fn undo(self) {
        for (path, is_folder) in self.paths.into_iter().rev() {
            let _ = if is_folder {
                fs::remove_dir(&path)
            } else {
                fs::remove_file(&path)
            };
        }
    }
}

/// Creates everything in `plan` at its target. On failure or cancel the
/// partial copy is removed and the error returned.
fn copy_plan(plan: &Plan, meter: &mut Meter<'_>) -> Step<()> {
    let mut created = Created::default();
    match copy_items(plan, meter, &mut created) {
        Ok(()) => Ok(()),
        Err(stop) => {
            created.undo();
            Err(stop)
        }
    }
}

fn copy_items(plan: &Plan, meter: &mut Meter<'_>, created: &mut Created) -> Step<()> {
    for item in &plan.items {
        meter.check()?;
        match item {
            Item::Folder { relative, .. } => {
                let target = join(&plan.target, relative);
                fs::create_dir(&target).map_err(io_failure(&target))?;
                created.record(target, true);
            }
            Item::File { relative } => {
                let source = join(&plan.source, relative);
                let target = join(&plan.target, relative);
                copy_file(&source, &target, meter)?;
                created.record(target, false);
            }
            Item::Link {
                relative,
                target: link,
            } => {
                let target = join(&plan.target, relative);
                // symlink() fails if anything exists there: never replaces.
                std::os::unix::fs::symlink(link, &target).map_err(io_failure(&target))?;
                created.record(target, false);
            }
        }
    }
    // Folder permissions last (deepest first): a read-only folder must stay
    // writable until its contents have been copied.
    for item in plan.items.iter().rev() {
        if let Item::Folder { relative, mode } = item {
            let target = join(&plan.target, relative);
            fs::set_permissions(&target, Permissions::from_mode(*mode))
                .map_err(io_failure(&target))?;
        }
    }
    Ok(())
}

/// Copies each source (file, folder tree or link) into `destination`.
/// Every source gets its own outcome; after a cancel the rest are marked
/// cancelled. Sources are measured first so progress has a byte total.
pub fn copy_entries(
    sources: &[PathBuf],
    destination: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(Progress),
) -> JobReport {
    let mut meter = Meter::new(cancel, progress);
    let mut report = JobReport::default();

    // Phase 1: check and measure (total still unknown).
    let mut plans = Vec::new();
    for source in sources {
        meter.emit(source, true);
        let planned =
            check_destination(source, destination).and_then(|target| plan(source, target, &meter));
        match planned {
            Ok(plan) => plans.push(plan),
            Err(stop) => record_stop(&mut report, source, stop),
        }
        if report.cancelled {
            break;
        }
    }

    // Phase 2: copy with a byte total.
    meter.set_total(Some(plans.iter().map(|plan| plan.bytes).sum()));
    for plan in &plans {
        if report.cancelled {
            report.outcomes.push(Outcome::Cancelled {
                path: plan.source.clone(),
            });
            continue;
        }
        match copy_plan(plan, &mut meter) {
            Ok(()) => report.outcomes.push(Outcome::Done {
                path: plan.target.clone(),
            }),
            Err(stop) => record_stop(&mut report, &plan.source, stop),
        }
    }

    // Sources never reached because of an early cancel.
    let reported = report.outcomes.len();
    if report.cancelled && reported < sources.len() {
        let handled: Vec<&Path> = plans.iter().map(|plan| plan.source.as_path()).collect();
        for source in sources {
            let already = handled.contains(&source.as_path())
                || report
                    .outcomes
                    .iter()
                    .any(|outcome| outcome_path(outcome) == source);
            if !already {
                report.outcomes.push(Outcome::Cancelled {
                    path: source.clone(),
                });
            }
        }
    }
    report
}

fn record_stop(report: &mut JobReport, source: &Path, stop: Stop) {
    report.outcomes.push(match stop {
        Stop::Cancelled => {
            report.cancelled = true;
            Outcome::Cancelled {
                path: source.to_path_buf(),
            }
        }
        Stop::Failed(error) => Outcome::Failed {
            path: source.to_path_buf(),
            error,
        },
    });
}

fn outcome_path(outcome: &Outcome) -> &Path {
    match outcome {
        Outcome::Done { path } | Outcome::Failed { path, .. } | Outcome::Cancelled { path } => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn copy(source: &Path, target: &Path) -> Step<()> {
        let cancel = CancelToken::new();
        let mut progress = |_| {};
        copy_file(source, target, &mut Meter::new(&cancel, &mut progress))
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".part"))
            .collect()
    }

    #[test]
    fn copies_content_and_permissions() {
        let tmp = TempDir::new().unwrap();
        let source = tmp.path().join("a.sh");
        fs::write(&source, vec![7u8; CHUNK_SIZE * 2 + 5]).unwrap();
        fs::set_permissions(&source, Permissions::from_mode(0o750)).unwrap();
        let target = tmp.path().join("b.sh");

        copy(&source, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), fs::read(&source).unwrap());
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o750
        );
        assert!(leftovers(tmp.path()).is_empty());
    }

    #[test]
    fn refuses_existing_target_and_cleans_up() {
        let tmp = TempDir::new().unwrap();
        let source = tmp.path().join("new");
        let target = tmp.path().join("old");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();

        let result = copy(&source, &target);
        assert!(matches!(
            result,
            Err(Stop::Failed(FsError::AlreadyExists { .. }))
        ));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert!(leftovers(tmp.path()).is_empty());
    }

    #[test]
    fn cancelled_copy_leaves_nothing_behind() {
        let tmp = TempDir::new().unwrap();
        let source = tmp.path().join("big");
        fs::write(&source, vec![1u8; CHUNK_SIZE * 3]).unwrap();
        let target = tmp.path().join("copy");

        let cancel = CancelToken::new();
        let stopper = cancel.clone();
        // Cancel as soon as the first chunk has been reported.
        let mut progress = move |_: Progress| stopper.cancel();
        let mut meter = Meter::new(&cancel, &mut progress);
        let result = copy_file(&source, &target, &mut meter);

        assert!(matches!(result, Err(Stop::Cancelled)));
        assert!(!target.exists());
        assert!(leftovers(tmp.path()).is_empty());
        assert!(source.exists());
    }
}
