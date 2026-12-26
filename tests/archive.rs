//! ZIP archives: valid ones survive a round trip; malformed and hostile
//! ones are refused and leave nothing behind. Everything runs inside
//! temporary directories.

use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ferrofiles::archive::{ArchiveKind, ArchiveProblem, Limits, read_archive};
use ferrofiles::fs::FsError;
use ferrofiles::operations::{
    CancelToken, Job, JobReport, create_archive, execute, extract_archive,
};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

type Writer = ZipWriter<Cursor<Vec<u8>>>;

/// A folder holding "test.zip" with the given bytes and an empty "out".
struct Case {
    tmp: TempDir,
}

impl Case {
    fn new(bytes: &[u8]) -> Self {
        let case = Self {
            tmp: TempDir::new().unwrap(),
        };
        fs::write(case.archive(), bytes).unwrap();
        fs::create_dir(case.out()).unwrap();
        // What an escape could reach.
        fs::write(case.tmp.path().join("victim"), "untouched").unwrap();
        case
    }

    fn zip(fill: impl FnOnce(&mut Writer)) -> Self {
        Self::new(&zip_bytes(fill))
    }

    fn archive(&self) -> PathBuf {
        self.tmp.path().join("test.zip")
    }

    fn out(&self) -> PathBuf {
        self.tmp.path().join("out")
    }

    fn target(&self) -> PathBuf {
        self.out().join("test")
    }

    fn extract(&self) -> JobReport {
        let job = Job::Extract {
            archive: self.archive(),
            target: self.target(),
        };
        execute(&job, &CancelToken::new(), &mut |_| {})
    }

    /// Extraction must fail, leaving nothing in "out" and nothing outside.
    fn refused(&self) -> ArchiveProblem {
        let report = self.extract();
        assert!(!report.is_success());
        assert_eq!(names(&self.out()), [""; 0], "something was left");
        assert_eq!(names(self.tmp.path()), ["out", "test.zip", "victim"]);
        let victim = fs::read_to_string(self.tmp.path().join("victim"));
        assert_eq!(victim.unwrap(), "untouched");
        match report.errors().next() {
            Some(FsError::Archive { problem, .. }) => problem.clone(),
            other => panic!("not an archive problem: {other:?}"),
        }
    }

    fn read(&self) -> Result<Vec<(String, ArchiveKind)>, FsError> {
        let contents = read_archive(&self.archive(), Limits::default(), &CancelToken::new())?;
        let entries = contents.expect("not cancelled").entries.into_iter();
        Ok(entries
            .map(|entry| (entry.path.to_string_lossy().into_owned(), entry.kind))
            .collect())
    }
}

fn zip_bytes(fill: impl FnOnce(&mut Writer)) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    fill(&mut zip);
    zip.finish().unwrap().into_inner()
}

fn add(zip: &mut Writer, name: &str, content: &[u8]) {
    zip.start_file(name, SimpleFileOptions::default()).unwrap();
    zip.write_all(content).unwrap();
}

fn names(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).unwrap();
    let mut names: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn assert_unsafe(problem: ArchiveProblem, what: &str) {
    assert!(
        matches!(problem, ArchiveProblem::Unsafe { .. }),
        "{what}: {problem:?}"
    );
}

#[test]
fn a_round_trip_keeps_everything() {
    let tmp = TempDir::new().unwrap();
    let from = tmp.path().join("from");
    let folder = from.join("țară");
    fs::create_dir_all(folder.join("empty")).unwrap();
    let big: Vec<u8> = (0..3_000_000u32)
        .map(|i| (i.wrapping_mul(i) >> 7) as u8)
        .collect();
    fs::write(folder.join("big.bin"), &big).unwrap();
    fs::write(folder.join("zero"), "").unwrap();
    fs::write(folder.join("run.sh"), "#!/bin/sh").unwrap();
    fs::set_permissions(folder.join("run.sh"), fs::Permissions::from_mode(0o750)).unwrap();
    let date = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let zero = File::options().write(true).open(folder.join("zero"));
    zero.unwrap().set_modified(date).unwrap();
    symlink("../big.bin", folder.join("empty/link")).unwrap();
    fs::write(from.join("single.txt"), "one").unwrap();

    let target = tmp.path().join("made.zip");
    let job = Job::CreateArchive {
        sources: vec![folder.clone(), from.join("single.txt")],
        target: target.clone(),
    };
    let mut last = None;
    let report = execute(&job, &CancelToken::new(), &mut |p| last = Some(p));
    assert!(report.is_success(), "{report:?}");
    assert_eq!(names(tmp.path()), ["from", "made.zip"]);
    let last = last.unwrap();
    assert_eq!(last.total, Some(3_000_000 + 9 + 3));

    let out = tmp.path().join("made");
    let job = Job::Extract {
        archive: target,
        target: out.clone(),
    };
    let report = execute(&job, &CancelToken::new(), &mut |_| {});
    assert!(report.is_success(), "{report:?}");
    assert_eq!(names(&out), ["single.txt", "țară"]);
    let copy = out.join("țară");
    assert_eq!(names(&copy), ["big.bin", "empty", "run.sh", "zero"]);
    assert_eq!(fs::read(copy.join("big.bin")).unwrap(), big);
    let link = fs::read_link(copy.join("empty/link")).unwrap();
    assert_eq!(link, Path::new("../big.bin"));
    let metadata = |name: &str| fs::metadata(copy.join(name)).unwrap();
    assert_eq!(metadata("run.sh").permissions().mode() & 0o777, 0o750);
    assert_eq!(metadata("zero").modified().unwrap(), date);
}

#[test]
fn names_that_escape_are_refused() {
    for name in [
        "../victim",
        "a/../../victim",
        "/tmp/victim",
        "a/..",
        "..",
        "//x",
    ] {
        let case = Case::zip(|zip| {
            add(zip, "good.txt", b"good");
            add(zip, name, b"overwritten");
        });
        assert_unsafe(case.refused(), name);
        assert!(case.read().is_err(), "{name}: listing says so too");
    }
}

#[test]
fn links_that_escape_are_refused() {
    let options = SimpleFileOptions::default();
    for (name, target) in [
        ("link", "/etc"),
        ("link", ".."),
        ("a/link", "../../out"),
        ("link", "good/../.."),
    ] {
        let case = Case::zip(|zip| zip.add_symlink(name, target, options).unwrap());
        assert_unsafe(case.refused(), target);
    }

    // Two harmless-looking links that together lead out: a/b → ../.. is
    // refused by itself, and so is going up through a link.
    let case = Case::zip(|zip| {
        zip.add_symlink("a/b/up", "../..", options).unwrap();
        zip.add_symlink("escape", "a/b/up/..", options).unwrap();
    });
    assert_unsafe(case.refused(), "chain");
}

#[test]
fn nothing_is_written_through_a_link() {
    let options = SimpleFileOptions::default();
    for link_first in [true, false] {
        let case = Case::zip(|zip| {
            zip.add_directory("real", options).unwrap();
            if link_first {
                zip.add_symlink("dir", "real", options).unwrap();
            }
            add(zip, "dir/file", b"x");
            if !link_first {
                zip.add_symlink("dir", "real", options).unwrap();
            }
        });
        assert_unsafe(case.refused(), "through a link");
    }
    let case = Case::zip(|zip| {
        add(zip, "file", b"x");
        add(zip, "file/below", b"x");
    });
    assert_unsafe(case.refused(), "below a file");
    // The same place under two spellings.
    let case = Case::zip(|zip| {
        add(zip, "a/file", b"1");
        add(zip, "a/./file", b"2");
    });
    assert_unsafe(case.refused(), "twice");
}

/// Replaces every occurrence of `from`, which must exist, by `to`.
fn patch(bytes: &mut [u8], from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
    let places: Vec<usize> = (0..=bytes.len() - from.len())
        .filter(|&start| bytes[start..].starts_with(from))
        .collect();
    assert!(!places.is_empty());
    for start in places {
        bytes[start..start + to.len()].copy_from_slice(to);
    }
}

#[test]
fn duplicate_and_special_entries_are_refused() {
    let mut bytes = zip_bytes(|zip| {
        add(zip, "aaa", b"1");
        add(zip, "bbb", b"2");
    });
    patch(&mut bytes, b"bbb", b"aaa");
    let problem = Case::new(&bytes).refused();
    assert!(matches!(problem, ArchiveProblem::Damaged(_)), "{problem:?}");

    // A pipe: the file type is in the upper half of the attributes.
    let mut bytes = zip_bytes(|zip| {
        let options = SimpleFileOptions::default().unix_permissions(0o654);
        zip.start_file("pipe", options).unwrap();
    });
    let mode = |kind: u32| ((kind | 0o654) << 16).to_le_bytes();
    patch(&mut bytes, &mode(0o100_000), &mode(0o010_000));
    assert_unsafe(Case::new(&bytes).refused(), "pipe");
}

#[test]
fn an_archive_that_lies_about_a_size_is_stopped() {
    let real = 5_000_000u32;
    let mut bytes = zip_bytes(|zip| add(zip, "zeros", &vec![0; real as usize]));
    patch(&mut bytes, &real.to_le_bytes(), &1000u32.to_le_bytes());
    let case = Case::new(&bytes);
    let mut most = 0;
    let report = extract_archive(
        &case.archive(),
        &case.target(),
        Limits::default(),
        &CancelToken::new(),
        &mut |progress| most = most.max(progress.done),
    );
    assert!(!report.is_success());
    assert!(most <= 1000, "wrote {most}");
    let problem = case.refused();
    assert!(matches!(problem, ArchiveProblem::Damaged(_)), "{problem:?}");
}

#[test]
fn excessive_archives_are_refused_before_writing() {
    let case = Case::zip(|zip| {
        for name in ["a", "b", "c"] {
            add(zip, name, &vec![0; 1_000_000]);
        }
    });
    let read = |limits| {
        let result = read_archive(&case.archive(), limits, &CancelToken::new());
        match result {
            Ok(_) => None,
            Err(FsError::Archive { problem, .. }) => Some(problem),
            Err(other) => panic!("{other}"),
        }
    };
    let limits = Limits::default();
    assert_eq!(read(limits), None);
    let few = Limits {
        entries: 2,
        ..limits
    };
    assert_eq!(read(few), Some(ArchiveProblem::TooManyEntries { limit: 2 }));
    let strict = Limits {
        always_allowed: 2_999_999,
        ..limits
    };
    assert_eq!(read(strict), Some(ArchiveProblem::Bomb { size: 3_000_000 }));
    let report = extract_archive(
        &case.archive(),
        &case.target(),
        strict,
        &CancelToken::new(),
        &mut |_| {},
    );
    assert!(!report.is_success());
    assert_eq!(names(&case.out()), [""; 0]);
}

#[test]
fn damaged_archives_leave_nothing() {
    let content: Vec<u8> = (0..200_000u32)
        .map(|i| (i.wrapping_mul(7919) >> 5) as u8)
        .collect();
    let good = zip_bytes(|zip| {
        add(zip, "first", b"fine");
        add(zip, "second", &content);
    });
    // Cut short anywhere, the list at the end is missing.
    for length in [4, 30, good.len() / 2, good.len() - 1] {
        let problem = Case::new(&good[..length]).refused();
        assert!(matches!(problem, ArchiveProblem::Damaged(_)), "{problem:?}");
    }
    // Damage inside the second file is found by its checksum or decoder.
    for place in [100, 1000, good.len() / 2] {
        let mut bytes = good.clone();
        bytes[place] ^= 0xff;
        let problem = Case::new(&bytes).refused();
        assert!(matches!(problem, ArchiveProblem::Damaged(_)), "{problem:?}");
    }
}

/// Any single damaged byte gives a clean result: an error with nothing
/// left, or a complete extraction. Never a panic or an escape.
#[test]
fn every_flipped_byte_is_handled() {
    let good = zip_bytes(|zip| {
        add(zip, "dir/file.txt", b"some text, some text, some text");
        let options = SimpleFileOptions::default();
        zip.add_symlink("dir/link", "file.txt", options).unwrap();
    });
    let case = Case::new(&good);
    for place in 0..good.len() {
        for change in [0x01, 0x80, 0xff] {
            let mut bytes = good.clone();
            bytes[place] ^= change;
            fs::write(case.archive(), &bytes).unwrap();
            let report = case.extract();
            let expected: &[&str] = if report.is_success() { &["test"] } else { &[] };
            assert_eq!(names(&case.out()), expected, "byte {place}");
            assert_eq!(names(case.tmp.path()), ["out", "test.zip", "victim"]);
            if report.is_success() {
                fs::remove_dir_all(case.target()).unwrap();
            }
        }
    }
}

#[test]
fn unsupported_formats_are_named() {
    let mut tar = vec![0; 1024];
    tar[257..262].copy_from_slice(b"ustar");
    for (bytes, name) in [
        (tar.as_slice(), "tar"),
        (b"\x1f\x8b\x08\0\0\0", "gzip"),
        (b"7z\xbc\xaf\x27\x1c\0", "7z"),
        (b"Rar!\x1a\x07\x01\0", "RAR"),
        (b"\xfd7zXZ\0\0", "xz"),
    ] {
        assert_eq!(Case::new(bytes).refused(), ArchiveProblem::Format(name));
    }
    for bytes in [&b""[..], b"hello", b"PK"] {
        assert_eq!(Case::new(bytes).refused(), ArchiveProblem::NotAnArchive);
    }

    // Marked as encrypted, in both places that say so.
    let mut bytes = zip_bytes(|zip| add(zip, "secret", b"x"));
    let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    bytes[6] |= 1;
    bytes[central + 8] |= 1;
    assert_eq!(Case::new(&bytes).refused(), ArchiveProblem::Encrypted);
}

#[test]
fn an_empty_archive_gives_an_empty_folder() {
    let case = Case::zip(|_| {});
    assert_eq!(case.read().unwrap(), []);
    assert!(case.extract().is_success());
    assert_eq!(names(&case.target()), [""; 0]);
}

#[test]
fn existing_targets_are_never_replaced() {
    let case = Case::zip(|zip| add(zip, "file", b"new"));
    fs::create_dir(case.target()).unwrap();
    let report = case.extract();
    let error = report.errors().next();
    assert!(matches!(error, Some(FsError::AlreadyExists { .. })));
    assert_eq!(names(&case.target()), [""; 0], "even an empty folder");

    let before = fs::read(case.archive()).unwrap();
    let sources = [case.tmp.path().join("victim")];
    let report = create_archive(&sources, &case.archive(), &CancelToken::new(), &mut |_| {});
    let error = report.errors().next();
    assert!(matches!(error, Some(FsError::AlreadyExists { .. })));
    assert_eq!(fs::read(case.archive()).unwrap(), before);
}

#[test]
fn cancelling_leaves_nothing() {
    let case = Case::zip(|zip| {
        for index in 0..20 {
            add(zip, &format!("dir/{index}"), &vec![1; 300_000]);
        }
    });
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let job = Job::Extract {
        archive: case.archive(),
        target: case.target(),
    };
    let report = execute(&job, &cancel, &mut |progress| {
        // Reports are at least 50 ms apart: this makes the next one due.
        std::thread::sleep(Duration::from_millis(60));
        if progress.done > 0 {
            stop.cancel();
        }
    });
    assert!(report.cancelled);
    assert_eq!(names(&case.out()), [""; 0]);

    let cancel = CancelToken::new();
    let stop = cancel.clone();
    fs::write(case.tmp.path().join("large"), vec![7; 5_000_000]).unwrap();
    let sources = [case.tmp.path().join("large")];
    let target = case.out().join("new.zip");
    let report = create_archive(&sources, &target, &cancel, &mut |progress| {
        // Reports are at least 50 ms apart: this makes the next one due.
        std::thread::sleep(Duration::from_millis(60));
        if progress.done > 0 {
            stop.cancel();
        }
    });
    assert!(report.cancelled);
    assert_eq!(names(&case.out()), [""; 0]);
}

#[test]
fn what_cannot_be_stored_fails_cleanly() {
    let tmp = TempDir::new().unwrap();
    let target = tmp.path().join("new.zip");
    let folder = tmp.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let name = std::ffi::OsStr::from_bytes(b"caf\xe9");
    fs::write(folder.join(name), "x").unwrap();
    let create = || {
        let sources = std::slice::from_ref(&folder);
        create_archive(sources, &target, &CancelToken::new(), &mut |_| {})
    };
    let report = create();
    let error = report.errors().next().unwrap();
    assert!(error.to_string().contains("UTF-8"), "{error}");
    assert_eq!(names(tmp.path()), ["folder"]);

    fs::remove_file(folder.join(name)).unwrap();
    let pipe = std::process::Command::new("mkfifo")
        .arg(folder.join("pipe"))
        .status();
    assert!(pipe.unwrap().success());
    assert!(!create().is_success());
    assert_eq!(names(tmp.path()), ["folder"]);
}

#[test]
fn an_archive_made_inside_its_source_does_not_contain_itself() {
    let tmp = TempDir::new().unwrap();
    let folder = tmp.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("file"), "x").unwrap();
    let target = folder.join("folder.zip");
    let sources = [folder.clone()];
    let report = create_archive(&sources, &target, &CancelToken::new(), &mut |_| {});
    assert!(report.is_success(), "{report:?}");
    let contents = read_archive(&target, Limits::default(), &CancelToken::new());
    let entries = contents.unwrap().unwrap().entries;
    let paths: Vec<_> = entries.iter().map(|entry| entry.path.as_path()).collect();
    assert_eq!(paths, [Path::new("folder"), Path::new("folder/file")]);
}
