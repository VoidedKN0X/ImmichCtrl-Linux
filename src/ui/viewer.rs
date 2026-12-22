// SPDX-License-Identifier: GPL-3.0-only
//! Full-screen viewer (ViewerScreen.kt): swipe between photos, pinch to zoom, videos,
//! and the actions in a floating glass island.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::api::models::{Asset, AssetDto};
use crate::api::Client;
use crate::data::thumbs;
use crate::rt;
use crate::ui::{util, window::Window};

thread_local! {
    static LIVE: std::cell::RefCell<Option<gtk::Button>> = const { std::cell::RefCell::new(None) };
}

struct State {
    win: Window,
    client: Client,
    assets: RefCell<Vec<Asset>>,
    index: Cell<usize>,
    trash: bool,
    stage: gtk::Stack,
    title: adw::WindowTitle,
    fav: gtk::Button,
    zoom: Cell<f64>,
    detail: RefCell<Option<AssetDto>>,
}

pub fn open(win: &Window, client: Client, assets: Vec<Asset>, index: usize, trash: bool) {
    if assets.is_empty() {
        return;
    }
    let title = adw::WindowTitle::new("", "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let stage = gtk::Stack::builder().transition_type(gtk::StackTransitionType::SlideLeftRight).vexpand(true).build();
    stage.add_css_class("viewer");
    let fav = gtk::Button::builder().icon_name("emblem-favorite-symbolic").tooltip_text(crate::i18n::t("Favourite")).css_classes(["flat", "circular"]).build();
    let st = Rc::new(State {
        win: win.clone(),
        client,
        assets: RefCell::new(assets),
        index: Cell::new(index),
        trash,
        stage: stage.clone(),
        title,
        fav: fav.clone(),
        zoom: Cell::new(1.0),
        detail: RefCell::new(None),
    });

    let read_only = crate::data::prefs::load().read_only;
    // The floating glass island with the actions.
    let island = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    island.add_css_class("ctrl-island");
    island.set_halign(gtk::Align::Center);
    island.set_valign(gtk::Align::End);
    let mk = |icon: &str, tip: &str| gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat", "circular"]).build();
    let share = mk("send-to-symbolic", crate::i18n::t("Save a copy"));
    let info = mk("help-about-symbolic", crate::i18n::t("Details"));
    let delete = mk(if trash { "edit-undo-symbolic" } else { "user-trash-symbolic" }, if trash { crate::i18n::t("Restore") } else { crate::i18n::t("Move to trash") });
    let more = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(crate::i18n::t("More")).css_classes(["flat", "circular"]).build();
    island.append(&share);
    if !trash && !read_only {
        island.append(&fav);
    }
    island.append(&info);
    if !read_only {
        island.append(&delete);
    }
    if !trash {
        island.append(&more);
    }
    let menu = gio::Menu::new();
    let view_section = gio::Menu::new();
    view_section.append(Some(crate::i18n::t("Slideshow")), Some("viewer.slideshow"));
    view_section.append(Some(crate::i18n::t("Copy text")), Some("viewer.ocr"));
    view_section.append(Some(crate::i18n::t("People in this photo")), Some("viewer.faces"));
    view_section.append(Some(crate::i18n::t("Stack")), Some("viewer.stack"));
    menu.append_section(None, &view_section);
    if !read_only {
        let change = gio::Menu::new();
        change.append(Some(crate::i18n::t("Edit")), Some("viewer.edit"));
        change.append(Some(crate::i18n::t("Trim video")), Some("viewer.trim"));
        change.append(Some(crate::i18n::t("Change date and time")), Some("viewer.date"));
        change.append(Some(crate::i18n::t("Change location")), Some("viewer.location"));
        change.append(Some(crate::i18n::t("Add to album")), Some("viewer.album"));
        change.append(Some(crate::i18n::t("Archive")), Some("viewer.archive"));
        menu.append_section(None, &change);
    }
    let share_section = gio::Menu::new();
    share_section.append(Some(crate::i18n::t("Share a link")), Some("viewer.link"));
    share_section.append(Some(crate::i18n::t("Download original")), Some("viewer.download"));
    menu.append_section(None, &share_section);
    more.set_menu_model(Some(&menu));
    // Live photos: hold LIVE to play the moving part.
    let live = gtk::Button::builder().label("LIVE").css_classes(["flat", "pill", "live-badge"]).visible(false).build();
    {
        let st_live = live.clone();
        LIVE.with(|l| l.replace(Some(st_live)));
    }

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stage));
    overlay.add_overlay(&island);

    // Swipe left/right for the next and previous photo; pinch to zoom.
    let swipe = gtk::GestureSwipe::new();
    {
        let st = st.clone();
        swipe.connect_swipe(move |_, vx, vy| {
            if st.zoom.get() > 1.05 || vx.abs() < vy.abs() || vx.abs() < 300.0 {
                return;
            }
            let i = st.index.get();
            let n = st.assets.borrow().len();
            if vx < 0.0 && i + 1 < n {
                st.show(i + 1, gtk::StackTransitionType::SlideLeft);
            } else if vx > 0.0 && i > 0 {
                st.show(i - 1, gtk::StackTransitionType::SlideRight);
            }
        });
    }
    overlay.add_controller(swipe);
    let keys = gtk::EventControllerKey::new();
    {
        let st = st.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            let i = st.index.get();
            if k == gtk::gdk::Key::Right && i + 1 < st.assets.borrow().len() {
                st.show(i + 1, gtk::StackTransitionType::SlideLeft);
            } else if k == gtk::gdk::Key::Left && i > 0 {
                st.show(i - 1, gtk::StackTransitionType::SlideRight);
            }
            glib::Propagation::Proceed
        });
    }
    overlay.add_controller(keys);

    header.pack_end(&live);
    let page = util::toolbar_page(crate::i18n::t("Photo"), &header, &overlay);
    let actions = gio::SimpleActionGroup::new();
    for (name, what) in [
        ("album", "album"), ("archive", "archive"), ("download", "download"), ("slideshow", "slideshow"), ("ocr", "ocr"),
        ("faces", "faces"), ("stack", "stack"), ("edit", "edit"), ("trim", "trim"), ("date", "date"), ("location", "location"), ("link", "link"),
    ] {
        let a = gio::SimpleAction::new(name, None);
        let st = st.clone();
        a.connect_activate(move |_, _| st.action(what));
        actions.add_action(&a);
    }
    page.insert_action_group("viewer", Some(&actions));
    {
        let st = st.clone();
        fav.connect_clicked(move |_| st.action("favorite"));
    }
    {
        let st = st.clone();
        delete.connect_clicked(move |_| st.action(if st.trash { "restore" } else { "delete" }));
    }
    {
        let st = st.clone();
        info.connect_clicked(move |_| st.info());
    }
    {
        let st = st.clone();
        share.connect_clicked(move |_| {
            if let Some(a) = st.current() {
                crate::ui::viewer_extra::share(&st.win, st.client.clone(), a);
            }
        });
    }
    {
        let st = st.clone();
        let press = gtk::GestureLongPress::new();
        let st2 = st.clone();
        press.connect_pressed(move |_, _, _| st2.play_live());
        live.add_controller(press);
        live.connect_clicked(move |_| st.play_live());
    }
    win.push(&page);
    st.show(index, gtk::StackTransitionType::None);
}

impl State {
    fn current(&self) -> Option<Asset> {
        self.assets.borrow().get(self.index.get()).cloned()
    }

    fn show(self: &Rc<Self>, i: usize, transition: gtk::StackTransitionType) {
        self.index.set(i);
        self.zoom.set(1.0);
        let Some(a) = self.current() else { return };
        self.title.set_title(&util::date_label(&a.created));
        self.title.set_subtitle(&crate::i18n::f("{a0} of {a1}", &[("a0", &(i + 1) as &dyn std::fmt::Display), ("a1", &self.assets.borrow().len() as &dyn std::fmt::Display)]));
        self.set_fav(a.is_favorite);
        self.detail.replace(None);
        LIVE.with(|l| l.borrow().as_ref().map(|b| b.set_visible(false)));
        // The full details (size, stack, live photo) for the menu actions.
        {
            let (st, client, id) = (self.clone(), self.client.clone(), a.id.clone());
            rt::spawn_local(async move {
                let id2 = id.clone();
                if let Ok(d) = rt::run(async move { client.asset(&id2).await }).await {
                    if st.current().is_some_and(|c| c.id == id) {
                        LIVE.with(|l| l.borrow().as_ref().map(|b| b.set_visible(d.live_photo_video_id.is_some())));
                        st.detail.replace(Some(d));
                    }
                }
            });
        }
        let child = if a.is_image { self.photo(&a) } else { self.video(&a) };
        let name = format!("a{i}-{}", a.id);
        self.stage.add_named(&child, Some(&name));
        self.stage.set_transition_type(transition);
        self.stage.set_visible_child_name(&name);
        // Drop pages that are no longer shown.
        let stage = self.stage.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
            let visible = stage.visible_child();
            let mut c = stage.first_child();
            while let Some(w) = c {
                c = w.next_sibling();
                if Some(&w) != visible.as_ref() {
                    stage.remove(&w);
                }
            }
        });
    }

    fn set_fav(&self, on: bool) {
        self.fav.set_icon_name(if on { "emblem-favorite-symbolic" } else { "heart-outline-symbolic" });
        if on { self.fav.add_css_class("accent") } else { self.fav.remove_css_class("accent") }
    }

    fn photo(self: &Rc<Self>, a: &Asset) -> gtk::Widget {
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).hexpand(true).vexpand(true).build();
        if let Some(path) = &a.local {
            // Only on this phone: straight from the file.
            pic.set_file(Some(&gio::File::for_path(path)));
            return gtk::ScrolledWindow::builder().child(&pic).hexpand(true).vexpand(true).build().upcast();
        }
        // The small thumbnail first, then the full preview.
        {
            let p = pic.downgrade();
            thumbs::load(&self.client, &a.id, thumbs::Size::Thumb, move |t| {
                if let (Some(p), Some(t)) = (p.upgrade(), t) {
                    if p.paintable().is_none() {
                        p.set_paintable(Some(&t));
                    }
                }
            });
        }
        {
            let p = pic.downgrade();
            thumbs::load(&self.client, &a.id, thumbs::Size::Preview, move |t| {
                if let (Some(p), Some(t)) = (p.upgrade(), t) {
                    p.set_paintable(Some(&t));
                }
            });
        }
        let scroller = gtk::ScrolledWindow::builder().child(&pic).hexpand(true).vexpand(true).build();
        let zoom = gtk::GestureZoom::new();
        {
            let (st, pic, sc) = (self.clone(), pic.clone(), scroller.clone());
            let base = Rc::new(Cell::new(1.0));
            let b2 = base.clone();
            let st2 = st.clone();
            zoom.connect_begin(move |_, _| b2.set(st2.zoom.get()));
            let original_loaded = Rc::new(Cell::new(false));
            zoom.connect_scale_changed(move |_, s| {
                let z = (base.get() * s).clamp(1.0, 6.0);
                st.zoom.set(z);
                // Sharper zoomed-in photos: the original, when that's on.
                if z > 1.5 && !original_loaded.replace(true) && crate::data::prefs::load().load_original {
                    if let Some(a) = st.current() {
                        let (c, p) = (st.client.clone(), pic.downgrade());
                        rt::spawn_local(async move {
                            let bytes = rt::run(async move { c.bytes(&format!("/assets/{}/original", a.id), &[]).await.ok() }).await;
                            if let (Some(b), Some(p)) = (bytes, p.upgrade()) {
                                if let Ok(t) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(b)) {
                                    p.set_paintable(Some(&t));
                                }
                            }
                        });
                    }
                }
                let (w, h) = (sc.width() as f64, sc.height() as f64);
                pic.set_size_request((w * z) as i32, (h * z) as i32);
            });
        }
        scroller.add_controller(zoom);
        // Double-tap zooms in and out.
        let dbl = gtk::GestureClick::new();
        {
            let (st, pic, sc) = (self.clone(), pic.clone(), scroller.clone());
            dbl.connect_pressed(move |_, n, _, _| {
                if n == 2 {
                    let z = if st.zoom.get() > 1.05 { 1.0 } else { 2.5 };
                    st.zoom.set(z);
                    if z == 1.0 {
                        pic.set_size_request(-1, -1);
                    } else {
                        pic.set_size_request((sc.width() as f64 * z) as i32, (sc.height() as f64 * z) as i32);
                    }
                }
            });
        }
        scroller.add_controller(dbl);
        scroller.upcast()
    }

    fn video(self: &Rc<Self>, a: &Asset) -> gtk::Widget {
        if let Some(path) = &a.local {
            let v = gtk::Video::for_file(Some(&gio::File::for_path(path)));
            v.set_autoplay(crate::data::prefs::load().auto_play_videos);
            return v.upcast();
        }
        let stack = gtk::Stack::new();
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).build();
        {
            let p = pic.downgrade();
            thumbs::load(&self.client, &a.id, thumbs::Size::Preview, move |t| {
                if let (Some(p), Some(t)) = (p.upgrade(), t) {
                    p.set_paintable(Some(&t));
                }
            });
        }
        let spin = adw::Spinner::new();
        spin.set_size_request(48, 48);
        let ov = gtk::Overlay::new();
        ov.set_child(Some(&pic));
        spin.set_halign(gtk::Align::Center);
        spin.set_valign(gtk::Align::Center);
        ov.add_overlay(&spin);
        stack.add_named(&ov, Some("poster"));
        // GTK's player can't send the sign-in header, so the video is fetched first.
        let path = glib::user_cache_dir().join("immichctrl").join("video").join(format!("{}.mp4", a.id));
        let (client, id, stack2, win) = (self.client.clone(), a.id.clone(), stack.clone(), self.win.clone());
        rt::spawn_local(async move {
            let p = path.clone();
            let res = rt::run(async move {
                if tokio::fs::metadata(&p).await.is_ok() {
                    return Ok(());
                }
                if let Some(d) = p.parent() {
                    tokio::fs::create_dir_all(d).await?;
                }
                client.download(&format!("/assets/{id}/video/playback"), &p).await
            })
            .await;
            match res {
                Ok(()) => {
                    let video = gtk::Video::for_filename(Some(&path));
                    let p = crate::data::prefs::load();
                    video.set_autoplay(p.auto_play_videos);
                    video.set_loop(p.loop_videos);
                    stack2.add_named(&video, Some("video"));
                    stack2.set_visible_child_name("video");
                }
                Err(e) => win.toast(&util::humanize(&e)),
            }
        });
        stack.upcast()
    }

    fn action(self: &Rc<Self>, what: &'static str) {
        let Some(a) = self.current() else { return };
        // A photo that's only on this phone: the one thing to do is back it up.
        if let Some(path) = a.local.clone() {
            let (c, w) = (self.client.clone(), self.win.clone());
            w.toast(crate::i18n::t("Uploading…"));
            rt::spawn_local(async move {
                let w2 = w.clone();
                match rt::run(async move { crate::backup::upload_file(&c, std::path::Path::new(&path)).await }).await {
                    Ok(()) => w2.toast(crate::i18n::t("Backed up to Immich")),
                    Err(e) => w2.toast(&util::humanize(&e)),
                }
            });
            return;
        }
        let ids = vec![a.id.clone()];
        let detail = self.detail.borrow().clone();
        let refresh = {
            let st = self.clone();
            move || st.show(st.index.get(), gtk::StackTransitionType::None)
        };
        match what {
            "slideshow" => return crate::ui::viewer_extra::slideshow(&self.win, self.client.clone(), self.assets.borrow().clone(), self.index.get()),
            "ocr" => return crate::ui::viewer_extra::copy_text(&self.win, self.client.clone(), a.id.clone()),
            "faces" => return crate::ui::viewer_extra::faces(&self.win, self.client.clone(), a.id.clone(), refresh),
            "link" => return crate::ui::viewer_extra::shared_link_dialog(&self.win, self.client.clone(), None, Some(ids)),
            "date" => {
                let when = detail.as_ref().map(|d| d.file_created_at.clone()).unwrap_or_else(|| a.created.clone());
                return crate::ui::viewer_extra::change_date(&self.win, self.client.clone(), ids, &when, refresh);
            }
            "location" => return crate::ui::viewer_extra::change_location(&self.win, self.client.clone(), ids, refresh),
            "stack" => {
                match detail.and_then(|d| d.stack) {
                    Some(s) => crate::ui::viewer_extra::open_stack(&self.win, self.client.clone(), s.id),
                    None => self.win.toast(crate::i18n::t("This photo isn't in a stack")),
                }
                return;
            }
            "edit" => {
                if !a.is_image {
                    return self.win.toast(crate::i18n::t("Videos can be trimmed, not edited"));
                }
                let (w, h) = detail.as_ref().map(|d| {
                    let e = d.exif_info.clone().unwrap_or_default();
                    (e.exif_image_width.map(|x| x as f64).or(d.width).unwrap_or(0.0), e.exif_image_height.map(|x| x as f64).or(d.height).unwrap_or(0.0))
                }).unwrap_or((0.0, 0.0));
                return crate::ui::viewer_extra::editor(&self.win, self.client.clone(), a.clone(), w, h, refresh);
            }
            "trim" => {
                if a.is_image {
                    return self.win.toast(crate::i18n::t("Only videos can be trimmed"));
                }
                let secs = a.duration.as_deref().map(parse_duration).unwrap_or(0.0);
                return crate::ui::viewer_extra::trim(&self.win, self.client.clone(), a.clone(), secs);
            }
            "delete" if crate::data::prefs::load().confirm_delete && !CONFIRMED.with(|c| c.replace(false)) => {
                let d = adw::AlertDialog::new(Some(crate::i18n::t("Move to the trash?")), Some(crate::i18n::t("You can restore it from the trash.")));
                d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Move to trash"))]);
                d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
                let st = self.clone();
                d.connect_response(None, move |_, r| {
                    if r == "ok" {
                        CONFIRMED.with(|c| c.set(true));
                        st.action("delete");
                    }
                });
                d.present(Some(self.win.widget()));
                return;
            }
            _ => {}
        }
        if what == "album" {
            crate::ui::library::pick_album(&self.win, self.client.clone(), ids, || {});
            return;
        }
        if what == "save" || what == "download" {
            return self.save_copy(&a);
        }
        let (st, client) = (self.clone(), self.client.clone());
        let new_fav = !a.is_favorite;
        rt::spawn_local(async move {
            let ids2 = ids.clone();
            let res = rt::run(async move {
                match what {
                    "favorite" => client.update_assets(&ids2, serde_json::json!({"isFavorite": new_fav})).await,
                    "archive" => client.update_assets(&ids2, serde_json::json!({"visibility": "archive"})).await,
                    "delete" => client.delete_assets(&ids2, false).await,
                    "restore" => client.restore_assets(&ids2).await,
                    _ => Ok(()),
                }
            })
            .await;
            if let Err(e) = res {
                st.win.toast(&util::humanize(&e));
                return;
            }
            match what {
                "favorite" => {
                    if let Some(x) = st.assets.borrow_mut().get_mut(st.index.get()) {
                        x.is_favorite = new_fav;
                    }
                    st.set_fav(new_fav);
                }
                _ => {
                    st.win.toast(match what {
                        "archive" => crate::i18n::t("Archived"),
                        "delete" => crate::i18n::t("Moved to the trash"),
                        _ => crate::i18n::t("Restored"),
                    });
                    // Take it out of the list and show the next one.
                    let i = st.index.get();
                    st.assets.borrow_mut().remove(i);
                    let n = st.assets.borrow().len();
                    if n == 0 {
                        st.win.nav().pop();
                    } else {
                        st.show(i.min(n - 1), gtk::StackTransitionType::Crossfade);
                    }
                }
            }
        });
    }

    /// Plays the moving part of a live photo over the still.
    fn play_live(self: &Rc<Self>) {
        let Some(vid) = self.detail.borrow().as_ref().and_then(|d| d.live_photo_video_id.clone()) else { return };
        let a = Asset::remote(vid, false);
        let child = self.video(&a);
        let name = format!("live-{}", a.id);
        self.stage.add_named(&child, Some(&name));
        self.stage.set_transition_type(gtk::StackTransitionType::Crossfade);
        self.stage.set_visible_child_name(&name);
    }

    /// Saves the original into Downloads (the Linux stand-in for Android's share sheet).
    fn save_copy(self: &Rc<Self>, a: &Asset) {
        let (st, client, id) = (self.clone(), self.client.clone(), a.id.clone());
        rt::spawn_local(async move {
            let c2 = client.clone();
            let id2 = id.clone();
            let name = rt::run(async move { c2.asset(&id2).await.map(|d| d.original_file_name) }).await.unwrap_or_else(|_| format!("{id}.jpg"));
            let dir = glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(glib::home_dir);
            let dest = dir.join(&name);
            st.win.toast(&crate::i18n::f("Saving {name}…", &[("name", &name as &dyn std::fmt::Display)]));
            let d2 = dest.clone();
            match rt::run(async move { client.download(&format!("/assets/{id}/original"), &d2).await }).await {
                Ok(()) => st.win.toast(&crate::i18n::f("Saved to {a0}", &[("a0", &dest.display() as &dyn std::fmt::Display)])),
                Err(e) => st.win.toast(&util::humanize(&e)),
            }
        });
    }

    fn info(self: &Rc<Self>) {
        let Some(a) = self.current() else { return };
        let (st, client) = (self.clone(), self.client.clone());
        rt::spawn_local(async move {
            let id = a.id.clone();
            let d = match rt::run(async move { client.asset(&id).await }).await {
                Ok(d) => d,
                Err(e) => return st.win.toast(&util::humanize(&e)),
            };
            let page = adw::PreferencesPage::new();
            let g = adw::PreferencesGroup::new();
            let row = |t: &str, s: String| adw::ActionRow::builder().title(t).subtitle(glib::markup_escape_text(&s)).subtitle_selectable(true).build();
            g.add(&row(crate::i18n::t("Taken"), util::date_label(&d.local_date_time)));
            g.add(&row(crate::i18n::t("File"), d.original_file_name.clone()));
            if let Some(e) = &d.exif_info {
                let mut size = String::new();
                if let (Some(w), Some(h)) = (e.exif_image_width, e.exif_image_height) {
                    size = format!("{w} × {h}");
                }
                if let Some(b) = e.file_size_in_byte {
                    size = if size.is_empty() { util::bytes(b) } else { format!("{size} · {}", util::bytes(b)) };
                }
                if !size.is_empty() {
                    g.add(&row(crate::i18n::t("Size"), size));
                }
                let camera = [e.make.clone(), e.model.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
                if !camera.is_empty() {
                    let mut s = camera;
                    let mut bits = vec![];
                    if let Some(f) = e.f_number { bits.push(format!("ƒ/{f}")); }
                    if let Some(t) = &e.exposure_time { bits.push(format!("{t} s")); }
                    if let Some(fl) = e.focal_length { bits.push(crate::i18n::f("{fl} mm", &[("fl", &fl as &dyn std::fmt::Display)])); }
                    if let Some(iso) = e.iso { bits.push(crate::i18n::f("ISO {iso}", &[("iso", &iso as &dyn std::fmt::Display)])); }
                    if !bits.is_empty() { s = format!("{s}\n{}", bits.join(" · ")); }
                    g.add(&row(crate::i18n::t("Camera"), s));
                }
                let place = [e.city.clone(), e.state.clone(), e.country.clone()].into_iter().flatten().collect::<Vec<_>>().join(", ");
                if !place.is_empty() {
                    g.add(&row(crate::i18n::t("Place"), place));
                }
                if let Some(desc) = e.description.clone().filter(|d| !d.is_empty()) {
                    g.add(&row(crate::i18n::t("Description"), desc));
                }
            }
            if let Some(people) = d.people.as_ref().filter(|p| !p.is_empty()) {
                let names: Vec<String> = people.iter().map(|p| if p.name.is_empty() { crate::i18n::t("Unnamed").into() } else { p.name.clone() }).collect();
                g.add(&row(crate::i18n::t("People"), names.join(", ")));
            }
            if let Some(o) = &d.owner {
                if Some(&o.id) != st.win.account().map(|a| a.user_id).as_ref() {
                    g.add(&row(crate::i18n::t("Owner"), o.name.clone()));
                }
            }
            page.add(&g);
            // A mini map of where it was taken (when maps are on).
            #[cfg(feature = "maps")]
            if let (Some(lat), Some(lon), true) = (d.exif_info.as_ref().and_then(|e| e.latitude), d.exif_info.as_ref().and_then(|e| e.longitude), crate::data::prefs::load().show_maps) {
                use shumate::prelude::*;
                let registry = shumate::MapSourceRegistry::with_defaults();
                if let Some(source) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) {
                    let map = shumate::SimpleMap::builder().height_request(180).show_zoom_buttons(false).build();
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
                    let mg = adw::PreferencesGroup::new();
                    mg.add(&map);
                    page.add(&mg);
                }
            }
            let dialog = adw::Dialog::builder().title(crate::i18n::t("Details")).content_height(520).child(&{
                let tv = adw::ToolbarView::new();
                tv.add_top_bar(&adw::HeaderBar::new());
                tv.set_content(Some(&page));
                tv
            }).build();
            dialog.present(Some(st.win.widget()));
            st.detail.replace(Some(d));
        });
    }
}

thread_local! {
    static CONFIRMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// "0:01:23.456" → seconds.
fn parse_duration(d: &str) -> f64 {
    let p: Vec<f64> = d.split(':').filter_map(|x| x.parse().ok()).collect();
    match p.len() {
        3 => p[0] * 3600.0 + p[1] * 60.0 + p[2],
        2 => p[0] * 60.0 + p[1],
        1 => p[0],
        _ => 0.0,
    }
}
