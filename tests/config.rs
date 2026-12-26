//! Saved settings: defaults, round trips, damaged files and safe writing.
//! Everything runs inside temporary directories.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use ferrofiles::config::{
    Loaded, Preferences, Session, SideState, TabState, WindowState, load, save, save_unsynced,
};
use ferrofiles::fs::{FsError, list_nearest_dir};
use ferrofiles::model::{SortDirection, SortKey, SortOrder, ViewOptions};
use tempfile::TempDir;

fn tab(folder: impl Into<PathBuf>) -> TabState {
    TabState {
        folder: folder.into(),
        view: ViewOptions::default(),
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn missing_file_gives_defaults_without_a_problem() {
    let tmp = TempDir::new().unwrap();
    let loaded: Loaded<Preferences> = load(&tmp.path().join("none/config.toml"));
    assert_eq!(loaded.value, Preferences::default());
    assert!(loaded.value.restore_session);
    assert!(loaded.problem.is_none());
}

#[test]
fn preferences_survive_a_round_trip() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("new/folder/config.toml");
    let preferences = Preferences {
        restore_session: false,
        new_tabs: ViewOptions {
            show_hidden: true,
            sort: SortOrder::new(SortKey::Modified, SortDirection::Descending),
        },
    };
    save(&path, &preferences).unwrap();
    let loaded: Loaded<Preferences> = load(&path);
    assert_eq!(loaded.value, preferences);
    assert!(loaded.problem.is_none());
}

#[test]
fn partial_file_keeps_defaults_for_the_rest() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    fs::write(
        &path,
        "from_the_future = 1\n[new_tabs]\nshow_hidden = true\n",
    )
    .unwrap();
    let loaded: Loaded<Preferences> = load(&path);
    assert!(loaded.problem.is_none());
    assert!(loaded.value.new_tabs.show_hidden);
    assert!(loaded.value.restore_session);
    assert_eq!(loaded.value.new_tabs.sort, SortOrder::default());
}

#[test]
fn unusable_files_give_defaults_and_say_why() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    for content in [
        b"not = [valid".as_slice(),
        b"restore_session = 'maybe'",
        b"[new_tabs.sort]\nkey = 'colour'",
        b"\xff\xfe\x00",
    ] {
        fs::write(&path, content).unwrap();
        let loaded: Loaded<Preferences> = load(&path);
        assert_eq!(loaded.value, Preferences::default());
        let problem = loaded.problem.expect("a problem");
        assert!(problem.contains("config.toml"), "{problem}");
    }

    let folder: Loaded<Preferences> = load(tmp.path());
    assert_eq!(folder.value, Preferences::default());
    assert!(folder.problem.is_some());
}

#[test]
fn saving_keeps_a_damaged_file_aside() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    fs::write(&path, "typed = [by hand").unwrap();
    save(&path, &Preferences::default()).unwrap();
    // A valid file is simply replaced, and no temporary file is left.
    save(&path, &Preferences::default()).unwrap();
    assert_eq!(names(tmp.path()), ["config.toml", "config.toml.invalid"]);
    let kept = fs::read_to_string(tmp.path().join("config.toml.invalid")).unwrap();
    assert_eq!(kept, "typed = [by hand");
}

#[test]
fn saved_file_is_private() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("session.toml");
    save_unsynced(&path, &Session::default()).unwrap();
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn saving_through_a_link_updates_its_target() {
    let tmp = TempDir::new().unwrap();
    let real = tmp.path().join("dotfiles.toml");
    let link = tmp.path().join("config.toml");
    save(&real, &Preferences::default()).unwrap();
    symlink(&real, &link).unwrap();

    let changed = Preferences {
        restore_session: false,
        ..Preferences::default()
    };
    save(&link, &changed).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(load::<Preferences>(&real).value, changed);
}

#[test]
fn failed_save_reports_and_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let blocker = tmp.path().join("file");
    fs::write(&blocker, "x").unwrap();
    assert!(save(&blocker.join("config.toml"), &Preferences::default()).is_err());
    assert_eq!(fs::read_to_string(&blocker).unwrap(), "x");
}

#[test]
fn session_survives_a_round_trip_with_unusual_names() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("session.toml");
    let not_utf8 = PathBuf::from(OsStr::from_bytes(b"/data/caf\xe9"));
    let session = Session {
        active_side: 1,
        window: WindowState {
            width: 1000,
            height: 700,
            maximized: true,
        },
        sides: vec![
            SideState {
                active_tab: 1,
                tabs: vec![tab("/home/ana/a \"b\"\nc"), tab(not_utf8)],
            },
            SideState {
                active_tab: 0,
                tabs: vec![tab("/tmp/șțăîâ")],
            },
        ],
    };
    save_unsynced(&path, &session).unwrap();
    let loaded: Loaded<Session> = load(&path);
    assert_eq!(loaded.problem, None);
    assert_eq!(loaded.value, session);
    assert_eq!(session.clone().cleaned(), session, "nothing to clean");
}

#[test]
fn cleaning_removes_values_that_cannot_be_used() {
    let session = Session {
        active_side: 9,
        window: WindowState {
            width: -5,
            height: i32::MAX,
            maximized: false,
        },
        sides: vec![
            SideState {
                active_tab: 7,
                tabs: vec![tab("relative/path"), tab(""), tab("/ok")],
            },
            SideState {
                active_tab: 3,
                tabs: vec![tab("/x"); 5000],
            },
            SideState::default(),
        ],
    }
    .cleaned();
    assert_eq!(session.active_side, 1);
    assert_eq!((session.window.width, session.window.height), (600, 16_384));
    assert_eq!(session.sides.len(), 2);
    assert_eq!(session.sides[0].tabs, [tab("/ok")]);
    assert_eq!(session.sides[0].active_tab, 0);
    assert_eq!(session.sides[1].tabs.len(), 50);
    assert_eq!(session.sides[1].active_tab, 3);

    let empty = Session {
        sides: vec![SideState {
            active_tab: 4,
            tabs: vec![],
        }],
        ..Session::default()
    };
    assert_eq!(empty.cleaned().sides[0].active_tab, 0);
}

#[test]
fn a_vanished_folder_opens_its_nearest_parent() {
    let tmp = TempDir::new().unwrap();
    let kept = tmp.path().join("kept");
    fs::create_dir(&kept).unwrap();
    fs::write(kept.join("file"), "").unwrap();

    for missing in ["", "gone", "gone/deeper", "file", "file/below"] {
        let (opened, result) = list_nearest_dir(&kept.join(missing));
        assert_eq!(opened, kept, "for {missing:?}");
        assert_eq!(result.unwrap().entries.len(), 1);
    }
}

#[test]
fn a_folder_without_access_is_reported_not_skipped() {
    let tmp = TempDir::new().unwrap();
    let locked = tmp.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // Root can read it anyway; then there is nothing to test.
    if fs::read_dir(&locked).is_err() {
        let (opened, result) = list_nearest_dir(&locked);
        assert_eq!(opened, locked);
        assert!(matches!(result, Err(FsError::PermissionDenied { .. })));
    }
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
}
