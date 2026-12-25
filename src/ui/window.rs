use gtk::prelude::*;

/// Builds and presents the main window.
pub fn build(app: &gtk::Application) {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("FerroFiles")
        .default_width(1280)
        .default_height(800)
        .build();

    window.set_titlebar(Some(&header_bar()));
    window.set_child(Some(&empty_state()));
    window.present();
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

fn empty_state() -> gtk::Box {
    let container = gtk::Box::new(gtk::Orientation::Vertical, 12);
    container.set_valign(gtk::Align::Center);
    container.set_halign(gtk::Align::Center);
    container.add_css_class("ff-empty");

    let icon = gtk::Image::from_icon_name("folder-symbolic");
    icon.set_pixel_size(64);
    container.append(&icon);
    container.append(&gtk::Label::new(Some("No panes yet")));

    container
}
