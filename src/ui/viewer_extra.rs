// SPDX-License-Identifier: GPL-3.0-only
//! The viewer's extra actions (ViewerOverlays.kt, InfoSheet.kt, EditorScreen.kt,
//! TrimScreen.kt, Slideshow.kt, Exporter.kt): slideshow, copy text (OCR), faces,
//! date/time and location, stacks, editing, trimming, sharing and shared links.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::json;

use crate::api::models::{Asset, Edit, Face};
use crate::api::Client;
use crate::data::{prefs, thumbs};
use crate::i18n::t;
use crate::rt;
use crate::ui::{sheet, util, window::Window};

/// The wheel and a finger that goes up or down scroll the panel `w` is in, and don't change its value on the way past.
fn no_wheel(w: &impl IsA<gtk::Widget>) {
    for c in w.as_ref().observe_controllers().iter::<glib::Object>().flatten() {
        // (A number field's text has its own swipe up and down.)
        if c.is::<gtk::EventControllerScroll>() || c.is::<gtk::GestureSwipe>() {
            let _ = c.downcast::<gtk::EventController>().map(|c| c.set_propagation_phase(gtk::PropagationPhase::None));
        }
    }
    let mut child = w.as_ref().first_child();
    while let Some(c) = child {
        if c.is::<gtk::Text>() {
            no_wheel(&c);
        }
        child = c.next_sibling();
    }
}

/// The same for a slider. It takes its new value at the touch already and keeps the finger to itself: a finger that then
/// goes up or down gives the old value back, and scrolls the panel from here.
fn slider_stays(scale: &gtk::Scale) {
    use gtk::gdk::EventType;
    no_wheel(scale);
    let touch = gtk::EventControllerLegacy::new();
    touch.set_propagation_phase(gtk::PropagationPhase::Capture);
    // Where the finger came down and the value then; the list and where it stood, once the finger goes up or down.
    let from = std::cell::Cell::new(None::<(f64, f64, f64)>);
    let list = std::cell::RefCell::new(None::<(gtk::Adjustment, f64)>);
    let scale2 = scale.clone();
    touch.connect_event(move |_, e| {
        let (kind, at) = (e.event_type(), e.position());
        if kind == EventType::TouchBegin {
            from.set(at.map(|(x, y)| (x, y, scale2.value())));
            list.take();
        }
        let (EventType::TouchUpdate, Some((x, y)), Some((x0, y0, was))) = (kind, at, from.get()) else { return glib::Propagation::Proceed };
        if list.borrow().is_none() {
            let (dx, dy) = ((x - x0).abs(), (y - y0).abs());
            if dx.max(dy) < 8.0 {
                return glib::Propagation::Proceed;
            }
            if dx >= dy {
                from.set(None);
                return glib::Propagation::Proceed;
            }
            scale2.set_value(was);
            let sc = scale2.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
            list.replace(sc.map(|sc| (sc.vadjustment(), sc.vadjustment().value())));
        }
        if let Some((a, top)) = &*list.borrow() {
            a.set_value(top + y0 - y);
        }
        glib::Propagation::Stop
    });
    scale.add_controller(touch);
}

/// `height` 0: as high as what is in it, and it scrolls when that is higher than the screen.
fn dialog(win: &Window, title: &str, child: &impl IsA<gtk::Widget>, height: i32) -> adw::Dialog {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(child));
    let d = adw::Dialog::builder().title(title).child(&tv).build();
    if height > 0 {
        d.set_content_height(height);
    } else {
        crate::ui::panel::scrolls(&d, win.widget());
    }
    crate::ui::says::says(&d);
    d.present(Some(win.widget()));
    d
}

fn run<T: Send + 'static>(win: &Window, fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static, ok: impl FnOnce(T) + 'static) {
    let win = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(v) => ok(v),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

// ---------- Slideshow ----------

/// Plays `assets` full screen from `start`, with the timing, shuffle and loop settings.
pub fn slideshow(win: &Window, client: Client, assets: Vec<Asset>, start: usize) {
    play(win, client, assets, start, None);
}

/// A slideshow with a button of its own over the photos.
pub fn play(win: &Window, client: Client, mut assets: Vec<Asset>, start: usize, button: Option<gtk::Widget>) {
    let p = prefs::load();
    assets.retain(|a| a.is_image);
    if assets.is_empty() {
        return;
    }
    if p.slide_shuffle {
        use rand::seq::SliceRandom;
        assets.shuffle(&mut rand::thread_rng());
    }
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(600).build();
    stack.add_css_class("viewer");
    let over = gtk::Overlay::builder().child(&stack).build();
    if let Some(b) = button {
        over.add_overlay(&b);
    }
    let page = adw::NavigationPage::builder().title(crate::i18n::t("Slideshow")).child(&over).build();
    win.push(&page);
    win.widget().fullscreen();
    let index = Rc::new(Cell::new(start.min(assets.len() - 1)));
    let show = {
        let (stack, client) = (stack.clone(), client.clone());
        move |a: &Asset| {
            let pic: gtk::Widget = if let Some(path) = &a.local {
                util::phone_photo(std::path::Path::new(path), None)
            } else {
                let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).build();
                let w = pic.downgrade();
                thumbs::load(&client, &a.id, thumbs::Size::Preview, move |t| {
                    if let (Some(p), Some(t)) = (w.upgrade(), t) {
                        p.set_paintable(Some(&t));
                    }
                });
                pic.upcast()
            };
            let name = a.id.clone();
            if stack.child_by_name(&name).is_none() {
                stack.add_named(&pic, Some(&name));
            }
            stack.set_visible_child_name(&name);
            // Keep only the last two.
            while stack.observe_children().n_items() > 2 {
                if let Some(first) = stack.first_child() {
                    stack.remove(&first);
                }
            }
        }
    };
    show(&assets[index.get()]);
    let (win2, alive) = (win.clone(), Rc::new(Cell::new(true)));
    {
        let alive = alive.clone();
        let win = win.clone();
        page.connect_hidden(move |_| {
            alive.set(false);
            win.widget().unfullscreen();
        });
    }
    // Tap to stop.
    let tap = gtk::GestureClick::new();
    tap.connect_released(move |_, _, _, _| {
        win2.nav().pop();
    });
    stack.add_controller(tap);
    glib::timeout_add_seconds_local(p.slide_seconds.max(1), move || {
        if !alive.get() {
            return glib::ControlFlow::Break;
        }
        // Behind the lock or another app (or closed to the background) it waits.
        if !stack.is_mapped() || stack.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_suspended()) {
            return glib::ControlFlow::Continue;
        }
        let mut i = index.get() + 1;
        if i >= assets.len() {
            if !p.slide_loop {
                return glib::ControlFlow::Break;
            }
            i = 0;
        }
        index.set(i);
        show(&assets[i]);
        glib::ControlFlow::Continue
    });
}

// ---------- Copy text (OCR) ----------

pub fn copy_text(win: &Window, client: Client, id: String) {
    let w = win.clone();
    run(win, async move { client.ocr(&id).await }, move |mut boxes| {
        if boxes.is_empty() {
            w.toast(crate::i18n::t("No text found in this photo"));
            return;
        }
        // Reading order: top to bottom, then left to right.
        boxes.sort_by(|a, b| (a.y1 * 20.0).round().partial_cmp(&(b.y1 * 20.0).round()).unwrap().then(a.x1.partial_cmp(&b.x1).unwrap()));
        let text = boxes.iter().map(|b| b.text.clone()).collect::<Vec<_>>().join("\n");
        let view = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).editable(false).left_margin(12).right_margin(12).top_margin(12).build();
        view.buffer().set_text(&text);
        let copy = gtk::Button::builder().label(crate::i18n::t("Copy all")).css_classes(["suggested-action", "pill"]).halign(gtk::Align::Center).margin_bottom(12).build();
        let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        col.append(&gtk::ScrolledWindow::builder().child(&view).vexpand(true).build());
        col.append(&copy);
        let d = dialog(&w, crate::i18n::t("Text in this photo"), &col, 480);
        let w2 = w.clone();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&text);
            w2.toast(crate::i18n::t("Text copied"));
            d.close();
        });
    });
}

// ---------- Faces ----------

/// Who's in the photo; tap a face to change who it is, or to say it isn't one.
pub fn faces(win: &Window, client: Client, id: String, refresh: impl Fn() + 'static) {
    let (w, c) = (win.clone(), client.clone());
    let refresh: Rc<dyn Fn()> = Rc::new(refresh);
    let id2 = id.clone();
    run(win, async move { tokio::try_join!(client.faces(&id), async { Ok(client.bytes(&format!("/assets/{id}/thumbnail"), &[("size", "preview")]).await.ok()) }) }, move |(faces, picture)| {
        let list = sheet::list();
        let d = sheet::open(&w, t("People in this photo"), &sheet::scrolling(&list), 0);
        list.append(&adw::ActionRow::builder().title(if faces.is_empty() { t("No faces found") } else { t("Tap a face to change who it is") }).css_classes(["dim-label"]).build());
        let picture = picture.filter(|b| crate::picsize::sent_opens(b)).and_then(|b| gdk::Texture::from_bytes(&glib::Bytes::from_owned(b)).ok());
        for f in faces {
            let name = f.person.as_ref().map(|p| if p.name.is_empty() { t("Unnamed").to_string() } else { p.name.clone() }).unwrap_or_else(|| t("Who is this?").into());
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).activatable(true).build();
            let av = adw::Avatar::new(48, Some(&name), true);
            // The face as it is in this photo, not the person's usual picture: that is what is asked about.
            match picture.as_ref().and_then(|p| face_in(p, &f)) {
                Some(p) => av.set_custom_image(Some(&p)),
                None => {
                    if let Some(p) = &f.person {
                        load_person_avatar(&c, &p.id, &av);
                    }
                }
            }
            row.add_prefix(&av);
            let (w, c, d, refresh, id) = (w.clone(), c.clone(), d.downgrade(), refresh.clone(), id2.clone());
            row.connect_activated(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
                // Changed: the list again, with who is in it now.
                let again = {
                    let (w, c, id, refresh) = (w.clone(), c.clone(), id.clone(), refresh.clone());
                    move || {
                        refresh();
                        crate::ui::grid::refresh_all();
                        let refresh = refresh.clone();
                        faces_again(&w, &c, &id, refresh);
                    }
                };
                face_sheet(&w, &c, &f, Rc::new(again));
            });
            list.append(&row);
        }
    });
}

fn faces_again(w: &Window, c: &Client, id: &str, refresh: Rc<dyn Fn()>) {
    faces(w, c.clone(), id.to_string(), move || refresh());
}

/// The piece of the photo with this face, a little wider than the box.
fn face_in(photo: &gdk::Texture, f: &Face) -> Option<gdk::Paintable> {
    let (iw, ih) = (f.image_width as f32, f.image_height as f32);
    if iw < 1.0 || ih < 1.0 || f.bounding_box_x2 <= f.bounding_box_x1 {
        return None;
    }
    let k = photo.width() as f32 / iw;
    let (cx, cy) = ((f.bounding_box_x1 + f.bounding_box_x2) as f32 / 2.0 * k, (f.bounding_box_y1 + f.bounding_box_y2) as f32 / 2.0 * k);
    let side = ((f.bounding_box_x2 - f.bounding_box_x1).max(f.bounding_box_y2 - f.bounding_box_y1)) as f32 * k * 1.4;
    let s = gtk::Snapshot::new();
    let out = 96.0;
    let z = out / side;
    s.push_clip(&gtk::graphene::Rect::new(0.0, 0.0, out, out));
    s.append_texture(photo, &gtk::graphene::Rect::new(-(cx - side / 2.0) * z, -(cy - side / 2.0) * z, photo.width() as f32 * z, photo.height() as f32 * z));
    s.pop();
    s.to_paintable(Some(&gtk::graphene::Size::new(out, out)))
}

/// Who one face is: someone new, no face at all, or one of the people with a name.
fn face_sheet(win: &Window, client: &Client, face: &Face, changed: Rc<dyn Fn()>) {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    col.append(&gtk::Label::builder().label(t("Pick the right person, or add someone new")).wrap(true).css_classes(["dim-label"]).margin_start(20).margin_end(20).margin_bottom(12).build());
    let list = sheet::list();
    col.append(&list);
    let title = match face.person.as_ref().filter(|p| !p.name.is_empty()) {
        Some(p) => crate::i18n::f("This is {a0}?", &[("a0", &p.name)]),
        None => t("Who is this?").to_string(),
    };
    let d = sheet::open(win, &title, &sheet::scrolling(&col), 0);
    let close = {
        let d = d.downgrade();
        Rc::new(move || {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        })
    };
    let new = sheet::row("list-add-symbolic", t("Someone new"));
    list.append(&new);
    {
        let (w, c, id, changed, close) = (win.clone(), client.clone(), face.id.clone(), changed.clone(), close.clone());
        new.connect_activated(move |_| {
            close();
            let (w2, c, id, changed) = (w.clone(), c.clone(), id.clone(), changed.clone());
            sheet::ask_text(&w, t("New person"), t("Name"), "", t("Save"), false, move |name| {
                let (c, id, changed) = (c.clone(), id.clone(), changed.clone());
                let said = crate::i18n::f("Saved as {a0}", &[("a0", &name)]);
                sheet::change_task(&w2, said, async move {
                    let p = c.create_person(&name).await?;
                    c.reassign_face(&id, &p.id).await
                }, move || changed());
            });
        });
    }
    if face.person.is_some() {
        let no = sheet::row("user-trash-symbolic", t("Not a face, remove it"));
        no.add_css_class("danger");
        list.append(&no);
        let (w, c, id, changed, close) = (win.clone(), client.clone(), face.id.clone(), changed.clone(), close.clone());
        no.connect_activated(move |_| {
            close();
            let (c, id, changed) = (c.clone(), id.clone(), changed.clone());
            sheet::change_task(&w, t("Face removed").into(), async move { c.delete_face(&id).await }, move || changed());
        });
    }
    let grid = adw::WrapBox::builder().child_spacing(8).line_spacing(8).margin_start(16).margin_end(16).margin_bottom(20).build();
    col.append(&grid);
    let (w, c, id, c2) = (win.clone(), client.clone(), face.id.clone(), client.clone());
    run(win, async move { c2.people().await }, move |p| {
        let mut people: Vec<_> = p.people.into_iter().filter(|p| !p.name.trim().is_empty()).collect();
        people.sort_by_key(|p| p.name.to_lowercase());
        for p in people {
            let b = person_button(&c, &p);
            let (w, c, id, changed, close) = (w.clone(), c.clone(), id.clone(), changed.clone(), close.clone());
            b.connect_clicked(move |_| {
                close();
                let (c, id, pid, changed) = (c.clone(), id.clone(), p.id.clone(), changed.clone());
                sheet::change_task(&w, crate::i18n::f("Changed to {a0}", &[("a0", &p.name)]), async move { c.reassign_face(&id, &pid).await }, move || changed());
            });
            grid.append(&b);
        }
    });
}

/// A face with a name under it, to pick.
pub fn person_button(client: &Client, p: &crate::api::models::Person) -> gtk::Button {
    let name = if p.name.is_empty() { t("Unnamed") } else { &p.name };
    let av = adw::Avatar::new(56, Some(name), true);
    load_person_avatar(client, &p.id, &av);
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.append(&av);
    b.append(&gtk::Label::builder().label(name).ellipsize(gtk::pango::EllipsizeMode::End).width_chars(8).max_width_chars(8).css_classes(["caption"]).build());
    gtk::Button::builder().child(&b).css_classes(["flat"]).tooltip_text(name).build()
}

pub fn load_person_avatar(client: &Client, person: &str, av: &adw::Avatar) {
    let (c, id, w) = (client.clone(), person.to_string(), av.downgrade());
    rt::spawn_local(async move {
        let bytes = rt::run(async move { c.bytes(&format!("/people/{id}/thumbnail"), &[]).await.ok() }).await;
        if let (Some(b), Some(av)) = (bytes.filter(|b| crate::picsize::sent_opens(b)), w.upgrade()) {
            if let Ok(t) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(b)) {
                av.set_custom_image(Some(&t));
            }
        }
    });
}

/// Choose a person (or make a new one by name).
pub fn pick_person(win: &Window, client: Client, then: impl Fn(String) + 'static) {
    let then = Rc::new(then);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_bottom(12).build();
    let new_name = adw::EntryRow::builder().title(crate::i18n::t("New person's name")).show_apply_button(true).build();
    crate::ui::hint::fits(&new_name);
    list.append(&new_name);
    let d = dialog(win, crate::i18n::t("Who is this?"), &gtk::ScrolledWindow::builder().child(&list).build(), 520);
    {
        let (w, c, then, d) = (win.clone(), client.clone(), then.clone(), d.clone());
        new_name.connect_apply(move |e| {
            let name = e.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            d.close();
            let (c, then) = (c.clone(), then.clone());
            run(&w, async move { c.create_person(&name).await }, move |p| then(p.id));
        });
    }
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.people().await }, move |people| {
        for p in people.people.into_iter().filter(|p| !p.name.is_empty()) {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&p.name)).activatable(true).build();
            let av = adw::Avatar::new(36, Some(&p.name), true);
            load_person_avatar(&c, &p.id, &av);
            row.add_prefix(&av);
            let (then, d, id) = (then.clone(), d.clone(), p.id.clone());
            row.connect_activated(move |_| {
                d.close();
                then(id.clone());
            });
            list.append(&row);
        }
        let _ = w;
    });
}

// ---------- Date, time and location ----------

/// Change the date and time of one photo or many.
pub fn change_date(win: &Window, client: Client, ids: Vec<String>, current_iso: &str, done: impl Fn() + 'static) {
    let now = glib::DateTime::from_iso8601(current_iso, Some(&glib::TimeZone::utc())).ok().and_then(|d| d.to_local().ok()).unwrap_or_else(|| glib::DateTime::now_local().unwrap());
    use crate::i18n::t;
    let cal = super::month::Month::new(&now, crate::i18n::format_date, [t("Previous year"), t("Previous month"), t("Next month"), t("Next year")], t("Today"));
    let hour = gtk::SpinButton::with_range(0.0, 23.0, 1.0);
    hour.set_value(now.hour() as f64);
    let minute = gtk::SpinButton::with_range(0.0, 59.0, 1.0);
    minute.set_value(now.minute() as f64);
    for wheel in [&hour, &minute] {
        wheel.connect_input(|w| super::util::typed(&w.text(), &w.adjustment()));
        no_wheel(wheel);
    }
    let time = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    time.set_halign(gtk::Align::Center);
    time.append(&hour);
    time.append(&gtk::Label::new(Some(":")));
    time.append(&minute);
    let save = gtk::Button::builder().label(if ids.len() > 1 { crate::i18n::f("Change {n} items", &[("n", &ids.len() as &dyn std::fmt::Display)]) } else { crate::i18n::t("Save").to_string() }).css_classes(["suggested-action", "pill"]).halign(gtk::Align::Center).build();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 12);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(12);
    col.append(cal.widget());
    col.append(&time);
    col.append(&save);
    let d = dialog(win, crate::i18n::t("Date and time"), &col, 0);
    let (w, done) = (win.clone(), Rc::new(done));
    save.connect_clicked(move |_| {
        let day = cal.date();
        let Ok(local) = glib::DateTime::new(&glib::TimeZone::local(), day.year(), day.month(), day.day_of_month(), hour.value() as i32, minute.value() as i32, 0.0) else { return };
        let iso = local.format_iso8601().map(|s| s.to_string()).unwrap_or_default();
        d.close();
        let (c, ids, done, w2) = (client.clone(), ids.clone(), done.clone(), w.clone());
        run(&w, async move { c.update_assets(&ids, json!({"dateTimeOriginal": iso})).await }, move |_| {
            w2.toast(crate::i18n::t("Date changed"));
            done();
        });
    });
}

/// Change the location of one photo or many: search a place, or type coordinates.
pub fn change_location(win: &Window, client: Client, ids: Vec<String>, done: impl Fn() + 'static) {
    let done = Rc::new(done);
    let search = gtk::SearchEntry::builder().placeholder_text(crate::i18n::t("Search a place")).build();
    crate::ui::hint::fits(&search);
    let coords = adw::EntryRow::builder().title(crate::i18n::t("Or coordinates: 51.05, 3.72")).show_apply_button(true).build();
    crate::ui::hint::fits(&coords);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    let cl = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    cl.append(&coords);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 12);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(12);
    col.append(&search);
    col.append(&cl);
    col.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).build());
    let d = dialog(win, crate::i18n::t("Location"), &col, 560);
    let set: Rc<dyn Fn(f64, f64)> = Rc::new({
        let (w, client, ids, done, d) = (win.clone(), client.clone(), ids.clone(), done.clone(), d.clone());
        move |lat: f64, lon: f64| {
            d.close();
            let (c, ids, done, w2) = (client.clone(), ids.clone(), done.clone(), w.clone());
            run(&w, async move { c.update_assets(&ids, json!({"latitude": lat, "longitude": lon})).await }, move |_| {
                w2.toast(crate::i18n::t("Location changed"));
                done();
            });
        }
    });
    {
        let (set, w) = (set.clone(), win.clone());
        coords.connect_apply(move |e| {
            let t = e.text();
            let parts: Vec<f64> = t.split([',', ' ']).filter_map(|x| x.trim().parse().ok()).collect();
            if parts.len() == 2 && parts[0].abs() <= 90.0 && parts[1].abs() <= 180.0 {
                set(parts[0], parts[1]);
            } else {
                w.toast(crate::i18n::t("Type latitude, longitude"));
            }
        });
    }
    let (w, client2) = (win.clone(), client.clone());
    search.connect_activate(move |e| {
        let q = e.text().trim().to_string();
        if q.is_empty() {
            return;
        }
        let (list, set, c) = (list.clone(), set.clone(), client2.clone());
        run(&w, async move { c.places(&q).await }, move |places| {
            while let Some(ch) = list.first_child() {
                list.remove(&ch);
            }
            for p in places {
                let sub = p.admin1name.clone().unwrap_or_default();
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(&p.name)).subtitle(glib::markup_escape_text(&sub)).activatable(true).build();
                let set = set.clone();
                row.connect_activated(move |_| set(p.latitude, p.longitude));
                list.append(&row);
            }
        });
    });
}

// ---------- Editing: crop, rotate, mirror (saved on the server, undoable) ----------

/// Width : height of the crops as you see them, in the list's order.
const RATIOS: [Option<f64>; 6] = [None, Some(1.0), Some(4.0 / 3.0), Some(3.0 / 4.0), Some(16.0 / 9.0), Some(9.0 / 16.0)];
/// The same crop after a quarter turn (4:3 is 3:4 then).
const TURNED: [u32; 6] = [0, 1, 3, 2, 5, 4];

/// The edits of a photo as Immich applies them: crop, then mirror, then rotate.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    /// x, y, width and height in the original's pixels.
    crop: Option<[f64; 4]>,
    flip_x: bool,
    flip_y: bool,
    turn: i32,
}

impl Look {
    /// What the photo already has; None when there is something in it that this editor doesn't know.
    fn read(edits: &[Edit], (w, h): (f64, f64)) -> Option<Look> {
        let mut l = Look::default();
        for (i, e) in edits.iter().enumerate() {
            let num = |k: &str| e.parameters.get(k).and_then(|v| v.as_f64());
            match e.action.as_str() {
                "crop" if i == 0 => {
                    let c = [num("x")?, num("y")?, num("width")?, num("height")?];
                    if c[0] < 0.0 || c[1] < 0.0 || c[2] < 1.0 || c[3] < 1.0 || c[0] + c[2] > w + 2.0 || c[1] + c[3] > h + 2.0 {
                        return None;
                    }
                    l.crop = Some(c);
                }
                "mirror" => {
                    let across = match e.parameters.get("axis")?.as_str()? {
                        "horizontal" => true,
                        "vertical" => false,
                        _ => return None,
                    };
                    l.mirror(across);
                }
                "rotate" => {
                    let a = num("angle")?;
                    if a % 90.0 != 0.0 {
                        return None;
                    }
                    l.turn = (l.turn + a as i32).rem_euclid(360);
                }
                _ => return None,
            }
        }
        Some(l)
    }

    /// Mirrored as you see it: on a photo on its side that is the original's other axis.
    fn mirror(&mut self, across: bool) {
        if across == (self.turn % 180 == 0) { self.flip_x = !self.flip_x } else { self.flip_y = !self.flip_y }
    }

    /// The biggest piece in the middle with this ratio, as you see it (None: the whole photo).
    fn centred(&self, ratio: Option<f64>, (w, h): (f64, f64)) -> Option<[f64; 4]> {
        let r = ratio.map(|r| if self.turn % 180 == 0 { r } else { 1.0 / r })?;
        let (cw, ch) = if w / h > r { (h * r, h) } else { (w, w / r) };
        let c = [(w - cw) / 2.0, (h - ch) / 2.0, cw, ch].map(f64::round);
        (c[2] < w * 0.998 || c[3] < h * 0.998).then_some(c)
    }

    fn edits(&self) -> Vec<Edit> {
        let edit = |action: &str, parameters| Edit { action: action.into(), parameters };
        let mut v = vec![];
        if let Some([x, y, w, h]) = self.crop.map(|c| c.map(|n| n.round() as i64)) {
            v.push(edit("crop", json!({"x": x, "y": y, "width": w, "height": h})));
        }
        if self.flip_x {
            v.push(edit("mirror", json!({"axis": "horizontal"})));
        }
        if self.flip_y {
            v.push(edit("mirror", json!({"axis": "vertical"})));
        }
        if self.turn != 0 {
            v.push(edit("rotate", json!({"angle": self.turn})));
        }
        v
    }

    /// The original `p` of `w` x `h` with these edits.
    fn show(&self, p: &gdk::Texture, (w, h): (f64, f64)) -> Option<gdk::Paintable> {
        let (pw, ph) = (p.width() as f64, p.height() as f64);
        let [x, y, cw, ch] = self.crop.map_or([0.0, 0.0, pw, ph], |[x, y, cw, ch]| [x * pw / w, y * ph / h, cw * pw / w, ch * ph / h]);
        let (ow, oh) = if self.turn % 180 == 0 { (cw, ch) } else { (ch, cw) };
        let s = gtk::Snapshot::new();
        s.translate(&gtk::graphene::Point::new(ow as f32 / 2.0, oh as f32 / 2.0));
        s.rotate(self.turn as f32);
        s.scale(if self.flip_x { -1.0 } else { 1.0 }, if self.flip_y { -1.0 } else { 1.0 });
        s.push_clip(&gtk::graphene::Rect::new(-cw as f32 / 2.0, -ch as f32 / 2.0, cw as f32, ch as f32));
        s.append_texture(p, &gtk::graphene::Rect::new((-cw / 2.0 - x) as f32, (-ch / 2.0 - y) as f32, pw as f32, ph as f32));
        s.pop();
        s.to_paintable(Some(&gtk::graphene::Size::new(ow as f32, oh as f32)))
    }
}

/// The original's size, which crops go by: the camera's, turned like the photo is shown. (The photo's
/// own size is that of the edited one, so it only counts while there are no edits.)
fn original_size(a: &crate::api::models::AssetDto, edited: bool) -> Option<(f64, f64)> {
    let e = a.exif_info.clone().unwrap_or_default();
    let ok = |s: &(f64, f64)| s.0 > 0.0 && s.1 > 0.0;
    let own = || a.width.zip(a.height).filter(|_| !edited);
    match e.exif_image_width.zip(e.exif_image_height).map(|(w, h)| (w as f64, h as f64)).filter(ok) {
        Some((w, h)) if e.orientation.and_then(|o| o.trim().parse::<i32>().ok()).is_some_and(|o| (5..=8).contains(&o)) => Some((h, w)),
        Some(s) => Some(s),
        None => own().filter(ok),
    }
}

pub fn editor(win: &Window, client: Client, asset: Asset, done: impl Fn() + 'static) {
    let done = Rc::new(done);
    let look = Rc::new(Cell::new(Look::default()));
    let size = Rc::new(Cell::new((0.0, 0.0)));
    // A crop that isn't in the list (made elsewhere): it stays, and can be chosen again.
    let own: Rc<Cell<Option<[f64; 4]>>> = Default::default();
    let photo: Rc<RefCell<Option<gdk::Texture>>> = Default::default();
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).vexpand(true).build();
    let status = gtk::Label::builder().label(t("Loading…")).wrap(true).margin_start(16).margin_end(16).justify(gtk::Justification::Center).css_classes(["dim-label"]).build();
    let names = gtk::StringList::new(&[t("Original"), t("Square"), "4:3", "3:4", "16:9", "9:16"]);
    let ratios = gtk::DropDown::builder().model(&names).build();
    let update = {
        let (status, look, size, ratios, names, pic, photo) = (status.clone(), look.clone(), size.clone(), ratios.clone(), names.clone(), pic.clone(), photo.clone());
        move || {
            let l = look.get();
            let (across, over) = if l.turn % 180 == 0 { (l.flip_x, l.flip_y) } else { (l.flip_y, l.flip_x) };
            status.set_label(&crate::i18n::f("Crop: {a0} · Rotation: {a1}° {a2}{a3}", &[("a0", &names.string(ratios.selected()).unwrap_or_default() as &dyn std::fmt::Display), ("a1", &l.turn as &dyn std::fmt::Display), ("a2", &if across { t("· Mirrored ") } else { "" } as &dyn std::fmt::Display), ("a3", &if over { t("· Flipped") } else { "" } as &dyn std::fmt::Display)]));
            // The photo as it will be.
            if let Some(p) = photo.borrow().as_ref().and_then(|p| l.show(p, size.get())) {
                pic.set_paintable(Some(&p));
            }
        }
    };
    let rotate = gtk::Button::builder().icon_name("object-rotate-right-symbolic").tooltip_text(crate::i18n::t("Rotate")).build();
    let mirror = gtk::Button::builder().icon_name("object-flip-horizontal-symbolic").tooltip_text(crate::i18n::t("Mirror")).build();
    let flip = gtk::Button::builder().icon_name("object-flip-vertical-symbolic").tooltip_text(crate::i18n::t("Flip")).build();
    let tools = adw::WrapBox::builder().child_spacing(8).line_spacing(8).align(0.5).margin_start(12).margin_end(12).sensitive(false).build();
    for b in [&rotate, &mirror, &flip] {
        tools.append(b);
    }
    tools.append(&ratios);
    {
        let (look, u, ratios) = (look.clone(), update.clone(), ratios.clone());
        rotate.connect_clicked(move |_| {
            let mut l = look.get();
            l.turn = (l.turn + 90) % 360;
            look.set(l);
            // (The same piece of the photo has another name now.)
            match TURNED.get(ratios.selected() as usize) {
                Some(n) if *n != ratios.selected() => ratios.set_selected(*n),
                _ => u(),
            }
        });
    }
    for (b, across) in [(&mirror, true), (&flip, false)] {
        let (look, u) = (look.clone(), update.clone());
        b.connect_clicked(move |_| {
            let mut l = look.get();
            l.mirror(across);
            look.set(l);
            u();
        });
    }
    {
        let (look, size, own, u) = (look.clone(), size.clone(), own.clone(), update.clone());
        ratios.connect_selected_notify(move |d| {
            let mut l = look.get();
            l.crop = match RATIOS.get(d.selected() as usize) {
                Some(r) => l.centred(*r, size.get()),
                None => own.get(),
            };
            look.set(l);
            u();
        });
    }
    let save = gtk::Button::builder().label(crate::i18n::t("Save")).css_classes(["suggested-action", "pill"]).sensitive(false).build();
    let undo = gtk::Button::builder().label(crate::i18n::t("Undo all edits")).css_classes(["pill"]).build();
    // (With large text each on its own line, or the sheet is wider than the screen.)
    crate::ui::fit::button(&undo);
    let buttons = adw::WrapBox::builder().child_spacing(12).line_spacing(8).align(0.5).margin_start(12).margin_end(12).margin_bottom(12).build();
    buttons.append(&undo);
    buttons.append(&save);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 10);
    col.append(&pic);
    col.append(&status);
    col.append(&tools);
    col.append(&buttons);
    let d = dialog(win, crate::i18n::t("Edit"), &col, 640);
    {
        let (w, c, id, d, done) = (win.clone(), client.clone(), asset.id.clone(), d.clone(), done.clone());
        undo.connect_clicked(move |_| {
            let (c, id, d, done, w2) = (c.clone(), id.clone(), d.clone(), done.clone(), w.clone());
            run(&w, async move { c.revert_edits(&id).await }, move |_| {
                w2.toast(crate::i18n::t("Back to the original"));
                d.close();
                done();
            });
        });
    }
    // It starts from the edits the photo already has, as on Android: saving replaces them all.
    {
        let (w, c, id) = (win.clone(), client.clone(), asset.id.clone());
        let (look, size, own, save, tools) = (look.clone(), size.clone(), own.clone(), save.clone(), tools.clone());
        rt::spawn_local(async move {
            let got = rt::run(async move {
                let (a, e) = futures_util::try_join!(c.asset(&id), c.edits(&id))?;
                // The photo without its edits.
                let p = c.bytes(&format!("/assets/{id}/thumbnail"), &[("size", "preview"), ("edited", "false")]).await;
                anyhow::Ok((a, e.edits, p))
            })
            .await;
            let (a, edits, bytes) = match got {
                Ok(g) => g,
                Err(e) => {
                    w.toast(&util::humanize(&e));
                    return status.set_label(t("The edits of this photo couldn't be read, so nothing can be changed here now."));
                }
            };
            let s = original_size(&a, !edits.is_empty());
            let Some(l) = Look::read(&edits, s.unwrap_or_default()) else {
                return status.set_label(t("The edits of this photo couldn't be read, so nothing can be changed here now."));
            };
            let p = match bytes {
                Ok(b) => util::picture(b).await,
                Err(e) => {
                    w.toast(&util::humanize(&e));
                    None
                }
            };
            if p.is_none() {
                return status.set_label(t("This photo couldn't be loaded, so nothing can be changed here now."));
            }
            photo.replace(p);
            size.set(s.unwrap_or_default());
            look.set(l);
            // (Without the original's size nothing can be cropped.)
            ratios.set_sensitive(s.is_some());
            if let Some(c) = l.crop {
                let near = |r: &Option<f64>| l.centred(*r, size.get()).is_some_and(|n| n.iter().zip(c).all(|(a, b)| (a - b).abs() <= 2.0));
                let i = RATIOS.iter().position(near).unwrap_or_else(|| {
                    names.append(t("As it was"));
                    own.set(Some(c));
                    RATIOS.len()
                });
                ratios.set_selected(i as u32);
                look.set(l);
            }
            update();
            tools.set_sensitive(true);
            save.set_sensitive(true);
        });
    }
    let (w, c, id) = (win.clone(), client, asset.id.clone());
    save.connect_clicked(move |_| {
        let edits = look.get().edits();
        let (c, id, d, done, w2, none) = (c.clone(), id.clone(), d.clone(), done.clone(), w.clone(), edits.is_empty());
        run(&w, async move { if none { c.revert_edits(&id).await } else { c.set_edits(&id, &edits).await } }, move |_| {
            w2.toast(if none { t("Back to the original") } else { t("Saved. The original is kept; undo any time.") });
            d.close();
            done();
        });
    });
}

// ---------- Trim videos (no quality loss, the original stays) ----------

pub fn trim(win: &Window, client: Client, asset: Asset, duration_s: f64) {
    let start = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, duration_s.max(1.0), 0.1);
    let end = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, duration_s.max(1.0), 0.1);
    end.set_value(duration_s);
    start.set_draw_value(true);
    end.set_draw_value(true);
    slider_stays(&start);
    slider_stays(&end);
    let save_server = gtk::Button::builder().label(crate::i18n::t("Save as new video in Immich")).css_classes(["suggested-action", "pill"]).build();
    let save_phone = gtk::Button::builder().label(crate::i18n::t("Save on this phone")).css_classes(["pill"]).build();
    crate::ui::fit::button(&save_server);
    crate::ui::fit::button(&save_phone);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(12);
    col.append(&gtk::Label::new(Some(crate::i18n::t("Start (seconds)"))));
    col.append(&start);
    col.append(&gtk::Label::new(Some(crate::i18n::t("End (seconds)"))));
    col.append(&end);
    col.append(&save_server);
    col.append(&save_phone);
    let d = dialog(win, crate::i18n::t("Trim video"), &col, 0);
    for (button, to_server) in [(save_server, true), (save_phone, false)] {
        let (w, c, a, start, end, d) = (win.clone(), client.clone(), asset.clone(), start.clone(), end.clone(), d.clone());
        button.connect_clicked(move |_| {
            let (s, e) = (start.value(), end.value());
            if e <= s + 0.2 {
                w.toast(crate::i18n::t("The end must come after the start"));
                return;
            }
            d.close();
            w.toast(crate::i18n::t("Trimming…"));
            let (c, a, w2) = (c.clone(), a.clone(), w.clone());
            run(&w, async move { trim_job(&c, &a, s, e, to_server).await }, move |(path, whole)| {
                w2.toast(&if !whole { crate::i18n::t("The trimmed video is in Immich, but the date and place of the original couldn't be set").to_string() } else if to_server { crate::i18n::t("The trimmed video is in Immich").to_string() } else { crate::i18n::f("Saved to {a0}", &[("a0", &path.display() as &dyn std::fmt::Display)]) });
            });
        });
    }
}

/// Returns the new file, and whether the server also took the original's date and place.
async fn trim_job(c: &Client, a: &Asset, s: f64, e: f64, to_server: bool) -> anyhow::Result<(std::path::PathBuf, bool)> {
    use crate::data::{files, trim};
    let work = trim::folder()?;
    // The original, its name, when it was taken, and what the new one gets on the server.
    let (src, name, taken, place) = if let Some(p) = &a.local {
        // Only on this phone: straight from the file, which stays as it is.
        let src = std::path::PathBuf::from(p);
        let taken = tokio::fs::metadata(&src).await?.modified()?;
        let name = src.file_name().unwrap_or_default().to_string_lossy().to_string();
        (src, name, taken, None)
    } else {
        let d = c.asset(&a.id).await?;
        let src = work.path().join("original");
        c.download(&format!("/assets/{}/original", a.id), &src).await?;
        let at = |iso: &str| glib::DateTime::from_iso8601(iso, Some(&glib::TimeZone::utc())).ok();
        let taken = at(&d.file_created_at).ok_or_else(|| crate::api::Said::t("The server's answer wasn't understood. Check the server's address."))?;
        // (The server's local time is written as if it were UTC.)
        let zone = at(&d.local_date_time).map_or(0, |l| l.to_unix() - taken.to_unix());
        let since = std::time::Duration::from_millis((taken.to_unix() * 1000 + taken.microsecond() as i64 / 1000).max(0) as u64);
        let visibility = if d.visibility.is_empty() && d.is_archived { "archive".into() } else { d.visibility };
        (src, d.original_file_name, std::time::UNIX_EPOCH + since, Some((zone, d.exif_info, visibility)))
    };
    let name = files::safe_name(&name, "video.mp4");
    let name = format!("{}-trimmed.mp4", files::split(&name).0);
    let to = if to_server { work.path().to_path_buf() } else { glib::user_special_dir(glib::UserDirectory::Videos).unwrap_or_else(glib::home_dir) };
    // GStreamer is already on the phone as GTK's media engine, so nothing extra is needed.
    let dir = work.path().to_path_buf();
    let (out, began) = tokio::task::spawn_blocking(move || trim::cut(&src, &dir, &to, &name, s, e, taken)).await??;
    let mut whole = true;
    if to_server {
        // (Where the original isn't in the timeline, the piece isn't either.)
        let hidden = place.as_ref().map(|p| p.2.as_str()).filter(|v| *v != "timeline").unwrap_or_default();
        let id = crate::backup::upload_file(c, &out, hidden).await?;
        // The file itself says it was made now; the server goes by that until it's told.
        if let Some((zone, exif, _)) = place {
            let start = taken + std::time::Duration::from_secs_f64(began);
            let mut fields = json!({"dateTimeOriginal": in_zone(start, zone)});
            if let Some((lat, lon)) = exif.and_then(|x| x.latitude.zip(x.longitude)) {
                fields["latitude"] = json!(lat);
                fields["longitude"] = json!(lon);
            }
            let ids = [id];
            if c.update_assets(&ids, fields.clone()).await.is_err() {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                // (The video is there: no reason to do it all again.)
                whole = c.update_assets(&ids, fields).await.inspect_err(|e| tracing::warn!("trim: {e:#}")).is_ok();
            }
        }
    }
    Ok((out, whole))
}

/// `t` as a clock `zone` seconds ahead of UTC shows it ("2024-05-01T12:30:00.000+02:00").
fn in_zone(t: std::time::SystemTime, zone: i64) -> String {
    let ms = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    // (Zones go by the quarter of an hour.)
    let zone = (zone as f64 / 900.0).round() as i64 * 15;
    let zone = if zone.abs() > 14 * 60 { 0 } else { zone };
    let clock = glib::DateTime::from_unix_utc(ms / 1000 + zone * 60).ok().and_then(|d| d.format("%Y-%m-%dT%H:%M:%S").ok()).unwrap_or_default();
    format!("{clock}.{:03}{}{:02}:{:02}", ms % 1000, if zone < 0 { '-' } else { '+' }, zone.abs() / 60, zone.abs() % 60)
}

// ---------- Sharing ----------

/// Linux's stand-in for Android's share sheet: open with another app, copy the files, save a copy or make
/// a link; at full size or smaller (asked first, unless chosen in the settings), without the location if
/// that's on. `done` runs once something is chosen.
pub fn share(win: &Window, client: Client, assets: Vec<Asset>, done: impl Fn() + 'static) {
    let done: Rc<dyn Fn()> = Rc::new(done);
    let assets = Rc::new(assets);
    let act = |how: How| {
        let (w, c, assets, done) = (win.clone(), client.clone(), assets.clone(), done.clone());
        move || {
            let (w2, c, assets2, done) = (w.clone(), c.clone(), assets.clone(), done.clone());
            ask_size(&w, &assets, move |small| {
                done();
                send(&w2, c.clone(), assets2.to_vec(), small, how);
            });
        }
    };
    let mut v = vec![];
    if assets.len() == 1 {
        v.push(sheet::item("send-to-symbolic", t("Open with another app"), act(How::Open)));
    }
    v.push(sheet::item("edit-copy-symbolic", t("Copy, to paste in another app"), act(How::Copy)));
    v.push(sheet::item("folder-download-symbolic", t("Save a copy in Downloads"), act(How::Save)));
    let ids: Vec<String> = assets.iter().filter(|a| a.is_remote()).map(|a| a.id.clone()).collect();
    if !ids.is_empty() {
        let (w, c, done) = (win.clone(), client.clone(), done.clone());
        v.push(sheet::item("insert-link-symbolic", t("Share a link"), move || {
            let done = done.clone();
            shared_link_dialog(&w, c.clone(), None, Some(ids.clone()), move || done());
        }));
    }
    sheet::actions(win, t("Share"), v);
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Open,
    Copy,
    Save,
}

/// Original or a smaller file (ShareSizeDialog), when that has to be asked.
fn ask_size(win: &Window, assets: &[Asset], then: impl Fn(bool) + 'static) {
    let p = prefs::load();
    match p.share_size.as_str() {
        "full" => return then(false),
        "smaller" => return then(true),
        _ if !assets.iter().any(|a| a.is_remote() && a.is_image) => return then(false),
        _ => {}
    }
    let list = sheet::list();
    let keep = adw::SwitchRow::builder().title(t("Always use this")).build();
    let d = sheet::open(win, t("Share as"), &list, 0);
    let then = Rc::new(then);
    for (label, small) in [(t("Original"), false), (t("Large (smaller file)"), true)] {
        let r = sheet::row("image-x-generic-symbolic", label);
        let (d, then, keep) = (d.downgrade(), then.clone(), keep.downgrade());
        r.connect_activated(move |_| {
            if keep.upgrade().is_some_and(|k| k.is_active()) {
                let mut p = prefs::load();
                p.share_size = if small { "smaller" } else { "full" }.into();
                prefs::save(&p);
            }
            if let Some(d) = d.upgrade() {
                d.close();
            }
            then(small);
        });
        list.append(&r);
    }
    list.append(&keep);
}

fn send(win: &Window, client: Client, assets: Vec<Asset>, small: bool, how: How) {
    let strip = prefs::load().share_strip_location;
    let w = win.clone();
    win.toast(t("Getting ready…"));
    rt::spawn_local(async move {
        let (paths, failed) = rt::run(async move {
            let _ = tokio::fs::remove_dir_all(crate::ui::actions::shared_dir()).await;
            let (mut paths, mut failed) = (vec![], None);
            for a in &assets {
                match export(&client, a, small, strip, how == How::Save).await {
                    Ok(p) => paths.push(p),
                    Err(e) => failed = Some(e),
                }
            }
            (paths, failed)
        })
        .await;
        if let Some(e) = failed {
            w.toast(&util::humanize(&e));
        }
        if paths.is_empty() {
            return;
        }
        match how {
            How::Save => w.toast(&if paths.len() == 1 { crate::i18n::f("Saved to {a0}", &[("a0", &paths[0].display())]) } else { crate::i18n::f("Saved {a0} in Downloads", &[("a0", &crate::i18n::items(paths.len()))]) }),
            How::Open => {
                let w2 = w.clone();
                gtk::FileLauncher::new(Some(&gio::File::for_path(&paths[0]))).launch(Some(w.widget()), gio::Cancellable::NONE, move |r| {
                    if r.as_ref().is_err_and(|e| !e.matches(gtk::DialogError::Dismissed)) {
                        w2.toast(t("No app on this phone can open it"));
                    }
                });
            }
            How::Copy => {
                // As files for a file manager or a chat, and one picture as a picture too.
                let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
                let list = gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value());
                let provider = match paths.as_slice() {
                    [one] => match util::file_picture(one.clone()).await {
                        Some(tex) => gdk::ContentProvider::new_union(&[list, gdk::ContentProvider::for_value(&tex.to_value())]),
                        None => list,
                    },
                    _ => list,
                };
                if w.widget().clipboard().set_content(Some(&provider)).is_ok() {
                    w.toast(&crate::i18n::f("Copied {a0}", &[("a0", &crate::i18n::items(paths.len()))]));
                }
            }
        }
    });
}

/// A copy of the photo for sharing: the original, or Immich's smaller preview; without where it was taken
/// if asked. A photo whose location can't be taken out safely goes as the preview, which has none.
async fn export(c: &Client, a: &Asset, small: bool, strip: bool, keep: bool) -> anyhow::Result<std::path::PathBuf> {
    use crate::data::files;
    let dir = if keep { glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(glib::home_dir) } else { crate::ui::actions::shared_dir() };
    tokio::fs::create_dir_all(&dir).await?;
    let write = async |name: String, bytes: Vec<u8>| -> anyhow::Result<std::path::PathBuf> {
        let path = files::free_path(&dir, &name);
        tokio::fs::write(&path, bytes).await?;
        Ok(path)
    };
    if let Some(p) = &a.local {
        let src = std::path::PathBuf::from(p);
        if !strip || !a.is_image {
            if !keep {
                return Ok(src);
            }
            let dest = files::free_path(&dir, &src.file_name().unwrap_or_default().to_string_lossy());
            tokio::fs::copy(&src, &dest).await?;
            return Ok(dest);
        }
        let name = src.file_name().unwrap_or_default().to_string_lossy().to_string();
        let bytes = tokio::fs::read(&src).await?;
        return match files::without_location(&bytes) {
            Some(b) => write(name, b).await,
            None => Err(crate::api::Said::t("The location couldn't be taken out of this photo, so it wasn't shared").into()),
        };
    }
    let d = c.asset(&a.id).await?;
    let name = files::safe_name(&d.original_file_name, &format!("{}.jpg", a.id));
    if !a.is_image || !(small || strip) {
        let path = files::free_path(&dir, &name);
        c.download(&format!("/assets/{}/original", a.id), &path).await?;
        return Ok(path);
    }
    if !small {
        let orig = c.bytes(&format!("/assets/{}/original", a.id), &[]).await?;
        if let Some(b) = tokio::task::spawn_blocking(move || files::without_location(&orig)).await? {
            return write(name, b).await;
        }
    }
    let bytes = c.bytes(&format!("/assets/{}/thumbnail", a.id), &[("size", "preview")]).await?;
    let jpg = tokio::task::spawn_blocking(move || files::as_jpeg(&bytes)).await?.ok_or_else(|| crate::api::Said::t("The picture couldn't be read"))?;
    write(format!("{}.jpg", files::split(&name).0), jpg).await
}

/// What a shared link can be told (LinkOptions.kt).
#[derive(Clone, Debug, PartialEq)]
struct LinkOptions {
    description: String,
    /// Days until it stops working; 0 for never.
    days: i32,
    password: String,
    download: bool,
    upload: bool,
    metadata: bool,
    /// Editing: leave the date it has.
    keep_expiry: bool,
}

impl LinkOptions {
    fn expires_at(&self) -> Option<String> {
        (self.days > 0).then(|| glib::DateTime::now_utc().ok()?.add_days(self.days).ok()?.format_iso8601().ok().map(|s| s.to_string())).flatten()
    }

    /// The fields for changing a link. The date is left out when it is kept; "never" is said as null.
    fn fields(&self) -> serde_json::Value {
        let mut v = json!({"description": self.description, "password": self.password, "allowDownload": self.download, "allowUpload": self.upload, "showMetadata": self.metadata});
        if !self.keep_expiry {
            v["expiresAt"] = json!(self.expires_at());
        }
        v
    }
}

/// The options of a shared link. `expiry`: the date it has now, offered as "keep".
fn link_options(win: &Window, title: &str, now: LinkOptions, uploads: bool, expiry: Option<&str>, ok: &str, then: impl Fn(LinkOptions) + 'static) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().description(t("Anyone with the link can open it, without signing in. Add a password or an end date to limit who sees it. \"Show photo details\" also shares where the photos were taken.")).build();
    let desc = adw::EntryRow::builder().title(t("Description (optional)")).text(&now.description).build();
    crate::ui::hint::fits(&desc);
    let mut names = vec![t("Never").to_string(), t("1 day").into(), t("7 days").into(), t("30 days").into(), t("90 days").into(), t("1 year").into()];
    let mut days = vec![Some(0), Some(1), Some(7), Some(30), Some(90), Some(365)];
    if let Some(e) = expiry {
        let date = glib::DateTime::from_iso8601(e, Some(&glib::TimeZone::utc())).ok().and_then(|d| d.to_local().ok()).map(|d| crate::i18n::format_date(&d, "%e %b %Y").trim().to_string());
        names.insert(0, match date {
            Some(d) => crate::i18n::f("Keep: {a0}", &[("a0", &d)]),
            None => t("Keep current date").into(),
        });
        days.insert(0, None);
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let stops = adw::ComboRow::builder().title(t("Stops working")).model(&gtk::StringList::new(&names)).build();
    let pass = adw::PasswordEntryRow::builder().title(t("Password (optional)")).text(&now.password).build();
    crate::ui::hint::fits(&pass);
    let dl = adw::SwitchRow::builder().title(t("Allow downloads")).active(now.download).build();
    let up = adw::SwitchRow::builder().title(t("Let people add photos")).active(now.upload).visible(uploads).build();
    let meta = adw::SwitchRow::builder().title(t("Show photo details")).active(now.metadata).build();
    for r in [desc.upcast_ref::<gtk::Widget>(), stops.upcast_ref(), pass.upcast_ref(), dl.upcast_ref(), up.upcast_ref(), meta.upcast_ref()] {
        g.add(r);
    }
    page.add(&g);
    let bg = adw::PreferencesGroup::new();
    let make = gtk::Button::builder().label(ok).css_classes(["suggested-action", "pill"]).build();
    bg.add(&make);
    page.add(&bg);
    let d = sheet::open(win, title, &page, 620);
    make.connect_clicked(move |_| {
        d.close();
        let day = days.get(stops.selected() as usize).copied().flatten();
        then(LinkOptions { description: desc.text().trim().to_string(), days: day.unwrap_or(0), password: pass.text().to_string(), download: dl.is_active(), upload: up.is_active(), metadata: meta.is_active(), keep_expiry: day.is_none() });
    });
}

/// Make a shared link for an album or for photos; it goes to the clipboard. `done` runs once it is asked for.
pub fn shared_link_dialog(win: &Window, client: Client, album: Option<String>, assets: Option<Vec<String>>, done: impl Fn() + 'static) {
    let now = LinkOptions { description: String::new(), days: 0, password: String::new(), download: true, upload: false, metadata: true, keep_expiry: false };
    let w = win.clone();
    link_options(win, t("Share a link"), now, album.is_some(), None, t("Create link"), move |o| {
        let (c, c2, album, assets, w2) = (client.clone(), client.clone(), album.clone(), assets.clone(), w.clone());
        run(&w, async move { c.create_shared_link(album.as_deref(), assets.as_deref(), Some(&o.description), o.expires_at().as_deref(), o.download, o.upload, o.metadata, Some(&o.password)).await }, move |link| {
            w2.widget().clipboard().set_text(&crate::ui::actions::link_url(&c2, &link.key, link.slug.as_deref()));
            w2.toast(t("Link copied"));
        });
        done();
    });
}

/// Change a link that is there. `then` runs when the server has done it.
pub fn edit_link(win: &Window, client: Client, l: &crate::api::models::SharedLink, then: impl Fn() + 'static) {
    let now = LinkOptions {
        description: l.description.clone().unwrap_or_default(),
        days: 0,
        password: l.password.clone().unwrap_or_default(),
        download: l.allow_download,
        upload: l.allow_upload,
        metadata: l.show_metadata,
        keep_expiry: l.expires_at.is_some(),
    };
    let (w, id, then) = (win.clone(), l.id.clone(), Rc::new(then));
    link_options(win, t("Link options"), now, l.album.is_some(), l.expires_at.as_deref(), t("Save"), move |o| {
        let (c, id, then) = (client.clone(), id.clone(), then.clone());
        sheet::task(&w, t("Link updated").into(), async move { c.update_shared_link(&id, o.fields()).await }, move || then());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_starts_from_the_edits_a_photo_has() {
        let e = |v: serde_json::Value| -> Vec<Edit> { serde_json::from_value(v).unwrap() };
        let size = (4000.0, 3000.0);
        // Nothing there, and what the editor makes comes back the same.
        assert_eq!(Look::read(&[], size), Some(Look::default()));
        assert!(Look::default().edits().is_empty());
        let crop = json!({"action": "crop", "parameters": {"x": 100, "y": 50, "width": 1200, "height": 777}});
        let all = e(json!([crop, {"action": "mirror", "parameters": {"axis": "horizontal"}}, {"action": "rotate", "parameters": {"angle": 90}}]));
        let mut l = Look::read(&all, size).unwrap();
        assert_eq!(l, Look { crop: Some([100.0, 50.0, 1200.0, 777.0]), flip_x: true, flip_y: false, turn: 90 });
        assert_eq!(serde_json::to_value(l.edits()).unwrap(), serde_json::to_value(&all).unwrap());
        // A second edit keeps the first ones.
        l.turn = 180;
        assert_eq!(l.edits()[0].parameters, crop["parameters"]);
        // Mirrored on its side: the original's other axis, also when it stands after the turn.
        let side = Look::read(&e(json!([{"action": "rotate", "parameters": {"angle": 90}}, {"action": "mirror", "parameters": {"axis": "horizontal"}}])), size).unwrap();
        assert_eq!((side.flip_x, side.flip_y), (false, true));
        // 4:3 on a photo on its side.
        assert_eq!(side.centred(Some(4.0 / 3.0), size), Some([875.0, 0.0, 2250.0, 3000.0]));
        assert_eq!(Look::default().centred(Some(4.0 / 3.0), size), None);
        // What it doesn't know isn't taken for "no edits".
        for v in [
            json!([{"action": "filter", "parameters": {}}]),
            json!([{"action": "rotate", "parameters": {"angle": 45}}]),
            json!([{"action": "rotate", "parameters": {}}]),
            json!([{"action": "mirror", "parameters": {"axis": "both"}}]),
            json!([{"action": "crop", "parameters": {"x": 1, "y": 1, "width": 10}}]),
            json!([{"action": "crop", "parameters": {"x": 3000, "y": 0, "width": 1200, "height": 10}}]),
            json!([{"action": "mirror", "parameters": {"axis": "vertical"}}, crop]),
        ] {
            assert_eq!(Look::read(&e(v.clone()), size), None, "{v}");
        }
        assert_eq!(Look::read(&e(json!([crop])), (0.0, 0.0)), None);
        assert!(serde_json::from_value::<crate::api::models::Edits>(json!({"assetId": "a"})).is_err());
    }

    #[test]
    fn a_crop_goes_by_the_original() {
        let a = |v: serde_json::Value, edited| original_size(&serde_json::from_value(v).unwrap(), edited);
        let exif = json!({"id": "a", "width": 10, "height": 20, "exifInfo": {"exifImageWidth": 4000, "exifImageHeight": 3000, "orientation": "6"}});
        assert_eq!(a(exif, true), Some((3000.0, 4000.0)));
        let own = json!({"id": "a", "width": 10, "height": 20});
        assert_eq!((a(own.clone(), false), a(own, true)), (Some((10.0, 20.0)), None));
    }

    #[test]
    fn a_trimmed_video_keeps_its_clock() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_714_559_400_250);
        assert_eq!(in_zone(t, 7200), "2024-05-01T12:30:00.250+02:00");
        assert_eq!(in_zone(t, -12601), "2024-05-01T07:00:00.250-03:30");
        assert_eq!(in_zone(t, 0), "2024-05-01T10:30:00.250+00:00");
        assert_eq!(in_zone(t, 99 * 3600), in_zone(t, 0));
    }

    #[test]
    fn a_link_keeps_its_date_unless_another_is_chosen() {
        let mut o = LinkOptions { description: "x".into(), days: 0, password: String::new(), download: true, upload: false, metadata: true, keep_expiry: true };
        assert!(o.fields().get("expiresAt").is_none());
        o.keep_expiry = false;
        let v = o.fields();
        assert!(v["expiresAt"].is_null() && v.as_object().unwrap().contains_key("expiresAt"));
        o.days = 7;
        assert!(o.fields()["expiresAt"].is_string());
    }
}
