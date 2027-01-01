// SPDX-License-Identifier: GPL-3.0-only
//! Account screens (AccountScreens.kt): servers and accounts, signed-in devices, API keys,
//! the notifications inbox, password, and backing up and restoring settings.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::api::Client;
use crate::data::{account, prefs};
use crate::rt;
use crate::ui::{util, window::Window};

fn run<T: Send + 'static>(win: &Window, fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static, ok: impl FnOnce(T) + 'static) {
    let win = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(v) => ok(v),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

fn confirm(win: &Window, title: &str, body: &str, yes: &str, then: impl Fn() + 'static) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.connect_map(|d| crate::ui::sheet::whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", yes)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            then();
        }
    });
    d.present(Some(win.widget()));
}

/// Several servers and accounts: switch, add, sign out.
pub fn accounts(win: &Window) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Servers and accounts")).build();
    let add = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Add an account")).start_icon_name("list-add-symbolic"));
    page.add(&g);
    let ag = adw::PreferencesGroup::new();
    ag.add(&add);
    page.add(&ag);
    {
        let w = win.clone();
        add.connect_activated(move |_| w.push(&crate::ui::signin::page(&w)));
    }
    let current = win.account().map(|a| a.key()).unwrap_or_default();
    let w = win.clone();
    run(win, account::all(), move |list| {
        for a in list {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&a.name)).subtitle(glib::markup_escape_text(&format!("{} · {}", a.email, a.server.trim_end_matches("/api")))).activatable(true).build();
            if a.key() == current {
                row.add_suffix(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            let (w2, a2) = (w.clone(), a.clone());
            row.connect_activated(move |_| {
                account::set_active(&a2);
                w2.signed_in(a2.clone());
            });
            g.add(&row);
        }
    });
    left(win, &page);
    win.push(&util::toolbar_page(crate::i18n::t("Servers and accounts"), &crate::ui::util::back_bar(), &page));
}

/// At the end of `page`: the accounts whose sign-in was lost, and what is still here of them can be removed.
pub fn left(win: &Window, page: &adw::PreferencesPage) {
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Accounts whose sign-in is gone")).description(crate::i18n::t("What ImmichCtrl kept of them on this phone is still here, and is used again when you sign in. Tap an account to remove it.")).visible(false).build();
    page.add(&g);
    let w = win.clone();
    rt::spawn_local(async move {
        // (No answer from the keyring: then it isn't known.)
        let Ok(list) = rt::run(account::left()).await else { return };
        g.set_visible(!list.is_empty());
        let n = Rc::new(std::cell::Cell::new(list.len()));
        for l in list {
            let host = l.server.split_once("://").map_or(l.server.as_str(), |(_, h)| h).to_string();
            let title = [l.name.as_str(), host.as_str(), "Immich"].into_iter().find(|s| !s.is_empty()).unwrap_or_default().to_string();
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&title)).subtitle(glib::markup_escape_text(if l.name.is_empty() { "" } else { &host })).activatable(true).build();
            row.add_suffix(&gtk::Image::from_icon_name("user-trash-symbolic"));
            let (w, g2, n) = (w.clone(), g.clone(), n.clone());
            // (Two people may have an account on the same server.)
            let name = if host.is_empty() || l.name.is_empty() { title } else { format!("{} · {host}", l.name) };
            row.connect_activated(move |row| {
                let (w2, g, n, row, owner) = (w.clone(), g2.clone(), n.clone(), row.clone(), l.owner.clone());
                confirm(&w, &crate::i18n::f("Sign out of {host}?", &[("host", &name as &dyn std::fmt::Display)]), crate::i18n::t("Backup stops for this account, and its offline albums and thumbnails leave this phone. Your photos stay on the server."), crate::i18n::t("Sign out"), move || {
                    let (g, n, row, owner, gone) = (g.clone(), n.clone(), row.clone(), owner.clone(), owner.clone());
                    run(&w2, account::remove_left(owner), move |()| {
                        crate::backup::account_gone(&gone);
                        g.remove(&row);
                        n.set(n.get() - 1);
                        g.set_visible(n.get() > 0);
                    });
                });
            });
            g.add(&row);
        }
    });
}

/// Where the account is signed in; sign one or all others out.
pub fn devices(win: &Window, client: Client) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().description(crate::i18n::t("Devices signed in to your Immich account with a password or OAuth. Apps that use an API key are under API keys.")).build();
    page.add(&g);
    let og = adw::PreferencesGroup::new();
    let all = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Sign out all other devices")));
    all.add_css_class("destructive-action"); // (css_classes() would drop the row's own "button" class)
    og.add(&all);
    page.add(&og);
    {
        let (w, c) = (win.clone(), client.clone());
        all.connect_activated(move |_| {
            let (w2, c) = (w.clone(), c.clone());
            confirm(&w, crate::i18n::t("Sign out all other devices?"), crate::i18n::t("Every device except this one is signed out and has to sign in again. API keys keep working."), crate::i18n::t("Sign out"), move || {
                let (c, w3) = (c.clone(), w2.clone());
                run(&w2, async move { c.delete_other_sessions().await }, move |_| {
                    w3.toast(crate::i18n::t("Devices signed out"));
                    w3.nav().pop();
                });
            });
        });
    }
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.sessions().await }, move |sessions| {
        if sessions.is_empty() {
            g.set_title(crate::i18n::t("No devices are signed in"));
        }
        for s in sessions {
            let name = [s.device_type.clone(), s.device_os.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            let mut sub = s.updated_at.as_deref().map(|u| crate::i18n::f("Last active {a0}", &[("a0", &util::date_label(u) as &dyn std::fmt::Display)])).unwrap_or_default();
            if let Some(v) = &s.app_version {
                sub = crate::i18n::f("{sub} · App {v}", &[("sub", &sub as &dyn std::fmt::Display), ("v", &v as &dyn std::fmt::Display)]);
            }
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(if s.current { crate::i18n::t("This device") } else if name.is_empty() { crate::i18n::t("Unknown device") } else { &name })).subtitle(glib::markup_escape_text(&sub)).build();
            if !s.current {
                let out = gtk::Button::builder().icon_name("system-log-out-symbolic").valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Sign out this device")).css_classes(["flat"]).build();
                let (w, c, id, g, row2) = (w.clone(), c.clone(), s.id.clone(), g.clone(), row.clone());
                out.connect_clicked(move |_| {
                    let (c, id, g, row2) = (c.clone(), id.clone(), g.clone(), row2.clone());
                    run(&w, async move { c.delete_session(&id).await }, move |_| g.remove(&row2));
                });
                row.add_suffix(&out);
            }
            g.add(&row);
        }
    });
    win.push(&util::toolbar_page(crate::i18n::t("Signed-in devices"), &crate::ui::util::back_bar(), &page));
}

/// The passkeys the server knows for this account. Making one happens on the server's own page.
pub fn passkeys(win: &Window, client: Client) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().description(crate::i18n::t("These are the passkeys your server knows for your account. The passkeys themselves are kept by your phone or password manager; ImmichCtrl never sees them.")).build();
    let make = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Make a passkey")).start_icon_name("list-add-symbolic"));
    let mg = adw::PreferencesGroup::builder().description(crate::i18n::t("On your server's own page, in your browser")).build();
    mg.add(&make);
    page.add(&g);
    page.add(&mg);
    {
        let (w, c) = (win.clone(), client.clone());
        make.connect_activated(move |_| {
            let server = w.account().map(|a| a.server).unwrap_or_else(|| c.base.clone());
            util::browse(&w, &format!("{}/user-settings?isOpen=passkeys", server.trim_end_matches("/api")), || {});
        });
    }
    let nav = util::toolbar_page(crate::i18n::t("Passkeys"), &crate::ui::util::back_bar(), &page);
    let load = {
        let (win, g, shown) = (win.clone(), g.clone(), std::rc::Rc::new(std::cell::RefCell::new(Vec::<adw::ActionRow>::new())));
        // (Each change asks for the list again, and holds this for as long as its row is there.)
        let again: std::rc::Rc<std::cell::RefCell<std::rc::Weak<dyn Fn()>>> = std::rc::Rc::new(std::cell::RefCell::new(std::rc::Weak::<fn()>::new()));
        let again2 = again.clone();
        let load: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
            let (w, c, g, shown, again) = (win.clone(), client.clone(), g.clone(), shown.clone(), again2.borrow().clone());
            run(&win, { let c = c.clone(); async move { c.passkeys().await } }, move |list| {
                for r in shown.take() {
                    g.remove(&r);
                }
                g.set_title(if list.is_empty() { crate::i18n::t("No passkeys yet") } else { "" });
                for k in list {
                    let row = passkey_row(&w, &c, &k, again.clone());
                    g.add(&row);
                    shown.borrow_mut().push(row);
                }
            });
        });
        again.replace(std::rc::Rc::downgrade(&load));
        load
    };
    load();
    // Back from the browser, where one may have been made.
    let handler = {
        let (load, nav) = (load.clone(), nav.downgrade());
        win.widget().connect_is_active_notify(move |w| {
            if w.is_active() && nav.upgrade().is_some_and(|n| n.is_mapped()) {
                load();
            }
        })
    };
    let w = win.widget().downgrade();
    util::on_left(win, &nav, move || {
        if let Some(w) = w.upgrade() {
            w.disconnect(handler);
        }
    });
    win.push(&nav);
}

fn passkey_row(win: &Window, client: &Client, k: &crate::api::models::Passkey, again: std::rc::Weak<dyn Fn()>) -> adw::ActionRow {
    let name = k.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| crate::i18n::t("Passkey").to_string());
    let made = crate::i18n::f("Made on {a0}", &[("a0", &util::date_label(&k.created_at) as &dyn std::fmt::Display)]);
    let used = k.used_at.as_deref().map(|u| crate::i18n::f("Last used on {a0}", &[("a0", &util::date_label(u) as &dyn std::fmt::Display)]));
    let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).subtitle(glib::markup_escape_text(&[Some(made), used].into_iter().flatten().collect::<Vec<_>>().join(" · "))).activatable(true).build();
    let done = move || {
        if let Some(f) = again.upgrade() {
            f();
        }
    };
    {
        let (w, c, id, name, done) = (win.clone(), client.clone(), k.id.clone(), name.clone(), done.clone());
        row.connect_activated(move |_| {
            let (w2, c, id, done) = (w.clone(), c.clone(), id.clone(), done.clone());
            crate::ui::sheet::ask_text(&w, crate::i18n::t("Rename passkey"), crate::i18n::t("Name"), &name, crate::i18n::t("Save"), false, move |new| {
                let (c, id) = (c.clone(), id.clone());
                crate::ui::sheet::change_task(&w2, crate::i18n::t("Passkey renamed").into(), async move { c.rename_passkey(&id, &new).await }, done.clone());
            });
        });
    }
    let del = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Delete passkey")).css_classes(["flat"]).build();
    let (w, c, id) = (win.clone(), client.clone(), k.id.clone());
    del.connect_clicked(move |_| {
        let (w2, c, id, done) = (w.clone(), c.clone(), id.clone(), done.clone());
        confirm(&w, &crate::i18n::f("Delete \"{a0}\"?", &[("a0", &name as &dyn std::fmt::Display)]), crate::i18n::t("You can't sign in with it any more. It may still be listed in your phone or password manager; delete it there too."), crate::i18n::t("Delete passkey"), move || {
            let (c, id) = (c.clone(), id.clone());
            crate::ui::sheet::change_task(&w2, crate::i18n::t("Passkey deleted").into(), async move { c.delete_passkey(&id).await }, done.clone());
        });
    });
    row.add_suffix(&del);
    row
}

/// A row's title as plain text again (rows show markup).
fn unescape(title: &str) -> String {
    gtk::pango::parse_markup(title, '\0').map(|(_, text, _)| text.to_string()).unwrap_or_else(|_| title.to_string())
}

/// What an Immich API key can be allowed to do: the server's own names (ApiPermissions.kt); "all" stands
/// for everything. A server that doesn't know one yet refuses the key and says so.
#[rustfmt::skip]
const PERMISSIONS: &[&str] = &[
    "activity.create", "activity.read", "activity.update", "activity.delete", "activity.statistics", "apiKey.create",
    "apiKey.read", "apiKey.update", "apiKey.delete", "apiKey.rotate", "asset.read", "asset.update", "asset.delete",
    "asset.statistics", "asset.share", "asset.view", "asset.download", "asset.upload", "asset.copy", "asset.derive",
    "assetFile.read", "assetFile.delete", "assetFile.download", "album.create", "album.read", "album.update",
    "album.delete", "album.statistics", "album.share", "album.download", "albumAsset.create", "albumAsset.delete",
    "albumUser.create", "albumUser.update", "albumUser.delete", "auth.changePassword", "authDevice.delete",
    "archive.read", "backup.list", "backup.download", "backup.upload", "backup.delete", "clusterGroup.read",
    "clusterGroup.leave", "clusterGroup.admin", "clusterGroupRequest.create", "clusterGroupRequest.read",
    "clusterGroupRequest.delete", "adminConfig.read", "adminConfig.update", "userConfig.read", "duplicate.read",
    "duplicate.delete", "face.create", "face.read", "face.update", "face.delete", "folder.read", "job.create",
    "job.read", "library.create", "library.read", "library.update", "library.delete", "library.statistics",
    "timeline.read", "timeline.download", "maintenance", "map.read", "map.search", "memory.create", "memory.read",
    "memory.update", "memory.delete", "memory.statistics", "memoryAsset.create", "memoryAsset.delete",
    "notification.create", "notification.read", "notification.update", "notification.delete", "partner.create",
    "partner.read", "partner.update", "partner.delete", "passkey.read", "passkey.update", "passkey.delete",
    "person.create", "person.read", "person.update", "person.delete", "person.statistics", "person.merge",
    "person.reassign", "pinCode.create", "pinCode.update", "pinCode.delete", "plugin.create", "plugin.read",
    "plugin.update", "plugin.delete", "server.about", "server.apkLinks", "server.storage", "server.statistics",
    "server.versionCheck", "serverLicense.read", "serverLicense.update", "serverLicense.delete", "session.create",
    "session.read", "session.update", "session.delete", "session.lock", "sharedLink.create", "sharedLink.read",
    "sharedLink.update", "sharedLink.delete", "stack.create", "stack.read", "stack.update", "stack.delete",
    "sync.stream", "syncCheckpoint.read", "syncCheckpoint.update", "syncCheckpoint.delete", "systemConfig.read",
    "systemConfig.update", "systemMetadata.read", "systemMetadata.update", "tag.create", "tag.read", "tag.update",
    "tag.delete", "tag.asset", "user.read", "user.update", "userLicense.create", "userLicense.read",
    "userLicense.update", "userLicense.delete", "userOnboarding.read", "userOnboarding.update",
    "userOnboarding.delete", "userPreference.read", "userPreference.update", "userProfileImage.create",
    "userProfileImage.read", "userProfileImage.update", "userProfileImage.delete", "queue.read", "queue.update",
    "queueJob.create", "queueJob.read", "queueJob.update", "queueJob.delete", "workflow.create", "workflow.read",
    "workflow.update", "workflow.delete", "workflow.logs", "adminUser.create", "adminUser.read", "adminUser.update",
    "adminUser.delete", "adminSession.read", "adminAuth.unlinkAll",
];

/// "asset.read" is listed under "asset"; what a key may do that isn't known here gets its own place too.
fn grouped(also: &[String]) -> Vec<(String, Vec<String>)> {
    let mut v: Vec<(String, Vec<String>)> = vec![];
    for p in PERMISSIONS.iter().map(|p| p.to_string()).chain(also.iter().filter(|p| *p != "all" && !PERMISSIONS.contains(&p.as_str())).cloned()) {
        let g = p.split('.').next().unwrap_or_default().to_string();
        match v.iter_mut().find(|x| x.0 == g) {
            Some(x) => x.1.push(p),
            None => v.push((g, vec![p])),
        }
    }
    v
}

fn permissions_label(p: &[String]) -> String {
    if p.iter().any(|p| p == "all") { crate::i18n::t("All permissions").into() } else { crate::i18n::plural("{a0} permission", "{a0} permissions", p.len()) }
}

/// API keys for other apps and scripts.
pub fn api_keys(win: &Window, client: Client) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().description(crate::i18n::t("Tap a key to rename it, change what it may do, or delete it. Immich never shows a key's secret again after it is made.")).build();
    let new = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(crate::i18n::t("New API key")).css_classes(["flat"]).build();
    g.set_header_suffix(Some(&new));
    page.add(&g);
    let reload: Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let again = {
        let r = Rc::downgrade(&reload);
        move || {
            let f = r.upgrade().and_then(|r| r.borrow().clone());
            if let Some(f) = f {
                f();
            }
        }
    };
    let read: Rc<dyn Fn()> = Rc::new({
        let (w, c, g, again) = (win.clone(), client.clone(), g.clone(), again.clone());
        // The rows shown now: replaced when the list is read again.
        let shown: Rc<std::cell::RefCell<Vec<adw::ActionRow>>> = Rc::default();
        move || {
            let (w, c, g, shown, again) = (w.clone(), c.clone(), g.clone(), shown.clone(), again.clone());
            let c2 = c.clone();
            run(&w.clone(), async move {
                let keys = c2.api_keys().await?;
                // Signed in with a key: which one (deleting that one signs this app out).
                let own = if c2.uses_api_key() { c2.get::<crate::api::models::ApiKey>("/api-keys/me", &[]).await.map(|k| k.id).ok() } else { None };
                Ok((keys, own))
            }, move |(mut keys, own)| {
                for row in shown.take() {
                    g.remove(&row);
                }
                keys.sort_by_key(|k| k.name.to_lowercase());
                for k in keys {
                    let is_own = own.as_deref() == Some(&k.id);
                    let name = if k.name.is_empty() { crate::i18n::t("Unnamed key").to_string() } else { k.name.clone() };
                    let mut sub = vec![];
                    if is_own {
                        sub.push(crate::i18n::t("ImmichCtrl signs in with this key").to_string());
                    }
                    sub.push(permissions_label(&k.permissions));
                    sub.extend(k.created_at.as_deref().map(|c| crate::i18n::f("Created {a0}", &[("a0", &crate::ui::collections::short_date(c) as &dyn std::fmt::Display)])));
                    let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).subtitle(glib::markup_escape_text(&sub.join("  ·  "))).activatable(true).build();
                    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                    let (w, c, again) = (w.clone(), c.clone(), again.clone());
                    row.connect_activated(move |_| key_menu(&w, &c, &k, &name, is_own, again.clone()));
                    g.add(&row);
                    shown.borrow_mut().push(row);
                }
            });
        }
    });
    read();
    reload.replace(Some(read));
    {
        // (Holds the list for as long as this page is open.)
        let (w, c, reload) = (win.clone(), client.clone(), reload.clone());
        new.connect_clicked(move |_| {
            let (w2, c, reload) = (w.clone(), c.clone(), reload.clone());
            key_editor(&w, crate::i18n::t("New API key"), crate::i18n::t("Create key"), true, &["all".to_string()], move |n, chosen| {
                let (c, w3, reload) = (c.clone(), w2.clone(), reload.clone());
                run(&w2, async move { c.create_api_key(&n, &chosen).await }, move |created| {
                    let f = reload.borrow().clone();
                    if let Some(f) = f {
                        f();
                    }
                    let msg = adw::AlertDialog::new(Some(crate::i18n::t("Your new API key")), Some(&crate::i18n::f("{a0}\n\nCopy it now. Immich shows it only this once, and ImmichCtrl doesn't keep it.", &[("a0", &created.secret as &dyn std::fmt::Display)])));
                    msg.connect_map(|d| crate::ui::sheet::whole_buttons(d.upcast_ref()));
                    msg.add_responses(&[("close", crate::i18n::t("Close")), ("copy", crate::i18n::t("Copy key"))]);
                    let (s, w4) = (created.secret.clone(), w3.clone());
                    msg.connect_response(None, move |_, r| {
                        if r == "copy" {
                            crate::ui::util::copy_secret(&w4, &s);
                        }
                    });
                    msg.present(Some(w3.widget()));
                });
            });
        });
    }
    win.push(&util::toolbar_page(crate::i18n::t("API keys"), &crate::ui::util::back_bar(), &page));
}

fn key_menu(win: &Window, client: &Client, k: &crate::api::models::ApiKey, name: &str, own: bool, again: impl Fn() + Clone + 'static) {
    use crate::ui::sheet::{danger, item};
    let saved = {
        let (w, again) = (win.clone(), again.clone());
        move |c: Client, id: String, fields: serde_json::Value| {
            let (w2, again) = (w.clone(), again.clone());
            run(&w, async move { c.update_api_key(&id, fields).await }, move |_| {
                w2.toast(crate::i18n::t("API key saved"));
                again();
            });
        }
    };
    let rename = {
        let (w, c, id, name, saved) = (win.clone(), client.clone(), k.id.clone(), k.name.clone(), saved.clone());
        move || {
            let (c, id, saved) = (c.clone(), id.clone(), saved.clone());
            crate::ui::sheet::ask_text(&w, crate::i18n::t("Rename"), crate::i18n::t("Name"), &name, crate::i18n::t("Save"), false, move |n| saved(c.clone(), id.clone(), serde_json::json!({"name": n})));
        }
    };
    let change = {
        let (w, c, id, now, saved) = (win.clone(), client.clone(), k.id.clone(), k.permissions.clone(), saved.clone());
        move || {
            let (c, id, saved) = (c.clone(), id.clone(), saved.clone());
            key_editor(&w, crate::i18n::t("Change permissions"), crate::i18n::t("Save"), false, &now, move |_, p| saved(c.clone(), id.clone(), serde_json::json!({"permissions": p})));
        }
    };
    let delete = {
        let (w, c, id, name) = (win.clone(), client.clone(), k.id.clone(), name.to_string());
        move || {
            let (w2, c, id, again) = (w.clone(), c.clone(), id.clone(), again.clone());
            let body = if own { crate::i18n::t("ImmichCtrl signs in with this key. If you delete it, this app can't reach your server any more until you sign in again. This can't be undone.") } else { crate::i18n::t("Anything that signs in with this key stops working straight away. This can't be undone.") };
            confirm(&w, &crate::i18n::f("Delete {name}?", &[("name", &name as &dyn std::fmt::Display)]), body, crate::i18n::t("Delete"), move || {
                let (c, id, again, w3) = (c.clone(), id.clone(), again.clone(), w2.clone());
                run(&w2, async move { c.delete_api_key(&id).await }, move |_| {
                    w3.toast(crate::i18n::t("API key deleted"));
                    again();
                });
            });
        }
    };
    crate::ui::sheet::actions(win, name, vec![
        item("document-edit-symbolic", crate::i18n::t("Rename"), rename),
        item("emblem-system-symbolic", crate::i18n::t("Change permissions"), change),
        danger("user-trash-symbolic", crate::i18n::t("Delete key"), delete),
    ]);
}

/// The name (with `ask_name`) and what the key may do: everything, or a ticked list. What the key may do
/// already and isn't known here stays ticked, and is sent back unchanged.
fn key_editor(win: &Window, title: &str, ok: &str, ask_name: bool, now: &[String], save: impl Fn(String, Vec<String>) + 'static) {
    let page = adw::PreferencesPage::new();
    let top = adw::PreferencesGroup::new();
    let name = adw::EntryRow::builder().title(crate::i18n::t("Name")).visible(ask_name).build();
    crate::ui::hint::fits(&name);
    let all = adw::SwitchRow::builder().title(crate::i18n::t("Allow everything")).subtitle(crate::i18n::t("The key can do anything your account can")).active(now.iter().any(|p| p == "all")).build();
    top.add(&name);
    top.add(&all);
    page.add(&top);
    let picked: Rc<std::cell::RefCell<Vec<String>>> = Rc::new(std::cell::RefCell::new(now.iter().filter(|p| *p != "all").cloned().collect()));
    let list = adw::PreferencesGroup::new();
    page.add(&list);
    let make = gtk::Button::builder().label(ok).css_classes(["suggested-action", "pill"]).margin_start(24).margin_end(24).margin_top(8).margin_bottom(16).build();
    let count = gtk::Label::builder().css_classes(["dim-label"]).margin_top(8).build();
    let check: Rc<dyn Fn()> = Rc::new({
        let (name, all, picked, list, make, count) = (name.downgrade(), all.downgrade(), picked.clone(), list.downgrade(), make.downgrade(), count.downgrade());
        move || {
            let (Some(name), Some(all), Some(list), Some(make), Some(count)) = (name.upgrade(), all.upgrade(), list.upgrade(), make.upgrade(), count.upgrade()) else { return };
            let n = picked.borrow().len();
            list.set_visible(!all.is_active());
            count.set_visible(!all.is_active());
            count.set_label(&if n == 0 { crate::i18n::t("Tick at least one permission").to_string() } else { crate::i18n::plural("{a0} permission", "{a0} permissions", n) });
            make.set_sensitive((all.is_active() || n > 0) && (!ask_name || !name.text().trim().is_empty()));
        }
    });
    for (group, names) in grouped(now) {
        let ex = adw::ExpanderRow::builder().title(glib::markup_escape_text(&group)).build();
        let sub = {
            let (ex, picked, names) = (ex.downgrade(), picked.clone(), names.clone());
            move || {
                if let Some(ex) = ex.upgrade() {
                    let n = names.iter().filter(|p| picked.borrow().contains(p)).count();
                    ex.set_subtitle(&if n == 0 { String::new() } else { crate::i18n::plural("{a0} permission", "{a0} permissions", n) });
                }
            }
        };
        sub();
        for p in names {
            let r = adw::ActionRow::builder().title(glib::markup_escape_text(&p)).build();
            let c = gtk::CheckButton::builder().valign(gtk::Align::Center).active(picked.borrow().contains(&p)).build();
            r.add_suffix(&c);
            r.set_activatable_widget(Some(&c));
            let (picked, check, sub) = (picked.clone(), check.clone(), sub.clone());
            c.connect_toggled(move |c| {
                picked.borrow_mut().retain(|x| *x != p);
                if c.is_active() {
                    picked.borrow_mut().push(p.clone());
                }
                sub();
                check();
            });
            ex.add_row(&r);
        }
        list.add(&ex);
    }
    check();
    {
        let check = check.clone();
        all.connect_active_notify(move |_| check());
    }
    name.connect_changed(move |_| check());
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.set_vexpand(true);
    b.append(&page);
    b.append(&count);
    b.append(&make);
    let d = crate::ui::sheet::open(win, title, &b, 620);
    make.connect_clicked(move |_| {
        let p = if all.is_active() { vec!["all".to_string()] } else { picked.borrow().clone() };
        d.close();
        save(name.text().trim().to_string(), p);
    });
}

#[cfg(test)]
mod key_tests {
    #[test]
    fn unknown_permissions_are_kept() {
        let g = super::grouped(&["all".into(), "asset.fly".into(), "moon.read".into()]);
        assert!(g.iter().find(|x| x.0 == "asset").unwrap().1.contains(&"asset.fly".to_string()));
        assert_eq!(g.last().unwrap(), &("moon".to_string(), vec!["moon.read".to_string()]));
        assert_eq!(g.iter().map(|x| x.1.len()).sum::<usize>(), super::PERMISSIONS.len() + 2);
    }
}

/// The server's notification inbox.
pub fn notifications(win: &Window, client: Client) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::new();
    page.add(&g);
    let header = crate::ui::util::back_bar();
    let menu = gio::Menu::new();
    menu.append(Some(crate::i18n::t("Mark all as read")), Some("inbox.read"));
    menu.append(Some(crate::i18n::t("Delete all")), Some("inbox.delete"));
    header.pack_end(&gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(crate::i18n::t("More")).menu_model(&menu).build());
    let ids: Rc<std::cell::RefCell<Vec<String>>> = Default::default();
    {
        let (w, c, ids) = (win.clone(), client.clone(), ids.clone());
        run(win, async move { c.notifications().await }, move |list| {
            if list.is_empty() {
                g.set_title(crate::i18n::t("No notifications"));
                g.set_description(Some(crate::i18n::t("Messages from your server show up here: failed backups, album invitations and updates, and notes from the administrator.")));
            }
            for n in list {
                ids.borrow_mut().push(n.id.clone());
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(&n.title)).subtitle(glib::markup_escape_text(&n.description.unwrap_or_default())).subtitle_lines(3).build();
                if n.read_at.is_none() {
                    row.add_css_class("heading");
                }
                g.add(&row);
            }
            let _ = w;
        });
    }
    let p = util::toolbar_page(crate::i18n::t("Notifications"), &header, &page);
    let group = gio::SimpleActionGroup::new();
    for (name, delete) in [("read", false), ("delete", true)] {
        let a = gio::SimpleAction::new(name, None);
        let (w, c, ids) = (win.clone(), client.clone(), ids.clone());
        a.connect_activate(move |_, _| {
            let (c, list, w2) = (c.clone(), ids.borrow().clone(), w.clone());
            run(&w, async move { if delete { c.delete_notifications(&list).await } else { c.mark_notifications_read(&list).await } }, move |_| {
                w2.toast(if delete { crate::i18n::t("Notifications deleted") } else { crate::i18n::t("All marked as read") });
                w2.nav().pop();
            });
        });
        group.add_action(&a);
    }
    p.insert_action_group("inbox", Some(&group));
    win.push(&p);
}

pub fn change_password(win: &Window, client: Client) {
    let old = gtk::PasswordEntry::builder().placeholder_text(crate::i18n::t("Current password")).show_peek_icon(true).build();
    crate::ui::hint::fits(&old);
    let new = gtk::PasswordEntry::builder().placeholder_text(crate::i18n::t("New password")).show_peek_icon(true).activates_default(true).build();
    crate::ui::hint::fits(&new);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&old);
    col.append(&new);
    let d = adw::AlertDialog::new(Some(crate::i18n::t("Change password")), None);
    d.set_extra_child(Some(&col));
    d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Change"))]);
    d.set_default_response(Some("ok"));
    let w = win.clone();
    d.connect_response(None, move |_, r| {
        if r != "ok" {
            return;
        }
        let (c, o, n, w2) = (client.clone(), old.text().to_string(), new.text().to_string(), w.clone());
        run(&w, async move { c.change_password(&o, &n).await }, move |_| w2.toast(crate::i18n::t("Password changed")));
    });
    d.present(Some(win.widget()));
}

// ---------- Back up and restore settings (SettingsBackups.kt) ----------

/// Never in the file: accounts, sign-in, the app lock, read-only mode, whether backup is on.
fn shareable(p: &prefs::Prefs) -> serde_json::Value {
    let mut v = serde_json::to_value(p).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        for k in ["app_lock", "app_lock_timeout", "app_lock_fingerprint", "locked_folder_fingerprint", "locked_folder_fingers", "read_only", "backup_enabled", "backup_account", "phone_only"] {
            o.remove(k);
        }
    }
    v
}

/// What a setting is called on its page, for the question before a file is read.
fn setting_name(key: &str) -> String {
    use crate::i18n::t;
    let part = |of: &str, name: &str| format!("{of}: {name}");
    match key {
        "theme" => t("Theme"),
        "wallpaper_colour" => t("Colour from wallpaper"),
        "reduce_transparency" => t("Reduce transparency"),
        "columns" => t("Photos per row"),
        "group_by" => t("Group by"),
        "show_memories" => t("Memories"),
        "with_partners" => t("Partners' photos in Photos"),
        "show_local" => t("Show this phone's photos"),
        "storage_indicator" => t("Backup indicator"),
        "load_original" => t("Load originals when zooming"),
        "auto_play_videos" => t("Play videos automatically"),
        "loop_videos" => t("Loop videos"),
        "video_size" => t("Video quality"),
        "confirm_delete" => t("Ask before moving to the trash"),
        "share_size" => return part(t("Sharing"), t("Size")),
        "share_strip_location" => t("Remove location when sharing"),
        "open_with" => t("Show in “Open with”"),
        "cache_mb" => t("Image cache (MB)"),
        "album_sort" => t("Sort albums"),
        "album_grid" => return part(t("Albums"), t("Grid or list")),
        "slide_seconds" => return part(t("Slideshow"), t("Seconds per photo")),
        "slide_shuffle" => return part(t("Slideshow"), t("Shuffle")),
        "slide_loop" => return part(t("Slideshow"), t("Loop")),
        "show_maps" => t("Show maps"),
        "mini_map" => t("Map in photo details"),
        "admin_alerts" => t("Notify me about the server"),
        "admin_disk_percent" => t("Warn when the disk is"),
        "backup_folders" => return part(t("Backup"), t("Folders")),
        "background" => t("Run in the background"),
        "backup_parallel" => t("Uploads at the same time"),
        "backup_max_video_mb" => t("Skip videos larger than (MB)"),
        "backup_wifi_only" => t("Only on Wi-Fi"),
        "backup_charging_only" => t("Only while charging"),
        "backup_videos_wifi_only" => t("Videos only on Wi-Fi"),
        "backup_since" => t("Only what was taken since"),
        "album_sync" => t("Album sync"),
        "stack_edited" => t("Stack edited photos"),
        _ => return key.replace('_', " "),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    /// Every setting in the file has the name it has on its page.
    #[test]
    fn every_setting_has_its_name() {
        let all = super::shareable(&crate::data::prefs::Prefs::default());
        for k in all.as_object().unwrap().keys() {
            assert_ne!(super::setting_name(k), k.replace('_', " "), "{k}");
        }
    }
}

pub fn export_settings(win: &Window) {
    let w = win.clone();
    crate::data::away::expect_return();
    gtk::FileDialog::builder().title(crate::i18n::t("Save settings")).initial_name("immichctrl-settings.json").build().save(Some(win.widget()), gio::Cancellable::NONE, move |r| {
        if let Ok(f) = r {
            if let Some(path) = f.path() {
                let json = serde_json::to_vec_pretty(&shareable(&prefs::load())).unwrap_or_default();
                match crate::data::save_as::write(&path, &json) {
                    Ok(()) => w.toast(crate::i18n::t("Settings saved")),
                    Err(e) => w.toast(&crate::plain::error(&e)),
                }
            }
        }
    });
}

/// `done`: they are the ones of the file now.
pub fn import_settings(win: &Window, done: impl Fn() + Clone + 'static) {
    let w = win.clone();
    crate::data::away::expect_return();
    gtk::FileDialog::builder().title(crate::i18n::t("Restore settings")).build().open(Some(win.widget()), gio::Cancellable::NONE, move |r| {
        let Ok(f) = r else { return };
        let Some(path) = f.path() else { return };
        let Ok(bytes) = std::fs::read(&path) else { return w.toast(crate::i18n::t("Couldn't read that file")) };
        let Ok(incoming) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return w.toast(crate::i18n::t("That isn't an ImmichCtrl settings file")) };
        let current = prefs::load();
        let mut merged = serde_json::to_value(&current).unwrap_or_default();
        let mut changes = vec![];
        if let (Some(m), Some(i)) = (merged.as_object_mut(), shareable(&prefs::load()).as_object().cloned().zip(incoming.as_object().cloned())) {
            let (allowed, inc) = i;
            for (k, v) in inc {
                if allowed.contains_key(&k) && m.get(&k) != Some(&v) {
                    changes.push(setting_name(&k));
                    m.insert(k, v);
                }
            }
        }
        if changes.is_empty() {
            return w.toast(crate::i18n::t("Nothing to change"));
        }
        // Show what it would change first.
        let d = adw::AlertDialog::new(Some(crate::i18n::t("Restore these settings?")), Some(&changes.join("\n")));
        d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Restore"))]);
        let (w2, done) = (w.clone(), done.clone());
        d.connect_response(None, move |_, r| {
            if r == "ok" {
                if let Ok(p) = serde_json::from_value::<prefs::Prefs>(merged.clone()) {
                    prefs::save(&p);
                    crate::theme::apply(&p.theme);
                    crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
                    done();
                    w2.toast(crate::i18n::t("Settings restored"));
                }
            }
        });
        d.present(Some(w.widget()));
    });
}
