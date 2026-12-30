// SPDX-License-Identifier: GPL-3.0-only
//! The Search tab (SearchScreen.kt, SearchFilters.kt): smart search ("dog on a beach"),
//! file name, description and text in photos, with filters for people, place, camera,
//! date range, type, favourites, archived and photos not in any album.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use serde_json::{json, Value};

use crate::api::calls::TimelineQuery;
use crate::api::Client;
use crate::rt;
use crate::ui::{collections, grid, library, viewer_extra, window::Window};

#[derive(Clone, Default)]
struct Filters {
    people: Vec<(String, String)>,
    country: Option<String>,
    city: Option<String>,
    make: Option<String>,
    model: Option<String>,
    lens: Option<String>,
    /// Id and name; a photo has all of them.
    tags: Vec<(String, String)>,
    /// 1 to 5 stars.
    rating: Option<u32>,
    after: Option<String>,
    before: Option<String>,
    kind: Option<&'static str>,
    favourites: bool,
    archived: bool,
    not_in_album: bool,
    oldest_first: bool,
}

impl Filters {
    fn apply(&self, body: &mut Value, smart: bool) {
        // Smart search is ordered by how well photos match, so only the others can be sorted.
        if !smart {
            body["order"] = json!(if self.oldest_first { "asc" } else { "desc" });
        }
        if !self.people.is_empty() {
            body["personIds"] = json!(self.people.iter().map(|p| p.0.clone()).collect::<Vec<_>>());
        }
        for (k, v) in [("country", &self.country), ("city", &self.city), ("make", &self.make), ("model", &self.model), ("lensModel", &self.lens), ("takenAfter", &self.after), ("takenBefore", &self.before)] {
            if let Some(v) = v {
                body[k] = json!(v);
            }
        }
        if !self.tags.is_empty() {
            body["tagIds"] = json!(self.tags.iter().map(|t| &t.0).collect::<Vec<_>>());
        }
        if let Some(n) = self.rating {
            body["rating"] = json!(n);
        }
        if let Some(k) = self.kind {
            body["type"] = json!(k);
        }
        if self.favourites {
            body["isFavorite"] = json!(true);
        }
        if !self.archived {
            body["visibility"] = json!("timeline");
        }
        if self.not_in_album {
            body["isNotInAlbum"] = json!(true);
        }
    }

    fn summary(&self) -> String {
        let mut v: Vec<String> = self.people.iter().map(|p| p.1.clone()).collect();
        v.extend([&self.city, &self.country, &self.make, &self.model, &self.lens].into_iter().flatten().cloned());
        v.extend(self.tags.iter().map(|t| t.1.clone()));
        if let Some(n) = self.rating {
            v.push(stars(n));
        }
        if self.after.is_some() || self.before.is_some() {
            v.push(crate::i18n::t("Dates").into());
        }
        if let Some(k) = self.kind {
            v.push(if k == "VIDEO" { crate::i18n::t("Videos").into() } else { crate::i18n::t("Photos").into() });
        }
        if self.favourites { v.push(crate::i18n::t("Favourites").into()); }
        if self.archived { v.push(crate::i18n::t("With archived").into()); }
        if self.not_in_album { v.push(crate::i18n::t("Not in an album").into()); }
        if self.oldest_first { v.push(crate::i18n::t("Oldest first").into()); }
        v.join(" · ")
    }
}

fn stars(n: u32) -> String {
    crate::i18n::plural("{a0} star", "{a0} stars", n as usize)
}

pub fn view(win: &Window) -> gtk::Widget {
    let Some(client) = win.client() else { return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() };
    let filters: Rc<RefCell<Filters>> = Default::default();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let entry = gtk::SearchEntry::builder().placeholder_text(crate::i18n::t("Search your photos")).hexpand(true).build();
    crate::ui::hint::fits(&entry);
    let filter_btn = gtk::Button::builder().icon_name("funnel-symbolic").tooltip_text(crate::i18n::t("Filters")).css_classes(["flat"]).build();
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.set_margin_start(12);
    top.set_margin_end(12);
    top.set_margin_top(6);
    top.append(&entry);
    top.append(&filter_btn);
    let mode = gtk::DropDown::from_strings(&[crate::i18n::t("Smart search"), crate::i18n::t("File name"), crate::i18n::t("Description"), crate::i18n::t("Text in photo")]);
    mode.set_margin_start(12);
    mode.set_halign(gtk::Align::Start);
    let summary = gtk::Label::builder().xalign(0.0).css_classes(["dim-label", "caption"]).margin_start(12).visible(false).build();
    root.append(&top);
    root.append(&mode);
    crate::ui::room::only_with(win.widget(), &mode);
    root.append(&summary);
    let results = gtk::Box::new(gtk::Orientation::Vertical, 0);
    results.set_vexpand(true);
    root.append(&results);

    let search: Rc<dyn Fn()> = Rc::new({
        let (win, client, entry, mode, results, filters) = (win.clone(), client.clone(), entry.clone(), mode.clone(), results.clone(), filters.clone());
        move || {
            let q = entry.text().trim().to_string();
            let f = filters.borrow().clone();
            if q.is_empty() && f.summary().is_empty() {
                return;
            }
            let (m, smart) = (mode.selected(), mode.selected() == 0 && !q.is_empty());
            while let Some(c) = results.first_child() {
                results.remove(&c);
            }
            let mut by = json!({});
            f.apply(&mut by, smart);
            let fetch = if smart {
                collections::smart(&client, Some(q), None, by)
            } else {
                if let (false, Some(k)) = (q.is_empty(), [None, Some("originalFileName"), Some("description"), Some("ocr")][m as usize % 4]) {
                    by[k] = json!(q);
                }
                collections::found(&client, by)
            };
            let g = Rc::new(grid::Grid::new(&win, client.clone(), grid::Source::Fetch(fetch)));
            g.set_empty("system-search-symbolic", crate::i18n::t("Nothing found"), "");
            crate::ui::actions::attach_bar(&win, &client, &g);
            results.append(&g.widget);
        }
    });
    {
        let search = search.clone();
        entry.connect_activate(move |_| search());
    }
    // Nothing searched yet: people and ways to browse (SearchScreen.kt's explore section); back
    // to it when the search is cleared.
    results.append(&explore(win, client.clone(), &entry, search.clone()));
    {
        let (win, client, results, filters, search) = (win.clone(), client.clone(), results.downgrade(), filters.clone(), Rc::downgrade(&search));
        entry.connect_search_changed(move |e| {
            let (Some(results), Some(search)) = (results.upgrade(), search.upgrade()) else { return };
            if !e.text().trim().is_empty() || !filters.borrow().summary().is_empty() || results.first_child().is_some_and(|c| c.has_css_class("explore-scroll")) {
                return;
            }
            while let Some(c) = results.first_child() {
                results.remove(&c);
            }
            results.append(&explore(&win, client.clone(), e, search));
        });
    }
    {
        let (win, client, filters, summary, search) = (win.clone(), client.clone(), filters.clone(), summary.clone(), search.clone());
        filter_btn.connect_clicked(move |_| {
            let (filters2, summary, search) = (filters.clone(), summary.clone(), search.clone());
            filters_dialog(&win, client.clone(), filters.borrow().clone(), move |f| {
                let s = f.summary();
                summary.set_label(&s);
                summary.set_visible(!s.is_empty());
                filters2.replace(f);
                search();
            });
        });
    }
    root.upcast()
}

fn filters_dialog(win: &Window, client: Client, current: Filters, done: impl Fn(Filters) + 'static) {
    let f = Rc::new(RefCell::new(current));
    let page = adw::PreferencesPage::new();
    let who = adw::PreferencesGroup::builder().title(crate::i18n::t("People")).build();
    let people_row = adw::ActionRow::builder().title(crate::i18n::t("People")).subtitle(f.borrow().people.iter().map(|p| p.1.clone()).collect::<Vec<_>>().join(", ")).activatable(true).build();
    who.add(&people_row);
    page.add(&who);
    let place = adw::PreferencesGroup::builder().title(crate::i18n::t("Place and camera")).build();
    let combos: Vec<(adw::ComboRow, &'static str)> = vec![
        (adw::ComboRow::builder().title(crate::i18n::t("Country")).build(), "country"),
        (adw::ComboRow::builder().title(crate::i18n::t("City")).build(), "city"),
        (adw::ComboRow::builder().title(crate::i18n::t("Camera make")).build(), "camera-make"),
        (adw::ComboRow::builder().title(crate::i18n::t("Camera model")).build(), "camera-model"),
        (adw::ComboRow::builder().title(crate::i18n::t("Lens")).build(), "camera-lens-model"),
    ];
    for (row, kind) in &combos {
        place.add(row);
        let (row, kind, c, f) = (row.clone(), *kind, client.clone(), f.clone());
        let w = win.clone();
        rt::spawn_local(async move {
            let c2 = c.clone();
            let Ok(mut values) = rt::run(async move { c2.suggestions(kind).await }).await else { return };
            values.sort();
            let mut all = vec![crate::i18n::t("Any").to_string()];
            all.extend(values);
            let refs: Vec<&str> = all.iter().map(String::as_str).collect();
            row.set_model(Some(&gtk::StringList::new(&refs)));
            let cur = { let b = f.borrow(); match kind { "country" => b.country.clone(), "city" => b.city.clone(), "camera-make" => b.make.clone(), "camera-lens-model" => b.lens.clone(), _ => b.model.clone() } };
            if let Some(cur) = cur {
                if let Some(i) = all.iter().position(|v| v == &cur) {
                    row.set_selected(i as u32);
                }
            }
            let f2 = f.clone();
            row.connect_selected_notify(move |r| {
                let v = (r.selected() > 0).then(|| all[r.selected() as usize].clone());
                let mut b = f2.borrow_mut();
                match kind { "country" => b.country = v, "city" => b.city = v, "camera-make" => b.make = v, "camera-lens-model" => b.lens = v, _ => b.model = v }
            });
            let _ = w;
        });
    }
    page.add(&place);
    // Tags (a photo has all that are chosen) and stars.
    let marks = adw::PreferencesGroup::builder().title(crate::i18n::t("Tags and rating")).build();
    let names = |f: &Filters| f.tags.iter().map(|t| t.1.clone()).collect::<Vec<_>>().join(", ");
    let tags_row = adw::ActionRow::builder().title(crate::i18n::t("Tags")).subtitle(gtk::glib::markup_escape_text(&names(&f.borrow()))).activatable(true).build();
    tags_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let any = crate::i18n::t("Any").to_string();
    let choices: Vec<String> = std::iter::once(any).chain((1..=5).map(stars)).collect();
    let rating = adw::ComboRow::builder().title(crate::i18n::t("Rating")).model(&gtk::StringList::new(&choices.iter().map(String::as_str).collect::<Vec<_>>())).selected(f.borrow().rating.unwrap_or(0)).build();
    marks.add(&tags_row);
    marks.add(&rating);
    page.add(&marks);
    {
        let (w, c, f) = (win.clone(), client.clone(), f.clone());
        tags_row.connect_activated(move |row| {
            let (f2, row) = (f.clone(), row.clone());
            let now = f.borrow().tags.iter().map(|t| t.0.clone()).collect();
            crate::ui::tags::choose(&w, &c, now, move |chosen| {
                f2.borrow_mut().tags = chosen;
                row.set_subtitle(&gtk::glib::markup_escape_text(&names(&f2.borrow())));
            });
        });
    }
    let when = adw::PreferencesGroup::builder().title(crate::i18n::t("Date and type")).build();
    let after = adw::EntryRow::builder().title(crate::i18n::t("From (YYYY-MM-DD)")).text(f.borrow().after.as_deref().map(|s| &s[..10.min(s.len())]).unwrap_or("")).build();
    crate::ui::hint::fits(&after);
    let before = adw::EntryRow::builder().title(crate::i18n::t("To (YYYY-MM-DD)")).text(f.borrow().before.as_deref().map(|s| &s[..10.min(s.len())]).unwrap_or("")).build();
    crate::ui::hint::fits(&before);
    let kind = adw::ComboRow::builder().title(crate::i18n::t("Show")).model(&gtk::StringList::new(&[crate::i18n::t("Photos and videos"), crate::i18n::t("Photos"), crate::i18n::t("Videos")])).selected(match f.borrow().kind { Some("IMAGE") => 1, Some("VIDEO") => 2, _ => 0 }).build();
    let fav = adw::SwitchRow::builder().title(crate::i18n::t("Favourites only")).active(f.borrow().favourites).build();
    let arch = adw::SwitchRow::builder().title(crate::i18n::t("Include archived")).active(f.borrow().archived).build();
    let nia = adw::SwitchRow::builder().title(crate::i18n::t("Not in any album")).active(f.borrow().not_in_album).build();
    let oldest = adw::SwitchRow::builder().title(crate::i18n::t("Oldest first (not for smart search)")).active(f.borrow().oldest_first).build();
    for r in [after.upcast_ref::<gtk::Widget>(), before.upcast_ref(), kind.upcast_ref(), fav.upcast_ref(), arch.upcast_ref(), nia.upcast_ref(), oldest.upcast_ref()] {
        when.add(r);
    }
    page.add(&when);
    let bg = adw::PreferencesGroup::new();
    let row = adw::WrapBox::builder().child_spacing(12).line_spacing(8).align(0.5).build();
    let clear = gtk::Button::builder().label(crate::i18n::t("Clear")).css_classes(["pill"]).build();
    let apply = gtk::Button::builder().label(crate::i18n::t("Apply")).css_classes(["suggested-action", "pill"]).build();
    row.append(&clear);
    row.append(&apply);
    bg.add(&row);
    page.add(&bg);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&page));
    let d = adw::Dialog::builder().title(crate::i18n::t("Filters")).content_height(640).child(&tv).build();
    crate::ui::says::says(&d);
    d.present(Some(win.widget()));
    {
        let (w, c, f, pr_outer) = (win.clone(), client.clone(), f.clone(), people_row.clone());
        people_row.connect_activated(move |_| {
            let (f, pr) = (f.clone(), pr_outer.clone());
            let c2 = c.clone();
            viewer_extra::pick_person(&w, c.clone(), move |id| {
                let (f, pr, c3) = (f.clone(), pr.clone(), c2.clone());
                rt::spawn_local(async move {
                    let id2 = id.clone();
                    let name = rt::run(async move { c3.get::<crate::api::models::Person>(&format!("/people/{id2}"), &[]).await.map(|p| p.name).unwrap_or_default() }).await;
                    f.borrow_mut().people.push((id, name));
                    pr.set_subtitle(&f.borrow().people.iter().map(|p| p.1.clone()).collect::<Vec<_>>().join(", "));
                });
            });
        });
    }
    let done = Rc::new(done);
    {
        let (d, done) = (d.clone(), done.clone());
        clear.connect_clicked(move |_| {
            d.close();
            done(Filters::default());
        });
    }
    apply.connect_clicked(move |_| {
        let date = |e: &adw::EntryRow, end: bool| {
            let t = e.text().trim().to_string();
            (t.len() == 10).then(|| format!("{t}T{}", if end { "23:59:59.999Z" } else { "00:00:00.000Z" }))
        };
        {
            let mut b = f.borrow_mut();
            b.after = date(&after, false);
            b.before = date(&before, true);
            b.kind = match kind.selected() { 1 => Some("IMAGE"), 2 => Some("VIDEO"), _ => None };
            b.rating = Some(rating.selected()).filter(|n| (1..=5).contains(n));
            b.favourites = fav.is_active();
            b.archived = arch.is_active();
            b.not_in_album = nia.is_active();
            b.oldest_first = oldest.is_active();
        }
        d.close();
        done(f.borrow().clone());
    });
}

/// A section title with an optional "See all" (SearchScreen.kt SectionHeader).
fn section(title: &str, all: Option<Box<dyn Fn()>>) -> gtk::Box {
    let b = gtk::Box::builder().css_classes(["explore-head"]).build();
    b.append(&gtk::Label::builder().label(title).xalign(0.0).hexpand(true).wrap(true).css_classes(["explore-title"]).build());
    if let Some(f) = all {
        let btn = gtk::Button::builder().label(crate::i18n::t("See all")).css_classes(["flat", "explore-all"]).build();
        // (Large text: over two lines, or every tab gets wider than the screen.)
        if let Some(l) = btn.child().and_downcast::<gtk::Label>() {
            l.set_wrap(true);
        }
        btn.connect_clicked(move |_| f());
        b.append(&btn);
    }
    b
}

/// The search tab before a search: named people in a row, then Browse (SearchScreen.kt).
fn explore(win: &Window, client: Client, entry: &gtk::SearchEntry, search: Rc<dyn Fn()>) -> gtk::Widget {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    col.add_css_class("explore");
    let people_head = section(crate::i18n::t("People"), Some(Box::new({
        let (win, client) = (win.clone(), client.clone());
        move || crate::ui::collections::people(&win, client.clone())
    })));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    row.add_css_class("explore-people");
    let strip = gtk::ScrolledWindow::builder().child(&row).vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).build();
    people_head.set_visible(false);
    strip.set_visible(false);
    col.append(&people_head);
    col.append(&strip);
    {
        let (win, client) = (win.clone(), client.clone());
        let (head, strip, row) = (people_head.downgrade(), strip.downgrade(), row.downgrade());
        rt::spawn_local(async move {
            let c = client.clone();
            let Ok(p) = rt::run(async move { c.people().await }).await else { return };
            let (Some(head), Some(strip), Some(row)) = (head.upgrade(), strip.upgrade(), row.upgrade()) else { return };
            let named: Vec<_> = p.people.into_iter().filter(|p| !p.is_hidden && !p.name.trim().is_empty()).take(20).collect();
            if named.is_empty() {
                return;
            }
            for person in named {
                let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
                let av = adw::Avatar::new(68, Some(&person.name), true);
                b.append(&av);
                b.append(&gtk::Label::builder().label(&person.name).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(8).css_classes(["caption-heading"]).build());
                let (c2, id, av2) = (client.clone(), person.id.clone(), av.downgrade());
                rt::spawn_local(async move {
                    let bytes = rt::run(async move { c2.bytes(&format!("/people/{id}/thumbnail"), &[]).await.ok() }).await;
                    if let (Some(b), Some(av)) = (bytes.filter(|b| crate::picsize::sent_opens(b)), av2.upgrade()) {
                        if let Ok(t) = gtk::gdk::Texture::from_bytes(&gtk::glib::Bytes::from_owned(b)) {
                            av.set_custom_image(Some(&t));
                        }
                    }
                });
                let btn = gtk::Button::builder().child(&b).css_classes(["flat", "explore-person"]).tooltip_text(&person.name).build();
                let (win, client, pid, name) = (win.clone(), client.clone(), person.id.clone(), person.name.clone());
                btn.connect_clicked(move |_| library::open_collection(&win, client.clone(), &name, TimelineQuery { person_id: Some(pid.clone()), ..Default::default() }));
                row.append(&btn);
            }
            head.set_visible(true);
            strip.set_visible(true);
        });
    }
    col.append(&section(crate::i18n::t("Browse"), None));
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    list.add_css_class("explore-browse");
    let fav = TimelineQuery { is_favorite: Some(true), ..Default::default() };
    let recent = TimelineQuery { order_by: Some("createdAt".into()), ..Default::default() };
    let rows: [(&str, &str); 6] = [
        ("heart-outline-symbolic", crate::i18n::t("Favourites")),
        ("video-x-generic-symbolic", crate::i18n::t("Videos")),
        ("document-open-recent-symbolic", crate::i18n::t("Recently added")),
        ("applets-screenshooter-symbolic", crate::i18n::t("Screenshots")),
        ("system-users-symbolic", crate::i18n::t("People")),
        ("mark-location-symbolic", crate::i18n::t("Places")),
    ];
    for (i, (icon, label)) in rows.into_iter().enumerate() {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        b.append(&gtk::Image::builder().icon_name(icon).css_classes(["accent-icon"]).build());
        b.append(&gtk::Label::builder().label(label).xalign(0.0).build());
        let btn = gtk::Button::builder().child(&b).css_classes(["flat", "browse-row"]).build();
        let (win, client, fav, recent, entry, search) = (win.clone(), client.clone(), fav.clone(), recent.clone(), entry.downgrade(), search.clone());
        btn.connect_clicked(move |_| match i {
            0 => library::open_collection(&win, client.clone(), label, fav.clone()),
            1 => crate::ui::collections::videos(&win, client.clone()),
            2 => library::open_collection(&win, client.clone(), label, recent.clone()),
            3 => {
                if let Some(e) = entry.upgrade() {
                    e.set_text("screenshot");
                    search();
                }
            }
            4 => crate::ui::collections::people(&win, client.clone()),
            _ => crate::ui::collections::places(&win, client.clone()),
        });
        list.append(&btn);
    }
    col.append(&list);
    gtk::ScrolledWindow::builder().child(&col).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).css_classes(["explore-scroll"]).build().upcast()
}

