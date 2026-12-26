//! Search results shown inside a pane: a header with the query and live
//! status, and a list that fills while the search runs on a worker thread.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ferrofiles::format::search_status;
use ferrofiles::model::FileEntry;
use ferrofiles::operations::CancelToken;
use ferrofiles::search::{KindFilter, NamePattern, SearchQuery, SearchSummary, search};
use gtk::prelude::*;
use gtk::{gio, glib};

use super::entry_display;
use super::file_object::FileObject;
use super::pane::{label_factory, name_factory};
use super::set_accessible_name;

/// Messages from the search thread to the main loop.
enum Message {
    Batch(Vec<FileEntry>),
    Done(SearchSummary),
}

/// What is being searched, kept to re-run it when a filter changes.
#[derive(Clone)]
struct Request {
    root: PathBuf,
    text: String,
    pattern: NamePattern,
    include_hidden: bool,
}

type Callback = Box<dyn Fn()>;
type OpenCallback = Box<dyn Fn(FileEntry)>;

pub struct SearchView {
    root: gtk::Box,
    title: gtk::Label,
    status: gtk::Label,
    kind: gtk::DropDown,
    stop: gtk::Button,
    close: gtk::Button,
    store: gio::ListStore,
    column_view: gtk::ColumnView,
    /// "results" or "none".
    pages: gtk::Stack,
    /// Folder of the current search, for the Folder column.
    base: Rc<RefCell<PathBuf>>,
    request: RefCell<Option<Request>>,
    /// Increases with every search; older messages are ignored.
    generation: Cell<u64>,
    cancel: RefCell<Option<CancelToken>>,
    found: Cell<usize>,
    on_open: RefCell<Option<OpenCallback>>,
    on_update: RefCell<Option<Callback>>,
}

impl SearchView {
    pub fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("ff-search-view");

        let title = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        title.add_css_class("ff-search-title");
        let status = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        status.add_css_class("ff-search-status");
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.append(&title);
        text.append(&status);

        let kind = gtk::DropDown::from_strings(&["All", "Files", "Folders"]);
        kind.set_tooltip_text(Some("Show only files or only folders"));
        set_accessible_name(&kind, "Kind of results");
        kind.set_valign(gtk::Align::Center);
        let stop = gtk::Button::with_label("Stop");
        stop.set_valign(gtk::Align::Center);
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.set_tooltip_text(Some("Close results (Esc)"));
        set_accessible_name(&close, "Close results");
        close.set_valign(gtk::Align::Center);
        close.add_css_class("flat");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("ff-search-header");
        header.append(&text);
        header.append(&kind);
        header.append(&stop);
        header.append(&close);

        let store = gio::ListStore::new::<FileObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&store)
            .autoselect(false)
            .can_unselect(true)
            .build();
        let base: Rc<RefCell<PathBuf>> = Rc::default();
        let column_view = result_columns(&selection, base.clone());
        set_accessible_name(&column_view, "Search results");
        let list = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&column_view)
            .build();

        let none = gtk::Box::new(gtk::Orientation::Vertical, 10);
        none.set_valign(gtk::Align::Center);
        none.set_halign(gtk::Align::Center);
        none.add_css_class("ff-status-page");
        let icon = gtk::Image::from_icon_name("edit-find-symbolic");
        icon.set_pixel_size(48);
        let none_title = gtk::Label::new(Some("No matches"));
        none_title.add_css_class("ff-status-title");
        none.append(&icon);
        none.append(&none_title);

        let pages = gtk::Stack::builder().vexpand(true).build();
        pages.add_named(&list, Some("results"));
        pages.add_named(&none, Some("none"));

        root.append(&header);
        root.append(&pages);

        let view = Rc::new(Self {
            root,
            title,
            status,
            kind,
            stop,
            close,
            store,
            column_view,
            pages,
            base,
            request: RefCell::default(),
            generation: Cell::new(0),
            cancel: RefCell::default(),
            found: Cell::new(0),
            on_open: RefCell::default(),
            on_update: RefCell::default(),
        });

        let weak = Rc::downgrade(&view);
        view.stop.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.stop();
            }
        });
        let weak = Rc::downgrade(&view);
        view.kind.connect_selected_notify(move |_| {
            if let Some(view) = weak.upgrade() {
                view.rerun();
            }
        });
        let weak = Rc::downgrade(&view);
        view.column_view.connect_activate(move |_, position| {
            let Some(view) = weak.upgrade() else { return };
            let entry = view.store.item(position).and_downcast::<FileObject>();
            if let (Some(object), Some(on_open)) = (entry, view.on_open.borrow().as_ref()) {
                on_open(object.entry().clone());
            }
        });
        view
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn focus_list(&self) {
        self.column_view.grab_focus();
    }

    /// Called with the result the user activated.
    pub fn connect_open(&self, callback: impl Fn(FileEntry) + 'static) {
        *self.on_open.borrow_mut() = Some(Box::new(callback));
    }

    /// Called when the close button is clicked.
    pub fn connect_close(&self, callback: impl Fn() + 'static) {
        self.close.connect_clicked(move |_| callback());
    }

    /// Called when the number of results or the running state changes.
    pub fn connect_update(&self, callback: impl Fn() + 'static) {
        *self.on_update.borrow_mut() = Some(Box::new(callback));
    }

    pub fn is_running(&self) -> bool {
        self.cancel.borrow().is_some()
    }

    /// "N results" for the status bar.
    pub fn summary(&self) -> String {
        match self.found.get() {
            1 => "1 result".to_owned(),
            n => format!("{n} results"),
        }
    }

    /// Searches below `root` for `text`, replacing any earlier results.
    pub fn start(self: &Rc<Self>, root: &Path, text: &str, include_hidden: bool) -> bool {
        let Some(pattern) = NamePattern::new(text) else {
            return false;
        };
        *self.request.borrow_mut() = Some(Request {
            root: root.to_path_buf(),
            text: text.trim().to_owned(),
            pattern,
            include_hidden,
        });
        self.rerun();
        true
    }

    /// Stops the running search; results found so far stay.
    pub fn stop(&self) {
        if let Some(cancel) = self.cancel.borrow().as_ref() {
            cancel.cancel();
        }
    }

    /// Stops the search and forgets it (results are cleared).
    pub fn clear(&self) {
        self.stop();
        self.cancel.borrow_mut().take();
        // Messages still in flight belong to an old generation.
        self.generation.set(self.generation.get() + 1);
        self.request.borrow_mut().take();
        self.store.remove_all();
        self.found.set(0);
    }

    fn kind_filter(&self) -> KindFilter {
        match self.kind.selected() {
            1 => KindFilter::Files,
            2 => KindFilter::Folders,
            _ => KindFilter::Any,
        }
    }

    /// Starts (again) the stored request with the current filters.
    fn rerun(self: &Rc<Self>) {
        let Some(request) = self.request.borrow().clone() else {
            return;
        };
        self.stop();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let cancel = CancelToken::new();
        *self.cancel.borrow_mut() = Some(cancel.clone());

        self.store.remove_all();
        self.found.set(0);
        *self.base.borrow_mut() = request.root.clone();
        let place = request
            .root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| request.root.display().to_string());
        self.title
            .set_text(&format!("Results for “{}” in {place}", request.text));
        self.title
            .set_tooltip_text(Some(&request.root.display().to_string()));
        self.status.set_text("Searching…");
        self.status.set_tooltip_text(None);
        self.stop.set_visible(true);
        self.pages.set_visible_child_name("results");
        self.notify();

        let query = SearchQuery {
            pattern: request.pattern.clone(),
            kind: self.kind_filter(),
            include_hidden: request.include_hidden,
        };
        let (sender, receiver) = async_channel::unbounded();
        let root = request.root.clone();
        let started = std::thread::Builder::new()
            .name("ferrofiles-search".into())
            .spawn(move || {
                let summary = search(&root, &query, &cancel, &mut |batch| {
                    let _ = sender.send_blocking(Message::Batch(batch));
                });
                let _ = sender.send_blocking(Message::Done(summary));
            });
        if let Err(error) = started {
            self.cancel.borrow_mut().take();
            self.stop.set_visible(false);
            self.status
                .set_text(&format!("Could not start the search: {error}"));
            return;
        }

        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(message) = receiver.recv().await {
                let Some(view) = weak.upgrade() else { break };
                if view.generation.get() != generation {
                    break;
                }
                match message {
                    Message::Batch(batch) => view.append(batch),
                    Message::Done(summary) => {
                        view.finish(&summary);
                        break;
                    }
                }
            }
        });
    }

    fn append(&self, batch: Vec<FileEntry>) {
        let objects: Vec<FileObject> = batch.into_iter().map(FileObject::new).collect();
        self.store.extend_from_slice(&objects);
        self.found.set(self.store.n_items() as usize);
        self.status
            .set_text(&format!("Searching… {}", self.summary()));
        self.notify();
    }

    fn finish(&self, summary: &SearchSummary) {
        self.cancel.borrow_mut().take();
        self.stop.set_visible(false);
        let status = search_status(summary);
        self.status.set_text(&status);
        self.status
            .announce(&status, gtk::AccessibleAnnouncementPriority::Medium);
        if !summary.errors.is_empty() {
            let details: Vec<String> = summary.errors.iter().map(ToString::to_string).collect();
            let more = summary.error_count.saturating_sub(details.len());
            let mut tooltip = details.join("\n");
            if more > 0 {
                tooltip.push_str(&format!("\n… and {more} more"));
            }
            self.status.set_tooltip_text(Some(&tooltip));
        }
        if self.store.n_items() == 0 {
            self.pages.set_visible_child_name("none");
        }
        self.notify();
    }

    fn notify(&self) {
        if let Some(callback) = self.on_update.borrow().as_ref() {
            callback();
        }
    }
}

fn result_columns(
    selection: &impl IsA<gtk::SelectionModel>,
    base: Rc<RefCell<PathBuf>>,
) -> gtk::ColumnView {
    let view = gtk::ColumnView::new(Some(selection.clone()));
    view.add_css_class("ff-file-list");
    view.set_vexpand(true);

    let name = gtk::ColumnViewColumn::new(Some("Name"), Some(name_factory()));
    name.set_expand(true);
    view.append_column(&name);

    // Where the result is, relative to the folder that was searched.
    let folder = gtk::ColumnViewColumn::new(
        Some("Folder"),
        Some(label_factory(move |entry: &FileEntry| {
            folder_label(&base.borrow(), entry)
        })),
    );
    folder.set_resizable(true);
    folder.set_fixed_width(220);
    view.append_column(&folder);

    for (title, width, text) in [
        (
            "Size",
            100,
            entry_display::size_label as fn(&FileEntry) -> String,
        ),
        ("Modified", 170, entry_display::modified_label),
    ] {
        let column = gtk::ColumnViewColumn::new(Some(title), Some(label_factory(text)));
        column.set_resizable(true);
        column.set_fixed_width(width);
        view.append_column(&column);
    }
    view
}

/// The result's folder relative to the searched one, or "." for itself.
fn folder_label(base: &Path, entry: &FileEntry) -> String {
    let parent = entry.path.parent().unwrap_or(base);
    match parent.strip_prefix(base) {
        Ok(relative) if relative.as_os_str().is_empty() => ".".to_owned(),
        Ok(relative) => relative.to_string_lossy().into_owned(),
        Err(_) => parent.to_string_lossy().into_owned(),
    }
}
