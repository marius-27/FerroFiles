//! The Properties window: details of one entry, read-only.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ferrofiles::format::{format_size, permission_words, permissions};
use ferrofiles::fs::{Details, read_details};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use super::entry_display;

pub fn show(parent: Option<&gtk::Window>, path: PathBuf) {
    let name = path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let window = gtk::Window::builder()
        .title("Properties")
        .modal(true)
        .resizable(false)
        .default_width(460)
        .build();
    window.set_transient_for(parent);
    window.add_css_class("ff-dialog");

    let heading = gtk::Label::builder()
        .label(&name)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .width_chars(30)
        .max_width_chars(50)
        .build();
    heading.add_css_class("ff-dialog-title");
    let grid = gtk::Grid::builder()
        .row_spacing(8)
        .column_spacing(18)
        .build();
    let close = gtk::Button::with_label("Close");
    close.set_halign(gtk::Align::End);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&heading);
    content.append(&grid);
    content.append(&close);
    window.set_child(Some(&content));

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

    let weak = grid.downgrade();
    glib::spawn_future_local(async move {
        let worker_path = path.clone();
        let result = gio::spawn_blocking(move || read_details(&worker_path)).await;
        let Some(grid) = weak.upgrade() else { return };
        let rows = match result {
            Ok(Ok(details)) => rows(&path, &details),
            Ok(Err(error)) => vec![("Error", error.to_string())],
            Err(_) => vec![("Error", "The details could not be read".to_owned())],
        };
        for (index, (title, value)) in rows.into_iter().enumerate() {
            add_row(&grid, index as i32, title, &value);
        }
    });

    window.present();
    close.grab_focus();
}

fn rows(path: &Path, details: &Details) -> Vec<(&'static str, String)> {
    let entry = &details.entry;
    let mut rows = vec![("Type", entry_display::type_label(entry))];
    if let Some(target) = &details.link_target {
        rows.push(("Link to", target.to_string_lossy().into_owned()));
    }
    if let Some(parent) = path.parent() {
        rows.push(("Location", parent.to_string_lossy().into_owned()));
    }
    if let Some(size) = entry.size {
        let text = if size < 1024 {
            format_size(size)
        } else {
            format!("{} ({size} bytes)", format_size(size))
        };
        rows.push(("Size", text));
    }
    if let Some(count) = details.children {
        let noun = if count == 1 { "item" } else { "items" };
        rows.push(("Contains", format!("{count} {noun}")));
    }
    let date = |time: Option<SystemTime>| entry_display::date_label(time);
    rows.push(("Modified", date(entry.modified)));
    rows.push(("Accessed", date(details.accessed)));
    rows.push(("Created", date(details.created)));
    match details.mode {
        Some(mode) => {
            let words = |shift| permission_words(mode >> shift, entry.leads_to_dir());
            rows.push(("Permissions", permissions(mode)));
            rows.push(("Owner", format!("{} — {}", details.owner, words(6))));
            rows.push(("Group", format!("{} — {}", details.group, words(3))));
            rows.push(("Others", words(0)));
        }
        None => {
            rows.push(("Owner", details.owner.clone()));
            rows.push(("Group", details.group.clone()));
        }
    }
    rows
}

fn add_row(grid: &gtk::Grid, row: i32, title: &str, value: &str) {
    let title = gtk::Label::builder()
        .label(title)
        .xalign(1.0)
        .yalign(0.0)
        .build();
    title.add_css_class("ff-property-title");
    // Selectable: the text can be copied and reached with the keyboard.
    let value = gtk::Label::builder()
        .label(value)
        .xalign(0.0)
        .hexpand(true)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .width_chars(30)
        .max_width_chars(42)
        .build();
    value.update_relation(&[gtk::accessible::Relation::LabelledBy(&[title.upcast_ref()])]);
    grid.attach(&title, 0, row, 1, 1);
    grid.attach(&value, 1, row, 1, 1);
}
