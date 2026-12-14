// SPDX-License-Identifier: GPL-3.0-only
//! The Library tab (LibraryScreen.kt): collections and albums.

use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;

use crate::api::calls::TimelineQuery;
use crate::api::models::Album;
use crate::api::Client;
use crate::data::thumbs;
use crate::rt;
use crate::ui::{grid, util, window::Window};

/// Opens a grid of `query` as its own page, with selection actions (and Empty trash).
pub fn open_collection(win: &Window, client: Client, title: &str, query: TimelineQuery) {
    let header = crate::ui::util::back_bar();
    let t = adw::WindowTitle::new(title, "");
    header.set_title_widget(Some(&t));
    let trash = query.is_trashed == Some(true);
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(query)));
    grid::selection_actions(win, &client, &g, &header, t.upcast_ref());
    if trash {
        let menu = gtk::gio::Menu::new();
        menu.append(Some(crate::i18n::t("Restore everything")), Some("trash.restore"));
        menu.append(Some(crate::i18n::t("Empty trash")), Some("trash.empty"));
        let mb = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(crate::i18n::t("More")).menu_model(&menu).build();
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
                            win.toast(if empty { crate::i18n::t("Trash emptied") } else { crate::i18n::t("Everything restored") });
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
    let p = crate::data::prefs::load();
    let page = adw::PreferencesPage::new();
    page.set_margin_bottom(80);
    // TabTitle: the tab's name under the wordmark.
    let title = adw::PreferencesGroup::new();
    title.add(&gtk::Label::builder().label(crate::i18n::t("Library")).xalign(0.0).css_classes(["tab-title"]).margin_start(4).build());
    page.add(&title);

    // Collections as tiles, two per row (LibraryScreen.kt order).
    let tiles = gtk::FlowBox::builder().max_children_per_line(4).min_children_per_line(2).selection_mode(gtk::SelectionMode::None).column_spacing(8).row_spacing(8).homogeneous(true).build();
    let q = |f: &dyn Fn(&mut TimelineQuery)| {
        let mut x = TimelineQuery::default();
        f(&mut x);
        x
    };
    let entries: Vec<(&str, &str, &str)> = vec![
        ("Favourites", crate::i18n::t("Favourites"), "starred-symbolic"),
        ("People", crate::i18n::t("People"), "system-users-symbolic"),
        ("Places", crate::i18n::t("Places"), "mark-location-symbolic"),
        ("Map", crate::i18n::t("Map"), "find-location-symbolic"),
        ("Videos", crate::i18n::t("Videos"), "video-x-generic-symbolic"),
        ("Recently added", crate::i18n::t("Recently added"), "document-open-recent-symbolic"),
        ("Archive", crate::i18n::t("Archive"), "package-x-generic-symbolic"),
        ("Locked folder", crate::i18n::t("Locked folder"), "system-lock-screen-symbolic"),
        ("Shared links", crate::i18n::t("Shared links"), "folder-publicshare-symbolic"),
        ("Partners", crate::i18n::t("Partners"), "avatar-default-symbolic"),
        ("Tags", crate::i18n::t("Tags"), "tag-symbolic"),
        ("Folders", crate::i18n::t("Folders"), "folder-symbolic"),
        ("On this device", crate::i18n::t("On this device"), "phone-symbolic"),
        ("Trash", crate::i18n::t("Trash"), "user-trash-symbolic"),
        ("Duplicates", crate::i18n::t("Duplicates"), "edit-copy-symbolic"),
        ("Available offline", crate::i18n::t("Available offline"), "folder-download-symbolic"),
    ];
    for (label, shown, icon) in entries {
        if label == "Map" && !p.show_maps {
            continue;
        }
        // `label` is the key; what's shown is translated.
        let t = tile(shown, icon);
        let (win, client) = (win.clone(), client.clone());
        let fav = q(&|x| x.is_favorite = Some(true));
        let arch = q(&|x| x.visibility = Some("archive".into()));
        let trash = q(&|x| x.is_trashed = Some(true));
        let locked = q(&|x| x.visibility = Some("locked".into()));
        let recent = q(&|x| x.order_by = Some("createdAt".into()));
        t.connect_clicked(move |_| match label {
            "Favourites" => open_collection(&win, client.clone(), shown, fav.clone()),
            "Archive" => open_collection(&win, client.clone(), shown, arch.clone()),
            "Trash" => open_collection(&win, client.clone(), shown, trash.clone()),
            "Recently added" => open_collection(&win, client.clone(), shown, recent.clone()),
            "Locked folder" => unlock_then(&win, client.clone(), {
                let (win, client, locked) = (win.clone(), client.clone(), locked.clone());
                move || open_collection(&win, client.clone(), crate::i18n::t("Locked folder"), locked.clone())
            }),
            "People" => crate::ui::collections::people(&win, client.clone()),
            "Places" => crate::ui::collections::places(&win, client.clone()),
            "Map" => crate::ui::collections::map(&win, client.clone()),
            "Videos" => crate::ui::collections::videos(&win, client.clone()),
            "Shared links" => crate::ui::collections::shared_links(&win, client.clone()),
            "Partners" => crate::ui::collections::partners(&win, client.clone()),
            "Tags" => crate::ui::collections::tags(&win, client.clone()),
            "Folders" => crate::ui::collections::folders(&win, client.clone(), String::new()),
            "On this device" => crate::ui::collections::on_this_device(&win, client.clone()),
            "Duplicates" => crate::ui::collections::duplicates(&win, client.clone()),
            _ => crate::ui::collections::offline(&win, client.clone()),
        });
        tiles.append(&t);
    }
    let tg = adw::PreferencesGroup::new();
    tg.add(&tiles);
    page.add(&tg);

    // Albums: find, sort, grid or list; then the ones shared with you.
    let albums = adw::PreferencesGroup::builder().title(crate::i18n::t("Albums")).build();
    let header_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let new = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(crate::i18n::t("New album")).css_classes(["flat"]).build();
    let sort_menu = gio::Menu::new();
    for (key, name) in ALBUM_SORTS {
        sort_menu.append(Some(name), Some(&format!("albums.sort::{key}")));
    }
    let sort = gtk::MenuButton::builder().icon_name("view-sort-descending-symbolic").tooltip_text(crate::i18n::t("Sort albums")).menu_model(&sort_menu).css_classes(["flat"]).build();
    let layout = gtk::Button::builder().icon_name(if p.album_grid { "view-list-symbolic" } else { "view-grid-symbolic" }).tooltip_text(crate::i18n::t("Grid or list")).css_classes(["flat"]).build();
    header_box.append(&layout);
    header_box.append(&sort);
    header_box.append(&new);
    albums.set_header_suffix(Some(&header_box));
    let find = gtk::SearchEntry::builder().placeholder_text(crate::i18n::t("Find an album")).build();
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 8);
    holder.append(&find);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    holder.append(&content);
    albums.add(&holder);
    page.add(&albums);
    let shared = adw::PreferencesGroup::builder().title(crate::i18n::t("Shared with me")).build();
    let shared_content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    shared.add(&shared_content);
    page.add(&shared);

    let all: Rc<std::cell::RefCell<Vec<Album>>> = Default::default();
    let me = win.account().map(|a| a.user_id).unwrap_or_default();
    let render: Rc<dyn Fn()> = Rc::new({
        let (win, client, all, content, shared_content, find, shared, me) = (win.clone(), client.clone(), all.clone(), content.clone(), shared_content.clone(), find.clone(), shared.clone(), me.clone());
        move || {
            let p = crate::data::prefs::load();
            let needle = find.text().to_lowercase();
            let mut list: Vec<Album> = all.borrow().iter().filter(|a| needle.is_empty() || a.album_name.to_lowercase().contains(&needle)).cloned().collect();
            sort_albums(&mut list, &p.album_sort);
            let (mine, others): (Vec<Album>, Vec<Album>) = list.into_iter().partition(|a| a.owner_id == me || a.owner_id.is_empty());
            for (target, items) in [(&content, mine), (&shared_content, others)] {
                while let Some(c) = target.first_child() {
                    target.remove(&c);
                }
                if p.album_grid {
                    let flow = gtk::FlowBox::builder().min_children_per_line(2).max_children_per_line(5).selection_mode(gtk::SelectionMode::None).homogeneous(true).column_spacing(8).row_spacing(8).build();
                    for a in items {
                        flow.append(&album_card(&win, &client, a));
                    }
                    target.append(&flow);
                } else {
                    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
                    for a in items {
                        lb.append(&album_row(&win, &client, a));
                    }
                    target.append(&lb);
                }
            }
            shared.set_visible(shared_content.first_child().and_then(|c| c.first_child()).is_some());
        }
    });
    let reload: Rc<dyn Fn()> = Rc::new({
        let (win, client, all, render) = (win.clone(), client.clone(), all.clone(), render.clone());
        move || {
            let (win, client, all, render) = (win.clone(), client.clone(), all.clone(), render.clone());
            rt::spawn_local(async move {
                let c = client.clone();
                match rt::run(async move { c.albums(None).await }).await {
                    Ok(list) => {
                        all.replace(list);
                        render();
                    }
                    Err(e) => win.toast(&util::humanize(&e)),
                }
            });
        }
    });
    reload();
    {
        let render = render.clone();
        find.connect_search_changed(move |_| render());
    }
    {
        let render = render.clone();
        layout.connect_clicked(move |b| {
            let mut p = crate::data::prefs::load();
            p.album_grid = !p.album_grid;
            crate::data::prefs::save(&p);
            b.set_icon_name(if p.album_grid { "view-list-symbolic" } else { "view-grid-symbolic" });
            render();
        });
    }
    let group = gio::SimpleActionGroup::new();
    let sort_action = gio::SimpleAction::new("sort", Some(gtk::glib::VariantTy::STRING));
    {
        let render = render.clone();
        sort_action.connect_activate(move |_, v| {
            let mut p = crate::data::prefs::load();
            p.album_sort = v.and_then(|v| v.str().map(str::to_owned)).unwrap_or_else(|| "activity".into());
            crate::data::prefs::save(&p);
            render();
        });
    }
    group.add_action(&sort_action);
    page.insert_action_group("albums", Some(&group));
    {
        let (win, client, reload) = (win.clone(), client.clone(), reload.clone());
        new.connect_clicked(move |_| {
            let (win2, client, reload) = (win.clone(), client.clone(), reload.clone());
            ask_name(&win, crate::i18n::t("New album"), move |name| {
                let (win, client, reload) = (win2.clone(), client.clone(), reload.clone());
                rt::spawn_local(async move {
                    let c = client.clone();
                    match rt::run(async move { c.create_album(&name, &[]).await }).await {
                        Ok(_) => reload(),
                        Err(e) => win.toast(&util::humanize(&e)),
                    }
                });
            });
        });
    }
    RELOAD_ALBUMS.with(|r| r.replace(Some(reload)));
    page.upcast()
}

thread_local! {
    pub static RELOAD_ALBUMS: std::cell::RefCell<Option<Rc<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

pub fn reload_albums() {
    if let Some(r) = RELOAD_ALBUMS.with(|r| r.borrow().clone()) {
        r();
    }
}

pub const ALBUM_SORTS: [(&str, &str); 6] = [
    ("activity", "Recent activity"),
    ("name", "Name"),
    ("created", "Date created"),
    ("newest", "Newest photo"),
    ("oldest", "Oldest photo"),
    ("count", "Most items"),
];

fn sort_albums(list: &mut [Album], how: &str) {
    match how {
        "name" => list.sort_by_key(|a| a.album_name.to_lowercase()),
        "created" => list.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
        "newest" => list.sort_by(|a, b| b.end_date.cmp(&a.end_date)),
        "oldest" => list.sort_by(|a, b| a.start_date.cmp(&b.start_date)),
        "count" => list.sort_by(|a, b| b.asset_count.cmp(&a.asset_count)),
        _ => list.sort_by(|a, b| b.last_modified_asset_timestamp.clone().unwrap_or(b.updated_at.clone()).cmp(&a.last_modified_asset_timestamp.clone().unwrap_or(a.updated_at.clone()))),
    }
}

fn album_card(win: &Window, client: &Client, a: Album) -> gtk::Widget {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).height_request(150).css_classes(["album-cover"]).overflow(gtk::Overflow::Hidden).build();
    if let Some(id) = &a.album_thumbnail_asset_id {
        let p = pic.downgrade();
        thumbs::load(client, id, thumbs::Size::Thumb, move |t| {
            if let (Some(p), Some(t)) = (p.upgrade(), t) {
                p.set_paintable(Some(&t));
            }
        });
    }
    col.append(&pic);
    col.append(&gtk::Label::builder().label(&a.album_name).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["heading"]).build());
    col.append(&gtk::Label::builder().label(format!("{} items{}", a.asset_count, if a.shared { " · Shared" } else { "" })).xalign(0.0).css_classes(["dim-label", "caption"]).build());
    let b = gtk::Button::builder().child(&col).css_classes(["flat"]).build();
    let (win, client) = (win.clone(), client.clone());
    b.connect_clicked(move |_| crate::ui::album::open(&win, client.clone(), a.id.clone(), a.album_name.clone()));
    b.upcast()
}

fn tile(label: &str, icon: &str) -> gtk::Button {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    b.append(&gtk::Image::builder().icon_name(icon).pixel_size(20).build());
    // Ellipsized, so two tiles always fit side by side on a 360 px screen (longer in Dutch).
    b.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).tooltip_text(label).build());
    gtk::Button::builder().child(&b).css_classes(["ctrl-tile"]).build()
}

fn album_row(win: &Window, client: &Client, a: Album) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(gtk::glib::markup_escape_text(&a.album_name))
        .subtitle(crate::i18n::f("{a0} items{a1}", &[("a0", &a.asset_count as &dyn std::fmt::Display), ("a1", &if a.shared { crate::i18n::t(" · Shared") } else { "" } as &dyn std::fmt::Display)]))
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
    row.connect_activated(move |_| crate::ui::album::open(&win, client.clone(), a.id.clone(), a.album_name.clone()));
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
            let name = if person.name.is_empty() { crate::i18n::t("Unnamed").to_string() } else { person.name.clone() };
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
    let dialog = adw::Dialog::builder().title(crate::i18n::t("Add to album")).content_height(480).build();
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
                                    win.toast(&crate::i18n::f("Added {n} to the album", &[("n", &n as &dyn std::fmt::Display)]));
                                    done();
                                }
                                Err(e) => win.toast(&util::humanize(&e)),
                            }
                        });
                    }
                };
                match album.clone() {
                    Some(a) => go(Some(a), None),
                    None => ask_name(&win, crate::i18n::t("New album"), move |name| go(None, Some(name.clone()))),
                }
            });
            list.append(&row);
        }
    });
    add(&list, crate::i18n::t("＋ New album"), None);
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
    let entry = gtk::Entry::builder().placeholder_text(crate::i18n::t("Album name")).activates_default(true).build();
    let d = adw::AlertDialog::new(Some(title), None);
    d.set_extra_child(Some(&entry));
    d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Create"))]);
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
pub fn unlock_then(win: &Window, client: Client, then: impl Fn() + 'static) {
    let then = Rc::new(then);
    // With "Fingerprint for the locked folder" on and the PIN remembered: the fingerprint opens it.
    if crate::data::prefs::load().locked_folder_fingerprint {
        if let Some(pin) = crate::data::lock::folder_pin() {
            let (w, c, then) = (win.clone(), client.clone(), then.clone());
            rt::spawn_local(async move {
                if crate::data::lock::verify_fingerprint().await {
                    let c2 = c.clone();
                    match rt::run(async move { c2.unlock_session(&pin).await }).await {
                        Ok(()) => then(),
                        Err(e) => w.toast(&util::humanize(&e)),
                    }
                } else {
                    ask_folder_pin(&w, c, then);
                }
            });
            return;
        }
    }
    ask_folder_pin(win, client, then);
}

fn ask_folder_pin(win: &Window, client: Client, then: Rc<impl Fn() + 'static>) {
    let entry = gtk::Entry::builder().placeholder_text(crate::i18n::t("PIN")).activates_default(true).visibility(false).input_purpose(gtk::InputPurpose::Pin).build();
    let d = adw::AlertDialog::new(Some(crate::i18n::t("Locked folder")), Some(crate::i18n::t("Enter your PIN to open the locked folder.")));
    d.set_extra_child(Some(&entry));
    d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Unlock"))]);
    d.set_default_response(Some("ok"));
    let win2 = win.clone();
    d.connect_response(None, move |_, r| {
        if r != "ok" {
            return;
        }
        let pin = entry.text().to_string();
        let (win, client, then) = (win2.clone(), client.clone(), then.clone());
        rt::spawn_local(async move {
            let c = client.clone();
            let p2 = pin.clone();
            match rt::run(async move { c.unlock_session(&p2).await }).await {
                Ok(()) => {
                    if crate::data::prefs::load().locked_folder_fingerprint {
                        crate::data::lock::remember_folder_pin(&pin);
                    }
                    then();
                }
                Err(e) => win.toast(&util::humanize(&e)),
            }
        });
    });
    d.present(Some(win.widget()));
}

