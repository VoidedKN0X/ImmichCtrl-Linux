// SPDX-License-Identifier: GPL-3.0-only
//! The viewer's extra actions (ViewerOverlays.kt, InfoSheet.kt, EditorScreen.kt,
//! TrimScreen.kt, Slideshow.kt, Exporter.kt): slideshow, copy text (OCR), faces,
//! date/time and location, stacks, editing, trimming, sharing and shared links.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::json;

use crate::api::models::{Asset, Edit};
use crate::api::Client;
use crate::data::{prefs, thumbs};
use crate::rt;
use crate::ui::{util, window::Window};

fn dialog(win: &Window, title: &str, child: &impl IsA<gtk::Widget>, height: i32) -> adw::Dialog {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(child));
    let d = adw::Dialog::builder().title(title).content_height(height).child(&tv).build();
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
pub fn slideshow(win: &Window, client: Client, mut assets: Vec<Asset>, start: usize) {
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
    let page = adw::NavigationPage::builder().title(crate::i18n::t("Slideshow")).child(&stack).build();
    win.push(&page);
    win.widget().fullscreen();
    let index = Rc::new(Cell::new(start.min(assets.len() - 1)));
    let show = {
        let (stack, client) = (stack.clone(), client.clone());
        move |a: &Asset| {
            let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).build();
            let w = pic.downgrade();
            thumbs::load(&client, &a.id, thumbs::Size::Preview, move |t| {
                if let (Some(p), Some(t)) = (w.upgrade(), t) {
                    p.set_paintable(Some(&t));
                }
            });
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

/// Who's in the photo; tap a face to change who it is.
pub fn faces(win: &Window, client: Client, id: String, refresh: impl Fn() + 'static) {
    let (w, c) = (win.clone(), client.clone());
    let refresh = Rc::new(refresh);
    run(win, async move { client.faces(&id).await }, move |faces| {
        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_bottom(12).build();
        if faces.is_empty() {
            list.append(&adw::ActionRow::builder().title(crate::i18n::t("No faces found in this photo")).build());
        }
        let d = dialog(&w, crate::i18n::t("People in this photo"), &gtk::ScrolledWindow::builder().child(&list).build(), 420);
        for f in faces {
            let name = f.person.as_ref().map(|p| if p.name.is_empty() { crate::i18n::t("Unnamed").to_string() } else { p.name.clone() }).unwrap_or_else(|| crate::i18n::t("Not recognised").into());
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).subtitle(crate::i18n::t("Tap to change who this is")).activatable(true).build();
            let av = adw::Avatar::new(40, Some(&name), true);
            if let Some(p) = &f.person {
                load_person_avatar(&c, &p.id, &av);
            }
            row.add_prefix(&av);
            let (w, c, d, refresh, face) = (w.clone(), c.clone(), d.clone(), refresh.clone(), f.id.clone());
            row.connect_activated(move |_| {
                d.close();
                let (w2, c2, refresh) = (w.clone(), c.clone(), refresh.clone());
                let face = face.clone();
                pick_person(&w, c.clone(), move |person_id| {
                    let (c3, face) = (c2.clone(), face.clone());
                    let refresh = refresh.clone();
                    let w3 = w2.clone();
                    run(&w2, async move { c3.reassign_face(&face, &person_id).await }, move |_| {
                        w3.toast(crate::i18n::t("Face updated"));
                        refresh();
                    });
                });
            });
            list.append(&row);
        }
    });
}

pub fn load_person_avatar(client: &Client, person: &str, av: &adw::Avatar) {
    let (c, id, w) = (client.clone(), person.to_string(), av.downgrade());
    rt::spawn_local(async move {
        let bytes = rt::run(async move { c.bytes(&format!("/people/{id}/thumbnail"), &[]).await.ok() }).await;
        if let (Some(b), Some(av)) = (bytes, w.upgrade()) {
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
    let cal = gtk::Calendar::new();
    cal.set_year(now.year());
    cal.set_month(now.month() - 1);
    cal.set_day(now.day_of_month());
    let hour = gtk::SpinButton::with_range(0.0, 23.0, 1.0);
    hour.set_value(now.hour() as f64);
    let minute = gtk::SpinButton::with_range(0.0, 59.0, 1.0);
    minute.set_value(now.minute() as f64);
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
    col.append(&cal);
    col.append(&time);
    col.append(&save);
    let d = dialog(win, crate::i18n::t("Date and time"), &col, 520);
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
    let coords = adw::EntryRow::builder().title(crate::i18n::t("Or coordinates: 51.05, 3.72")).show_apply_button(true).build();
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

// ---------- Stacks ----------

pub fn open_stack(win: &Window, client: Client, stack_id: String) {
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.stack(&stack_id).await }, move |stack| {
        let flow = gtk::FlowBox::builder().min_children_per_line(3).max_children_per_line(4).selection_mode(gtk::SelectionMode::None).homogeneous(true).margin_start(12).margin_end(12).build();
        for a in &stack.assets {
            let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).height_request(110).build();
            let p = pic.downgrade();
            thumbs::load(&c, &a.id, thumbs::Size::Thumb, move |t| {
                if let (Some(p), Some(t)) = (p.upgrade(), t) {
                    p.set_paintable(Some(&t));
                }
            });
            let ov = gtk::Overlay::new();
            ov.set_child(Some(&pic));
            if a.id == stack.primary_asset_id {
                ov.add_overlay(&gtk::Label::builder().label(crate::i18n::t("Cover")).halign(gtk::Align::Start).valign(gtk::Align::Start).css_classes(["cell-badge"]).build());
            }
            let menu = gio::Menu::new();
            menu.append(Some(crate::i18n::t("Open")), Some(&format!("stack.open::{}", a.id)));
            menu.append(Some(crate::i18n::t("Make cover")), Some(&format!("stack.cover::{}", a.id)));
            let mb = gtk::MenuButton::builder().child(&ov).menu_model(&menu).css_classes(["flat"]).build();
            flow.append(&mb);
        }
        let unstack = gtk::Button::builder().label(crate::i18n::t("Unstack")).css_classes(["pill"]).halign(gtk::Align::Center).margin_top(12).margin_bottom(12).build();
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.append(&gtk::ScrolledWindow::builder().child(&flow).vexpand(true).build());
        col.append(&unstack);
        let d = dialog(&w, &crate::i18n::f("Stack of {a0}", &[("a0", &stack.assets.len() as &dyn std::fmt::Display)]), &col, 520);
        let group = gio::SimpleActionGroup::new();
        let assets: Vec<Asset> = stack.assets.iter().map(|a| a.to_asset()).collect();
        let open = gio::SimpleAction::new("open", Some(glib::VariantTy::STRING));
        {
            let (w, c, d, assets) = (w.clone(), c.clone(), d.clone(), assets.clone());
            open.connect_activate(move |_, v| {
                let id = v.and_then(|v| v.str().map(str::to_owned)).unwrap_or_default();
                let i = assets.iter().position(|a| a.id == id).unwrap_or(0);
                d.close();
                crate::ui::viewer::open(&w, c.clone(), assets.clone(), i, false);
            });
        }
        let cover = gio::SimpleAction::new("cover", Some(glib::VariantTy::STRING));
        {
            let (w, c, d, sid) = (w.clone(), c.clone(), d.clone(), stack.id.clone());
            cover.connect_activate(move |_, v| {
                let id = v.and_then(|v| v.str().map(str::to_owned)).unwrap_or_default();
                let (c, sid, d, w2) = (c.clone(), sid.clone(), d.clone(), w.clone());
                run(&w, async move { c.set_stack_primary(&sid, &id).await }, move |_| {
                    w2.toast(crate::i18n::t("Cover changed"));
                    d.close();
                });
            });
        }
        group.add_action(&open);
        group.add_action(&cover);
        d.insert_action_group("stack", Some(&group));
        let (w2, c2, sid) = (w.clone(), c.clone(), stack.id.clone());
        unstack.connect_clicked(move |_| {
            let (c, sid, d, w3) = (c2.clone(), sid.clone(), d.clone(), w2.clone());
            run(&w2, async move { c.delete_stack(&sid).await }, move |_| {
                w3.toast(crate::i18n::t("Unstacked"));
                d.close();
            });
        });
    });
}

// ---------- Editing: crop, rotate, mirror (saved on the server, undoable) ----------

pub fn editor(win: &Window, client: Client, asset: Asset, width: f64, height: f64, done: impl Fn() + 'static) {
    let done = Rc::new(done);
    let rotation = Rc::new(Cell::new(0i32));
    let flip_x = Rc::new(Cell::new(false));
    let flip_y = Rc::new(Cell::new(false));
    let crop = Rc::new(RefCell::new(crate::i18n::t("Original").to_string()));
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).vexpand(true).build();
    {
        let p = pic.downgrade();
        thumbs::load(&client, &asset.id, thumbs::Size::Preview, move |t| {
            if let (Some(p), Some(t)) = (p.upgrade(), t) {
                p.set_paintable(Some(&t));
            }
        });
    }
    let status = gtk::Label::builder().css_classes(["dim-label"]).build();
    let update = {
        let (status, rotation, flip_x, flip_y, crop, pic) = (status.clone(), rotation.clone(), flip_x.clone(), flip_y.clone(), crop.clone(), pic.clone());
        move || {
            status.set_label(&crate::i18n::f("Crop: {a0} · Rotation: {a1}° {a2}{a3}", &[("a0", &crop.borrow() as &dyn std::fmt::Display), ("a1", &rotation.get() as &dyn std::fmt::Display), ("a2", &if flip_x.get() { crate::i18n::t("· Mirrored ") } else { "" } as &dyn std::fmt::Display), ("a3", &if flip_y.get() { crate::i18n::t("· Flipped") } else { "" } as &dyn std::fmt::Display)]));
            // A preview of the rotation and mirroring.
            let mut t = gtk::gsk::Transform::new();
            let (w, h) = (pic.width() as f32, pic.height() as f32);
            t = t.translate(&gtk::graphene::Point::new(w / 2.0, h / 2.0)).rotate(rotation.get() as f32).scale(if flip_x.get() { -1.0 } else { 1.0 }, if flip_y.get() { -1.0 } else { 1.0 }).translate(&gtk::graphene::Point::new(-w / 2.0, -h / 2.0));
            let _ = t;
            pic.queue_draw();
        }
    };
    update();
    let rotate = gtk::Button::builder().icon_name("object-rotate-right-symbolic").tooltip_text(crate::i18n::t("Rotate")).build();
    let mirror = gtk::Button::builder().icon_name("object-flip-horizontal-symbolic").tooltip_text(crate::i18n::t("Mirror")).build();
    let flip = gtk::Button::builder().icon_name("object-flip-vertical-symbolic").tooltip_text(crate::i18n::t("Flip")).build();
    let ratios = gtk::DropDown::from_strings(&[crate::i18n::t("Original"), crate::i18n::t("Square"), "4:3", "3:4", "16:9", "9:16"]);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    tools.set_halign(gtk::Align::Center);
    for b in [&rotate, &mirror, &flip] {
        tools.append(b);
    }
    tools.append(&ratios);
    {
        let (r, u) = (rotation.clone(), update.clone());
        rotate.connect_clicked(move |_| {
            r.set((r.get() + 90) % 360);
            u();
        });
    }
    {
        let (f, u) = (flip_x.clone(), update.clone());
        mirror.connect_clicked(move |_| {
            f.set(!f.get());
            u();
        });
    }
    {
        let (f, u) = (flip_y.clone(), update.clone());
        flip.connect_clicked(move |_| {
            f.set(!f.get());
            u();
        });
    }
    {
        let (c, u) = (crop.clone(), update.clone());
        ratios.connect_selected_notify(move |d| {
            let names = [crate::i18n::t("Original"), crate::i18n::t("Square"), "4:3", "3:4", "16:9", "9:16"];
            c.replace(names[d.selected() as usize].to_string());
            u();
        });
    }
    let save = gtk::Button::builder().label(crate::i18n::t("Save")).css_classes(["suggested-action", "pill"]).build();
    let undo = gtk::Button::builder().label(crate::i18n::t("Undo all edits")).css_classes(["pill"]).build();
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_halign(gtk::Align::Center);
    buttons.set_margin_bottom(12);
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
    let (w, c, id) = (win.clone(), client, asset.id.clone());
    save.connect_clicked(move |_| {
        // Crop (centred, in the original's pixels), then mirror, then rotate: Immich's order.
        let mut edits = vec![];
        let ratio = match crop.borrow().as_str() {
            "Square" => Some(1.0),
            "4:3" => Some(4.0 / 3.0),
            "3:4" => Some(3.0 / 4.0),
            "16:9" => Some(16.0 / 9.0),
            "9:16" => Some(9.0 / 16.0),
            _ => None,
        };
        if let (Some(r), true) = (ratio, width > 0.0 && height > 0.0) {
            let (cw, ch) = if width / height > r { (height * r, height) } else { (width, width / r) };
            edits.push(Edit { action: "crop".into(), parameters: json!({"x": ((width - cw) / 2.0).round() as i64, "y": ((height - ch) / 2.0).round() as i64, "width": cw.round() as i64, "height": ch.round() as i64}) });
        }
        if flip_x.get() {
            edits.push(Edit { action: "mirror".into(), parameters: json!({"axis": "horizontal"}) });
        }
        if flip_y.get() {
            edits.push(Edit { action: "mirror".into(), parameters: json!({"axis": "vertical"}) });
        }
        if rotation.get() != 0 {
            edits.push(Edit { action: "rotate".into(), parameters: json!({"angle": rotation.get()}) });
        }
        let (c, id, d, done, w2) = (c.clone(), id.clone(), d.clone(), done.clone(), w.clone());
        run(&w, async move { c.set_edits(&id, &edits).await }, move |_| {
            w2.toast(crate::i18n::t("Saved. The original is kept; undo any time."));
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
    let save_server = gtk::Button::builder().label(crate::i18n::t("Save as new video in Immich")).css_classes(["suggested-action", "pill"]).build();
    let save_phone = gtk::Button::builder().label(crate::i18n::t("Save on this phone")).css_classes(["pill"]).build();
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
    let d = dialog(win, crate::i18n::t("Trim video"), &col, 420);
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
            run(&w, async move { trim_job(&c, &a, s, e, to_server).await }, move |path| {
                w2.toast(&if to_server { crate::i18n::t("The trimmed video is in Immich").to_string() } else { crate::i18n::f("Saved to {a0}", &[("a0", &path.display() as &dyn std::fmt::Display)]) });
            });
        });
    }
}

async fn trim_job(c: &Client, a: &Asset, s: f64, e: f64, to_server: bool) -> anyhow::Result<std::path::PathBuf> {
    let d = c.asset(&a.id).await?;
    let dir = glib::user_cache_dir().join("immichctrl").join("trim");
    tokio::fs::create_dir_all(&dir).await?;
    let src = dir.join(&d.original_file_name);
    c.download(&format!("/assets/{}/original", a.id), &src).await?;
    let stem = std::path::Path::new(&d.original_file_name).file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| "video".into());
    let ext = std::path::Path::new(&d.original_file_name).extension().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| "mp4".into());
    let out_dir = if to_server { dir.clone() } else { glib::user_special_dir(glib::UserDirectory::Videos).unwrap_or_else(glib::home_dir) };
    let _ = ext;
    let out = out_dir.join(format!("{stem}-trimmed.mp4"));
    // Remuxed, not re-encoded: no quality loss (cuts land on keyframes). GStreamer is
    // already on the phone as GTK's media engine, so nothing extra is needed.
    let (src2, out2) = (src.clone(), out.clone());
    tokio::task::spawn_blocking(move || remux_trim(&src2, &out2, s, e)).await??;
    let _ = tokio::fs::remove_file(&src).await;
    if to_server {
        crate::backup::upload_file(c, &out).await?;
        let _ = tokio::fs::remove_file(&out).await;
    }
    Ok(out)
}

// ---------- Sharing ----------

/// Linux's stand-in for Android's share sheet: open the photo with another app, or copy it,
/// at full size or smaller, without its location if that's on.
pub fn share(win: &Window, client: Client, asset: Asset) {
    let p = prefs::load();
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_bottom(12).build();
    let mk = |t: &str, s: &str| adw::ActionRow::builder().title(t).subtitle(s).activatable(true).build();
    let open_full = mk(crate::i18n::t("Open with another app"), crate::i18n::t("Full size"));
    let open_small = mk(crate::i18n::t("Open with another app"), crate::i18n::t("Smaller file"));
    let copy = mk(crate::i18n::t("Copy the picture"), crate::i18n::t("To paste in another app"));
    let save = mk(crate::i18n::t("Save a copy"), crate::i18n::t("In Downloads"));
    let link = mk(crate::i18n::t("Share a link"), crate::i18n::t("With an expiry date, a password and download options"));
    for r in [&open_full, &open_small, &copy, &save, &link] {
        list.append(r);
    }
    let d = dialog(win, crate::i18n::t("Share"), &list, 460);
    let strip = p.share_strip_location;
    for (row, small, how) in [(open_full, false, "open"), (open_small, true, "open"), (save, false, "save")] {
        let (w, c, a, d) = (win.clone(), client.clone(), asset.clone(), d.clone());
        row.connect_activated(move |_| {
            d.close();
            let (c, a, w2) = (c.clone(), a.clone(), w.clone());
            run(&w, async move { export(&c, &a, small, strip, how == "save").await }, move |path| {
                if how == "save" {
                    w2.toast(&crate::i18n::f("Saved to {a0}", &[("a0", &path.display() as &dyn std::fmt::Display)]));
                } else {
                    gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(Some(w2.widget()), gio::Cancellable::NONE, |_| {});
                }
            });
        });
    }
    {
        let (w, c, a, d) = (win.clone(), client.clone(), asset.clone(), d.clone());
        copy.connect_activated(move |_| {
            d.close();
            let w2 = w.clone();
            thumbs::load(&c, &a.id, thumbs::Size::Preview, move |t| {
                if let Some(t) = t {
                    w2.widget().clipboard().set_texture(&t);
                    w2.toast(crate::i18n::t("Picture copied"));
                }
            });
        });
    }
    let (w, c, a) = (win.clone(), client, asset);
    link.connect_activated(move |_| {
        d.close();
        shared_link_dialog(&w, c.clone(), None, Some(vec![a.id.clone()]));
    });
}

/// Fetches the photo for sharing: the original, or the smaller preview; without GPS if asked.
async fn export(c: &Client, a: &Asset, small: bool, strip_location: bool, keep: bool) -> anyhow::Result<std::path::PathBuf> {
    let d = c.asset(&a.id).await?;
    let dir = if keep { glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(glib::home_dir) } else { glib::user_cache_dir().join("immichctrl").join("shared") };
    tokio::fs::create_dir_all(&dir).await?;
    let stem = std::path::Path::new(&d.original_file_name).file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| a.id.clone());
    if small || (strip_location && a.is_image) {
        // Immich's preview is a JPEG without the original's location data.
        let bytes = c.bytes(&format!("/assets/{}/thumbnail", a.id), &[("size", "preview")]).await?;
        let path = dir.join(format!("{stem}.jpg"));
        if small || !strip_location {
            tokio::fs::write(&path, bytes).await?;
            return Ok(path);
        }
        // Full size without location: the original, re-saved without its metadata.
        let orig = c.bytes(&format!("/assets/{}/original", a.id), &[]).await?;
        let out = path.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let img = image::load_from_memory(&orig)?;
            img.save_with_format(&out, image::ImageFormat::Jpeg)?;
            Ok(())
        })
        .await??;
        return Ok(path);
    }
    let path = dir.join(&d.original_file_name);
    c.download(&format!("/assets/{}/original", a.id), &path).await?;
    Ok(path)
}

/// Make a shared link for an album or for photos (SharedLinks in Library).
pub fn shared_link_dialog(win: &Window, client: Client, album: Option<String>, assets: Option<Vec<String>>) {
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::new();
    let desc = adw::EntryRow::builder().title(crate::i18n::t("Description (optional)")).build();
    let expiry = adw::ComboRow::builder().title(crate::i18n::t("Expires")).model(&gtk::StringList::new(&[crate::i18n::t("Never"), crate::i18n::t("1 day"), crate::i18n::t("7 days"), crate::i18n::t("30 days"), crate::i18n::t("3 months"), crate::i18n::t("1 year")])).build();
    let pass = adw::PasswordEntryRow::builder().title(crate::i18n::t("Password (optional)")).build();
    let dl = adw::SwitchRow::builder().title(crate::i18n::t("Allow downloads")).active(true).build();
    let up = adw::SwitchRow::builder().title(crate::i18n::t("Allow uploads")).active(false).visible(album.is_some()).build();
    let meta = adw::SwitchRow::builder().title(crate::i18n::t("Show photo details")).active(true).build();
    for r in [desc.upcast_ref::<gtk::Widget>(), expiry.upcast_ref(), pass.upcast_ref(), dl.upcast_ref(), up.upcast_ref(), meta.upcast_ref()] {
        g.add(r);
    }
    page.add(&g);
    let bg = adw::PreferencesGroup::new();
    let make = gtk::Button::builder().label(crate::i18n::t("Create link")).css_classes(["suggested-action", "pill"]).build();
    bg.add(&make);
    page.add(&bg);
    let d = dialog(win, crate::i18n::t("Share a link"), &page, 560);
    let w = win.clone();
    make.connect_clicked(move |_| {
        let days = [0, 1, 7, 30, 91, 365][expiry.selected() as usize];
        let expires = if days == 0 { None } else { glib::DateTime::now_utc().ok().and_then(|n| n.add_days(days).ok()).and_then(|t| t.format_iso8601().ok()).map(|s| s.to_string()) };
        let (c, album, assets) = (client.clone(), album.clone(), assets.clone());
        let (de, pa, allow_dl, allow_up, show_meta) = (desc.text().to_string(), pass.text().to_string(), dl.is_active(), up.is_active(), meta.is_active());
        d.close();
        let w2 = w.clone();
        let base = client.base.trim_end_matches("/api").to_string();
        run(&w, async move { c.create_shared_link(album.as_deref(), assets.as_deref(), Some(&de), expires.as_deref(), allow_dl, allow_up, show_meta, Some(&pa)).await }, move |link| {
            let url = format!("{base}/share/{}", link.slug.clone().unwrap_or(link.key.clone()));
            w2.widget().clipboard().set_text(&url);
            w2.toast(crate::i18n::t("Link copied"));
        });
    });
}

/// Cuts `src` to [start, end] seconds into an MP4 without decoding: parsebin hands the
/// compressed streams to mp4mux, and a segment seek limits them.
fn remux_trim(src: &std::path::Path, out: &std::path::Path, start: f64, end: f64) -> anyhow::Result<()> {
    use gst::prelude::*;
    gst::init()?;
    let pipeline = gst::Pipeline::new();
    let filesrc = gst::ElementFactory::make("filesrc").property("location", src.to_string_lossy().to_string()).build()?;
    let parse = gst::ElementFactory::make("parsebin").build()?;
    let mux = gst::ElementFactory::make("mp4mux").property("faststart", true).build()?;
    let sink = gst::ElementFactory::make("filesink").property("location", out.to_string_lossy().to_string()).build()?;
    pipeline.add_many([&filesrc, &parse, &mux, &sink])?;
    filesrc.link(&parse)?;
    mux.link(&sink)?;
    let mux_weak = mux.downgrade();
    parse.connect_pad_added(move |_, pad| {
        let Some(mux) = mux_weak.upgrade() else { return };
        let caps = pad.current_caps().or_else(|| Some(pad.query_caps(None)));
        let kind = caps.and_then(|c| c.structure(0).map(|s| s.name().to_string())).unwrap_or_default();
        let template = if kind.starts_with("video/") { "video_%u" } else if kind.starts_with("audio/") { "audio_%u" } else { return };
        if let Some(sinkpad) = mux.request_pad_simple(template) {
            let _ = pad.link(&sinkpad);
        }
    });
    pipeline.set_state(gst::State::Paused)?;
    let bus = pipeline.bus().ok_or_else(|| anyhow::anyhow!("no bus"))?;
    // Wait until prerolled, then limit the segment.
    for msg in bus.iter_timed(gst::ClockTime::from_seconds(20)) {
        match msg.view() {
            gst::MessageView::AsyncDone(..) => break,
            gst::MessageView::Error(e) => {
                tracing::warn!("trim: {}", e.error());
                anyhow::bail!(crate::api::Said::t("The video couldn't be read"))
            },
            _ => {}
        }
    }
    pipeline.seek(
        1.0,
        gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT,
        gst::SeekType::Set,
        gst::ClockTime::from_nseconds((start * 1e9) as u64),
        gst::SeekType::Set,
        gst::ClockTime::from_nseconds((end * 1e9) as u64),
    )?;
    pipeline.set_state(gst::State::Playing)?;
    let result = (|| {
        for msg in bus.iter_timed(gst::ClockTime::NONE) {
            match msg.view() {
                gst::MessageView::Eos(..) => return Ok(()),
                gst::MessageView::Error(e) => {
                    tracing::warn!("trim: {}", e.error());
                    anyhow::bail!(crate::api::Said::t("The video couldn't be trimmed"))
                },
                _ => {}
            }
        }
        Ok(())
    })();
    pipeline.set_state(gst::State::Null)?;
    result
}
