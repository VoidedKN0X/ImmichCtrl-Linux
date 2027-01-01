// SPDX-License-Identifier: GPL-3.0-only
//! The Library's collections (PeopleScreens.kt, PlacesScreens.kt, CollectionScreens.kt,
//! DuplicatesScreen.kt, LocalScreens.kt): people, places, map, videos, shared links,
//! partners, tags, folders, on this device, duplicates and offline albums.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::json;

use crate::api::calls::TimelineQuery;
use crate::api::models::{AssetDto, DuplicateGroup, Partner, Person, SharedLink};
use crate::api::Client;
use crate::data::thumbs;
use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::sheet::{danger, item};
use crate::ui::{actions, grid, pull, sheet, util, viewer_extra, window::Window};

fn run<T: Send + 'static>(win: &Window, fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static, ok: impl FnOnce(T) + 'static) {
    let win = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(v) => ok(v),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

fn list_page(win: &Window, title: &str) -> (adw::PreferencesPage, adw::HeaderBar) {
    let page = adw::PreferencesPage::new();
    let header = crate::ui::util::back_bar();
    win.push(&util::toolbar_page(title, &header, &page));
    (page, header)
}

fn grid_page(win: &Window, client: Client, title: &str, fetch: grid::Fetch) -> Rc<grid::Grid> {
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Fetch(fetch)));
    let header = crate::ui::util::back_bar();
    let t = adw::WindowTitle::new(title, "");
    header.set_title_widget(Some(&t));
    actions::attach(win, &client, &g, &header);
    win.push(&util::toolbar_page(title, &header, &g.widget));
    g
}

/// What a search on the photos' details finds, page after page.
pub fn found(client: &Client, by: serde_json::Value) -> grid::Fetch {
    let c = client.clone();
    Rc::new(move |at| {
        let (c, by) = (c.clone(), by.clone());
        Box::pin(async move {
            let p = c.search_page(&by, at.as_ref(), 250).await?;
            Ok((p.items.iter().map(|a| a.to_asset()).collect(), p.next))
        })
    })
}

/// What the server's smart search finds: photos that match these words, or that look like a photo (without that one).
pub fn smart(client: &Client, query: Option<String>, like: Option<String>, by: serde_json::Value) -> grid::Fetch {
    let c = client.clone();
    Rc::new(move |at| {
        let (c, query, like, by) = (c.clone(), query.clone(), like.clone(), by.clone());
        Box::pin(async move {
            let p = c.smart_page(query.as_deref(), like.as_deref(), &by, at.as_ref(), 100).await?;
            Ok((p.items.iter().filter(|a| Some(&a.id) != like.as_ref()).map(|a| a.to_asset()).collect(), p.next))
        })
    })
}

/// Photos that look like this one, as the server's smart search sees them.
pub fn similar(win: &Window, client: Client, id: String) {
    let g = grid_page(win, client.clone(), t("Similar photos"), smart(&client, None, Some(id), json!({"visibility": "timeline"})));
    g.set_empty("image-x-generic-symbolic", t("No similar photos found"), "");
}

fn thumb(client: &Client, id: &str, size: i32) -> gtk::Picture {
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).width_request(size).height_request(size).overflow(gtk::Overflow::Hidden).css_classes(["album-thumb"]).build();
    let p = pic.downgrade();
    thumbs::load(client, id, thumbs::Size::Thumb, move |t| {
        if let (Some(p), Some(t)) = (p.upgrade(), t) {
            p.set_paintable(Some(&t));
        }
    });
    pic
}

// ---------- People: name, hide and merge, one at a time or several ----------

fn person_name(p: &Person) -> String {
    if p.name.trim().is_empty() { t("this person").to_string() } else { p.name.clone() }
}

/// Fixed order as on Android: favourites, then the ones with a name, by name.
fn sort_people(list: &mut [Person]) {
    list.sort_by_key(|p| (!p.is_favorite, p.name.trim().is_empty(), p.name.to_lowercase()));
}

pub fn people(win: &Window, client: Client) {
    let header = crate::ui::util::back_bar();
    let title = adw::WindowTitle::new(t("People"), "");
    header.set_title_widget(Some(&title));
    let read_only = crate::data::prefs::load().read_only;
    let mk = |icon: &str, tip: &str| gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat"]).visible(false).build();
    let select = mk("selection-mode-symbolic", t("Select people"));
    let stop = mk("window-close-symbolic", t("Close"));
    let merge = mk("merge-symbolic", t("Merge the selected people"));
    let hide = mk("view-conceal-symbolic", t("Hide the selected people"));
    for b in [&select, &stop, &merge, &hide] {
        header.pack_end(b);
    }
    let together = client.at_least(3, 2);
    let group = mk("system-users-symbolic", t("Recognise faces together"));
    header.pack_end(&group);
    {
        let (w, c) = (win.clone(), client.clone());
        group.connect_clicked(move |_| crate::ui::sharing::group(&w, c.clone()));
    }
    let shown = gtk::ToggleButton::builder().label(t("Shown")).active(true).css_classes(["pill", "chip"]).build();
    let hidden = gtk::ToggleButton::builder().label(t("Hidden")).group(&shown).css_classes(["pill", "chip"]).build();
    let chips = adw::WrapBox::builder().child_spacing(8).line_spacing(8).margin_start(16).margin_end(16).margin_top(4).build();
    chips.append(&shown);
    chips.append(&hidden);
    let hint = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["dim-label", "caption"]).margin_start(20).margin_end(20).margin_top(8).visible(false).build();
    let flow = gtk::FlowBox::builder().max_children_per_line(6).min_children_per_line(3).selection_mode(gtk::SelectionMode::None).homogeneous(true).valign(gtk::Align::Start).margin_start(12).margin_end(12).margin_top(10).margin_bottom(24).build();
    let none = adw::StatusPage::builder().icon_name("system-users-symbolic").title(t("No people yet")).description(t("Immich finds faces once facial recognition has run on your photos.")).visible(false).build();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for w in [chips.upcast_ref::<gtk::Widget>(), hint.upcast_ref(), flow.upcast_ref(), none.upcast_ref()] {
        col.append(w);
    }
    let scroll = gtk::ScrolledWindow::builder().child(&col).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    let refresh = pull::Refresh::new(&scroll);
    let page = util::toolbar_page(t("People"), &header, &refresh.root);

    let all: Rc<RefCell<Vec<Person>>> = Default::default();
    let picked: Rc<RefCell<Vec<String>>> = Default::default();
    let selecting = Rc::new(Cell::new(false));
    // The bar's texts and buttons for what is selected now.
    let bar: Rc<dyn Fn()> = Rc::new({
        let (title, group, select, stop, merge, hide, hidden, hint, picked, selecting, all, chips, none) = (title.clone(), group.clone(), select.clone(), stop.clone(), merge.clone(), hide.clone(), hidden.clone(), hint.clone(), picked.clone(), selecting.clone(), all.clone(), chips.clone(), none.clone());
        move || {
            let (on, n, there) = (selecting.get(), picked.borrow().len(), hidden.is_active());
            title.set_title(&if on { f("{a0} selected", &[("a0", &n)]) } else { t("People").to_string() });
            let any = !all.borrow().is_empty();
            select.set_visible(!on && any && !read_only);
            group.set_visible(!on && !read_only && together);
            for b in [&stop, &merge, &hide] {
                b.set_visible(on);
            }
            merge.set_sensitive(n >= 2);
            hide.set_sensitive(n >= 1);
            hide.set_icon_name(if there { "view-reveal-symbolic" } else { "view-conceal-symbolic" });
            hide.set_tooltip_text(Some(if there { t("Show the selected people again") } else { t("Hide the selected people") }));
            hint.set_visible(on);
            hint.set_label(if there { t("Tap the people to show again, or two or more who are the same person to merge.") } else { t("Tap the people to hide, or two or more who are the same person to merge.") });
            chips.set_visible(any);
            none.set_visible(!any);
            hidden.set_label(&f("Hidden ({a0})", &[("a0", &all.borrow().iter().filter(|p| p.is_hidden).count())]));
        }
    });
    let fill: Rc<dyn Fn()> = Rc::new({
        let (win, client, flow, all, picked, selecting, hidden, bar) = (win.clone(), client.clone(), flow.clone(), all.clone(), picked.clone(), selecting.clone(), hidden.clone(), bar.clone());
        move || {
            while let Some(c) = flow.first_child() {
                flow.remove(&c);
            }
            let mut list: Vec<Person> = all.borrow().iter().filter(|p| p.is_hidden == hidden.is_active()).cloned().collect();
            sort_people(&mut list);
            for person in list {
                let av = adw::Avatar::new(76, Some(&person.name), !person.name.is_empty());
                viewer_extra::load_person_avatar(&client, &person.id, &av);
                let face = gtk::Overlay::builder().child(&av).halign(gtk::Align::Center).build();
                if person.is_favorite {
                    face.add_overlay(&gtk::Image::builder().icon_name("emblem-favorite-symbolic").halign(gtk::Align::End).valign(gtk::Align::End).css_classes(["error"]).build());
                }
                let check = gtk::Image::builder().icon_name("object-select-symbolic").halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["cell-check", "on"]).visible(picked.borrow().contains(&person.id)).build();
                face.add_overlay(&check);
                let col = gtk::Box::new(gtk::Orientation::Vertical, 6);
                col.append(&face);
                let unnamed = person.name.trim().is_empty();
                col.append(&gtk::Label::builder().label(if unnamed { t("Add a name") } else { &person.name }).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).justify(gtk::Justification::Center).css_classes(if unnamed { vec!["face-name", "dim-label"] } else { vec!["face-name"] }).build());
                let btn = gtk::Button::builder().child(&col).css_classes(["flat"]).build();
                crate::ui::util::whole_words(&btn);
                let toggle = {
                    let (picked, selecting, bar, id) = (picked.clone(), selecting.clone(), bar.clone(), person.id.clone());
                    move || {
                        let on = {
                            let mut p = picked.borrow_mut();
                            let n = p.len();
                            p.retain(|x| *x != id);
                            if p.len() == n {
                                p.push(id.clone());
                            }
                            p.len() > n
                        };
                        selecting.set(true);
                        check.set_visible(on);
                        bar();
                    }
                };
                if !read_only {
                    let press = gtk::GestureLongPress::new();
                    let toggle = toggle.clone();
                    press.connect_pressed(move |g, _, _| {
                        crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                        g.set_state(gtk::EventSequenceState::Claimed);
                        toggle();
                    });
                    btn.add_controller(press);
                    // (Else a press brings a face that is half in sight wholly into it, and that move ends the long press.)
                    btn.set_focus_on_click(false);
                }
                let (win, client, selecting) = (win.clone(), client.clone(), selecting.clone());
                btn.connect_clicked(move |b| {
                    b.grab_focus();
                    if selecting.get() {
                        return toggle();
                    }
                    person_page(&win, client.clone(), person.id.clone(), person.name.clone());
                });
                flow.append(&btn);
            }
            bar();
        }
    });
    let load: Rc<dyn Fn()> = Rc::new({
        let (win, client, all, fill, refresh, none) = (win.clone(), client.clone(), all.clone(), fill.clone(), refresh.clone(), none.clone());
        move || {
            let (win, c, all, fill, refresh, none) = (win.clone(), client.clone(), all.clone(), fill.clone(), refresh.clone(), none.clone());
            rt::spawn_local(async move {
                match rt::run(async move { c.all_people(true).await }).await {
                    Ok(p) => {
                        status(&none, "system-users-symbolic", t("No people yet"), t("Immich finds faces once facial recognition has run on your photos."));
                        all.replace(p);
                        fill();
                    }
                    Err(e) if all.borrow().is_empty() => {
                        status(&none, FAILED, t("Couldn't load this"), &util::humanize(&e));
                        none.set_visible(true);
                    }
                    Err(e) => win.toast(&util::humanize(&e)),
                }
                refresh.end();
            });
        }
    });
    {
        let (load, refresh2) = (load.clone(), refresh.clone());
        pull::on_pull(&scroll, move || {
            if refresh2.begin(true) {
                load();
            }
        });
    }
    // Also when coming back from a person who was renamed, hidden or merged there.
    {
        let load = load.clone();
        page.connect_shown(move |_| load());
    }
    let finish: Rc<dyn Fn()> = Rc::new({
        let (picked, selecting, fill) = (picked.clone(), selecting.clone(), fill.clone());
        move || {
            picked.borrow_mut().clear();
            selecting.set(false);
            fill();
        }
    });
    {
        let (selecting, bar) = (selecting.clone(), bar.clone());
        select.connect_clicked(move |_| {
            selecting.set(true);
            bar();
        });
    }
    {
        let finish = finish.clone();
        stop.connect_clicked(move |_| finish());
    }
    {
        // A selection belongs to the list it was made in.
        let (picked, fill) = (picked.clone(), fill.clone());
        hidden.connect_toggled(move |_| {
            picked.borrow_mut().clear();
            fill();
        });
    }
    {
        let (win, client, picked, hidden, finish, load) = (win.clone(), client.clone(), picked.clone(), hidden.clone(), finish.clone(), load.clone());
        hide.connect_clicked(move |_| {
            let ids = picked.borrow().clone();
            let on = !hidden.is_active();
            finish();
            let (c, w, load, n) = (client.clone(), win.clone(), load.clone(), ids.len());
            run(&win, async move { c.set_people_hidden(&ids, on).await }, move |r| {
                let failed = r.iter().filter(|r| !r.success).count();
                w.toast(&if failed > 0 {
                    plural("{a0} person couldn't be changed", "{a0} people couldn't be changed", failed)
                } else if on {
                    plural("{a0} person hidden", "{a0} people hidden", n)
                } else {
                    plural("{a0} person shown again", "{a0} people shown again", n)
                });
                load();
                grid::refresh_all();
            });
        });
    }
    {
        let (win, client, picked, all, finish, load) = (win.clone(), client.clone(), picked.clone(), all.clone(), finish.clone(), load.clone());
        merge.connect_clicked(move |_| {
            let chosen: Vec<Person> = all.borrow().iter().filter(|p| picked.borrow().contains(&p.id)).cloned().collect();
            let n = chosen.len();
            let title = plural("Merge {a0} person", "Merge {a0} people into one", n);
            let (w, c, finish, load) = (win.clone(), client.clone(), finish.clone(), load.clone());
            let ids: Vec<String> = chosen.iter().map(|p| p.id.clone()).collect();
            pick_face(&win, &client, &title.clone(), t("Tap the one to keep. The others' photos move to that person."), chosen, move |keep| {
                let others: Vec<String> = ids.iter().filter(|i| **i != keep.id).cloned().collect();
                let (w2, c, finish, load) = (w.clone(), c.clone(), finish.clone(), load.clone());
                sheet::confirm(&w, &title, &f("All the selected people become {a0}, who keeps their name, birthday and cover face. This can't be undone.", &[("a0", &person_name(&keep))]), t("Merge"), false, move || {
                    finish();
                    merge_people(&w2, &c, keep.id.clone(), others.clone(), load.clone());
                });
            });
        });
    }
    win.push(&page);
}

fn merge_people(win: &Window, client: &Client, into: String, others: Vec<String>, then: Rc<dyn Fn()>) {
    let (c, w) = (client.clone(), win.clone());
    let done = move |r: Vec<crate::api::models::BulkIdResult>| {
        let failed = r.iter().filter(|r| !r.success).count();
        w.toast(&if failed > 0 { plural("{a0} person couldn't be changed", "{a0} people couldn't be changed", failed) } else { t("Merged").to_string() });
    };
    sheet::change(win, async move { c.merge_people(&into, &others).await }, done, move || {
        then();
        grid::refresh_all();
    });
}

/// A sheet of faces to choose one from.
fn pick_face(win: &Window, client: &Client, title: &str, hint: &str, people: Vec<Person>, then: impl Fn(Person) + 'static) {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 12);
    col.append(&gtk::Label::builder().label(hint).wrap(true).css_classes(["dim-label"]).margin_start(20).margin_end(20).build());
    let faces = adw::WrapBox::builder().child_spacing(8).line_spacing(8).margin_start(16).margin_end(16).margin_bottom(20).build();
    col.append(&faces);
    let d = sheet::open(win, title, &sheet::scrolling(&col), 0);
    let then = Rc::new(then);
    for p in people {
        let b = viewer_extra::person_button(client, &p);
        let (d, then) = (d.downgrade(), then.clone());
        b.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
            then(p.clone());
        });
        faces.append(&b);
    }
}

/// Whole years since a birthday ("yyyy-MM-dd").
fn age(birth: &str, today: (i32, i32, i32)) -> Option<i32> {
    let (y, m, d) = ymd(birth)?;
    let n = today.0 - y - i32::from((today.1, today.2) < (m, d));
    (n >= 0).then_some(n)
}

/// A date that exists, from "yyyy-MM-dd".
fn ymd(s: &str) -> Option<(i32, i32, i32)> {
    let b = s.get(..10)?;
    if b.as_bytes()[4] != b'-' || b.as_bytes()[7] != b'-' {
        return None;
    }
    let (y, m, d) = (b[..4].parse().ok()?, b[5..7].parse().ok()?, b[8..].parse().ok()?);
    glib::DateTime::from_utc(y, m, d, 0, 0, 0.0).ok()?;
    Some((y, m, d))
}

/// One person: their face, name and age, all their photos, and what can be changed.
pub fn person_page(win: &Window, client: Client, id: String, name: String) {
    let shown = if name.trim().is_empty() { t("Unnamed person").to_string() } else { name.clone() };
    let header = crate::ui::util::back_bar();
    let title = adw::WindowTitle::new(&shown, "");
    header.set_title_widget(Some(&title));
    let read_only = crate::data::prefs::load().read_only;
    let more = gtk::Button::builder().icon_name("view-more-symbolic").tooltip_text(t("More")).css_classes(["flat"]).sensitive(false).visible(!read_only).build();
    header.pack_end(&more);
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(TimelineQuery { person_id: Some(id.clone()), visibility: Some("timeline".into()), with_stacked: Some(true), ..Default::default() })));
    actions::attach(win, &client, &g, &header);
    // The head: face, name (a tap names them), how many photos, age.
    let head = gtk::Box::builder().spacing(16).margin_start(20).margin_end(20).margin_top(4).margin_bottom(8).build();
    let av = adw::Avatar::new(72, Some(&shown), true);
    viewer_extra::load_person_avatar(&client, &id, &av);
    let big = gtk::Label::builder().label(&shown).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["title-2"]).build();
    let named = gtk::Button::builder().child(&big).css_classes(["flat", "bare"]).can_target(!read_only).focusable(!read_only).build();
    let facts = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build();
    let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).hexpand(true).build();
    texts.append(&named);
    texts.append(&facts);
    head.append(&av);
    head.append(&texts);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    col.append(&head);
    col.append(&g.widget);
    let page = util::toolbar_page(&shown, &header, &col);

    let now: Rc<RefCell<Option<Person>>> = Default::default();
    let load: Rc<dyn Fn()> = Rc::new({
        let (win, client, id, now, title, big, facts, more, av) = (win.clone(), client.clone(), id.clone(), now.clone(), title.clone(), big.clone(), facts.clone(), more.clone(), av.clone());
        move || {
            let (c, id) = (client.clone(), id.clone());
            let (now, title, big, facts, more, av) = (now.clone(), title.clone(), big.clone(), facts.clone(), more.clone(), av.clone());
            run(&win, async move { Ok((c.person(&id).await?, c.person_photos(&id).await.ok())) }, move |(p, photos)| {
                let blank = p.name.trim().is_empty();
                title.set_title(if blank { t("Unnamed person") } else { &p.name });
                big.set_label(if !blank { &p.name } else if read_only { t("Unnamed person") } else { t("Add a name") });
                av.set_text(Some(&p.name));
                let today = glib::DateTime::now_local().map(|d| (d.year(), d.month(), d.day_of_month())).unwrap_or((2000, 1, 1));
                let bits: Vec<String> = [
                    photos.map(|n| plural("{a0} photo", "{a0} photos", n.max(0) as usize)),
                    p.birth_date.as_deref().and_then(|b| age(b, today)).map(|n| f("Age {a0}", &[("a0", &n)])),
                    p.is_hidden.then(|| t("Hidden").to_string()),
                    crate::ui::sharing::said(&p),
                ]
                .into_iter()
                .flatten()
                .collect();
                facts.set_label(&bits.join("  ·  "));
                more.set_sensitive(true);
                now.replace(Some(p));
            });
        }
    });
    load();
    // Changes something of this person, then shows it.
    let change = {
        let (win, client, id, load) = (win.clone(), client.clone(), id.clone(), load.clone());
        Rc::new(move |v: serde_json::Value| {
            let (c, id, load) = (client.clone(), id.clone(), load.clone());
            run(&win, async move { c.update_person(&id, v).await }, move |_| {
                load();
                grid::refresh_all();
            });
        })
    };
    let rename = {
        let (win, now, change) = (win.clone(), now.clone(), change.clone());
        Rc::new(move || {
            let Some(p) = now.borrow().clone() else { return };
            let change = change.clone();
            sheet::ask_text(&win, t("Name"), t("Name"), &p.name, t("Save"), true, move |n| change(json!({"name": n})));
        })
    };
    {
        let rename = rename.clone();
        named.connect_clicked(move |_| rename());
    }
    {
        let (win, client) = (win.clone(), client.clone());
        more.connect_clicked(move |_| {
            let Some(p) = now.borrow().clone() else { return };
            let mut v = vec![];
            {
                let rename = rename.clone();
                v.push(item("document-edit-symbolic", if p.name.trim().is_empty() { t("Add a name") } else { t("Rename") }, move || rename()));
            }
            {
                let label = match p.birth_date.as_deref().and_then(ymd).and_then(|(y, m, d)| glib::DateTime::from_utc(y, m, d, 0, 0, 0.0).ok()) {
                    Some(d) => f("Change birthday ({a0})", &[("a0", &crate::i18n::format_date(&d, "%e %b %Y").trim())]),
                    None => t("Add birthday").to_string(),
                };
                let (w, change, p) = (win.clone(), change.clone(), p.clone());
                v.push(item("x-office-calendar-symbolic", &label, move || {
                    let change = change.clone();
                    let was = p.birth_date.as_deref().map(|b| b.chars().take(10).collect::<String>()).unwrap_or_default();
                    sheet::ask_text_if(&w, t("Birthday"), t("YYYY-MM-DD (leave empty to clear)"), &was, t("Save"), |s| s.is_empty() || s.len() == 10 && ymd(s).is_some(), move |s| {
                        if s.is_empty() {
                            change(json!({"birthDate": null}));
                        } else {
                            change(json!({"birthDate": s}));
                        }
                    });
                }));
            }
            {
                let (change, on) = (change.clone(), !p.is_favorite);
                v.push(item(if on { "heart-outline-symbolic" } else { "emblem-favorite-symbolic" }, if on { t("Add to favourites") } else { t("Remove from favourites") }, move || change(json!({"isFavorite": on}))));
            }
            {
                let (change, on) = (change.clone(), !p.is_hidden);
                v.push(item(if on { "view-conceal-symbolic" } else { "view-reveal-symbolic" }, if on { t("Hide this person") } else { t("Show this person") }, move || change(json!({"isHidden": on}))));
            }
            {
                let (w, c, load, p) = (win.clone(), client.clone(), load.clone(), p.clone());
                v.push(item("merge-symbolic", t("Merge with another person"), move || merge_sheet(&w, &c, &p, load.clone())));
            }
            if client.at_least(3, 3) {
                let (w, c, load, id) = (win.clone(), client.clone(), load.clone(), p.id.clone());
                v.push(item("system-users-symbolic", t("Share this person"), move || crate::ui::sharing::person(&w, &c, &id, load.clone())));
            }
            sheet::actions(&win, if p.name.trim().is_empty() { t("Unnamed person") } else { &p.name }, v);
        });
    }
    win.push(&page);
}

/// Pick who else is this person: their photos move here.
fn merge_sheet(win: &Window, client: &Client, into: &Person, then: Rc<dyn Fn()>) {
    let (w, c, c2, into) = (win.clone(), client.clone(), client.clone(), into.clone());
    run(win, async move { c.all_people(false).await }, move |mut people| {
        people.retain(|p| p.id != into.id);
        sort_people(&mut people);
        let (w2, c) = (w.clone(), c2.clone());
        let title = f("Merge into {a0}", &[("a0", &person_name(&into))]);
        pick_face(&w, &c2, &title, t("Pick who else these photos show"), people, move |other| {
            let (w3, c, into, then) = (w2.clone(), c.clone(), into.clone(), then.clone());
            sheet::confirm(&w2, &f("Merge {a0}?", &[("a0", &person_name(&other))]), &f("Their faces will belong to {a0}. This can't be undone.", &[("a0", &person_name(&into))]), t("Merge"), false, move || {
                merge_people(&w3, &c, into.id.clone(), vec![other.id.clone()], then.clone());
            });
        });
    });
}

// ---------- Places ----------

pub fn places(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("Places"));
    let flow = gtk::FlowBox::builder().min_children_per_line(2).max_children_per_line(5).selection_mode(gtk::SelectionMode::None).homogeneous(true).column_spacing(8).row_spacing(8).build();
    let g = adw::PreferencesGroup::new();
    g.add(&flow);
    page.add(&g);
    let (w, c) = (win.clone(), client.clone());
    rt::spawn_local(async move {
        let explore = match rt::run(async move { client.get::<Vec<serde_json::Value>>("/search/explore", &[]).await }).await {
            Ok(l) => l,
            Err(e) => {
                page.remove(&g);
                return page.add(&empty_group(FAILED, t("Couldn't load this"), &util::humanize(&e)));
            }
        };
        let cities = explore.iter().find(|e| e["fieldName"] == "exifInfo.city").and_then(|e| e["items"].as_array().cloned()).unwrap_or_default();
        if cities.is_empty() {
            page.remove(&g);
            return page.add(&empty_group("mark-location-symbolic", t("No places yet"), t("Photos that know where they were taken show here, by town.")));
        }
        for item in cities {
            let city = item["value"].as_str().unwrap_or_default().to_string();
            let asset = item["data"]["id"].as_str().unwrap_or_default().to_string();
            let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
            col.append(&thumb(&c, &asset, 140));
            col.append(&gtk::Label::builder().label(&city).ellipsize(gtk::pango::EllipsizeMode::End).build());
            let b = gtk::Button::builder().child(&col).css_classes(["flat"]).build();
            let (w, c) = (w.clone(), c.clone());
            b.connect_clicked(move |_| {
                grid_page(&w, c.clone(), &city, found(&c, json!({"city": city})));
            });
            flow.append(&b);
        }
    });
}

// ---------- Map, with favourites and date filters ----------

/// `album`: only that one's photos (its id and name).
pub fn map(win: &Window, client: Client, album: Option<(String, String)>) {
    #[cfg(feature = "maps")]
    {
        use shumate::prelude::*;
        let registry = shumate::MapSourceRegistry::with_defaults();
        let Some(source) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) else { return };
        let map = shumate::SimpleMap::new();
        map.set_map_source(Some(&source));
        crate::ui::mapdrag::keep(&map);
        // (On a narrow screen it lies over the map's licence line.)
        if let Some(s) = map.scale() {
            s.set_visible(false);
        }
        let Some(vp) = map.viewport() else { return };
        vp.set_zoom_level(3.0);
        let layer = shumate::MarkerLayer::new(&vp);
        map.add_overlay_layer(&layer);
        let header = crate::ui::util::back_bar();
        let fav = gtk::ToggleButton::builder().icon_name("heart-outline-symbolic").tooltip_text(crate::i18n::t("Favourites only")).build();
        let range = gtk::DropDown::from_strings(&[crate::i18n::t("All time"), crate::i18n::t("Last year"), crate::i18n::t("Last 30 days")]);
        if album.is_none() {
            header.pack_end(&fav);
            header.pack_end(&range);
        }
        let title = album.as_ref().map_or(t("Map"), |a| if a.1.trim().is_empty() { t("Untitled") } else { &a.1 });
        win.push(&util::toolbar_page(title, &header, &map));
        let load: Rc<dyn Fn()> = Rc::new({
            let (win, client, layer, map, fav, range) = (win.clone(), client.clone(), layer.clone(), map.clone(), fav.clone(), range.clone());
            move || {
                let mut q: Vec<(&str, String)> = vec![("withPartners", "false".into()), ("withSharedAlbums", "true".into())];
                if fav.is_active() {
                    q.push(("isFavorite", "true".into()));
                }
                let days = [0, 365, 30][range.selected() as usize];
                if days > 0 {
                    if let Some(after) = glib::DateTime::now_utc().ok().and_then(|n| n.add_days(-days).ok()).and_then(|t| t.format_iso8601().ok()) {
                        q.push(("fileCreatedAfter", after.to_string()));
                    }
                }
                let album = album.as_ref().map(|a| a.0.clone());
                let (c, layer, map, win2, client) = (client.clone(), layer.clone(), map.clone(), win.clone(), client.clone());
                let q2: Vec<(&'static str, String)> = q.into_iter().map(|(k, v)| (match k { "withPartners" => "withPartners", "withSharedAlbums" => "withSharedAlbums", "isFavorite" => "isFavorite", _ => "fileCreatedAfter" }, v)).collect();
                run(&win, async move {
                    match album {
                        Some(a) => c.album_markers(&a).await,
                        None => c.get::<Vec<crate::api::models::MapMarker>>("/map/markers", &q2).await,
                    }
                }, move |markers| {
                    layer.remove_all();
                    let mut first = true;
                    for m in markers.into_iter().take(5000) {
                        let dot = gtk::Button::builder().css_classes(["map-dot"]).build();
                        let marker = shumate::Marker::new();
                        marker.set_child(Some(&dot));
                        marker.set_location(m.lat, m.lon);
                        if first {
                            if let Some(inner) = map.map() {
                                inner.center_on(m.lat, m.lon);
                            }
                            first = false;
                        }
                        let (w, c, id) = (win2.clone(), client.clone(), m.id.clone());
                        dot.connect_clicked(move |_| {
                            let a = crate::api::models::Asset::remote(id.clone(), true);
                            crate::ui::viewer::open(&w, c.clone(), vec![a], 0, actions::Place::Photos);
                        });
                        layer.add_marker(&marker);
                    }
                });
            }
        });
        load();
        {
            let load = load.clone();
            fav.connect_toggled(move |_| load());
        }
        range.connect_selected_notify(move |_| load());
    }
    #[cfg(not(feature = "maps"))]
    {
        let _ = (client, album);
        win.toast(crate::i18n::t("This build has no map"));
    }
}

pub fn videos(win: &Window, client: Client) {
    let q = found(&client, json!({"type": "VIDEO", "visibility": "timeline", "order": "desc"}));
    grid_page(win, client, crate::i18n::t("Videos"), q);
}

// ---------- Shared links: copy, change or delete ----------

/// A list page that is filled by `load`: pull down to ask again, "empty" when there is nothing.
fn loaded_page(win: &Window, title: &str) -> (adw::PreferencesPage, adw::HeaderBar, Rc<pull::Refresh>, adw::NavigationPage) {
    let page = adw::PreferencesPage::new();
    let header = crate::ui::util::back_bar();
    let refresh = pull::Refresh::new(&page);
    let nav = util::toolbar_page(title, &header, &refresh.root);
    win.push(&nav);
    (page, header, refresh, nav)
}

/// Pulling `page` down runs `load`; it says itself when it is done (`refresh.end`).
fn pull_loads(page: &adw::PreferencesPage, refresh: &Rc<pull::Refresh>, load: Rc<dyn Fn()>) {
    let refresh = refresh.clone();
    if let Some(l) = pull::list_in(page.upcast_ref()) {
        pull::on_pull(&l, move || {
            if refresh.begin(true) {
                load();
            }
        });
    }
}

fn empty_group(icon: &str, title: &str, text: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::new();
    g.add(&adw::StatusPage::builder().icon_name(icon).title(title).description(glib::markup_escape_text(text)).build());
    g
}

const FAILED: &str = "dialog-warning-symbolic";

/// The list couldn't be asked for: a short message, and as long as nothing was shown the page says it itself.
fn not_loaded(win: &Window, page: &adw::PreferencesPage, group: &RefCell<Option<adw::PreferencesGroup>>, e: &anyhow::Error) {
    if group.borrow().is_some() {
        return win.toast(&util::humanize(e));
    }
    let g = empty_group(FAILED, t("Couldn't load this"), &util::humanize(e));
    page.add(&g);
    group.replace(Some(g));
}

/// What a page without a list says: that there is nothing, or why it couldn't be asked for.
fn status(p: &adw::StatusPage, icon: &str, title: &str, text: &str) {
    p.set_icon_name(Some(icon));
    p.set_title(title);
    p.set_description(Some(&glib::markup_escape_text(text)));
}

pub fn short_date(iso: &str) -> String {
    glib::DateTime::from_iso8601(iso, Some(&glib::TimeZone::utc())).ok().and_then(|d| d.to_local().ok()).map(|d| crate::i18n::format_date(&d, "%e %b %Y").trim().to_string()).unwrap_or_default()
}

// ---------- Shared links ----------

/// "Created … · Expires … · Password · Uploads allowed".
fn link_facts(l: &SharedLink, now: &str) -> String {
    let mut v = vec![f("Created {a0}", &[("a0", &short_date(&l.created_at))])];
    if let Some(e) = &l.expires_at {
        v.push(if e.as_str() < now { t("Expired").to_string() } else { f("Expires {a0}", &[("a0", &short_date(e))]) });
    }
    if l.password.as_ref().is_some_and(|p| !p.is_empty()) {
        v.push(t("Password").into());
    }
    if l.allow_upload {
        v.push(t("Uploads allowed").into());
    }
    v.join("  ·  ")
}

pub fn shared_links(win: &Window, client: Client) {
    let (page, _, refresh, _) = loaded_page(win, t("Shared links"));
    let group: Rc<RefCell<Option<adw::PreferencesGroup>>> = Default::default();
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Default::default();
    let load: Rc<dyn Fn()> = Rc::new({
        let (win, client, page, group, refresh, me) = (win.clone(), client.clone(), page.clone(), group.clone(), refresh.clone(), Rc::downgrade(&me));
        move || {
            let (win, client, page, group, refresh, me) = (win.clone(), client.clone(), page.clone(), group.clone(), refresh.clone(), me.clone());
            rt::spawn_local(async move {
                let c = client.clone();
                let r = rt::run(async move { c.shared_links().await }).await;
                refresh.end();
                let links = match r {
                    Ok(l) => l,
                    Err(e) => return not_loaded(&win, &page, &group, &e),
                };
                if let Some(g) = group.take() {
                    page.remove(&g);
                }
                let g = if links.is_empty() { empty_group("insert-link-symbolic", t("No shared links"), t("Share a link from an album or from selected photos. Anyone with the link can see them.")) } else { adw::PreferencesGroup::new() };
                let now = crate::api::calls::now_iso();
                for l in links {
                    let what = l.album.as_ref().map(|a| a.album_name.clone()).or_else(|| l.description.clone().filter(|d| !d.is_empty())).unwrap_or_else(|| crate::i18n::items(l.assets.len()));
                    let row = adw::ActionRow::builder().title(glib::markup_escape_text(&what)).subtitle(glib::markup_escape_text(&link_facts(&l, &now))).activatable(true).build();
                    let cover = l.album.as_ref().and_then(|a| a.album_thumbnail_asset_id.clone()).or_else(|| l.assets.first().map(|a| a.id.clone()));
                    row.add_prefix(&util::thumb(&client, cover.as_deref(), 48));
                    let copy = gtk::Button::builder().icon_name("edit-copy-symbolic").valign(gtk::Align::Center).tooltip_text(t("Copy link")).css_classes(["flat", "circular"]).build();
                    row.add_suffix(&copy);
                    let url = actions::link_url(&client, &l.key, l.slug.as_deref());
                    let copy_it = {
                        let (w, url) = (win.clone(), url.clone());
                        Rc::new(move || {
                            w.widget().clipboard().set_text(&url);
                            w.toast(t("Link copied"));
                        })
                    };
                    {
                        let copy_it = copy_it.clone();
                        copy.connect_clicked(move |_| copy_it());
                    }
                    let (w, c, me) = (win.clone(), client.clone(), me.clone());
                    row.connect_activated(move |_| {
                        let again: Rc<dyn Fn()> = Rc::new({
                            let me = me.clone();
                            move || {
                                if let Some(f) = me.upgrade().and_then(|m| m.borrow().clone()) {
                                    f();
                                }
                            }
                        });
                        let mut v = vec![];
                        {
                            let copy_it = copy_it.clone();
                            v.push(item("edit-copy-symbolic", t("Copy link"), move || copy_it()));
                        }
                        {
                            let (w, url) = (w.clone(), url.clone());
                            v.push(item("web-browser-symbolic", t("Open link"), move || {
                                crate::data::away::expect_return();
                                gtk::UriLauncher::new(&url).launch(Some(w.widget()), gio::Cancellable::NONE, |_| {})
                            }));
                        }
                        {
                            let (w, c, l, again) = (w.clone(), c.clone(), l.clone(), again.clone());
                            v.push(item("document-edit-symbolic", t("Change options"), move || {
                                let again = again.clone();
                                viewer_extra::edit_link(&w, c.clone(), &l, move || again());
                            }));
                        }
                        if let Some(a) = l.album.clone() {
                            let (w, c) = (w.clone(), c.clone());
                            v.push(item("folder-pictures-symbolic", t("Open album"), move || crate::ui::album::open(&w, c.clone(), a.id.clone(), a.album_name.clone())));
                        }
                        {
                            let (w, c, id, again) = (w.clone(), c.clone(), l.id.clone(), again.clone());
                            v.push(danger("user-trash-symbolic", t("Delete link"), move || {
                                let (c, id, again) = (c.clone(), id.clone(), again.clone());
                                sheet::change_task(&w, t("Link deleted").into(), async move { c.delete_shared_link(&id).await }, move || again());
                            }));
                        }
                        sheet::actions(&w, t("Shared link"), v);
                    });
                    g.add(&row);
                }
                page.add(&g);
                group.replace(Some(g));
            });
        }
    });
    me.replace(Some(load.clone()));
    pull_loads(&page, &refresh, load.clone());
    // Lives as long as the page does.
    page.connect_destroy(move |_| drop(me.take()));
    load();
}

// ---------- Partners ----------

pub fn partners(win: &Window, client: Client) {
    let (page, _, refresh, _) = loaded_page(win, t("Partners"));
    page.add(&adw::PreferencesGroup::builder().description(t("Partners share their whole library (not archived or locked photos). Tap someone to see just their photos. Turn on \"Also in Photos\" only if you want their photos mixed into your own timeline.")).build());
    let groups: Rc<RefCell<Vec<adw::PreferencesGroup>>> = Default::default();
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Default::default();
    let load: Rc<dyn Fn()> = Rc::new({
        let (win, client, page, groups, refresh, me) = (win.clone(), client.clone(), page.clone(), groups.clone(), refresh.clone(), Rc::downgrade(&me));
        move || {
            let (win, client, page, groups, refresh, me) = (win.clone(), client.clone(), page.clone(), groups.clone(), refresh.clone(), me.clone());
            rt::spawn_local(async move {
                let c = client.clone();
                let r = rt::run(async move { tokio::try_join!(c.partners("shared-with"), c.partners("shared-by")) }).await;
                refresh.end();
                let (theirs, ours) = match r {
                    Ok(x) => x,
                    Err(e) if groups.borrow().is_empty() => {
                        let g = empty_group(FAILED, t("Couldn't load this"), &util::humanize(&e));
                        page.add(&g);
                        return groups.borrow_mut().push(g);
                    }
                    Err(e) => return win.toast(&util::humanize(&e)),
                };
                let again: Rc<dyn Fn()> = Rc::new(move || {
                    if let Some(f) = me.upgrade().and_then(|m| m.borrow().clone()) {
                        f();
                    }
                });
                for g in groups.take() {
                    page.remove(&g);
                }
                let with = adw::PreferencesGroup::builder().title(t("Sharing with you")).build();
                if theirs.is_empty() {
                    with.set_description(Some(t("No one yet")));
                }
                for mut p in theirs {
                    if p.name.is_empty() {
                        p.name = p.email.clone();
                    }
                    let row = adw::ActionRow::builder().title(glib::markup_escape_text(&p.name)).subtitle(t("Also in Photos")).activatable(true).build();
                    row.add_prefix(&adw::Avatar::new(40, Some(&p.name), true));
                    let sw = gtk::Switch::builder().active(p.in_timeline.unwrap_or(false)).valign(gtk::Align::Center).tooltip_text(t("Also in Photos")).build();
                    row.add_suffix(&sw);
                    {
                        let (w, c, id) = (win.clone(), client.clone(), p.id.clone());
                        let undo = Rc::new(Cell::new(false));
                        sw.connect_active_notify(move |s| {
                            if undo.replace(false) {
                                return;
                            }
                            let (c, id, on, w, s, undo) = (c.clone(), id.clone(), s.is_active(), w.clone(), s.clone(), undo.clone());
                            rt::spawn_local(async move {
                                match rt::run(async move { c.update_partner(&id, on).await }).await {
                                    Ok(()) => grid::refresh_all(),
                                    Err(e) => {
                                        // Not done: the switch goes back.
                                        undo.set(true);
                                        s.set_active(!on);
                                        w.toast(&util::humanize(&e));
                                    }
                                }
                            });
                        });
                    }
                    let (w, c) = (win.clone(), client.clone());
                    row.connect_activated(move |_| partner_page(&w, c.clone(), &p));
                    with.add(&row);
                }
                let by = adw::PreferencesGroup::builder().title(t("You share with")).build();
                let has: Vec<String> = ours.iter().map(|p| p.id.clone()).collect();
                for mut p in ours {
                    // (No name yet: the e-mail address takes its place, as in the list above.)
                    let mut mail = p.email.clone();
                    if p.name.trim().is_empty() {
                        p.name = std::mem::take(&mut mail);
                    }
                    let row = adw::ActionRow::builder().title(glib::markup_escape_text(&p.name)).subtitle(glib::markup_escape_text(&mail)).build();
                    row.add_prefix(&adw::Avatar::new(40, Some(&p.name), true));
                    let stop = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).tooltip_text(f("Stop sharing with {a0}", &[("a0", &p.name)])).css_classes(["flat", "circular"]).build();
                    row.add_suffix(&stop);
                    let (w, c, again) = (win.clone(), client.clone(), again.clone());
                    stop.connect_clicked(move |_| {
                        let (w2, c, id, again) = (w.clone(), c.clone(), p.id.clone(), again.clone());
                        sheet::confirm(&w, &f("Stop sharing with {a0}?", &[("a0", &p.name)]), &f("{a0} won't see your photos any more.", &[("a0", &p.name)]), t("Stop sharing"), true, move || {
                            let (c, id, again) = (c.clone(), id.clone(), again.clone());
                            run(&w2, async move { c.remove_partner(&id).await }, move |_| again());
                        });
                    });
                    by.add(&row);
                }
                let add = sheet::row("list-add-symbolic", t("Add a partner"));
                {
                    let (w, c, again) = (win.clone(), client.clone(), again.clone());
                    add.connect_activated(move |_| add_partner(&w, &c, &has, again.clone()));
                }
                by.add(&add);
                for g in [with, by] {
                    page.add(&g);
                    groups.borrow_mut().push(g);
                }
            });
        }
    });
    me.replace(Some(load.clone()));
    pull_loads(&page, &refresh, load.clone());
    page.connect_destroy(move |_| drop(me.take()));
    load();
}

/// Someone else gets to see your whole library: asked once more, by name.
fn add_partner(win: &Window, client: &Client, has: &[String], again: Rc<dyn Fn()>) {
    let me = win.account().map(|a| a.user_id).unwrap_or_default();
    let (w, c, c2, has) = (win.clone(), client.clone(), client.clone(), has.to_vec());
    run(win, async move { c.users().await }, move |users| {
        let list = sheet::list();
        let d = sheet::open(&w, t("Share your photos with"), &sheet::scrolling(&list), 0);
        let others: Vec<_> = users.into_iter().filter(|u| u.id != me && !has.contains(&u.id)).collect();
        if others.is_empty() {
            list.append(&adw::ActionRow::builder().title(t("Everyone on this server already has access.")).build());
        }
        for u in others {
            let r = adw::ActionRow::builder().title(glib::markup_escape_text(&u.name)).subtitle(glib::markup_escape_text(&u.email)).activatable(true).build();
            r.add_prefix(&adw::Avatar::new(40, Some(&u.name), true));
            let (w, c, d, again) = (w.clone(), c2.clone(), d.downgrade(), again.clone());
            r.connect_activated(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
                let (w2, c, u2, again) = (w.clone(), c.clone(), u.clone(), again.clone());
                sheet::confirm(&w, &f("Share all your photos with {a0}?", &[("a0", &u.name)]), &f("{a0} will see your whole library, also the photos you add later. Not the archived and locked ones.", &[("a0", &u.name)]), t("Share"), false, move || {
                    let (c, id, again) = (c.clone(), u2.id.clone(), again.clone());
                    sheet::task(&w2, f("Now sharing with {a0}", &[("a0", &u2.name)]), async move { c.add_partner(&id).await }, move || again());
                });
            });
            list.append(&r);
        }
    });
}

/// Only one partner's photos.
fn partner_page(win: &Window, client: Client, p: &Partner) {
    let title = f("{a0}'s photos", &[("a0", &p.name)]);
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(TimelineQuery { user_id: Some(p.id.clone()), visibility: Some("timeline".into()), with_stacked: Some(true), ..Default::default() })));
    g.set_empty("avatar-default-symbolic", &f("{a0} hasn't shared any photos yet", &[("a0", &p.name)]), "");
    let header = crate::ui::util::back_bar();
    header.set_title_widget(Some(&adw::WindowTitle::new(&title, "")));
    actions::attach(win, &client, &g, &header);
    let note = if p.in_timeline.unwrap_or(false) { f("Shared with you by {a0}. Also shown in your Photos tab; turn that off in Partners.", &[("a0", &p.name)]) } else { f("Shared with you by {a0}. Only their photos are here; yours aren't mixed in.", &[("a0", &p.name)]) };
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    col.append(&gtk::Label::builder().label(&note).wrap(true).xalign(0.0).css_classes(["dim-label", "caption"]).margin_start(20).margin_end(20).margin_bottom(8).build());
    col.append(&g.widget);
    win.push(&util::toolbar_page(&title, &header, &col));
}

// ---------- Tags ----------

pub fn tags(win: &Window, client: Client) {
    let (page, _, refresh, nav) = loaded_page(win, t("Tags"));
    let group: Rc<RefCell<Option<adw::PreferencesGroup>>> = Default::default();
    let load: Rc<dyn Fn()> = Rc::new({
        let (win, client, page, refresh) = (win.clone(), client.clone(), page.clone(), refresh.clone());
        move || {
            let (win, client, page, group, refresh) = (win.clone(), client.clone(), page.clone(), group.clone(), refresh.clone());
            rt::spawn_local(async move {
                let c = client.clone();
                let r = rt::run(async move { c.tags().await }).await;
                refresh.end();
                let mut list = match r {
                    Ok(l) => l,
                    Err(e) => return not_loaded(&win, &page, &group, &e),
                };
                list.sort_by_key(|t| t.value.to_lowercase());
                if let Some(g) = group.take() {
                    page.remove(&g);
                }
                let g = if list.is_empty() { empty_group("tag-symbolic", t("No tags yet"), t("Tag photos from their menu, or turn on tags in Immich's settings.")) } else { adw::PreferencesGroup::new() };
                for x in list {
                    let row = sheet::row("tag-symbolic", &x.value);
                    let (w, c) = (win.clone(), client.clone());
                    row.connect_activated(move |_| tag_page(&w, c.clone(), x.id.clone(), x.value.clone()));
                    g.add(&row);
                }
                page.add(&g);
                group.replace(Some(g));
            });
        }
    });
    pull_loads(&page, &refresh, load.clone());
    load();
    // Also when coming back from a tag that was deleted. (Pushed before anything is on screen, the page never says "shown".)
    let away = Rc::new(Cell::new(false));
    let left = away.clone();
    nav.connect_hidden(move |_| left.set(true));
    nav.connect_shown(move |_| {
        if away.replace(false) {
            load();
        }
    });
}

/// The photos with one tag; the tag can be deleted from its menu.
pub fn tag_page(win: &Window, client: Client, id: String, name: String) {
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(TimelineQuery { tag_id: Some(id.clone()), visibility: Some("timeline".into()), with_stacked: Some(true), ..Default::default() })));
    let header = crate::ui::util::back_bar();
    header.set_title_widget(Some(&adw::WindowTitle::new(&name, "")));
    if !crate::data::prefs::load().read_only {
        let del = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text(t("Delete tag")).css_classes(["flat"]).build();
        header.pack_end(&del);
        if client.at_least(3, 2) {
            let b = gtk::Button::builder().icon_name("document-edit-symbolic").tooltip_text(t("Rename tag")).css_classes(["flat"]).build();
            header.pack_end(&b);
            let (win, client, id, name) = (win.clone(), client.clone(), id.clone(), name.clone());
            b.connect_clicked(move |_| {
                let (w, c, id) = (win.clone(), client.clone(), id.clone());
                // (A nested tag keeps its place: only the last part of its name changes.)
                sheet::ask_text(&win, t("Rename tag"), t("Name"), name.rsplit('/').next().unwrap_or(&name), t("Save"), false, move |new| {
                    if new.contains('/') {
                        return w.toast(t("A tag's name can't contain /"));
                    }
                    let (c, id, w2) = (c.clone(), id.clone(), w.clone());
                    // Back to the list, which asks again: the names under it changed too.
                    sheet::task(&w, t("Tag renamed").into(), async move { c.rename_tag(&id, &new).await }, move || {
                        w2.nav().pop();
                    });
                });
            });
        }
        let (win, client, name) = (win.clone(), client.clone(), name.clone());
        del.connect_clicked(move |_| {
            let (w, c, id) = (win.clone(), client.clone(), id.clone());
            sheet::confirm(&win, &f("Delete the tag \"{a0}\"?", &[("a0", &name)]), t("The photos stay; only the tag is removed."), t("Delete"), true, move || {
                let (c, id, w2) = (c.clone(), id.clone(), w.clone());
                sheet::change_task(&w, t("Tag deleted").into(), async move { c.delete_tag(&id).await }, move || {
                    w2.nav().pop();
                });
            });
        });
    }
    actions::attach(win, &client, &g, &header);
    win.push(&util::toolbar_page(&name, &header, &g.widget));
}

// ---------- Folders (the server's folder view) ----------

pub fn folders(win: &Window, client: Client, path: String) {
    let title = if path.is_empty() { crate::i18n::t("Folders").to_string() } else { path.rsplit('/').next().unwrap_or(&path).to_string() };
    let (w, c) = (win.clone(), client.clone());
    run(win, async move {
        let all = client.folder_paths().await?;
        let assets = if path.is_empty() { vec![] } else { client.folder_assets(&path).await? };
        Ok((all, assets, path))
    }, move |(all, assets, path)| {
        // Subfolders directly under `path`.
        let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
        let mut subs: BTreeSet<String> = BTreeSet::new();
        for p in all {
            let rest = if path.is_empty() { p.trim_start_matches('/').to_string() } else if let Some(r) = p.strip_prefix(&prefix) { r.to_string() } else { continue };
            if let Some(first) = rest.split('/').find(|x| !x.is_empty()) {
                subs.insert(if path.is_empty() && p.starts_with('/') { format!("/{first}") } else { format!("{prefix}{first}") });
            }
        }
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_top(6).margin_bottom(6).build();
        for s in &subs {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(s.rsplit('/').next().unwrap_or(s))).activatable(true).build();
            row.add_prefix(&crate::ui::util::row_tile("folder-symbolic"));
            let (w, c, s) = (w.clone(), c.clone(), s.clone());
            row.connect_activated(move |_| folders(&w, c.clone(), s.clone()));
            lb.append(&row);
        }
        if !subs.is_empty() && assets.is_empty() {
            lb.set_valign(gtk::Align::Start);
            col.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&lb).build());
            return w.push(&util::toolbar_page(&title, &crate::ui::util::back_bar(), &col));
        }
        if !subs.is_empty() {
            // (Many folders: they scroll by themselves, the photos keep their room.)
            col.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(260).child(&lb).build());
        }
        let g = Rc::new(grid::Grid::new(&w, c.clone(), grid::Source::List(assets.iter().map(|a| a.to_asset()).collect())));
        col.append(&g.widget);
        w.push(&util::toolbar_page(&title, &crate::ui::util::back_bar(), &col));
    });
}

// ---------- On this device: the phone's folders and what's backed up ----------

pub fn on_this_device(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("On this device"));
    let group = adw::PreferencesGroup::builder().title(crate::i18n::t("Folders on this phone")).build();
    page.add(&group);
    let p = crate::data::prefs::load();
    let backed = crate::backup::backed_up_paths(&client.owner);
    for folder in p.backup_folders {
        let files = crate::backup::media_in(std::path::Path::new(&folder));
        let done = files.iter().filter(|f| backed.contains(&f.display().to_string())).count();
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&folder))
            .subtitle(crate::i18n::f("{a0} photos and videos · {done} backed up", &[("a0", &files.len() as &dyn std::fmt::Display), ("done", &done as &dyn std::fmt::Display)]))
            .activatable(true)
            .build();
        let bar = gtk::ProgressBar::builder().fraction(if files.is_empty() { 0.0 } else { done as f64 / files.len() as f64 }).valign(gtk::Align::Center).width_request(70).build();
        row.add_suffix(&bar);
        let (w, files) = (win.clone(), files.clone());
        let c = client.clone();
        row.connect_activated(move |_| crate::ui::local::folder_page(&w, c.clone(), files.clone()));
        group.add(&row);
    }
}

// ---------- Duplicates ----------

/// What to keep when nothing is chosen: what Immich suggests, else the biggest file.
fn keep_first(g: &DuplicateGroup) -> BTreeSet<String> {
    let ids: BTreeSet<String> = g.suggested_keep_asset_ids.iter().filter(|i| g.assets.iter().any(|a| a.id == **i)).cloned().collect();
    if !ids.is_empty() {
        return ids;
    }
    let size = |a: &AssetDto| a.exif_info.as_ref().and_then(|e| e.file_size_in_byte).unwrap_or(0);
    // The first of the biggest, as on Android.
    g.assets.iter().rev().max_by_key(|a| size(a)).map(|a| BTreeSet::from([a.id.clone()])).unwrap_or_default()
}

/// What is asked of the server for these groups. Never a group nothing would be left of.
fn plan(groups: &[(DuplicateGroup, BTreeSet<String>)]) -> Vec<(String, Vec<String>, Vec<String>)> {
    groups
        .iter()
        .map(|(g, keep)| {
            let (k, r) = g.assets.iter().map(|a| a.id.clone()).partition(|i| keep.contains(i));
            (g.duplicate_id.clone(), k, r)
        })
        .filter(|(_, k, _): &(String, Vec<String>, Vec<String>)| !k.is_empty())
        .collect()
}

fn copy_facts(a: &AssetDto) -> String {
    let e = a.exif_info.clone().unwrap_or_default();
    let mut v = vec![];
    if let (Some(w), Some(h)) = (e.exif_image_width.or(a.width.map(|x| x as i64)), e.exif_image_height.or(a.height.map(|x| x as i64))) {
        if w > 0 && h > 0 {
            v.push(format!("{w} × {h}"));
        }
    }
    if let Some(b) = e.file_size_in_byte {
        v.push(util::bytes(b));
    }
    let day: String = a.file_created_at.chars().take(10).collect();
    // (The day on a line of its own: a copy is too narrow for all three.)
    let facts = v.join("  ·  ");
    if day.is_empty() || facts.is_empty() { facts + &day } else { format!("{facts}\n{day}") }
}

struct Dup {
    group: DuplicateGroup,
    keep: RefCell<BTreeSet<String>>,
    widget: gtk::Box,
}

/// What would be asked of the server for these groups as they are marked now.
fn chosen(groups: &[Rc<Dup>]) -> Vec<(String, Vec<String>, Vec<String>)> {
    plan(&groups.iter().map(|g| (g.group.clone(), g.keep.borrow().clone())).collect::<Vec<_>>())
}

/// How many photos would go. (A group with nothing kept isn't sent.)
fn going(groups: &[Rc<Dup>]) -> usize {
    chosen(groups).iter().map(|g| g.2.len()).sum()
}

struct Dups {
    win: Window,
    client: Client,
    list: gtk::Box,
    summary: gtk::Label,
    none: adw::StatusPage,
    all: gtk::Button,
    refresh: Rc<pull::Refresh>,
    open: RefCell<Vec<Rc<Dup>>>,
}

pub fn duplicates(win: &Window, client: Client) {
    let header = crate::ui::util::back_bar();
    let all = gtk::Button::builder().icon_name("object-select-symbolic").tooltip_text(t("Resolve all")).css_classes(["flat"]).visible(false).build();
    header.pack_end(&all);
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_bottom(32).build();
    let summary = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["dim-label"]).margin_start(20).margin_end(20).margin_top(8).margin_bottom(8).visible(false).build();
    let none = adw::StatusPage::builder().icon_name("edit-copy-symbolic").title(t("No duplicates")).description(t("Immich looks for duplicates when its \"Duplicate detection\" job runs (needs smart search).")).visible(false).build();
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for w in [summary.upcast_ref::<gtk::Widget>(), none.upcast_ref(), list.upcast_ref()] {
        col.append(w);
    }
    let scroll = gtk::ScrolledWindow::builder().child(&col).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    let refresh = pull::Refresh::new(&scroll);
    let page = util::toolbar_page(t("Duplicates"), &header, &refresh.root);
    let d = Rc::new(Dups { win: win.clone(), client, list, summary, none, all: all.clone(), refresh: refresh.clone(), open: Default::default() });
    {
        let d = d.clone();
        pull::on_pull(&scroll, move || {
            if refresh.begin(true) {
                d.load();
            }
        });
    }
    {
        let d = d.clone();
        all.connect_clicked(move |_| {
            let d = d.clone();
            crate::ui::actions::with_trash_known(&d.win.clone(), &d.client.clone(), move || {
                let open = d.open.borrow().clone();
                let bin = going(&open);
                if open.is_empty() || d.asked_for_good(&open, bin) {
                    return;
                }
                let d2 = d.clone();
                sheet::confirm(
                    &d.win,
                    &f("Resolve all {a0}?", &[("a0", &plural("{a0} group", "{a0} groups", open.len()))]),
                    &f("Keeps the selected copy in each group and moves {a0} to the trash.", &[("a0", &plural("{a0} other", "{a0} others", bin))]),
                    t("Resolve all"),
                    true,
                    move || d2.resolve(open.clone()),
                );
            });
        });
    }
    win.push(&page);
    d.load();
}

impl Dups {
    fn load(self: &Rc<Self>) {
        let (this, c) = (self.clone(), self.client.clone());
        rt::spawn_local(async move {
            let r = rt::run(async move { c.duplicates().await }).await;
            this.refresh.end();
            match r {
                Ok(groups) => {
                    while let Some(c) = this.list.first_child() {
                        this.list.remove(&c);
                    }
                    let open = groups
                        .into_iter()
                        .filter(|g| g.assets.len() > 1)
                        .map(|group| {
                            let d = Rc::new(Dup { keep: RefCell::new(keep_first(&group)), group, widget: gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_top(10).margin_bottom(10).build() });
                            this.build(&d);
                            this.list.append(&d.widget);
                            d
                        })
                        .collect();
                    this.open.replace(open);
                    status(&this.none, "edit-copy-symbolic", t("No duplicates"), t("Immich looks for duplicates when its \"Duplicate detection\" job runs (needs smart search)."));
                    this.count();
                }
                Err(e) if this.open.borrow().is_empty() => {
                    status(&this.none, FAILED, t("Couldn't load this"), &util::humanize(&e));
                    this.none.set_visible(true);
                }
                Err(e) => this.win.toast(&util::humanize(&e)),
            }
        });
    }

    fn count(&self) {
        let open = self.open.borrow();
        self.all.set_visible(!open.is_empty());
        self.none.set_visible(open.is_empty());
        self.summary.set_visible(!open.is_empty());
        let photos = open.iter().map(|g| g.group.assets.len()).sum();
        self.summary.set_label(&f("{a0}  ·  {a1}. Tap the copies to keep.", &[("a0", &plural("{a0} group", "{a0} groups", open.len())), ("a1", &plural("{a0} photo", "{a0} photos", photos))]));
    }

    fn build(self: &Rc<Self>, d: &Rc<Dup>) {
        let line = gtk::Box::builder().spacing(10).margin_start(20).margin_end(20).build();
        let says = gtk::Label::builder().xalign(0.0).hexpand(true).wrap(true).css_classes(["caption"]).build();
        let resolve = gtk::Button::builder().label(t("Resolve")).css_classes(["pill", "suggested-action", "dup-act"]).valign(gtk::Align::Center).build();
        let count: Rc<dyn Fn()> = Rc::new({
            let (d, says, resolve) = (Rc::downgrade(d), says.clone(), resolve.clone());
            move || {
                let Some(d) = d.upgrade() else { return };
                let n = d.keep.borrow().len();
                resolve.set_sensitive(n > 0);
                if n == 0 { says.add_css_class("error") } else { says.remove_css_class("error") }
                says.set_label(&if n == 0 { t("Pick at least one to keep").to_string() } else { f("Keep {a0}, trash {a1}", &[("a0", &n), ("a1", &(d.group.assets.len() - n))]) });
            }
        });
        count();
        for a in &d.group.assets {
            let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).width_request(150).build();
            let ov = gtk::Overlay::builder().child(&util::thumb(&self.client, Some(&a.id), 150)).build();
            let tick = gtk::Image::builder().halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["dup-mark"]).build();
            ov.add_overlay(&tick);
            let b = gtk::Button::builder().child(&ov).css_classes(["flat", "dup-pick"]).build();
            let mark = {
                let (b, tick) = (b.clone(), tick.clone());
                move |kept: bool| {
                    tick.set_icon_name(Some(if kept { "object-select-symbolic" } else { "user-trash-symbolic" }));
                    b.set_tooltip_text(Some(if kept { t("Keep") } else { t("Trash") }));
                    if kept { b.add_css_class("kept") } else { b.remove_css_class("kept") }
                }
            };
            mark(d.keep.borrow().contains(&a.id));
            let (weak, id, count) = (Rc::downgrade(d), a.id.clone(), count.clone());
            b.connect_clicked(move |_| {
                let Some(d) = weak.upgrade() else { return };
                let kept = {
                    let mut k = d.keep.borrow_mut();
                    if k.remove(&id) { false } else { k.insert(id.clone()) }
                };
                mark(kept);
                count();
            });
            col.append(&b);
            col.append(&gtk::Label::builder().label(&a.original_file_name).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(16).css_classes(["caption-heading"]).build());
            col.append(&gtk::Label::builder().label(copy_facts(a)).xalign(0.0).wrap(true).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(16).css_classes(["caption", "dim-label"]).build());
            line.append(&col);
        }
        // (As high as the words below the pictures need at the width they get: a scrolled row asks before it knows that, and with
        // large text or long names the day was cut off.)
        line.connect_map(|line| {
            line.set_height_request(-1);
            let wide = line.measure(gtk::Orientation::Horizontal, -1).0;
            line.set_height_request(line.measure(gtk::Orientation::Vertical, wide).1);
        });
        d.widget.append(&gtk::ScrolledWindow::builder().child(&line).vscrollbar_policy(gtk::PolicyType::Never).build());
        // (Goes on with a second line when the words are long or the text is large.)
        let foot = adw::WrapBox::builder().child_spacing(8).line_spacing(6).justify(adw::JustifyMode::Spread).justify_last_line(true).margin_start(20).margin_end(20).margin_top(6).build();
        let not = gtk::Button::builder().label(t("Not duplicates")).css_classes(["flat", "pill", "dup-act"]).valign(gtk::Align::Center).build();
        for w in [says.upcast_ref::<gtk::Widget>(), not.upcast_ref(), resolve.upcast_ref()] {
            foot.append(w);
        }
        d.widget.append(&foot);
        {
            let (this, d) = (self.clone(), Rc::downgrade(d));
            resolve.connect_clicked(move |_| {
                if let Some(d) = d.upgrade() {
                    let this = this.clone();
                    crate::ui::actions::with_trash_known(&this.win.clone(), &this.client.clone(), move || {
                        let group = vec![d];
                        if !this.asked_for_good(&group, going(&group)) {
                            this.resolve(group);
                        }
                    });
                }
            });
        }
        let (this, d) = (self.clone(), Rc::downgrade(d));
        not.connect_clicked(move |_| {
            let Some(d) = d.upgrade() else { return };
            this.set_open(std::slice::from_ref(&d), false);
            let (this, c, id) = (this.clone(), this.client.clone(), d.group.duplicate_id.clone());
            rt::spawn_local(async move {
                match rt::run(async move { c.dismiss_duplicate(&id).await }).await {
                    Ok(()) => this.win.toast(t("Kept all")),
                    Err(e) => {
                        this.set_open(&[d], true);
                        this.win.toast(&util::humanize(&e));
                    }
                }
            });
        });
    }

    /// Takes groups off the page, or puts them back when the server didn't do it.
    fn set_open(&self, groups: &[Rc<Dup>], open: bool) {
        for g in groups {
            g.widget.set_visible(open);
            let mut v = self.open.borrow_mut();
            v.retain(|x| !Rc::ptr_eq(x, g));
            if open {
                v.push(g.clone());
            }
        }
        self.count();
    }

    /// Whether the question was put that `bin` photos go for good: a server whose trash is off keeps nothing of them.
    fn asked_for_good(self: &Rc<Self>, groups: &[Rc<Dup>], bin: usize) -> bool {
        if bin == 0 || crate::ui::actions::server().trash {
            return false;
        }
        let (title, body) = crate::ui::actions::for_good_words(bin);
        let (this, groups) = (self.clone(), groups.to_vec());
        sheet::confirm(&self.win, &title, &body, t("Delete"), true, move || this.resolve(groups.clone()));
        true
    }

    fn resolve(self: &Rc<Self>, groups: Vec<Rc<Dup>>) {
        let ready: Vec<Rc<Dup>> = groups.into_iter().filter(|g| !g.keep.borrow().is_empty()).collect();
        if ready.is_empty() {
            return;
        }
        let asked = chosen(&ready);
        self.set_open(&ready, false);
        let (this, c) = (self.clone(), self.client.clone());
        rt::spawn_local(async move {
            match rt::run(async move { c.resolve_duplicates(&asked).await }).await {
                Ok(r) => {
                    // The server says per group whether it was done: the rest, also what it says nothing about, comes back.
                    let back: Vec<Rc<Dup>> = ready.iter().filter(|g| !r.iter().any(|r| r.id == g.group.duplicate_id && r.success)).cloned().collect();
                    let n = ready.len() - back.len();
                    if n > 0 {
                        this.win.toast(&if n == 1 { t("Duplicates resolved").to_string() } else { plural("{a0} group resolved", "{a0} groups resolved", n) });
                    }
                    if !back.is_empty() {
                        this.set_open(&back, true);
                        this.win.toast(&plural("{a0} group couldn't be resolved", "{a0} groups couldn't be resolved", back.len()));
                    }
                }
                Err(e) => {
                    this.set_open(&ready, true);
                    this.win.toast(&util::humanize(&e));
                }
            }
            grid::refresh_all();
        });
    }
}

// ---------- Available offline ----------

pub fn offline(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("Available offline"));
    let group = adw::PreferencesGroup::builder().description(crate::i18n::t("Albums kept on this phone, viewable without a connection. Keep an album offline from its menu.")).build();
    page.add(&group);
    if crate::data::offline::shut(&client.owner) {
        win.toast(crate::i18n::t("This phone's keyring isn't answering, so these albums can't be opened now. They're still there. Try again in a moment."));
    }
    for album in crate::data::offline::list(&client.owner) {
        let row = adw::ActionRow::builder().title(glib::markup_escape_text(&album.name)).subtitle(crate::i18n::items(album.files.len())).activatable(true).build();
        let del = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Remove from this phone")).css_classes(["flat"]).build();
        row.add_suffix(&del);
        {
            let (group, row2, id, owner) = (group.clone(), row.clone(), album.id.clone(), client.owner.clone());
            del.connect_clicked(move |_| {
                crate::data::offline::remove(&owner, &id);
                group.remove(&row2);
            });
        }
        let (w, c, files) = (win.clone(), client.clone(), album.files.clone());
        row.connect_activated(move |_| crate::ui::local::folder_page(&w, c.clone(), files.iter().map(std::path::PathBuf::from).collect()));
        group.add(&row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::Exif;

    fn copy(id: &str, size: i64) -> AssetDto {
        AssetDto { id: id.into(), exif_info: Some(Exif { file_size_in_byte: Some(size), ..Default::default() }), ..Default::default() }
    }

    #[test]
    fn a_group_always_keeps_something() {
        let g = DuplicateGroup { duplicate_id: "d".into(), assets: vec![copy("a", 5), copy("b", 9), copy("c", 9)], suggested_keep_asset_ids: vec![] };
        assert_eq!(keep_first(&g), BTreeSet::from(["b".to_string()]));
        let s = DuplicateGroup { suggested_keep_asset_ids: vec!["c".into()], ..g.clone() };
        assert_eq!(keep_first(&s), BTreeSet::from(["c".to_string()]));
        // A suggestion that isn't in the group is no suggestion.
        let odd = DuplicateGroup { suggested_keep_asset_ids: vec!["zz".into()], ..g.clone() };
        assert_eq!(keep_first(&odd), BTreeSet::from(["b".to_string()]));
    }

    #[test]
    fn nothing_kept_is_never_sent() {
        let g = DuplicateGroup { duplicate_id: "d".into(), assets: vec![copy("a", 1), copy("b", 2)], suggested_keep_asset_ids: vec![] };
        assert!(plan(&[(g.clone(), BTreeSet::new())]).is_empty());
        assert!(plan(&[(g.clone(), BTreeSet::from(["zz".to_string()]))]).is_empty());
        assert_eq!(plan(&[(g, BTreeSet::from(["a".to_string()]))]), vec![("d".to_string(), vec!["a".to_string()], vec!["b".to_string()])]);
    }

    #[test]
    fn birthdays() {
        assert_eq!(age("1990-04-21", (2020, 4, 20)), Some(29));
        assert_eq!(age("1990-04-21T00:00:00.000Z", (2020, 4, 21)), Some(30));
        assert_eq!(ymd("1990-02-31"), None);
        assert_eq!(ymd("21-04-1990"), None);
        assert_eq!(ymd("é990-04-21"), None);
    }

    #[test]
    fn people_in_android_s_order() {
        let p = |n: &str, f: bool| Person { name: n.into(), is_favorite: f, ..Default::default() };
        let mut v = vec![p("", false), p("bob", false), p("Alice", false), p("Zed", true)];
        sort_people(&mut v);
        assert_eq!(v.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Zed", "Alice", "bob", ""]);
    }
}
