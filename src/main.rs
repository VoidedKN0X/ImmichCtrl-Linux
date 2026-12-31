// SPDX-License-Identifier: GPL-3.0-only
//! ImmichCtrl for Linux phones: your Immich photo library and backup, on GTK4/libadwaita.

/// A test or debug hook from the environment (`IMMICHCTRL_PAGE`, …): only in builds with the
/// `testhooks` feature; release builds neither read nor contain them.
#[macro_export]
macro_rules! hook {
    ($name:literal) => {{
        #[cfg(feature = "testhooks")]
        let v = std::env::var($name);
        #[cfg(not(feature = "testhooks"))]
        let v: Result<String, std::env::VarError> = Err(std::env::VarError::NotPresent);
        v
    }};
}

#[cfg(all(feature = "testhooks", target_arch = "aarch64"))]
mod crash;
#[allow(dead_code)] // the Immich API client: the whole surface, not only what the screens use yet
mod plain;
mod api;
mod backup;
mod haptic;
mod i18n;
mod intact;
mod picsize;
mod data;
#[allow(dead_code)] // shared with the other Ctrl apps
mod rt;
mod saved;
#[allow(dead_code)] // shared with the other Ctrl apps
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
    *T.get_or_init(|| hook!("IMMICHCTRL_TEST").is_ok())
}

/// The application ID (also the keyring items' "application" attribute).
pub fn app_id() -> &'static str {
    #[cfg(feature = "testhooks")]
    if test_mode() {
        return "com.vknxworks.ImmichCtrl.Test";
    }
    "com.vknxworks.ImmichCtrl"
}

/// The command that starts ImmichCtrl at login: the installed ~/.local/bin/immichctrl when it's
/// there (never "/path (deleted)", which /proc/self/exe gives while an update replaces the binary).
pub fn exe_path() -> String {
    let installed = gtk::glib::home_dir().join(".local/bin/immichctrl");
    if installed.is_file() && !test_mode() {
        return installed.display().to_string();
    }
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "immichctrl".into());
    exe.strip_suffix(" (deleted)").unwrap_or(&exe).to_string()
}

thread_local! {
    static HOLD: std::cell::RefCell<Option<gio::ApplicationHoldGuard>> = const { std::cell::RefCell::new(None) };
}

/// "Run in the background": on, ImmichCtrl stays running (backing up) with its window closed; off,
/// it quits when the window closes.
pub fn set_resident(on: bool) {
    let Some(app) = gio::Application::default() else { return };
    let old = HOLD.with(|h| {
        let mut h = h.borrow_mut();
        match (on, h.is_some()) {
            (true, false) => {
                *h = Some(app.hold());
                None
            }
            (false, _) => h.take(),
            _ => None,
        }
    });
    // Released outside the borrow: dropping the last hold can quit the app.
    drop(old);
}

fn main() -> gtk::glib::ExitCode {
    // The main thread owns the main context from here on: a thread that is ready before run() starts would take it otherwise, and the app wouldn't open.
    let context = gtk::glib::MainContext::default();
    let _main = context.acquire();
    tracing_subscriber::fmt()
        // Quiet by default: warnings and errors only (RUST_LOG=immichctrl=debug for more).
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .init();
    #[cfg(all(feature = "testhooks", target_arch = "aarch64"))]
    crash::install();
    let _ = rt::rt();
    data::guard::harden_process();
    // The app's own folders are for this user only (0700): what is in them can't be read by other
    // accounts on the phone, whatever each file's own permissions are.
    for base in [gtk::glib::user_config_dir(), gtk::glib::user_data_dir(), gtk::glib::user_cache_dir()] {
        let dir = base.join("immichctrl");
        if dir.is_dir() {
            let _ = data::guard::private_dir(&dir);
        }
    }
    // Whether this is the first start, before anything is written.
    data::lock::begin();
    // "Forgot PIN?" that was cut off is finished before anything shows.
    data::reset::finish();
    // The app lock's state in the keyring and in the app's files are brought in line, off the start
    // path (it asks the keyring). A lock that was taken off by deleting a file comes back on.
    std::thread::spawn(|| {
        data::lock::reconcile();
        gtk::glib::MainContext::default().invoke(|| {
            if let Some(w) = ui::window::Window::current() {
                w.lock_answered();
            }
        });
    });
    gio::resources_register_include!("immichctrl.gresource").expect("bundled resources");
    let app = adw::Application::builder()
        .application_id(app_id())
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|app| {
        // (Here and not in main: only the ImmichCtrl that runs, not one that hands its call on to it.)
        data::kept::clear_unfinished();
        data::trim::clear();
        data::thumbs::forget_private();
        // The phone locks its screen or goes to sleep: ImmichCtrl locks with it.
        data::guard::on_screen_lock(|| {
            if data::lock::enabled() {
                data::lock::lock_now();
                if let Some(w) = ui::window::Window::current() {
                    w.lock_if_needed();
                }
            }
        });
        let p = data::prefs::load();
        // Icons ship inside the binary, so the phone's icon theme needn't have them.
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&display).add_resource_path("/com/vknxworks/ImmichCtrl/icons");
        }
        #[cfg(feature = "testhooks")]
        ui::soak::font("IMMICHCTRL_TEST_FONT");
        theme::init("/com/vknxworks/ImmichCtrl", &p.theme, p.wallpaper_colour, p.reduce_transparency);
        ui::util::tick_switches();
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
    });
    app.connect_shutdown(|_| data::trim::quit());
    app.connect_activate(|app| activate(app, !BACKGROUND.swap(false, Ordering::SeqCst)));
    // The browser hands a sign-in back as app.immich:///oauth-callback?… (or passkey-callback)
    app.connect_open(|app, files, _| {
        activate(app, true);
        let mut paths = vec![];
        for f in files {
            let uri = f.uri().to_string();
            if uri.starts_with("app.immich:") {
                if let Some(w) = ui::window::Window::current() {
                    w.sign_in_returned(uri);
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
                rt::spawn_local(async move {
                    w.started().await;
                    // A page that opens behind the lock would take the cursor out of the PIN field.
                    w.unlocked().await;
                    match w.client() {
                        Some(c) => ui::viewer::open(&w, c, assets, 0, ui::actions::Place::Photos),
                        None => w.toast(crate::i18n::t("Sign in to upload to Immich")),
                    }
                });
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
    set_resident(p.background && p.backup_enabled);
    // Rewrites the login entry, so a stale one (an old path) is fixed at every start.
    data::prefs::set_autostart(p.background && p.backup_enabled);
    data::openwith::apply(p.open_with);
    if !show && !(p.background && p.backup_enabled) {
        // Started at login (an old entry) with "Run in the background" off: nothing to do.
        app.quit();
        return;
    }
    if show {
        win.present();
    }
    win.start();
}
