use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use ferrofiles::model::resolve_input;
use gtk::prelude::*;

use super::set_accessible_name;

/// One step of the breadcrumb, with the folder it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    pub label: String,
    pub path: PathBuf,
}

/// Splits `path` into breadcrumb steps. Paths inside `home` start at "Home".
pub fn crumbs(path: &Path, home: Option<&Path>) -> Vec<Crumb> {
    let inside_home = home.and_then(|home| Some((home, path.strip_prefix(home).ok()?)));
    let (first, rest) = match inside_home {
        Some((home, rest)) => ((String::from("Home"), home.to_path_buf()), rest),
        None => (
            (String::from("/"), PathBuf::from("/")),
            path.strip_prefix("/").unwrap_or(path),
        ),
    };

    let mut current = first.1.clone();
    let mut result = vec![Crumb {
        label: first.0,
        path: first.1,
    }];
    for component in rest.components() {
        if let Component::Normal(name) = component {
            current.push(name);
            result.push(Crumb {
                label: name.to_string_lossy().into_owned(),
                path: current.clone(),
            });
        }
    }
    result
}

type NavigateFn = Rc<dyn Fn(PathBuf)>;

/// Breadcrumb of a pane's current folder. Clicking a crumb navigates to it;
/// the pencil button switches to a text entry for typing a path.
pub struct PathBar {
    root: gtk::Box,
    edit: gtk::ToggleButton,
    stack: gtk::Stack,
    crumbs_box: gtk::Box,
    entry: gtk::Entry,
    current: Rc<RefCell<PathBuf>>,
    on_navigate: NavigateFn,
}

impl PathBar {
    /// `on_edit_done` is called when the text entry closes, for any reason.
    pub fn new(on_navigate: impl Fn(PathBuf) + 'static, on_edit_done: impl Fn() + 'static) -> Self {
        let on_navigate: NavigateFn = Rc::new(on_navigate);
        let current = Rc::new(RefCell::new(PathBuf::new()));

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        root.add_css_class("ff-path-bar");

        let edit = gtk::ToggleButton::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Type a path")
            .build();
        set_accessible_name(&edit, "Type a path");
        edit.add_css_class("flat");
        edit.add_css_class("ff-path-edit");
        root.append(&edit);

        let crumbs_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        crumbs_box.set_margin_end(6);
        // Long paths scroll inside the bar instead of widening the pane;
        // the scrollbar stays hidden and the deepest folder stays in view.
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .child(&crumbs_box)
            .build();
        // `changed` fires during layout, when a new value would only show
        // at the next layout; scroll right after this one instead.
        scroller.hadjustment().connect_changed(|adj| {
            let adj = adj.downgrade();
            gtk::glib::idle_add_local_once(move || {
                if let Some(adj) = adj.upgrade() {
                    adj.set_value(adj.upper() - adj.page_size());
                }
            });
        });

        let entry = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text("Type a path, e.g. ~/Documents")
            .build();
        set_accessible_name(&entry, "Path");
        entry.add_css_class("ff-path-entry");

        let stack = gtk::Stack::new();
        stack.add_named(&scroller, Some("crumbs"));
        stack.add_named(&entry, Some("entry"));
        root.append(&stack);

        // Pencil toggles between crumbs and the entry.
        edit.connect_toggled({
            let stack = stack.clone();
            let entry = entry.clone();
            let current = current.clone();
            move |edit| {
                if edit.is_active() {
                    entry.set_text(&current.borrow().to_string_lossy());
                    stack.set_visible_child_name("entry");
                    entry.grab_focus();
                    entry.select_region(0, -1);
                } else {
                    stack.set_visible_child_name("crumbs");
                    on_edit_done();
                }
            }
        });

        // Enter navigates to the typed path.
        entry.connect_activate({
            let edit = edit.clone();
            let current = current.clone();
            let on_navigate = on_navigate.clone();
            move |entry| {
                let home = gtk::glib::home_dir();
                let target = resolve_input(&entry.text(), &current.borrow(), &home);
                edit.set_active(false);
                if let Some(target) = target {
                    on_navigate(target);
                }
            }
        });

        // Escape cancels editing.
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed({
            let edit = edit.clone();
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    edit.set_active(false);
                    return gtk::glib::Propagation::Stop;
                }
                gtk::glib::Propagation::Proceed
            }
        });
        entry.add_controller(keys);

        Self {
            root,
            edit,
            stack,
            crumbs_box,
            entry,
            current,
            on_navigate,
        }
    }

    /// Lets the user type a path, starting from the current one.
    pub fn start_edit(&self) {
        self.edit.set_active(true);
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_path(&self, path: &Path) {
        *self.current.borrow_mut() = path.to_path_buf();
        if self.stack.visible_child_name().as_deref() == Some("entry") {
            self.entry.set_text(&path.to_string_lossy());
        }

        while let Some(child) = self.crumbs_box.first_child() {
            self.crumbs_box.remove(&child);
        }

        let home = gtk::glib::home_dir();
        let crumbs = crumbs(path, Some(&home));
        let last = crumbs.len() - 1;

        for (index, crumb) in crumbs.iter().enumerate() {
            // The root crumb is already "/", so it needs no separator after it.
            if index > 0 && crumbs[index - 1].path != Path::new("/") {
                let separator = gtk::Label::new(Some("/"));
                separator.add_css_class("ff-crumb-sep");
                self.crumbs_box.append(&separator);
            }

            let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            if index == 0 && crumb.path == home {
                content.append(&gtk::Image::from_icon_name("user-home-symbolic"));
            }
            content.append(&gtk::Label::new(Some(&crumb.label)));

            let button = gtk::Button::builder()
                .child(&content)
                .tooltip_text(crumb.path.to_string_lossy())
                .build();
            button.add_css_class("flat");
            button.add_css_class(if index == last {
                "ff-crumb-current"
            } else {
                "ff-crumb"
            });
            let target = crumb.path.clone();
            let on_navigate = self.on_navigate.clone();
            button.connect_clicked(move |_| on_navigate(target.clone()));
            self.crumbs_box.append(&button);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(path: &str, home: Option<&str>) -> Vec<String> {
        crumbs(Path::new(path), home.map(Path::new))
            .into_iter()
            .map(|c| c.label)
            .collect()
    }

    #[test]
    fn home_itself_is_a_single_crumb() {
        assert_eq!(labels("/home/ana", Some("/home/ana")), ["Home"]);
    }

    #[test]
    fn paths_inside_home_start_at_home() {
        let result = crumbs(
            Path::new("/home/ana/Projects/app"),
            Some(Path::new("/home/ana")),
        );
        let labels: Vec<_> = result.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Home", "Projects", "app"]);
        assert_eq!(result[2].path, Path::new("/home/ana/Projects/app"));
    }

    #[test]
    fn paths_outside_home_start_at_root() {
        assert_eq!(
            labels("/etc/fonts", Some("/home/ana")),
            ["/", "etc", "fonts"]
        );
        assert_eq!(labels("/", None), ["/"]);
    }

    #[test]
    fn similar_prefix_is_not_home() {
        assert_eq!(
            labels("/home/anabel", Some("/home/ana")),
            ["/", "home", "anabel"]
        );
    }
}
