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

use super::pane::FilePane;
use super::shortcuts::Command;
use super::window::{self, Panes};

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

struct TestWindow {
    window: gtk::ApplicationWindow,
    panes: Rc<Panes>,
}

impl TestWindow {
    fn open() -> Self {
        super::load_css();
        let app = gtk::Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
        app.register(None::<&gio::Cancellable>).unwrap();
        let (window, panes) = window::create(&app);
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
        let Some(folder) = std::env::var_os("FERROFILES_SHOTS") else {
            return;
        };
        // Let animations and icon loading finish.
        let until = Instant::now() + Duration::from_millis(400);
        wait_for("drawing", || Instant::now() > until);
        let (width, height) = (self.window.width(), self.window.height());
        let snapshot = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(&self.window)).snapshot(
            &snapshot,
            f64::from(width),
            f64::from(height),
        );
        let node = snapshot.to_node().expect("something drawn");
        let texture = self.window.renderer().unwrap().render_texture(node, None);
        texture
            .save_to_png(PathBuf::from(folder).join(name))
            .unwrap();
    }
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
    let ui = TestWindow::open();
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
