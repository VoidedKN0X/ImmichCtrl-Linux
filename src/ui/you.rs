// SPDX-License-Identifier: GPL-3.0-only
//! The You page (YouScreen.kt).

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::data::account;
use crate::rt;
use crate::ui::{account as acct, admin, backup_page, settings, util, window::Window};

fn nav_row(group: &adw::PreferencesGroup, title: &str, subtitle: &str, icon: &str, f: impl Fn() + 'static) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle).activatable(true).build();
    row.add_prefix(&util::row_tile(icon));
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row.connect_activated(move |_| f());
    group.add(&row);
    row
}

/// Your picture in a 68 tile with 22 corners; without one, your initials on the accent.
#[derive(Clone)]
struct AvatarTile {
    widget: gtk::Overlay,
    pic: gtk::Picture,
}

impl AvatarTile {
    fn new(name: &str) -> Self {
        let initials: String = name.trim().chars().take(2).collect::<String>().to_uppercase();
        let widget = gtk::Overlay::builder().css_classes(["avatar-tile"]).width_request(68).height_request(68).overflow(gtk::Overflow::Hidden).build();
        widget.set_child(Some(&gtk::Label::builder().label(&initials).css_classes(["avatar-initials"]).build()));
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).visible(false).build();
        widget.add_overlay(&pic);
        AvatarTile { widget, pic }
    }

    fn set_custom_image(&self, p: Option<&impl IsA<gdk::Paintable>>) {
        self.pic.set_paintable(p);
        self.pic.set_visible(p.is_some());
    }
}

fn link(uri: &'static str, win: &Window) -> impl Fn() + 'static {
    let w = win.clone();
    move || {
        crate::data::away::expect_return();
        gtk::UriLauncher::new(uri).launch(Some(w.widget()), gio::Cancellable::NONE, |_| {})
    }
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let (Some(acc), Some(client)) = (win.account(), win.client()) else { return util::toolbar_page(crate::i18n::t("You"), &crate::ui::util::back_bar(), &page) };

    // Profile (YouScreen.kt): your picture in a 68 tile (the accent with your initials without one),
    // then your name, the server and your email.
    let head = adw::PreferencesGroup::new();
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    b.set_margin_start(4);
    let av = AvatarTile::new(if acc.name.is_empty() { &acc.email } else { &acc.name });
    let pic_btn = gtk::MenuButton::builder().child(&av.widget).css_classes(["flat", "avatar-button"]).valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Change profile picture")).build();
    let pm = gio::Menu::new();
    pm.append(Some(crate::i18n::t("Choose a new picture")), Some("you.picture"));
    pm.append(Some(crate::i18n::t("Remove picture")), Some("you.nopicture"));
    pic_btn.set_menu_model(Some(&pm));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
    col.set_valign(gtk::Align::Center);
    col.set_hexpand(true);
    let name = gtk::Label::builder().label(if acc.name.is_empty() { &acc.email } else { &acc.name }).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["you-name"]).build();
    let host = acc.server.trim_end_matches("/api").trim_start_matches("https://").trim_start_matches("http://").to_string();
    let server_l = gtk::Label::builder().label(&host).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["mono", "dim-label"]).build();
    let email = gtk::Label::builder().label(&acc.email).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label", "caption"]).visible(!acc.email.is_empty() && acc.email != acc.name).build();
    // "Admin" after the email (as Android's "email · Admin").
    let badge = gtk::Label::builder().label(crate::i18n::t("Admin")).xalign(0.0).css_classes(["dim-label", "caption"]).visible(false).build();
    let sub = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    sub.append(&email);
    let dot = gtk::Label::builder().label(" · ").css_classes(["dim-label", "caption"]).visible(false).build();
    sub.append(&dot);
    sub.append(&badge);
    {
        let (dot, email) = (dot.clone(), email.clone());
        badge.connect_visible_notify(move |b| dot.set_visible(b.is_visible() && email.is_visible()));
    }
    col.append(&name);
    col.append(&server_l);
    col.append(&sub);
    b.append(&pic_btn);
    b.append(&col);
    head.add(&b);
    page.add(&head);
    // The hero (CtrlHeroCard): how much is in your library.
    let hero = adw::PreferencesGroup::new();
    let hb = gtk::Box::new(gtk::Orientation::Vertical, 14);
    hb.add_css_class("hero");
    let labels = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    labels.append(&gtk::Label::builder().label(crate::i18n::t("Photos").to_uppercase()).xalign(0.0).hexpand(true).css_classes(["ctrl-label", "strong"]).build());
    let videos_l = gtk::Label::builder().css_classes(["ctrl-label", "strong"]).build();
    labels.append(&videos_l);
    let counts = gtk::Label::builder().label("0").xalign(0.0).css_classes(["big-number"]).build();
    hb.append(&labels);
    hb.append(&counts);
    hero.add(&hb);
    hero.set_visible(false);
    page.add(&hero);
    let warning = adw::PreferencesGroup::new();
    warning.set_visible(false);
    page.add(&warning);

    // Status: storage, backup, notifications.
    let status = adw::PreferencesGroup::new();
    let storage = adw::ActionRow::builder().title(crate::i18n::t("Storage")).subtitle("…").build();
    status.add(&storage);
    let p = crate::data::prefs::load();
    {
        let w = win.clone();
        nav_row(&status, crate::i18n::t("Backup"), if p.backs_up(&client.owner) { if p.backup_wifi_only { crate::i18n::t("On · Wi-Fi only") } else { crate::i18n::t("On · Wi-Fi and mobile data") } } else { crate::i18n::t("Off") }, "folder-download-symbolic", move || w.push(&backup_page::page(&w)));
    }
    {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&status, crate::i18n::t("Notifications"), crate::i18n::t("From your server"), "preferences-system-notifications-symbolic", move || acct::notifications(&w, c.clone()));
    }
    page.add(&status);

    // Server.
    let server = adw::PreferencesGroup::builder().title(crate::i18n::t("Server")).build();
    let base = acc.server.trim_end_matches("/api").to_string();
    let mut how = vec![];
    if base.starts_with("http://") {
        how.push(crate::i18n::t("Not encrypted (HTTP)"));
    }
    match acc.auth {
        crate::api::AuthType::ApiKey => how.push(crate::i18n::t("Signed in with an API key")),
        crate::api::AuthType::Bearer => {}
    }
    let version_row = adw::ActionRow::builder().title(glib::markup_escape_text(&base)).subtitle(how.join(" · ")).build();
    server.add(&version_row);
    // Home network address: Use home address / Use public address (never switches by itself).
    let local = adw::EntryRow::builder().title(crate::i18n::t("Home network address")).text(acc.local_server.clone().unwrap_or_default().trim_end_matches("/api")).show_apply_button(true).build();
    crate::ui::hint::fits(&local);
    let use_local = adw::SwitchRow::builder().title(if acc.use_local { crate::i18n::t("Using the home address") } else { crate::i18n::t("Using the public address") }).subtitle(if acc.local_server.as_deref().unwrap_or("").is_empty() { crate::i18n::t("For example http://192.168.0.10:2283") } else { crate::i18n::t("Use home address") }).active(acc.use_local).sensitive(acc.local_server.is_some()).build();
    server.add(&local);
    server.add(&use_local);
    {
        let (w, use_local2) = (win.clone(), use_local.clone());
        local.connect_apply(move |e| {
            let t = home_address(&e.text());
            let Some(mut a) = w.account() else { return };
            let was_local = a.use_local;
            a.local_server = (!t.is_empty()).then(|| format!("{t}/api"));
            if a.local_server.is_none() {
                a.use_local = false;
            }
            let (w2, a2, sw) = (w.clone(), a.clone(), use_local2.clone());
            rt::spawn_local(async move {
                match rt::run(async move { account::save(&a).await }).await {
                    Ok(_) => {
                        w2.toast(crate::i18n::t("Home address saved"));
                        w2.set_account(a2.clone());
                        sw.set_sensitive(a2.local_server.is_some());
                        if a2.local_server.is_some() {
                            sw.set_subtitle(crate::i18n::t("Use home address"));
                        }
                        // The address in use changed or went away: the pages use the new one.
                        if was_local {
                            w2.signed_in(a2);
                        }
                    }
                    Err(e) => w2.toast(&crate::ui::util::humanize(&e)),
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
            r.set_title(if a.use_local { crate::i18n::t("Using the home address") } else { crate::i18n::t("Using the public address") });
            let shown = if a.use_local { a.local_server.clone().unwrap_or_default() } else { a.server.clone() };
            let (w2, a2) = (w.clone(), a.clone());
            rt::spawn_local(async move {
                match rt::run(async move { account::save(&a).await }).await {
                    Ok(_) => {
                        w2.toast(&crate::i18n::f(if a2.use_local { "Now using the home address: {a1}" } else { "Now using the public address: {a1}" }, &[("a1", &shown.trim_end_matches("/api") as &dyn std::fmt::Display)]));
                        w2.signed_in(a2);
                    }
                    Err(e) => w2.toast(&crate::ui::util::humanize(&e)),
                }
            });
        });
    }
    {
        let (w, url) = (win.clone(), base.clone());
        nav_row(&server, crate::i18n::t("Open in browser"), "", "web-browser-symbolic", move || {
            crate::data::away::expect_return();
            gtk::UriLauncher::new(&url).launch(Some(w.widget()), gio::Cancellable::NONE, |_| {})
        });
    }
    let admin_row = {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&server, crate::i18n::t("Server administration"), crate::i18n::t("Storage, users and background jobs"), "applications-system-symbolic", move || admin::page(&w, c.clone()))
    };
    admin_row.set_visible(false);
    page.add(&server);

    // Settings and account.
    let more = adw::PreferencesGroup::new();
    {
        let w = win.clone();
        nav_row(&more, crate::i18n::t("Settings"), "", "emblem-system-symbolic", move || w.push(&settings::page(&w)));
    }
    {
        let w = win.clone();
        nav_row(&more, crate::i18n::t("Servers and accounts"), "", "system-users-symbolic", move || acct::accounts(&w));
    }
    {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&more, crate::i18n::t("Signed-in devices"), crate::i18n::t("Where your account is signed in"), "phone-symbolic", move || acct::devices(&w, c.clone()));
    }
    if !client.uses_api_key() {
        let (w, c) = (win.clone(), client.clone());
        let row = nav_row(&more, crate::i18n::t("Passkeys"), crate::i18n::t("Sign in without your password"), "dialog-password-symbolic", move || acct::passkeys(&w, c.clone()));
        row.set_visible(crate::ui::actions::server().passkeys);
    }
    {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&more, crate::i18n::t("API keys"), crate::i18n::t("Keys that other apps and scripts use to reach your account"), "dialog-password-symbolic", move || acct::api_keys(&w, c.clone()));
    }
    {
        let (w, c) = (win.clone(), client.clone());
        nav_row(&more, crate::i18n::t("Change password"), "", "changes-prevent-symbolic", move || acct::change_password(&w, c.clone()));
    }
    page.add(&more);

    let out = adw::PreferencesGroup::new();
    let quit = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Quit ImmichCtrl")).action_name("app.quit"));
    let sign_out = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Sign out")));
    sign_out.add_css_class("destructive-action"); // (css_classes() would drop the row's own "button" class)
    out.add(&quit);
    out.add(&sign_out);
    page.add(&out);
    {
        let w = win.clone();
        let host = base.clone();
        sign_out.connect_activated(move |r| {
            let d = adw::AlertDialog::new(Some(&crate::i18n::f("Sign out of {host}?", &[("host", &host as &dyn std::fmt::Display)])), Some(crate::i18n::t("Backup stops for this account, and its offline albums and thumbnails leave this phone. Your photos stay on the server.")));
            d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("out", crate::i18n::t("Sign out"))]);
            d.set_response_appearance("out", adw::ResponseAppearance::Destructive);
            let w = w.clone();
            d.connect_response(None, move |_, r| {
                if r != "out" {
                    return;
                }
                let (w, Some(a)) = (w.clone(), w.account()) else { return };
                rt::spawn_local(async move {
                    let a2 = a.clone();
                    // Not signed out: said, and everything stays as it was.
                    if let Err(e) = rt::run(async move { account::sign_out(&a2).await }).await {
                        return w.toast(&util::humanize(&e));
                    }
                    crate::backup::account_gone(&a.mark());
                    match rt::run(account::load()).await {
                        Ok(Some(next)) => w.signed_in(next),
                        Ok(None) => w.signed_out(),
                        // Whether there is another account isn't known.
                        Err(_) => w.start(),
                    }
                });
            });
            d.present(Some(r));
        });
    }

    let about = adw::PreferencesGroup::builder().title(crate::i18n::t("About")).build();
    nav_row(&about, crate::i18n::t("Report a bug"), crate::i18n::t("Found a problem or have an idea? Open an issue on GitHub"), "dialog-warning-symbolic", link("https://github.com/VoidedKN0X/ImmichCtrl-Linux/issues", win));
    nav_row(&about, crate::i18n::t("Source code"), "github.com/VoidedKN0X/ImmichCtrl-Linux", "text-x-generic-symbolic", link("https://github.com/VoidedKN0X/ImmichCtrl-Linux", win));
    nav_row(&about, crate::i18n::t("Licence"), crate::i18n::t("GNU General Public License v3.0"), "text-x-generic-symbolic", link("https://www.gnu.org/licenses/gpl-3.0.html", win));
    nav_row(&about, crate::i18n::t("Support ImmichCtrl"), crate::i18n::t("ImmichCtrl is free and open source. Sponsor development on GitHub"), "heart-outline-symbolic", link("https://github.com/sponsors/VoidedKN0X", win));
    about.set_description(Some(concat!("ImmichCtrl ", env!("CARGO_PKG_VERSION"), " · VKNXWorks")));
    page.add(&about);

    // Fill in what the server knows.
    {
        let (c, av2, badge, counts, videos_l, hero, storage, warning, admin_row, version_row, w) = (client.clone(), av.clone(), badge.clone(), counts.clone(), videos_l.clone(), hero.clone(), storage.clone(), warning.clone(), admin_row.clone(), version_row.clone(), win.clone());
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
                rt::spawn_local(async move {
                    if let Some(t) = util::picture(bytes).await {
                        av2.set_custom_image(Some(&t));
                    }
                });
            }
            if let Some(me) = &me {
                badge.set_visible(me.is_admin);
                admin_row.set_visible(me.is_admin);
                match (me.quota_usage_in_bytes, me.quota_size_in_bytes) {
                    (Some(u), Some(q)) if q > 0 => storage.set_subtitle(&crate::i18n::f("{a0} of {a1} used", &[("a0", &util::bytes(u) as &dyn std::fmt::Display), ("a1", &util::bytes(q) as &dyn std::fmt::Display)])),
                    (Some(u), _) => storage.set_subtitle(&crate::i18n::f("{a0} used", &[("a0", &util::bytes(u) as &dyn std::fmt::Display)])),
                    _ => {}
                }
            }
            if let (Some(s), true) = (st.filter(|s| !s.disk_use.is_empty() && !s.disk_size.is_empty()), storage.subtitle().map(|s| s == "…").unwrap_or(true)) {
                storage.set_subtitle(&crate::i18n::f("{a0} of {a1} used on the server", &[("a0", &s.disk_use as &dyn std::fmt::Display), ("a1", &s.disk_size as &dyn std::fmt::Display)]));
            }
            // As on Android: no storage row when the server says nothing about it.
            if storage.subtitle().map(|s| s == "…").unwrap_or(true) {
                storage.set_visible(false);
            }
            if let Some(s) = stats {
                counts.set_label(&crate::i18n::count(s["images"].as_i64().unwrap_or(0)));
                videos_l.set_label(&format!("{} {}", crate::i18n::count(s["videos"].as_i64().unwrap_or(0)), crate::i18n::t("Videos").to_uppercase()));
                hero.set_visible(true);
            }
            if let Some(v) = v {
                version_row.set_subtitle(&crate::i18n::f("Immich {a0}.{a1}.{a2}{a3}", &[("a0", &v.major as &dyn std::fmt::Display), ("a1", &v.minor as &dyn std::fmt::Display), ("a2", &v.patch as &dyn std::fmt::Display), ("a3", &version_row.subtitle().map(|s| if s.is_empty() { String::new() } else { format!(" · {s}") }).unwrap_or_default() as &dyn std::fmt::Display)]));
                if !(2..=crate::api::NEWEST_MAJOR).contains(&v.major) {
                    let newer = v.major > crate::api::NEWEST_MAJOR;
                    warning.set_title(crate::i18n::t(if newer { "Newer Immich version" } else { "Server version not supported" }));
                    warning.set_description(Some(&crate::i18n::f(if newer { "This server runs Immich {a0}.{a1}.{a2}, which is newer than ImmichCtrl has been tested with. Most things should keep working. If something doesn't, look for an app update." } else { "This server runs Immich {a0}.{a1}.{a2}. ImmichCtrl is built for Immich 2.x, 3.x and 4.x, so some things may not work. Update the server if you can." }, &[("a0", &v.major as &dyn std::fmt::Display), ("a1", &v.minor as &dyn std::fmt::Display), ("a2", &v.patch as &dyn std::fmt::Display)])));
                    warning.set_visible(true);
                }
            }
            let _ = w;
        });
    }

    let p = util::toolbar_page(crate::i18n::t("You"), &crate::ui::util::back_bar(), &page);
    let group = gio::SimpleActionGroup::new();
    let pic = gio::SimpleAction::new("picture", None);
    {
        let (w, c, av) = (win.clone(), client.clone(), av.clone());
        pic.connect_activate(move |_, _| {
            let (w2, c, av) = (w.clone(), c.clone(), av.clone());
            crate::data::away::expect_return();
            gtk::FileDialog::builder().title(crate::i18n::t("Choose a new picture")).build().open(Some(w.widget()), gio::Cancellable::NONE, move |r| {
                let Ok(f) = r else { return };
                let Some(path) = f.path() else { return };
                let Ok(bytes) = std::fs::read(&path) else { return w2.toast(crate::i18n::t("Couldn't read that picture")) };
                let shown = bytes.clone();
                rt::spawn_local(async move {
                    if let Some(t) = util::picture(shown).await {
                        av.set_custom_image(Some(&t));
                    }
                });
                let (c, w3) = (c.clone(), w2.clone());
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "picture.jpg".into());
                rt::spawn_local(async move {
                    match rt::run(async move { c.set_profile_image(bytes, &name).await }).await {
                        Ok(()) => w3.toast(crate::i18n::t("Profile picture updated")),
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
                        w2.toast(crate::i18n::t("Profile picture removed"));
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

/// The home network address as typed, without a trailing slash or /api: `http://` is added for an
/// address inside the home network, `https://` for any other.
fn home_address(typed: &str) -> String {
    let t = typed.trim().trim_end_matches('/');
    let t = t.strip_suffix("/api").unwrap_or(t).trim_end_matches('/');
    if t.is_empty() || t.contains("://") {
        return t.to_string();
    }
    let http = format!("http://{t}");
    if crate::data::guard::plain_http_ok(&http) { http } else { format!("https://{t}") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn home_addresses() {
        for (typed, want) in [
            ("192.0.2.1", "https://192.0.2.1"),
            (" 10.0.0.2:2283/ ", "http://10.0.0.2:2283"),
            ("nas.local:2283/api", "http://nas.local:2283"),
            ("photos.example.org", "https://photos.example.org"),
            ("http://10.0.0.2:2283/api/", "http://10.0.0.2:2283"),
            ("", ""),
        ] {
            assert_eq!(super::home_address(typed), want, "{typed}");
        }
    }
}
