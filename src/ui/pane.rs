use std::cell::RefCell;
use std::path::{Path, PathBuf};

use ferrofiles::format::selection_summary;
use ferrofiles::fs::{FsError, list_dir};
use ferrofiles::model::FileEntry;
use gtk::gio;
use gtk::prelude::*;

use super::entry_display;
use super::file_object::FileObject;
use super::path_bar::PathBar;

/// One file panel: breadcrumb on top, folder contents below.
/// Each pane keeps its own folder and state.
pub struct FilePane {
    root: gtk::Box,
    path_bar: PathBar,
    store: gio::ListStore,
    /// Selection belongs to the pane: each pane has its own.
    selection: gtk::MultiSelection,
    dir: RefCell<PathBuf>,
    /// Pages: "list", "empty", "error", "loading".
    stack: gtk::Stack,
    error_title: gtk::Label,
    error_detail: gtk::Label,
    /// Shown under the list when some entries could not be read.
    warning: gtk::Label,
}

impl FilePane {
    pub fn new(dir: &Path) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("ff-pane");

        let path_bar = PathBar::new();
        root.append(path_bar.widget());

        let store = gio::ListStore::new::<FileObject>();
        // Click selects one entry, Ctrl+click toggles, Shift+click selects a range.
        let selection = gtk::MultiSelection::new(Some(store.clone()));
        let column_view = file_columns(&selection);

        let list = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&column_view)
            .build();

        let (empty, _, _) = status_page("folder-open-symbolic", "This folder is empty");
        let (error, error_title, error_detail) = status_page("dialog-error-symbolic", "");
        error.add_css_class("ff-error");
        // Loading is synchronous for now; this page becomes visible once
        // directories are read in the background.
        let (loading, _, _) = status_page("content-loading-symbolic", "Loading…");

        let stack = gtk::Stack::builder().vexpand(true).build();
        stack.add_named(&list, Some("list"));
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&error, Some("error"));
        stack.add_named(&loading, Some("loading"));
        root.append(&stack);

        let warning = gtk::Label::builder()
            .xalign(0.0)
            .visible(false)
            .wrap(true)
            .build();
        warning.add_css_class("ff-warning");
        root.append(&warning);

        let pane = Self {
            root,
            path_bar,
            store,
            selection,
            dir: RefCell::new(PathBuf::new()),
            stack,
            error_title,
            error_detail,
            warning,
        };
        pane.show_dir(dir);
        pane
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.borrow().clone()
    }

    pub fn selection(&self) -> &gtk::MultiSelection {
        &self.selection
    }

    /// "N items" or "X of N selected (size)" for the status bar.
    pub fn summary(&self) -> String {
        let total = self.store.n_items();
        let mut selected = 0;
        let mut bytes = 0u64;
        for position in 0..total {
            if !self.selection.is_selected(position) {
                continue;
            }
            selected += 1;
            if let Some(object) = self.store.item(position).and_downcast::<FileObject>() {
                bytes = bytes.saturating_add(object.entry().size.unwrap_or(0));
            }
        }
        selection_summary(selected, total, bytes)
    }

    pub fn set_active(&self, active: bool) {
        if active {
            self.root.add_css_class("active");
        } else {
            self.root.remove_css_class("active");
        }
    }

    fn show_dir(&self, dir: &Path) {
        self.path_bar.set_path(dir);
        *self.dir.borrow_mut() = dir.to_path_buf();
        self.stack.set_visible_child_name("loading");
        self.warning.set_visible(false);

        let listing = match list_dir(dir) {
            Ok(listing) => listing,
            Err(err) => {
                self.store.remove_all();
                self.show_error(&err);
                return;
            }
        };

        if !listing.errors.is_empty() {
            let count = listing.errors.len();
            let noun = if count == 1 { "item" } else { "items" };
            self.warning
                .set_text(&format!("{count} {noun} could not be read"));
            let details: Vec<String> = listing.errors.iter().map(ToString::to_string).collect();
            self.warning.set_tooltip_text(Some(&details.join("\n")));
            self.warning.set_visible(true);
        }

        let mut entries = listing.entries;
        // Hidden files get a toggle later; until then they are not shown.
        entries.retain(|entry| !entry.hidden);
        // Simple default order until configurable sorting exists:
        // folders first, then by name.
        entries.sort_by(|a, b| {
            b.leads_to_dir().cmp(&a.leads_to_dir()).then_with(|| {
                a.display_name()
                    .to_lowercase()
                    .cmp(&b.display_name().to_lowercase())
            })
        });

        let objects: Vec<FileObject> = entries.into_iter().map(FileObject::new).collect();
        self.store.splice(0, self.store.n_items(), &objects);
        self.stack
            .set_visible_child_name(if objects.is_empty() { "empty" } else { "list" });
    }

    fn show_error(&self, err: &FsError) {
        let title = match err {
            FsError::NotFound { .. } => "Folder not found",
            FsError::PermissionDenied { .. } => "Access denied",
            FsError::NotADirectory { .. } => "Not a folder",
            FsError::Io { .. } => "Cannot open folder",
        };
        self.error_title.set_text(title);
        self.error_detail.set_text(&err.to_string());
        self.error_detail.set_visible(true);
        self.stack.set_visible_child_name("error");
    }
}

/// Centered icon, title and optional detail line.
fn status_page(icon: &str, title: &str) -> (gtk::Box, gtk::Label, gtk::Label) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.set_valign(gtk::Align::Center);
    page.set_halign(gtk::Align::Center);
    page.add_css_class("ff-status-page");

    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(48);
    let title = gtk::Label::new(Some(title));
    title.add_css_class("ff-status-title");
    let detail = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .visible(false)
        .build();

    page.append(&image);
    page.append(&title);
    page.append(&detail);
    (page, title, detail)
}

fn file_columns(selection: &impl IsA<gtk::SelectionModel>) -> gtk::ColumnView {
    let view = gtk::ColumnView::new(Some(selection.clone()));
    view.add_css_class("ff-file-list");
    view.set_vexpand(true);

    let name = gtk::ColumnViewColumn::new(Some("Name"), Some(name_factory()));
    name.set_expand(true);
    view.append_column(&name);

    // Fixed starting widths keep the date visible; the user can resize them.
    for (title, width, text) in [
        (
            "Size",
            100,
            entry_display::size_label as fn(&FileEntry) -> String,
        ),
        ("Type", 150, entry_display::type_label),
        ("Modified", 170, entry_display::modified_label),
    ] {
        let column = gtk::ColumnViewColumn::new(Some(title), Some(label_factory(text)));
        column.set_resizable(true);
        column.set_fixed_width(width);
        view.append_column(&column);
    }

    view
}

/// Name cell: file icon followed by the name.
fn name_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let cell = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let icon = gtk::Image::new();
        icon.set_pixel_size(20);
        let label = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        cell.append(&icon);
        cell.append(&label);
        item.set_child(Some(&cell));
    });
    factory.connect_bind(|_, item| {
        let Some((entry, cell)) = bound::<gtk::Box>(item) else {
            return;
        };
        if let Some(icon) = cell.first_child().and_downcast::<gtk::Image>() {
            icon.set_from_gicon(&entry_display::icon(entry.entry()));
        }
        if let Some(label) = cell.last_child().and_downcast::<gtk::Label>() {
            label.set_text(&entry.entry().display_name());
        }
    });
    factory
}

/// Plain text cell filled by `text`.
fn label_factory(text: fn(&FileEntry) -> String) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            let label = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            label.add_css_class("ff-cell");
            item.set_child(Some(&label));
        }
    });
    factory.connect_bind(move |_, item| {
        if let Some((entry, label)) = bound::<gtk::Label>(item) {
            label.set_text(&text(entry.entry()));
        }
    });
    factory
}

/// The file object and the cell widget of a list item being bound.
fn bound<W: IsA<gtk::Widget>>(item: &gtk::glib::Object) -> Option<(FileObject, W)> {
    let item = item.downcast_ref::<gtk::ListItem>()?;
    Some((item.item().and_downcast()?, item.child().and_downcast()?))
}
