// SPDX-License-Identifier: GPL-3.0-only
//! PIN screens (PinScreens.kt): choose an app PIN, and unlock with it or a fingerprint.

use adw::prelude::*;

use crate::data::fprint::{self, Answer};
use crate::data::lock;
use crate::rt;
use crate::ui::window::Window;

fn pin_entry() -> gtk::Entry {
    gtk::Entry::builder().visibility(false).input_purpose(gtk::InputPurpose::Pin).xalign(0.5).max_length(12).width_chars(10).activates_default(true).halign(gtk::Align::Center).css_classes(["title-2"]).build()
}

/// Asks for the current PIN (with the lock page's limits). `then` gets the proof of it, or None when the
/// question was left; it runs once.
pub fn ask_current(win: &Window, title: &str, body: &str, then: impl FnOnce(Option<lock::Proof>) + 'static) {
    let entry = pin_entry();
    entry.update_property(&[gtk::accessible::Property::Label(crate::i18n::t("Enter your current PIN"))]);
    let hint = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).max_width_chars(30).visible(false).build();
    // Its own buttons: an AlertDialog closes the moment one of its responses is tapped, also after a wrong PIN.
    let go = gtk::Button::builder().label(crate::i18n::t("Next")).css_classes(["suggested-action"]).build();
    let cancel = gtk::Button::with_label(crate::i18n::t("Cancel"));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 10);
    for w in [entry.upcast_ref::<gtk::Widget>(), hint.upcast_ref(), go.upcast_ref(), cancel.upcast_ref()] {
        col.append(w);
    }
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.set_extra_child(Some(&col));
    d.set_focus(Some(&entry));
    let then = std::rc::Rc::new(std::cell::RefCell::new(Some(then)));
    {
        let d = d.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
    }
    {
        // (After the right PIN `then` is used up already.)
        let then = then.clone();
        d.connect_closed(move |_| {
            let f = then.borrow_mut().take();
            if let Some(f) = f {
                f(None);
            }
        });
    }
    // Wrong PINs: the wait of the lock page, counted down here too. True: there is one.
    let wait = {
        let (entry, go, hint) = (entry.downgrade(), go.downgrade(), hint.downgrade());
        move || {
            let (Some(entry), Some(go), Some(hint)) = (entry.upgrade(), go.upgrade(), hint.upgrade()) else { return false };
            let left = lock::lockout_remaining();
            entry.set_sensitive(left <= 0);
            go.set_sensitive(left <= 0);
            if left > 0 {
                hint.set_label(&crate::i18n::f("Too many tries. Try again in {a0} s", &[("a0", &((left + 999) / 1000) as &dyn std::fmt::Display)]));
                hint.set_visible(true);
            } else {
                hint.set_visible(false);
                entry.grab_focus();
            }
            left > 0
        }
    };
    let count = move || {
        if wait() {
            let wait = wait.clone();
            gtk::glib::timeout_add_seconds_local(1, move || if wait() { gtk::glib::ControlFlow::Continue } else { gtk::glib::ControlFlow::Break });
        }
    };
    count();
    let check = {
        let (d, entry, go, hint) = (d.downgrade(), entry.downgrade(), go.downgrade(), hint.downgrade());
        std::rc::Rc::new(move || {
            let (Some(e), Some(g)) = (entry.upgrade(), go.upgrade()) else { return };
            let pin = e.text().to_string();
            if pin.is_empty() || !g.is_sensitive() {
                return;
            }
            e.set_text("");
            e.set_sensitive(false);
            g.set_sensitive(false);
            let (d, hint, then, count) = (d.clone(), hint.clone(), then.clone(), count.clone());
            // (Before the check starts: a lock in between has to count.)
            let at = lock::locks();
            // Checking is slow on purpose: off the main thread.
            rt::spawn_local(async move {
                let (r, proof) = gtk::gio::spawn_blocking(move || lock::prove(&pin, at)).await.unwrap_or((lock::PinResult::Wrong, None));
                if proof.is_some() {
                    // (Left meanwhile: `then` was told so, and nothing happens any more.)
                    let f = then.borrow_mut().take();
                    if let Some(d) = d.upgrade() {
                        d.force_close();
                    }
                    if let Some(f) = f {
                        f(proof);
                    }
                    return;
                }
                crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                if lock::lockout_remaining() > 0 {
                    return count();
                }
                e.set_sensitive(true);
                g.set_sensitive(true);
                if let Some(h) = hint.upgrade() {
                    h.set_label(match r {
                        lock::PinResult::NoKeyring => crate::i18n::t("This phone's keyring didn't answer, so the PIN couldn't be checked. Try again."),
                        lock::PinResult::KeyGone => crate::i18n::t("What this phone kept to check your PIN with is gone, so no PIN can be checked. Your PIN isn't wrong. \"Forgot PIN?\" starts over."),
                        _ => crate::i18n::t("Wrong PIN"),
                    });
                    h.set_visible(true);
                }
                e.grab_focus();
            });
        })
    };
    let c = check.clone();
    go.connect_clicked(move |_| c());
    entry.connect_activate(move |_| check());
    d.present(Some(win.widget()));
}

/// Choose a new app PIN (asked twice); with a lock on, `proof` is of its PIN. `done(true)` when set.
pub fn choose_pin(win: &Window, proof: Option<lock::Proof>, done: impl Fn(bool) + 'static) {
    let proof = std::rc::Rc::new(std::cell::RefCell::new(proof));
    let entry = pin_entry();
    let d = adw::AlertDialog::new(Some(crate::i18n::t("Choose an app PIN")), Some(&crate::i18n::f("At least {a0} digits, separate from your phone's PIN", &[("a0", &lock::MIN_PIN as &dyn std::fmt::Display)])));
    d.set_extra_child(Some(&entry));
    d.set_focus(Some(&entry));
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
        d2.set_focus(Some(&again));
        d2.connect_map(|d| crate::ui::sheet::whole_buttons(d.upcast_ref()));
        d2.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Set PIN"))]);
        d2.set_default_response(Some("ok"));
        let (w2, done, proof) = (w.clone(), done.clone(), proof.clone());
        d2.connect_response(None, move |_, r| {
            if r == "ok" && again.text() == first.as_str() {
                // Storing the PIN is slow on purpose: off the main thread.
                let (w3, done, pin, proof) = (w2.clone(), done.clone(), first.clone(), proof.take());
                rt::spawn_local(async move {
                    let ok = gtk::gio::spawn_blocking(move || lock::set_pin(&pin, proof)).await.unwrap_or(lock::Change::Failed);
                    w3.toast(match ok {
                        lock::Change::Done => crate::i18n::t("App PIN set"),
                        lock::Change::Unclear => crate::i18n::t("It isn't clear whether the new PIN was saved. Enter it again. Until that works, either PIN may open the app."),
                        lock::Change::Failed if crate::data::guard::full() => crate::i18n::t("This couldn't be saved. Is this phone's storage full?"),
                        lock::Change::Failed => crate::i18n::t("Couldn't save the PIN. Is the keyring unlocked?"),
                        lock::Change::NotAllowed => crate::i18n::t("ImmichCtrl was locked meanwhile, so nothing was changed. Try again."),
                    });
                    done(ok == lock::Change::Done);
                });
            } else {
                if r == "ok" {
                    w2.toast(crate::i18n::t("The PINs didn't match. Start again."));
                    crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                }
                done(false);
            }
        });
        d2.present(Some(w.widget()));
    });
    d.present(Some(win.widget()));
}

/// A question with one destructive answer.
fn ask(win: &Window, title: &str, body: &str, yes: &str, then: impl Fn() + 'static) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.connect_map(|d| crate::ui::sheet::whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", yes)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            then();
        }
    });
    crate::ui::cover::own(|| d.present(Some(win.widget())));
}

thread_local! {
    static HINT: gtk::glib::WeakRef<gtk::Label> = gtk::glib::WeakRef::new();
}

thread_local! {
    /// A PIN is being checked and the keyring takes its time: the message says so, whatever the fingerprint reader reports.
    static WAITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A message on the lock screen: the app's own messages are hidden under it.
pub fn say(text: &str) {
    if WAITS.with(|w| w.get()) {
        return;
    }
    if let Some(l) = HINT.with(|h| h.upgrade()) {
        l.set_label(text);
        l.set_visible(!text.is_empty());
    }
}

/// `text` is no longer so: it goes, unless the lock screen says something else by now.
pub fn unsay(text: &str) {
    if let Some(l) = HINT.with(|h| h.upgrade()).filter(|l| l.label() == text) {
        l.set_visible(false);
    }
}

/// After a try: on its side the page is longer than the window, and what it says could be out of sight. The field and the
/// message under it show again; during a wait it is the line above the field that says so. (Once after a try, never from the
/// countdown: the page would move every second.)
fn in_sight() {
    let Some(hint) = HINT.with(|h| h.upgrade()) else { return };
    let frames = std::cell::Cell::new(0);
    // (Once the message has its place.)
    hint.parent().unwrap_or_else(|| hint.clone().upcast()).add_tick_callback(move |col, _| {
        if frames.replace(frames.get() + 1) < 2 {
            return gtk::glib::ControlFlow::Continue;
        }
        let view = col.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>();
        let (Some(view), Some(entry)) = (view, col.first_child()) else { return gtk::glib::ControlFlow::Break };
        let (Some(a), Some(field)) = (view.vadjustment(), entry.compute_bounds(&view)) else { return gtk::glib::ControlFlow::Break };
        let (top, bottom) = (field.y() as f64 - 12.0, (field.y() + field.height()) as f64 + 12.0);
        let said = hint.compute_bounds(&view).filter(|_| hint.is_visible()).map_or(bottom, |b| (b.y() + b.height()) as f64 + 12.0);
        let page = a.page_size();
        if lock::lockout_remaining() > 0 {
            // The field at the lower edge, what is above it over it.
            a.set_value(a.value() + bottom - page);
        } else if top < 0.0 || said > page {
            a.set_value(a.value() + (said - page).min(top));
        }
        gtk::glib::ControlFlow::Break
    });
}

/// "Forgot PIN?" erases only for the phone's owner: asks for the phone's own password (its polkit prompt). False: nothing
/// may be erased. It was refused or closed, the phone can't ask, or the app was unlocked meanwhile.
async fn owner_agrees(win: &Window) -> bool {
    say(crate::i18n::t("Confirm with your phone's password"));
    let at = lock::locks();
    let yes = crate::data::guard::phone_password().await;
    // (A finger or the PIN may have opened it while the prompt was there; locked again, it asks anew.)
    if !crate::ui::cover::shown(win.widget()) || lock::locks() != at {
        return false;
    }
    if !yes {
        say(crate::i18n::t("Couldn't confirm it's you. Nothing was deleted."));
        in_sight();
    }
    yes
}

/// The lock can only go when the keyring is open, and its password question can take two minutes: asked before anything is
/// deleted. False: it stayed shut, or the app was unlocked meanwhile; nothing may be erased.
async fn keyring_opens(win: &Window) -> bool {
    say(crate::i18n::t("Waiting for the keyring"));
    WAITS.with(|w| w.set(true));
    let at = lock::locks();
    let open = gtk::gio::spawn_blocking(lock::keyring_opens).await.unwrap_or(false);
    WAITS.with(|w| w.set(false));
    if !crate::ui::cover::shown(win.widget()) || lock::locks() != at {
        return false;
    }
    if !open {
        say(crate::i18n::t("This phone's keyring didn't answer, so the lock is still on. Try again."));
        in_sight();
    }
    open
}

/// "Forgot PIN?": asked twice, then the phone's own password (its polkit prompt), and everything goes.
fn forgot_pin(win: &Window) {
    let w = win.clone();
    ask(win, crate::i18n::t("Forgot your PIN?"), crate::i18n::t("The PIN can't be recovered. The app lock can only go together with everything it protects. On this phone, ImmichCtrl erases:\n\n• every account on this phone\n• its offline albums and cached photos\n• the backup history\n• ImmichCtrl's other settings\n\nYour photos on the Immich server and on this phone stay. ImmichCtrl signs out on the server too when it can be reached; otherwise this phone stays in Immich's list of authorized devices until you remove it there. ImmichCtrl then starts again, as if it was just installed. You'll confirm with your phone's password first."), crate::i18n::t("Continue"), move || {
        let w = w.clone();
        ask(&w.clone(), crate::i18n::t("Erase it for good?"), crate::i18n::t("This can't be undone. ImmichCtrl starts again, as if it was just installed."), crate::i18n::t("Erase everything"), move || {
            let w = w.clone();
            rt::spawn_local(async move {
                if !owner_agrees(&w).await || !keyring_opens(&w).await {
                    return;
                }
                if crate::data::reset::note() {
                    // (A server that doesn't answer takes a few seconds.)
                    say(crate::i18n::t("Erasing…"));
                    rt::run(crate::data::account::sign_out_everywhere()).await;
                }
                // Everything is deleted at the next start, which is now.
                crate::data::reset::start();
                say(crate::i18n::t("Something went wrong"));
            });
        });
    });
}

/// Whether there is a lock couldn't be read: nothing of the app shows until the keyring has said it.
fn waiting(win: &Window) {
    let page = adw::StatusPage::builder()
        .icon_name("system-lock-screen-symbolic")
        .title(crate::i18n::t("Waiting for the keyring"))
        .description(crate::i18n::t("It isn't clear whether the app lock is on, because its file couldn't be read. This phone's keyring knows, and ImmichCtrl goes on by itself as soon as it answers."))
        .build();
    let b = gtk::Button::builder().label(crate::i18n::t("Try again")).halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
    page.set_child(Some(&b));
    let nr = LAST.with(|l| l.replace(l.get() + 1)) + 1;
    WAITING.with(|x| x.set(nr));
    let w = win.clone();
    b.connect_clicked(move |b| {
        b.set_sensitive(false);
        let (w, b) = (w.clone(), b.clone());
        rt::spawn_local(async move {
            crate::data::guard::ask_again();
            ask_keyring(&w, nr).await;
            b.set_sensitive(true);
        });
    });
    crate::ui::cover::show(win.widget(), &page);
    let w = win.clone();
    rt::spawn_local(async move {
        let mut pause = 3;
        while WAITING.with(|x| x.get()) == nr {
            gtk::glib::timeout_future_seconds(pause).await;
            pause = (pause * 2).min(60);
            ask_keyring(&w, nr).await;
        }
    });
}

/// Asks the keyring about the lock, while page [nr] still waits.
async fn ask_keyring(win: &Window, nr: u32) {
    if WAITING.with(|x| x.get()) == nr {
        let _ = gtk::gio::spawn_blocking(lock::reconcile).await;
        win.lock_answered();
    }
}

thread_local! {
    /// The page that waits for the keyring shows; the number tells one from the next.
    static WAITING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static LAST: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The page of [waiting] goes when the keyring has answered: to the PIN, or to the app.
pub fn answered(win: &Window) {
    if !lock::asking() && WAITING.with(|x| x.replace(0)) != 0 {
        crate::ui::cover::hide(win.widget());
    }
}

/// After an unlock with the PIN: a release before this one didn't note which fingers may open the app.
async fn note_fingers() {
    if crate::data::prefs::load().app_lock_fingerprint && lock::known_fingers().is_empty() {
        if let Some(f) = fprint::fingers().await {
            lock::note_fingers(&f);
        }
    }
}

/// The lock screen over the whole window, until the PIN or a fingerprint unlocks it.
pub fn lock_screen(win: &Window, then: impl Fn() + 'static) {
    if lock::asking() {
        return waiting(win);
    }
    lock::locked();
    let entry = pin_entry();
    let status = adw::StatusPage::builder().icon_name("system-lock-screen-symbolic").title(crate::i18n::t("ImmichCtrl is locked")).description(crate::i18n::t("Enter your app PIN")).build();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 12);
    col.set_halign(gtk::Align::Center);
    col.append(&entry);
    let finger = gtk::Button::builder().icon_name("auth-fingerprint-symbolic").label(crate::i18n::t("Use fingerprint")).css_classes(["pill"]).build();
    let use_fp = lock::enabled() && !lock::known_fingers().is_empty();
    crate::ui::fit::button(&finger);
    finger.set_visible(use_fp);
    finger.set_halign(gtk::Align::Center);
    col.append(&finger);
    // What the sensor is waiting for, or why it didn't unlock.
    let hint = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).max_width_chars(30).visible(false).build();
    col.append(&hint);
    status.set_child(Some(&col));
    HINT.with(|h| h.set(Some(&hint)));
    let page = status.clone();
    crate::ui::cover::show(win.widget(), &status);
    let then = std::rc::Rc::new(then);
    let unlock = {
        let (w, then) = (win.clone(), then.clone());
        move || {
            lock::unlocked();
            crate::ui::cover::hide(w.widget());
            w.open_now();
            if lock::take_unsaved() {
                w.toast(crate::i18n::t("Unlocked, but this couldn't be saved. Is this phone's storage full?"));
            }
            crate::saved::later();
            then();
        }
    };
    // Wrong PINs: after five a wait, shown here and counted down; the field is off meanwhile.
    let show_wait: std::rc::Rc<dyn Fn()> = {
        let (status, entry) = (status.clone(), entry.clone());
        std::rc::Rc::new(move || {
            let left = lock::lockout_remaining();
            entry.set_sensitive(left <= 0);
            if left > 0 {
                status.set_description(Some(&crate::i18n::f("Too many tries. Try again in {a0} s", &[("a0", &((left + 999) / 1000) as &dyn std::fmt::Display)])));
            } else {
                status.set_description(Some(crate::i18n::t("Enter your app PIN")));
            }
        })
    };
    show_wait();
    // Counted down once a second, only while a wait runs and the page is on screen: a locked app that
    // is left alone doesn't wake the phone.
    let watch: std::rc::Rc<dyn Fn()> = {
        let (sw, page, running) = (show_wait.clone(), page.downgrade(), std::rc::Rc::new(std::cell::Cell::new(false)));
        std::rc::Rc::new(move || {
            sw();
            if lock::lockout_remaining() <= 0 || running.replace(true) {
                return;
            }
            let (sw, page, running) = (sw.clone(), page.clone(), running.clone());
            gtk::glib::timeout_add_seconds_local(1, move || {
                sw();
                if lock::lockout_remaining() > 0 && page.upgrade().is_some_and(|p| p.is_mapped()) {
                    return gtk::glib::ControlFlow::Continue;
                }
                running.set(false);
                gtk::glib::ControlFlow::Break
            });
        })
    };
    {
        let watch = watch.clone();
        page.connect_map(move |_| watch());
    }
    // (Pushed on a window that shows, it is there already.)
    if page.is_mapped() {
        watch();
    }
    {
        let unlock = unlock.clone();
        let (w, sw) = (win.clone(), watch.clone());
        entry.connect_activate(move |e| {
            let pin = e.text().to_string();
            if pin.is_empty() || !e.is_sensitive() {
                return;
            }
            e.set_text("");
            e.set_sensitive(false);
            let (unlock, w, sw, e) = (unlock.clone(), w.clone(), sw.clone(), e.clone());
            let at = lock::locks();
            // Checking is slow on purpose: off the main thread.
            rt::spawn_local(async move {
                let mut check = Box::pin(gtk::gio::spawn_blocking(move || lock::prove(&pin, at)));
                let r = match gtk::glib::future_with_timeout(std::time::Duration::from_secs(3), &mut check).await {
                    Ok(r) => r,
                    // The keyring takes its time: the page says what it waits for.
                    Err(_) => {
                        say(crate::i18n::t("Waiting for the keyring"));
                        WAITS.with(|w| w.set(true));
                        let r = check.await;
                        WAITS.with(|w| w.set(false));
                        r
                    }
                };
                let (r, proof) = r.unwrap_or((lock::PinResult::Wrong, None));
                match r {
                    lock::PinResult::Ok => {
                        unlock();
                        note_fingers().await;
                    }
                    lock::PinResult::OkShort => {
                        unlock();
                        // A PIN from an older release that is shorter than six digits: a new one.
                        let w2 = w.clone();
                        w.toast(&crate::i18n::f("Your app PIN is shorter than {a0} digits. Choose a new one.", &[("a0", &lock::MIN_PIN as &dyn std::fmt::Display)]));
                        // (It was entered a moment ago: not asked for again in this unlock.)
                        choose_pin(&w2, proof, |_| {});
                    }
                    _ => {
                        crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                        if r == lock::PinResult::NoKeyring {
                            say(crate::i18n::t("This phone's keyring didn't answer, so the PIN couldn't be checked. Try again."));
                        } else if r == lock::PinResult::KeyGone {
                            say(crate::i18n::t("What this phone kept to check your PIN with is gone, so no PIN can be checked. Your PIN isn't wrong. \"Forgot PIN?\" starts over."));
                        } else if r == lock::PinResult::Wrong && lock::lockout_remaining() <= 0 {
                            say(crate::i18n::t("Wrong PIN"));
                        } else if r == lock::PinResult::Wrong {
                            // (The wait is said above the field; what the try before it got goes.)
                            say("");
                        }
                        sw();
                        if e.is_sensitive() {
                            e.grab_focus();
                        }
                        in_sight();
                    }
                }
            });
        });
    }
    // "Forgot PIN?": everything ImmichCtrl keeps goes, then the lock (reset.rs).
    let forgot = gtk::Button::builder().label(crate::i18n::t("Forgot PIN?")).css_classes(["flat"]).build();
    col.append(&forgot);
    {
        let w = win.clone();
        forgot.connect_clicked(move |_| forgot_pin(&w));
    }
    if crate::data::reset::failed() {
        say(crate::i18n::t("Couldn't delete everything, so the app lock stays on. Try again."));
    }
    if use_fp {
        let (b, hint2) = (finger.downgrade(), hint.downgrade());
        let (b2, page) = (finger.downgrade(), page.downgrade());
        let ask = fprint::offer(&col, fprint::Page {
            fingers: Box::new(|| Some(lock::known_fingers()).filter(|f| !f.is_empty() && lock::lockout_remaining() == 0)),
            asking: Box::new(move |on| {
                let (Some(b), Some(hint)) = (b.upgrade(), hint2.upgrade()) else { return };
                // (The button that had the focus is off now: the PIN can be typed straight away.)
                if on && b.has_focus() {
                    b.child_focus(gtk::DirectionType::Up);
                }
                b.set_sensitive(!on);
                let touch = crate::i18n::t("Touch the fingerprint sensor, or enter your PIN");
                if on {
                    hint.set_label(touch);
                    hint.set_visible(true);
                } else if hint.label() == touch {
                    hint.set_visible(false);
                }
            }),
            answer: Box::new(move |a| {
                // Unlocked with the PIN in the meantime: there is nothing left to open.
                if page.upgrade().is_none_or(|p| p.parent().is_none()) {
                    return;
                }
                match a {
                    Answer::Match => unlock(),
                    Answer::Busy => {}
                    Answer::Changed => {
                        lock::no_fingerprint();
                        if let Some(b) = b2.upgrade() {
                            b.set_visible(false);
                        }
                        say(crate::i18n::t("A fingerprint was added or removed. Unlock with your PIN, then turn fingerprint unlock on again."));
                    }
                    _ => say(crate::i18n::t("Fingerprint not recognised. Try again, or enter your PIN.")),
                }
            }),
        });
        finger.connect_clicked(move |_| ask());
    }
    // Test instances only: IMMICHCTRL_PIN="1111,4826" types those PINs into the lock screen, one
    // every 3 seconds, as the keyboard's Enter does.
    if crate::test_mode() {
        if let Ok(list) = crate::hook!("IMMICHCTRL_PIN") {
            for (n, pin) in list.split(',').map(str::to_string).enumerate() {
                let e = entry.downgrade();
                gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(2000 + 3000 * n as u64), move || {
                    if let Some(e) = e.upgrade().filter(|e| e.is_mapped()) {
                        e.set_text(&pin);
                        e.emit_activate();
                    }
                });
            }
        }
    }
    entry.grab_focus();
}
