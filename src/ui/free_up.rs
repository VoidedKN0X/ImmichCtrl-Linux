// SPDX-License-Identifier: GPL-3.0-only
//! Free up space (LocalScreens.kt): removes the phone's copies of photos that are safely on the server,
//! into the phone's trash. First says what would go, then asks.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::backup::{self, FreeUp, Plan};
use crate::i18n::{f, items, t};
use crate::rt;
use crate::ui::{sheet, util, window::Window};

pub fn page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let opt = Rc::new(RefCell::new(FreeUp { days: Some(30), keep_favourites: true, ..Default::default() }));
    let plan: Rc<RefCell<Option<Plan>>> = Rc::default();
    // Every change of a choice makes an answer that is still on its way worthless.
    let round = Rc::new(Cell::new(0u32));

    let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).css_classes(["card", "free-card"]).build();
    let head = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["title-3"]).build();
    let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build();
    let bar = gtk::ProgressBar::builder().visible(false).build();
    let go_label = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).build();
    let go = gtk::Button::builder().child(&go_label).css_classes(["pill", "suggested-action"]).build();
    for w in [head.upcast_ref::<gtk::Widget>(), note.upcast_ref(), bar.upcast_ref(), go.upcast_ref()] {
        card.append(w);
    }
    let say = Rc::new({
        let (head, note, go_label, plan) = (head.clone(), note.clone(), go_label.clone(), plan.clone());
        move |problem: Option<String>| {
            let p = plan.borrow();
            let (h, n) = match (&problem, &*p) {
                (Some(e), _) => (String::new(), e.clone()),
                (None, None) => (String::new(), t("Review what would be removed before anything happens.").to_string()),
                (None, Some(p)) if p.files.is_empty() => (t("Nothing to remove with these options.").to_string(), String::new()),
                (None, Some(p)) => (
                    format!("{}  ·  {}", items(p.files.len()), util::bytes(p.bytes as i64)),
                    f("{a0} and {a1}, all confirmed on the server just now.", &[("a0", &crate::i18n::plural("{a0} photo", "{a0} photos", p.files.len() - p.videos)), ("a1", &crate::i18n::plural("{a0} video", "{a0} videos", p.videos))]),
                ),
            };
            head.set_label(&h);
            head.set_visible(!h.is_empty());
            note.set_label(&n);
            note.set_visible(!n.is_empty());
            go_label.set_label(if problem.is_none() && p.as_ref().is_some_and(|p| !p.files.is_empty()) { t("Remove from this phone") } else { t("Review") });
        }
    });
    say(None);
    let changed: Rc<dyn Fn()> = Rc::new({
        let (plan, round, say, go, bar) = (plan.clone(), round.clone(), say.clone(), go.clone(), bar.clone());
        move || {
            round.set(round.get() + 1);
            plan.replace(None);
            bar.set_visible(false);
            go.set_visible(true);
            say(None);
        }
    });

    let intro = adw::PreferencesGroup::builder().description(t("Removes photos and videos from this phone that are backed up to Immich and not in its trash. They stay on the server. Removed items go to the phone's trash first, so empty it there to get the space back. Photos other apps use (like WhatsApp chats) may look blurry or missing there afterwards; keep those albums below.")).build();
    page.add(&intro);

    let age = adw::PreferencesGroup::builder().title(t("Only items taken")).build();
    let chips = adw::WrapBox::builder().child_spacing(8).line_spacing(8).build();
    let mut first: Option<gtk::ToggleButton> = None;
    for (days, label) in [(Some(30), t("Over a month ago")), (Some(90), t("Over 3 months ago")), (Some(365), t("Over a year ago")), (None, t("Any time"))] {
        let b = gtk::ToggleButton::builder().label(label).active(days == Some(30)).css_classes(["pill", "chip"]).build();
        match &first {
            Some(f) => b.set_group(Some(f)),
            None => first = Some(b.clone()),
        }
        let (opt, changed) = (opt.clone(), changed.clone());
        b.connect_toggled(move |b| {
            if b.is_active() {
                opt.borrow_mut().days = days;
                changed();
            }
        });
        chips.append(&b);
    }
    age.add(&chips);
    page.add(&age);

    let keep = adw::PreferencesGroup::builder().title(t("Keep on this phone")).build();
    let set: [(&str, bool, fn(&mut FreeUp, bool)); 3] = [
        (t("Favourites"), true, |o, on| o.keep_favourites = on),
        (t("All photos"), false, |o, on| o.keep_photos = on),
        (t("All videos"), false, |o, on| o.keep_videos = on),
    ];
    for (title, on, put) in set {
        let r = adw::SwitchRow::builder().title(title).active(on).build();
        let (opt, changed) = (opt.clone(), changed.clone());
        r.connect_active_notify(move |r| {
            put(&mut opt.borrow_mut(), r.is_active());
            changed();
        });
        keep.add(&r);
    }
    page.add(&keep);

    // How many are in each folder, counted again after something went.
    let counts: Rc<RefCell<Vec<(String, adw::ActionRow)>>> = Rc::default();
    let folders = win.client().map(|c| backup::backed_up_folders(&c.owner)).unwrap_or_default();
    if !folders.is_empty() {
        let g = adw::PreferencesGroup::builder().title(t("Keep these albums")).build();
        for (name, n) in folders {
            let r = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).subtitle(items(n)).build();
            counts.borrow_mut().push((name.clone(), r.clone()));
            let c = gtk::CheckButton::builder().valign(gtk::Align::Center).build();
            r.add_prefix(&c);
            r.set_activatable_widget(Some(&c));
            let (opt, changed) = (opt.clone(), changed.clone());
            c.connect_toggled(move |c| {
                if c.is_active() {
                    opt.borrow_mut().keep_folders.insert(name.clone());
                } else {
                    opt.borrow_mut().keep_folders.remove(&name);
                }
                changed();
            });
            g.add(&r);
        }
        page.add(&g);
    }
    let last = adw::PreferencesGroup::new();
    last.add(&card);
    page.add(&last);

    let w = win.clone();
    go.connect_clicked(move |go| {
        let Some(client) = w.client() else { return };
        let ready = plan.borrow().clone().filter(|p| !p.files.is_empty());
        let Some(p) = ready else {
            // Review: ask the server.
            round.set(round.get() + 1);
            let mine = round.get();
            go.set_visible(false);
            bar.set_visible(true);
            bar.set_fraction(0.0);
            head.set_visible(false);
            note.set_visible(true);
            note.set_label(t("Looking for backed-up photos…"));
            let (tx, rx) = async_channel::unbounded::<(usize, usize)>();
            {
                let (note, bar, round) = (note.clone(), bar.clone(), round.clone());
                rt::spawn_local(async move {
                    while let Ok((n, of)) = rx.recv().await {
                        if round.get() == mine {
                            note.set_label(&f("Checking {a0} of {a1} with the server…", &[("a0", &n), ("a1", &of)]));
                            bar.set_fraction(n as f64 / of.max(1) as f64);
                        }
                    }
                });
            }
            let o = opt.borrow().clone();
            let now = glib::DateTime::now_utc().map(|d| d.to_unix()).unwrap_or(0);
            let (plan, round, say, go, bar) = (plan.clone(), round.clone(), say.clone(), go.clone(), bar.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move { backup::plan_free_up(&client, o, now, move |n, of| { let _ = tx.try_send((n, of)); }).await }).await;
                if round.get() != mine {
                    return;
                }
                bar.set_visible(false);
                go.set_visible(true);
                match r {
                    Ok(p) => {
                        plan.replace(Some(p));
                        say(None);
                    }
                    Err(e) => say(Some(util::humanize(&e))),
                }
            });
            return;
        };
        let (w2, go, changed, counts) = (w.clone(), go.clone(), changed.clone(), counts.clone());
        sheet::confirm(&w, &f("Remove {a0} from this phone?", &[("a0", &items(p.files.len()))]), t("They stay in Immich, and go to this phone's trash."), t("Remove"), true, move || {
            go.set_sensitive(false);
            let (w, go, changed, client, files, counts) = (w2.clone(), go.clone(), changed.clone(), client.clone(), p.files.clone(), counts.clone());
            rt::spawn_local(async move {
                // Each file is read and compared with the server once more just before it goes.
                let owner = client.owner.clone();
                let r = rt::run(async move { backup::remove_copies(&client, files).await }).await;
                go.set_sensitive(true);
                changed();
                let now = backup::backed_up_folders(&owner);
                for (name, row) in counts.borrow().iter() {
                    let n = now.get(name).copied().unwrap_or(0);
                    row.set_subtitle(&items(n));
                    row.set_visible(n > 0);
                }
                if !r.files.is_empty() {
                    w.toast(&f("Removed {a0} ({a1})", &[("a0", &items(r.files.len())), ("a1", &util::bytes(r.size as i64))]));
                    crate::ui::grid::refresh_all();
                }
                if r.kept > 0 {
                    w.toast(&f("{a0} stayed on this phone", &[("a0", &items(r.kept))]));
                }
                if let Some(e) = &r.error {
                    w.toast(&util::humanize(e));
                }
                if r.error.is_none() && r.kept == 0 {
                    w.nav().pop();
                }
            });
        });
    });
    util::toolbar_page(t("Free up space"), &util::back_bar(), &page)
}
