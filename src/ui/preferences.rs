//! The Preferences window. Changes apply and are saved immediately.

use std::rc::Rc;

use ferrofiles::config::Preferences;
use ferrofiles::model::{SortDirection, SortKey};
use gtk::prelude::*;
use gtk::{gdk, glib};

const SORT_KEYS: [(SortKey, &str); 4] = [
    (SortKey::Name, "Name"),
    (SortKey::Size, "Size"),
    (SortKey::Type, "Type"),
    (SortKey::Modified, "Modified"),
];

/// Shows the window; `on_change` gets the new preferences after each change.
pub fn show(
    parent: Option<&gtk::Window>,
    current: Preferences,
    on_change: impl Fn(Preferences) + 'static,
) {
    let window = gtk::Window::builder()
        .title("Preferences")
        .modal(true)
        .resizable(false)
        .default_width(420)
        .build();
    window.set_transient_for(parent);
    window.add_css_class("ff-dialog");

    let restore = gtk::Switch::builder()
        .active(current.restore_session)
        .build();
    let hidden = gtk::Switch::builder()
        .active(current.new_tabs.show_hidden)
        .build();
    let names = SORT_KEYS.map(|(_, name)| name);
    let sort_key = gtk::DropDown::from_strings(&names);
    let selected = SORT_KEYS
        .iter()
        .position(|(key, _)| *key == current.new_tabs.sort.key)
        .unwrap_or(0);
    sort_key.set_selected(selected as u32);
    let descending = gtk::Switch::builder()
        .active(current.new_tabs.sort.direction == SortDirection::Descending)
        .build();

    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&heading("Startup"));
    content.append(&row("Reopen the last tabs", &restore));
    content.append(&heading("New tabs"));
    content.append(&row("Show hidden files", &hidden));
    content.append(&row("Sort by", &sort_key));
    content.append(&row("Reverse order", &descending));
    window.set_child(Some(&content));

    let changed = Rc::new({
        let restore = restore.clone();
        let (hidden, sort_key, descending) = (hidden.clone(), sort_key.clone(), descending.clone());
        move || {
            let mut new = current;
            new.restore_session = restore.is_active();
            new.new_tabs.show_hidden = hidden.is_active();
            new.new_tabs.sort.key = SORT_KEYS
                .get(sort_key.selected() as usize)
                .map(|(key, _)| *key)
                .unwrap_or_default();
            new.new_tabs.sort.direction = if descending.is_active() {
                SortDirection::Descending
            } else {
                SortDirection::Ascending
            };
            on_change(new);
        }
    });
    for switch in [&restore, &hidden, &descending] {
        let changed = changed.clone();
        switch.connect_active_notify(move |_| changed());
    }
    sort_key.connect_selected_notify(move |_| changed());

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
    window.present();
}

fn heading(text: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).xalign(0.0).build();
    label.add_css_class("ff-dialog-title");
    label
}

/// A setting: its name on the left, the control on the right. Clicking the
/// name works too, and screen readers get it as the control's label.
fn row(text: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .hexpand(true)
        .mnemonic_widget(control)
        .build();
    control.set_valign(gtk::Align::Center);
    row.append(&label);
    row.append(control);
    row
}
