mod actions;
mod batch_rename;
mod compare;
mod entry_display;
mod extract;
mod file_object;
mod jobs;
mod name_dialog;
mod pane;
mod pane_tabs;
mod path_bar;
mod preferences;
mod progress_panel;
mod properties;
mod search_view;
mod server;
mod session;
mod shortcuts;
mod table;
#[cfg(test)]
mod tests;
pub mod window;

use gtk::gdk;
use gtk::prelude::*;

/// Names `widget` for screen readers. Needed where no visible text does it,
/// such as buttons with only an icon.
fn set_accessible_name(widget: &impl IsA<gtk::Accessible>, name: &str) {
    widget.update_property(&[gtk::accessible::Property::Label(name)]);
}

/// Loads the application stylesheet and prefers the dark variant of the theme.
pub fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("../../assets/style.css"));

    let Some(display) = gdk::Display::default() else {
        return;
    };
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    if let Some(settings) = gtk::Settings::default() {
        // The stylesheet builds on GTK's own theme. Desktop themes such as a
        // light Breeze would put dark text on its dark background.
        settings.set_gtk_theme_name(Some("Default"));
        settings.set_gtk_interface_color_scheme(gtk::InterfaceColorScheme::Dark);
    }
}
