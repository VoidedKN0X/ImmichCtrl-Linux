// SPDX-License-Identifier: GPL-3.0-only
//! Backup settings and status (BackupScreen.kt).

use adw::prelude::*;

use crate::backup;
use crate::data::prefs;
use crate::ui::{util, window::Window};

pub fn page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let p = prefs::load();

    let status = adw::PreferencesGroup::builder().title(crate::i18n::t("Status")).build();
    let state = adw::ActionRow::builder().title(crate::i18n::t("Backup")).subtitle(crate::i18n::t("Idle")).build();
    let bar = gtk::ProgressBar::builder().valign(gtk::Align::Center).width_request(80).build();
    state.add_suffix(&bar);
    status.add(&state);
    let now = adw::ButtonRow::builder().title(crate::i18n::t("Back up now")).build();
    status.add(&now);
    page.add(&status);
    let show = {
        let (state, bar) = (state.clone(), bar.clone());
        move |s: &backup::Status| {
            if s.running {
                state.set_subtitle(&if s.total == 0 { crate::i18n::t("Looking for new photos…").to_string() } else { crate::i18n::f("{a0} of {a1} · {a2}", &[("a0", &s.done as &dyn std::fmt::Display), ("a1", &s.total as &dyn std::fmt::Display), ("a2", &s.current as &dyn std::fmt::Display)]) });
                bar.set_fraction(if s.total == 0 { 0.0 } else { s.done as f64 / s.total as f64 });
            } else {
                let mut t = match &s.last_run { Some(t) => crate::i18n::f("Last checked at {t}", &[("t", &t as &dyn std::fmt::Display)]), None => crate::i18n::t("Idle").into() };
                if s.uploaded > 0 {
                    t = crate::i18n::f("{t} · {a0} backed up", &[("t", &t as &dyn std::fmt::Display), ("a0", &s.uploaded as &dyn std::fmt::Display)]);
                }
                if let Some(e) = &s.error {
                    t = crate::i18n::f("{t}\nProblem: {e}", &[("t", &t as &dyn std::fmt::Display), ("e", &e as &dyn std::fmt::Display)]);
                }
                state.set_subtitle(&gtk::glib::markup_escape_text(&t));
                bar.set_fraction(if s.error.is_none() && s.last_run.is_some() { 1.0 } else { 0.0 });
            }
        }
    };
    show(&backup::status());
    backup::on_status(&state, show);
    {
        let win = win.clone();
        now.connect_activated(move |_| backup::run_now(&win));
    }

    let settings = adw::PreferencesGroup::builder().title(crate::i18n::t("Automatic backup")).build();
    let auto = adw::SwitchRow::builder().title(crate::i18n::t("Back up automatically")).subtitle(crate::i18n::t("New photos and videos in the folders below go to Immich")).active(p.backup_enabled).build();
    let bg_sub = |on: bool| if on { crate::i18n::t("Keep backing up with the window closed, and start at login") } else { crate::i18n::t("Off: ImmichCtrl quits when you close it and doesn't start at login, so nothing is backed up until you open it") };
    let bg = adw::SwitchRow::builder().title(crate::i18n::t("Run in the background")).subtitle(bg_sub(p.background)).active(p.background).build();
    let parallel = adw::SpinRow::with_range(1.0, 4.0, 1.0);
    parallel.set_title(crate::i18n::t("Uploads at the same time"));
    parallel.set_value(p.backup_parallel as f64);
    let maxv = adw::SpinRow::with_range(0.0, 10000.0, 50.0);
    maxv.set_title(crate::i18n::t("Skip videos larger than (MB)"));
    maxv.set_subtitle(crate::i18n::t("0 backs up every video"));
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
    page.add(&settings);
    wifi.connect_active_notify(|r| { let mut p = prefs::load(); p.backup_wifi_only = r.is_active(); prefs::save(&p); });
    charge.connect_active_notify(|r| { let mut p = prefs::load(); p.backup_charging_only = r.is_active(); prefs::save(&p); });
    vwifi.connect_active_notify(|r| { let mut p = prefs::load(); p.backup_videos_wifi_only = r.is_active(); prefs::save(&p); });
    sync.connect_active_notify(|r| { let mut p = prefs::load(); p.album_sync = r.is_active(); prefs::save(&p); });
    {
        let w = win.clone();
        since.connect_activated(move |row| {
            let entry = gtk::Entry::builder().placeholder_text(crate::i18n::t("YYYY-MM-DD (leave empty for everything)")).text(prefs::load().backup_since).activates_default(true).build();
            let d = adw::AlertDialog::new(Some(crate::i18n::t("Only what was taken since")), None);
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
    let free = adw::PreferencesGroup::builder().title(crate::i18n::t("Free up space")).build();
    let (files, size) = backup::freeable();
    let free_row = adw::ButtonRow::builder().title(crate::i18n::f("Remove {a0} backed-up photos and videos ({a1}) from this phone", &[("a0", &files.len() as &dyn std::fmt::Display), ("a1", &util::bytes(size as i64) as &dyn std::fmt::Display)])).sensitive(!files.is_empty()).build();
    free.add(&free_row);
    free.set_description(Some(crate::i18n::t("They stay safe on your Immich server, and go to this phone's trash first.")));
    page.add(&free);
    {
        let w = win.clone();
        free_row.connect_activated(move |row| {
            let d = adw::AlertDialog::new(Some(crate::i18n::t("Free up space?")), Some(&crate::i18n::f("{a0} photos and videos that are safely on the server go to this phone's trash.", &[("a0", &files.len() as &dyn std::fmt::Display)])));
            d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Free up space"))]);
            d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
            let (files, w2, row) = (files.clone(), w.clone(), row.clone());
            d.connect_response(None, move |_, r| {
                if r != "ok" {
                    return;
                }
                let n = files.iter().filter(|f| gtk::gio::File::for_path(f).trash(gtk::gio::Cancellable::NONE).is_ok()).count();
                w2.toast(&crate::i18n::f("{n} moved to this phone's trash", &[("n", &n as &dyn std::fmt::Display)]));
                row.set_sensitive(false);
            });
            d.present(Some(w.widget()));
        });
    }
    {
        let win = win.clone();
        auto.connect_active_notify(move |r| {
            let mut p = prefs::load();
            p.backup_enabled = r.is_active();
            prefs::save(&p);
            crate::set_resident(p.background && p.backup_enabled);
            if p.backup_enabled {
                backup::run_now(&win);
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
    util::toolbar_page(crate::i18n::t("Backup"), &crate::ui::util::back_bar(), &page)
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
