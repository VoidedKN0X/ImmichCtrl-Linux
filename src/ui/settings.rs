// SPDX-License-Identifier: GPL-3.0-only
//! Settings (SettingsScreens.kt), section by section as on Android.

use adw::prelude::*;

use crate::data::prefs::{self, Prefs};
use crate::ui::{lock, util, window::Window};

fn switch(group: &adw::PreferencesGroup, title: &str, subtitle: &str, get: fn(&Prefs) -> bool, set: fn(&mut Prefs, bool)) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).active(get(&prefs::load())).build();
    row.connect_active_notify(move |r| {
        let mut p = prefs::load();
        set(&mut p, r.is_active());
        prefs::save(&p);
    });
    group.add(&row);
    row
}

/// "Unlock with fingerprint": turned on with the PIN, then the fingerprint; turned off without a
/// question.
fn fingerprint_row(win: &Window, subtitle: &str) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(crate::i18n::t("Unlock with fingerprint")).subtitle(subtitle).active(prefs::load().app_lock_fingerprint).build();
    let w = win.clone();
    row.connect_active_notify(move |r| {
        if r.is_active() == prefs::load().app_lock_fingerprint {
            return;
        }
        if !r.is_active() {
            let mut p = prefs::load();
            p.app_lock_fingerprint = false;
            prefs::save(&p);
            return;
        }
        let (w2, r, page) = (w.clone(), r.clone(), w.nav().visible_page());
        lock::ask_current(&w, crate::i18n::t("Unlock with fingerprint"), crate::i18n::t("Enter your current PIN"), move |proof| match proof {
            // (Run in the same turn as the proof was looked at.)
            Some(proof) => confirm_finger(&w2, &r, proof, crate::data::lock::locks(), page),
            None => r.set_active(false),
        });
    });
    // (Shown again with a new lock: that one starts without.)
    row.connect_map(|r| r.set_active(prefs::load().app_lock_fingerprint));
    row
}

/// `at`: how often the app had been locked when its PIN was asked. `page`: the one it was asked on; the question ends with it.
fn confirm_finger(w: &Window, r: &adw::SwitchRow, proof: crate::data::lock::Proof, at: u32, page: Option<adw::NavigationPage>) {
    use crate::data::{fprint, lock};
    let d = adw::AlertDialog::new(Some(crate::i18n::t("Turn on fingerprint unlock")), Some(crate::i18n::t("Confirm your fingerprint")));
    d.connect_map(|d| crate::ui::sheet::whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", crate::i18n::t("Cancel"))]);
    let asked = std::rc::Rc::new(std::cell::Cell::new(true));
    let (a, r2) = (asked.clone(), r.clone());
    // Left, or out of sight because ImmichCtrl was locked (whose own page may need the reader).
    d.connect_unmap(move |_| {
        if a.replace(false) {
            r2.set_active(false);
        }
    });
    d.present(Some(w.widget()));
    let (d, r, w) = (d.downgrade(), r.clone(), w.clone());
    crate::rt::spawn_local(async move {
        let front = w.widget().clone();
        let matched = fprint::ask(None, || asked.get() && lock::locks() == at && front.is_active() && w.nav().visible_page() == page).await == fprint::Answer::Match;
        let fingers = if matched { fprint::fingers().await } else { None };
        let still = asked.replace(false);
        if let Some(d) = d.upgrade() {
            d.force_close();
        }
        if !still {
            return;
        }
        if !matched || lock::allow_fingerprint(proof, fingers) != lock::Change::Done {
            r.set_active(false);
            w.toast(crate::i18n::t("Couldn't set up fingerprint unlock"));
        }
    });
}

/// The list of a choice row: long values over more lines instead of cut off.
fn wrap_list(r: &adw::ComboRow) {
    let text = |item: &gtk::ListItem| item.item().and_downcast::<gtk::StringObject>().map(|s| s.string()).unwrap_or_default();
    let list = gtk::SignalListItemFactory::new();
    list.connect_setup(|_, i| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.append(&gtk::Label::builder().wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).hexpand(true).max_width_chars(22).build());
        b.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        if let Some(i) = i.downcast_ref::<gtk::ListItem>() {
            i.set_child(Some(&b));
            i.connect_selected_notify(|i| {
                if let Some(c) = i.child().and_then(|b| b.last_child()) {
                    c.set_opacity(if i.is_selected() { 1.0 } else { 0.0 });
                }
            });
        }
    });
    list.connect_bind(move |_, i| {
        let Some(i) = i.downcast_ref::<gtk::ListItem>() else { return };
        let Some(b) = i.child() else { return };
        if let Some(l) = b.first_child().and_downcast::<gtk::Label>() {
            l.set_label(&text(i));
        }
        if let Some(c) = b.last_child() {
            c.set_opacity(if i.is_selected() { 1.0 } else { 0.0 });
        }
    });
    r.set_list_factory(Some(&list));
}

fn combo(group: &adw::PreferencesGroup, title: &str, choices: &[(&'static str, &'static str)], get: fn(&Prefs) -> String, set: fn(&mut Prefs, &str)) -> adw::ComboRow {
    let names: Vec<&str> = choices.iter().map(|c| c.1).collect();
    let row = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&names)).build();
    wrap_list(&row);
    let cur = get(&prefs::load());
    row.set_selected(choices.iter().position(|c| c.0 == cur).unwrap_or(0) as u32);
    let keys: Vec<&'static str> = choices.iter().map(|c| c.0).collect();
    row.connect_selected_notify(move |r| {
        let mut p = prefs::load();
        set(&mut p, keys[r.selected() as usize]);
        prefs::save(&p);
    });
    group.add(&row);
    row
}

fn spin(group: &adw::PreferencesGroup, title: &str, subtitle: &str, min: f64, max: f64, step: f64, get: fn(&Prefs) -> u32, set: fn(&mut Prefs, u32)) {
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.connect_input(|r| util::typed(&r.text(), &r.adjustment()));
    row.set_value(get(&prefs::load()) as f64);
    row.connect_value_notify(move |r| {
        let mut p = prefs::load();
        set(&mut p, r.value() as u32);
        prefs::save(&p);
    });
    group.add(&row);
}

pub fn page(win: &Window) -> adw::NavigationPage {
    util::toolbar_page(crate::i18n::t("Settings"), &crate::ui::util::back_bar(), &content(win))
}

fn content(win: &Window) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let admin = win.account().is_some();

    // Notifications (admin alerts).
    if admin {
        let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Notifications")).description(crate::i18n::t("Server alerts are checked about once an hour. Only shown on admin accounts.")).build();
        switch(&g, crate::i18n::t("Notify me about the server"), crate::i18n::t("Failed jobs, low disk space and new Immich releases"), |p| p.admin_alerts, |p, v| p.admin_alerts = v);
        spin(&g, crate::i18n::t("Warn when the disk is"), crate::i18n::t("% full"), 50.0, 99.0, 1.0, |p| p.admin_disk_percent, |p, v| p.admin_disk_percent = v);
        page.add(&g);
    }

    // Appearance.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Appearance")).build();
    let themes = [("system", crate::i18n::t("System")), ("light", crate::i18n::t("Light")), ("dark", crate::i18n::t("Dark")), ("black", crate::i18n::t("Black"))];
    let theme = combo(&g, crate::i18n::t("Theme"), &themes, |p| p.theme.clone(), |p, v| p.theme = v.to_string());
    theme.connect_selected_notify(|r| crate::theme::apply(crate::theme::CHOICES[r.selected() as usize].0));
    switch(&g, crate::i18n::t("Colour from wallpaper"), crate::i18n::t("Use your wallpaper's colour as the accent instead of this app's own"), |p| p.wallpaper_colour, |p, v| p.wallpaper_colour = v).connect_active_notify(|_| { let p = prefs::load(); crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency); });
    switch(&g, crate::i18n::t("Reduce transparency"), crate::i18n::t("Solid panels instead of glass, nothing blurred"), |p| p.reduce_transparency, |p, v| p.reduce_transparency = v).connect_active_notify(|_| { let p = prefs::load(); crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency); });
    page.add(&g);

    // Privacy and security.
    let g = adw::PreferencesGroup::builder()
        .title(crate::i18n::t("Privacy and security"))
        .description(crate::i18n::t("ImmichCtrl has no analytics or tracking. It only talks to your own Immich server, and to OpenStreetMap when maps are on."))
        .build();
    let lock_row = adw::SwitchRow::builder().title(crate::i18n::t("App lock")).subtitle(crate::i18n::t("Ask for an app PIN (and optionally your fingerprint) when opening ImmichCtrl")).active(crate::data::lock::enabled()).build();
    {
        let w = win.clone();
        lock_row.connect_active_notify(move |r| {
            let on = r.is_active();
            if on == crate::data::lock::enabled() {
                return;
            }
            if on {
                let r2 = r.clone();
                lock::choose_pin(&w, None, move |ok| {
                    if !ok {
                        r2.set_active(false);
                    } else {
                        crate::data::lock::unlocked();
                    }
                });
            } else {
                let (w2, r) = (w.clone(), r.clone());
                r.set_sensitive(false);
                lock::ask_current(&w, crate::i18n::t("Turn off app lock"), crate::i18n::t("Enter your app PIN to turn the lock off."), move |proof| {
                    let Some(proof) = proof else {
                        r.set_active(true);
                        return r.set_sensitive(true);
                    };
                    // (Off the main thread: it waits for the keyring.)
                    crate::rt::spawn_local(async move {
                        use crate::data::lock::Change;
                        let off = gtk::gio::spawn_blocking(move || crate::data::lock::turn_off(proof)).await.unwrap_or(Change::Failed);
                        if off != Change::Done {
                            w2.toast(if off == Change::NotAllowed { crate::i18n::t("ImmichCtrl was locked meanwhile, so nothing was changed. Try again.") } else { crate::i18n::t("This phone's keyring didn't answer, so the lock is still on. Try again.") });
                            r.set_active(true);
                        }
                        r.set_sensitive(true);
                    });
                });
            }
        });
    }
    // Shown again after a lock: the switch as it is.
    lock_row.connect_map(|r| {
        if r.is_sensitive() {
            r.set_active(crate::data::lock::enabled());
        }
    });
    g.add(&lock_row);
    let change = adw::ActionRow::builder().title(crate::i18n::t("Change app PIN")).activatable(true).build();
    {
        let w = win.clone();
        change.connect_activated(move |_| {
            let w2 = w.clone();
            lock::ask_current(&w, crate::i18n::t("Change app PIN"), crate::i18n::t("Enter your current PIN"), move |proof| {
                if proof.is_some() {
                    lock::choose_pin(&w2, proof, |_| {});
                }
            });
        });
    }
    lock_row.bind_property("active", &change, "visible").sync_create().build();
    g.add(&change);
    let fingerprint = fingerprint_row(win, crate::i18n::t("Through the phone's fingerprint reader (fprintd). The PIN still works."));
    lock_row.bind_property("active", &fingerprint, "visible").sync_create().build();
    g.add(&fingerprint);
    combo(&g, crate::i18n::t("Lock again"), &[("0", crate::i18n::t("As soon as you leave the app")), ("60", crate::i18n::t("After 1 minute away")), ("300", crate::i18n::t("After 5 minutes away")), ("900", crate::i18n::t("After 15 minutes away")), ("3600", crate::i18n::t("After 1 hour away")), ("4294967295", crate::i18n::t("Only when the app restarts"))], |p| p.app_lock_timeout.to_string(), |p, v| p.app_lock_timeout = v.parse().unwrap_or(0));
    switch(&g, crate::i18n::t("Fingerprint for the locked folder"), crate::i18n::t("Remembers your locked-folder PIN on this phone, released by the fingerprint"), |p| p.locked_folder_fingerprint, |p, v| p.locked_folder_fingerprint = v);
    switch(&g, crate::i18n::t("Read-only mode"), crate::i18n::t("Only the timeline, nothing can be changed. Good for handing the phone to a child."), |p| p.read_only, |p, v| p.read_only = v).connect_active_notify({
        let w = win.clone();
        move |r| {
            // On at once: the other tabs and the pages that change something go.
            if r.is_active() && !prefs::load().read_only {
                // Not saved (saved.rs says so): the switch goes back.
                r.set_active(false);
            } else if r.is_active() {
                let w = w.clone();
                gtk::glib::idle_add_local_once(move || w.home_again());
            }
        }
    });
    let maps = switch(&g, crate::i18n::t("Show maps"), crate::i18n::t("Map tiles come from OpenStreetMap, which sees your IP address and the area shown"), |p| p.show_maps, |p, v| p.show_maps = v);
    let mini = switch(&g, crate::i18n::t("Map in photo details"), crate::i18n::t("A small map of where a photo was taken, loaded as soon as you open its details. The map provider then sees your IP address and that place"), |p| p.mini_map, |p, v| p.mini_map = v);
    // Only with maps on, as on Android.
    maps.bind_property("active", &mini, "visible").sync_create().build();
    page.add(&g);

    // Photos.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Photos")).description(crate::i18n::t("Pinch the grid to change how many photos fit in a row.")).build();
    spin(&g, crate::i18n::t("Photos per row"), "", 2.0, 7.0, 1.0, |p| p.columns, |p, v| p.columns = v);
    combo(&g, crate::i18n::t("Group by"), &[("day", crate::i18n::t("Day")), ("month", crate::i18n::t("Month"))], |p| p.group_by.clone(), |p, v| p.group_by = v.to_string());
    switch(&g, crate::i18n::t("Memories"), crate::i18n::t("\"On this day\" at the top of Photos"), |p| p.show_memories, |p, v| p.show_memories = v);
    switch(&g, crate::i18n::t("Partners' photos in Photos"), crate::i18n::t("For partners you've chosen to show there"), |p| p.with_partners, |p, v| p.with_partners = v);
    switch(&g, crate::i18n::t("Ask before moving to the trash"), "", |p| p.confirm_delete, |p, v| p.confirm_delete = v);
    page.add(&g);

    // Viewer.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Viewer")).build();
    switch(&g, crate::i18n::t("Load originals when zooming"), crate::i18n::t("Sharper zoomed-in photos, uses more data"), |p| p.load_original, |p, v| p.load_original = v);
    switch(&g, crate::i18n::t("Play videos automatically"), "", |p| p.auto_play_videos, |p, v| p.auto_play_videos = v);
    switch(&g, crate::i18n::t("Loop videos"), "", |p| p.loop_videos, |p, v| p.loop_videos = v);
    let whole = crate::i18n::t("Whole video");
    combo(&g, crate::i18n::t("Video quality"), &[("0", whole), ("2160", "2160p"), ("1440", "1440p"), ("1080", "1080p"), ("720", "720p"), ("480", "480p")], |p| p.video_size.to_string(), |p, v| p.video_size = v.parse().unwrap_or(0))
        .set_visible(crate::ui::actions::server().streams);
    page.add(&g);

    // On this phone.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("On this phone")).build();
    switch(&g, crate::i18n::t("Show this phone's photos"), crate::i18n::t("Photos on the phone that aren't backed up yet, in Photos"), |p| p.show_local, |p, v| p.show_local = v);
    switch(&g, crate::i18n::t("Backup indicator"), crate::i18n::t("Mark what is only on the phone and what is on the server"), |p| p.storage_indicator, |p, v| p.storage_indicator = v);
    page.add(&g);

    // Sharing.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Sharing")).build();
    combo(&g, crate::i18n::t("Size"), &[("ask", crate::i18n::t("Ask every time")), ("full", crate::i18n::t("Full size")), ("smaller", crate::i18n::t("Smaller file"))], |p| p.share_size.clone(), |p, v| p.share_size = v.to_string());
    switch(&g, crate::i18n::t("Remove location when sharing"), crate::i18n::t("Takes the GPS position out of photos you send to other apps"), |p| p.share_strip_location, |p, v| p.share_strip_location = v);
    switch(&g, crate::i18n::t("Show in “Open with”"), crate::i18n::t("Other apps offer ImmichCtrl for photos and videos, to view and upload them"), |p| p.open_with, |p, v| p.open_with = v).connect_active_notify(|r| crate::data::openwith::apply(r.is_active()));
    page.add(&g);

    // Slideshow.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Slideshow")).build();
    spin(&g, crate::i18n::t("Seconds per photo"), "", 2.0, 60.0, 1.0, |p| p.slide_seconds, |p, v| p.slide_seconds = v);
    switch(&g, crate::i18n::t("Shuffle"), "", |p| p.slide_shuffle, |p, v| p.slide_shuffle = v);
    switch(&g, crate::i18n::t("Loop"), "", |p| p.slide_loop, |p, v| p.slide_loop = v);
    page.add(&g);

    // Storage.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Storage")).build();
    spin(&g, crate::i18n::t("Image cache (MB)"), crate::i18n::t("Thumbnails and previews kept on the phone"), 128.0, 8192.0, 128.0, |p| p.cache_mb, |p, v| p.cache_mb = v);
    let clear = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Clear the cache")));
    {
        let w = win.clone();
        clear.connect_activated(move |_| {
            crate::data::kept::clear();
            w.toast(crate::i18n::t("Cache cleared"));
        });
    }
    g.add(&clear);
    page.add(&g);

    // Back up and restore settings.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Back up and restore settings")).description(crate::i18n::t("Preferences only: never sign-in details, the app lock, read-only mode or whether automatic backup is on.")).build();
    let export = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Save settings to a file")));
    let import = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Restore settings from a file")));
    {
        let w = win.clone();
        export.connect_activated(move |_| crate::ui::account::export_settings(&w));
    }
    {
        let w = win.clone();
        import.connect_activated(move |row| {
            let (w2, row) = (w.clone(), row.downgrade());
            // The page behind still shows the choices from before.
            crate::ui::account::import_settings(&w, move || {
                if let Some(row) = row.upgrade() {
                    util::refill(&row, &content(&w2));
                }
            });
        });
    }
    g.add(&export);
    g.add(&import);
    page.add(&g);
    page
}
