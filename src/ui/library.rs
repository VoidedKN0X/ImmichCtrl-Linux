// SPDX-License-Identifier: GPL-3.0-only
//! The Library tab (LibraryScreen.kt): collections and albums.

use std::rc::Rc;

use adw::prelude::*;

use crate::api::calls::TimelineQuery;
use crate::api::models::Album;
use crate::api::Client;
use crate::data::thumbs;
use crate::rt;
use crate::ui::{grid, util, window::Window};

/// Opens a grid of `query` as its own page, with selection actions (and Empty trash).
pub fn open_collection(win: &Window, client: Client, title: &str, query: TimelineQuery) {
    let header = adw::HeaderBar::new();
    let t = adw::WindowTitle::new(title, "");
    header.set_title_widget(Some(&t));
    let trash = query.is_trashed == Some(true);
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(query)));
    grid::selection_actions(win, &client, &g, &header, t.upcast_ref());
    if trash {
        let menu = gtk::gio::Menu::new();
        menu.append(Some("Restore everything"), Some("trash.restore"));
        menu.append(Some("Empty trash"), Some("trash.empty"));
        let mb = gtk::MenuButton::builder().icon_name("view-more-symbolic").menu_model(&menu).build();
        header.pack_end(&mb);
        let group = gtk::gio::SimpleActionGroup::new();
        for (name, empty) in [("restore", false), ("empty", true)] {
            let a = gtk::gio::SimpleAction::new(name, None);
            let (win, client, g) = (win.clone(), client.clone(), g.clone());
            a.connect_activate(move |_, _| {
                let (win, client, g) = (win.clone(), client.clone(), g.clone());
                rt::spawn_local(async move {
                    let c = client.clone();
                    let r = rt::run(async move { if empty { c.empty_trash().await } else { c.restore_trash().await } }).await;
                    match r {
                        Ok(()) => {
                            win.toast(if empty { "Trash emptied" } else { "Everything restored" });
                            g.reload();
                        }
                        Err(e) => win.toast(&util::humanize(&e)),
                    }
                });
            });
            group.add_action(&a);
        }
        header.insert_action_group("trash", Some(&group));
    }
    win.push(&util::toolbar_page(title, &header, &g.widget));
}

pub fn view(win: &Window) -> gtk::Widget {
    let Some(client) = win.client() else { return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() };
    let page = adw::PreferencesPage::new();
    page.set_margin_bottom(80);

    // Collections, as tiles (FlowBox, two per row on a phone).
    let tiles = gtk::FlowBox::builder().max_children_per_line(4).min_children_per_line(2).selection_mode(gtk::SelectionMode::None).column_spacing(8).row_spacing(8).homogeneous(true).build();
    let items: Vec<(&str, &str, TimelineQuery)> = vec![
        ("Favourites", "starred-symbolic", TimelineQuery { is_favorite: Some(true), ..Default::default() }),
        ("Archive", "package-x-generic-symbolic", TimelineQuery { visibility: Some("archive".into()), ..Default::default() }),
        ("Trash", "user-trash-symbolic", TimelineQuery { is_trashed: Some(true), ..Default::default() }),
        ("Locked folder", "system-lock-screen-symbolic", TimelineQuery { visibility: Some("locked".into()), ..Default::default() }),
    ];
    for (label, icon, q) in items {
        let tile = tile(label, icon);
        let (win, client) = (win.clone(), client.clone());
        let label = label.to_string();
        tile.connect_clicked(move |_| {
            if label == "Locked folder" {
                unlock_then(&win, client.clone(), {
                    let (win, client, q) = (win.clone(), client.clone(), q.clone());
                    move || open_collection(&win, client.clone(), "Locked folder", q.clone())
                });
            } else {
                open_collection(&win, client.clone(), &label, q.clone());
            }
        });
        tiles.append(&tile);
    }
    {
        let t = tile("Videos", "video-x-generic-symbolic");
        let (win, client) = (win.clone(), client.clone());
        t.connect_clicked(move |_| {
            let (win, client) = (win.clone(), client.clone());
            rt::spawn_local(async move {
                let c = client.clone();
                match rt::run(async move { c.metadata_search(serde_json::json!({"type": "VIDEO", "size": 500})).await }).await {
                    Ok(r) => {
                        let g = Rc::new(grid::Grid::new(&win, client, grid::Source::List(r.items.iter().map(|a| a.to_asset()).collect())));
                        win.push(&util::toolbar_page("Videos", &adw::HeaderBar::new(), &g.widget));
                    }
                    Err(e) => win.toast(&util::humanize(&e)),
                }
            });
        });
        tiles.append(&t);
    }
    {
        let t = tile("People", "system-users-symbolic");
        let (win, client) = (win.clone(), client.clone());
        t.connect_clicked(move |_| {
            let w = people_strip(&win, client.clone());
            win.push(&util::toolbar_page("People", &adw::HeaderBar::new(), &w));
        });
        tiles.append(&t);
    }
    #[cfg(feature = "maps")]
    if crate::data::prefs::load().show_maps {
        let t = tile("Map", "mark-location-symbolic");
        let (win, client) = (win.clone(), client.clone());
        t.connect_clicked(move |_| crate::ui::library::map_page(&win, client.clone()));
        tiles.append(&t);
    }
    let tg = adw::PreferencesGroup::new();
    tg.add(&tiles);
    page.add(&tg);

    // Albums.
    let albums = adw::PreferencesGroup::builder().title("Albums").build();
    let new = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text("New album").css_classes(["flat"]).build();
    albums.set_header_suffix(Some(&new));
    page.add(&albums);
    {
        let (win, client, albums) = (win.clone(), client.clone(), albums.clone());
        new.connect_clicked(move |_| {
            let (win2, client, albums) = (win.clone(), client.clone(), albums.clone());
            ask_name(&win, "New album", move |name| {
                let win = win2.clone();
                let (win, client, albums) = (win.clone(), client.clone(), albums.clone());
                rt::spawn_local(async move {
                    let c = client.clone();
                    match rt::run(async move { c.create_album(&name, &[]).await }).await {
                        Ok(a) => albums.add(&album_row(&win, &client, a)),
                        Err(e) => win.toast(&util::humanize(&e)),
                    }
                });
            });
        });
    }
    {
        let (win, client) = (win.clone(), client.clone());
        rt::spawn_local(async move {
            let c = client.clone();
            match rt::run(async move { c.albums(None).await }).await {
                Ok(mut list) => {
                    list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
                    if list.is_empty() {
                        albums.set_description(Some("No albums yet. Tap + to make one."));
                    }
                    for a in list {
                        albums.add(&album_row(&win, &client, a));
                    }
                }
                Err(e) => win.toast(&util::humanize(&e)),
            }
        });
    }
    page.upcast()
}

fn tile(label: &str, icon: &str) -> gtk::Button {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    b.append(&gtk::Image::from_icon_name(icon));
    b.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).build());
    gtk::Button::builder().child(&b).css_classes(["card", "ctrl-tile"]).build()
}

fn album_row(win: &Window, client: &Client, a: Album) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(gtk::glib::markup_escape_text(&a.album_name))
        .subtitle(format!("{} items{}", a.asset_count, if a.shared { " · Shared" } else { "" }))
        .activatable(true)
        .build();
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).width_request(56).height_request(56).css_classes(["album-thumb"]).build();
    if let Some(id) = &a.album_thumbnail_asset_id {
        let p = pic.downgrade();
        thumbs::load(client, id, thumbs::Size::Thumb, move |t| {
            if let (Some(p), Some(t)) = (p.upgrade(), t) {
                p.set_paintable(Some(&t));
            }
        });
    }
    let frame = gtk::Frame::builder().child(&pic).css_classes(["album-thumb"]).valign(gtk::Align::Center).overflow(gtk::Overflow::Hidden).build();
    row.add_prefix(&frame);
    let (win, client) = (win.clone(), client.clone());
    row.connect_activated(move |_| {
        open_collection(&win, client.clone(), &a.album_name, TimelineQuery { album_id: Some(a.id.clone()), ..Default::default() });
    });
    row
}

/// People with faces, as a grid of named circles; tap one for their photos.
pub fn people_strip(win: &Window, client: Client) -> gtk::Widget {
    let flow = gtk::FlowBox::builder().max_children_per_line(6).min_children_per_line(3).selection_mode(gtk::SelectionMode::None).homogeneous(true).margin_start(12).margin_end(12).margin_top(6).build();
    let scroller = gtk::ScrolledWindow::builder().child(&flow).vexpand(true).build();
    let win = win.clone();
    rt::spawn_local(async move {
        let c = client.clone();
        let Ok(p) = rt::run(async move { c.people().await }).await else { return };
        for person in p.people.into_iter().filter(|p| !p.is_hidden).take(200) {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
            let av = adw::Avatar::new(72, Some(if person.name.is_empty() { "?" } else { &person.name }), person.name.is_empty());
            let name = if person.name.is_empty() { "Unnamed".to_string() } else { person.name.clone() };
            b.append(&av);
            b.append(&gtk::Label::builder().label(&name).ellipsize(gtk::pango::EllipsizeMode::End).build());
            // Person thumbnails come from /people/{id}/thumbnail.
            let (c2, id, av2) = (client.clone(), person.id.clone(), av.downgrade());
            rt::spawn_local(async move {
                let bytes = rt::run(async move { c2.bytes(&format!("/people/{id}/thumbnail"), &[]).await.ok() }).await;
                if let (Some(b), Some(av)) = (bytes, av2.upgrade()) {
                    if let Ok(t) = gtk::gdk::Texture::from_bytes(&gtk::glib::Bytes::from_owned(b)) {
                        av.set_custom_image(Some(&t));
                    }
                }
            });
            let btn = gtk::Button::builder().child(&b).css_classes(["flat"]).build();
            let (win, client, pid) = (win.clone(), client.clone(), person.id.clone());
            btn.connect_clicked(move |_| open_collection(&win, client.clone(), &name, TimelineQuery { person_id: Some(pid.clone()), ..Default::default() }));
            flow.append(&btn);
        }
    });
    scroller.upcast()
}

/// Lets you pick an album (or make a new one) for `ids`.
pub fn pick_album(win: &Window, client: Client, ids: Vec<String>, done: impl Fn() + 'static) {
    let done = Rc::new(done);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).margin_bottom(12).build();
    let scroller = gtk::ScrolledWindow::builder().child(&list).min_content_height(360).build();
    let dialog = adw::Dialog::builder().title("Add to album").content_height(480).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&scroller));
    dialog.set_child(Some(&tv));
    let add: Rc<dyn Fn(&gtk::ListBox, &str, Option<String>)> = Rc::new({
        let (win, client, ids, done, dialog) = (win.clone(), client.clone(), ids.clone(), done.clone(), dialog.clone());
        move |list: &gtk::ListBox, title: &str, album: Option<String>| {
            let row = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(title)).activatable(true).build();
            let (win, client, ids, done, dialog) = (win.clone(), client.clone(), ids.clone(), done.clone(), dialog.clone());
            row.connect_activated(move |_| {
                dialog.close();
                let go = {
                    let (win, client, ids, done) = (win.clone(), client.clone(), ids.clone(), done.clone());
                    move |album: Option<String>, name: Option<String>| {
                        let (win, client, ids, done) = (win.clone(), client.clone(), ids.clone(), done.clone());
                        rt::spawn_local(async move {
                            let c = client.clone();
                            let n = ids.len();
                            let r = rt::run(async move {
                                match (album, name) {
                                    (Some(a), _) => c.add_to_album(&a, &ids).await,
                                    (None, Some(name)) => c.create_album(&name, &ids).await.map(|_| ()),
                                    _ => Ok(()),
                                }
                            })
                            .await;
                            match r {
                                Ok(()) => {
                                    win.toast(&format!("Added {n} to the album"));
                                    done();
                                }
                                Err(e) => win.toast(&util::humanize(&e)),
                            }
                        });
                    }
                };
                match album.clone() {
                    Some(a) => go(Some(a), None),
                    None => ask_name(&win, "New album", move |name| go(None, Some(name.clone()))),
                }
            });
            list.append(&row);
        }
    });
    add(&list, "＋ New album", None);
    let (list2, client2) = (list.clone(), client.clone());
    rt::spawn_local(async move {
        let c = client2.clone();
        if let Ok(albums) = rt::run(async move { c.albums(None).await }).await {
            for a in albums {
                add(&list2, &a.album_name, Some(a.id));
            }
        }
    });
    dialog.present(Some(win.widget()));
}

pub fn ask_name(win: &Window, title: &str, then: impl Fn(String) + 'static) {
    let entry = gtk::Entry::builder().placeholder_text("Album name").activates_default(true).build();
    let d = adw::AlertDialog::new(Some(title), None);
    d.set_extra_child(Some(&entry));
    d.add_responses(&[("cancel", "Cancel"), ("ok", "Create")]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.connect_response(None, move |_, r| {
        let name = entry.text().trim().to_string();
        if r == "ok" && !name.is_empty() {
            then(name);
        }
    });
    d.present(Some(win.widget()));
}

/// The locked folder needs the PIN set on the server (auth/session/unlock).
fn unlock_then(win: &Window, client: Client, then: impl Fn() + 'static) {
    let entry = gtk::Entry::builder().placeholder_text("PIN").activates_default(true).visibility(false).input_purpose(gtk::InputPurpose::Pin).build();
    let d = adw::AlertDialog::new(Some("Locked folder"), Some("Enter your PIN to open the locked folder."));
    d.set_extra_child(Some(&entry));
    d.add_responses(&[("cancel", "Cancel"), ("ok", "Unlock")]);
    d.set_default_response(Some("ok"));
    let then = Rc::new(then);
    let win2 = win.clone();
    d.connect_response(None, move |_, r| {
        if r != "ok" {
            return;
        }
        let pin = entry.text().to_string();
        let (win, client, then) = (win2.clone(), client.clone(), then.clone());
        rt::spawn_local(async move {
            let c = client.clone();
            match rt::run(async move { c.unlock_session(&pin).await }).await {
                Ok(()) => then(),
                Err(e) => win.toast(&util::humanize(&e)),
            }
        });
    });
    d.present(Some(win.widget()));
}

#[cfg(feature = "maps")]
pub fn map_page(win: &Window, client: Client) {
    use shumate::prelude::*;
    let registry = shumate::MapSourceRegistry::with_defaults();
    let source = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK).expect("OSM source");
    let map = shumate::SimpleMap::new();
    map.set_map_source(Some(&source));
    let layer = shumate::MarkerLayer::new(&map.viewport().unwrap());
    map.add_overlay_layer(&layer);
    if let Some(vp) = map.viewport() {
        vp.set_zoom_level(3.0);
    }
    win.push(&util::toolbar_page("Map", &adw::HeaderBar::new(), &map));
    let (win, map2) = (win.clone(), map.clone());
    rt::spawn_local(async move {
        let c = client.clone();
        let Ok(markers) = rt::run(async move { c.map_markers().await }).await else { return };
        let mut first = true;
        for m in markers.into_iter().take(3000) {
            let dot = gtk::Button::builder().css_classes(["map-dot"]).build();
            let marker = shumate::Marker::new();
            marker.set_child(Some(&dot));
            marker.set_location(m.lat, m.lon);
            if first {
                if let Some(map) = map2.map() {
                    map.center_on(m.lat, m.lon);
                }
                first = false;
            }
            let (win, client, id) = (win.clone(), client.clone(), m.id.clone());
            dot.connect_clicked(move |_| {
                let a = crate::api::models::Asset { id: id.clone(), is_image: true, is_favorite: false, duration: None, created: String::new() };
                crate::ui::viewer::open(&win, client.clone(), vec![a], 0, false);
            });
            layer.add_marker(&marker);
        }
    });
}
