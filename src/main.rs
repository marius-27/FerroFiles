mod ui;

use gtk::glib;
use gtk::prelude::*;

/// Also the name of the desktop file and icon in `data/`.
const APP_ID: &str = "io.github.marius_27.FerroFiles";

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id(APP_ID).build();

    app.set_version(env!("CARGO_PKG_VERSION"));
    app.connect_startup(|_| {
        ui::load_css();
        gtk::Window::set_default_icon_name(APP_ID);
    });
    app.connect_activate(ui::window::build);

    app.run()
}
