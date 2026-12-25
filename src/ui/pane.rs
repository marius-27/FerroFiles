use std::path::Path;

use gtk::prelude::*;

use super::path_bar::PathBar;

/// One file panel: breadcrumb on top, folder contents below.
/// Each pane keeps its own folder and state.
pub struct FilePane {
    root: gtk::Box,
    path_bar: PathBar,
}

impl FilePane {
    pub fn new(dir: &Path) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("ff-pane");

        let path_bar = PathBar::new();
        root.append(path_bar.widget());

        let content = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        root.append(&content);

        let pane = Self { root, path_bar };
        pane.show_dir(dir);
        pane
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_active(&self, active: bool) {
        if active {
            self.root.add_css_class("active");
        } else {
            self.root.remove_css_class("active");
        }
    }

    fn show_dir(&self, dir: &Path) {
        self.path_bar.set_path(dir);
    }
}
