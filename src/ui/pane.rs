use std::path::Path;

use ferrofiles::fs::list_dir;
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
}

impl FilePane {
    pub fn new(dir: &Path) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("ff-pane");

        let path_bar = PathBar::new();
        root.append(path_bar.widget());

        let store = gio::ListStore::new::<FileObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let column_view = file_columns(&selection);

        let content = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&column_view)
            .build();
        root.append(&content);

        let pane = Self {
            root,
            path_bar,
            store,
        };
        pane.show_dir(dir);
        pane
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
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

        // Errors get their own view in the next step; for now the list stays empty.
        let mut entries = list_dir(dir).map(|l| l.entries).unwrap_or_default();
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
    }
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
