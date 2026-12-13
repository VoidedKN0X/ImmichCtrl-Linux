// SPDX-License-Identifier: GPL-3.0-only
//! The You page (YouScreen.kt): account, server, backup and sign out.

use adw::prelude::*;

use crate::data::account;
use crate::rt;
use crate::ui::{backup_page, util, window::Window};

pub fn page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let Some(acc) = win.account() else { return util::toolbar_page("You", &adw::HeaderBar::new(), &page) };
    let head = adw::PreferencesGroup::new();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    b.append(&adw::Avatar::new(96, Some(&acc.name), true));
    b.append(&gtk::Label::builder().label(&acc.name).css_classes(["title-2"]).build());
    b.append(&gtk::Label::builder().label(&acc.email).css_classes(["dim-label"]).build());
    head.add(&b);
    page.add(&head);

    let server = adw::PreferencesGroup::builder().title("Server").build();
    let addr = adw::ActionRow::builder().title("Address").subtitle(gtk::glib::markup_escape_text(&acc.server)).build();
    let version = adw::ActionRow::builder().title("Immich version").subtitle("…").build();
    let storage = adw::ActionRow::builder().title("Storage").subtitle("…").build();
    server.add(&addr);
    server.add(&version);
    server.add(&storage);
    page.add(&server);
    if let Some(c) = win.client() {
        rt::spawn_local(async move {
            let c2 = c.clone();
            if let Ok(v) = rt::run(async move { c2.version().await }).await {
                version.set_subtitle(&format!("{}.{}.{}", v.major, v.minor, v.patch));
            }
            let c3 = c.clone();
            if let Ok(me) = rt::run(async move { c3.me().await }).await {
                if let (Some(q), Some(u)) = (me.quota_size_in_bytes, me.quota_usage_in_bytes) {
                    storage.set_subtitle(&format!("{} of {} used", util::bytes(u), util::bytes(q)));
                    return;
                }
            }
            if let Ok(s) = rt::run(async move { c.storage().await }).await {
                storage.set_subtitle(&format!("{} of {} used on the server ({:.0}%)", s.disk_use, s.disk_size, s.disk_usage_percentage));
            }
        });
    }

    let appearance = adw::PreferencesGroup::builder().title("Appearance").build();
    let theme_row = adw::ComboRow::builder().title("Theme").model(&gtk::StringList::new(&crate::theme::CHOICES.map(|c| c.1))).build();
    let current = crate::data::prefs::load().theme;
    theme_row.set_selected(crate::theme::CHOICES.iter().position(|c| c.0 == current).unwrap_or(0) as u32);
    theme_row.connect_selected_notify(|r| {
        let choice = crate::theme::CHOICES[r.selected() as usize].0;
        let mut p = crate::data::prefs::load();
        p.theme = choice.to_string();
        crate::data::prefs::save(&p);
        crate::theme::apply(choice);
    });
    appearance.add(&theme_row);
    page.add(&appearance);

    let backup = adw::PreferencesGroup::builder().title("Backup").build();
    let row = adw::ActionRow::builder().title("Backup").subtitle("Automatic backup, folders and status").activatable(true).build();
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let w = win.clone();
    row.connect_activated(move |_| w.push(&backup_page::page(&w)));
    backup.add(&row);
    page.add(&backup);

    let out = adw::PreferencesGroup::new();
    let quit = adw::ButtonRow::builder().title("Quit ImmichCtrl").action_name("app.quit").build();
    let sign_out = adw::ButtonRow::builder().title("Sign out").css_classes(["destructive-action"]).build();
    out.add(&quit);
    out.add(&sign_out);
    page.add(&out);
    let w = win.clone();
    sign_out.connect_activated(move |r| {
        let d = adw::AlertDialog::new(Some("Sign out?"), Some("Your photos stay on the server. Automatic backup stops until you sign in again."));
        d.add_responses(&[("cancel", "Cancel"), ("out", "Sign out")]);
        d.set_response_appearance("out", adw::ResponseAppearance::Destructive);
        let w = w.clone();
        d.connect_response(None, move |_, r| {
            if r != "out" {
                return;
            }
            let w = w.clone();
            let c = w.client();
            rt::spawn_local(async move {
                let _ = rt::run(async move {
                    if let Some(c) = c {
                        let _ = c.logout().await;
                    }
                    account::clear().await
                })
                .await;
                w.signed_out();
            });
        });
        d.present(Some(r));
    });
    let about = adw::PreferencesGroup::builder().title("About").build();
    about.add(&adw::ActionRow::builder().title("ImmichCtrl for Linux").subtitle(concat!("Version ", env!("CARGO_PKG_VERSION"), " · GPL-3.0")).build());
    page.add(&about);
    util::toolbar_page("You", &adw::HeaderBar::new(), &page)
}
