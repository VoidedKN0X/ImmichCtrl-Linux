// SPDX-License-Identifier: GPL-3.0-only
//! Backup settings and status (BackupScreen.kt).

use adw::prelude::*;

use crate::backup;
use crate::data::prefs;
use crate::ui::{util, window::Window};

pub fn page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let p = prefs::load();

    let status = adw::PreferencesGroup::builder().title("Status").build();
    let state = adw::ActionRow::builder().title("Backup").subtitle("Idle").build();
    let bar = gtk::ProgressBar::builder().valign(gtk::Align::Center).width_request(80).build();
    state.add_suffix(&bar);
    status.add(&state);
    let now = adw::ButtonRow::builder().title("Back up now").build();
    status.add(&now);
    page.add(&status);
    let show = {
        let (state, bar) = (state.clone(), bar.clone());
        move |s: &backup::Status| {
            if s.running {
                state.set_subtitle(&if s.total == 0 { "Looking for new photos…".to_string() } else { format!("{} of {} · {}", s.done, s.total, s.current) });
                bar.set_fraction(if s.total == 0 { 0.0 } else { s.done as f64 / s.total as f64 });
            } else {
                let mut t = match &s.last_run { Some(t) => format!("Last checked at {t}"), None => "Idle".into() };
                if s.uploaded > 0 {
                    t = format!("{t} · {} backed up", s.uploaded);
                }
                if let Some(e) = &s.error {
                    t = format!("{t}\nProblem: {e}");
                }
                state.set_subtitle(&gtk::glib::markup_escape_text(&t));
                bar.set_fraction(if s.error.is_none() && s.last_run.is_some() { 1.0 } else { 0.0 });
            }
        }
    };
    show(&backup::status());
    backup::on_status(show);
    {
        let win = win.clone();
        now.connect_activated(move |_| backup::run_now(&win));
    }

    let settings = adw::PreferencesGroup::builder().title("Automatic backup").build();
    let auto = adw::SwitchRow::builder().title("Back up automatically").subtitle("New photos and videos in the folders below go to Immich").active(p.backup_enabled).build();
    let bg = adw::SwitchRow::builder().title("Keep running in the background").subtitle("Keep backing up with the window closed, and start at login").active(p.background).build();
    let parallel = adw::SpinRow::with_range(1.0, 4.0, 1.0);
    parallel.set_title("Uploads at the same time");
    parallel.set_value(p.backup_parallel as f64);
    let maxv = adw::SpinRow::with_range(0.0, 10000.0, 50.0);
    maxv.set_title("Skip videos larger than (MB)");
    maxv.set_subtitle("0 backs up every video");
    maxv.set_value(p.backup_max_video_mb as f64);
    settings.add(&auto);
    settings.add(&bg);
    settings.add(&parallel);
    settings.add(&maxv);
    page.add(&settings);
    {
        let win = win.clone();
        auto.connect_active_notify(move |r| {
            let mut p = prefs::load();
            p.backup_enabled = r.is_active();
            prefs::save(&p);
            if p.backup_enabled {
                backup::run_now(&win);
            }
        });
    }
    bg.connect_active_notify(|r| {
        let mut p = prefs::load();
        p.background = r.is_active();
        prefs::save(&p);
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

    let folders = adw::PreferencesGroup::builder().title("Folders").description("Photos and videos in these folders (and their subfolders) are backed up.").build();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text("Add a folder").css_classes(["flat"]).build();
    folders.set_header_suffix(Some(&add));
    for f in p.backup_folders.clone() {
        folders.add(&folder_row(&folders, f));
    }
    {
        let (win, folders) = (win.clone(), folders.clone());
        add.connect_clicked(move |_| {
            let folders = folders.clone();
            gtk::FileDialog::builder().title("Folder to back up").build().select_folder(Some(win.widget()), gtk::gio::Cancellable::NONE, move |r| {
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
    util::toolbar_page("Backup", &adw::HeaderBar::new(), &page)
}

fn folder_row(group: &adw::PreferencesGroup, f: String) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&f)).build();
    let rm = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).css_classes(["flat"]).build();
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
