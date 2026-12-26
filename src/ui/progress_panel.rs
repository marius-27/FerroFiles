//! Panel shown above the action bar while a copy or move runs.

use ferrofiles::format::progress_text;
use ferrofiles::operations::Progress;
use gtk::prelude::*;

pub struct ProgressPanel {
    root: gtk::Box,
    title: gtk::Label,
    detail: gtk::Label,
    bar: gtk::ProgressBar,
    cancel: gtk::Button,
}

impl ProgressPanel {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        root.add_css_class("ff-progress-panel");
        root.set_visible(false);

        let icon = gtk::Image::from_icon_name("edit-copy-symbolic");
        icon.set_pixel_size(22);

        let title = gtk::Label::builder().xalign(0.0).build();
        title.add_css_class("ff-progress-title");
        let detail = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        detail.add_css_class("ff-progress-detail");
        let text_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        text_row.append(&title);
        text_row.append(&detail);

        let bar = gtk::ProgressBar::new();
        super::set_accessible_name(&bar, "Progress");
        bar.set_pulse_step(0.1);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 8);
        column.set_hexpand(true);
        column.set_valign(gtk::Align::Center);
        column.append(&text_row);
        column.append(&bar);

        let cancel = gtk::Button::with_label("Cancel");
        cancel.set_valign(gtk::Align::Center);
        cancel.add_css_class("ff-progress-cancel");

        root.append(&icon);
        root.append(&column);
        root.append(&cancel);

        Self {
            root,
            title,
            detail,
            bar,
            cancel,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn cancel_button(&self) -> &gtk::Button {
        &self.cancel
    }

    pub fn start(&self, verb: &str) {
        self.title.set_text(verb);
        self.detail.set_text("Preparing");
        self.bar.set_fraction(0.0);
        self.cancel.set_sensitive(true);
        self.cancel.set_label("Cancel");
        self.root.set_visible(true);
    }

    pub fn update(&self, verb: &str, progress: &Progress) {
        let (title, detail) = progress_text(verb, progress);
        self.title.set_text(&title);
        self.detail.set_text(&detail);
        match progress.fraction() {
            Some(fraction) => self.bar.set_fraction(fraction),
            // Unknown total: show activity instead of a fake percentage.
            None => self.bar.pulse(),
        }
    }

    pub fn cancelling(&self) {
        self.cancel.set_sensitive(false);
        self.cancel.set_label("Cancelling…");
    }

    pub fn finish(&self) {
        self.root.set_visible(false);
    }
}
