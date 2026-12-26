//! Small modal dialog asking for a file or folder name.

use std::ffi::OsString;
use std::rc::Rc;

use ferrofiles::fs::{NameProblem, validate_name};
use gtk::prelude::*;
use gtk::{gdk, glib};

pub struct NameRequest<'a> {
    pub title: &'a str,
    pub accept_label: &'a str,
    pub initial: &'a str,
    /// Select only the part before the extension ("report" in "report.pdf").
    pub select_stem: bool,
    /// Shown above the field, e.g. where the result will be.
    pub note: Option<&'a str>,
}

/// Shows the dialog; `on_accept` gets the name if the user confirms a
/// valid one. The name is validated live and the button stays disabled
/// while it cannot be used.
pub fn ask_name(
    parent: Option<&gtk::Window>,
    request: NameRequest<'_>,
    on_accept: impl Fn(OsString) + 'static,
) {
    let dialog = gtk::Window::builder()
        .title(request.title)
        .modal(true)
        .resizable(false)
        .default_width(420)
        .build();
    dialog.set_transient_for(parent);
    dialog.add_css_class("ff-dialog");

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);

    let heading = gtk::Label::builder()
        .label(request.title)
        .xalign(0.0)
        .build();
    heading.add_css_class("ff-dialog-title");

    let entry = gtk::Entry::builder().text(request.initial).build();
    let problem_label = gtk::Label::builder().xalign(0.0).wrap(true).build();
    problem_label.add_css_class("ff-dialog-problem");

    let cancel = gtk::Button::with_label("Cancel");
    let accept = gtk::Button::with_label(request.accept_label);
    accept.add_css_class("suggested-action");
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.append(&cancel);
    buttons.append(&accept);

    content.append(&heading);
    if let Some(note) = request.note {
        let note = gtk::Label::builder()
            .label(note)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(50)
            .build();
        note.add_css_class("ff-property-title");
        content.append(&note);
    }
    content.append(&entry);
    content.append(&problem_label);
    content.append(&buttons);
    dialog.set_child(Some(&content));

    // Live validation: an empty name just disables the button; other
    // problems are explained.
    let validate = {
        let accept = accept.clone();
        let problem_label = problem_label.clone();
        move |text: &str| {
            let result = validate_name(text.as_ref());
            accept.set_sensitive(result.is_ok());
            match result {
                Ok(()) | Err(NameProblem::Empty) => problem_label.set_visible(false),
                Err(problem) => {
                    problem_label.set_text(&capitalize(&problem.to_string()));
                    problem_label.set_visible(true);
                }
            }
        }
    };
    validate(request.initial);
    entry.connect_changed(move |entry| validate(&entry.text()));

    let on_accept = Rc::new(on_accept);
    let confirm = {
        let dialog = dialog.clone();
        let entry = entry.clone();
        move || {
            let name = OsString::from(entry.text().as_str());
            if validate_name(&name).is_ok() {
                dialog.close();
                on_accept(name);
            }
        }
    };
    let confirm = Rc::new(confirm);
    accept.connect_clicked({
        let confirm = confirm.clone();
        move |_| confirm()
    });
    entry.connect_activate(move |_| confirm());
    cancel.connect_clicked({
        let dialog = dialog.clone();
        move |_| dialog.close()
    });

    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed({
        let dialog = dialog.clone();
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                dialog.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    dialog.add_controller(keys);

    dialog.present();
    entry.grab_focus();
    let stem_end = if request.select_stem {
        stem_length(request.initial)
    } else {
        request.initial.chars().count()
    };
    entry.select_region(0, i32::try_from(stem_end).unwrap_or(-1));
}

/// Characters before the last '.', unless the dot starts the name.
fn stem_length(name: &str) -> usize {
    match name.rfind('.') {
        Some(0) | None => name.chars().count(),
        Some(byte_index) => name[..byte_index].chars().count(),
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::stem_length;

    #[test]
    fn stem_excludes_the_extension() {
        assert_eq!(stem_length("report.pdf"), 6);
        assert_eq!(stem_length("archive.tar.gz"), 11);
        assert_eq!(stem_length("țară.txt"), 4);
        assert_eq!(stem_length(".bashrc"), 7);
        assert_eq!(stem_length("Makefile"), 8);
    }
}
