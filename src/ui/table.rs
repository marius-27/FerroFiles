//! Read-only tables of plain values, as used by the tool windows.

use gtk::prelude::*;
use gtk::{gio, glib};

/// A table of the [`glib::BoxedAnyObject`]s in `rows`, only to look at.
pub fn new(
    rows: &gio::ListStore,
    name: &str,
    columns: &[gtk::ColumnViewColumn],
) -> gtk::ColumnView {
    let selection = gtk::NoSelection::new(Some(rows.clone()));
    with_selection(&selection, name, columns)
}

pub fn with_selection(
    rows: &impl IsA<gtk::SelectionModel>,
    name: &str,
    columns: &[gtk::ColumnViewColumn],
) -> gtk::ColumnView {
    let view = gtk::ColumnView::new(Some(rows.clone()));
    view.add_css_class("ff-preview");
    super::set_accessible_name(&view, name);
    for column in columns {
        view.append_column(column);
    }
    view
}

/// Replaces all rows.
pub fn fill<T: 'static>(rows: &gio::ListStore, values: impl Iterator<Item = T>) {
    let values: Vec<glib::BoxedAnyObject> = values.map(glib::BoxedAnyObject::new).collect();
    rows.splice(0, rows.n_items(), &values);
}

/// A column showing `text` of each `T`; without a `width` it takes the
/// space that is left.
pub fn column<T: 'static>(
    title: &str,
    width: Option<i32>,
    text: impl Fn(&T) -> String + 'static,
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
            let text = text(&row.borrow::<T>());
            label.set_text(&text);
            label.set_tooltip_text(Some(&text));
        }
    });
    let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
    column.set_resizable(true);
    match width {
        Some(width) => column.set_fixed_width(width),
        None => column.set_expand(true),
    }
    column
}
