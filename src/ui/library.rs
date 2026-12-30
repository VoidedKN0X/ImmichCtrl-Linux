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
use crate::ui::{actions, grid, sheet, util, window::Window};

/// Opens a grid of `query` as its own page, with selection actions (and Empty trash).
pub fn open_collection(win: &Window, client: Client, title: &str, query: TimelineQuery) {
    let header = crate::ui::util::back_bar();
    let t = adw::WindowTitle::new(title, "");
    header.set_title_widget(Some(&t));
    let place = actions::Place::of(&query);
    let trash = place == actions::Place::Trash;
    let favourites = query.is_favorite == Some(true);
    let recent = query.order_by.is_some();
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(query)));
    actions::attach(win, &client, &g, &header);
    match place {
        actions::Place::Trash => g.set_empty("user-trash-symbolic", crate::i18n::t("The trash is empty"), ""),
        actions::Place::Archive => g.set_empty("package-x-generic-symbolic", crate::i18n::t("Nothing archived"), crate::i18n::t("Archived photos are kept but hidden from Photos.")),
        actions::Place::Locked => g.set_empty("system-lock-screen-symbolic", crate::i18n::t("Nothing locked yet"), crate::i18n::t("Move photos here from a photo's menu. They're hidden from Photos, search and albums.")),
        _ if favourites => g.set_empty("heart-outline-symbolic", crate::i18n::t("No favourites yet"), crate::i18n::t("Tap the heart on a photo to add it here.")),
        _ if recent => g.set_empty("document-open-recent-symbolic", crate::i18n::t("Nothing added recently"), ""),
        _ => {}
    }
    if !trash {
        let page = util::toolbar_page(title, &header, &g.widget);
        if place == actions::Place::Locked {
            // Gone from this page: the folder is locked again and nothing of it stays in memory.
            let (c, nav) = (client.clone(), win.nav().clone());
            page.connect_hidden(move |p| {
                if nav.find_page(TAG_LOCKED).as_ref() == Some(p) {
                    return;
                }
                close_locked(&c);
            });
            page.set_tag(Some(TAG_LOCKED));
        }
        return win.push(&page);
    }
    // The trash: both ways out for everything, and how long things stay (TrashScreen).
    let days = actions::server().config.trash_days;
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    // (Large text: one under the other when they don't fit side by side.)
    let buttons = adw::WrapBox::builder().child_spacing(8).line_spacing(8).justify(adw::JustifyMode::Fill).margin_start(16).margin_end(16).margin_top(4).build();
    let restore = gtk::Button::builder().label(crate::i18n::t("Restore all")).css_classes(["pill"]).build();
    let empty = gtk::Button::builder().label(crate::i18n::t("Empty trash")).css_classes(["pill", "destructive-action"]).build();
    for b in [&restore, &empty] {
        if let Some(l) = b.child().and_downcast::<gtk::Label>() {
            l.set_wrap(true);
            l.set_justify(gtk::Justification::Center);
        }
        buttons.append(b);
    }
    col.append(&buttons);
    col.append(&gtk::Label::builder().label(crate::i18n::f("Items here are deleted for good after {a0} days.", &[("a0", &days)])).wrap(true).xalign(0.0).css_classes(["dim-label", "caption"]).margin_start(20).margin_end(20).margin_top(8).margin_bottom(8).build());
    col.append(&g.widget);
    {
        let (win, client) = (win.clone(), client.clone());
        restore.connect_clicked(move |_| {
            let (w, c) = (win.clone(), client.clone());
            sheet::confirm(&win, crate::i18n::t("Restore everything?"), crate::i18n::t("All items in the trash go back to where they were."), crate::i18n::t("Restore"), false, move || {
                let c = c.clone();
                sheet::change_task(&w, crate::i18n::t("Restored").into(), async move { c.restore_trash().await }, grid::refresh_all);
            });
        });
    }
    {
        let (win, client) = (win.clone(), client.clone());
        empty.connect_clicked(move |_| {
            let (w, c) = (win.clone(), client.clone());
            sheet::confirm(&win, crate::i18n::t("Empty the trash?"), crate::i18n::t("Everything in the trash is deleted from the server for good."), crate::i18n::t("Empty trash"), true, move || {
                let c = c.clone();
                w.no_undo();
                sheet::change_task(&w, crate::i18n::t("Emptying the trash").into(), async move { c.empty_trash().await }, grid::refresh_all);
            });
        });
    }
    win.push(&util::toolbar_page(title, &header, &col));
}

pub fn view(win: &Window) -> gtk::Widget {
    let Some(client) = win.client() else { return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() };
    let p = crate::data::prefs::load();
    let page = adw::PreferencesPage::new();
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
        ("Favourites", crate::i18n::t("Favourites"), "heart-outline-symbolic"),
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
        ("Kept memories", crate::i18n::t("Kept memories"), "bookmark-outline-symbolic"),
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
        let fav = q(&|x| (x.is_favorite, x.visibility, x.with_stacked) = (Some(true), Some("timeline".into()), Some(true)));
        let arch = q(&|x| (x.visibility, x.with_stacked) = (Some("archive".into()), Some(true)));
        let trash = q(&|x| x.is_trashed = Some(true));
        let locked = q(&|x| x.visibility = Some("locked".into()));
        let recent = q(&|x| (x.visibility, x.order_by, x.order) = (Some("timeline".into()), Some("createdAt".into()), Some("desc".into())));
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
            "Map" => crate::ui::collections::map(&win, client.clone(), None),
            "Videos" => crate::ui::collections::videos(&win, client.clone()),
            "Shared links" => crate::ui::collections::shared_links(&win, client.clone()),
            "Partners" => crate::ui::collections::partners(&win, client.clone()),
            "Tags" => crate::ui::collections::tags(&win, client.clone()),
            "Folders" => crate::ui::collections::folders(&win, client.clone(), String::new()),
            "On this device" => crate::ui::collections::on_this_device(&win, client.clone()),
            "Kept memories" => crate::ui::photos::kept_memories(&win, client.clone()),
            "Duplicates" => crate::ui::collections::duplicates(&win, client.clone()),
            _ => crate::ui::collections::offline(&win, client.clone()),
        });
        tiles.append(&t);
    }
    let tg = adw::PreferencesGroup::new();
    // In large text one tile per row where two don't fit: words were broken in two.
    crate::ui::fit::when_sized(&tiles, |t, width| {
        let large = gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()) > 98304 * 27 / 20;
        let least = if large && width < 600 { 1 } else { 2 };
        t.set_min_children_per_line(least);
        t.set_max_children_per_line(if least == 1 { 1 } else { 4 });
    });
    tg.add(&tiles);
    page.add(&tg);

    // Albums: find, sort, grid or list; then the ones shared with you.
    let albums = adw::PreferencesGroup::builder().title(crate::i18n::t("Albums")).build();
    let header_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let new = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(crate::i18n::t("New album")).css_classes(["flat"]).build();
    let sort_menu = gio::Menu::new();
    for (key, name) in ALBUM_SORTS {
        sort_menu.append(Some(crate::i18n::t(name)), Some(&format!("albums.sort::{key}")));
    }
    let sort = gtk::MenuButton::builder().icon_name("view-sort-descending-symbolic").tooltip_text(crate::i18n::t("Sort albums")).menu_model(&sort_menu).css_classes(["flat"]).build();
    let layout = gtk::Button::builder().icon_name(if p.album_grid { "view-list-symbolic" } else { "view-grid-symbolic" }).tooltip_text(crate::i18n::t("Grid or list")).css_classes(["flat"]).build();
    header_box.append(&layout);
    header_box.append(&sort);
    header_box.append(&new);
    albums.set_header_suffix(Some(&header_box));
    let find = gtk::SearchEntry::builder().placeholder_text(crate::i18n::t("Find an album")).build();
    crate::ui::hint::fits(&find);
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
    // Room after the last album, so it scrolls clear of the tab bar (a margin under the page would
    // cut the page off at the bar).
    let end = adw::PreferencesGroup::new();
    end.add(&gtk::Box::builder().height_request(48).build());
    page.add(&end);

    let all: Rc<std::cell::RefCell<Vec<Album>>> = Default::default();
    let me = win.account().map(|a| a.user_id).unwrap_or_default();
    let render: Rc<dyn Fn()> = Rc::new({
        let (win, client, all, content, shared_content, find, shared, me) = (win.clone(), client.clone(), all.clone(), content.clone(), shared_content.clone(), find.clone(), shared.clone(), me.clone());
        move || {
            let p = crate::data::prefs::load();
            let needle = find.text().to_lowercase();
            let mut list: Vec<Album> = all.borrow().iter().filter(|a| needle.is_empty() || a.album_name.to_lowercase().contains(&needle)).cloned().collect();
            sort_albums(&mut list, &p.album_sort);
            let (mine, others): (Vec<Album>, Vec<Album>) = list.into_iter().partition(|a| { let o = a.owner_user(); o == me || o.is_empty() });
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
            sheet::ask_text(&win, crate::i18n::t("New album"), crate::i18n::t("Album name"), "", crate::i18n::t("Create"), false, move |name| {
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
    crate::ui::album::changed();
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

pub fn sort_albums(list: &mut [Album], how: &str) {
    match how {
        "name" => list.sort_by_key(|a| a.album_name.to_lowercase()),
        "created" => list.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
        "newest" => list.sort_by(|a, b| b.end_date.cmp(&a.end_date)),
        "oldest" => list.sort_by(|a, b| a.start_date.cmp(&b.start_date)),
        "count" => list.sort_by(|a, b| b.asset_count.cmp(&a.asset_count)),
        _ => list.sort_by(|a, b| b.last_modified_asset_timestamp.clone().unwrap_or(b.updated_at.clone()).cmp(&a.last_modified_asset_timestamp.clone().unwrap_or(a.updated_at.clone()))),
    }
    // Pinned ones first, each in that order.
    list.sort_by_key(|a| a.is_pinned != Some(true));
}

fn pin_icon() -> gtk::Image {
    let i = gtk::Image::builder().icon_name("view-pin-symbolic").tooltip_text(crate::i18n::t("Pinned")).valign(gtk::Align::Center).build();
    i.update_property(&[gtk::accessible::Property::Label(crate::i18n::t("Pinned"))]);
    i
}

/// "12 items · Shared"
fn count_line(a: &Album) -> String {
    format!("{}{}", crate::i18n::items(a.asset_count), if a.shared { crate::i18n::t(" · Shared") } else { "" })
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
    let name = gtk::Label::builder().label(&a.album_name).xalign(0.0).hexpand(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["heading"]).build();
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.append(&name);
    if a.is_pinned == Some(true) {
        line.append(&pin_icon());
    }
    col.append(&line);
    col.append(&gtk::Label::builder().label(count_line(&a)).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).xalign(0.0).css_classes(["dim-label", "caption"]).build());
    let b = gtk::Button::builder().child(&col).css_classes(["flat"]).build();
    let (win, client) = (win.clone(), client.clone());
    b.connect_clicked(move |_| crate::ui::album::open(&win, client.clone(), a.id.clone(), a.album_name.clone()));
    b.upcast()
}

fn tile(label: &str, icon: &str) -> gtk::Button {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    b.append(&gtk::Image::builder().icon_name(icon).pixel_size(20).build());
    // Up to two lines, then "…" (as on Android), so two tiles fit side by side on a 360 px screen
    // without cutting "Recently added" or "On this device" short.
    b.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).tooltip_text(label).build());
    gtk::Button::builder().child(&b).css_classes(["ctrl-tile"]).build()
}

fn album_row(win: &Window, client: &Client, a: Album) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(gtk::glib::markup_escape_text(&a.album_name))
        .subtitle(count_line(&a))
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
    if a.is_pinned == Some(true) {
        row.add_suffix(&pin_icon());
    }
    let (win, client) = (win.clone(), client.clone());
    row.connect_activated(move |_| crate::ui::album::open(&win, client.clone(), a.id.clone(), a.album_name.clone()));
    row
}

const TAG_LOCKED: &str = "locked-folder";

/// Locks the folder on the server again and forgets its pictures.
fn close_locked(client: &Client) {
    crate::data::thumbs::forget_private();
    let c = client.clone();
    rt::spawn_local(async move {
        if let Err(e) = rt::run(async move { c.lock_session().await }).await {
            tracing::info!("locked folder not closed on the server: {e:#}");
        }
    });
}

/// The locked folder needs the PIN set on the server (auth/session/unlock).
pub fn unlock_then(win: &Window, client: Client, then: impl Fn() + 'static) {
    let then: Rc<dyn Fn()> = Rc::new(then);
    let (w, c) = (win.clone(), client.clone());
    // Is there a PIN at all? Without one there is nothing to unlock with yet.
    sheet::run(win, async move { client.auth_status().await }, move |s| {
        if s.get("pinCode").and_then(|p| p.as_bool()) == Some(false) {
            crate::data::lock::forget_folder_pin();
            return ask_folder_pin(&w, c, then, true, None);
        }
        // With "Fingerprint for the locked folder" on and the PIN remembered: the fingerprint opens it.
        if let (true, Some(pin)) = (crate::data::prefs::load().locked_folder_fingerprint, crate::data::prefs::load().locked_folder_fingerprint.then(crate::data::lock::folder_pin).flatten()) {
            // Only the fingers of the moment the PIN was typed for it, and only while this page is in front. None are noted
            // until the first PIN after the update that began to note them.
            let known = crate::data::prefs::load().locked_folder_fingers;
            if !known.is_empty() {
                w.toast(crate::i18n::t("Touch the fingerprint sensor to open the locked folder"));
            }
            let (at, page) = (crate::data::lock::locks(), w.nav().visible_page());
            rt::spawn_local(async move {
                use crate::data::fprint::{self, Answer};
                let front = w.widget().clone();
                let a = if known.is_empty() { Answer::No } else { fprint::ask(Some(&known), || crate::data::lock::locks() == at && front.is_active() && w.nav().visible_page() == page).await };
                if crate::data::lock::locks() != at || w.nav().visible_page() != page {
                    return;
                }
                if a == Answer::Changed {
                    crate::data::lock::forget_folder_pin();
                    return ask_folder_pin(&w, c, then, false, Some(crate::i18n::t("A fingerprint was added or removed. Enter your PIN.").into()));
                }
                if a == Answer::Match {
                    let c2 = c.clone();
                    match rt::run(async move { c2.unlock_session(&pin).await }).await {
                        Ok(()) => return then(),
                        // The PIN was changed elsewhere: ask for the new one.
                        Err(e) => w.toast(&util::humanize(&e)),
                    }
                }
                ask_folder_pin(&w, c, then, false, None);
            });
            return;
        }
        ask_folder_pin(&w, c, then, false, None);
    });
}

fn six_digits(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit())
}

/// `new`: the first time, choose the PIN (the same one as on the Immich website).
/// `said`: why it asks again.
fn ask_folder_pin(win: &Window, client: Client, then: Rc<dyn Fn()>, new: bool, said: Option<String>) {
    let t = crate::i18n::t;
    let hint = if new { t("New PIN") } else { t("6-digit PIN") };
    let entry = gtk::PasswordEntry::builder().placeholder_text(hint).activates_default(true).show_peek_icon(true).build();
    crate::ui::hint::fits(&entry);
    entry.update_property(&[gtk::accessible::Property::Label(hint)]);
    if let Some(txt) = entry.delegate().and_downcast::<gtk::Text>() {
        txt.set_input_purpose(gtk::InputPurpose::Pin);
        txt.set_max_length(6);
    }
    let d = if new { adw::AlertDialog::new(Some(t("Set up a PIN")), Some(t("Choose a PIN to protect your locked folder. It's the same PIN as on the Immich website."))) } else { adw::AlertDialog::new(Some(t("Unlock the locked folder")), Some(t("Photos in the locked folder need your PIN to see."))) };
    if let Some(said) = said {
        d.set_body(&said);
    }
    d.set_extra_child(Some(&entry));
    d.set_focus(Some(&entry));
    d.connect_map(|d| crate::ui::sheet::whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", if new { t("Set PIN") } else { t("Unlock") })]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_response_enabled("ok", false);
    {
        let d = d.downgrade();
        entry.connect_changed(move |e| {
            if let Some(d) = d.upgrade() {
                d.set_response_enabled("ok", six_digits(&e.text()));
            }
        });
    }
    let win2 = win.clone();
    d.connect_response(None, move |_, r| {
        let pin = entry.text().to_string();
        if r != "ok" || !six_digits(&pin) {
            return;
        }
        let (win, client, then) = (win2.clone(), client.clone(), then.clone());
        rt::spawn_local(async move {
            let (c, p2) = (client.clone(), pin.clone());
            let r = rt::run(async move {
                if new {
                    c.setup_pin(&p2).await?;
                }
                c.unlock_session(&p2).await
            })
            .await;
            match r {
                Ok(()) => {
                    if crate::data::prefs::load().locked_folder_fingerprint {
                        crate::data::lock::remember_folder_pin(&pin);
                        // (Which fingers release it: with others the PIN is typed again.)
                        let f = crate::data::fprint::fingers().await.unwrap_or_default();
                        let mut p = crate::data::prefs::load();
                        p.locked_folder_fingers = f;
                        crate::data::prefs::save(&p);
                    }
                    then();
                }
                // A PIN the server refuses: it says so and asks again.
                Err(e) if !new && e.downcast_ref::<crate::api::ApiError>().is_some_and(|a| a.status.is_client_error()) => ask_folder_pin(&win, client, then, false, Some(util::humanize(&e))),
                Err(e) => win.toast(&util::humanize(&e)),
            }
        });
    });
    d.present(Some(win.widget()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_pin_is_six_digits() {
        assert!(six_digits("012345"));
        for no in ["", "12345", "1234567", "12345a", "१२३४५६"] {
            assert!(!six_digits(no), "{no}");
        }
    }
}
