mod ui;

use gtk::glib;
use gtk::prelude::*;

/// Provisional application ID; replace it before distribution.
const APP_ID: &str = "io.github.ferrofiles.FerroFiles";

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id(APP_ID).build();

    app.connect_startup(|_| ui::load_css());
    app.connect_activate(ui::window::build);

    app.run()
}
