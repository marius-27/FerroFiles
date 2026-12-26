//! Keeps `session.toml` up to date while the window is used.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use ferrofiles::config::{self, Session, WindowState};
use gtk::glib;
use gtk::prelude::*;

use super::window::Panes;

/// Changes are saved together after this pause, and when the window closes.
const SAVE_DELAY: Duration = Duration::from_secs(2);

struct Saver {
    panes: std::rc::Weak<Panes>,
    window: glib::WeakRef<gtk::ApplicationWindow>,
    path: PathBuf,
    scheduled: Cell<bool>,
    last: RefCell<Option<Session>>,
}

/// Saves the session of `window` from now on.
pub fn track(window: &gtk::ApplicationWindow, panes: &Rc<Panes>, path: PathBuf) {
    let saver = Rc::new(Saver {
        panes: Rc::downgrade(panes),
        window: window.downgrade(),
        path,
        scheduled: Cell::new(false),
        last: RefCell::default(),
    });
    for side in &panes.sides {
        let saver = saver.clone();
        side.connect_changed(move || saver.schedule());
    }
    window.connect_close_request(move |_| {
        saver.save();
        glib::Propagation::Proceed
    });
}

impl Saver {
    fn schedule(self: &Rc<Self>) {
        if self.scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(SAVE_DELAY, move || {
            if let Some(saver) = weak.upgrade() {
                saver.scheduled.set(false);
                saver.save();
            }
        });
    }

    fn save(&self) {
        let (Some(panes), Some(window)) = (self.panes.upgrade(), self.window.upgrade()) else {
            return;
        };
        if !panes.preferences.get().restore_session {
            return;
        }
        let (width, height) = window.default_size();
        let session = Session {
            active_side: panes.active.get(),
            window: WindowState {
                width,
                height,
                maximized: window.is_maximized(),
            },
            sides: panes.sides.iter().map(|side| side.state()).collect(),
        };
        if self.last.borrow().as_ref() == Some(&session) {
            return;
        }
        match config::save_unsynced(&self.path, &session) {
            Ok(()) => *self.last.borrow_mut() = Some(session),
            Err(error) => glib::g_warning!("ferrofiles", "Could not save the session: {error}"),
        }
    }
}
