// SPDX-License-Identifier: GPL-3.0-only
//! ImmichCtrl for Linux phones: your Immich photo library and backup, on GTK4/libadwaita.

mod api;
mod backup;
mod i18n;
mod data;
mod rt;
mod theme;
mod ui;

use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gtk::gio;

/// Started at login with --background: back up without opening the window.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

/// IMMICHCTRL_TEST=1: a separate instance for testing (its own app ID and keyring items; point
/// XDG_CONFIG_HOME, XDG_DATA_HOME and XDG_CACHE_HOME at a temporary folder too). It never
/// touches the ImmichCtrl you use or its accounts.
pub fn test_mode() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("IMMICHCTRL_TEST").is_some())
}

/// The application ID (also the keyring items' "application" attribute).
pub fn app_id() -> &'static str {
    if test_mode() { "com.vknxworks.ImmichCtrl.Test" } else { "com.vknxworks.ImmichCtrl" }
}

fn main() -> gtk::glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("IMMICHCTRL_LOG").unwrap_or_else(|_| "warn,immichctrl=info".into()))
        .init();
    let _ = rt::rt();
    gio::resources_register_include!("immichctrl.gresource").expect("bundled resources");
    let app = adw::Application::builder()
        .application_id(app_id())
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|app| {
        let p = data::prefs::load();
        // Icons ship inside the binary, so the phone's icon theme needn't have them.
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&display).add_resource_path("/com/vknxworks/ImmichCtrl/icons");
        }
        theme::init("/com/vknxworks/ImmichCtrl", &p.theme, p.wallpaper_colour, p.reduce_transparency);
        ui::util::tick_switches();
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
    });
    app.connect_activate(|app| activate(app, !BACKGROUND.swap(false, Ordering::SeqCst)));
    // The browser hands OAuth sign-in back as app.immich:///oauth-callback?…
    app.connect_open(|app, files, _| {
        activate(app, true);
        let mut paths = vec![];
        for f in files {
            let uri = f.uri().to_string();
            if uri.starts_with("app.immich:") {
                if let Some(w) = ui::window::Window::current() {
                    w.oauth_returned(uri);
                }
            } else if let Some(p) = f.path() {
                paths.push(p);
            }
        }
        // Photos opened with (or shared to) ImmichCtrl: view them, and upload from there.
        if !paths.is_empty() {
            if let Some(w) = ui::window::Window::current() {
                let assets = paths.iter().map(|p| {
                    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                    api::models::Asset { id: format!("local:{}", p.display()), is_image: !["mp4", "mov", "webm", "mkv"].contains(&ext.as_str()), local: Some(p.display().to_string()), ..Default::default() }
                }).collect();
                match w.client() {
                    Some(c) => ui::viewer::open(&w, c, assets, 0, false),
                    None => w.toast(crate::i18n::t("Sign in to upload to Immich")),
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
