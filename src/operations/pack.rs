//! Creating a ZIP archive from files, folders and links.
//!
//! Like a copy: links are stored as links, special files are refused, and
//! the archive gets its name only when complete, never replacing anything.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gio::glib;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZIP64_BYTES_THR, ZipWriter};

use super::job::{CancelToken, JobReport, Outcome, Progress};
use super::transfer::{
    CHUNK_SIZE, Item, Meter, Plan, Step, Stop, Version, create_temp_file, io_failure, join,
    open_source, plan, publish, record_stop,
};
use crate::archive::ArchiveProblem;
use crate::fs::FsError;

/// Creates the archive `target` from `sources`, each stored under its own
/// name. One outcome: an archive is complete or does not exist.
pub fn create_archive(
    sources: &[PathBuf],
    target: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(Progress),
) -> JobReport {
    let mut report = JobReport::default();
    let mut meter = Meter::new(cancel, progress);
    match create(sources, target, &mut meter) {
        Ok(()) => report.outcomes.push(Outcome::Done {
            path: target.to_path_buf(),
        }),
        Err(stop) => record_stop(&mut report, target, stop),
    }
    report
}

fn create(sources: &[PathBuf], target: &Path, meter: &mut Meter<'_>) -> Step<()> {
    let folder = target.parent().ok_or_else(|| {
        Stop::Failed(FsError::Unsupported {
            path: target.to_path_buf(),
            what: "creating an archive in this location",
        })
    })?;
    if fs::symlink_metadata(target).is_ok() {
        // Early, friendly refusal; publishing is exclusive anyway.
        return Err(Stop::Failed(FsError::AlreadyExists {
            path: target.to_path_buf(),
        }));
    }
    // Everything is measured and named before the archive is started, so it
    // cannot contain itself.
    let mut plans = Vec::new();
    for source in sources {
        meter.emit(source, true);
        let name = source.file_name().ok_or_else(|| {
            Stop::Failed(FsError::Unsupported {
                path: source.clone(),
                what: "archiving this folder",
            })
        })?;
        plans.push(plan(source, PathBuf::from(name), meter)?);
    }
    meter.set_total(Some(plans.iter().map(|plan| plan.bytes).sum()));

    let (temp_path, output) = create_temp_file(folder)?;
    let result = write(&plans, &temp_path, output, meter)
        .and_then(|()| meter.check())
        .and_then(|()| publish(&temp_path, target));
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn write(plans: &[Plan], temp_path: &Path, output: File, meter: &mut Meter<'_>) -> Step<()> {
    let zip_failure = |error| match error {
        ZipError::Io(error) => io_failure(temp_path)(error),
        error => io_failure(temp_path)(io::Error::other(error)),
    };
    let mut zip = ZipWriter::new(BufWriter::with_capacity(CHUNK_SIZE, output));
    for plan in plans {
        for item in &plan.items {
            meter.check()?;
            // `target` is the source's own name, the root in the archive.
            let (Item::Folder { relative, .. }
            | Item::File { relative, .. }
            | Item::Link { relative, .. }) = item;
            let source = join(&plan.source, relative);
            let name = join(&plan.target, relative);
            let name = utf8(&name)?;
            let modified = fs::symlink_metadata(&source).and_then(|found| found.modified());
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .last_modified_time(modified.ok().and_then(zip_date).unwrap_or_default());
            match item {
                Item::Folder { mode, .. } => zip
                    .add_directory(name, options.unix_permissions(*mode))
                    .map_err(zip_failure)?,
                Item::Link { target, .. } => zip
                    .add_symlink(name, utf8(target)?, options)
                    .map_err(zip_failure)?,
                Item::File { version, .. } => {
                    let mut input = open_source(&source)?;
                    let metadata = input.metadata().map_err(io_failure(&source))?;
                    let changed = || {
                        Stop::Failed(FsError::Archive {
                            path: temp_path.to_path_buf(),
                            problem: ArchiveProblem::Changed(source.clone()),
                        })
                    };
                    if Version::of(&metadata) != *version {
                        return Err(changed());
                    }
                    let options = options
                        .unix_permissions(metadata.permissions().mode() & 0o777)
                        // Compression can make a file slightly larger.
                        .large_file(version.size >= ZIP64_BYTES_THR / 2);
                    zip.start_file(name, options).map_err(zip_failure)?;
                    let read = add_content(&mut input, &source, &mut zip, temp_path, meter)?;
                    let after = input.metadata().map_err(io_failure(&source))?;
                    if read != version.size || Version::of(&after) != *version {
                        return Err(changed());
                    }
                }
            }
        }
    }
    let output = zip.finish().map_err(zip_failure)?;
    let output = output
        .into_inner()
        .map_err(|error| io_failure(temp_path)(error.into_error()))?;
    // Like any new file, instead of private.
    output
        .set_permissions(fs::Permissions::from_mode(0o644))
        .map_err(io_failure(temp_path))?;
    output.sync_all().map_err(io_failure(temp_path))
}

fn add_content(
    input: &mut File,
    source: &Path,
    output: &mut impl Write,
    output_path: &Path,
    meter: &mut Meter<'_>,
) -> Step<u64> {
    let mut buffer = vec![0; CHUNK_SIZE];
    let mut total = 0;
    loop {
        meter.check()?;
        let read = match input.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(io_failure(source)(error)),
        };
        output
            .write_all(&buffer[..read])
            .map_err(io_failure(output_path))?;
        total += read as u64;
        meter.add(read as u64, source);
    }
}

fn utf8(path: &Path) -> Step<&str> {
    path.to_str().ok_or_else(|| {
        Stop::Failed(FsError::Archive {
            path: path.to_path_buf(),
            problem: ArchiveProblem::NameNotUtf8(path.as_os_str().to_os_string()),
        })
    })
}

/// Local time, as ZIP wants it; `None` outside the years 1980 to 2107.
fn zip_date(time: SystemTime) -> Option<zip::DateTime> {
    let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let local = glib::DateTime::from_unix_local(i64::try_from(seconds).ok()?).ok()?;
    zip::DateTime::from_date_and_time(
        u16::try_from(local.year()).ok()?,
        u8::try_from(local.month()).ok()?,
        u8::try_from(local.day_of_month()).ok()?,
        u8::try_from(local.hour()).ok()?,
        u8::try_from(local.minute()).ok()?,
        u8::try_from(local.second()).ok()?,
    )
    .ok()
}
