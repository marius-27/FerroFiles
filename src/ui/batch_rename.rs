//! The window for renaming several entries: a rule and, live, exactly what
//! it would do. Nothing changes on disk until the plan is accepted.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;

use ferrofiles::batch::{BatchItem, BatchPlan, Planned, RenameRule, plan_renames};
use ferrofiles::fs::list_dir;
use ferrofiles::model::FileEntry;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use super::set_accessible_name;

const REPLACE: u32 = 0;

struct Form {
    kind: gtk::DropDown,
    find: gtk::Entry,
    with: gtk::Entry,
    extension: gtk::CheckButton,
    template: gtk::Entry,
    start: gtk::SpinButton,
}

impl Form {
    fn rule(&self) -> RenameRule {
        if self.kind.selected() == REPLACE {
            RenameRule::Replace {
                find: self.find.text().into(),
                with: self.with.text().into(),
                extension: self.extension.is_active(),
            }
        } else {
            RenameRule::Template {
                template: self.template.text().into(),
                start: u64::try_from(self.start.value_as_int()).unwrap_or(0),
            }
        }
    }
}

struct State {
    items: Vec<BatchItem>,
    /// Every name in the folder; `None` until it has been read.
    folder: RefCell<Option<HashSet<OsString>>>,
    plan: RefCell<BatchPlan>,
    form: Form,
    preview: gio::ListStore,
    status: gtk::Label,
    accept: gtk::Button,
}

impl State {
    fn update(&self) {
        let folder = self.folder.borrow();
        let Some(folder) = folder.as_ref() else {
            return;
        };
        let plan = plan_renames(&self.items, &self.form.rule(), folder);
        let rows: Vec<glib::BoxedAnyObject> = plan
            .items
            .iter()
            .map(|item| glib::BoxedAnyObject::new(item.clone()))
            .collect();
        self.preview.splice(0, self.preview.n_items(), &rows);

        let (changes, problems) = (plan.changes(), plan.problems());
        let text = match (changes, problems) {
            (_, 1) => "1 name cannot be used. Nothing is renamed until it is fixed.".to_owned(),
            (_, 2..) => {
                format!("{problems} names cannot be used. Nothing is renamed until they are fixed.")
            }
            (0, _) => "No name changes.".to_owned(),
            _ => format!("{changes} of {} will be renamed.", plan.items.len()),
        };
        self.show_status(&text, problems > 0);
        self.accept.set_sensitive(plan.renames().is_some());
        self.plan.replace(plan);
    }

    fn show_status(&self, text: &str, problem: bool) {
        self.status.set_text(text);
        if problem {
            self.status.add_css_class("ff-dialog-problem");
        } else {
            self.status.remove_css_class("ff-dialog-problem");
        }
    }
}

/// Shows the window for `entries`, all of them in `folder`. `on_accept` gets
/// the old and new names if the user accepts a plan without problems.
pub fn ask(
    parent: Option<&gtk::Window>,
    folder: PathBuf,
    entries: &[FileEntry],
    on_accept: impl Fn(Vec<(OsString, OsString)>) + 'static,
) {
    let title = format!("Rename {} items", entries.len());
    let window = gtk::Window::builder()
        .title(&title)
        .modal(true)
        .default_width(720)
        .default_height(560)
        .build();
    window.set_transient_for(parent);
    window.add_css_class("ff-dialog");

    let heading = gtk::Label::builder().label(&title).xalign(0.0).build();
    heading.add_css_class("ff-dialog-title");
    let status = gtk::Label::builder()
        .label("Reading the folder…")
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .build();
    let cancel = gtk::Button::with_label("Cancel");
    let accept = gtk::Button::with_label("Rename");
    accept.add_css_class("suggested-action");
    accept.set_sensitive(false);
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bottom.append(&status);
    bottom.append(&cancel);
    bottom.append(&accept);

    let (form, form_widget) = form();
    let preview = gio::ListStore::new::<glib::BoxedAnyObject>();
    let list = gtk::ListView::new(
        Some(gtk::NoSelection::new(Some(preview.clone()))),
        Some(row_factory()),
    );
    list.add_css_class("ff-preview");
    set_accessible_name(&list, "Preview of the new names");
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .build();

    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&heading);
    content.append(&form_widget);
    content.append(&scroll);
    content.append(&bottom);
    window.set_child(Some(&content));

    let state = Rc::new(State {
        items: entries
            .iter()
            .map(|entry| BatchItem {
                name: entry.name.clone(),
                folder: entry.leads_to_dir(),
            })
            .collect(),
        folder: RefCell::new(None),
        plan: RefCell::default(),
        form,
        preview,
        status,
        accept,
    });
    connect_form(&state);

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
    let weak = Rc::downgrade(&state);
    state.accept.connect_clicked({
        let close = close.clone();
        move |_| {
            let renames = weak.upgrade().and_then(|s| s.plan.borrow().renames());
            if let Some(renames) = renames {
                close();
                on_accept(renames);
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

    let weak = Rc::downgrade(&state);
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || list_dir(&folder)).await;
        let Some(state) = weak.upgrade() else { return };
        match result {
            Ok(Ok(listing)) => {
                let names = listing.entries.into_iter().map(|entry| entry.name);
                state.folder.replace(Some(names.collect()));
                state.update();
            }
            Ok(Err(error)) => state.show_status(&error.to_string(), true),
            Err(_) => state.show_status("The folder could not be read.", true),
        }
    });

    window.present();
    state.form.find.grab_focus();
    // The window owns the state; everything else refers to it weakly.
    window.connect_destroy(move |_| {
        let _ = &state;
    });
}

fn connect_form(state: &Rc<State>) {
    let update = {
        let weak = Rc::downgrade(state);
        move || {
            if let Some(state) = weak.upgrade() {
                state.update();
            }
        }
    };
    let form = &state.form;
    for entry in [&form.find, &form.with, &form.template] {
        let update = update.clone();
        entry.connect_changed(move |_| update());
        // Enter does what the button does, if it can be pressed.
        let accept = state.accept.downgrade();
        entry.connect_activate(move |_| {
            if let Some(accept) = accept.upgrade().filter(|button| button.is_sensitive()) {
                accept.emit_clicked();
            }
        });
    }
    form.extension.connect_toggled({
        let update = update.clone();
        move |_| update()
    });
    form.start.connect_value_changed({
        let update = update.clone();
        move |_| update()
    });
    form.kind.connect_selected_notify(move |_| update());
}

fn form() -> (Form, gtk::Box) {
    let entry = |text: &str, name: &str| {
        let entry = gtk::Entry::builder().text(text).hexpand(true).build();
        set_accessible_name(&entry, name);
        entry
    };
    let form = Form {
        kind: gtk::DropDown::from_strings(&["Replace text", "Number and rename"]),
        find: entry("", "Find"),
        with: entry("", "Replace with"),
        extension: gtk::CheckButton::with_label("Also in the extension"),
        template: entry("{name} {n}", "New name"),
        start: gtk::SpinButton::with_range(0.0, 1_000_000.0, 1.0),
    };
    form.start.set_value(1.0);
    set_accessible_name(&form.kind, "How to rename");
    set_accessible_name(&form.start, "First number");

    let row = |widgets: &[&gtk::Widget]| {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for widget in widgets {
            row.append(*widget);
        }
        row
    };
    let label = |text: &str| gtk::Label::new(Some(text));
    let replace = row(&[
        label("Find").upcast_ref(),
        form.find.upcast_ref(),
        label("Replace with").upcast_ref(),
        form.with.upcast_ref(),
        form.extension.upcast_ref(),
    ]);
    let template = row(&[
        label("New name").upcast_ref(),
        form.template.upcast_ref(),
        label("First number").upcast_ref(),
        form.start.upcast_ref(),
    ]);
    let hint = gtk::Label::builder()
        .label("{name} is the old name, {n} the number. Extensions are kept.")
        .xalign(0.0)
        .build();
    hint.add_css_class("ff-property-title");
    let numbered = gtk::Box::new(gtk::Orientation::Vertical, 8);
    numbered.append(&template);
    numbered.append(&hint);

    let pages = gtk::Stack::new();
    pages.set_vhomogeneous(false);
    pages.add_child(&replace);
    pages.add_child(&numbered);
    let kind_row = row(&[form.kind.upcast_ref()]);
    let weak = pages.downgrade();
    form.kind.connect_selected_notify(move |kind| {
        if let Some(pages) = weak.upgrade() {
            let page: &gtk::Widget = if kind.selected() == REPLACE {
                replace.upcast_ref()
            } else {
                numbered.upcast_ref()
            };
            pages.set_visible_child(page);
        }
    });
    let all = gtk::Box::new(gtk::Orientation::Vertical, 10);
    all.append(&kind_row);
    all.append(&pages);
    (form, all)
}

/// Rows of "old name → new name", with the problem below the new name.
fn row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let Some(item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_activatable(false);
        let label = || {
            gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build()
        };
        let problem = label();
        problem.add_css_class("ff-dialog-problem");
        let new = gtk::Box::new(gtk::Orientation::Vertical, 2);
        new.append(&label());
        new.append(&problem);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        row.set_homogeneous(true);
        row.append(&label());
        row.append(&new);
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, object| {
        let Some(item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(planned) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let planned = planned.borrow::<Planned>();
        let row = item.child();
        let old = row.as_ref().and_then(|row| row.first_child());
        let new = row.as_ref().and_then(|row| row.last_child());
        let set = |widget: Option<gtk::Widget>, text: &str| {
            if let Some(label) = widget.and_downcast::<gtk::Label>() {
                label.set_text(text);
                label.set_visible(!text.is_empty());
            }
        };
        set(old, &planned.from.to_string_lossy());
        let text = if planned.changes() {
            format!("→ {}", planned.to.to_string_lossy())
        } else {
            "(unchanged)".to_owned()
        };
        set(new.as_ref().and_then(|new| new.first_child()), &text);
        let problem = planned.problem.map(|p| p.to_string()).unwrap_or_default();
        set(new.and_then(|new| new.last_child()), &problem);
    });
    factory
}
