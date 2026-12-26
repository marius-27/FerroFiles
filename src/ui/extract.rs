//! The window showing what is in an archive, from which it is extracted.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ferrofiles::archive::{ArchiveContents, ArchiveEntry, ArchiveKind, Limits, read_archive};
use ferrofiles::format::format_size;
use ferrofiles::fs::validate_name;
use ferrofiles::operations::CancelToken;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use super::{entry_display, set_accessible_name, table};

/// Shows the contents of `archive`. `on_accept` gets the folder to create
/// inside `destination`, if the archive is safe and the user agrees.
pub fn ask(
    parent: Option<&gtk::Window>,
    archive: PathBuf,
    destination: &Path,
    on_accept: impl Fn(PathBuf) + 'static,
) {
    let window = gtk::Window::builder()
        .title("Extract archive")
        .modal(true)
        .default_width(760)
        .default_height(560)
        .build();
    window.set_transient_for(parent);
    window.add_css_class("ff-dialog");

    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let heading = gtk::Label::builder()
        .label(&*name)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .build();
    heading.add_css_class("ff-dialog-title");
    let into = gtk::Label::builder()
        .label(format!("Extract into: {}", destination.display()))
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .build();
    into.add_css_class("ff-property-title");
    let folder = gtk::Entry::builder()
        .text(folder_name(&name))
        .hexpand(true)
        .build();
    set_accessible_name(&folder, "Name of the new folder");
    let folder_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    folder_row.append(&gtk::Label::new(Some("New folder")));
    folder_row.append(&folder);

    let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
    let list = table::new(
        &rows,
        "Contents of the archive",
        &[
            table::column("Name", None, |entry: &ArchiveEntry| match &entry.kind {
                ArchiveKind::Folder => format!("{}/", entry.path.display()),
                ArchiveKind::File => entry.path.display().to_string(),
                ArchiveKind::Link(target) => {
                    format!("{} → {}", entry.path.display(), target.display())
                }
            }),
            table::column("Size", Some(110), |entry: &ArchiveEntry| match entry.kind {
                ArchiveKind::File => format_size(entry.size),
                _ => "—".into(),
            }),
            table::column("Modified", Some(190), |entry: &ArchiveEntry| {
                entry_display::date_label(entry.modified)
            }),
        ],
    );
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .build();

    let status = gtk::Label::builder()
        .label("Reading the archive…")
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .build();
    let cancel = gtk::Button::with_label("Cancel");
    let accept = gtk::Button::with_label("Extract");
    accept.add_css_class("suggested-action");
    accept.set_sensitive(false);
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bottom.append(&status);
    bottom.append(&cancel);
    bottom.append(&accept);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&heading);
    content.append(&into);
    content.append(&folder_row);
    content.append(&scroll);
    content.append(&bottom);
    window.set_child(Some(&content));

    // Unusable names only disable the button until the archive is known to
    // be good; the reason is shown on the field.
    let good = Rc::new(std::cell::Cell::new(false));
    let update = {
        let (good, accept, folder) = (good.clone(), accept.downgrade(), folder.downgrade());
        move || {
            if let (Some(accept), Some(folder)) = (accept.upgrade(), folder.upgrade()) {
                let problem = validate_name(folder.text().as_str().as_ref()).err();
                folder.set_tooltip_text(problem.map(|p| p.to_string()).as_deref());
                accept.set_sensitive(good.get() && problem.is_none());
            }
        }
    };
    folder.connect_changed({
        let update = update.clone();
        move |_| update()
    });
    let weak = accept.downgrade();
    folder.connect_activate(move |_| {
        if let Some(accept) = weak.upgrade().filter(|button| button.is_sensitive()) {
            accept.emit_clicked();
        }
    });

    let close = {
        let weak = window.downgrade();
        move || {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        }
    };
    cancel.connect_clicked({
        let close = close.clone();
        move |_| close()
    });
    accept.connect_clicked({
        let close = close.clone();
        let destination = destination.to_path_buf();
        let folder = folder.downgrade();
        move |_| {
            if let Some(folder) = folder.upgrade() {
                let name = OsString::from(folder.text().as_str());
                close();
                on_accept(destination.join(name));
            }
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);

    let reading = CancelToken::new();
    window.connect_destroy({
        let reading = reading.clone();
        move |_| reading.cancel()
    });
    let status = status.downgrade();
    glib::spawn_future_local(async move {
        let result =
            gio::spawn_blocking(move || read_archive(&archive, Limits::default(), &reading)).await;
        let Some(status) = status.upgrade() else {
            return;
        };
        let error = match result {
            Ok(Ok(Some(contents))) => {
                status.set_text(&summary(&contents));
                table::fill(&rows, contents.entries.into_iter());
                good.set(true);
                update();
                return;
            }
            Ok(Ok(None)) => return,
            Ok(Err(error)) => error.to_string(),
            Err(_) => "The archive could not be read.".to_owned(),
        };
        status.set_text(&error);
        status.add_css_class("ff-dialog-problem");
    });

    window.present();
    folder.grab_focus();
}

/// "photos.zip" → "photos". A name without that ending would be taken by
/// the archive itself when extracting next to it.
fn folder_name(archive: &str) -> String {
    match archive.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_owned(),
        _ => format!("{archive} contents"),
    }
}

fn summary(contents: &ArchiveContents) -> String {
    let count = contents.entries.len();
    let noun = if count == 1 { "entry" } else { "entries" };
    format!("{count} {noun}, {} extracted", format_size(contents.size))
}

#[cfg(test)]
mod tests {
    use super::folder_name;

    #[test]
    fn folders_are_named_after_the_archive() {
        assert_eq!(folder_name("photos.zip"), "photos");
        assert_eq!(folder_name("v1.2.zip"), "v1.2");
        assert_eq!(folder_name("noextension"), "noextension contents");
        assert_eq!(folder_name(".zip"), ".zip contents");
    }
}
