//! Tests of the real widgets. They need a display, so they are ignored by
//! default; run them with `cargo test --bin ferrofiles -- --ignored`, in a
//! desktop session or a virtual one (see the README). Set
//! `FERROFILES_SHOTS=<folder>` to also save pictures of the window.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gio, glib};
use tempfile::TempDir;

use ferrofiles::config::{Preferences, Session};
use ferrofiles::model::{SortDirection, SortKey, SortOrder, ViewOptions};

use super::pane::FilePane;
use super::shortcuts::Command;
use super::window::{self, Panes, SettingsDirs};

/// Runs the main loop until `done`, or fails after a few seconds.
fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let context = glib::MainContext::default();
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        if !context.iteration(false) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// One application for all tests: GTK runs them on the same thread, and
/// only one without an ID can be registered.
fn test_app() -> gtk::Application {
    thread_local! {
        static APP: gtk::Application = {
            let app = gtk::Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gio::Cancellable>).unwrap();
            app
        };
    }
    APP.with(Clone::clone)
}

struct TestWindow {
    window: gtk::ApplicationWindow,
    panes: Rc<Panes>,
}

/// Also after a failed test: a window left open would affect the next one.
impl Drop for TestWindow {
    fn drop(&mut self) {
        self.window.destroy();
    }
}

impl TestWindow {
    fn open(settings: &Path) -> Self {
        super::load_css();
        let app = test_app();
        let (window, panes) = window::create(
            &app,
            SettingsDirs {
                config: settings.join("config"),
                state: settings.join("state"),
            },
        );
        window.present();
        wait_for("the first folders", || {
            window.is_mapped() && panes.all_panes().iter().all(|p| p.dir().is_some())
        });
        Self { window, panes }
    }

    fn go(&self, pane: &FilePane, dir: &Path) {
        pane.navigate(dir.to_path_buf());
        wait_for("navigation", || pane.dir().as_deref() == Some(dir));
    }

    fn run(&self, command: Command) {
        let _ = window::run_command(&self.panes, command);
    }

    fn screenshot(&self, name: &str) {
        screenshot(self.window.upcast_ref(), name);
    }
}

/// Saves a picture of `window` if `FERROFILES_SHOTS` is set.
fn screenshot(window: &gtk::Window, name: &str) {
    let Some(folder) = std::env::var_os("FERROFILES_SHOTS") else {
        return;
    };
    // Let animations and icon loading finish.
    let until = Instant::now() + Duration::from_millis(400);
    wait_for("drawing", || Instant::now() > until);
    let snapshot = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(window)).snapshot(
        &snapshot,
        f64::from(window.width()),
        f64::from(window.height()),
    );
    let node = snapshot.to_node().expect("something drawn");
    let texture = window.renderer().unwrap().render_texture(node, None);
    texture
        .save_to_png(PathBuf::from(folder).join(name))
        .unwrap();
}

fn folders() -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let (a, b) = (tmp.path().join("alpha"), tmp.path().join("beta"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(a.join("one.txt"), "1").unwrap();
    fs::write(a.join("two.txt"), "22").unwrap();
    (tmp, a, b)
}

#[gtk::test]
#[ignore = "needs a display"]
fn tabs_are_independent() {
    let (tmp, a, b) = folders();
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let side = ui.panes.active_side().clone();
    let first = side.current();
    ui.go(&first, &a);
    first.selection().select_item(1, true);

    ui.run(Command::NewTab);
    let second = side.current();
    assert_ne!(first.widget(), second.widget());
    wait_for("the new tab", || {
        second.dir().as_deref() == Some(a.as_path())
    });
    assert!(!second.can_go_back(), "history is not shared");
    assert_eq!(second.selected_count(), 0, "selection is not shared");

    ui.go(&second, &b);
    assert!(second.can_go_back());
    ui.screenshot("tabs.png");
    assert_eq!(first.dir().as_deref(), Some(a.as_path()));
    assert_eq!(first.selected_count(), 1);

    // Switching wraps around, and the toolbar follows the visible tab.
    ui.run(Command::NextTab);
    assert_eq!(side.current().widget(), first.widget());
    ui.go(&first, tmp.path());
    ui.run(Command::PreviousTab);
    assert_eq!(side.current().widget(), second.widget());
    ui.run(Command::Back);
    wait_for("back in the second tab", || {
        second.dir().as_deref() == Some(a.as_path())
    });
    assert_eq!(first.dir().as_deref(), Some(tmp.path()));

    // Closing shows the remaining tab; the last one cannot be closed.
    let other_side = ui.panes.sides[1].panes().len();
    ui.run(Command::CloseTab);
    assert_eq!(side.current().widget(), first.widget());
    ui.run(Command::CloseTab);
    assert_eq!(side.panes().len(), 1);
    assert_eq!(ui.panes.sides[1].panes().len(), other_side);
    ui.screenshot("one-tab.png");

    // A closed tab is really gone, not kept alive by a callback.
    let weak = second.downgrade();
    drop(second);
    wait_for("the closed tab to be freed", || weak.upgrade().is_none());
    ui.window.destroy();
}

#[gtk::test]
#[ignore = "needs a display"]
fn preferences_apply_to_new_tabs_and_next_start() {
    let (tmp, a, _) = folders();
    fs::write(a.join(".hidden"), "").unwrap();
    let settings = tmp.path().join("settings");
    let ui = TestWindow::open(&settings);
    ui.go(&ui.panes.active_pane(), &a);

    let sort = SortOrder::new(SortKey::Size, SortDirection::Descending);
    ui.panes.set_preferences(Preferences {
        restore_session: false,
        new_tabs: ViewOptions {
            show_hidden: true,
            sort,
        },
    });
    let old = ui.panes.active_pane();
    assert!(old.summary().starts_with('2'), "open tabs keep their view");
    ui.run(Command::NewTab);
    let new = ui.panes.active_pane();
    wait_for("hidden files", || new.summary().starts_with('3'));
    new.selection().select_item(0, true);
    assert_eq!(new.selected_entries()[0].path, a.join("two.txt"));
    ui.window.destroy();

    let ui = TestWindow::open(&settings);
    assert_eq!(ui.panes.preferences.get().new_tabs.sort, sort);
    ui.run(Command::Preferences);
    let dialog = || find_window("Preferences");
    wait_for("the dialog", || dialog().is_some_and(|w| w.is_mapped()));
    screenshot(&dialog().unwrap(), "preferences.png");
    ui.screenshot("restarted.png");
    dialog().unwrap().destroy();
    ui.window.destroy();
}

#[gtk::test]
#[ignore = "needs a display"]
fn session_comes_back_even_if_a_folder_is_gone() {
    let (tmp, a, b) = folders();
    let gone = b.join("gone");
    fs::create_dir(&gone).unwrap();
    let settings = tmp.path().join("settings");

    let ui = TestWindow::open(&settings);
    ui.go(&ui.panes.active_pane(), &gone);
    ui.run(Command::NewTab);
    ui.go(&ui.panes.active_pane(), tmp.path());
    ui.run(Command::PreviousTab);
    ui.run(Command::SwitchPane);
    ui.go(&ui.panes.active_pane(), &a);
    ui.window.close();
    wait_for("the window to close", || !ui.window.is_visible());
    ui.window.destroy();
    fs::remove_dir(&gone).unwrap();

    let ui = TestWindow::open(&settings);
    assert_eq!(ui.panes.active.get(), 1);
    assert_eq!(ui.panes.active_pane().dir(), Some(a));
    let list: gtk::ColumnView = find(ui.panes.active_pane().widget(), &|_| true).unwrap();
    wait_for("the list to get the focus", || {
        focused(&ui).is_ancestor(&list) || focused(&ui) == list
    });
    let left: Vec<_> = ui.panes.sides[0]
        .panes()
        .iter()
        .map(FilePane::dir)
        .collect();
    assert_eq!(left, [Some(b), Some(tmp.path().to_path_buf())]);
    assert_eq!(ui.panes.sides[0].state().active_tab, 0);
    ui.screenshot("session.png");
    ui.window.destroy();
}

#[gtk::test]
#[ignore = "needs a display"]
fn damaged_settings_do_not_stop_the_window() {
    let (tmp, _, _) = folders();
    let settings = tmp.path().join("settings");
    let config = settings.join("config").join(Preferences::FILE_NAME);
    let session = settings.join("state").join(Session::FILE_NAME);
    for file in [&config, &session] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "not = [valid").unwrap();
    }
    let ui = TestWindow::open(&settings);
    assert_eq!(ui.panes.preferences.get(), Preferences::default());
    ui.screenshot("damaged.png");
    ui.window.destroy();
}

fn find_window(title: &str) -> Option<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|window| window.downcast::<gtk::Window>().ok())
        .find(|window| window.title().as_deref() == Some(title))
}

/// Runs the main loop for `time`, for things that must not happen.
fn pass(time: Duration) {
    let until = Instant::now() + time;
    wait_for("time to pass", || Instant::now() >= until);
}

/// The first widget of type `T` below `root` that is on screen and matches.
fn find<T: IsA<gtk::Widget>>(
    root: &impl IsA<gtk::Widget>,
    matches: &dyn Fn(&T) -> bool,
) -> Option<T> {
    let mut child = root.as_ref().first_child();
    while let Some(widget) = child {
        if widget.is_mapped() {
            let own = widget.downcast_ref::<T>().filter(|w| matches(w)).cloned();
            if let Some(found) = own.or_else(|| find(&widget, matches)) {
                return Some(found);
            }
        }
        child = widget.next_sibling();
    }
    None
}

#[gtk::test]
#[ignore = "needs a display"]
fn outside_changes_appear_without_disturbing_the_view() {
    let (tmp, a, b) = folders();
    for index in 0..200 {
        fs::write(b.join(format!("{index:03}")), "").unwrap();
    }
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let pane = ui.panes.active_pane();
    ui.go(&pane, &b);
    assert!(pane.summary().starts_with("200 "));

    // Select and scroll to a row far down, with a message on screen.
    pane.reload_selecting([b.join("150")].into());
    let list: gtk::ColumnView = find(pane.widget(), &|_| true).unwrap();
    let scroll = list.vadjustment().unwrap();
    wait_for("scrolling", || scroll.value() > 500.0);
    pass(Duration::from_millis(200));
    pane.show_message("Keep me", true);
    // The message takes some height from the list.
    pass(Duration::from_millis(200));
    let (before, focus) = (
        scroll.value(),
        gtk::prelude::GtkWindowExt::focus(&ui.window),
    );

    // Below the row: nothing on screen may move.
    fs::write(b.join("199"), "changed").unwrap();
    fs::write(b.join("new"), "").unwrap();
    wait_for("the new file", || pane.summary().contains("of 201"));
    pass(Duration::from_millis(200));
    assert_eq!(pane.selected_paths(), [b.join("150")].into());
    let moved = scroll.value() - before;
    assert!(
        moved.abs() < 1.0,
        "scroll moved by {moved} from {before}, height {}",
        scroll.upper()
    );
    assert_eq!(gtk::prelude::GtkWindowExt::focus(&ui.window), focus);
    assert!(shows_text(&pane, "Keep me"));

    // The selected file changes, then goes away.
    fs::write(b.join("150"), "12345").unwrap();
    wait_for("the new size", || pane.summary().contains("5 B"));
    assert_eq!(pane.selected_paths(), [b.join("150")].into());
    fs::remove_file(b.join("150")).unwrap();
    wait_for("the removal", || pane.summary().starts_with("200 "));

    // Changes in a folder that was left are ignored.
    ui.go(&pane, &a);
    fs::write(b.join("late"), "").unwrap();
    pass(Duration::from_millis(600));
    assert_eq!(pane.dir(), Some(a.clone()));
    assert!(pane.summary().starts_with("2 "));
    assert!(pane.can_go_back() && !pane.can_go_forward());

    // The folder itself goes away and comes back.
    let moved = tmp.path().join("moved");
    fs::rename(&a, &moved).unwrap();
    wait_for("the error page", || shows_text(&pane, "Folder not found"));
    assert_eq!(pane.dir(), Some(a.clone()));
    fs::rename(&moved, &a).unwrap();
    pane.reload();
    wait_for("the folder again", || pane.summary().starts_with("2 "));
    fs::write(a.join("three.txt"), "").unwrap();
    wait_for("updates after coming back", || {
        pane.summary().starts_with("3 ")
    });
    ui.window.destroy();
}

fn shows_text(pane: &FilePane, text: &str) -> bool {
    find(pane.widget(), &|label: &gtk::Label| label.text() == text).is_some()
}

#[gtk::test]
#[ignore = "needs a display"]
fn updates_wait_for_hidden_tabs_and_spare_typed_paths() {
    let (tmp, a, b) = folders();
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let first = ui.panes.active_pane();
    ui.go(&first, &a);
    ui.run(Command::NewTab);
    let second = ui.panes.active_pane();
    ui.go(&second, &b);

    fs::write(a.join("three.txt"), "").unwrap();
    pass(Duration::from_millis(700));
    assert!(first.summary().starts_with("2 "), "hidden tabs do no work");
    ui.run(Command::PreviousTab);
    wait_for("the tab to catch up", || first.summary().starts_with("3 "));

    // A path being typed survives an update.
    ui.run(Command::EditPath);
    let field = || find(first.widget(), &|_: &gtk::Entry| true);
    wait_for("the path field", || field().is_some());
    let entry = field().unwrap();
    entry.set_text("/half/typed");
    fs::write(a.join("four.txt"), "").unwrap();
    wait_for("the update", || first.summary().starts_with("4 "));
    assert_eq!(entry.text(), "/half/typed");
    ui.window.destroy();
}

#[gtk::test]
#[ignore = "needs a display"]
fn properties_describe_the_selection_or_the_folder() {
    let (tmp, a, _) = folders();
    fs::write(a.join("two.txt"), "x".repeat(5000)).unwrap();
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let pane = ui.panes.active_pane();
    ui.go(&pane, &a);

    let shown = |expected: &str| {
        find_window("Properties").is_some_and(|window| {
            find(&window, &|label: &gtk::Label| label.text() == expected).is_some()
        })
    };
    ui.run(Command::Properties);
    wait_for("the folder's details", || shown("2 items"));
    find_window("Properties").unwrap().destroy();

    pane.selection().select_item(1, true);
    ui.run(Command::Properties);
    wait_for("the file's details", || shown("4.9 KiB (5000 bytes)"));
    screenshot(&find_window("Properties").unwrap(), "properties.png");
    find_window("Properties").unwrap().destroy();
    ui.screenshot("main.png");

    pane.selection().select_all();
    ui.run(Command::Properties);
    assert!(find_window("Properties").is_none(), "one item at a time");
    ui.window.destroy();
}

#[gtk::test]
#[ignore = "needs a display"]
fn several_items_are_renamed_only_as_previewed() {
    let (tmp, a, _) = folders();
    fs::write(a.join("three.txt"), "3").unwrap();
    fs::write(a.join("1 .txt"), "in the way").unwrap();
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let pane = ui.panes.active_pane();
    ui.go(&pane, &a);
    for position in 1..4 {
        pane.selection().select_item(position, false);
    }
    ui.run(Command::Rename);

    let dialog = find_window("Rename 3 items").expect("the batch window");
    let shows = |text: &str| find(&dialog, &|l: &gtk::Label| l.text() == text).is_some();
    let button = || {
        find(&dialog, &|b: &gtk::Button| {
            b.label().as_deref() == Some("Rename")
        })
        .unwrap()
    };
    wait_for("the folder to be read", || shows("No name changes."));
    assert!(!button().is_sensitive());

    let kind = find(&dialog, &|_: &gtk::DropDown| true).unwrap();
    kind.set_selected(1);
    wait_for("the template", || {
        find(&dialog, &|e: &gtk::Entry| e.text() == "{name} {n}").is_some()
    });
    let template = find(&dialog, &|e: &gtk::Entry| e.text() == "{name} {n}").unwrap();
    template.set_text("{n} ");
    wait_for("the collision", || {
        shows("the name is already used in this folder")
    });
    assert!(!button().is_sensitive());
    screenshot(&dialog, "batch-rename-problem.png");

    template.set_text("item {n}");
    wait_for("the preview", || shows("→ item 3.txt"));
    screenshot(&dialog, "batch-rename.png");
    assert!(a.join("one.txt").exists(), "a preview changes nothing");
    button().emit_clicked();
    // Selected when the job is over and the folder was read again.
    let renamed = ["item 1.txt", "item 2.txt", "item 3.txt"].map(|name| a.join(name));
    wait_for("the renamed files", || {
        pane.selected_paths() == renamed.clone().into()
    });
    // In list order: one, three, two.
    assert_eq!(fs::read_to_string(a.join("item 2.txt")).unwrap(), "3");
    assert_eq!(fs::read_to_string(a.join("item 3.txt")).unwrap(), "22");
    assert_eq!(fs::read_to_string(a.join("1 .txt")).unwrap(), "in the way");
}

#[gtk::test]
#[ignore = "needs a display"]
fn comparing_shows_differences_and_reads_contents_on_request() {
    let (tmp, a, b) = folders();
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let pane = |side: usize| ui.panes.sides[side].current();
    ui.go(&pane(0), &a);
    ui.go(&pane(1), &a);
    ui.run(Command::Compare);
    let window = || find_window("Compare folders");
    assert!(window().is_none(), "a folder is not compared with itself");

    // Same size and date, but another content.
    fs::write(b.join("one.txt"), "X").unwrap();
    let date = fs::metadata(a.join("one.txt")).unwrap().modified().unwrap();
    let file = fs::File::options().write(true).open(b.join("one.txt"));
    file.unwrap().set_modified(date).unwrap();
    fs::copy(a.join("two.txt"), b.join("two.txt")).unwrap();
    fs::write(b.join("new.txt"), "").unwrap();
    ui.go(&pane(1), &b);
    ui.run(Command::Compare);

    let dialog = window().expect("the comparison");
    let shows = |text: &str| find(&dialog, &|l: &gtk::Label| l.text() == text).is_some();
    wait_for("the listing", || {
        shows("Same size and date") && shows("Only right")
    });
    assert!(shows("1 different, 0 with the same content, 2 not known"));
    let read = find(&dialog, &|b: &gtk::Button| {
        b.label().as_deref() == Some("Compare contents")
    });
    read.unwrap().emit_clicked();
    wait_for("the contents", || {
        shows("Different content") && shows("Same content")
    });
    assert!(shows("2 different, 1 with the same content, 0 not known"));
    screenshot(&dialog, "compare.png");

    let only = find(&dialog, &|_: &gtk::CheckButton| true).unwrap();
    only.set_active(true);
    wait_for("the filter", || {
        !shows("Same content") && shows("Only right")
    });
    dialog.close();
    wait_for("closing", || window().is_none());
    ui.screenshot("main-compare.png");
}

#[gtk::test]
#[ignore = "needs a display"]
fn archives_are_created_shown_and_extracted() {
    let (tmp, a, b) = folders();
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let (left, right) = (ui.panes.sides[0].current(), ui.panes.sides[1].current());
    ui.go(&left, &a);
    ui.go(&right, &b);
    let press = |window: &gtk::Window, label: &str| {
        let button = find(window, &|b: &gtk::Button| {
            b.label().as_deref() == Some(label)
        });
        let button = button.unwrap();
        assert!(button.is_sensitive(), "{label}");
        button.emit_clicked();
    };

    left.selection().select_all();
    ui.run(Command::CreateArchive);
    let dialog = find_window("Create ZIP archive").expect("the name dialog");
    screenshot(&dialog, "create-archive.png");
    press(&dialog, "Create");
    let made = b.join("alpha.zip");
    wait_for("the archive", || {
        right.selected_paths() == [made.clone()].into()
    });

    ui.run(Command::SwitchPane);
    ui.go(&left, &b);
    ui.go(&right, &b);
    right.selection().select_item(0, true);
    ui.run(Command::Extract);
    let dialog = find_window("Extract archive").expect("the archive window");
    let shows = |text: &str| find(&dialog, &|l: &gtk::Label| l.text() == text).is_some();
    wait_for("the contents", || {
        shows("2 entries, 3 B extracted") && shows("two.txt")
    });
    screenshot(&dialog, "extract.png");
    press(&dialog, "Extract");
    wait_for("the new folder", || {
        right.selected_paths() == [b.join("alpha")].into()
    });
    assert_eq!(fs::read_to_string(b.join("alpha/two.txt")).unwrap(), "22");

    // Not an archive: explained, and it cannot be extracted.
    fs::write(b.join("0.7z"), b"7z\xbc\xaf\x27\x1c").unwrap();
    wait_for("the other file", || right.selection().n_items() == 3);
    let position = (0..3).find(|&position| {
        right.selection().select_item(position, true);
        right.selected_paths() == [b.join("0.7z")].into()
    });
    assert!(position.is_some());
    ui.run(Command::Extract);
    let dialog = find_window("Extract archive").expect("the archive window");
    wait_for("the reason", || {
        find(&dialog, &|l: &gtk::Label| {
            l.text().contains("7z archives are not supported")
        })
        .is_some()
    });
    let extract = find(&dialog, &|b: &gtk::Button| {
        b.label().as_deref() == Some("Extract")
    });
    assert!(!extract.unwrap().is_sensitive());
    screenshot(&dialog, "extract-unsupported.png");
    dialog.close();
    let menu = find(&ui.window, &|b: &gtk::MenuButton| {
        b.has_css_class("ff-archive")
    })
    .unwrap();
    menu.popup();
    wait_for("the menu", || {
        ui.panes.active_pane().widget().is_mapped() && menu.is_active()
    });
    ui.screenshot("main-archive.png");
    menu.popdown();
}

/// Settings for a real `sshd` that ssh runs directly, without a network,
/// and that is already trusted. `None` if there is no sshd here.
fn test_server(dir: &Path) -> Option<ferrofiles::remote::SshOptions> {
    if !Path::new("/usr/bin/sshd").exists() {
        return None;
    }
    let path = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    for key in ["host", "user"] {
        let status = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f", &path(key)])
            .status();
        assert!(status.unwrap().success());
    }
    let key = fs::read_to_string(path("host.pub")).unwrap();
    fs::write(path("known"), format!("test-server {key}")).unwrap();
    let config = format!(
        "HostKey {}\nAuthorizedKeysFile {}\nPidFile none\nStrictModes no\nUsePAM no\n\
         Subsystem sftp internal-sftp\n",
        path("host"),
        path("user.pub")
    );
    fs::write(path("sshd_config"), config).unwrap();
    let mut arguments: Vec<std::ffi::OsString> = vec!["-F".into(), "none".into()];
    for option in [
        format!("ProxyCommand=/usr/bin/sshd -i -f {}", path("sshd_config")),
        format!("UserKnownHostsFile={}", path("known")),
        format!("IdentityFile={}", path("user")),
        "IdentitiesOnly=yes".into(),
        "IdentityAgent=none".into(),
    ] {
        arguments.extend(["-o".into(), option.into()]);
    }
    Some(ferrofiles::remote::SshOptions {
        askpass: "/bin/false".into(),
        arguments,
    })
}

#[gtk::test]
#[ignore = "needs a display"]
fn files_travel_to_and_from_a_server() {
    let (tmp, a, b) = folders();
    let keys = tmp.path().join("keys");
    fs::create_dir(&keys).unwrap();
    let Some(options) = test_server(&keys) else {
        eprintln!("skipped: no sshd");
        return;
    };
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let pane = ui.panes.active_pane();
    ui.go(&pane, &a);
    super::server::show(Some(ui.window.upcast_ref()), &ui.panes, options);
    let window = find_window("Files on a server").expect("the server window");
    let button = |label: &str| {
        find(&window, &|b: &gtk::Button| {
            b.label().as_deref() == Some(label)
        })
        .unwrap()
    };
    let shows = |text: &str| find(&window, &|l: &gtk::Label| l.text().contains(text)).is_some();
    let address: gtk::Entry = find(&window, &|_| true).unwrap();
    assert!(!button("Download").is_sensitive());

    address.set_text("not a server");
    button("Connect").emit_clicked();
    assert!(shows("Write the server as"));
    address.set_text("test-server");
    button("Connect").emit_clicked();
    wait_for("the connection", || {
        find(&window, &|b: &gtk::Button| {
            b.label().as_deref() == Some("Disconnect")
        })
        .is_some()
    });

    // From the home folder to the one of the test, like a user would: up to
    // the root, then down.
    let up = find(&window, &|b: &gtk::Button| {
        b.icon_name().as_deref() == Some("go-up-symbolic")
    })
    .unwrap();
    while up.is_sensitive() {
        up.emit_clicked();
        wait_for("the parent folder", || button("Disconnect").is_sensitive());
    }
    let view: gtk::ColumnView = find(&window, &|_| true).unwrap();
    let files = view.model().and_downcast::<gtk::MultiSelection>().unwrap();
    let position = |name: &str| {
        (0..files.n_items()).find(|&position| {
            let item = files.item(position).and_downcast::<glib::BoxedAnyObject>();
            let item = item.unwrap();
            let entry = item.borrow::<ferrofiles::remote::RemoteEntry>();
            entry.path.display_name() == name
        })
    };
    for part in b.iter().skip(1) {
        let name = part.to_str().unwrap();
        let place = position(name).unwrap_or_else(|| panic!("{name} is not listed"));
        view.emit_by_name::<()>("activate", &[&place]);
        wait_for("the folder", || button("Disconnect").is_sensitive());
    }
    assert!(shows(b.to_str().unwrap()));

    pane.selection().select_all();
    // The window notices the new selection when it is used again.
    up.grab_focus();
    window.notify("is-active");
    button("Upload").emit_clicked();
    wait_for("the upload", || shows("Uploaded 2 of 2 items."));
    assert_eq!(fs::read_to_string(b.join("two.txt")).unwrap(), "22");

    fs::remove_file(a.join("one.txt")).unwrap();
    files.select_item(position("one.txt").unwrap(), true);
    screenshot(&window, "server.png");
    button("Download").emit_clicked();
    wait_for("the download", || {
        shows("Downloaded 1 of 1 item.") && pane.selected_paths() == [a.join("one.txt")].into()
    });
    button("Download").emit_clicked();
    wait_for("the refusal", || shows("already exists"));
    button("Disconnect").emit_clicked();
    assert!(!button("Upload").is_sensitive());
    window.destroy();
}

#[gtk::test]
#[ignore = "needs a display"]
fn unknown_servers_and_passphrases_are_asked_about() {
    let (tmp, _, _) = folders();
    let keys = tmp.path().join("keys");
    fs::create_dir(&keys).unwrap();
    let binary = std::env::var_os("FERROFILES_BINARY");
    let (Some(mut options), Some(binary)) = (test_server(&keys), binary) else {
        eprintln!("skipped: no sshd, or not run by scripts/ui-tests.sh");
        return;
    };
    options.askpass = binary.into();
    fs::remove_file(keys.join("known")).unwrap();
    let status = std::process::Command::new("ssh-keygen")
        .args(["-q", "-p", "-P", "", "-N", "open sesame", "-f"])
        .arg(keys.join("user"))
        .stdout(std::process::Stdio::null())
        .status();
    assert!(status.unwrap().success());

    let ui = TestWindow::open(&tmp.path().join("settings"));
    super::server::show(Some(ui.window.upcast_ref()), &ui.panes, options);
    let window = find_window("Files on a server").unwrap();
    let press = |window: &gtk::Window, label: &str| {
        let button = find(window, &|b: &gtk::Button| {
            b.label().as_deref() == Some(label)
        });
        button.expect(label).emit_clicked();
    };
    let shows = |window: &gtk::Window, text: &str| {
        find(window, &|l: &gtk::Label| l.text().contains(text)).is_some()
    };
    let address: gtk::Entry = find(&window, &|_| true).unwrap();
    address.set_text("test-server");

    // Closing the question means no.
    press(&window, "Connect");
    wait_for("the question", || find_window("Unknown server").is_some());
    let question = find_window("Unknown server").unwrap();
    wait_for("its text", || shows(&question, "SHA256:"));
    screenshot(&question, "trust.png");
    question.close();
    wait_for("the refusal", || shows(&window, "key was not accepted"));
    assert!(!keys.join("known").exists());

    // Cancelling the attempt also closes the question.
    press(&window, "Connect");
    wait_for("the question", || find_window("Unknown server").is_some());
    press(&window, "Cancel");
    wait_for("the end", || {
        find_window("Unknown server").is_none() && shows(&window, "Cancelled")
    });

    press(&window, "Connect");
    wait_for("the question", || find_window("Unknown server").is_some());
    press(&find_window("Unknown server").unwrap(), "Trust and Connect");
    wait_for("the passphrase", || find_window("Log in").is_some());
    let login = find_window("Log in").unwrap();
    wait_for("its text", || shows(&login, "passphrase"));
    screenshot(&login, "login.png");
    let field: gtk::PasswordEntry = find(&login, &|_| true).unwrap();
    field.set_text("open sesame");
    press(&login, "Log In");
    wait_for("the connection", || {
        find(&window, &|b: &gtk::Button| {
            b.label().as_deref() == Some("Disconnect")
        })
        .is_some()
    });
    window.destroy();
}

fn focused(ui: &TestWindow) -> gtk::Widget {
    gtk::prelude::GtkWindowExt::focus(&ui.window).expect("something has the focus")
}

#[gtk::test]
#[ignore = "needs a display"]
fn every_control_can_be_reached_by_keyboard() {
    let (tmp, a, _) = folders();
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let pane = ui.panes.active_pane();
    ui.go(&pane, &a);
    pane.selection().select_item(0, true);
    pane.focus_list();

    let mut names = Vec::new();
    for _ in 0..60 {
        ui.window.child_focus(gtk::DirectionType::TabBackward);
        let widget = focused(&ui);
        let name = widget.tooltip_text().or_else(|| {
            let field = widget.ancestor(gtk::SearchEntry::static_type())?;
            field.tooltip_text()
        });
        names.extend(name.map(String::from));
    }
    ui.screenshot("focus.png");
    for expected in [
        "Type a path",
        "Show hidden files",
        "Refresh (Ctrl+R)",
        "Type a name",
        "Preferences (Ctrl+,)",
        "Rename the selection (F2)",
        "New tab (Ctrl+T)",
    ] {
        assert!(
            names.iter().any(|name| name.starts_with(expected)),
            "{expected} not reached: {names:?}"
        );
    }

    // Leaving the path field gives the keyboard back to the list.
    // The walk above may have ended in the other pane.
    pane.focus_list();
    assert_eq!(ui.panes.active.get(), 0);
    for leave in ["escape", "enter"] {
        ui.run(Command::EditPath);
        let field = || find(pane.widget(), &|_: &gtk::Entry| true);
        wait_for("the path field", || field().is_some());
        assert!(focused(&ui).is_ancestor(&field().unwrap()));
        if leave == "enter" {
            field().unwrap().emit_activate();
        } else {
            let pencil: gtk::ToggleButton = find(pane.widget(), &|_| true).unwrap();
            pencil.set_active(false);
        }
        let list: gtk::ColumnView = find(pane.widget(), &|_| true).unwrap();
        assert!(focused(&ui).is_ancestor(&list), "after {leave}");
    }
    ui.window.destroy();
}

#[gtk::test]
#[ignore = "needs a display"]
fn controls_without_text_have_accessible_names() {
    fn check(widget: &gtk::Widget, checked: &mut usize) {
        let class = widget.type_().name();
        // What GTK builds inside its own controls is not ours to name.
        let ours = !class.contains("WindowControls") && !widget.is::<gtk::DropDown>();
        let icon_only = widget
            .downcast_ref::<gtk::Button>()
            .is_some_and(|button| button.icon_name().is_some());
        if icon_only
            || widget.is::<gtk::SearchEntry>()
            || widget.is::<gtk::Entry>()
            || widget.is::<gtk::ColumnView>()
            || widget.is::<gtk::ProgressBar>()
        {
            *checked += 1;
            // SAFETY: a plain query on a live widget, on the GTK thread.
            let has_label = unsafe {
                gtk::ffi::gtk_test_accessible_has_property(
                    widget.upcast_ref::<gtk::Accessible>().as_ptr(),
                    gtk::ffi::GTK_ACCESSIBLE_PROPERTY_LABEL,
                ) != glib::ffi::GFALSE
            };
            assert!(has_label, "{class} {:?} has no name", widget.tooltip_text());
        }
        let mut child = widget.first_child().filter(|_| ours);
        while let Some(widget) = child {
            check(&widget, checked);
            child = widget.next_sibling();
        }
    }
    let (tmp, _, _) = folders();
    let ui = TestWindow::open(&tmp.path().join("settings"));
    let mut checked = 0;
    check(ui.window.upcast_ref(), &mut checked);
    assert!(checked > 15, "only {checked} controls found");
    ui.window.destroy();
}

/// Not a pass/fail test: prints how the window copes with large folders.
#[gtk::test]
#[ignore = "measurement; needs a display"]
fn measure_large_folders() {
    let memory = || -> u64 {
        let status = fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find(|line| line.starts_with("VmRSS"));
        let number = line.unwrap().split_whitespace().nth(1).unwrap();
        number.parse::<u64>().unwrap() / 1024
    };
    // Runs the main loop until `done`, noting the longest time in which the
    // window could not react.
    let watch = |done: &dyn Fn() -> bool| {
        let context = glib::MainContext::default();
        let start = Instant::now();
        let mut longest = Duration::ZERO;
        let mut finished = None;
        // Include drawing the result.
        while finished.is_none_or(|at: Instant| at.elapsed() < Duration::from_millis(150)) {
            let step = Instant::now();
            if !context.iteration(false) {
                std::thread::sleep(Duration::from_micros(200));
            }
            longest = longest.max(step.elapsed());
            if finished.is_none() && done() {
                finished = Some(Instant::now());
            }
            assert!(start.elapsed() < Duration::from_secs(60));
        }
        (finished.unwrap() - start, longest)
    };

    for count in [1_000, 10_000, 100_000] {
        let tmp = TempDir::new().unwrap();
        let (many, empty) = (tmp.path().join("many"), tmp.path().join("empty"));
        fs::create_dir(&many).unwrap();
        fs::create_dir(&empty).unwrap();
        for index in 0..count {
            let name = format!("file {:06}.txt", index * 7919 % count);
            fs::write(many.join(name), "x".repeat(index % 50)).unwrap();
        }
        let ui = TestWindow::open(&tmp.path().join("settings"));
        let pane = ui.panes.active_pane();
        ui.go(&pane, &empty);
        let report = |what: &str, (total, longest): (Duration, Duration)| {
            println!(
                "{count:>6} {what:<22} total {:>7.1} ms, blocked {:>7.1} ms, {:>4} MiB",
                total.as_secs_f64() * 1e3,
                longest.as_secs_f64() * 1e3,
                memory()
            );
        };
        let step = |what: &str, act: &dyn Fn(), done: &dyn Fn() -> bool| {
            let begin = Instant::now();
            act();
            let acted = begin.elapsed();
            let (total, longest) = watch(done);
            report(what, (acted + total, longest.max(acted)));
        };

        let shown = |n: usize| {
            let pane = pane.clone();
            move || pane.selection().n_items() as usize == n
        };
        step("open", &|| pane.navigate(many.clone()), &shown(count));
        step(
            "select all",
            &|| {
                pane.selection().select_all();
            },
            &|| true,
        );
        step(
            "one more file",
            &|| fs::write(many.join("new"), "").unwrap(),
            &shown(count + 1),
        );
        step(
            "clear selection",
            &|| {
                pane.selection().unselect_all();
            },
            &|| true,
        );
        step("reload", &|| pane.reload(), &|| true);
        let list: gtk::ColumnView = find(pane.widget(), &|_| true).unwrap();
        let size = list
            .columns()
            .item(1)
            .and_downcast::<gtk::ColumnViewColumn>();
        step(
            "sort by size",
            &|| {
                list.sort_by_column(size.as_ref(), gtk::SortType::Descending);
            },
            &|| true,
        );
        step("leave", &|| pane.navigate(empty.clone()), &shown(0));
        ui.window.destroy();
    }
}
