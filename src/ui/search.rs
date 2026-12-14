// SPDX-License-Identifier: GPL-3.0-only
//! The Search tab (SearchScreen.kt, SearchFilters.kt): smart search ("dog on a beach"),
//! file name, description and text in photos, with filters for people, place, camera,
//! date range, type, favourites, archived and photos not in any album.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use serde_json::{json, Value};

use crate::api::Client;
use crate::rt;
use crate::ui::{grid, library, util, viewer_extra, window::Window};

#[derive(Clone, Default)]
struct Filters {
    people: Vec<(String, String)>,
    country: Option<String>,
    city: Option<String>,
    make: Option<String>,
    model: Option<String>,
    after: Option<String>,
    before: Option<String>,
    kind: Option<&'static str>,
    favourites: bool,
    archived: bool,
    not_in_album: bool,
}

impl Filters {
    fn apply(&self, body: &mut Value) {
        if !self.people.is_empty() {
            body["personIds"] = json!(self.people.iter().map(|p| p.0.clone()).collect::<Vec<_>>());
        }
        for (k, v) in [("country", &self.country), ("city", &self.city), ("make", &self.make), ("model", &self.model), ("takenAfter", &self.after), ("takenBefore", &self.before)] {
            if let Some(v) = v {
                body[k] = json!(v);
            }
        }
        if let Some(k) = self.kind {
            body["type"] = json!(k);
        }
        if self.favourites {
            body["isFavorite"] = json!(true);
        }
        if self.archived {
            body["visibility"] = json!("archive");
        }
        if self.not_in_album {
            body["isNotInAlbum"] = json!(true);
        }
    }

    fn summary(&self) -> String {
        let mut v: Vec<String> = self.people.iter().map(|p| p.1.clone()).collect();
        v.extend([&self.city, &self.country, &self.make, &self.model].into_iter().flatten().cloned());
        if self.after.is_some() || self.before.is_some() {
            v.push(crate::i18n::t("Dates").into());
        }
        if let Some(k) = self.kind {
            v.push(if k == "VIDEO" { crate::i18n::t("Videos").into() } else { crate::i18n::t("Photos").into() });
        }
        if self.favourites { v.push(crate::i18n::t("Favourites").into()); }
        if self.archived { v.push(crate::i18n::t("Archived").into()); }
        if self.not_in_album { v.push(crate::i18n::t("Not in an album").into()); }
        v.join(" · ")
    }
}

pub fn view(win: &Window) -> gtk::Widget {
    let Some(client) = win.client() else { return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() };
    let filters: Rc<RefCell<Filters>> = Default::default();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let entry = gtk::SearchEntry::builder().placeholder_text(crate::i18n::t("Search your photos")).hexpand(true).build();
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
    root.append(&summary);
    let results = gtk::Box::new(gtk::Orientation::Vertical, 0);
    results.set_vexpand(true);
    results.append(&library::people_strip(win, client.clone()));
    root.append(&results);

    let search: Rc<dyn Fn()> = Rc::new({
        let (win, client, entry, mode, results, filters) = (win.clone(), client.clone(), entry.clone(), mode.clone(), results.clone(), filters.clone());
        move || {
            let q = entry.text().trim().to_string();
            let f = filters.borrow().clone();
            if q.is_empty() && f.summary().is_empty() {
                return;
            }
            let m = mode.selected();
            let (win, client, results) = (win.clone(), client.clone(), results.clone());
            while let Some(c) = results.first_child() {
                results.remove(&c);
            }
            results.append(&util::loading_page(crate::i18n::t("Searching…")));
            rt::spawn_local(async move {
                let c = client.clone();
                let res = rt::run(async move {
                    let mut body = json!({"size": 250});
                    f.apply(&mut body);
                    match m {
                        0 if !q.is_empty() => {
                            body["query"] = json!(q);
                            Ok(c.send::<crate::api::models::SearchResponse>(reqwest::Method::POST, "/search/smart", &body).await?.assets)
                        }
                        1 if !q.is_empty() => { body["originalFileName"] = json!(q); c.metadata_search(body).await }
                        2 if !q.is_empty() => { body["description"] = json!(q); c.metadata_search(body).await }
                        3 if !q.is_empty() => { body["ocr"] = json!(q); c.metadata_search(body).await }
                        _ => c.metadata_search(body).await,
                    }
                })
                .await;
                while let Some(c) = results.first_child() {
                    results.remove(&c);
                }
                match res {
                    Ok(r) if r.items.is_empty() => results.append(&adw::StatusPage::builder().icon_name("system-search-symbolic").title(crate::i18n::t("Nothing found")).build()),
                    Ok(r) => {
                        let g = Rc::new(grid::Grid::new(&win, client, grid::Source::List(r.items.iter().map(|a| a.to_asset()).collect())));
                        results.append(&g.widget);
                    }
                    Err(e) => win.toast(&util::humanize(&e)),
                }
            });
        }
    });
    {
        let search = search.clone();
        entry.connect_activate(move |_| search());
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
            let cur = { let b = f.borrow(); match kind { "country" => b.country.clone(), "city" => b.city.clone(), "camera-make" => b.make.clone(), _ => b.model.clone() } };
            if let Some(cur) = cur {
                if let Some(i) = all.iter().position(|v| v == &cur) {
                    row.set_selected(i as u32);
                }
            }
            let f2 = f.clone();
            row.connect_selected_notify(move |r| {
                let v = (r.selected() > 0).then(|| all[r.selected() as usize].clone());
                let mut b = f2.borrow_mut();
                match kind { "country" => b.country = v, "city" => b.city = v, "camera-make" => b.make = v, _ => b.model = v }
            });
            let _ = w;
        });
    }
    page.add(&place);
    let when = adw::PreferencesGroup::builder().title(crate::i18n::t("Date and type")).build();
    let after = adw::EntryRow::builder().title(crate::i18n::t("From (YYYY-MM-DD)")).text(f.borrow().after.as_deref().map(|s| &s[..10.min(s.len())]).unwrap_or("")).build();
    let before = adw::EntryRow::builder().title(crate::i18n::t("To (YYYY-MM-DD)")).text(f.borrow().before.as_deref().map(|s| &s[..10.min(s.len())]).unwrap_or("")).build();
    let kind = adw::ComboRow::builder().title(crate::i18n::t("Show")).model(&gtk::StringList::new(&[crate::i18n::t("Photos and videos"), crate::i18n::t("Photos"), crate::i18n::t("Videos")])).selected(match f.borrow().kind { Some("IMAGE") => 1, Some("VIDEO") => 2, _ => 0 }).build();
    let fav = adw::SwitchRow::builder().title(crate::i18n::t("Favourites only")).active(f.borrow().favourites).build();
    let arch = adw::SwitchRow::builder().title(crate::i18n::t("Archived")).active(f.borrow().archived).build();
    let nia = adw::SwitchRow::builder().title(crate::i18n::t("Not in any album")).active(f.borrow().not_in_album).build();
    for r in [after.upcast_ref::<gtk::Widget>(), before.upcast_ref(), kind.upcast_ref(), fav.upcast_ref(), arch.upcast_ref(), nia.upcast_ref()] {
        when.add(r);
    }
    page.add(&when);
    let bg = adw::PreferencesGroup::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_halign(gtk::Align::Center);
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
            b.favourites = fav.is_active();
            b.archived = arch.is_active();
            b.not_in_album = nia.is_active();
        }
        d.close();
        done(f.borrow().clone());
    });
}
