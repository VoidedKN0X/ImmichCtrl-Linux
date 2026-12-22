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
    let add = adw::ButtonRow::builder().title(crate::i18n::t("Add an account")).start_icon_name("list-add-symbolic").build();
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
    win.push(&util::toolbar_page(crate::i18n::t("Servers and accounts"), &crate::ui::util::back_bar(), &page));
}

/// Where the account is signed in; sign one or all others out.
pub fn devices(win: &Window, client: Client) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().description(crate::i18n::t("Devices signed in to your Immich account with a password or OAuth. Apps that use an API key are under API keys.")).build();
    page.add(&g);
    let og = adw::PreferencesGroup::new();
    let all = adw::ButtonRow::builder().title(crate::i18n::t("Sign out all other devices")).build();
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

/// A row's title as plain text again (rows show markup).
fn unescape(title: &str) -> String {
    gtk::pango::parse_markup(title, '\0').map(|(_, text, _)| text.to_string()).unwrap_or_else(|_| title.to_string())
}

const PERMISSIONS: &[(&str, &str)] = &[
    ("all", "All permissions"),
    ("asset.read", "View photos"),
    ("asset.upload", "Upload photos"),
    ("asset.update", "Change photos"),
    ("asset.delete", "Delete photos"),
    ("asset.download", "Download photos"),
    ("album.read", "View albums"),
    ("album.create", "Create albums"),
    ("album.update", "Change albums"),
    ("timeline.read", "View the timeline"),
    ("person.read", "View people"),
    ("library.read", "View libraries"),
];

/// API keys for other apps and scripts.
pub fn api_keys(win: &Window, client: Client) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().description(crate::i18n::t("An API key lets another app or a script use your Immich account without your password. Immich never shows a key's secret again after it is made.")).build();
    let new = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(crate::i18n::t("New API key")).css_classes(["flat"]).build();
    g.set_header_suffix(Some(&new));
    page.add(&g);
    let reload: Rc<dyn Fn()> = Rc::new({
        let (w, c, g) = (win.clone(), client.clone(), g.clone());
        // The rows shown now: replaced when the list is read again after making a key.
        let shown: Rc<std::cell::RefCell<Vec<adw::ActionRow>>> = Rc::default();
        move || {
            let (w, c, g, shown) = (w.clone(), c.clone(), g.clone(), shown.clone());
            let c2 = c.clone();
            run(&w.clone(), async move { c2.api_keys().await }, move |keys| {
                for row in shown.take() {
                    // (A deleted key's row is gone already.)
                    if row.parent().is_some() {
                        g.remove(&row);
                    }
                }
                for k in keys {
                    let row = adw::ActionRow::builder().title(glib::markup_escape_text(if k.name.is_empty() { crate::i18n::t("Unnamed key") } else { &k.name })).subtitle(k.created_at.as_deref().map(|c| crate::i18n::f("Created {a0}", &[("a0", &util::date_label(c) as &dyn std::fmt::Display)])).unwrap_or_default()).build();
                    let ren = gtk::Button::builder().icon_name("document-edit-symbolic").valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Rename")).css_classes(["flat"]).build();
                    let del = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Delete key")).css_classes(["flat"]).build();
                    row.add_suffix(&ren);
                    row.add_suffix(&del);
                    {
                        let (w, c, id, row2) = (w.clone(), c.clone(), k.id.clone(), row.clone());
                        ren.connect_clicked(move |_| {
                            let (w2, c, id, row2) = (w.clone(), c.clone(), id.clone(), row2.clone());
                            crate::ui::library::ask_name(&w, crate::i18n::t("Rename"), move |n| {
                                let (c, id, row2, n2) = (c.clone(), id.clone(), row2.clone(), n.clone());
                                run(&w2, async move { c.rename_api_key(&id, &n).await }, move |_| row2.set_title(&glib::markup_escape_text(&n2)));
                            });
                        });
                    }
                    {
                        let (w, c, id, g, row2) = (w.clone(), c.clone(), k.id.clone(), g.clone(), row.clone());
                        del.connect_clicked(move |_| {
                            let (w2, c, id, g, row2) = (w.clone(), c.clone(), id.clone(), g.clone(), row2.clone());
                            // (The name as it is now, after a rename.)
                            let name = unescape(&row2.title());
                            confirm(&w, &crate::i18n::f("Delete {name}?", &[("name", &name as &dyn std::fmt::Display)]), crate::i18n::t("Anything that signs in with this key stops working straight away. This can't be undone."), crate::i18n::t("Delete"), move || {
                                let (c, id, g, row2) = (c.clone(), id.clone(), g.clone(), row2.clone());
                                run(&w2, async move { c.delete_api_key(&id).await }, move |_| g.remove(&row2));
                            });
                        });
                    }
                    g.add(&row);
                    shown.borrow_mut().push(row);
                }
            });
        }
    });
    reload();
    {
        let (w, c, reload) = (win.clone(), client.clone(), reload.clone());
        new.connect_clicked(move |_| {
            let page = adw::PreferencesPage::new();
            let gg = adw::PreferencesGroup::new();
            let name = adw::EntryRow::builder().title(crate::i18n::t("Name")).build();
            gg.add(&name);
            let perms = adw::PreferencesGroup::builder().title(crate::i18n::t("What it may do")).build();
            let checks: Vec<(adw::SwitchRow, &str)> = PERMISSIONS.iter().map(|(k, t)| (adw::SwitchRow::builder().title(crate::i18n::t(t)).active(*k == "all").build(), *k)).collect();
            for (r, _) in &checks {
                perms.add(r);
            }
            let bg = adw::PreferencesGroup::new();
            let make = gtk::Button::builder().label(crate::i18n::t("Create key")).css_classes(["suggested-action", "pill"]).build();
            bg.add(&make);
            page.add(&gg);
            page.add(&perms);
            page.add(&bg);
            // A key that may do nothing can't be made (a message would show behind this sheet).
            let rows: Rc<Vec<glib::WeakRef<adw::SwitchRow>>> = Rc::new(checks.iter().map(|(r, _)| r.downgrade()).collect());
            for (r, _) in &checks {
                let (all, make, perms) = (rows.clone(), make.clone(), perms.clone());
                r.connect_active_notify(move |_| {
                    let any = all.iter().filter_map(|r| r.upgrade()).any(|r| r.is_active());
                    make.set_sensitive(any);
                    perms.set_description((!any).then(|| crate::i18n::t("Tick at least one permission")));
                });
            }
            let tv = adw::ToolbarView::new();
            tv.add_top_bar(&adw::HeaderBar::new());
            tv.set_content(Some(&page));
            let d = adw::Dialog::builder().title(crate::i18n::t("New API key")).content_height(620).child(&tv).build();
            d.present(Some(w.widget()));
            let (w, c, reload) = (w.clone(), c.clone(), reload.clone());
            make.connect_clicked(move |_| {
                let chosen: Vec<String> = checks.iter().filter(|(r, _)| r.is_active()).map(|(_, k)| k.to_string()).collect();
                let (c, n, d, w2, reload) = (c.clone(), name.text().to_string(), d.clone(), w.clone(), reload.clone());
                run(&w, async move { c.create_api_key(&n, &chosen).await }, move |created| {
                    d.close();
                    reload();
                    let msg = adw::AlertDialog::new(Some(crate::i18n::t("Your new API key")), Some(&crate::i18n::f("{a0}\n\nCopy it now. Immich shows it only this once, and ImmichCtrl doesn't keep it.", &[("a0", &created.secret as &dyn std::fmt::Display)])));
                    msg.add_responses(&[("close", crate::i18n::t("Close")), ("copy", crate::i18n::t("Copy key"))]);
                    let s = created.secret.clone();
                    let w3 = w2.clone();
                    msg.connect_response(None, move |_, r| {
                        if r == "copy" {
                            w3.widget().clipboard().set_text(&s);
                            w3.toast(crate::i18n::t("Copied"));
                        }
                    });
                    msg.present(Some(w2.widget()));
                });
            });
        });
    }
    win.push(&util::toolbar_page(crate::i18n::t("API keys"), &crate::ui::util::back_bar(), &page));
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
    let new = gtk::PasswordEntry::builder().placeholder_text(crate::i18n::t("New password")).show_peek_icon(true).activates_default(true).build();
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
        for k in ["app_lock", "app_lock_timeout", "app_lock_fingerprint", "locked_folder_fingerprint", "read_only", "backup_enabled", "phone_only"] {
            o.remove(k);
        }
    }
    v
}

pub fn export_settings(win: &Window) {
    let w = win.clone();
    gtk::FileDialog::builder().title(crate::i18n::t("Save settings")).initial_name("immichctrl-settings.json").build().save(Some(win.widget()), gio::Cancellable::NONE, move |r| {
        if let Ok(f) = r {
            if let Some(path) = f.path() {
                let json = serde_json::to_vec_pretty(&shareable(&prefs::load())).unwrap_or_default();
                match std::fs::write(&path, json) {
                    Ok(()) => w.toast(crate::i18n::t("Settings saved")),
                    Err(e) => w.toast(&crate::plain::error(&e)),
                }
            }
        }
    });
}

pub fn import_settings(win: &Window) {
    let w = win.clone();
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
                    changes.push(k.replace('_', " "));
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
        let w2 = w.clone();
        d.connect_response(None, move |_, r| {
            if r == "ok" {
                if let Ok(p) = serde_json::from_value::<prefs::Prefs>(merged.clone()) {
                    prefs::save(&p);
                    crate::theme::apply(&p.theme);
                    crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
                    w2.toast(crate::i18n::t("Settings restored"));
                }
            }
        });
        d.present(Some(w.widget()));
    });
}
