use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use ferrofiles::config::{self, Preferences, Session};
use ferrofiles::format::format_size;
use gtk::prelude::*;
use gtk::{gio, glib};

use super::pane::FilePane;
use super::pane_tabs::PaneTabs;
use super::preferences;
use super::progress_panel::ProgressPanel;
use super::properties;
use super::set_accessible_name;
use super::shortcuts::{self, Command};
use super::{actions, compare};
use super::{server, session};
use ferrofiles::operations::JobHandle;
use std::cell::RefCell;

/// The two sides and which one is active. The visible tab of the active side
/// is the source of operations; the visible tab of the other, the destination.
pub(super) struct Panes {
    pub(super) sides: [PaneTabs; 2],
    pub(super) active: Cell<usize>,
    nav: NavButtons,
    actions: ActionBar,
    pub(super) progress: ProgressPanel,
    status: StatusBar,
    /// A file operation is running; actions stay disabled until it ends.
    busy: Cell<bool>,
    /// The running job, so it can be cancelled.
    pub(super) job: RefCell<Option<JobHandle>>,
    dirs: SettingsDirs,
    pub(super) preferences: Cell<Preferences>,
}

/// Where settings are kept.
#[derive(Clone)]
pub(super) struct SettingsDirs {
    pub(super) config: PathBuf,
    pub(super) state: PathBuf,
}

impl SettingsDirs {
    /// The user's XDG folders, e.g. `~/.config/ferrofiles` and
    /// `~/.local/state/ferrofiles`.
    fn user() -> Self {
        Self {
            config: glib::user_config_dir().join("ferrofiles"),
            state: glib::user_state_dir().join("ferrofiles"),
        }
    }
}

impl Panes {
    fn activate(&self, index: usize) {
        self.active.set(index);
        for (i, side) in self.sides.iter().enumerate() {
            side.set_active(i == index);
        }
        self.update_controls();
    }

    pub(super) fn active_side(&self) -> &PaneTabs {
        &self.sides[self.active.get()]
    }

    pub(super) fn active_pane(&self) -> FilePane {
        self.active_side().current()
    }

    /// The panes of every tab on both sides.
    pub(super) fn all_panes(&self) -> Vec<FilePane> {
        self.sides.iter().flat_map(PaneTabs::panes).collect()
    }

    /// Applies the preferences to tabs opened from now on and saves them.
    pub(super) fn set_preferences(&self, new: Preferences) {
        self.preferences.set(new);
        for side in &self.sides {
            side.set_new_tab_view(new.new_tabs);
        }
        let path = self.dirs.config.join(Preferences::FILE_NAME);
        if let Err(error) = config::save(&path, &new) {
            self.active_pane()
                .show_message(&format!("Could not save the preferences: {error}"), true);
        }
    }

    pub(super) fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.update_controls();
    }

    /// Syncs toolbar buttons and status bar with the active pane.
    fn update_controls(&self) {
        let pane = self.active_pane();
        let dir = pane.dir();

        self.nav.back.set_sensitive(pane.can_go_back());
        self.nav.forward.set_sensitive(pane.can_go_forward());
        self.nav.up.set_sensitive(pane.parent().is_some());
        self.nav.refresh.set_sensitive(dir.is_some());

        let idle = !self.busy.get();
        // Copy/Move need a selection and a different folder in the other pane.
        let other_dir = self.sides[1 - self.active.get()].current().dir();
        let can_transfer =
            idle && pane.selected_count() > 0 && other_dir.is_some() && other_dir != dir;
        self.actions.copy.set_sensitive(can_transfer);
        self.actions.move_to.set_sensitive(can_transfer);
        self.actions
            .compare
            .set_sensitive(idle && dir.is_some() && other_dir.is_some() && other_dir != dir);
        self.actions
            .create_archive
            .set_sensitive(idle && pane.selected_count() > 0 && other_dir.is_some());
        self.actions
            .extract
            .set_sensitive(idle && pane.selected_count() == 1 && other_dir.is_some());
        self.actions.new_folder.set_sensitive(idle && dir.is_some());
        self.actions
            .trash
            .set_sensitive(idle && pane.selected_count() > 0);
        self.actions
            .rename
            .set_sensitive(idle && pane.selected_count() > 0);
        self.actions
            .properties
            .set_sensitive(!pane.searching() && dir.is_some() && pane.selected_count() <= 1);

        self.status.summary.set_text(&pane.summary());
        let space = dir.as_deref().map(free_space_label).unwrap_or_default();
        self.status.space.set_text(&space);
    }
}

/// Tooltip text followed by the command's key, e.g. "Rename (F2)".
fn with_key(text: &str, command: Option<Command>) -> String {
    match command.and_then(shortcuts::key_label) {
        Some(key) => format!("{text} ({key})"),
        None => text.to_owned(),
    }
}

/// Navigation buttons in the header; they act on the active pane.
#[derive(Clone)]
struct NavButtons {
    back: gtk::Button,
    forward: gtk::Button,
    up: gtk::Button,
    home: gtk::Button,
    refresh: gtk::Button,
}

impl NavButtons {
    fn new() -> Self {
        let button = |icon: &str, tooltip: &str, command: Option<Command>| {
            let button = gtk::Button::from_icon_name(icon);
            button.set_tooltip_text(Some(&with_key(tooltip, command)));
            set_accessible_name(&button, tooltip);
            button.add_css_class("ff-nav-button");
            button
        };
        Self {
            back: button("go-previous-symbolic", "Back", Some(Command::Back)),
            forward: button("go-next-symbolic", "Forward", Some(Command::Forward)),
            up: button("go-up-symbolic", "Parent folder", Some(Command::Parent)),
            home: button("go-home-symbolic", "Home folder", None),
            refresh: button("view-refresh-symbolic", "Refresh", Some(Command::Refresh)),
        }
    }

    fn widget(&self) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for button in [
            &self.back,
            &self.forward,
            &self.up,
            &self.home,
            &self.refresh,
        ] {
            row.append(button);
        }
        row
    }
}

/// Buttons for file operations on the active pane, above the status bar.
struct ActionBar {
    root: gtk::Box,
    copy: gtk::Button,
    move_to: gtk::Button,
    rename: gtk::Button,
    new_folder: gtk::Button,
    trash: gtk::Button,
    compare: gtk::Button,
    properties: gtk::Button,
    /// In the "Archive" menu.
    create_archive: gtk::Button,
    extract: gtk::Button,
}

impl ActionBar {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        root.add_css_class("ff-action-bar");

        let button = |icon: &str, label: &str| {
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            content.append(&gtk::Image::from_icon_name(icon));
            content.append(&gtk::Label::new(Some(label)));
            let button = gtk::Button::builder().child(&content).build();
            button.add_css_class("flat");
            button.add_css_class("ff-action");
            button
        };
        let copy = button("edit-copy-symbolic", "Copy");
        let move_to = button("go-next-symbolic", "Move");
        let rename = button("document-edit-symbolic", "Rename");
        let new_folder = button("folder-new-symbolic", "New folder");
        let trash = button("user-trash-symbolic", "Move to Trash");
        let compare = button("view-dual-symbolic", "Compare");
        let properties = button("document-properties-symbolic", "Properties");
        let create_archive = button("package-x-generic-symbolic", "Create ZIP…");
        let extract = button("folder-open-symbolic", "View and extract…");
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        menu.append(&create_archive);
        menu.append(&extract);
        let popover = gtk::Popover::builder().child(&menu).build();
        for button in [&create_archive, &extract] {
            let popover = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
            });
        }
        let label = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        label.append(&gtk::Image::from_icon_name("package-x-generic-symbolic"));
        label.append(&gtk::Label::new(Some("Archive")));
        let archive = gtk::MenuButton::builder()
            .child(&label)
            .popover(&popover)
            .direction(gtk::ArrowType::Up)
            .tooltip_text("Create or extract ZIP archives")
            .build();
        archive.add_css_class("ff-archive");
        for (button, text, command) in [
            (&copy, "Copy the selection to the other pane", Command::Copy),
            (
                &move_to,
                "Move the selection to the other pane",
                Command::Move,
            ),
            (&rename, "Rename the selection", Command::Rename),
            (&new_folder, "New folder", Command::NewFolder),
            (
                &trash,
                "Move the selection to the trash; it can be restored",
                Command::Trash,
            ),
            (
                &compare,
                "Compare the folders of the two panes",
                Command::Compare,
            ),
            (
                &create_archive,
                "Create a ZIP archive of the selection in the other pane",
                Command::CreateArchive,
            ),
            (
                &extract,
                "Show the selected archive and extract it to the other pane",
                Command::Extract,
            ),
            (
                &properties,
                "Details of the selected item, or of the folder",
                Command::Properties,
            ),
        ] {
            button.set_tooltip_text(Some(&with_key(text, Some(command))));
        }
        for button in [
            &copy,
            &move_to,
            &rename,
            &new_folder,
            &trash,
            &compare,
            &properties,
        ] {
            root.append(button);
        }
        root.insert_child_after(&archive, Some(&compare));

        Self {
            root,
            copy,
            move_to,
            rename,
            new_folder,
            trash,
            compare,
            properties,
            create_archive,
            extract,
        }
    }
}

/// Bottom bar: selection of the active pane and free space on its disk.
struct StatusBar {
    root: gtk::Box,
    summary: gtk::Label,
    space: gtk::Label,
}

impl StatusBar {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.add_css_class("ff-status-bar");

        let summary = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let space = gtk::Label::new(None);
        root.append(&summary);
        root.append(&gtk::Image::from_icon_name("drive-harddisk-symbolic"));
        root.append(&space);

        Self {
            root,
            summary,
            space,
        }
    }
}

/// "418.7 GiB free of 931.5 GiB", or empty when the filesystem does not say.
fn free_space_label(dir: &std::path::Path) -> String {
    let info = gio::File::for_path(dir).query_filesystem_info(
        "filesystem::free,filesystem::size",
        None::<&gio::Cancellable>,
    );
    match info {
        Ok(info) if info.has_attribute("filesystem::size") => format!(
            "{} free of {}",
            format_size(info.attribute_uint64("filesystem::free")),
            format_size(info.attribute_uint64("filesystem::size"))
        ),
        _ => String::new(),
    }
}

/// Builds and presents the main window.
pub fn build(app: &gtk::Application) {
    let (window, _) = create(app, SettingsDirs::user());
    window.present();
}

pub(super) fn create(
    app: &gtk::Application,
    dirs: SettingsDirs,
) -> (gtk::ApplicationWindow, Rc<Panes>) {
    let preferences = config::load::<Preferences>(&dirs.config.join(Preferences::FILE_NAME));
    let session_path = dirs.state.join(Session::FILE_NAME);
    // Only the first window restores and saves the session, so that a second
    // one does not replace it.
    let owns_session = app.windows().is_empty();
    let saved = if owns_session && preferences.value.restore_session {
        config::load::<Session>(&session_path)
    } else {
        config::Loaded {
            value: Session::default(),
            problem: None,
        }
    };
    let session = saved.value.cleaned();
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("FerroFiles")
        .default_width(session.window.width)
        .default_height(session.window.height)
        .maximized(session.window.maximized)
        .build();

    let nav = NavButtons::new();
    let (header, search, preferences_button, server_button) = header_bar(&nav);
    window.set_titlebar(Some(&header));
    let (view, panes) = dual_pane_view(nav, dirs, preferences.value, session);
    window.set_child(Some(&view));
    connect_search(&search, &panes);
    let weak = Rc::downgrade(&panes);
    server_button.connect_clicked(move |_| {
        if let Some(panes) = weak.upgrade() {
            let _ = run_command(&panes, Command::Server);
        }
    });
    let weak = Rc::downgrade(&panes);
    preferences_button.connect_clicked(move |_| {
        if let Some(panes) = weak.upgrade() {
            run_command(&panes, Command::Preferences);
        }
    });
    if let Some(problem) = preferences.problem {
        let message = format!("Using default preferences: {problem}");
        panes.active_pane().show_message(&message, true);
    } else if let Some(problem) = saved.problem {
        let message = format!("Could not reopen the last tabs: {problem}");
        panes.active_pane().show_message(&message, true);
    }
    if owns_session {
        session::track(&window, &panes, session_path);
    }
    install_shortcuts(&window, &panes, &search);
    // Otherwise GTK focuses the first control of the window, which would
    // activate the left side.
    panes.active_side().focus_tabs();
    (window, panes)
}

/// True while keyboard focus is in a text field: keys then belong to it.
fn typing(window: &gtk::Window) -> bool {
    let mut widget = gtk::prelude::GtkWindowExt::focus(window);
    while let Some(current) = widget {
        if current.is::<gtk::Editable>() {
            return true;
        }
        widget = current.parent();
    }
    false
}

/// True if Tab should switch panes: a file list has the focus, or nothing.
fn in_file_list(window: &gtk::Window) -> bool {
    gtk::prelude::GtkWindowExt::focus(window).is_none_or(|widget| {
        widget.is::<gtk::ColumnView>() || widget.ancestor(gtk::ColumnView::static_type()).is_some()
    })
}

/// Window-wide shortcuts, handled before the focused widget sees the key
/// (so Tab switches panes) except while typing in a text field.
fn install_shortcuts(
    window: &gtk::ApplicationWindow,
    panes: &Rc<Panes>,
    search: &gtk::SearchEntry,
) {
    let controller = gtk::ShortcutController::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    for &(accel, command) in shortcuts::SHORTCUTS {
        let Some(trigger) = gtk::ShortcutTrigger::parse_string(accel) else {
            continue;
        };
        let weak = Rc::downgrade(panes);
        let window = window.clone();
        let search = search.clone();
        let action = gtk::CallbackAction::new(move |_, _| match weak.upgrade() {
            Some(_) if command == Command::Find && !typing(window.upcast_ref()) => {
                search.grab_focus();
                glib::Propagation::Stop
            }
            Some(_) if command == Command::SwitchPane && !in_file_list(window.upcast_ref()) => {
                glib::Propagation::Proceed
            }
            Some(panes) if !typing(window.upcast_ref()) => run_command(&panes, command),
            _ => glib::Propagation::Proceed,
        });
        controller.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(action)));
    }
    window.add_controller(controller);
}

pub(super) fn run_command(panes: &Rc<Panes>, command: Command) -> glib::Propagation {
    let button = match command {
        Command::SwitchPane => {
            let other = 1 - panes.active.get();
            panes.activate(other);
            panes.sides[other].current().focus_list();
            return glib::Propagation::Stop;
        }
        Command::NewTab => {
            panes.active_side().duplicate_tab();
            return glib::Propagation::Stop;
        }
        Command::CloseTab => {
            panes.active_side().close_current();
            return glib::Propagation::Stop;
        }
        Command::NextTab => {
            panes.active_side().cycle(1);
            return glib::Propagation::Stop;
        }
        Command::PreviousTab => {
            panes.active_side().cycle(-1);
            return glib::Propagation::Stop;
        }
        Command::EditPath => {
            panes.active_pane().edit_path();
            return glib::Propagation::Stop;
        }
        Command::Server => {
            let pane = panes.active_pane();
            let parent = pane.widget().root().and_downcast::<gtk::Window>();
            match server::default_options() {
                Ok(options) => server::show(parent.as_ref(), panes, options),
                Err(error) => pane.show_message(&format!("Cannot use SSH: {error}"), true),
            }
            return glib::Propagation::Stop;
        }
        Command::Preferences => {
            let parent = panes.active_side().widget().root().and_downcast();
            let weak = Rc::downgrade(panes);
            preferences::show(parent.as_ref(), panes.preferences.get(), move |new| {
                if let Some(panes) = weak.upgrade() {
                    panes.set_preferences(new);
                }
            });
            return glib::Propagation::Stop;
        }
        Command::Cancel => {
            let pane = panes.active_pane();
            if let Some(job) = panes.job.borrow().as_ref() {
                job.cancel();
                panes.progress.cancelling();
            } else if pane.searching() {
                // First Esc stops a running search, the next closes it.
                if !pane.stop_search() {
                    pane.close_search();
                }
            } else {
                pane.selection().unselect_all();
            }
            return glib::Propagation::Stop;
        }
        // Handled in install_shortcuts, where the search field is known.
        Command::Find => return glib::Propagation::Proceed,
        Command::Parent => &panes.nav.up,
        Command::Back => &panes.nav.back,
        Command::Forward => &panes.nav.forward,
        Command::Refresh => &panes.nav.refresh,
        Command::Rename => &panes.actions.rename,
        Command::Copy => &panes.actions.copy,
        Command::Move => &panes.actions.move_to,
        Command::NewFolder => &panes.actions.new_folder,
        Command::Trash => &panes.actions.trash,
        Command::Compare => &panes.actions.compare,
        Command::CreateArchive => &panes.actions.create_archive,
        Command::Extract => &panes.actions.extract,
        Command::Properties => &panes.actions.properties,
    };
    // Same rules as the mouse: a disabled button means "not now".
    if button.is_sensitive() {
        button.emit_clicked();
        glib::Propagation::Stop
    } else {
        glib::Propagation::Proceed
    }
}

fn dual_pane_view(
    nav: NavButtons,
    dirs: SettingsDirs,
    preferences: Preferences,
    mut session: Session,
) -> (gtk::Box, Rc<Panes>) {
    let home = glib::home_dir();
    let right_dir = glib::user_special_dir(glib::UserDirectory::Downloads)
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| home.clone());

    session.sides.resize_with(2, Default::default);
    let side = |index: usize, default_dir| {
        PaneTabs::new(&session.sides[index], default_dir, preferences.new_tabs)
    };
    let panes = Rc::new(Panes {
        sides: [side(0, &home), side(1, &right_dir)],
        active: Cell::new(0),
        nav,
        actions: ActionBar::new(),
        progress: ProgressPanel::new(),
        status: StatusBar::new(),
        busy: Cell::new(false),
        job: RefCell::default(),
        dirs,
        preferences: Cell::new(preferences),
    });

    // Cancel asks the worker to stop at its next check; it still reports
    // which items were done.
    let weak = Rc::downgrade(&panes);
    panes.progress.cancel_button().connect_clicked(move |_| {
        if let Some(panes) = weak.upgrade()
            && let Some(job) = panes.job.borrow().as_ref()
        {
            job.cancel();
            panes.progress.cancelling();
        }
    });

    for (button, kind) in [
        (&panes.actions.copy, actions::Transfer::Copy),
        (&panes.actions.move_to, actions::Transfer::Move),
    ] {
        let weak = Rc::downgrade(&panes);
        button.connect_clicked(move |_| {
            if let Some(panes) = weak.upgrade() {
                actions::copy_or_move(&panes, kind);
            }
        });
    }
    let weak = Rc::downgrade(&panes);
    panes.actions.trash.connect_clicked(move |_| {
        if let Some(panes) = weak.upgrade() {
            actions::trash(&panes);
        }
    });
    let weak = Rc::downgrade(&panes);
    panes.actions.new_folder.connect_clicked(move |_| {
        if let Some(panes) = weak.upgrade() {
            actions::new_folder(&panes);
        }
    });
    let weak = Rc::downgrade(&panes);
    panes.actions.create_archive.connect_clicked(move |_| {
        if let Some(panes) = weak.upgrade() {
            actions::create_archive(&panes);
        }
    });
    let weak = Rc::downgrade(&panes);
    panes.actions.extract.connect_clicked(move |_| {
        if let Some(panes) = weak.upgrade() {
            actions::extract(&panes);
        }
    });
    let weak = Rc::downgrade(&panes);
    panes.actions.compare.connect_clicked(move |button| {
        let Some(panes) = weak.upgrade() else { return };
        let dir = |side: usize| panes.sides[side].current().dir();
        if let (Some(left), Some(right)) = (dir(0), dir(1)) {
            let window = button.root().and_downcast::<gtk::Window>();
            compare::show(window.as_ref(), left, right);
        }
    });
    let weak = Rc::downgrade(&panes);
    panes.actions.properties.connect_clicked(move |button| {
        let Some(panes) = weak.upgrade() else { return };
        let pane = panes.active_pane();
        let selected = pane.selected_entries().into_iter().next();
        if let Some(path) = selected.map(|entry| entry.path).or_else(|| pane.dir()) {
            let window = button.root().and_downcast::<gtk::Window>();
            properties::show(window.as_ref(), path);
        }
    });
    let weak = Rc::downgrade(&panes);
    panes.actions.rename.connect_clicked(move |_| {
        if let Some(panes) = weak.upgrade() {
            actions::rename(&panes);
        }
    });

    // Toolbar buttons act on whichever pane is active.
    for (button, action) in [
        (&panes.nav.back, FilePane::go_back as fn(&FilePane)),
        (&panes.nav.forward, FilePane::go_forward),
        (&panes.nav.up, FilePane::go_up),
        (&panes.nav.home, FilePane::go_home),
        (&panes.nav.refresh, FilePane::reload),
    ] {
        let weak = Rc::downgrade(&panes);
        button.connect_clicked(move |_| {
            if let Some(panes) = weak.upgrade() {
                action(&panes.active_pane());
            }
        });
    }

    for (index, side) in panes.sides.iter().enumerate() {
        // Clicking anywhere in a side, or moving keyboard focus into it, activates it.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&panes);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(panes) = weak.upgrade() {
                panes.activate(index);
            }
        });
        side.widget().add_controller(click);

        // Mouse side buttons: back (8) and forward (9) in the visible tab.
        let side_buttons = gtk::GestureClick::builder().button(0).build();
        let weak = Rc::downgrade(&panes);
        side_buttons.connect_pressed(move |gesture, _, _, _| {
            let Some(panes) = weak.upgrade() else { return };
            let pane = panes.sides[index].current();
            match gesture.current_button() {
                8 => pane.go_back(),
                9 => pane.go_forward(),
                _ => {}
            }
        });
        side.widget().add_controller(side_buttons);

        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(&panes);
        focus.connect_enter(move |_| {
            if let Some(panes) = weak.upgrade() {
                panes.activate(index);
            }
        });
        side.widget().add_controller(focus);

        // Both sides matter: Copy/Move depend on both folders.
        let weak = Rc::downgrade(&panes);
        side.connect_changed(move || {
            if let Some(panes) = weak.upgrade() {
                panes.update_controls();
            }
        });
    }
    panes.activate(session.active_side);
    let active = panes.active_side().clone();
    glib::idle_add_local_once(move || active.current().focus_list());

    let paned = gtk::Paned::builder()
        .orientation(gtk::Orientation::Horizontal)
        .start_child(panes.sides[0].widget())
        .end_child(panes.sides[1].widget())
        .resize_start_child(true)
        .resize_end_child(true)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .wide_handle(true)
        .vexpand(true)
        .build();
    paned.add_css_class("ff-panes");

    // Split evenly on the first frame that has a real width.
    paned.add_tick_callback(|paned, _| {
        if paned.width() == 0 {
            return glib::ControlFlow::Continue;
        }
        paned.set_position(paned.width() / 2);
        glib::ControlFlow::Break
    });

    let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
    view.append(&paned);
    view.append(panes.progress.widget());
    view.append(&panes.actions.root);
    view.append(&panes.status.root);

    // The panes live as long as the widget tree that shows them.
    let keep_alive = panes.clone();
    view.connect_destroy(move |_| {
        let _ = &keep_alive;
    });

    (view, panes)
}

/// Enter in the search field searches below the active pane's folder;
/// Esc there clears it and closes the results.
fn connect_search(search: &gtk::SearchEntry, panes: &Rc<Panes>) {
    let weak = Rc::downgrade(panes);
    search.connect_activate(move |entry| {
        if let Some(panes) = weak.upgrade() {
            panes.active_pane().search(&entry.text());
        }
    });
    let weak = Rc::downgrade(panes);
    search.connect_stop_search(move |entry| {
        entry.set_text("");
        if let Some(panes) = weak.upgrade() {
            let pane = panes.active_pane();
            pane.close_search();
            pane.focus_list();
        }
    });
}

fn header_bar(nav: &NavButtons) -> (gtk::HeaderBar, gtk::SearchEntry, gtk::Button, gtk::Button) {
    let header = gtk::HeaderBar::new();
    header.add_css_class("ff-header");

    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    brand.add_css_class("ff-brand");
    let logo = gtk::Image::from_icon_name("folder-symbolic");
    logo.set_pixel_size(20);
    brand.append(&logo);
    // At small sizes font hinting snaps the tops of F and l to the same pixel
    // row, which looks clipped; 1.3x leaves room for the real letter shapes.
    let title = gtk::Label::new(Some("FerroFiles"));
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrFloat::new_scale(1.3));
    attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
    title.set_attributes(Some(&attrs));
    brand.append(&title);
    header.pack_start(&brand);

    header.pack_start(&nav.widget());

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search in this folder and below… (Ctrl+F)")
        .tooltip_text("Type a name or part of it, then Enter. Wildcards: *.rs, photo-??.jpg")
        .hexpand(true)
        .build();
    set_accessible_name(&search, "Search in this folder and below");
    search.add_css_class("ff-search");
    header.set_title_widget(Some(&search));

    let preferences = gtk::Button::from_icon_name("emblem-system-symbolic");
    preferences.set_tooltip_text(Some(&with_key("Preferences", Some(Command::Preferences))));
    set_accessible_name(&preferences, "Preferences");
    preferences.add_css_class("flat");
    header.pack_end(&preferences);
    let server = gtk::Button::from_icon_name("network-server-symbolic");
    server.set_tooltip_text(Some(&with_key("Files on a server", Some(Command::Server))));
    set_accessible_name(&server, "Files on a server");
    server.add_css_class("flat");
    header.pack_end(&server);

    (header, search, preferences, server)
}
