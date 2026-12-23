// SPDX-License-Identifier: GPL-3.0-only
//! The Library's collections (PeopleScreens.kt, PlacesScreens.kt, CollectionScreens.kt,
//! DuplicatesScreen.kt, LocalScreens.kt): people, places, map, videos, shared links,
//! partners, tags, folders, on this device, duplicates and offline albums.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::json;

use crate::api::calls::TimelineQuery;
use crate::api::models::Asset;
use crate::api::Client;
use crate::data::thumbs;
use crate::rt;
use crate::ui::{grid, library, util, viewer_extra, window::Window};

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

fn grid_page(win: &Window, client: Client, title: &str, assets: Vec<Asset>) {
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::List(assets)));
    let header = crate::ui::util::back_bar();
    let t = adw::WindowTitle::new(title, "");
    header.set_title_widget(Some(&t));
    grid::selection_actions(win, &client, &g, &header, t.upcast_ref());
    win.push(&util::toolbar_page(title, &header, &g.widget));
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

pub fn people(win: &Window, client: Client) {
    let flow = gtk::FlowBox::builder().max_children_per_line(6).min_children_per_line(3).selection_mode(gtk::SelectionMode::None).homogeneous(true).valign(gtk::Align::Start).margin_start(12).margin_end(12).margin_top(6).margin_bottom(12).build();
    let header = crate::ui::util::back_bar();
    let select = gtk::ToggleButton::builder().icon_name("selection-mode-symbolic").tooltip_text(crate::i18n::t("Select")).build();
    let hide = gtk::Button::builder().icon_name("view-conceal-symbolic").tooltip_text(crate::i18n::t("Hide")).visible(false).build();
    let merge = gtk::Button::builder().icon_name("merge-symbolic").tooltip_text(crate::i18n::t("Merge into one person")).visible(false).build();
    header.pack_end(&select);
    header.pack_end(&merge);
    header.pack_end(&hide);
    let show_hidden = gtk::ToggleButton::builder().icon_name("view-reveal-symbolic").tooltip_text(crate::i18n::t("Show hidden people")).build();
    header.pack_start(&show_hidden);
    win.push(&util::toolbar_page(crate::i18n::t("People"), &header, &gtk::ScrolledWindow::builder().child(&flow).vexpand(true).build()));
    let chosen: Rc<RefCell<BTreeSet<String>>> = Default::default();
    let load: Rc<dyn Fn()> = Rc::new({
        let (win, client, flow, select, chosen, show_hidden) = (win.clone(), client.clone(), flow.clone(), select.clone(), chosen.clone(), show_hidden.clone());
        move || {
            let (win, client, flow, select, chosen) = (win.clone(), client.clone(), flow.clone(), select.clone(), chosen.clone());
            let with_hidden = show_hidden.is_active();
            let c = client.clone();
            run(&win.clone(), async move { c.get::<crate::api::models::People>("/people", &[("withHidden", with_hidden.to_string()), ("size", "1000".into())]).await }, move |p| {
                while let Some(c) = flow.first_child() {
                    flow.remove(&c);
                }
                for person in p.people {
                    let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
                    let name = if person.name.is_empty() { crate::i18n::t("Add a name").to_string() } else { person.name.clone() };
                    let av = adw::Avatar::new(72, Some(&person.name), !person.name.is_empty());
                    viewer_extra::load_person_avatar(&client, &person.id, &av);
                    if person.is_hidden {
                        av.set_opacity(0.4);
                    }
                    col.append(&av);
                    col.append(&gtk::Label::builder().label(&name).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(if person.name.is_empty() { vec!["dim-label"] } else { vec![] }).build());
                    let btn = gtk::ToggleButton::builder().child(&col).css_classes(["flat"]).build();
                    let (win, client, select, chosen, pid, pname) = (win.clone(), client.clone(), select.clone(), chosen.clone(), person.id.clone(), person.name.clone());
                    btn.connect_clicked(move |b| {
                        if select.is_active() {
                            if b.is_active() { chosen.borrow_mut().insert(pid.clone()); } else { chosen.borrow_mut().remove(&pid); }
                            return;
                        }
                        b.set_active(false);
                        person_page(&win, client.clone(), pid.clone(), pname.clone());
                    });
                    flow.append(&btn);
                }
            });
        }
    });
    load();
    {
        let load = load.clone();
        show_hidden.connect_toggled(move |_| load());
    }
    {
        let (hide, merge, chosen, load) = (hide.clone(), merge.clone(), chosen.clone(), load.clone());
        select.connect_toggled(move |s| {
            hide.set_visible(s.is_active());
            merge.set_visible(s.is_active());
            if !s.is_active() {
                chosen.borrow_mut().clear();
                load();
            }
        });
    }
    {
        let (win, client, chosen, select) = (win.clone(), client.clone(), chosen.clone(), select.clone());
        hide.connect_clicked(move |_| {
            let ids: Vec<String> = chosen.borrow().iter().cloned().collect();
            let (c, select, w) = (client.clone(), select.clone(), win.clone());
            run(&win, async move {
                for id in &ids {
                    c.update_person(id, json!({"isHidden": true})).await?;
                }
                Ok(ids.len())
            }, move |n| {
                w.toast(&crate::i18n::f("{n} hidden", &[("n", &n as &dyn std::fmt::Display)]));
                select.set_active(false);
            });
        });
    }
    {
        let (win, client, chosen, select) = (win.clone(), client.clone(), chosen.clone(), select.clone());
        merge.connect_clicked(move |_| {
            let ids: Vec<String> = chosen.borrow().iter().cloned().collect();
            if ids.len() < 2 {
                return win.toast(crate::i18n::t("Pick two or more people to merge"));
            }
            let (c, select, w) = (client.clone(), select.clone(), win.clone());
            let (into, rest) = (ids[0].clone(), ids[1..].to_vec());
            run(&win, async move { c.merge_people(&into, &rest).await }, move |_| {
                w.toast(crate::i18n::t("Merged"));
                select.set_active(false);
            });
        });
    }
}

/// One person's photos, with rename, hide, favourite and birth date.
pub fn person_page(win: &Window, client: Client, id: String, name: String) {
    let title = if name.is_empty() { crate::i18n::t("Unnamed").to_string() } else { name.clone() };
    let header = crate::ui::util::back_bar();
    let t = adw::WindowTitle::new(&title, "");
    header.set_title_widget(Some(&t));
    let menu = gio::Menu::new();
    menu.append(Some(crate::i18n::t("Rename")), Some("person.rename"));
    menu.append(Some(crate::i18n::t("Hide")), Some("person.hide"));
    menu.append(Some(crate::i18n::t("Favourite")), Some("person.favorite"));
    menu.append(Some(crate::i18n::t("Merge with…")), Some("person.merge"));
    header.pack_end(&gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(crate::i18n::t("More")).menu_model(&menu).build());
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(TimelineQuery { person_id: Some(id.clone()), ..Default::default() })));
    grid::selection_actions(win, &client, &g, &header, t.upcast_ref());
    let page = util::toolbar_page(&title, &header, &g.widget);
    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, f: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(move |_, _| f());
        group.add_action(&a);
    };
    {
        let (win, client, id, t) = (win.clone(), client.clone(), id.clone(), t.clone());
        add("rename", Box::new(move || {
            let (win2, client, id, t) = (win.clone(), client.clone(), id.clone(), t.clone());
            library::ask_name(&win, crate::i18n::t("Name"), move |n| {
                let (c, id, t, n2) = (client.clone(), id.clone(), t.clone(), n.clone());
                run(&win2, async move { c.update_person(&id, json!({"name": n})).await }, move |_| t.set_title(&n2));
            });
        }));
    }
    for (action, field, msg) in [("hide", "isHidden", crate::i18n::t("Hidden")), ("favorite", "isFavorite", crate::i18n::t("Added to favourites"))] {
        let (win, client, id) = (win.clone(), client.clone(), id.clone());
        add(action, Box::new(move || {
            let (c, id, w) = (client.clone(), id.clone(), win.clone());
            run(&win, async move { c.update_person(&id, json!({field: true})).await }, move |_| w.toast(msg));
        }));
    }
    {
        let (win, client, id) = (win.clone(), client.clone(), id.clone());
        add("merge", Box::new(move || {
            let (w, c, id) = (win.clone(), client.clone(), id.clone());
            viewer_extra::pick_person(&win, client.clone(), move |other| {
                let (c2, id, w2) = (c.clone(), id.clone(), w.clone());
                run(&w, async move { c2.merge_people(&id, &[other]).await }, move |_| w2.toast(crate::i18n::t("Merged")));
            });
        }));
    }
    page.insert_action_group("person", Some(&group));
    win.push(&page);
}

// ---------- Places ----------

pub fn places(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("Places"));
    let flow = gtk::FlowBox::builder().min_children_per_line(2).max_children_per_line(5).selection_mode(gtk::SelectionMode::None).homogeneous(true).column_spacing(8).row_spacing(8).build();
    let g = adw::PreferencesGroup::new();
    g.add(&flow);
    page.add(&g);
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.get::<Vec<serde_json::Value>>("/search/explore", &[]).await }, move |explore| {
        let cities = explore.iter().find(|e| e["fieldName"] == "exifInfo.city").and_then(|e| e["items"].as_array().cloned()).unwrap_or_default();
        if cities.is_empty() {
            g.set_description(Some(crate::i18n::t("Nothing here")));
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
                let (c2, c3, city2, w2, city3) = (c.clone(), c.clone(), city.clone(), w.clone(), city.clone());
                run(&w, async move { c2.metadata_search(json!({"city": city2, "size": 1000})).await }, move |r| {
                    grid_page(&w2, c3, &city3, r.items.iter().map(|a| a.to_asset()).collect());
                });
            });
            flow.append(&b);
        }
    });
}

// ---------- Map, with favourites and date filters ----------

pub fn map(win: &Window, client: Client) {
    #[cfg(feature = "maps")]
    {
        use shumate::prelude::*;
        let registry = shumate::MapSourceRegistry::with_defaults();
        let Some(source) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) else { return };
        let map = shumate::SimpleMap::new();
        map.set_map_source(Some(&source));
        let Some(vp) = map.viewport() else { return };
        vp.set_zoom_level(3.0);
        let layer = shumate::MarkerLayer::new(&vp);
        map.add_overlay_layer(&layer);
        let header = crate::ui::util::back_bar();
        let fav = gtk::ToggleButton::builder().icon_name("heart-outline-symbolic").tooltip_text(crate::i18n::t("Favourites only")).build();
        let range = gtk::DropDown::from_strings(&[crate::i18n::t("All time"), crate::i18n::t("Last year"), crate::i18n::t("Last 30 days")]);
        header.pack_end(&fav);
        header.pack_end(&range);
        win.push(&util::toolbar_page(crate::i18n::t("Map"), &header, &map));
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
                let (c, layer, map, win2, client) = (client.clone(), layer.clone(), map.clone(), win.clone(), client.clone());
                let q2: Vec<(&'static str, String)> = q.into_iter().map(|(k, v)| (match k { "withPartners" => "withPartners", "withSharedAlbums" => "withSharedAlbums", "isFavorite" => "isFavorite", _ => "fileCreatedAfter" }, v)).collect();
                run(&win, async move { c.get::<Vec<crate::api::models::MapMarker>>("/map/markers", &q2).await }, move |markers| {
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
                            let a = Asset::remote(id.clone(), true);
                            crate::ui::viewer::open(&w, c.clone(), vec![a], 0, false);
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
        let _ = client;
        win.toast(crate::i18n::t("This build has no map"));
    }
}

pub fn videos(win: &Window, client: Client) {
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.metadata_search(json!({"type": "VIDEO", "size": 1000, "order": "desc"})).await }, move |r| {
        grid_page(&w, c, crate::i18n::t("Videos"), r.items.iter().map(|a| a.to_asset()).collect());
    });
}

// ---------- Shared links: copy, change or delete ----------

pub fn shared_links(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("Shared links"));
    let group = adw::PreferencesGroup::new();
    page.add(&group);
    let base = client.base.trim_end_matches("/api").to_string();
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.shared_links().await }, move |links| {
        if links.is_empty() {
            group.set_description(Some(crate::i18n::t("No shared links yet. Share an album or photos to make one.")));
        }
        for l in links {
            let what = l.album.as_ref().map(|a| a.album_name.clone()).unwrap_or_else(|| crate::i18n::f("{a0} photos", &[("a0", &l.assets.len() as &dyn std::fmt::Display)]));
            let expires = l.expires_at.as_deref().map(|e| crate::i18n::f("Expires {a0}", &[("a0", &util::date_label(e) as &dyn std::fmt::Display)])).unwrap_or_else(|| crate::i18n::t("Never expires").into());
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&l.description.clone().filter(|d| !d.is_empty()).unwrap_or(what)))
                .subtitle(glib::markup_escape_text(&format!("{expires}{}{}", if l.password.is_some() { crate::i18n::t(" · Password") } else { "" }, if l.allow_download { "" } else { crate::i18n::t(" · No downloads") })))
                .build();
            let url = format!("{base}/share/{}", l.slug.clone().unwrap_or(l.key.clone()));
            let copy = gtk::Button::builder().icon_name("edit-copy-symbolic").valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Copy")).css_classes(["flat"]).build();
            let dl = gtk::Button::builder().icon_name(if l.allow_download { "folder-download-symbolic" } else { "action-unavailable-symbolic" }).valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Allow downloads")).css_classes(["flat"]).build();
            let del = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Delete")).css_classes(["flat"]).build();
            row.add_suffix(&copy);
            row.add_suffix(&dl);
            row.add_suffix(&del);
            {
                let w = w.clone();
                copy.connect_clicked(move |b| {
                    b.clipboard().set_text(&url);
                    w.toast(crate::i18n::t("Link copied"));
                });
            }
            {
                let (w, c, id, allow) = (w.clone(), c.clone(), l.id.clone(), l.allow_download);
                dl.connect_clicked(move |b| {
                    let (c, id, b2, w2) = (c.clone(), id.clone(), b.clone(), w.clone());
                    run(&w, async move { c.update_shared_link(&id, json!({"allowDownload": !allow})).await }, move |_| {
                        b2.set_icon_name(if !allow { "folder-download-symbolic" } else { "action-unavailable-symbolic" });
                        w2.toast(if !allow { crate::i18n::t("Downloads allowed") } else { crate::i18n::t("Downloads turned off") });
                    });
                });
            }
            {
                let (w, c, id, group, row2) = (w.clone(), c.clone(), l.id.clone(), group.clone(), row.clone());
                del.connect_clicked(move |_| {
                    let (c, id, group, row2) = (c.clone(), id.clone(), group.clone(), row2.clone());
                    run(&w, async move { c.delete_shared_link(&id).await }, move |_| group.remove(&row2));
                });
            }
            group.add(&row);
        }
    });
}

// ---------- Partners ----------

pub fn partners(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("Partners"));
    let group = adw::PreferencesGroup::builder().title(crate::i18n::t("Sharing with you")).description(crate::i18n::t("Tap someone to see only their photos.")).build();
    page.add(&group);
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.partners("shared-with").await }, move |list| {
        if list.is_empty() {
            group.set_description(Some(crate::i18n::t("Nobody shares their photos with you. In Immich's web app, a partner can share theirs with you.")));
        }
        for p in list {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&p.name)).subtitle(glib::markup_escape_text(&p.email)).activatable(true).build();
            let sw = gtk::Switch::builder().active(p.in_timeline.unwrap_or(false)).valign(gtk::Align::Center).tooltip_text(crate::i18n::t("In your timeline")).build();
            row.add_suffix(&sw);
            {
                let (w, c, id) = (w.clone(), c.clone(), p.id.clone());
                sw.connect_active_notify(move |s| {
                    let (c, id, on) = (c.clone(), id.clone(), s.is_active());
                    run(&w, async move { c.update_partner(&id, on).await }, |_| {});
                });
            }
            let (w, c, id, name) = (w.clone(), c.clone(), p.id.clone(), p.name.clone());
            row.connect_activated(move |_| library::open_collection(&w, c.clone(), &name, TimelineQuery { user_id: Some(id.clone()), ..Default::default() }));
            group.add(&row);
        }
    });
}

// ---------- Tags ----------

pub fn tags(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("Tags"));
    let group = adw::PreferencesGroup::new();
    page.add(&group);
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.tags().await }, move |list| {
        if list.is_empty() {
            group.set_description(Some(crate::i18n::t("No tags yet.")));
        }
        for t in list {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&t.value)).activatable(true).build();
            row.add_prefix(&crate::ui::util::row_tile("tag-symbolic"));
            let (w, c, id, name) = (w.clone(), c.clone(), t.id.clone(), t.value.clone());
            row.connect_activated(move |_| library::open_collection(&w, c.clone(), &name, TimelineQuery { tag_id: Some(id.clone()), ..Default::default() }));
            group.add(&row);
        }
    });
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
        if !subs.is_empty() {
            col.append(&lb);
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
    let backed = crate::backup::backed_up_paths();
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

pub fn duplicates(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("Duplicates"));
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { client.duplicates().await }, move |groups| {
        if groups.is_empty() {
            let g = adw::PreferencesGroup::builder().description(crate::i18n::t("Immich found no duplicates.")).build();
            page.add(&g);
        }
        for dg in groups {
            let g = adw::PreferencesGroup::builder().title(crate::i18n::f("{a0} copies", &[("a0", &dg.assets.len() as &dyn std::fmt::Display)])).build();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let keep: Rc<RefCell<BTreeSet<String>>> = Rc::new(RefCell::new(dg.suggested_keep_asset_ids.iter().cloned().collect()));
            for a in &dg.assets {
                let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
                col.append(&thumb(&c, &a.id, 110));
                let size = a.exif_info.as_ref().and_then(|e| e.file_size_in_byte).map(util::bytes).unwrap_or_default();
                let dims = a.exif_info.as_ref().and_then(|e| e.exif_image_width.zip(e.exif_image_height)).map(|(w, h)| format!("{w}×{h}")).unwrap_or_default();
                col.append(&gtk::Label::builder().label(format!("{dims}\n{size}")).justify(gtk::Justification::Center).css_classes(["caption"]).build());
                let k = gtk::CheckButton::builder().label(crate::i18n::t("Keep")).active(keep.borrow().contains(&a.id)).halign(gtk::Align::Center).build();
                let (keep, id) = (keep.clone(), a.id.clone());
                k.connect_toggled(move |b| {
                    if b.is_active() { keep.borrow_mut().insert(id.clone()); } else { keep.borrow_mut().remove(&id); }
                });
                col.append(&k);
                row.append(&col);
            }
            g.add(&gtk::ScrolledWindow::builder().child(&row).vscrollbar_policy(gtk::PolicyType::Never).build());
            let resolve = gtk::Button::builder().label(crate::i18n::t("Keep the chosen, trash the rest")).css_classes(["pill"]).halign(gtk::Align::Center).margin_top(8).build();
            g.add(&resolve);
            let (w, c, all, page2, g2, dup_id) = (w.clone(), c.clone(), dg.assets.iter().map(|a| a.id.clone()).collect::<Vec<_>>(), page.clone(), g.clone(), dg.duplicate_id.clone());
            resolve.connect_clicked(move |_| {
                let keep_ids: Vec<String> = keep.borrow().iter().cloned().collect();
                if keep_ids.is_empty() {
                    return w.toast(crate::i18n::t("Keep at least one"));
                }
                let trash: Vec<String> = all.iter().filter(|a| !keep_ids.contains(a)).cloned().collect();
                let (c, page2, g2, dup_id) = (c.clone(), page2.clone(), g2.clone(), dup_id.clone());
                run(&w, async move {
                    c.send_unit(reqwest::Method::POST, "/duplicates/resolve", Some(&json!({"groups": [{"duplicateId": dup_id, "keepAssetIds": keep_ids, "trashAssetIds": trash}]}))).await
                }, move |_| page2.remove(&g2));
            });
            page.add(&g);
        }
    });
}

// ---------- Available offline ----------

pub fn offline(win: &Window, client: Client) {
    let (page, _) = list_page(win, crate::i18n::t("Available offline"));
    let group = adw::PreferencesGroup::builder().description(crate::i18n::t("Albums kept on this phone, viewable without a connection. Keep an album offline from its menu.")).build();
    page.add(&group);
    for album in crate::data::offline::list() {
        let row = adw::ActionRow::builder().title(glib::markup_escape_text(&album.name)).subtitle(crate::i18n::f("{a0} items", &[("a0", &album.files.len() as &dyn std::fmt::Display)])).activatable(true).build();
        let del = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).tooltip_text(crate::i18n::t("Remove from this phone")).css_classes(["flat"]).build();
        row.add_suffix(&del);
        {
            let (group, row2, id) = (group.clone(), row.clone(), album.id.clone());
            del.connect_clicked(move |_| {
                crate::data::offline::remove(&id);
                group.remove(&row2);
            });
        }
        let (w, c, files) = (win.clone(), client.clone(), album.files.clone());
        row.connect_activated(move |_| crate::ui::local::folder_page(&w, c.clone(), files.iter().map(std::path::PathBuf::from).collect()));
        group.add(&row);
    }
}
