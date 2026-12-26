//! The window for files on a server. It stands next to the main window:
//! downloads go to the folder of its active pane, uploads come from the
//! selection there.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::mpsc;

use ferrofiles::format::{format_size, progress_text};
use ferrofiles::operations::{CancelToken, Progress};
use ferrofiles::remote::askpass::Question;
use ferrofiles::remote::{
    Backend, RemoteEntry, RemoteError, RemoteKind, RemotePath, RemoteReport, Server, Sftp,
    SshOptions, download, upload,
};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use super::window::Panes;
use super::{entry_display, set_accessible_name, table};

/// Runs `ssh` with the user's own settings.
pub fn default_options() -> std::io::Result<SshOptions> {
    Ok(SshOptions {
        askpass: std::env::current_exe()?,
        arguments: Vec::new(),
    })
}

struct State {
    window: glib::WeakRef<gtk::Window>,
    panes: Weak<Panes>,
    options: SshOptions,
    /// Away while an operation uses it on another thread.
    connection: RefCell<Option<Sftp>>,
    connected: Cell<bool>,
    folder: RefCell<RemotePath>,
    entries: gio::ListStore,
    selection: gtk::MultiSelection,
    /// Set while something runs.
    running: RefCell<Option<CancelToken>>,
    question: RefCell<Option<gtk::Window>>,

    address: gtk::Entry,
    connect: gtk::Button,
    up: gtk::Button,
    refresh: gtk::Button,
    path: gtk::Label,
    here: gtk::Label,
    download: gtk::Button,
    upload: gtk::Button,
    status: gtk::Label,
    bar: gtk::ProgressBar,
    cancel: gtk::Button,
}

/// What a pane offers for a transfer.
struct Here {
    folder: Option<PathBuf>,
    selected: Vec<PathBuf>,
}

impl State {
    fn here(&self) -> Here {
        let pane = self.panes.upgrade().map(|panes| panes.active_pane());
        let entries = pane.as_ref().map(|pane| pane.selected_entries());
        Here {
            folder: pane.and_then(|pane| pane.dir()),
            selected: entries
                .unwrap_or_default()
                .into_iter()
                .map(|entry| entry.path)
                .collect(),
        }
    }

    fn selected(&self) -> Vec<RemotePath> {
        (0..self.selection.n_items())
            .filter(|&position| self.selection.is_selected(position))
            .filter_map(|position| self.entry(position))
            .map(|entry| entry.path)
            .collect()
    }

    fn entry(&self, position: u32) -> Option<RemoteEntry> {
        let object = self.entries.item(position);
        let object = object.and_downcast::<glib::BoxedAnyObject>()?;
        let entry = object.borrow::<RemoteEntry>().clone();
        Some(entry)
    }

    /// Enables what can be done now, and says where files would go.
    fn update(&self) {
        let busy = self.running.borrow().is_some();
        let ready = self.connected.get() && !busy;
        self.address.set_sensitive(!busy && !self.connected.get());
        self.connect.set_sensitive(!busy);
        self.connect.set_label(if self.connected.get() {
            "Disconnect"
        } else {
            "Connect"
        });
        let folder = self.folder.borrow();
        self.up.set_sensitive(ready && folder.parent().is_some());
        self.refresh.set_sensitive(ready);
        if self.connected.get() {
            self.path.set_text(&folder.to_string());
        } else {
            self.path.set_text("");
        }
        let here = self.here();
        let count = here.selected.len();
        let noun = if count == 1 { "item" } else { "items" };
        self.here.set_text(&match &here.folder {
            Some(folder) => format!(
                "On this computer: {} ({count} {noun} selected)",
                folder.display()
            ),
            None => String::new(),
        });
        let selected = !self.selection.selection().is_empty();
        self.download
            .set_sensitive(ready && selected && here.folder.is_some());
        self.upload.set_sensitive(ready && count > 0);
        self.cancel.set_visible(busy);
        self.bar.set_visible(busy);
    }

    fn say(&self, text: &str, problem: bool) {
        self.status.set_text(text);
        if problem {
            self.status.add_css_class("ff-dialog-problem");
        } else {
            self.status.remove_css_class("ff-dialog-problem");
        }
    }

    fn begin(&self, text: &str) -> CancelToken {
        let cancel = CancelToken::new();
        self.running.replace(Some(cancel.clone()));
        self.say(text, false);
        self.bar.set_fraction(0.0);
        self.update();
        cancel
    }

    fn end(&self) {
        self.running.replace(None);
        let question = self.question.take();
        if let Some(question) = question {
            question.close();
        }
        self.update();
    }

    fn disconnect(&self) {
        self.connection.replace(None);
        self.connected.set(false);
        self.entries.remove_all();
        self.folder.replace(RemotePath::root());
        self.update();
    }

    /// After an error: a lost connection cannot be used any more.
    fn failed(&self, error: &RemoteError) {
        if matches!(error, RemoteError::Disconnected(_)) {
            self.disconnect();
        }
        let text = error.to_string();
        let mut letters = text.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        self.say(&first.chain(letters).collect::<String>(), true);
    }
}

/// Runs `work` with the connection on another thread, then `after` here.
fn with_connection<T: Send + 'static>(
    state: &Rc<State>,
    verb: &'static str,
    work: impl FnOnce(&mut dyn Backend, &CancelToken, &mut dyn FnMut(Progress)) -> T + Send + 'static,
    after: impl FnOnce(&Rc<State>, T) + 'static,
) {
    let Some(mut connection) = state.connection.take() else {
        return;
    };
    let cancel = state.begin(verb);
    let (sender, progress) = async_channel::unbounded();
    let weak = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        while let Ok(progress) = progress.recv().await {
            let Some(state) = weak.upgrade() else { return };
            let (title, detail) = progress_text(verb, &progress);
            state.say(&format!("{title}  {detail}"), false);
            match progress.fraction() {
                Some(fraction) => state.bar.set_fraction(fraction),
                None => state.bar.pulse(),
            }
        }
    });
    let weak = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            connection.set_cancel(cancel.clone());
            let result = work(&mut connection, &cancel, &mut |progress| {
                // Fails only when the window is gone.
                let _ = sender.send_blocking(progress);
            });
            (connection, result)
        })
        .await;
        let Some(state) = weak.upgrade() else { return };
        match result {
            Ok((connection, result)) => {
                state.connection.replace(Some(connection));
                state.end();
                after(&state, result);
            }
            Err(_) => {
                state.end();
                state.failed(&RemoteError::Disconnected("internal error".into()));
            }
        }
    });
}

type Listed = (RemotePath, Vec<RemoteEntry>, usize);

fn show_listing(state: &State, (folder, mut entries, unusable): Listed) {
    // Folders first, then by name.
    entries.sort_by_cached_key(|entry| {
        let name = entry.path.display_name().to_lowercase();
        (entry.kind != RemoteKind::Folder, name)
    });
    let count = entries.len();
    let noun = if count == 1 { "item" } else { "items" };
    let mut text = format!("{count} {noun}");
    if unusable > 0 {
        text.push_str(&format!(", {unusable} with unusable names not shown"));
    }
    state.folder.replace(folder);
    state.selection.unselect_all();
    table::fill(&state.entries, entries.into_iter());
    state.say(&text, false);
    state.update();
}

fn open(state: &Rc<State>, folder: RemotePath) {
    let list = move |backend: &mut dyn Backend| {
        let (entries, unusable) = backend.list(&folder)?;
        Ok((folder, entries, unusable))
    };
    with_connection(
        state,
        "Reading…",
        move |backend, _, _| list(backend),
        |state, result: Result<Listed, RemoteError>| match result {
            Ok(listed) => show_listing(state, listed),
            Err(error) => state.failed(&error),
        },
    );
}

fn connect(state: &Rc<State>) {
    let Some(server) = Server::parse(&state.address.text()) else {
        state.say("Write the server as user@name or user@name:port.", true);
        return;
    };
    let cancel = state.begin(&format!("Connecting to {}…", server.host));
    let (ask, questions) = async_channel::unbounded::<(Question, mpsc::Sender<String>)>();
    let weak = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        while let Ok((question, reply)) = questions.recv().await {
            let Some(state) = weak.upgrade() else { return };
            // Too late if the attempt is already over; dropping `reply`
            // refuses.
            if state.running.borrow().is_some() {
                show_question(&state, question, reply);
            }
        }
    });
    let options = state.options.clone();
    let weak = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            let mut sftp = Sftp::connect(&server, &options, cancel, move |question| {
                let (reply, answer) = mpsc::channel();
                ask.send_blocking((question, reply)).ok()?;
                answer.recv().ok()
            })?;
            let home = sftp.home()?;
            let (entries, unusable) = sftp.list(&home)?;
            Ok((sftp, (home, entries, unusable)))
        })
        .await;
        let Some(state) = weak.upgrade() else { return };
        state.end();
        match result {
            Ok(Ok((sftp, listed))) => {
                state.connection.replace(Some(sftp));
                state.connected.set(true);
                show_listing(&state, listed);
            }
            Ok(Err(error)) => state.failed(&error),
            Err(_) => state.failed(&RemoteError::Disconnected("internal error".into())),
        }
    });
}

/// Asks the user what `ssh` wants to know. Closing the window in any way
/// but the accepting button drops `reply`, which refuses.
fn show_question(state: &Rc<State>, question: Question, reply: mpsc::Sender<String>) {
    let (title, text, accept_label, secret) = match question {
        Question::TrustServer(text) => {
            // The buttons ask instead.
            let lines = text.lines().filter(|line| !line.contains("(yes/no"));
            let text = format!(
                "{}\n\nCompare the fingerprint with one you got from the server's \
                 administrator. Trust it only if they are the same.",
                lines.collect::<Vec<_>>().join("\n")
            );
            ("Unknown server", text, "Trust and Connect", false)
        }
        Question::Secret(text) => ("Log in", text, "Log In", true),
    };
    let window = gtk::Window::builder()
        .title(title)
        .modal(true)
        .resizable(false)
        .default_width(480)
        .build();
    window.set_transient_for(state.window.upgrade().as_ref());
    window.add_css_class("ff-dialog");

    let heading = gtk::Label::builder().label(title).xalign(0.0).build();
    heading.add_css_class("ff-dialog-title");
    let text = gtk::Label::builder()
        .label(&text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(60)
        .selectable(!secret)
        .build();
    let entry = gtk::PasswordEntry::builder()
        .show_peek_icon(true)
        .visible(secret)
        .build();
    set_accessible_name(&entry, "Password or passphrase");
    let cancel = gtk::Button::with_label("Cancel");
    let accept = gtk::Button::with_label(accept_label);
    if secret {
        accept.add_css_class("suggested-action");
    }
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.append(&cancel);
    buttons.append(&accept);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&heading);
    content.append(&text);
    content.append(&entry);
    content.append(&buttons);
    window.set_child(Some(&content));

    let reply = Rc::new(RefCell::new(Some(reply)));
    let weak = window.downgrade();
    let close = move || {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    };
    let answer = {
        let (reply, close, entry) = (reply.clone(), close.clone(), entry.downgrade());
        move || {
            let text = entry.upgrade().filter(|_| secret);
            let text = text.map_or("yes".to_owned(), |entry| entry.text().into());
            if let Some(reply) = reply.take() {
                let _ = reply.send(text);
            }
            close();
        }
    };
    accept.connect_clicked({
        let answer = answer.clone();
        move |_| answer()
    });
    entry.connect_activate(move |_| answer());
    cancel.connect_clicked({
        let close = close.clone();
        move |_| close()
    });
    connect_escape(&window, close);
    // Not "destroy", which waits until nobody refers to the window.
    window.connect_close_request(move |_| {
        reply.take();
        glib::Propagation::Proceed
    });
    let previous = state.question.replace(Some(window.clone()));
    if let Some(previous) = previous {
        previous.close();
    }
    window.present();
    if secret {
        entry.grab_focus();
    } else {
        cancel.grab_focus();
        // The label had the focus for a moment, which selects its text.
        text.select_region(0, 0);
    }
}

fn connect_escape(window: &gtk::Window, close: impl Fn() + 'static) {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}

fn start_download(state: &Rc<State>) {
    let sources = state.selected();
    let Some(folder) = state.here().folder.filter(|_| !sources.is_empty()) else {
        return;
    };
    let total = sources.len();
    let destination = folder.clone();
    with_connection(
        state,
        "Download",
        move |backend, cancel, progress| download(backend, &sources, &folder, cancel, progress),
        move |state, report| {
            finished(state, &report, "Downloaded", total);
            let Some(panes) = state.panes.upgrade() else {
                return;
            };
            for pane in panes.all_panes() {
                if pane.dir().as_deref() == Some(destination.as_path()) {
                    pane.reload_selecting(report.created.iter().cloned().collect());
                }
            }
        },
    );
}

fn start_upload(state: &Rc<State>) {
    let sources = state.here().selected;
    if sources.is_empty() {
        return;
    }
    let total = sources.len();
    let folder = state.folder.borrow().clone();
    let list_again = folder.clone();
    with_connection(
        state,
        "Upload",
        move |backend, cancel, progress| {
            let report = upload(backend, &sources, &folder, cancel, progress);
            backend.set_cancel(CancelToken::new());
            (report, backend.list(&folder))
        },
        move |state, (report, listing)| {
            if let Ok((entries, unusable)) = listing {
                show_listing(state, (list_again, entries, unusable));
            }
            finished(state, &report, "Uploaded", total);
        },
    );
}

fn finished(state: &State, report: &RemoteReport, verb: &str, total: usize) {
    let lost = |(_, error): &(String, RemoteError)| matches!(error, RemoteError::Disconnected(_));
    if report.failed.iter().any(lost) {
        state.disconnect();
    }
    let problem = report.cancelled || !report.failed.is_empty();
    state.say(&report.summary(verb, total), problem);
}

pub fn show(parent: Option<&gtk::Window>, panes: &Rc<Panes>, options: SshOptions) {
    let window = gtk::Window::builder()
        .title("Files on a server")
        .default_width(820)
        .default_height(600)
        .destroy_with_parent(true)
        .build();
    window.set_transient_for(parent);
    window.add_css_class("ff-dialog");

    let entries = gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::MultiSelection::new(Some(entries.clone()));
    let icon_button = |icon: &str, text: &str| {
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(text));
        set_accessible_name(&button, text);
        button
    };
    let label = || {
        gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build()
    };
    let state = Rc::new(State {
        window: window.downgrade(),
        panes: Rc::downgrade(panes),
        options,
        connection: RefCell::new(None),
        connected: Cell::new(false),
        folder: RefCell::new(RemotePath::root()),
        entries,
        selection,
        running: RefCell::new(None),
        question: RefCell::new(None),
        address: gtk::Entry::builder()
            .placeholder_text("user@server or user@server:port")
            .hexpand(true)
            .build(),
        connect: gtk::Button::with_label("Connect"),
        up: icon_button("go-up-symbolic", "Parent folder on the server"),
        refresh: icon_button("view-refresh-symbolic", "Read the folder again"),
        path: label(),
        here: label(),
        download: gtk::Button::with_label("Download"),
        upload: gtk::Button::with_label("Upload"),
        status: gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .build(),
        bar: gtk::ProgressBar::new(),
        cancel: gtk::Button::with_label("Cancel"),
    });
    set_accessible_name(&state.address, "Server address");
    set_accessible_name(&state.bar, "Progress");
    state.connect.add_css_class("suggested-action");
    state.here.add_css_class("ff-property-title");
    state
        .download
        .set_tooltip_text(Some("Copy the selected items to this computer"));
    state
        .upload
        .set_tooltip_text(Some("Copy the main window's selection to the server"));

    let files = table::with_selection(
        &state.selection,
        "Files on the server",
        &[
            table::column("Name", None, |entry: &RemoteEntry| match entry.kind {
                RemoteKind::Folder => format!("{}/", entry.path.display_name()),
                _ => entry.path.display_name().into_owned(),
            }),
            table::column("Size", Some(110), |entry: &RemoteEntry| match entry.kind {
                RemoteKind::File => format_size(entry.size),
                RemoteKind::Folder => "Folder".into(),
                RemoteKind::Link => "Link".into(),
                RemoteKind::Other => "Special".into(),
            }),
            table::column("Modified", Some(190), |entry: &RemoteEntry| {
                entry_display::date_label(entry.modified)
            }),
        ],
    );
    let row = |widgets: &[&gtk::Widget]| {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for widget in widgets {
            row.append(*widget);
        }
        row
    };
    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&row(&[
        state.address.upcast_ref(),
        state.connect.upcast_ref(),
    ]));
    content.append(&row(&[
        state.up.upcast_ref(),
        state.refresh.upcast_ref(),
        state.path.upcast_ref(),
    ]));
    content.append(
        &gtk::ScrolledWindow::builder()
            .child(&files)
            .vexpand(true)
            .build(),
    );
    content.append(&row(&[
        state.here.upcast_ref(),
        state.download.upcast_ref(),
        state.upload.upcast_ref(),
    ]));
    content.append(&state.bar);
    content.append(&row(&[
        state.status.upcast_ref(),
        state.cancel.upcast_ref(),
    ]));
    window.set_child(Some(&content));

    // Everything the widgets do goes through a weak reference; the window
    // owns the state.
    let action = |run: fn(&Rc<State>)| {
        let weak = Rc::downgrade(&state);
        move || {
            if let Some(state) = weak.upgrade() {
                run(&state);
            }
        }
    };
    let toggle = action(|state| {
        if state.connected.get() {
            state.disconnect();
            state.say("Disconnected.", false);
        } else {
            connect(state);
        }
    });
    state.connect.connect_clicked(move |_| toggle());
    let enter = action(connect);
    state.address.connect_activate(move |_| enter());
    let up = action(|state| {
        let parent = state.folder.borrow().parent();
        if let Some(parent) = parent {
            open(state, parent);
        }
    });
    state.up.connect_clicked(move |_| up());
    let refresh = action(|state| {
        let folder = state.folder.borrow().clone();
        open(state, folder);
    });
    state.refresh.connect_clicked(move |_| refresh());
    let download = action(start_download);
    state.download.connect_clicked(move |_| download());
    let upload = action(start_upload);
    state.upload.connect_clicked(move |_| upload());
    let cancel = action(|state| {
        if let Some(cancel) = state.running.borrow().as_ref() {
            cancel.cancel();
        }
    });
    state.cancel.connect_clicked(move |_| cancel());
    let update = action(|state| state.update());
    state.selection.connect_selection_changed({
        let update = update.clone();
        move |_, _, _| update()
    });
    // The other window's selection may have changed meanwhile.
    window.connect_is_active_notify(move |_| update());
    let weak = Rc::downgrade(&state);
    files.connect_activate(move |_, position| {
        let Some(state) = weak
            .upgrade()
            .filter(|state| state.running.borrow().is_none())
        else {
            return;
        };
        if let Some(entry) = state.entry(position)
            && entry.kind == RemoteKind::Folder
        {
            open(&state, entry.path);
        }
    });

    state.update();
    window.present();
    state.address.grab_focus();
    window.connect_destroy(move |_| {
        if let Some(cancel) = state.running.borrow().as_ref() {
            cancel.cancel();
        }
        let question = state.question.take();
        if let Some(question) = question {
            question.close();
        }
    });
}
