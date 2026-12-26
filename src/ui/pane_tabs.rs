//! One side of the window: a row of tabs, each with its own [`FilePane`].
//! Folder, history, selection and search belong to the tab, so tabs are
//! independent. A side always has at least one tab.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ferrofiles::config::{SideState, TabState};
use ferrofiles::model::ViewOptions;
use gtk::prelude::*;

use super::pane::FilePane;
use super::set_accessible_name;

struct Tab {
    pane: FilePane,
    title: gtk::Label,
    close: gtk::Button,
}

/// Cloning gives another handle to the same side.
#[derive(Clone)]
pub struct PaneTabs {
    inner: Rc<Inner>,
}

struct Inner {
    root: gtk::Box,
    notebook: gtk::Notebook,
    /// In opening order; the notebook knows the order on screen.
    tabs: RefCell<Vec<Tab>>,
    /// How tabs opened from now on show their folder.
    new_tab_view: Cell<ViewOptions>,
    /// Called when a tab changes in any way or another one is shown.
    on_changed: RefCell<Vec<Box<dyn Fn()>>>,
}

impl PaneTabs {
    /// Opens the tabs of `state`, or one showing `default_dir` if it has none.
    pub fn new(state: &SideState, default_dir: &Path, new_tab_view: ViewOptions) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("ff-pane");

        // Focusable: otherwise the notebook traps Tab inside its page.
        let notebook = gtk::Notebook::builder()
            .scrollable(true)
            .show_border(false)
            .vexpand(true)
            .build();
        notebook.add_css_class("ff-tabs");
        root.append(&notebook);

        let new_tab = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("New tab (Ctrl+T)")
            .valign(gtk::Align::Center)
            .build();
        set_accessible_name(&new_tab, "New tab");
        new_tab.add_css_class("flat");
        new_tab.add_css_class("ff-new-tab");
        notebook.set_action_widget(&new_tab, gtk::PackType::End);

        let side = Self {
            inner: Rc::new(Inner {
                root,
                notebook,
                tabs: RefCell::default(),
                new_tab_view: Cell::new(new_tab_view),
                on_changed: RefCell::default(),
            }),
        };

        let weak = Rc::downgrade(&side.inner);
        new_tab.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                Self { inner }.duplicate_tab();
            }
        });
        // `notify::page` comes after the switch; `switch-page` before it.
        let weak = Rc::downgrade(&side.inner);
        side.inner.notebook.connect_page_notify(move |notebook| {
            if let Some(inner) = weak.upgrade() {
                let side = Self { inner };
                if notebook.is_mapped() {
                    side.current().focus_list();
                }
                side.notify_changed();
            }
        });

        for tab in &state.tabs {
            side.add_tab(&tab.folder, tab.view);
        }
        if state.tabs.is_empty() {
            side.add_tab(default_dir, new_tab_view);
        }
        let notebook = &side.inner.notebook;
        notebook.set_current_page(u32::try_from(state.active_tab).ok());
        side
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.inner.root
    }

    pub fn connect_changed(&self, callback: impl Fn() + 'static) {
        self.inner.on_changed.borrow_mut().push(Box::new(callback));
    }

    pub fn set_new_tab_view(&self, view: ViewOptions) {
        self.inner.new_tab_view.set(view);
    }

    pub fn set_active(&self, active: bool) {
        if active {
            self.inner.root.add_css_class("active");
        } else {
            self.inner.root.remove_css_class("active");
        }
    }

    /// Focuses the row of tabs, which works before any folder is loaded.
    pub fn focus_tabs(&self) {
        self.inner.notebook.grab_focus();
    }

    /// The pane in the visible tab.
    pub fn current(&self) -> FilePane {
        let notebook = &self.inner.notebook;
        let page = notebook.nth_page(notebook.current_page());
        let tabs = self.inner.tabs.borrow();
        tabs.iter()
            .find(|tab| page.as_ref() == Some(tab.pane.widget().upcast_ref()))
            // Only while a page is being added or removed.
            .unwrap_or(&tabs[0])
            .pane
            .clone()
    }

    /// The panes of all tabs, in the order shown.
    pub fn panes(&self) -> Vec<FilePane> {
        let notebook = &self.inner.notebook;
        let mut panes: Vec<FilePane> = self
            .inner
            .tabs
            .borrow()
            .iter()
            .map(|tab| tab.pane.clone())
            .collect();
        panes.sort_by_key(|pane| notebook.page_num(pane.widget()));
        panes
    }

    /// The open tabs, for the next session.
    pub fn state(&self) -> SideState {
        SideState {
            active_tab: self.inner.notebook.current_page().unwrap_or(0) as usize,
            tabs: self
                .panes()
                .iter()
                .map(|pane| TabState {
                    folder: pane.session_dir(),
                    view: pane.view(),
                })
                .collect(),
        }
    }

    /// Opens a tab showing the current tab's folder and switches to it.
    pub fn duplicate_tab(&self) {
        let dir = self.current().dir().unwrap_or_else(gtk::glib::home_dir);
        let page = self.add_tab(&dir, self.inner.new_tab_view.get());
        self.inner.notebook.set_current_page(Some(page));
    }

    /// Closes the visible tab. The last tab of a side stays open.
    pub fn close_current(&self) {
        self.close(&self.current());
    }

    /// Shows the next (`step` 1) or previous (-1) tab, wrapping around.
    pub fn cycle(&self, step: i32) {
        let notebook = &self.inner.notebook;
        let count = notebook.n_pages() as i32;
        let current = notebook.current_page().unwrap_or(0) as i32;
        notebook.set_current_page(Some((current + step).rem_euclid(count) as u32));
    }

    fn add_tab(&self, dir: &Path, view: ViewOptions) -> u32 {
        let pane = FilePane::new(dir, view);

        let title = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .width_chars(8)
            .max_width_chars(20)
            .hexpand(true)
            .build();
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Close tab (Ctrl+W)")
            .valign(gtk::Align::Center)
            .focusable(false)
            .build();
        set_accessible_name(&close, "Close tab");
        close.add_css_class("flat");
        close.add_css_class("ff-tab-close");
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        header.append(&title);
        header.append(&close);
        set_title(&title, dir);

        let weak_side = Rc::downgrade(&self.inner);
        let weak_pane = pane.downgrade();
        let close_tab = move || {
            if let (Some(inner), Some(pane)) = (weak_side.upgrade(), weak_pane.upgrade()) {
                Self { inner }.close(&pane);
            }
        };
        close.connect_clicked({
            let close_tab = close_tab.clone();
            move |_| close_tab()
        });
        let middle_click = gtk::GestureClick::builder().button(2).build();
        middle_click.connect_released(move |_, _, _, _| close_tab());
        header.add_controller(middle_click);

        // Any change in the tab: new folder, contents or selection.
        let weak_side = Rc::downgrade(&self.inner);
        let weak_pane = pane.downgrade();
        let changed = move || {
            if let (Some(inner), Some(pane)) = (weak_side.upgrade(), weak_pane.upgrade()) {
                Self { inner }.tab_changed(&pane);
            }
        };
        pane.connect_changed(changed.clone());
        pane.selection().connect_selection_changed({
            let changed = changed.clone();
            move |_, _, _| changed()
        });
        pane.selection()
            .connect_items_changed(move |_, _, _, _| changed());

        let widget = pane.widget().clone();
        // Listed before it is shown: the notebook reports the first page.
        self.inner
            .tabs
            .borrow_mut()
            .push(Tab { pane, title, close });
        let notebook = &self.inner.notebook;
        let position = notebook.current_page().map(|page| page + 1);
        let page = notebook.insert_page(&widget, Some(&header), position);
        notebook.set_tab_reorderable(&widget, true);
        self.update_close_buttons();
        page
    }

    fn close(&self, pane: &FilePane) {
        let removed = {
            let mut tabs = self.inner.tabs.borrow_mut();
            if tabs.len() < 2 {
                return;
            }
            let Some(index) = tabs
                .iter()
                .position(|tab| tab.pane.widget() == pane.widget())
            else {
                return;
            };
            tabs.remove(index)
        };
        // A search still running in the tab would work for nobody.
        removed.pane.stop_search();
        let notebook = &self.inner.notebook;
        notebook.remove_page(notebook.page_num(removed.pane.widget()));
        self.update_close_buttons();
        self.current().focus_list();
        self.notify_changed();
    }

    fn update_close_buttons(&self) {
        let tabs = self.inner.tabs.borrow();
        for tab in tabs.iter() {
            tab.close.set_visible(tabs.len() > 1);
        }
    }

    fn tab_changed(&self, pane: &FilePane) {
        if let Some(dir) = pane.dir()
            && let Some(tab) = self
                .inner
                .tabs
                .borrow()
                .iter()
                .find(|tab| tab.pane.widget() == pane.widget())
        {
            set_title(&tab.title, &dir);
        }
        self.notify_changed();
    }

    fn notify_changed(&self) {
        for callback in self.inner.on_changed.borrow().iter() {
            callback();
        }
    }
}

/// The folder's name, with the full path as tooltip.
fn set_title(label: &gtk::Label, dir: &Path) {
    let name = dir
        .file_name()
        .map_or_else(|| PathBuf::from("/"), PathBuf::from);
    label.set_text(&name.to_string_lossy());
    label.set_tooltip_text(Some(&dir.to_string_lossy()));
}
