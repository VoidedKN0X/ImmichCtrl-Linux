// SPDX-License-Identifier: GPL-3.0-only
//! Server administration (admin accounts): storage, users, background jobs, and the
//! hourly alerts for failed jobs, low disk space and new Immich releases.

use std::cell::RefCell;
use std::collections::HashSet;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::api::Client;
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

pub fn page(win: &Window, client: Client) {
    let page = adw::PreferencesPage::new();
    let storage = adw::PreferencesGroup::builder().title("Storage").build();
    let disk = adw::ActionRow::builder().title("Server disk").subtitle("…").build();
    let bar = gtk::LevelBar::builder().valign(gtk::Align::Center).width_request(90).build();
    disk.add_suffix(&bar);
    let library = adw::ActionRow::builder().title("Library").subtitle("…").build();
    storage.add(&disk);
    storage.add(&library);
    page.add(&storage);
    let users = adw::PreferencesGroup::builder().title("Users").build();
    page.add(&users);
    let jobs = adw::PreferencesGroup::builder().title("Background jobs").build();
    page.add(&jobs);
    {
        let c = client.clone();
        run(win, async move { Ok((c.storage().await?, c.server_stats().await?, c.users().await.unwrap_or_default())) }, move |(s, st, us)| {
            disk.set_subtitle(&format!("{} free of {}", s.disk_available, s.disk_size));
            bar.set_value(s.disk_usage_percentage / 100.0);
            library.set_subtitle(&format!("{} photos · {} videos · {}", st.photos, st.videos, util::bytes(st.usage)));
            for u in us {
                users.add(&adw::ActionRow::builder().title(glib::markup_escape_text(&u.name)).subtitle(glib::markup_escape_text(&u.email)).build());
            }
        });
    }
    let (w, c) = (win.clone(), client.clone());
    let qc = client.clone();
    run(win, async move { qc.queues().await }, move |qs| {
        for q in qs {
            let s = &q.statistics;
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&q.name.replace(['_', '-'], " ")))
                .subtitle(format!("{} active · {} waiting · {} failed{}", s.active, s.waiting, s.failed, if q.is_paused { " · Paused" } else { "" }))
                .build();
            let menu = gio::Menu::new();
            for (label, cmd) in [("Start missing", "start"), ("Run on everything", "start-all"), ("Pause", "pause"), ("Resume", "resume"), ("Clear failed", "clear-failed")] {
                menu.append(Some(label), Some(&format!("jobs.run::{}|{}", q.name, cmd)));
            }
            row.add_suffix(&gtk::MenuButton::builder().icon_name("view-more-symbolic").menu_model(&menu).valign(gtk::Align::Center).css_classes(["flat"]).build());
            jobs.add(&row);
        }
        let _ = (w, c);
    });
    let p = util::toolbar_page("Server administration", &adw::HeaderBar::new(), &page);
    let group = gio::SimpleActionGroup::new();
    let a = gio::SimpleAction::new("run", Some(glib::VariantTy::STRING));
    {
        let w = win.clone();
        a.connect_activate(move |_, v| {
            let s = v.and_then(|v| v.str().map(str::to_owned)).unwrap_or_default();
            let Some((name, cmd)) = s.split_once('|') else { return };
            let (c, name, cmd, w2) = (client.clone(), name.to_string(), cmd.to_string(), w.clone());
            run(&w, async move {
                match cmd.as_str() {
                    "start-all" => c.queue_command(&name, "start", true).await,
                    other => c.queue_command(&name, other, false).await,
                }
            }, move |_| w2.toast("Done"));
        });
    }
    group.add_action(&a);
    p.insert_action_group("jobs", Some(&group));
    win.push(&p);
}

thread_local! {
    static SEEN: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// Hourly: failed jobs, the disk past the warning level and new Immich releases.
pub fn start_alerts(win: &Window) {
    let w = win.clone();
    let check = move || {
        let p = crate::data::prefs::load();
        let Some(client) = w.client() else { return };
        if !p.admin_alerts {
            return;
        }
        let app = w.app().clone();
        rt::spawn_local(async move {
            let c = client.clone();
            let Ok(me) = rt::run(async move { c.me().await }).await else { return };
            if !me.is_admin {
                return;
            }
            let c = client.clone();
            let res = rt::run(async move { (c.queues().await.ok(), c.storage().await.ok(), c.version_check().await.ok(), c.version().await.ok()) }).await;
            let mut alerts = vec![];
            if let Some(qs) = res.0 {
                let failed: i64 = qs.iter().map(|q| q.statistics.failed).sum();
                if failed > 0 {
                    alerts.push(("jobs".to_string(), format!("{failed} background jobs failed"), "Open Server administration to see them".to_string()));
                }
            }
            if let Some(s) = res.1 {
                if s.disk_usage_percentage >= p.admin_disk_percent as f64 {
                    alerts.push((format!("disk{}", p.admin_disk_percent), format!("The server's disk is {:.0}% full", s.disk_usage_percentage), format!("{} free of {}", s.disk_available, s.disk_size)));
                }
            }
            if let (Some(vc), Some(v)) = (res.2, res.3) {
                if let Some(rel) = vc.release_version {
                    let cur = format!("v{}.{}.{}", v.major, v.minor, v.patch);
                    if rel.trim_start_matches('v') != cur.trim_start_matches('v') {
                        alerts.push((format!("release{rel}"), format!("Immich {rel} is out"), format!("This server runs {cur}")));
                    }
                }
            }
            for (key, title, body) in alerts {
                if SEEN.with(|s| s.borrow_mut().insert(key.clone())) {
                    let n = gio::Notification::new(&title);
                    n.set_body(Some(&body));
                    n.set_icon(&gio::ThemedIcon::new("com.vknxworks.ImmichCtrl"));
                    app.send_notification(Some(&format!("admin-{key}")), &n);
                }
            }
        });
    };
    check();
    glib::timeout_add_seconds_local(3600, move || {
        check();
        glib::ControlFlow::Continue
    });
}
