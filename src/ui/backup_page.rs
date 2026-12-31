// SPDX-License-Identifier: GPL-3.0-only
//! Backup settings and status (BackupScreen.kt).

use adw::prelude::*;

use crate::backup;
use crate::data::prefs;
use crate::ui::{util, window::Window};

pub fn page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let p = prefs::load();
    let owner = win.client().map(|c| c.owner).unwrap_or_default();

    let status = adw::PreferencesGroup::builder().title(crate::i18n::t("Status")).build();
    let state = adw::ActionRow::builder().title(crate::i18n::t("Backup")).subtitle(" ").build();
    let bar = gtk::ProgressBar::builder().valign(gtk::Align::Center).width_request(80).build();
    state.add_suffix(&bar);
    status.add(&state);
    let now = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Back up now")));
    status.add(&now);
    page.add(&status);
    let show = {
        let (state, bar, owner) = (state.clone(), bar.clone(), owner.clone());
        move |s: &backup::Status| {
            if s.running && s.owner != *owner {
                state.set_subtitle(crate::i18n::t("Another account's backup is running"));
                return bar.set_visible(false);
            }
            if s.running {
                state.set_subtitle(&gtk::glib::markup_escape_text(&if s.total == 0 { crate::i18n::t("Looking for new photos…").to_string() } else { crate::i18n::f("{a0} of {a1} · {a2}", &[("a0", &s.done as &dyn std::fmt::Display), ("a1", &s.total as &dyn std::fmt::Display), ("a2", &s.current as &dyn std::fmt::Display)]).trim_end_matches([' ', '·']).to_string() }));
            } else {
                state.set_subtitle(&gtk::glib::markup_escape_text(&s.text()));
            }
            bar.set_fraction(s.part());
            // (What went wrong needs the width, and a bar that isn't full says less than it.)
            bar.set_visible(s.running || s.part() == 1.0);
        }
    };
    // What is known of the last one comes from the disk.
    let read = {
        let (show, owner) = (show.clone(), owner.clone());
        move || {
            let (show, owner) = (show.clone(), owner.clone());
            crate::rt::spawn_local(async move { show(&backup::status_of(&owner).await) });
        }
    };
    read();
    {
        let owner = owner.clone();
        // (Another account's backup that ended says nothing about this one's.)
        backup::on_status(&state, move |s| if s.running || s.owner == *owner { show(s) } else { read() });
    }
    {
        let win = win.clone();
        now.connect_activated(move |_| {
            crate::api::ask_again();
            backup::run_now(&win);
        });
    }

    let settings = adw::PreferencesGroup::builder().title(crate::i18n::t("Automatic backup")).build();
    let auto = adw::SwitchRow::builder().title(crate::i18n::t("Back up automatically")).subtitle(auto_sub(&p, &owner)).active(p.backs_up(&owner)).build();
    let bg_sub = |on: bool| if on { crate::i18n::t("Keep backing up with the window closed, and start at login") } else { crate::i18n::t("Off: ImmichCtrl quits when you close it and doesn't start at login, so nothing is backed up until you open it") };
    let bg = adw::SwitchRow::builder().title(crate::i18n::t("Run in the background")).subtitle(bg_sub(p.background)).active(p.background).build();
    let parallel = adw::SpinRow::with_range(1.0, 4.0, 1.0);
    parallel.set_title(crate::i18n::t("Uploads at the same time"));
    parallel.connect_input(|r| super::util::typed(&r.text(), &r.adjustment()));
    parallel.set_value(p.backup_parallel as f64);
    let maxv = adw::SpinRow::with_range(0.0, 10000.0, 50.0);
    maxv.set_title(crate::i18n::t("Skip videos larger than (MB)"));
    maxv.set_subtitle(crate::i18n::t("0 backs up every video"));
    maxv.connect_input(|r| super::util::typed(&r.text(), &r.adjustment()));
    maxv.set_value(p.backup_max_video_mb as f64);
    let wifi = adw::SwitchRow::builder().title(crate::i18n::t("Only on Wi-Fi")).subtitle(crate::i18n::t("Not on mobile data")).active(p.backup_wifi_only).build();
    let charge = adw::SwitchRow::builder().title(crate::i18n::t("Only while charging")).active(p.backup_charging_only).build();
    let vwifi = adw::SwitchRow::builder().title(crate::i18n::t("Videos only on Wi-Fi")).active(p.backup_videos_wifi_only).build();
    // As on Android: the row says what's chosen; tapping it asks for the date.
    let since_sub = |v: &str| if v.is_empty() { crate::i18n::t("Everything, however old").to_string() } else { crate::i18n::f("From {a0}", &[("a0", &v)]) };
    let since = adw::ActionRow::builder().title(crate::i18n::t("Only what was taken since")).subtitle(since_sub(&p.backup_since)).activatable(true).build();
    since.add_suffix(&gtk::Image::from_icon_name("document-edit-symbolic"));
    let sync = adw::SwitchRow::builder().title(crate::i18n::t("Album sync")).subtitle(crate::i18n::t("Each phone folder becomes a matching Immich album")).active(p.album_sync).build();
    settings.add(&auto);
    settings.add(&bg);
    settings.add(&wifi);
    settings.add(&charge);
    settings.add(&vwifi);
    settings.add(&parallel);
    settings.add(&maxv);
    settings.add(&since);
    settings.add(&sync);
    let stack = adw::SwitchRow::builder().title(crate::i18n::t("Stack edited photos")).subtitle(crate::i18n::t("A photo you edited after it was backed up goes on top of the first version")).active(p.stack_edited).build();
    stack.connect_active_notify(|r| { let mut p = prefs::load(); p.stack_edited = r.is_active(); prefs::save(&p); });
    let file = adw::ActionRow::builder().title(crate::i18n::t("Reorganise into albums")).subtitle(crate::i18n::t("Also file everything already backed up from this phone")).activatable(true).visible(p.album_sync).build();
    file.add_suffix(&gtk::Image::from_icon_name("folder-pictures-symbolic"));
    settings.add(&file);
    settings.add(&stack);
    {
        let w = win.clone();
        file.connect_activated(move |row| {
            let Some(client) = w.client() else { return };
            w.toast(crate::i18n::t("Filing backed-up photos into albums"));
            row.set_sensitive(false);
            let (w, row) = (w.clone(), row.downgrade());
            crate::rt::spawn_local(async move {
                let r = crate::rt::run(async move { backup::reorganise(&client).await }).await;
                if let Some(row) = row.upgrade() {
                    row.set_sensitive(true);
                }
                match r {
                    Ok(()) => {
                        backup::albums_filed();
                        crate::ui::library::reload_albums();
                    }
                    Err(e) => w.toast(&util::humanize(&e)),
                }
            });
        });
    }
    page.add(&settings);
    wifi.connect_active_notify(|r| { let mut p = prefs::load(); p.backup_wifi_only = r.is_active(); prefs::save(&p); });
    charge.connect_active_notify(|r| { let mut p = prefs::load(); p.backup_charging_only = r.is_active(); prefs::save(&p); });
    vwifi.connect_active_notify(|r| { let mut p = prefs::load(); p.backup_videos_wifi_only = r.is_active(); prefs::save(&p); });
    sync.connect_active_notify(move |r| { let mut p = prefs::load(); p.album_sync = r.is_active(); prefs::save(&p); file.set_visible(r.is_active()); });
    {
        let w = win.clone();
        since.connect_activated(move |row| {
            let entry = gtk::Entry::builder().placeholder_text(crate::i18n::t("YYYY-MM-DD")).text(prefs::load().backup_since).activates_default(true).build();
            crate::ui::hint::fits(&entry);
            entry.update_property(&[gtk::accessible::Property::Label(crate::i18n::t("YYYY-MM-DD (leave empty for everything)"))]);
            let d = adw::AlertDialog::new(Some(crate::i18n::t("Only what was taken since")), Some(crate::i18n::t("Empty: everything")));
            d.set_extra_child(Some(&entry));
            d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Save"))]);
            d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
            d.set_default_response(Some("ok"));
            let (w2, row) = (w.clone(), row.downgrade());
            d.connect_response(None, move |_, r| {
                if r != "ok" {
                    return;
                }
                let t = entry.text().trim().to_string();
                if !t.is_empty() && gtk::glib::DateTime::from_iso8601(&format!("{t}T00:00:00Z"), None).is_err() {
                    return w2.toast(crate::i18n::t("Use the date like 2026-01-31"));
                }
                let mut p = prefs::load();
                p.backup_since = t.clone();
                prefs::save(&p);
                if let Some(row) = row.upgrade() {
                    row.set_subtitle(&since_sub(&t));
                }
            });
            d.present(Some(w.widget()));
        });
    }

    // Free up space: backed-up photos go to the trash on this phone.
    let free = adw::PreferencesGroup::new();
    let free_row = adw::ActionRow::builder().title(crate::i18n::t("Free up space")).subtitle(crate::i18n::t("Remove phone copies of photos that are backed up")).activatable(true).build();
    free_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    free.add(&free_row);
    page.add(&free);
    {
        let w = win.clone();
        free_row.connect_activated(move |_| w.push(&crate::ui::free_up::page(&w)));
    }
    {
        let win = win.clone();
        auto.connect_active_notify(move |r| {
            let mut p = prefs::load();
            // Backups only ever go to the account they were turned on for.
            p.backup_enabled = r.is_active();
            p.backup_account = if r.is_active() { owner.to_string() } else { String::new() };
            prefs::save(&p);
            r.set_subtitle(auto_sub(&p, &owner));
            crate::set_resident(p.background && p.backup_enabled);
            if p.backup_enabled {
                backup::run_now(&win);
            } else {
                // (The Photos tab says that it is off.)
                backup::look_again(&owner);
            }
        });
    }
    bg.connect_active_notify(move |r| {
        let mut p = prefs::load();
        p.background = r.is_active();
        prefs::save(&p);
        r.set_subtitle(bg_sub(p.background));
        crate::set_resident(p.background && p.backup_enabled);
    });
    parallel.connect_value_notify(|r| {
        let mut p = prefs::load();
        p.backup_parallel = r.value() as u32;
        prefs::save(&p);
    });
    maxv.connect_value_notify(|r| {
        let mut p = prefs::load();
        p.backup_max_video_mb = r.value() as u64;
        prefs::save(&p);
    });

    let folders = adw::PreferencesGroup::builder().title(crate::i18n::t("Folders")).description(crate::i18n::t("Photos and videos in these folders (and their subfolders) are backed up.")).build();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(crate::i18n::t("Add a folder")).css_classes(["flat"]).build();
    folders.set_header_suffix(Some(&add));
    for f in p.backup_folders.clone() {
        folders.add(&folder_row(&folders, f));
    }
    {
        let (win, folders) = (win.clone(), folders.clone());
        add.connect_clicked(move |_| {
            let folders = folders.clone();
            crate::data::away::expect_return();
            gtk::FileDialog::builder().title(crate::i18n::t("Folder to back up")).build().select_folder(Some(win.widget()), gtk::gio::Cancellable::NONE, move |r| {
                if let Ok(f) = r {
                    if let Some(path) = f.path() {
                        let s = path.display().to_string();
                        let mut p = prefs::load();
                        if !p.backup_folders.contains(&s) {
                            p.backup_folders.push(s.clone());
                            prefs::save(&p);
                            folders.add(&folder_row(&folders, s));
                        }
                    }
                }
            });
        });
    }
    page.add(&folders);

    let again = adw::PreferencesGroup::new();
    let again_row = adw::ActionRow::builder().title(crate::i18n::t("Check everything again")).subtitle(crate::i18n::t("Forget what this phone has uploaded and re-check every photo with the server. Nothing is uploaded twice.")).activatable(true).build();
    again_row.add_prefix(&gtk::Image::from_icon_name("view-refresh-symbolic"));
    again.add(&again_row);
    page.add(&again);
    {
        let w = win.clone();
        again_row.connect_activated(move |_| {
            let w2 = w.clone();
            crate::ui::sheet::confirm(&w, crate::i18n::t("Check everything again?"), crate::i18n::t("The next backup compares every photo on this phone with the server. It takes a while but won't make duplicates."), crate::i18n::t("Check again"), false, move || {
                // Not under a backup that is running: what it notes would be half a list.
                if backup::status().running {
                    return w2.toast(crate::i18n::t("A backup is running. Try again when it's done."));
                }
                if let Some(c) = w2.client() {
                    backup::forget_all(&c.owner);
                }
                backup::run_now(&w2);
            });
        });
    }
    util::toolbar_page(crate::i18n::t("Backup"), &crate::ui::util::back_bar(), &page)
}

fn auto_sub(p: &prefs::Prefs, owner: &str) -> &'static str {
    if p.backup_enabled && !p.backs_up(owner) {
        crate::i18n::t("On for another account. Turn it on here to back up to this one instead.")
    } else {
        crate::i18n::t("New photos and videos in the folders below go to Immich")
    }
}

fn folder_row(group: &adw::PreferencesGroup, f: String) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&f)).build();
    let rm = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text(crate::i18n::t("Remove")).valign(gtk::Align::Center).css_classes(["flat"]).build();
    row.add_suffix(&rm);
    let (group, row2) = (group.clone(), row.clone());
    rm.connect_clicked(move |_| {
        let mut p = prefs::load();
        p.backup_folders.retain(|x| x != &f);
        prefs::save(&p);
        group.remove(&row2);
    });
    row
}
