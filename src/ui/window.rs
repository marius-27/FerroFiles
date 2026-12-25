use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::pane::FilePane;

/// The two panes and which one is active (the source of operations).
struct Panes {
    panes: [FilePane; 2],
    active: Cell<usize>,
}

impl Panes {
    fn activate(&self, index: usize) {
        self.active.set(index);
        for (i, pane) in self.panes.iter().enumerate() {
            pane.set_active(i == index);
        }
    }
}

/// Builds and presents the main window.
pub fn build(app: &gtk::Application) {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("FerroFiles")
        .default_width(1280)
        .default_height(800)
        .build();

    window.set_titlebar(Some(&header_bar()));
    window.set_child(Some(&dual_pane_view()));
    window.present();
}

fn dual_pane_view() -> gtk::Paned {
    let home = glib::home_dir();
    let right_dir = glib::user_special_dir(glib::UserDirectory::Downloads)
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| home.clone());

    let panes = Rc::new(Panes {
        panes: [FilePane::new(&home), FilePane::new(&right_dir)],
        active: Cell::new(0),
    });

    for (index, pane) in panes.panes.iter().enumerate() {
        // Clicking anywhere in a pane, or moving keyboard focus into it, activates it.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&panes);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(panes) = weak.upgrade() {
                panes.activate(index);
            }
        });
        pane.widget().add_controller(click);

        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(&panes);
        focus.connect_enter(move |_| {
            if let Some(panes) = weak.upgrade() {
                panes.activate(index);
            }
        });
        pane.widget().add_controller(focus);
    }
    panes.activate(0);

    let paned = gtk::Paned::builder()
        .orientation(gtk::Orientation::Horizontal)
        .start_child(panes.panes[0].widget())
        .end_child(panes.panes[1].widget())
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

    // The panes live as long as the widget tree that shows them.
    let keep_alive = panes.clone();
    paned.connect_destroy(move |_| {
        let _ = &keep_alive;
    });

    paned
}

fn header_bar() -> gtk::HeaderBar {
    let header = gtk::HeaderBar::new();
    header.add_css_class("ff-header");

    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    brand.add_css_class("ff-brand");
    brand.append(&gtk::Image::from_icon_name("folder-symbolic"));
    brand.append(&gtk::Label::new(Some("FerroFiles")));
    header.pack_start(&brand);

    // Navigation is wired up in feat/navigation; until then the buttons stay disabled.
    let nav = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for (icon, tooltip) in [
        ("go-previous-symbolic", "Back"),
        ("go-next-symbolic", "Forward"),
        ("go-up-symbolic", "Parent folder"),
        ("view-refresh-symbolic", "Refresh"),
    ] {
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(tooltip));
        button.add_css_class("ff-nav-button");
        button.set_sensitive(false);
        nav.append(&button);
    }
    header.pack_start(&nav);

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search files and folders…")
        .hexpand(true)
        .sensitive(false)
        .build();
    search.add_css_class("ff-search");
    header.set_title_widget(Some(&search));

    header
}
