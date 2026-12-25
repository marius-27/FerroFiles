//! Directory listing tests. Everything runs inside temporary directories.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use ferrofiles::fs::{FsError, list_dir};
use ferrofiles::model::{EntryKind, FileEntry, LinkTarget};
use tempfile::TempDir;

fn sorted_entries(dir: &Path) -> Vec<FileEntry> {
    let listing = list_dir(dir).expect("listing should succeed");
    assert!(
        listing.errors.is_empty(),
        "unexpected errors: {:?}",
        listing.errors
    );
    let mut entries = listing.entries;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

fn find<'a>(entries: &'a [FileEntry], name: &str) -> &'a FileEntry {
    entries
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("{name} not listed"))
}

#[test]
fn empty_directory_has_no_entries() {
    let tmp = TempDir::new().unwrap();
    assert!(sorted_entries(tmp.path()).is_empty());
}

#[test]
fn lists_files_and_folders_with_metadata() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("notes.txt"), b"hello").unwrap();
    fs::write(tmp.path().join("empty.bin"), b"").unwrap();
    fs::create_dir(tmp.path().join("src")).unwrap();

    let entries = sorted_entries(tmp.path());
    assert_eq!(entries.len(), 3);

    let notes = find(&entries, "notes.txt");
    assert_eq!(notes.kind, EntryKind::File);
    assert_eq!(notes.size, Some(5));
    assert_eq!(notes.path, tmp.path().join("notes.txt"));
    assert!(notes.modified.is_some());

    assert_eq!(find(&entries, "empty.bin").size, Some(0));

    let src = find(&entries, "src");
    assert!(src.is_dir());
    assert_eq!(src.size, None, "directory sizes must not be invented");
}

#[test]
fn listing_is_not_recursive() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("a/b")).unwrap();
    fs::write(tmp.path().join("a/b/deep.txt"), b"x").unwrap();

    let entries = sorted_entries(tmp.path());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "a");
}

#[test]
fn keeps_non_utf8_names_intact() {
    let tmp = TempDir::new().unwrap();
    let raw = OsStr::from_bytes(b"caf\xe9.txt");
    fs::write(tmp.path().join(raw), b"x").unwrap();

    let entries = sorted_entries(tmp.path());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name.as_bytes(), b"caf\xe9.txt");
    assert_eq!(entries[0].path, tmp.path().join(raw));
    assert_eq!(entries[0].display_name(), "caf\u{FFFD}.txt");
}

#[test]
fn keeps_unicode_and_spaces() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("țară și mere 🍎.txt"), b"x").unwrap();

    let entries = sorted_entries(tmp.path());
    assert_eq!(entries[0].display_name(), "țară și mere 🍎.txt");
}

#[test]
fn marks_hidden_files() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join(".env"), b"x").unwrap();
    fs::create_dir(tmp.path().join(".config")).unwrap();
    fs::write(tmp.path().join("visible"), b"x").unwrap();

    let entries = sorted_entries(tmp.path());
    assert_eq!(entries.len(), 3, "hidden entries are listed, only marked");
    assert!(find(&entries, ".env").hidden);
    assert!(find(&entries, ".config").hidden);
    assert!(!find(&entries, "visible").hidden);
}

#[test]
fn reports_symlinks_and_their_targets() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("file.txt"), b"12345678").unwrap();
    fs::create_dir(dir.join("folder")).unwrap();
    symlink(dir.join("file.txt"), dir.join("to-file")).unwrap();
    symlink(dir.join("folder"), dir.join("to-folder")).unwrap();
    symlink(dir.join("missing"), dir.join("broken")).unwrap();
    symlink(dir.join("loop-b"), dir.join("loop-a")).unwrap();
    symlink(dir.join("loop-a"), dir.join("loop-b")).unwrap();

    let entries = sorted_entries(dir);

    let to_file = find(&entries, "to-file");
    assert_eq!(to_file.kind, EntryKind::Symlink(LinkTarget::File));
    assert_eq!(to_file.size, Some(8));

    let to_folder = find(&entries, "to-folder");
    assert_eq!(to_folder.kind, EntryKind::Symlink(LinkTarget::Directory));
    assert!(to_folder.leads_to_dir());
    assert!(!to_folder.is_dir());

    for name in ["broken", "loop-a", "loop-b"] {
        let entry = find(&entries, name);
        assert_eq!(entry.kind, EntryKind::Symlink(LinkTarget::Broken), "{name}");
        assert_eq!(entry.size, None);
    }
}

#[test]
fn symlinked_directory_contents_are_not_listed() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir(tmp.path().join("real")).unwrap();
    fs::write(tmp.path().join("real/inner.txt"), b"x").unwrap();
    symlink(tmp.path().join("real"), tmp.path().join("link")).unwrap();

    let entries = sorted_entries(tmp.path());
    let names: Vec<_> = entries.iter().map(|e| e.display_name()).collect();
    assert_eq!(names, ["link", "real"]);
}

#[test]
fn missing_directory_is_not_found() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("does-not-exist");

    let err = list_dir(&missing).unwrap_err();
    assert!(matches!(err, FsError::NotFound { .. }), "{err:?}");
    assert_eq!(err.path(), missing);
}

#[test]
fn file_is_not_a_directory() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("plain.txt");
    fs::write(&file, b"x").unwrap();

    let err = list_dir(&file).unwrap_err();
    assert!(matches!(err, FsError::NotADirectory { .. }), "{err:?}");
}

#[test]
fn broken_symlink_cannot_be_listed_as_directory() {
    let tmp = TempDir::new().unwrap();
    let link = tmp.path().join("broken");
    symlink(tmp.path().join("missing"), &link).unwrap();

    let err = list_dir(&link).unwrap_err();
    assert!(matches!(err, FsError::NotFound { .. }), "{err:?}");
}

#[test]
fn unreadable_directory_is_permission_denied() {
    let tmp = TempDir::new().unwrap();
    let locked = tmp.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let result = list_dir(&locked);
    // Restore permissions so TempDir can clean up, whatever happened.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    match result {
        Err(FsError::PermissionDenied { .. }) => {}
        // root (or CAP_DAC_OVERRIDE) ignores mode bits; nothing to verify then.
        Ok(_) => eprintln!("skipped: running with privileges that bypass permissions"),
        Err(other) => panic!("unexpected error: {other:?}"),
    }
}
