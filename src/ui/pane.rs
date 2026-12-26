use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use ferrofiles::format::selection_summary;
use ferrofiles::fs::{DirListing, DirWatch, FsError, dir_modified, list_dir, list_nearest_dir};
use ferrofiles::model::{
    EntryKind, FileEntry, LinkTarget, NavKind, PaneState, RefreshTimer, RequestId, RequestTracker,
    SortDirection, SortKey, SortOrder, ViewOptions, list_changes, positions_of, visible_entries,
};
use gtk::prelude::*;
use gtk::{gio, glib};

use super::entry_display;
use super::file_object::FileObject;
use super::path_bar::PathBar;
use super::search_view::SearchView;
use super::set_accessible_name;

/// One file panel, the content of a tab: breadcrumb on top, folder contents
/// below. Each pane keeps its own folder, selection and navigation state.
/// Cloning gives another handle to the same pane.
#[derive(Clone)]
pub struct FilePane {
    inner: Rc<Inner>,
}

/// How long a load may take before the pane shows a spinner.
const LOADING_DELAY: Duration = Duration::from_millis(200);

/// Non-owning handle to a pane, for callbacks owned by the pane's own widgets.
#[derive(Clone)]
pub struct WeakPane(std::rc::Weak<Inner>);

impl WeakPane {
    pub fn upgrade(&self) -> Option<FilePane> {
        self.0.upgrade().map(|inner| FilePane { inner })
    }
}

struct Inner {
    root: gtk::Box,
    path_bar: PathBar,
    store: gio::ListStore,
    /// Selection belongs to the pane: each pane has its own.
    selection: gtk::MultiSelection,
    column_view: gtk::ColumnView,
    /// The folder this pane was created for, until one has been opened.
    initial_dir: PathBuf,
    state: RefCell<PaneState>,
    /// Full listing of the current folder, hidden entries included.
    entries: RefCell<Vec<FileEntry>>,
    sort: Cell<SortOrder>,
    show_hidden: Cell<bool>,
    empty_title: gtk::Label,
    /// Entries to select (scrolling to the first) when the next listing
    /// arrives, e.g. a folder that was just created or copied here.
    pending_select: RefCell<Option<HashSet<PathBuf>>>,
    /// Message to show once the load in progress has finished, so that a
    /// reload does not immediately hide it.
    pending_message: RefCell<Option<(String, bool)>>,
    /// Directory loads run in the background; only the newest one is applied.
    requests: RefCell<RequestTracker>,
    /// Watches the current folder. `None` where that is not possible: the
    /// folder is then refreshed only on request.
    watch: RefCell<Option<DirWatch>>,
    /// Changes seen since the folder was last read.
    changes: RefCell<RefreshTimer>,
    /// The list could not take the focus because it had no rows yet.
    focus_when_filled: Cell<bool>,
    /// A timeout that will look at `changes` is running.
    refresh_scheduled: Cell<bool>,
    /// Page to return to if a load that showed the spinner fails.
    page_before_loading: RefCell<Option<glib::GString>>,
    /// Pages: "list", "empty", "error", "loading", "search".
    stack: gtk::Stack,
    search: Rc<SearchView>,
    error_title: gtk::Label,
    error_detail: gtk::Label,
    /// Shown under the list for partial read errors and failed navigation.
    message: gtk::Label,
    /// Called after every navigation attempt, e.g. to refresh toolbar buttons.
    on_changed: RefCell<Vec<Box<dyn Fn()>>>,
}

impl FilePane {
    pub fn new(dir: &Path, view: ViewOptions) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

        let store = gio::ListStore::new::<FileObject>();
        // Click selects one entry, Ctrl+click toggles, Shift+click selects a range.
        let selection = gtk::MultiSelection::new(Some(store.clone()));
        let column_view = file_columns(&selection, view.sort);

        let list = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&column_view)
            .build();

        let (empty, empty_title, _) = status_page("folder-open-symbolic", "This folder is empty");
        let (error, error_title, error_detail) = status_page("dialog-error-symbolic", "");
        error.add_css_class("ff-error");
        let (loading, _, _) = status_page("content-loading-symbolic", "Loading…");

        let stack = gtk::Stack::builder().vexpand(true).build();
        stack.add_named(&list, Some("list"));
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&error, Some("error"));
        stack.add_named(&loading, Some("loading"));
        let search = SearchView::new();
        stack.add_named(search.widget(), Some("search"));

        let message = gtk::Label::builder()
            .xalign(0.0)
            .visible(false)
            .wrap(true)
            .build();
        message.add_css_class("ff-message");

        // The path bar needs to call back into the pane, which does not exist
        // yet; a weak handle filled in below breaks the reference cycle.
        let weak_pane: Rc<RefCell<std::rc::Weak<Inner>>> = Rc::default();
        let go = {
            let weak_pane = weak_pane.clone();
            move |target| {
                if let Some(inner) = weak_pane.borrow().upgrade() {
                    let pane = FilePane { inner };
                    // The clicked button is replaced by the new path; keep
                    // the keyboard somewhere useful.
                    pane.focus_list();
                    pane.navigate(target);
                }
            }
        };
        let edit_done = {
            let weak_pane = weak_pane.clone();
            move || {
                if let Some(inner) = weak_pane.borrow().upgrade() {
                    FilePane { inner }.focus_list();
                }
            }
        };
        let path_bar = PathBar::new(go, edit_done);

        root.append(path_bar.widget());
        root.append(&stack);
        root.append(&message);

        let pane = Self {
            inner: Rc::new(Inner {
                root,
                path_bar,
                store,
                selection,
                column_view: column_view.clone(),
                initial_dir: dir.to_path_buf(),
                state: RefCell::new(PaneState::new()),
                entries: RefCell::default(),
                sort: Cell::new(view.sort),
                show_hidden: Cell::new(view.show_hidden),
                empty_title,
                pending_select: RefCell::default(),
                pending_message: RefCell::default(),
                requests: RefCell::new(RequestTracker::new()),
                watch: RefCell::default(),
                changes: RefCell::default(),
                refresh_scheduled: Cell::new(false),
                focus_when_filled: Cell::new(false),
                page_before_loading: RefCell::default(),
                stack,
                search,
                error_title,
                error_detail,
                message,
                on_changed: RefCell::default(),
            }),
        };
        *weak_pane.borrow_mut() = Rc::downgrade(&pane.inner);

        // Hidden files toggle, per pane, at the end of the path bar.
        let hidden_toggle = gtk::ToggleButton::builder()
            .icon_name("view-reveal-symbolic")
            .tooltip_text("Show hidden files")
            .active(view.show_hidden)
            .build();
        set_accessible_name(&hidden_toggle, "Show hidden files");
        hidden_toggle.add_css_class("flat");
        hidden_toggle.add_css_class("ff-path-edit");
        let weak = pane.downgrade();
        hidden_toggle.connect_toggled(move |toggle| {
            if let Some(pane) = weak.upgrade() {
                pane.inner.show_hidden.set(toggle.is_active());
                pane.rebuild();
            }
        });
        pane.inner.path_bar.widget().append(&hidden_toggle);

        // Clicking a column header changes the sort order of this pane.
        if let Some(sorter) = column_view.sorter().and_downcast::<gtk::ColumnViewSorter>() {
            let weak = pane.downgrade();
            let weak_view = column_view.downgrade();
            sorter.connect_changed(move |sorter, _| {
                let Some(pane) = weak.upgrade() else { return };
                // Only one sort column is used: drop the previous ones so the
                // old header loses its arrow. This emits `changed` once more.
                if sorter.n_sort_columns() > 1
                    && let Some(view) = weak_view.upgrade()
                {
                    view.sort_by_column(
                        sorter.primary_sort_column().as_ref(),
                        sorter.primary_sort_order(),
                    );
                    return;
                }
                let key = sorter
                    .primary_sort_column()
                    .and_then(|column| column.id())
                    .and_then(|id| sort_key_from_id(&id))
                    .unwrap_or_default();
                let direction = match sorter.primary_sort_order() {
                    gtk::SortType::Descending => SortDirection::Descending,
                    _ => SortDirection::Ascending,
                };
                pane.inner.sort.set(SortOrder::new(key, direction));
                pane.rebuild();
            });
        }

        // Double-click or Enter on a row.
        let weak = Rc::downgrade(&pane.inner);
        column_view.connect_activate(move |_, position| {
            if let Some(inner) = weak.upgrade() {
                FilePane { inner }.activate(position);
            }
        });

        // Search results: activating one shows it in its folder.
        let weak = pane.downgrade();
        pane.inner.search.connect_open(move |entry| {
            if let Some(pane) = weak.upgrade() {
                pane.reveal(&entry.path);
            }
        });
        let weak = pane.downgrade();
        pane.inner.search.connect_close(move || {
            if let Some(pane) = weak.upgrade() {
                pane.close_search();
            }
        });
        let weak = pane.downgrade();
        pane.inner.search.connect_update(move || {
            if let Some(pane) = weak.upgrade() {
                pane.notify_changed();
            }
        });

        // A tab in the background catches up when it is shown.
        let weak = pane.downgrade();
        pane.inner.root.connect_map(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.schedule_refresh();
            }
        });

        // The folder may be gone since the last session: show the nearest
        // one that exists rather than an empty tab.
        pane.load(dir.to_path_buf(), NavKind::Visit, |dir| {
            list_nearest_dir(dir)
        });
        pane
    }

    /// Searches below the current folder and shows the results in place
    /// of the folder. A blank `text` closes the results instead.
    pub fn search(&self, text: &str) {
        let Some(dir) = self.dir() else { return };
        if self
            .inner
            .search
            .start(&dir, text, self.inner.show_hidden.get())
        {
            self.inner.stack.set_visible_child_name("search");
            self.inner.search.focus_list();
            self.notify_changed();
        } else {
            self.close_search();
        }
    }

    /// True while search results are shown instead of the folder.
    pub fn searching(&self) -> bool {
        self.inner.stack.visible_child_name().as_deref() == Some("search")
    }

    /// Stops a running search, keeping its results. Returns false if no
    /// search was running.
    pub fn stop_search(&self) -> bool {
        let running = self.searching() && self.inner.search.is_running();
        if running {
            self.inner.search.stop();
        }
        running
    }

    /// Closes the results and shows the folder again.
    pub fn close_search(&self) {
        let was_searching = self.searching();
        self.inner.search.clear();
        if was_searching {
            self.inner.stack.set_visible_child_name("list");
            self.rebuild();
            self.focus_list();
            self.notify_changed();
        }
    }

    /// Opens the folder containing `path` and selects it there.
    pub fn reveal(&self, path: &Path) {
        let Some(parent) = path.parent() else { return };
        *self.inner.pending_select.borrow_mut() = Some(HashSet::from([path.to_path_buf()]));
        self.navigate(parent.to_path_buf());
    }

    fn notify_changed(&self) {
        for callback in self.inner.on_changed.borrow().iter() {
            callback();
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.inner.root
    }

    pub fn downgrade(&self) -> WeakPane {
        WeakPane(Rc::downgrade(&self.inner))
    }

    /// The folder shown, once one has been opened successfully.
    pub fn dir(&self) -> Option<PathBuf> {
        self.inner.state.borrow().current().map(Path::to_path_buf)
    }

    /// The folder to reopen in the next session: the one shown, or the one
    /// asked for if it has not been opened (still loading, or no access).
    pub fn session_dir(&self) -> PathBuf {
        self.dir().unwrap_or_else(|| self.inner.initial_dir.clone())
    }

    pub fn view(&self) -> ViewOptions {
        ViewOptions {
            show_hidden: self.inner.show_hidden.get(),
            sort: self.inner.sort.get(),
        }
    }

    pub fn parent(&self) -> Option<PathBuf> {
        self.inner.state.borrow().parent()
    }

    pub fn can_go_back(&self) -> bool {
        self.inner.state.borrow().back_target().is_some()
    }

    pub fn can_go_forward(&self) -> bool {
        self.inner.state.borrow().forward_target().is_some()
    }

    pub fn selection(&self) -> &gtk::MultiSelection {
        &self.inner.selection
    }

    /// Moves keyboard focus to the file list.
    pub fn focus_list(&self) {
        if self.searching() {
            self.inner.search.focus_list();
        } else {
            let focused = self.inner.store.n_items() > 0 && self.inner.column_view.grab_focus();
            self.inner.focus_when_filled.set(!focused);
        }
    }

    /// Gives the list the focus it could not take while empty, unless the
    /// user has moved elsewhere since.
    fn focus_if_waiting(&self) {
        if self.inner.store.n_items() == 0 || !self.inner.focus_when_filled.take() {
            return;
        }
        let root = &self.inner.root;
        let focus = root.root().and_then(|window| window.focus());
        let still_here = focus.is_none_or(|widget| {
            let tabs = root.ancestor(gtk::Notebook::static_type());
            let in_tabs = tabs.is_some_and(|tabs| widget == tabs || widget.is_ancestor(&tabs));
            in_tabs && !widget.is::<gtk::Text>()
        });
        if still_here {
            self.focus_list();
        }
    }

    pub fn connect_changed(&self, callback: impl Fn() + 'static) {
        self.inner.on_changed.borrow_mut().push(Box::new(callback));
    }

    /// The selected entries, in list order. Empty while search results
    /// are shown: actions never act on a selection the user cannot see.
    pub fn selected_entries(&self) -> Vec<FileEntry> {
        if self.searching() {
            return Vec::new();
        }
        let store = &self.inner.store;
        (0..store.n_items())
            .filter(|&position| self.inner.selection.is_selected(position))
            .filter_map(|position| store.item(position).and_downcast::<FileObject>())
            .map(|object| object.entry().clone())
            .collect()
    }

    /// Selected entries in the folder; 0 while search results are shown.
    pub fn selected_count(&self) -> u64 {
        if self.searching() {
            return 0;
        }
        self.inner.selection.selection().size()
    }

    /// Reloads the folder and selects `paths` once they are listed.
    pub fn reload_selecting(&self, paths: HashSet<PathBuf>) {
        *self.inner.pending_select.borrow_mut() = Some(paths);
        self.reload();
    }

    /// Paths of the selected entries.
    pub fn selected_paths(&self) -> HashSet<PathBuf> {
        let store = &self.inner.store;
        (0..store.n_items())
            .filter(|&position| self.inner.selection.is_selected(position))
            .filter_map(|position| store.item(position).and_downcast::<FileObject>())
            .map(|object| object.entry().path.clone())
            .collect()
    }

    /// "N items" or "X of N selected (size)" for the status bar.
    pub fn summary(&self) -> String {
        if self.searching() {
            return self.inner.search.summary();
        }
        let store = &self.inner.store;
        let total = store.n_items();
        let mut selected = 0;
        let mut bytes = 0u64;
        for position in 0..total {
            if !self.inner.selection.is_selected(position) {
                continue;
            }
            selected += 1;
            if let Some(object) = store.item(position).and_downcast::<FileObject>() {
                bytes = bytes.saturating_add(object.entry().size.unwrap_or(0));
            }
        }
        selection_summary(selected, total, bytes)
    }

    pub fn edit_path(&self) {
        self.inner.path_bar.start_edit();
    }

    pub fn go_back(&self) {
        let target = self
            .inner
            .state
            .borrow()
            .back_target()
            .map(Path::to_path_buf);
        if let Some(target) = target {
            self.open(target, NavKind::Back);
        }
    }

    pub fn go_forward(&self) {
        let target = self
            .inner
            .state
            .borrow()
            .forward_target()
            .map(Path::to_path_buf);
        if let Some(target) = target {
            self.open(target, NavKind::Forward);
        }
    }

    pub fn go_up(&self) {
        if let Some(parent) = self.parent() {
            self.navigate(parent);
        }
    }

    pub fn go_home(&self) {
        self.navigate(gtk::glib::home_dir());
    }

    pub fn reload(&self) {
        if let Some(dir) = self.dir() {
            self.open(dir, NavKind::Reload);
        }
    }

    /// Opens `dir` in this pane as a new history entry. If it cannot be read, the pane keeps showing
    /// the previous folder and reports the error, unless there is nothing
    /// valid to keep (first load, or the current folder itself failed).
    pub fn navigate(&self, dir: PathBuf) {
        self.open(dir, NavKind::Visit);
    }

    /// Starts loading `dir` on a worker thread; the UI stays responsive.
    fn open(&self, dir: PathBuf, kind: NavKind) {
        self.load(dir, kind, |dir| (dir.to_path_buf(), list_dir(dir)));
    }

    /// `read` returns the folder it listed, which may differ from `dir`.
    fn load(
        &self,
        dir: PathBuf,
        kind: NavKind,
        read: fn(&Path) -> (PathBuf, Result<DirListing, FsError>),
    ) {
        let id = self.inner.requests.borrow_mut().begin();
        // What changed so far will be in the new listing.
        if self.dir().as_ref() == Some(&dir) {
            self.inner.changes.borrow_mut().clear();
        }

        // Show the spinner only if loading takes a noticeable time, so fast
        // folders don't flicker. A refresh nobody asked for never shows it.
        if kind != NavKind::AutoRefresh {
            let weak = self.downgrade();
            glib::timeout_add_local_once(LOADING_DELAY, move || {
                if let Some(pane) = weak.upgrade() {
                    pane.show_loading(id);
                }
            });
        }

        let weak = self.downgrade();
        glib::spawn_future_local(async move {
            let worker_dir = dir.clone();
            // The worker gets only plain Rust data, never GTK objects.
            let (opened, result) = gio::spawn_blocking(move || read(&worker_dir))
                .await
                .unwrap_or_else(|_| {
                    let error = FsError::Io {
                        path: dir.clone(),
                        source: std::io::Error::other("directory reader stopped unexpectedly"),
                    };
                    (dir.clone(), Err(error))
                });

            let Some(pane) = weak.upgrade() else { return };
            // A newer navigation started meanwhile: drop this stale result.
            if pane.inner.requests.borrow_mut().finish(id) {
                let moved = opened != dir && result.is_ok();
                pane.apply(opened, kind, result);
                if moved {
                    let text = format!("“{}” no longer exists", dir.display());
                    pane.show_message(&text, true);
                }
            }
        });
    }

    /// Applies the result of the newest load, on the main thread.
    fn apply(&self, dir: PathBuf, kind: NavKind, result: Result<DirListing, FsError>) {
        let previous_page = self.inner.page_before_loading.borrow_mut().take();
        match result {
            Ok(listing) => {
                // Going somewhere closes search results; a reload (e.g.
                // after a copy into this folder) keeps them on screen.
                if !matches!(kind, NavKind::Reload | NavKind::AutoRefresh) && self.searching() {
                    self.inner.search.clear();
                    self.inner.stack.set_visible_child_name("list");
                }
                self.inner.state.borrow_mut().complete(dir.clone(), kind);
                let name = format!("Files in {}", dir.display());
                set_accessible_name(&self.inner.column_view, &name);
                // Leave the path bar alone: a path may be being typed there.
                if kind != NavKind::AutoRefresh {
                    self.inner.path_bar.set_path(&dir);
                }
                // A folder loaded: leave the error page if it was showing
                // (rebuild keeps that page only while nothing loaded).
                if self.inner.stack.visible_child_name().as_deref() == Some("error") {
                    self.inner.stack.set_visible_child_name("list");
                    // The folder may be a new one with the same name.
                    self.inner.watch.borrow_mut().take();
                }
                self.watch_folder(&dir, kind, listing.modified);
                self.show_listing(listing, kind);
            }
            Err(err) => {
                self.inner.state.borrow_mut().fail(&dir, kind);
                let current = self.dir();
                if current.is_some() && current.as_ref() != Some(&dir) {
                    // Keep showing the previous folder.
                    if let Some(page) = previous_page {
                        self.inner.stack.set_visible_child_name(&page);
                    }
                    self.show_message(&format!("Cannot open folder: {err}"), true);
                    // This attempt may have replaced a refresh in progress.
                    self.folder_changed();
                } else {
                    if kind != NavKind::AutoRefresh {
                        self.inner.path_bar.set_path(&dir);
                    }
                    self.inner.entries.borrow_mut().clear();
                    self.inner.store.remove_all();
                    self.show_error(&err);
                }
            }
        }
        self.notify_changed();
        // Something may have changed while this load was running.
        self.schedule_refresh();
    }

    /// Watches `dir`, which was just read, unless it is watched already.
    fn watch_folder(&self, dir: &Path, kind: NavKind, modified: Option<SystemTime>) {
        let same_folder = matches!(kind, NavKind::Reload | NavKind::AutoRefresh);
        if same_folder && self.inner.watch.borrow().is_some() {
            return;
        }
        // Dropping the old watch also drops its queued events.
        self.inner.watch.borrow_mut().take();
        if !same_folder {
            self.inner.changes.borrow_mut().clear();
        }
        let weak = self.downgrade();
        let watch = DirWatch::start(dir, move || {
            if let Some(pane) = weak.upgrade() {
                pane.folder_changed();
            }
        });
        let Ok(watch) = watch else { return };
        *self.inner.watch.borrow_mut() = Some(watch);

        // Catch what changed between reading the folder and watching it.
        let weak = self.downgrade();
        let dir = dir.to_path_buf();
        glib::spawn_future_local(async move {
            let checked = dir.clone();
            let now = gio::spawn_blocking(move || dir_modified(&checked)).await;
            if let (Ok(now), Some(pane)) = (now, weak.upgrade())
                && now != modified
                && pane.dir().as_ref() == Some(&dir)
            {
                pane.folder_changed();
            }
        });
    }

    fn folder_changed(&self) {
        self.inner.changes.borrow_mut().changed(Instant::now());
        self.schedule_refresh();
    }

    /// Refreshes once the pending changes, if any, have settled.
    fn schedule_refresh(&self) {
        let Some(wait) = self.inner.changes.borrow().due_in(Instant::now()) else {
            return;
        };
        if !wait.is_zero() {
            if !self.inner.refresh_scheduled.replace(true) {
                let weak = self.downgrade();
                glib::timeout_add_local_once(wait, move || {
                    if let Some(pane) = weak.upgrade() {
                        pane.inner.refresh_scheduled.set(false);
                        pane.schedule_refresh();
                    }
                });
            }
            return;
        }
        // Never replace a load the user asked for, and do no work for a tab
        // nobody sees. The end of the load, or showing the tab, comes back here.
        if self.inner.requests.borrow().any_pending() || !self.inner.root.is_mapped() {
            return;
        }
        if let Some(dir) = self.dir() {
            self.open(dir, NavKind::AutoRefresh);
        }
    }

    fn show_loading(&self, id: RequestId) {
        if !self.inner.requests.borrow().is_pending(id) {
            return;
        }
        *self.inner.page_before_loading.borrow_mut() = self.inner.stack.visible_child_name();
        self.inner.stack.set_visible_child_name("loading");
    }

    /// Double-click or Enter: folders open in the pane, files open in
    /// their default application.
    fn activate(&self, position: u32) {
        let Some(object) = self.inner.store.item(position).and_downcast::<FileObject>() else {
            return;
        };
        let entry = object.entry();
        match entry.kind {
            _ if entry.leads_to_dir() => self.navigate(entry.path.clone()),
            EntryKind::File | EntryKind::Symlink(LinkTarget::File) => self.open_file(entry),
            EntryKind::Symlink(LinkTarget::Broken) => self.show_message(
                &format!("“{}” is a broken link", entry.display_name()),
                true,
            ),
            _ => self.show_message(
                &format!(
                    "“{}” is a special file and cannot be opened",
                    entry.display_name()
                ),
                true,
            ),
        }
    }

    /// Hands the file to the desktop (portal or default app). The path is
    /// passed as a GFile, never through a shell.
    fn open_file(&self, entry: &FileEntry) {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&entry.path)));
        let window = self.inner.root.root().and_downcast::<gtk::Window>();
        let name = entry.display_name().into_owned();
        let weak = self.downgrade();
        launcher.launch(window.as_ref(), None::<&gio::Cancellable>, move |result| {
            if let (Err(err), Some(pane)) = (result, weak.upgrade()) {
                // Closing the "choose an app" dialog is not an error worth showing.
                if !err.matches(gtk::DialogError::Dismissed) {
                    pane.show_message(&format!("Cannot open “{name}”: {}", err.message()), true);
                }
            }
        });
    }

    fn show_listing(&self, listing: DirListing, kind: NavKind) {
        // An automatic refresh keeps a message the user may not have read
        // yet, such as the result of an operation. Only read errors, which
        // are the ones with a tooltip, are out of date by now.
        let message = &self.inner.message;
        let keep = kind == NavKind::AutoRefresh
            && message.is_visible()
            && message.tooltip_text().is_none();
        if !keep || self.inner.pending_message.borrow().is_some() {
            self.hide_message();
        }
        if !listing.errors.is_empty() && !keep {
            let count = listing.errors.len();
            let noun = if count == 1 { "item" } else { "items" };
            self.show_message(&format!("{count} {noun} could not be read"), false);
            let details: Vec<String> = listing.errors.iter().map(ToString::to_string).collect();
            self.inner
                .message
                .set_tooltip_text(Some(&details.join("\n")));
        }

        *self.inner.entries.borrow_mut() = listing.entries;
        self.rebuild();
        self.focus_if_waiting();
    }

    /// Refills the list from the stored listing with the pane's current
    /// sort order and hidden-files setting. No filesystem access.
    fn rebuild(&self) {
        let entries = self.inner.entries.borrow();
        let visible = visible_entries(
            &entries,
            self.inner.show_hidden.get(),
            self.inner.sort.get(),
        );

        // Remember the selection by path; entries that still exist stay
        // selected. A pending entry (just created/renamed) replaces it.
        let pending = self.inner.pending_select.borrow_mut().take();
        let scroll = pending.is_some();
        let selected = pending.unwrap_or_else(|| self.selected_paths());
        let positions = positions_of(&selected, &visible);
        let scroll_target = positions.first().copied().filter(|_| scroll);

        // Replace only the rows that differ, so that the view keeps its
        // scroll position and keyboard cursor.
        let store = &self.inner.store;
        let shown: Vec<FileObject> = store.iter::<FileObject>().flatten().collect();
        let old: Vec<&FileEntry> = shown.iter().map(FileObject::entry).collect();
        for change in list_changes(&old, &visible) {
            let added: Vec<FileObject> = visible[change.added]
                .iter()
                .cloned()
                .map(FileObject::new)
                .collect();
            store.splice(change.position as u32, change.removed as u32, &added);
        }

        let wanted = gtk::Bitset::new_empty();
        for position in positions {
            wanted.add(position);
        }
        if !self.inner.selection.selection().equals(&wanted) {
            let everything = gtk::Bitset::new_range(0, store.n_items());
            self.inner.selection.set_selection(&wanted, &everything);
        }
        if let Some(position) = scroll_target {
            self.inner
                .column_view
                .scroll_to(position, None, gtk::ListScrollFlags::FOCUS, None);
        }

        if visible.is_empty() {
            self.inner.empty_title.set_text(if entries.is_empty() {
                "This folder is empty"
            } else {
                "Only hidden files here"
            });
        }
        // Keep the error page if the folder itself failed to load, and
        // search results while they are shown.
        let page = self.inner.stack.visible_child_name();
        if !matches!(page.as_deref(), Some("error" | "search")) {
            self.inner
                .stack
                .set_visible_child_name(if visible.is_empty() { "empty" } else { "list" });
        }
    }

    fn show_error(&self, err: &FsError) {
        self.hide_message();
        let title = match err {
            FsError::NotFound { .. } => "Folder not found",
            FsError::PermissionDenied { .. } => "Access denied",
            FsError::NotADirectory { .. } => "Not a folder",
            FsError::Io { .. }
            | FsError::AlreadyExists { .. }
            | FsError::Unsupported { .. }
            | FsError::SameLocation { .. }
            | FsError::DestinationInsideSource { .. }
            | FsError::VerificationFailed { .. }
            | FsError::SourceChanged { .. }
            | FsError::SourceNotRemoved { .. }
            | FsError::Archive { .. }
            | FsError::InvalidName { .. } => "Cannot open folder",
        };
        self.inner.error_title.set_text(title);
        self.inner.error_detail.set_text(&err.to_string());
        self.inner.error_detail.set_visible(true);
        self.inner.stack.set_visible_child_name("error");
    }

    /// Shows a message under the list. While a load is in progress the
    /// message waits for it, so the refreshed list does not hide it.
    pub fn show_message(&self, text: &str, is_error: bool) {
        if self.inner.requests.borrow().any_pending() {
            *self.inner.pending_message.borrow_mut() = Some((text.to_owned(), is_error));
            return;
        }
        self.display_message(text, is_error);
    }

    fn display_message(&self, text: &str, is_error: bool) {
        let message = &self.inner.message;
        message.set_text(text);
        message.set_tooltip_text(None);
        if is_error {
            message.add_css_class("error");
        } else {
            message.remove_css_class("error");
        }
        message.set_visible(true);
        let priority = if is_error {
            gtk::AccessibleAnnouncementPriority::High
        } else {
            gtk::AccessibleAnnouncementPriority::Medium
        };
        message.announce(text, priority);
    }

    /// Hides the current message, then shows one that was waiting for the
    /// load that just finished.
    fn hide_message(&self) {
        self.inner.message.set_visible(false);
        if let Some((text, is_error)) = self.inner.pending_message.borrow_mut().take() {
            self.display_message(&text, is_error);
        }
    }
}

/// Centered icon, title and optional detail line.
fn status_page(icon: &str, title: &str) -> (gtk::Box, gtk::Label, gtk::Label) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.set_valign(gtk::Align::Center);
    page.set_halign(gtk::Align::Center);
    page.add_css_class("ff-status-page");

    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(48);
    let title = gtk::Label::new(Some(title));
    title.add_css_class("ff-status-title");
    let detail = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .visible(false)
        .build();

    page.append(&image);
    page.append(&title);
    page.append(&detail);
    (page, title, detail)
}

fn file_columns(selection: &impl IsA<gtk::SelectionModel>, sort: SortOrder) -> gtk::ColumnView {
    let view = gtk::ColumnView::new(Some(selection.clone()));
    view.add_css_class("ff-file-list");
    view.set_vexpand(true);
    // Tab leaves the list instead of walking through its cells.
    view.set_tab_behavior(gtk::ListTabBehavior::Item);

    // Each column gets a sorter only so its header becomes clickable and
    // shows the arrow; the pane does the actual sorting (folders first etc.).
    let header_sorter = || gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal);

    let name = gtk::ColumnViewColumn::new(Some("Name"), Some(name_factory()));
    name.set_expand(true);
    name.set_id(Some("name"));
    name.set_sorter(Some(&header_sorter()));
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
        column.set_id(Some(&title.to_lowercase()));
        column.set_sorter(Some(&header_sorter()));
        view.append_column(&column);
    }

    let sorted = view
        .columns()
        .iter::<gtk::ColumnViewColumn>()
        .flatten()
        .find(|column| column.id().and_then(|id| sort_key_from_id(&id)) == Some(sort.key));
    let direction = match sort.direction {
        SortDirection::Ascending => gtk::SortType::Ascending,
        SortDirection::Descending => gtk::SortType::Descending,
    };
    view.sort_by_column(sorted.as_ref(), direction);
    view
}

fn sort_key_from_id(id: &str) -> Option<SortKey> {
    match id {
        "name" => Some(SortKey::Name),
        "size" => Some(SortKey::Size),
        "type" => Some(SortKey::Type),
        "modified" => Some(SortKey::Modified),
        _ => None,
    }
}

/// Name cell: file icon followed by the name.
pub(super) fn name_factory() -> gtk::SignalListItemFactory {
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
        set_hidden_class(&cell, entry.entry().hidden);
    });
    factory
}

/// Plain text cell filled by `text`.
pub(super) fn label_factory(
    text: impl Fn(&FileEntry) -> String + 'static,
) -> gtk::SignalListItemFactory {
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
            set_hidden_class(&label, entry.entry().hidden);
        }
    });
    factory
}

/// Cells are recycled between rows, so the class is set or cleared every bind.
fn set_hidden_class(widget: &impl IsA<gtk::Widget>, hidden: bool) {
    if hidden {
        widget.add_css_class("ff-hidden-entry");
    } else {
        widget.remove_css_class("ff-hidden-entry");
    }
}

/// The file object and the cell widget of a list item being bound.
fn bound<W: IsA<gtk::Widget>>(item: &gtk::glib::Object) -> Option<(FileObject, W)> {
    let item = item.downcast_ref::<gtk::ListItem>()?;
    Some((item.item().and_downcast()?, item.child().and_downcast()?))
}
