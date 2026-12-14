// SPDX-License-Identifier: GPL-3.0-only
//! PIN screens (PinScreens.kt): choose an app PIN, and unlock with it or a fingerprint.

use adw::prelude::*;

use crate::data::lock;
use crate::rt;
use crate::ui::window::Window;

fn pin_entry() -> gtk::Entry {
    gtk::Entry::builder().visibility(false).input_purpose(gtk::InputPurpose::Pin).xalign(0.5).max_length(12).width_chars(10).halign(gtk::Align::Center).css_classes(["title-2"]).build()
}

/// Choose a new app PIN (asked twice). `done(true)` when set.
pub fn choose_pin(win: &Window, done: impl Fn(bool) + 'static) {
    let entry = pin_entry();
    let d = adw::AlertDialog::new(Some(crate::i18n::t("Choose an app PIN")), Some(&crate::i18n::f("At least {a0} digits, separate from your phone's PIN", &[("a0", &lock::MIN_PIN as &dyn std::fmt::Display)])));
    d.set_extra_child(Some(&entry));
    d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Next"))]);
    d.set_default_response(Some("ok"));
    let w = win.clone();
    let done = std::rc::Rc::new(done);
    d.connect_response(None, move |_, r| {
        let first = entry.text().to_string();
        if r != "ok" || first.len() < lock::MIN_PIN || !first.chars().all(|c| c.is_ascii_digit()) {
            if r == "ok" {
                w.toast(&crate::i18n::f("Use at least {a0} digits", &[("a0", &lock::MIN_PIN as &dyn std::fmt::Display)]));
            }
            done(false);
            return;
        }
        let again = pin_entry();
        let d2 = adw::AlertDialog::new(Some(crate::i18n::t("Enter it again")), None);
        d2.set_extra_child(Some(&again));
        d2.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Set PIN"))]);
        d2.set_default_response(Some("ok"));
        let (w2, done) = (w.clone(), done.clone());
        d2.connect_response(None, move |_, r| {
            if r == "ok" && again.text() == first.as_str() && lock::set_pin(&first) {
                w2.toast(crate::i18n::t("App PIN set"));
                done(true);
            } else {
                if r == "ok" {
                    w2.toast(crate::i18n::t("The PINs didn't match. Start again."));
                }
                done(false);
            }
        });
        d2.present(Some(w.widget()));
    });
    d.present(Some(win.widget()));
}

/// The lock screen over the whole window, until the PIN or a fingerprint unlocks it.
pub fn lock_screen(win: &Window, then: impl Fn() + 'static) {
    let entry = pin_entry();
    let status = adw::StatusPage::builder().icon_name("system-lock-screen-symbolic").title(crate::i18n::t("ImmichCtrl is locked")).description(crate::i18n::t("Enter your app PIN")).build();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 12);
    col.set_halign(gtk::Align::Center);
    col.append(&entry);
    let finger = gtk::Button::builder().icon_name("auth-fingerprint-symbolic").label(crate::i18n::t("Use fingerprint")).css_classes(["pill"]).build();
    let fp = crate::data::prefs::load();
    finger.set_visible(fp.app_lock_fingerprint);
    col.append(&finger);
    status.set_child(Some(&col));
    let page = adw::NavigationPage::builder().title(crate::i18n::t("Locked")).tag("lock").child(&status).can_pop(false).build();
    win.nav().push(&page);
    let then = std::rc::Rc::new(then);
    let unlock = {
        let (w, then) = (win.clone(), then.clone());
        move || {
            lock::unlocked();
            w.nav().pop();
            then();
        }
    };
    {
        let unlock = unlock.clone();
        let w = win.clone();
        entry.connect_activate(move |e| {
            if lock::check_pin(&e.text()) {
                unlock();
            } else {
                e.set_text("");
                w.toast(crate::i18n::t("Wrong PIN"));
            }
        });
    }
    finger.connect_clicked(move |b| {
        b.set_sensitive(false);
        let (unlock, b) = (unlock.clone(), b.clone());
        rt::spawn_local(async move {
            let ok = lock::verify_fingerprint().await;
            b.set_sensitive(true);
            if ok {
                unlock();
            }
        });
    });
    entry.grab_focus();
}
