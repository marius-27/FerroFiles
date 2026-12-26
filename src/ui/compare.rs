//! The window comparing the folders of the two panes. It only reads.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ferrofiles::batch::{ComparedEntry, Comparison, compare_entries, same_content};
use ferrofiles::fs::{DirListing, FsError, list_dir};
use ferrofiles::model::FileEntry;
use ferrofiles::operations::CancelToken;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use super::{entry_display, set_accessible_name};

/// What reading a pair of files showed.
#[derive(Clone)]
enum Content {
    Same,
    Different,
    Error(String),
}

#[derive(Clone)]
struct Row {
    entry: ComparedEntry,
    content: Option<Content>,
}

impl Row {
    fn text(&self) -> String {
        match (&self.content, self.entry.result) {
            (Some(Content::Same), _) => "Same content".into(),
            (Some(Content::Different), _) => "Different content".into(),
            (Some(Content::Error(error)), _) => format!("Not compared: {error}"),
            (None, Comparison::OnlyLeft) => "Only left".into(),
            (None, Comparison::OnlyRight) => "Only right".into(),
            (None, Comparison::DifferentKind) => "Different types".into(),
            (None, Comparison::DifferentSize) => "Different sizes".into(),
            (None, Comparison::SameSize { same_date: true }) => "Same size and date".into(),
            (None, Comparison::SameSize { same_date: false }) => "Same size, other date".into(),
            (None, Comparison::NotCompared) => {
                let folder = self.entry.left.as_ref().is_some_and(FileEntry::is_dir);
                let what = if folder {
                    "folders"
                } else {
                    "links or special"
                };
                format!("On both sides ({what}, not compared)")
            }
        }
    }

    /// Whether the two sides are known to differ.
    fn differs(&self) -> bool {
        match self.content {
            Some(Content::Same) => false,
            Some(Content::Different) => true,
            _ => !matches!(
                self.entry.result,
                Comparison::SameSize { .. } | Comparison::NotCompared
            ),
        }
    }
}

struct State {
    rows: RefCell<Vec<Row>>,
    shown: gio::ListStore,
    hide_same: gtk::CheckButton,
    status: gtk::Label,
    read: gtk::Button,
    /// Set while contents are being read.
    reading: RefCell<Option<CancelToken>>,
    closed: Cell<bool>,
}

impl State {
    fn refresh(&self) {
        let rows = self.rows.borrow();
        let only_differences = self.hide_same.is_active();
        let shown: Vec<glib::BoxedAnyObject> = rows
            .iter()
            // An error is not "the same", so it stays visible.
            .filter(|row| {
                !only_differences || row.differs() || matches!(row.content, Some(Content::Error(_)))
            })
            .map(|row| glib::BoxedAnyObject::new(row.clone()))
            .collect();
        self.shown.splice(0, self.shown.n_items(), &shown);
        self.read.set_sensitive(!self.unread().is_empty());
        self.status.set_text(&summary(&rows));
    }

    /// Positions of the files that could be the same.
    fn unread(&self) -> Vec<usize> {
        let may_be_same = |row: &Row| {
            row.content.is_none() && matches!(row.entry.result, Comparison::SameSize { .. })
        };
        let rows = self.rows.borrow();
        (0..rows.len()).filter(|&i| may_be_same(&rows[i])).collect()
    }
}

fn summary(rows: &[Row]) -> String {
    let count = |test: &dyn Fn(&Row) -> bool| rows.iter().filter(|row| test(row)).count();
    let differ = count(&Row::differs);
    let same = count(&|row| matches!(row.content, Some(Content::Same)));
    let unknown = rows.len() - differ - same;
    format!("{differ} different, {same} with the same content, {unknown} not known")
}

pub fn show(parent: Option<&gtk::Window>, left: PathBuf, right: PathBuf) {
    let window = gtk::Window::builder()
        .title("Compare folders")
        .modal(true)
        .default_width(900)
        .default_height(600)
        .build();
    window.set_transient_for(parent);
    window.add_css_class("ff-dialog");

    let heading = gtk::Label::builder()
        .label("Compare folders")
        .xalign(0.0)
        .build();
    heading.add_css_class("ff-dialog-title");
    let folder = |side: &str, path: &Path| {
        let label = gtk::Label::builder()
            .label(format!("{side}: {}", path.display()))
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        label.add_css_class("ff-property-title");
        label
    };

    let state = Rc::new(State {
        rows: RefCell::default(),
        shown: gio::ListStore::new::<glib::BoxedAnyObject>(),
        hide_same: gtk::CheckButton::with_label("Only differences"),
        status: gtk::Label::builder()
            .label("Reading the folders…")
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .build(),
        read: gtk::Button::with_label("Compare contents"),
        reading: RefCell::new(None),
        closed: Cell::new(false),
    });
    state.read.set_sensitive(false);
    state.read.set_tooltip_text(Some(
        "Reads the files that have the same size on both sides, byte by byte",
    ));
    let close = gtk::Button::with_label("Close");
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bottom.append(&state.status);
    bottom.append(&state.read);
    bottom.append(&close);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&heading);
    content.append(&folder("Left", &left));
    content.append(&folder("Right", &right));
    content.append(&state.hide_same);
    content.append(
        &gtk::ScrolledWindow::builder()
            .child(&table(&state.shown))
            .vexpand(true)
            .build(),
    );
    content.append(&bottom);
    window.set_child(Some(&content));

    let weak = Rc::downgrade(&state);
    state.hide_same.connect_toggled(move |_| {
        if let Some(state) = weak.upgrade() {
            state.refresh();
        }
    });
    let weak = Rc::downgrade(&state);
    state.read.connect_clicked(move |_| {
        let Some(state) = weak.upgrade() else { return };
        // The same button stops it.
        let running = state.reading.borrow().clone();
        match running {
            Some(cancel) => cancel.cancel(),
            None => read_contents(state),
        }
    });
    let weak = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
        Some(window) if key == gdk::Key::Escape => {
            window.close();
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    window.add_controller(keys);

    let weak = Rc::downgrade(&state);
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || (list_dir(&left), list_dir(&right))).await;
        let Some(state) = weak.upgrade() else { return };
        match result {
            Ok((Ok(left), Ok(right))) => {
                let compared = compare_entries(&left.entries, &right.entries);
                let row = |entry| Row {
                    entry,
                    content: None,
                };
                state.rows.replace(compared.into_iter().map(row).collect());
                state.refresh();
                show_unlisted(&state, &left, &right);
            }
            Ok((Err(error), _) | (_, Err(error))) => state.status.set_text(&error.to_string()),
            Err(_) => state.status.set_text("The folders could not be read."),
        }
    });

    window.present();
    close.grab_focus();
    // The window owns the state; closing it also stops the reading.
    window.connect_destroy(move |_| {
        state.closed.set(true);
        if let Some(cancel) = state.reading.borrow().as_ref() {
            cancel.cancel();
        }
    });
}

/// An entry missing from a listing must not pass for a missing file.
fn show_unlisted(state: &State, left: &DirListing, right: &DirListing) {
    let mut errors = left.errors.iter().chain(&right.errors);
    if let Some(first) = errors.next() {
        let text = format!(
            "{}. {} could not be read: {first}",
            state.status.text(),
            1 + errors.count()
        );
        state.status.set_text(&text);
    }
}

/// Compares the files that could be the same, one pair after the other.
fn read_contents(state: Rc<State>) {
    let cancel = CancelToken::new();
    state.reading.replace(Some(cancel.clone()));
    state.read.set_label("Stop");
    glib::spawn_future_local(async move {
        let pairs = state.unread();
        let total = pairs.len();
        for (done, position) in pairs.into_iter().enumerate() {
            let paths = {
                let rows = state.rows.borrow();
                let path = |entry: &Option<FileEntry>| entry.as_ref().map(|e| e.path.clone());
                let entry = &rows[position].entry;
                path(&entry.left).zip(path(&entry.right))
            };
            let Some((left, right)) = paths else { continue };
            state
                .status
                .set_text(&format!("Comparing contents: {done} of {total} files"));
            let token = cancel.clone();
            let result = gio::spawn_blocking(move || same_content(&left, &right, &token)).await;
            if cancel.is_cancelled() || state.closed.get() {
                break;
            }
            state.rows.borrow_mut()[position].content = Some(match result {
                Ok(Ok(Some(true))) => Content::Same,
                Ok(Ok(Some(false))) => Content::Different,
                Ok(Ok(None)) => break,
                Ok(Err(error)) => Content::Error(FsError::to_string(&error)),
                Err(_) => Content::Error("the files could not be read".into()),
            });
        }
        state.reading.replace(None);
        state.read.set_label("Compare contents");
        state.refresh();
    });
}

fn table(rows: &gio::ListStore) -> gtk::ColumnView {
    let view = gtk::ColumnView::new(Some(gtk::NoSelection::new(Some(rows.clone()))));
    view.add_css_class("ff-preview");
    set_accessible_name(&view, "Compared entries");
    let side = |entry: &Option<FileEntry>| match entry {
        Some(entry) if entry.is_dir() => "Folder".to_owned(),
        Some(entry) => format!(
            "{}, {}",
            entry_display::size_label(entry),
            entry_display::modified_label(entry)
        ),
        None => "—".to_owned(),
    };
    let name = |row: &Row| row.entry.name.to_string_lossy().into_owned();
    view.append_column(&column("Name", true, name));
    view.append_column(&column("Left", false, move |row| side(&row.entry.left)));
    view.append_column(&column("Right", false, move |row| side(&row.entry.right)));
    view.append_column(&column("Result", true, Row::text));
    view
}

fn column(
    title: &str,
    expand: bool,
    text: impl Fn(&Row) -> String + 'static,
) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        if let Some(item) = object.downcast_ref::<gtk::ListItem>() {
            let label = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            item.set_child(Some(&label));
        }
    });
    factory.connect_bind(move |_, object| {
        let Some(item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let label = item.child().and_downcast::<gtk::Label>();
        let row = item.item().and_downcast::<glib::BoxedAnyObject>();
        if let (Some(label), Some(row)) = (label, row) {
            let text = text(&row.borrow::<Row>());
            label.set_text(&text);
            label.set_tooltip_text(Some(&text));
        }
    });
    let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
    column.set_resizable(true);
    if expand {
        column.set_expand(true);
    } else {
        column.set_fixed_width(210);
    }
    column
}
