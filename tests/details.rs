//! Details shown in the Properties window.
//! Everything runs inside temporary directories.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use ferrofiles::fs::{FsError, read_details};
use ferrofiles::model::{EntryKind, LinkTarget};
use tempfile::TempDir;

#[test]
fn describes_files_and_folders() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file");
    fs::write(&file, "12345").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    fs::write(tmp.path().join(".hidden"), "").unwrap();

    let details = read_details(&file).unwrap();
    assert_eq!(details.entry.kind, EntryKind::File);
    assert_eq!(details.entry.size, Some(5));
    assert_eq!(details.mode, Some(0o640));
    assert_eq!(details.children, None);
    assert_eq!(details.link_target, None);
    assert!(details.accessed.is_some());
    assert!(!details.owner.is_empty() && !details.group.is_empty());

    let folder = read_details(tmp.path()).unwrap();
    assert_eq!(folder.children, Some(2));
    assert_eq!(folder.entry.size, None);
}

#[test]
fn links_show_their_target() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file");
    let link = tmp.path().join("link");
    fs::write(&file, "123").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    symlink("file", &link).unwrap();
    let details = read_details(&link).unwrap();
    assert_eq!(details.entry.kind, EntryKind::Symlink(LinkTarget::File));
    assert_eq!(details.link_target, Some(PathBuf::from("file")));
    assert_eq!(details.mode, Some(0o600));

    fs::remove_file(&file).unwrap();
    let broken = read_details(&link).unwrap();
    assert_eq!(broken.entry.kind, EntryKind::Symlink(LinkTarget::Broken));
    assert_eq!(broken.link_target, Some(PathBuf::from("file")));
    assert_eq!(broken.mode, None);
    assert!(!broken.owner.is_empty());
}

#[test]
fn reading_details_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file");
    fs::write(&file, "x").unwrap();
    let before = fs::metadata(&file).unwrap();
    read_details(&file).unwrap();
    let after = fs::metadata(&file).unwrap();
    assert_eq!(before.mode(), after.mode());
    assert_eq!(
        (before.ctime(), before.ctime_nsec()),
        (after.ctime(), after.ctime_nsec())
    );
}

#[test]
fn root_and_missing_paths_are_handled() {
    let root = read_details(Path::new("/")).unwrap();
    assert_eq!(root.entry.kind, EntryKind::Directory);
    let tmp = TempDir::new().unwrap();
    let missing = read_details(&tmp.path().join("missing"));
    assert!(matches!(missing, Err(FsError::NotFound { .. })));
}
