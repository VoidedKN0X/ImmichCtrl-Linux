// SPDX-License-Identifier: GPL-3.0-only
//! The You page (YouScreen.kt).

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::data::account;
use crate::rt;
use crate::ui::{account as acct, admin, backup_page, settings, util, window::Window};

fn nav_row(group: &adw::PreferencesGroup, title: &str, subtitle: &str, icon: &str, f: impl Fn() + 'static) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle).activatable(true).build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row.connect_activated(move |_| f());
    group.add(&row);
    row
}

fn link(uri: &'static str, win: &Window) -> impl Fn() + 'static {
    let w = win.clone();
    move || gtk::UriLauncher::new(uri).launch(Some(w.widget()), gio::Cancellable::NONE, |_| {})
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let (Some(acc), Some(client)) = (win.account(), win.client()) else { return util::toolbar_page("You", &adw::HeaderBar::new(), &page) };

    // Profile.
    let head = adw::PreferencesGroup::new();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let av = adw::Avatar::new(96, Some(&acc.name), true);
    let pic_btn = gtk::MenuButton::builder().child(&av).css_classes(["flat", "circular"]).halign(gtk::Align::Center).tooltip_text("Change profile picture").build();
    let pm = gio::Menu::new();
    pm.append(Some("Choose a new picture"), Some("you.picture"));
    pm.append(Some("Remove picture"), Some("you.nopicture"));
    pic_btn.set_menu_model(Some(&pm));
    let name = gtk::Label::builder().label(&acc.name).css_classes(["title-2"]).build();
    let email = gtk::Label::builder().label(&acc.email).css_classes(["dim-label"]).build();
    let badge = gtk::Label::builder().label("Admin").css_classes(["live-badge"]).halign(gtk::Align::Center).visible(false).build();
    let counts = gtk::Label::builder().css_classes(["dim-label", "caption"]).build();
    b.append(&pic_btn);
    b.append(&name);
    b.append(&email);
    b.append(&badge);
    b.append(&counts);
    head.add(&b);
    page.add(&head);
    let warning = adw::PreferencesGroup::new();
    warning.set_visible(false);
    page.add(&warning);

    // Status: storage, backup, notifications.
    let status = adw::PreferencesGroup::new();
    let storage = adw::ActionRow::builder().title("Storage").subtitle("…").build();
    status.add(&storage);
    let p = crate::data::prefs::load();
    {
        let w = win.clone();
        nav_row(&status, "Backup", if p.backup_enabled { if p.backup_wifi_only { "On · Wi-Fi only" } else { "On · Wi-Fi and mobile data" } } else { "Off" }, "folder-download-symbolic", move || w.push(&backup_page::page(&w)));
    }
    {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&status, "Notifications", "From your server", "preferences-system-notifications-symbolic", move || acct::notifications(&w, c.clone()));
    }
    page.add(&status);

    // Server.
    let server = adw::PreferencesGroup::builder().title("Server").build();
    let base = acc.server.trim_end_matches("/api").to_string();
    let mut how = vec![];
    if base.starts_with("http://") {
        how.push("Not encrypted (HTTP)");
    }
    match acc.auth {
        crate::api::AuthType::ApiKey => how.push("Signed in with an API key"),
        crate::api::AuthType::Bearer => {}
    }
    let version_row = adw::ActionRow::builder().title(glib::markup_escape_text(&base)).subtitle(how.join(" · ")).build();
    server.add(&version_row);
    // Home network address: Use home address / Use public address (never switches by itself).
    let local = adw::EntryRow::builder().title("Home network address (e.g. http://192.168.1.10:2283)").text(acc.local_server.clone().unwrap_or_default().trim_end_matches("/api")).show_apply_button(true).build();
    let use_local = adw::SwitchRow::builder().title(if acc.use_local { "Using the home address" } else { "Using the public address" }).subtitle("Use home address").active(acc.use_local).sensitive(acc.local_server.is_some()).build();
    server.add(&local);
    server.add(&use_local);
    {
        let (w, use_local2) = (win.clone(), use_local.clone());
        local.connect_apply(move |e| {
            let t = e.text().trim().trim_end_matches('/').to_string();
            let Some(mut a) = w.account() else { return };
            a.local_server = (!t.is_empty()).then(|| if t.ends_with("/api") { t.clone() } else { format!("{t}/api") });
            if a.local_server.is_none() {
                a.use_local = false;
            }
            use_local2.set_sensitive(a.local_server.is_some());
            let (w2, a2) = (w.clone(), a.clone());
            rt::spawn_local(async move {
                if rt::run(async move { account::save(&a).await }).await.is_ok() {
                    w2.toast("Home address saved");
                    w2.set_account(a2);
                }
            });
        });
    }
    {
        let w = win.clone();
        use_local.connect_active_notify(move |r| {
            let Some(mut a) = w.account() else { return };
            if a.use_local == r.is_active() {
                return;
            }
            a.use_local = r.is_active();
            r.set_title(if a.use_local { "Using the home address" } else { "Using the public address" });
            let shown = if a.use_local { a.local_server.clone().unwrap_or_default() } else { a.server.clone() };
            let (w2, a2) = (w.clone(), a.clone());
            rt::spawn_local(async move {
                if rt::run(async move { account::save(&a).await }).await.is_ok() {
                    w2.toast(&format!("Now using the {} address: {}", if a2.use_local { "home" } else { "public" }, shown.trim_end_matches("/api")));
                    w2.set_account(a2.clone());
                    w2.signed_in(a2);
                }
            });
        });
    }
    {
        let (w, url) = (win.clone(), base.clone());
        nav_row(&server, "Open in browser", "", "web-browser-symbolic", move || gtk::UriLauncher::new(&url).launch(Some(w.widget()), gio::Cancellable::NONE, |_| {}));
    }
    let admin_row = {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&server, "Server administration", "Storage, users and background jobs", "applications-system-symbolic", move || admin::page(&w, c.clone()))
    };
    admin_row.set_visible(false);
    page.add(&server);

    // Settings and account.
    let more = adw::PreferencesGroup::new();
    {
        let w = win.clone();
        nav_row(&more, "Settings", "", "emblem-system-symbolic", move || w.push(&settings::page(&w)));
    }
    {
        let w = win.clone();
        nav_row(&more, "Servers and accounts", "", "system-users-symbolic", move || acct::accounts(&w));
    }
    {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&more, "Signed-in devices", "Where your account is signed in", "phone-symbolic", move || acct::devices(&w, c.clone()));
    }
    {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&more, "API keys", "Keys that other apps and scripts use to reach your account", "dialog-password-symbolic", move || acct::api_keys(&w, c.clone()));
    }
    {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&more, "Change password", "", "changes-prevent-symbolic", move || acct::change_password(&w, c.clone()));
    }
    page.add(&more);

    let out = adw::PreferencesGroup::new();
    let quit = adw::ButtonRow::builder().title("Quit ImmichCtrl").action_name("app.quit").build();
    let sign_out = adw::ButtonRow::builder().title("Sign out").css_classes(["destructive-action"]).build();
    out.add(&quit);
    out.add(&sign_out);
    page.add(&out);
    {
        let w = win.clone();
        let host = base.clone();
        sign_out.connect_activated(move |r| {
            let d = adw::AlertDialog::new(Some(&format!("Sign out of {host}?")), Some("Backup stops for this account. Your photos stay on the server."));
            d.add_responses(&[("cancel", "Cancel"), ("out", "Sign out")]);
            d.set_response_appearance("out", adw::ResponseAppearance::Destructive);
            let w = w.clone();
            d.connect_response(None, move |_, r| {
                if r != "out" {
                    return;
                }
                let (w, a, c) = (w.clone(), w.account(), w.client());
                rt::spawn_local(async move {
                    let rest = rt::run(async move {
                        if let Some(c) = c {
                            let _ = c.logout().await;
                        }
                        if let Some(a) = a {
                            account::remove(&a).await?;
                        }
                        account::load().await
                    })
                    .await;
                    match rest {
                        Ok(Some(next)) => w.signed_in(next),
                        _ => w.signed_out(),
                    }
                });
            });
            d.present(Some(r));
        });
    }

    let about = adw::PreferencesGroup::builder().title("About").build();
    nav_row(&about, "Report a bug", "Found a problem or have an idea? Open an issue on GitHub", "dialog-warning-symbolic", link("https://github.com/VoidedKN0X/ImmichCtrl-Linux/issues", win));
    nav_row(&about, "Source code", "github.com/VoidedKN0X/ImmichCtrl-Linux", "text-x-script-symbolic", link("https://github.com/VoidedKN0X/ImmichCtrl-Linux", win));
    nav_row(&about, "Licence", "GNU General Public License v3.0", "text-x-generic-symbolic", link("https://www.gnu.org/licenses/gpl-3.0.html", win));
    nav_row(&about, "Support ImmichCtrl", "ImmichCtrl is free and open source. Sponsor development on GitHub", "emblem-favorite-symbolic", link("https://github.com/sponsors/VoidedKN0X", win));
    about.set_description(Some(concat!("ImmichCtrl ", env!("CARGO_PKG_VERSION"), " · VKNXWorks")));
    page.add(&about);

    // Fill in what the server knows.
    {
        let (c, av2, badge, counts, storage, warning, admin_row, version_row, w) = (client.clone(), av.clone(), badge.clone(), counts.clone(), storage.clone(), warning.clone(), admin_row.clone(), version_row.clone(), win.clone());
        rt::spawn_local(async move {
            let c2 = c.clone();
            let info = rt::run(async move {
                let me = c2.me().await.ok();
                let v = c2.version().await.ok();
                let stats = c2.get::<serde_json::Value>("/assets/statistics", &[]).await.ok();
                let storage = c2.storage().await.ok();
                let pic = match &me {
                    Some(m) if !m.profile_image_path.is_empty() => c2.bytes(&format!("/users/{}/profile-image", m.id), &[]).await.ok(),
                    _ => None,
                };
                (me, v, stats, storage, pic)
            })
            .await;
            let (me, v, stats, st, pic) = info;
            if let Some(bytes) = pic {
                if let Ok(t) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) {
                    av2.set_custom_image(Some(&t));
                }
            }
            if let Some(me) = &me {
                badge.set_visible(me.is_admin);
                admin_row.set_visible(me.is_admin);
                match (me.quota_usage_in_bytes, me.quota_size_in_bytes) {
                    (Some(u), Some(q)) if q > 0 => storage.set_subtitle(&format!("{} of {} used", util::bytes(u), util::bytes(q))),
                    (Some(u), _) => storage.set_subtitle(&format!("{} used", util::bytes(u))),
                    _ => {}
                }
            }
            if let (Some(s), true) = (st, storage.subtitle().map(|s| s == "…").unwrap_or(true)) {
                storage.set_subtitle(&format!("{} of {} used on the server", s.disk_use, s.disk_size));
            }
            if let Some(s) = stats {
                counts.set_label(&format!("{} photos  ·  {} videos", s["images"].as_i64().unwrap_or(0), s["videos"].as_i64().unwrap_or(0)));
            }
            if let Some(v) = v {
                version_row.set_subtitle(&format!("Immich {}.{}.{}{}", v.major, v.minor, v.patch, version_row.subtitle().map(|s| if s.is_empty() { String::new() } else { format!(" · {s}") }).unwrap_or_default()));
                if !(2..=3).contains(&v.major) {
                    warning.set_title("Server version not supported");
                    warning.set_description(Some(&format!("This server runs Immich {}.{}.{}. ImmichCtrl is built for Immich 2.x and 3.x, so some things may not work.", v.major, v.minor, v.patch)));
                    warning.set_visible(true);
                }
            }
            let _ = w;
        });
    }

    let p = util::toolbar_page("You", &adw::HeaderBar::new(), &page);
    let group = gio::SimpleActionGroup::new();
    let pic = gio::SimpleAction::new("picture", None);
    {
        let (w, c, av) = (win.clone(), client.clone(), av.clone());
        pic.connect_activate(move |_, _| {
            let (w2, c, av) = (w.clone(), c.clone(), av.clone());
            gtk::FileDialog::builder().title("Choose a new picture").build().open(Some(w.widget()), gio::Cancellable::NONE, move |r| {
                let Ok(f) = r else { return };
                let Some(path) = f.path() else { return };
                let Ok(bytes) = std::fs::read(&path) else { return w2.toast("Couldn't read that picture") };
                if let Ok(t) = gdk::Texture::from_bytes(&glib::Bytes::from(&bytes)) {
                    av.set_custom_image(Some(&t));
                }
                let (c, w3) = (c.clone(), w2.clone());
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "picture.jpg".into());
                rt::spawn_local(async move {
                    match rt::run(async move { c.set_profile_image(bytes, &name).await }).await {
                        Ok(()) => w3.toast("Profile picture updated"),
                        Err(e) => w3.toast(&util::humanize(&e)),
                    }
                });
            });
        });
    }
    let nopic = gio::SimpleAction::new("nopicture", None);
    {
        let (w, c, av) = (win.clone(), client.clone(), av.clone());
        nopic.connect_activate(move |_, _| {
            let (c, w2, av) = (c.clone(), w.clone(), av.clone());
            rt::spawn_local(async move {
                match rt::run(async move { c.send_unit(reqwest::Method::DELETE, "/users/profile-image", None).await }).await {
                    Ok(()) => {
                        av.set_custom_image(None::<&gdk::Paintable>);
                        w2.toast("Profile picture removed");
                    }
                    Err(e) => w2.toast(&util::humanize(&e)),
                }
            });
        });
    }
    group.add_action(&pic);
    group.add_action(&nopic);
    p.insert_action_group("you", Some(&group));
    p
}
