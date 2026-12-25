use std::path::{Component, Path, PathBuf};

use gtk::prelude::*;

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

/// Read-only breadcrumb showing a pane's current folder.
pub struct PathBar {
    frame: gtk::ScrolledWindow,
    root: gtk::Box,
}

impl PathBar {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        root.set_margin_end(6);

        // Long paths scroll inside the bar instead of widening the pane;
        // the scrollbar stays hidden and the deepest folder stays in view.
        let frame = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .child(&root)
            .build();
        frame.add_css_class("ff-path-bar");
        frame
            .hadjustment()
            .connect_changed(|adj| adj.set_value(adj.upper() - adj.page_size()));

        Self { frame, root }
    }

    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.frame
    }

    pub fn set_path(&self, path: &Path) {
        while let Some(child) = self.root.first_child() {
            self.root.remove(&child);
        }

        let home = gtk::glib::home_dir();
        let crumbs = crumbs(path, Some(&home));
        let last = crumbs.len() - 1;

        for (index, crumb) in crumbs.iter().enumerate() {
            // The root crumb is already "/", so it needs no separator after it.
            if index > 0 && crumbs[index - 1].path != Path::new("/") {
                let separator = gtk::Label::new(Some("/"));
                separator.add_css_class("ff-crumb-sep");
                self.root.append(&separator);
            }

            let item = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            item.add_css_class(if index == last {
                "ff-crumb-current"
            } else {
                "ff-crumb"
            });
            if index == 0 && crumb.path == home {
                item.append(&gtk::Image::from_icon_name("user-home-symbolic"));
            }
            let label = gtk::Label::new(Some(&crumb.label));
            item.append(&label);
            item.set_tooltip_text(Some(&crumb.path.to_string_lossy()));
            self.root.append(&item);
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
