// SPDX-License-Identifier: GPL-3.0-only
//! ImmichCtrl for Linux phones: your Immich photo library and backup, on GTK4/libadwaita.

mod api;
mod backup;
mod data;
mod rt;
mod ui;

use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gtk::gio;

/// Started at login with --background: back up without opening the window.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

fn main() -> gtk::glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("IMMICHCTRL_LOG").unwrap_or_else(|_| "warn,immichctrl=info".into()))
        .init();
    let _ = rt::rt();
    gio::resources_register_include!("immichctrl.gresource").expect("bundled resources");
    let app = adw::Application::builder()
        .application_id("com.vknxworks.ImmichCtrl")
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|app| {
        let css = gtk::CssProvider::new();
        css.load_from_resource("/com/vknxworks/ImmichCtrl/style.css");
        gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().expect("display"), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
    });
    app.connect_activate(|app| activate(app, !BACKGROUND.swap(false, Ordering::SeqCst)));
    // The browser hands OAuth sign-in back as app.immich:///oauth-callback?…
    app.connect_open(|app, files, _| {
        activate(app, true);
        for f in files {
            let uri = f.uri().to_string();
            if uri.starts_with("app.immich:") {
                if let Some(w) = ui::window::Window::current() {
                    w.oauth_returned(uri);
                }
            }
        }
    });
    let mut args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--background") {
        args.remove(i);
        BACKGROUND.store(true, Ordering::SeqCst);
    }
    app.run_with_args(&args)
}

fn activate(app: &adw::Application, show: bool) {
    if let Some(w) = ui::window::Window::current() {
        if show {
            w.present();
        }
        return;
    }
    let win = ui::window::Window::new(app);
    let p = data::prefs::load();
    if p.background && p.backup_enabled {
        std::mem::forget(app.hold());
    }
    if show {
        win.present();
    }
    win.start();
}
