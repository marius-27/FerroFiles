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
    let dialog = || {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|window| window.downcast::<gtk::Window>().ok())
            .find(|window| window.title().as_deref() == Some("Preferences"))
    };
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
