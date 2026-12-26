mod ui;

use ferrofiles::remote::askpass;
use gtk::glib;
use gtk::prelude::*;

/// Also the name of the desktop file and icon in `data/`.
const APP_ID: &str = "io.github.marius_27.FerroFiles";

fn main() -> glib::ExitCode {
    // Run by ssh, to ask the FerroFiles window that started it.
    if let Some(socket) = std::env::var_os(askpass::SOCKET_VARIABLE) {
        let question = std::env::args_os().nth(1).unwrap_or_default();
        return if askpass::ask(&socket, &question) {
            glib::ExitCode::SUCCESS
        } else {
            glib::ExitCode::FAILURE
        };
    }

    let app = gtk::Application::builder().application_id(APP_ID).build();

    app.set_version(env!("CARGO_PKG_VERSION"));
    app.connect_startup(|_| {
        ui::load_css();
        gtk::Window::set_default_icon_name(APP_ID);
    });
    app.connect_activate(ui::window::build);

    app.run()
}
