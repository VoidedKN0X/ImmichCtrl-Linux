// SPDX-License-Identifier: GPL-3.0-only
//! Everything Immich knows about a photo (InfoSheet.kt), with the description and the stars changeable
//! by the owner.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serde_json::{json, Value};

use crate::api::models::{Album, Asset, AssetDto, Exif};
use crate::api::Client;
use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::{actions, sheet, util, viewer_extra, window::Window};

/// The time on the clock where it was taken: `localDateTime` is that time, written as if it were UTC.
fn clock(iso: &str) -> Option<glib::DateTime> {
    glib::DateTime::from_iso8601(iso, Some(&glib::TimeZone::utc())).ok()
}

/// What Immich wants for `stars` (0 = none): nothing at all since version 3, 0 before.
fn rating(stars: u32, major: u32) -> Value {
    match stars {
        0 if major >= 3 => Value::Null,
        n => json!(n),
    }
}

fn place_of(e: &Exif) -> String {
    [&e.city, &e.state, &e.country].into_iter().flatten().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(", ")
}

fn camera_of(e: &Exif) -> Option<(String, String)> {
    let name = [&e.make, &e.model].into_iter().flatten().cloned().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return None;
    }
    let bits: Vec<String> = [
        e.lens_model.clone(),
        e.f_number.map(|v| format!("ƒ/{v:.1}")),
        e.exposure_time.as_ref().map(|v| format!("{v}s")),
        e.focal_length.map(|v| format!("{v:.0} mm")),
        e.iso.map(|v| f("ISO {iso}", &[("iso", &v)])),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some((name, bits.join("  ·  ")))
}

fn file_of(e: &Exif) -> String {
    let mut bits = vec![];
    if let Some(b) = e.file_size_in_byte {
        bits.push(util::bytes(b));
    }
    if let (Some(w), Some(h)) = (e.exif_image_width, e.exif_image_height) {
        bits.push(format!("{w} × {h}"));
        bits.push(format!("{:.1} MP", (w * h) as f64 / 1e6));
    }
    bits.join("  ·  ")
}

fn row(list: &gtk::ListBox, icon: &str, title: &str, sub: &str) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).subtitle(glib::markup_escape_text(sub)).build();
    r.add_prefix(&util::row_tile(icon));
    list.append(&r);
    r
}

fn section(col: &gtk::Box, title: &str) -> adw::WrapBox {
    col.append(&gtk::Label::builder().label(title).xalign(0.0).css_classes(["heading", "dim-label"]).margin_start(20).margin_end(20).margin_top(4).build());
    let w = adw::WrapBox::builder().child_spacing(8).line_spacing(8).margin_start(20).margin_end(20).build();
    col.append(&w);
    w
}

fn chip(icon: &str, label: &str) -> gtk::Button {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    b.append(&gtk::Image::from_icon_name(icon));
    b.append(&gtk::Label::builder().label(label).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(28).build());
    gtk::Button::builder().child(&b).css_classes(["pill", "chip"]).build()
}

/// What the page that opened the details does when something is changed there.
pub struct Then {
    pub date: Rc<dyn Fn()>,
    pub location: Rc<dyn Fn()>,
}

pub fn open(win: &Window, client: Client, asset: &Asset, then: Then) {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 12);
    col.set_margin_bottom(20);
    let d = sheet::open(win, t("Details"), &sheet::scrolling(&col), 0);
    if let Some(path) = &asset.local {
        return local(&col, asset, path);
    }
    let spin = adw::Spinner::builder().height_request(48).margin_top(40).margin_bottom(40).build();
    col.append(&spin);
    let (win, asset) = (win.clone(), asset.clone());
    rt::spawn_local(async move {
        let (c, id) = (client.clone(), asset.id.clone());
        let (got, albums) = rt::run(async move { tokio::join!(c.asset(&id), c.albums_with(&id)) }).await;
        col.remove(&spin);
        match got {
            Ok(x) => fill(&win, &client, &col, &d, x, albums.unwrap_or_default(), then),
            Err(e) => col.append(&adw::StatusPage::builder().icon_name("dialog-warning-symbolic").description(glib::markup_escape_text(&util::humanize(&e))).css_classes(["compact"]).build()),
        }
    });
}

/// A photo that is only on this phone.
fn local(col: &gtk::Box, a: &Asset, path: &str) {
    col.append(&gtk::Label::builder().label(t("Only on this phone, not backed up")).wrap(true).css_classes(["dim-label"]).margin_start(20).margin_end(20).build());
    let list = sheet::list();
    if let Some(when) = clock(&a.created).and_then(|d| d.to_local().ok()) {
        row(&list, "x-office-calendar-symbolic", crate::i18n::format_date(&when, "%A %e %B %Y").trim(), &crate::i18n::format_date(&when, "%H:%M"));
    }
    let p = std::path::Path::new(path);
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| t("Photo").into());
    row(&list, "image-x-generic-symbolic", &name, &std::fs::metadata(p).map(|m| util::bytes(m.len() as i64)).unwrap_or_default());
    col.append(&list);
}

fn fill(win: &Window, client: &Client, col: &gtk::Box, d: &adw::Dialog, x: AssetDto, albums: Vec<Album>, then: Then) {
    let me = win.account().map(|a| a.user_id).unwrap_or_default();
    let mine = x.owner_id == me;
    let edit = mine && !crate::data::prefs::load().read_only;
    let e = x.exif_info.clone().unwrap_or_default();
    let said = e.description.clone().unwrap_or_default();
    // Closes the details, then goes somewhere.
    let go = |f: Rc<dyn Fn()>| {
        let d = d.downgrade();
        move || {
            if let Some(d) = d.upgrade() {
                d.close();
            }
            f();
        }
    };
    if !mine {
        if let Some(o) = &x.owner {
            col.append(&gtk::Label::builder().label(f("Shared by {a0}", &[("a0", &o.name)])).wrap(true).css_classes(["dim-label"]).margin_start(20).margin_end(20).build());
        }
    }
    if edit {
        description(win, client, col, &x.id, &said);
        stars(win, client, col, &x.id, e.rating.unwrap_or(0.0).clamp(0.0, 5.0) as u32);
    } else if !said.trim().is_empty() {
        col.append(&gtk::Label::builder().label(&said).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).selectable(true).margin_start(20).margin_end(20).build());
    }

    let list = sheet::list();
    list.set_margin_bottom(0);
    if let Some(when) = clock(&x.local_date_time) {
        let mut sub = crate::i18n::format_date(&when, "%H:%M");
        if let Some(z) = e.time_zone.as_ref().filter(|z| !z.is_empty()) {
            sub = format!("{sub}  ·  {z}");
        }
        if edit {
            sub = format!("{sub}  ·  {}", t("Tap to change"));
        }
        let r = row(&list, "x-office-calendar-symbolic", crate::i18n::format_date(&when, "%A %e %B %Y").trim(), &sub);
        if edit {
            r.set_activatable(true);
            let go = go(then.date.clone());
            r.connect_activated(move |_| go());
        }
    }
    row(&list, "image-x-generic-symbolic", &x.original_file_name, &file_of(&e));
    if let Some((name, sub)) = camera_of(&e) {
        row(&list, "camera-photo-symbolic", &name, &sub);
    }
    let at = e.latitude.zip(e.longitude);
    match at {
        None if edit => {
            let r = row(&list, "mark-location-symbolic", t("No location"), t("Tap to add one"));
            r.set_activatable(true);
            let go = go(then.location.clone());
            r.connect_activated(move |_| go());
        }
        None => {
            let p = place_of(&e);
            if !p.is_empty() {
                row(&list, "mark-location-symbolic", &p, "");
            }
        }
        Some((lat, lon)) => {
            let p = place_of(&e);
            let sub = f("{a0}, {a1}  ·  Open in maps", &[("a0", &format!("{lat:.5}")), ("a1", &format!("{lon:.5}"))]);
            let r = row(&list, "mark-location-symbolic", if p.is_empty() { t("Location") } else { &p }, &sub);
            r.set_activatable(true);
            let w = win.clone();
            r.connect_activated(move |_| {
                let w2 = w.clone();
                crate::data::away::expect_return();
                gtk::UriLauncher::new(&format!("geo:{lat},{lon}?q={lat},{lon}")).launch(Some(w.widget()), gtk::gio::Cancellable::NONE, move |r| {
                    if r.is_err() {
                        w2.toast(t("No maps app on this phone can open it"));
                    }
                });
            });
            if edit {
                let r = row(&list, "document-edit-symbolic", t("Change location"), "");
                r.set_activatable(true);
                let go = go(then.location.clone());
                r.connect_activated(move |_| go());
            }
        }
    }
    col.append(&list);
    #[cfg(feature = "maps")]
    let maps = crate::data::prefs::load();
    #[cfg(feature = "maps")]
    if let (Some((lat, lon)), true) = (at, maps.show_maps && maps.mini_map) {
        if let Some(m) = mini_map(lat, lon) {
            col.append(&m);
        }
    }

    let people: Vec<_> = x.people.clone().unwrap_or_default().into_iter().filter(|p| !p.is_hidden).collect();
    if !people.is_empty() {
        let w = section(col, t("People"));
        for p in people {
            let name = if p.name.is_empty() { t("Unnamed").to_string() } else { p.name.clone() };
            let av = adw::Avatar::new(56, Some(&name), true);
            viewer_extra::load_person_avatar(client, &p.id, &av);
            let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
            b.append(&av);
            b.append(&gtk::Label::builder().label(&name).ellipsize(gtk::pango::EllipsizeMode::End).width_chars(8).max_width_chars(8).css_classes(["caption"]).build());
            let b = gtk::Button::builder().child(&b).css_classes(["flat"]).tooltip_text(&name).build();
            let (win, c) = (win.clone(), client.clone());
            let go = go(Rc::new(move || crate::ui::collections::person_page(&win, c.clone(), p.id.clone(), p.name.clone())));
            b.connect_clicked(move |_| go());
            w.append(&b);
        }
    }
    if !albums.is_empty() {
        let w = section(col, t("In albums"));
        for a in albums {
            let b = chip("folder-pictures-symbolic", &a.album_name);
            let (win, c) = (win.clone(), client.clone());
            let go = go(Rc::new(move || crate::ui::album::open(&win, c.clone(), a.id.clone(), a.album_name.clone())));
            b.connect_clicked(move |_| go());
            w.append(&b);
        }
    }
    let tags = x.tags.clone().unwrap_or_default();
    if !tags.is_empty() {
        let w = section(col, t("Tags"));
        for g in tags {
            let b = chip("tag-symbolic", &g.value);
            let (win, c) = (win.clone(), client.clone());
            let go = go(Rc::new(move || crate::ui::collections::tag_page(&win, c.clone(), g.id.clone(), g.value.clone())));
            b.connect_clicked(move |_| go());
            w.append(&b);
        }
    }
    if x.owner.is_some() || !mine {
        let list = sheet::list();
        list.set_margin_bottom(0);
        let o = x.owner.clone().unwrap_or_default();
        let name = if mine { t("You").to_string() } else if o.name.is_empty() { t("Someone else").to_string() } else { o.name };
        let sub = if mine || o.email.is_empty() { t("Owner").to_string() } else { format!("{}  ·  {}", t("Owner"), o.email) };
        row(&list, "avatar-default-symbolic", &name, &sub);
        col.append(&list);
    }
}

fn description(win: &Window, client: &Client, col: &gtk::Box, id: &str, said: &str) {
    let view = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).left_margin(12).right_margin(12).top_margin(10).bottom_margin(10).css_classes(["note-field"]).build();
    view.update_property(&[gtk::accessible::Property::Label(t("Description"))]);
    view.buffer().set_text(said);
    let hint = gtk::Label::builder().label(t("Description")).css_classes(["dim-label"]).halign(gtk::Align::Start).valign(gtk::Align::Start).margin_start(12).margin_top(10).can_target(false).visible(said.is_empty()).build();
    let o = gtk::Overlay::builder().child(&view).margin_start(16).margin_end(16).build();
    o.add_overlay(&hint);
    col.append(&o);
    let save = gtk::Button::builder().label(t("Save")).css_classes(["pill", "suggested-action"]).halign(gtk::Align::End).margin_end(16).visible(false).build();
    col.append(&save);
    let now = Rc::new(RefCell::new(said.to_string()));
    let text = |b: &gtk::TextBuffer| b.text(&b.start_iter(), &b.end_iter(), false).to_string();
    {
        let (now, save) = (now.clone(), save.clone());
        view.buffer().connect_changed(move |b| {
            let s = text(b);
            hint.set_visible(s.is_empty());
            save.set_visible(s != *now.borrow());
        });
    }
    let (w, c, id, b) = (win.clone(), client.clone(), id.to_string(), view.buffer());
    save.connect_clicked(move |save| {
        let (c, id, s) = (c.clone(), id.clone(), text(&b));
        let (now, save, s2, b) = (now.clone(), save.clone(), s.clone(), b.clone());
        sheet::task(&w, t("Description saved").into(), async move { c.update_asset(&id, json!({"description": s})).await }, move || {
            save.set_visible(text(&b) != s2);
            now.replace(s2);
        });
    });
}

fn stars(win: &Window, client: &Client, col: &gtk::Box, id: &str, now: u32) {
    let line = gtk::Box::builder().margin_start(12).margin_end(12).build();
    let now = Rc::new(Cell::new(now));
    let buttons: Rc<Vec<gtk::Button>> = Rc::new((1..=5usize).map(|i| gtk::Button::builder().css_classes(["flat", "circular", "star"]).tooltip_text(plural("{a0} star", "{a0} stars", i)).build()).collect());
    let show = {
        let (buttons, now) = (buttons.clone(), now.clone());
        Rc::new(move || {
            for (i, b) in buttons.iter().enumerate() {
                b.set_icon_name(if (i as u32) < now.get() { "starred-symbolic" } else { "non-starred-symbolic" });
            }
        })
    };
    show();
    for (i, b) in buttons.iter().enumerate() {
        line.append(b);
        let (w, c, id, now, show) = (win.clone(), client.clone(), id.to_string(), now.clone(), show.clone());
        b.connect_clicked(move |_| {
            let before = now.get();
            // The same star again: none.
            let next = if before == i as u32 + 1 { 0 } else { i as u32 + 1 };
            now.set(next);
            show();
            let (c, id, now, show, w) = (c.clone(), id.clone(), now.clone(), show.clone(), w.clone());
            let v = rating(next, actions::server().major);
            rt::spawn_local(async move {
                if let Err(e) = rt::run(async move { c.update_asset(&id, json!({"rating": v})).await }).await {
                    now.set(before);
                    show();
                    w.toast(&util::humanize(&e));
                }
            });
        });
    }
    col.append(&line);
}

/// A small map of where it was taken ("Map in photo details"); a picture, not to be moved (as on Android).
#[cfg(feature = "maps")]
fn mini_map(lat: f64, lon: f64) -> Option<gtk::Widget> {
    use shumate::prelude::*;
    // OpenStreetMap as libshumate has it, but with a folder of its own for the tiles it keeps (its name comes
    // from the address, and what is after the # isn't sent): they say where photos were taken, and go
    // when the account signs out.
    let server = crate::hook!("IMMICHCTRL_TEST_TILES").unwrap_or_else(|_| "https://tile.openstreetmap.org".into());
    let url = format!("{server}/{{z}}/{{x}}/{{y}}.png#{}", crate::data::kept::MAP_TILES);
    let source = shumate::RasterRenderer::new_full_from_url("immichctrl-osm", "OpenStreetMap Mapnik", "© OpenStreetMap contributors", "https://www.openstreetmap.org/copyright", 0, 19, 256, shumate::MapProjection::Mercator, &url);
    let map = shumate::SimpleMap::builder().height_request(160).show_zoom_buttons(false).can_target(false).can_focus(false).margin_start(16).margin_end(16).overflow(gtk::Overflow::Hidden).css_classes(["card"]).build();
    map.set_map_source(Some(&source));
    if let Some(vp) = map.viewport() {
        vp.set_zoom_level(13.0);
        let layer = shumate::MarkerLayer::new(&vp);
        let marker = shumate::Marker::new();
        marker.set_child(Some(&gtk::Image::from_icon_name("mark-location-symbolic")));
        marker.set_location(lat, lon);
        layer.add_marker(&marker);
        map.add_overlay_layer(&layer);
    }
    if let Some(inner) = map.map() {
        inner.center_on(lat, lon);
    }
    Some(map.upcast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_stars_is_said_the_way_the_server_wants() {
        assert_eq!(rating(0, 3), Value::Null);
        assert_eq!(rating(0, 2), json!(0));
        assert_eq!(rating(4, 3), json!(4));
    }

    #[test]
    fn rows_leave_out_what_is_not_known() {
        let mut e = Exif::default();
        assert_eq!(camera_of(&e), None);
        assert_eq!(file_of(&e), "");
        e.model = Some("Cam 1".into());
        e.f_number = Some(1.8);
        assert_eq!(camera_of(&e), Some(("Cam 1".into(), "ƒ/1.8".into())));
        e.city = Some("Ghent".into());
        e.country = Some("Belgium".into());
        assert_eq!(place_of(&e), "Ghent, Belgium");
    }
}
