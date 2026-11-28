mod app;
mod audio;
mod bridge;
mod canvas;
mod doc;
mod inspector;
mod midi;
mod render;
mod settings;
mod spectro;
mod timing;
mod ui;

use gtk::prelude::*;

fn main() -> gtk::glib::ExitCode {
    let port = std::env::var("SHELLY_EDITOR_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(47321);
    let app = gtk::Application::builder()
        .application_id("org.bbmods.ChartEditor")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |a| ui::Ui::build(a, port));
    app.run_with_args::<&str>(&[])
}
