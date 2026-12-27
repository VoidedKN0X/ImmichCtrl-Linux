// SPDX-License-Identifier: GPL-3.0-only
//! Full-screen viewer (ViewerScreen.kt): swipe between photos, pinch to zoom, videos,
//! and the actions in a floating glass island.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::json;

use crate::api::models::{Asset, AssetDto, Stack};
use crate::api::Client;
use crate::data::{prefs, thumbs};
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::actions::{self, Place};
use crate::ui::sheet::{self, danger, item};
use crate::ui::{details, grid, util, viewer_extra, window::Window};

thread_local! {
    /// The open viewers: what an action changes shows in them too.
    static OPEN: RefCell<Vec<Weak<State>>> = const { RefCell::new(vec![]) };
}

struct State {
    win: Window,
    client: Client,
    assets: RefCell<Vec<Asset>>,
    /// The grid it was opened from (0: none).
    list: u64,
    index: Cell<usize>,
    /// Another photo of the same stack, picked in the strip.
    picked: RefCell<Option<Asset>>,
    place: Place,
    page: glib::WeakRef<adw::NavigationPage>,
    stage: gtk::Stack,
    title: adw::WindowTitle,
    island: gtk::Box,
    strip: gtk::Box,
    strip_scroll: gtk::ScrolledWindow,
    whose: gtk::Label,
    live: gtk::Button,
    zoom: Cell<f64>,
    detail: RefCell<Option<AssetDto>>,
    stack: RefCell<Option<Stack>>,
}

fn opened() -> Vec<Rc<State>> {
    OPEN.with(|o| {
        let mut o = o.borrow_mut();
        o.retain(|w| w.strong_count() > 0);
        o.iter().filter_map(|w| w.upgrade()).collect()
    })
}

/// These photos went elsewhere (trash, archive, locked folder): the viewer goes on with the next.
pub fn removed(ids: &[String]) {
    for st in opened() {
        st.take_out(ids);
    }
}

/// The list a viewer goes through got longer: `last` was its last photo.
pub fn added(list: u64, last: &str, new: &[Asset]) {
    for st in opened() {
        if st.list == list && st.assets.borrow().last().is_some_and(|a| a.id == last) {
            st.assets.borrow_mut().extend_from_slice(new);
            st.count();
        }
    }
}

/// Changes these photos in the open viewer.
pub fn edited(ids: &[String], f: &dyn Fn(&mut Asset)) {
    for st in opened() {
        let shown = st.current().is_some_and(|a| ids.contains(&a.id));
        for a in st.assets.borrow_mut().iter_mut().filter(|a| ids.contains(&a.id)) {
            f(a);
        }
        if let Some(a) = st.picked.borrow_mut().as_mut().filter(|a| ids.contains(&a.id)) {
            f(a);
        }
        if shown {
            st.fill_island();
        }
    }
}

pub fn open(win: &Window, client: Client, assets: Vec<Asset>, index: usize, place: Place) {
    open_from(0, win, client, assets, index, place);
}

/// The viewer for a grid's photos; it goes on with the grid's further pages.
pub fn open_from(list: u64, win: &Window, client: Client, assets: Vec<Asset>, index: usize, place: Place) {
    if assets.is_empty() {
        return;
    }
    let title = adw::WindowTitle::new("", "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let stage = gtk::Stack::builder().transition_type(gtk::StackTransitionType::SlideLeftRight).vexpand(true).build();
    stage.add_css_class("viewer");
    // The floating glass island with the actions, and the strip of a stack's photos above it.
    let island = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    island.add_css_class("ctrl-island");
    island.set_halign(gtk::Align::Center);
    let strip = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
    let strip_scroll = gtk::ScrolledWindow::builder().child(&strip).vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).margin_start(16).margin_end(16).margin_bottom(10).visible(false).build();
    let bottom = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::End).build();
    bottom.append(&strip_scroll);
    bottom.append(&island);
    let whose = gtk::Label::builder().css_classes(["viewer-badge"]).halign(gtk::Align::Center).valign(gtk::Align::Start).ellipsize(gtk::pango::EllipsizeMode::End).visible(false).build();
    // Live photos: the moving part.
    let live = gtk::Button::builder().label("LIVE").tooltip_text(t("Live photo")).css_classes(["flat", "pill", "live-badge"]).visible(false).build();
    header.pack_end(&live);

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stage));
    overlay.add_overlay(&bottom);
    overlay.add_overlay(&whose);
    let page = util::toolbar_page(t("Photo"), &header, &overlay);
    let st = Rc::new(State {
        win: win.clone(),
        client,
        assets: RefCell::new(assets),
        list,
        index: Cell::new(index),
        picked: RefCell::new(None),
        place,
        page: page.downgrade(),
        stage,
        title,
        island,
        strip,
        strip_scroll,
        whose,
        live: live.clone(),
        zoom: Cell::new(1.0),
        detail: RefCell::new(None),
        stack: RefCell::new(None),
    });
    OPEN.with(|o| o.borrow_mut().push(Rc::downgrade(&st)));

    // Swipe left/right for the next and previous photo; pinch to zoom.
    let swipe = gtk::GestureSwipe::new();
    {
        let st = st.clone();
        swipe.connect_swipe(move |_, vx, vy| {
            if st.zoom.get() > 1.05 || vx.abs() < vy.abs() || vx.abs() < 300.0 {
                return;
            }
            st.step(vx < 0.0);
        });
    }
    overlay.add_controller(swipe);
    let keys = gtk::EventControllerKey::new();
    {
        let st = st.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gtk::gdk::Key::Right || k == gtk::gdk::Key::Left {
                st.step(k == gtk::gdk::Key::Right);
            }
            glib::Propagation::Proceed
        });
    }
    overlay.add_controller(keys);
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
        self.picked.borrow().clone().or_else(|| self.assets.borrow().get(self.index.get()).cloned())
    }

    fn step(self: &Rc<Self>, next: bool) {
        let (i, n) = (self.index.get(), self.assets.borrow().len());
        if next && i + 1 < n {
            self.show(i + 1, gtk::StackTransitionType::SlideLeft);
        } else if !next && i > 0 {
            self.show(i - 1, gtk::StackTransitionType::SlideRight);
        }
    }

    fn show(self: &Rc<Self>, i: usize, transition: gtk::StackTransitionType) {
        self.index.set(i);
        self.picked.replace(None);
        self.stack.replace(None);
        self.fill_strip();
        self.display(transition);
    }

    fn count(&self) {
        self.title.set_subtitle(&f("{a0} of {a1}", &[("a0", &(self.index.get() + 1)), ("a1", &self.assets.borrow().len())]));
    }

    /// Shows the current photo (or the one picked in the strip).
    fn display(self: &Rc<Self>, transition: gtk::StackTransitionType) {
        let i = self.index.get();
        self.zoom.set(1.0);
        let Some(a) = self.current() else { return };
        self.title.set_title(&util::date_label(&a.created));
        self.count();
        // Near the end of a list that comes in pages: the next one.
        let last = self.assets.borrow().last().filter(|_| i + 5 >= self.assets.borrow().len()).map(|a| a.id.clone());
        if let Some(last) = last {
            grid::more_after(self.list, &last);
        }
        self.detail.replace(None);
        self.live.set_visible(false);
        self.whose.set_visible(false);
        self.fill_island();
        if a.is_remote() {
            // The full details (size, stack, live photo, whose it is) for the actions.
            let (st, client, id) = (self.clone(), self.client.clone(), a.id.clone());
            rt::spawn_local(async move {
                let id2 = id.clone();
                let Ok(d) = rt::run(async move { client.asset(&id2).await }).await else { return };
                if st.current().is_some_and(|c| c.id == id) {
                    st.learnt(d);
                }
            });
        }
        let child = if a.is_image { self.photo(&a) } else { self.video(&a) };
        // A name of its own each time: the same photo again after an edit is a new picture.
        let name = format!("a{}", glib::uuid_string_random());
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

    fn learnt(self: &Rc<Self>, d: AssetDto) {
        self.live.set_visible(d.live_photo_video_id.is_some());
        let me = self.win.account().map(|a| a.user_id).unwrap_or_default();
        if !d.owner_id.is_empty() && d.owner_id != me {
            self.whose.set_label(&match d.owner.as_ref().filter(|o| !o.name.is_empty()) {
                Some(o) => f("{a0}'s photo", &[("a0", &o.name)]),
                None => t("Shared with you").to_string(),
            });
            self.whose.set_visible(true);
        }
        // The month list says less than the details do (whose, archived).
        let now = d.to_asset();
        let upd = |a: &mut Asset| {
            if a.id == now.id {
                (a.owner, a.visibility, a.is_favorite) = (now.owner.clone(), now.visibility.clone(), now.is_favorite);
            }
        };
        self.assets.borrow_mut().iter_mut().for_each(upd);
        self.picked.borrow_mut().iter_mut().for_each(upd);
        let stack = d.stack.as_ref().map(|s| s.id.clone()).filter(|_| self.stack.borrow().is_none() && self.place != Place::Trash);
        self.detail.replace(Some(d));
        self.fill_island();
        if let Some(sid) = stack {
            let (st, c, i) = (self.clone(), self.client.clone(), self.index.get());
            rt::spawn_local(async move {
                let Ok(s) = rt::run(async move { c.stack(&sid).await }).await else { return };
                if st.index.get() == i && s.assets.len() > 1 {
                    st.stack.replace(Some(s));
                    st.fill_strip();
                }
            });
        }
    }

    /// Small pictures of the photos in this one's stack; the one on screen is outlined.
    fn fill_strip(self: &Rc<Self>) {
        while let Some(c) = self.strip.first_child() {
            self.strip.remove(&c);
        }
        let stack = self.stack.borrow().clone();
        self.strip_scroll.set_visible(stack.is_some());
        let Some(s) = stack else { return };
        let shown = self.current().map(|a| a.id).unwrap_or_default();
        for d in &s.assets {
            let b = gtk::Button::builder().child(&util::thumb(&self.client, Some(&d.id), 52)).css_classes(["flat", "strip-thumb"]).tooltip_text(t("Photo")).build();
            if d.id == shown {
                b.add_css_class("shown");
            }
            let (st, a) = (Rc::downgrade(self), d.to_asset());
            b.connect_clicked(move |_| {
                let Some(st) = st.upgrade() else { return };
                let own = st.assets.borrow().get(st.index.get()).is_some_and(|x| x.id == a.id);
                st.picked.replace((!own).then(|| a.clone()));
                st.display(gtk::StackTransitionType::Crossfade);
                st.fill_strip();
            });
            self.strip.append(&b);
        }
    }

    fn mine(&self) -> bool {
        self.current().is_some_and(|a| actions::is_mine(&self.win, &a))
    }

    fn fill_island(self: &Rc<Self>) {
        while let Some(c) = self.island.first_child() {
            self.island.remove(&c);
        }
        let Some(a) = self.current() else { return };
        let add = |icon: &str, tip: &str, run: fn(&Rc<State>, Asset)| {
            let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat", "circular"]).build();
            let st = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some((st, a)) = st.upgrade().and_then(|s| Some((s.clone(), s.current()?))) {
                    run(&st, a);
                }
            });
            self.island.append(&b);
            b
        };
        let info = || add("help-about-symbolic", t("Details"), |st, a| st.info(&a));
        let delete = |tip| add("user-trash-symbolic", tip, |st, a| actions::ask_trash(&st.win, &st.client, vec![a], false, || {}));
        if prefs::load().read_only {
            info();
        } else if !a.is_remote() {
            add("cloud-upload-symbolic", t("Upload"), |st, a| actions::upload(&st.win, &st.client, &[a], None));
            add("send-to-symbolic", t("Share"), |st, a| viewer_extra::share(&st.win, st.client.clone(), vec![a], || {}));
            if !a.is_image {
                add("edit-cut-symbolic", t("Trim"), |st, a| st.trim(a));
            }
            info();
            delete(t("Delete"));
        } else if self.place == Place::Trash {
            add("edit-undo-symbolic", t("Restore"), |st, a| actions::restore(&st.win, &st.client, &[a]));
            info();
            add("user-trash-full-symbolic", t("Delete"), |st, a| actions::ask_trash(&st.win, &st.client, vec![a], true, || {}));
        } else if self.place == Place::Locked {
            add("changes-allow-symbolic", t("Unlock"), |st, a| actions::set_visibility(&st.win, &st.client, &[a], "timeline", t("Moved out of the locked folder").into()));
            info();
            delete(t("Delete"));
            add("view-more-symbolic", t("More"), |st, a| st.more(a));
        } else {
            add("send-to-symbolic", t("Share"), |st, a| viewer_extra::share(&st.win, st.client.clone(), vec![a], || {}));
            let mine = self.mine();
            if mine {
                if a.is_favorite {
                    add("emblem-favorite-symbolic", t("Unfavourite"), |st, a| actions::set_favorite(&st.win, &st.client, &[a], false)).add_css_class("accent");
                } else {
                    add("heart-outline-symbolic", t("Favourite"), |st, a| actions::set_favorite(&st.win, &st.client, &[a], true));
                }
                if a.is_image {
                    add("document-edit-symbolic", t("Edit"), |st, a| st.edit(a));
                } else {
                    add("edit-cut-symbolic", t("Trim"), |st, a| st.trim(a));
                }
            }
            info();
            if mine {
                delete(t("Delete"));
            }
            add("view-more-symbolic", t("More"), |st, a| st.more(a));
        }
    }

    fn take_out(self: &Rc<Self>, ids: &[String]) {
        let was = self.current().map(|a| a.id);
        let i = self.index.get();
        let before = {
            let mut v = self.assets.borrow_mut();
            let before = v.iter().take(i).filter(|a| ids.contains(&a.id)).count();
            v.retain(|a| !ids.contains(&a.id));
            before
        };
        let n = self.assets.borrow().len();
        let i = i - before;
        self.index.set(i);
        if !was.is_some_and(|w| ids.contains(&w)) {
            return;
        }
        if n > 0 {
            return self.show(i.min(n - 1), gtk::StackTransitionType::Crossfade);
        }
        // Nothing left to look at: back, also when another page lies over this one.
        if let Some(p) = self.page.upgrade() {
            let nav = self.win.nav();
            if nav.visible_page().as_ref() == Some(&p) {
                nav.pop();
            }
        }
    }

    /// Shows the photo again after it was changed.
    fn again(self: &Rc<Self>) -> impl Fn() + 'static {
        let st = Rc::downgrade(self);
        move || {
            if let Some(st) = st.upgrade() {
                st.display(gtk::StackTransitionType::None);
            }
        }
    }

    fn info(self: &Rc<Self>, a: &Asset) {
        let then = |f: fn(&Rc<State>, Asset)| -> Rc<dyn Fn()> {
            let (st, a) = (self.clone(), a.clone());
            Rc::new(move || f(&st, a.clone()))
        };
        details::open(&self.win, self.client.clone(), a, details::Then {
            date: then(|st, a| actions::set_date(&st.win, &st.client, vec![a], st.again())),
            location: then(|st, a| actions::set_location(&st.win, &st.client, vec![a], st.again())),
        });
    }

    fn edit(self: &Rc<Self>, a: Asset) {
        let (w, h) = self
            .detail
            .borrow()
            .as_ref()
            .map(|d| {
                let e = d.exif_info.clone().unwrap_or_default();
                (e.exif_image_width.map(|x| x as f64).or(d.width).unwrap_or(0.0), e.exif_image_height.map(|x| x as f64).or(d.height).unwrap_or(0.0))
            })
            .unwrap_or_default();
        let id = a.id.clone();
        let again = self.again();
        viewer_extra::editor(&self.win, self.client.clone(), a, w, h, move || {
            thumbs::forget(std::slice::from_ref(&id));
            again();
            grid::refresh_all();
        });
    }

    fn trim(&self, a: Asset) {
        let secs = a.duration.as_deref().map(parse_duration).unwrap_or(0.0);
        viewer_extra::trim(&self.win, self.client.clone(), a, secs);
    }

    /// The rest of what can be done with a photo, in Android's order.
    fn more(self: &Rc<Self>, a: Asset) {
        let mine = self.mine();
        let locked = self.place == Place::Locked;
        let act = |run: fn(&Rc<State>, Asset)| {
            let (st, a) = (self.clone(), a.clone());
            move || run(&st, a.clone())
        };
        // A request about this photo, with a message when it's done.
        let job = |said: &'static str, name: &'static str| {
            let (st, id) = (self.clone(), a.id.clone());
            move || {
                let (c, id) = (st.client.clone(), id.clone());
                sheet::task(&st.win, t(said).into(), async move { c.asset_job(&id, name).await }, || {});
            }
        };
        let mut v = vec![
            item("list-add-symbolic", t("Add to album"), act(|st, a| actions::pick_album(&st.win, &st.client, vec![a], || {}))),
            item("folder-download-symbolic", t("Save to phone"), act(|st, a| actions::save_to_phone(&st.win, &st.client, &[a]))),
            item("insert-link-symbolic", t("Share a link"), act(|st, a| viewer_extra::shared_link_dialog(&st.win, st.client.clone(), None, Some(vec![a.id]), || {}))),
            item("media-playback-start-symbolic", t("Slideshow"), act(|st, _| viewer_extra::slideshow(&st.win, st.client.clone(), st.assets.borrow().clone(), st.index.get()))),
        ];
        if a.is_image && actions::server().ocr {
            v.push(item("insert-text-symbolic", t("Text in this photo"), act(|st, a| viewer_extra::copy_text(&st.win, st.client.clone(), a.id))));
        }
        if a.is_remote() && !locked && actions::server().smart {
            v.push(item("system-search-symbolic", t("Similar photos"), act(|st, a| crate::ui::collections::similar(&st.win, st.client.clone(), a.id))));
        }
        if a.is_image {
            v.push(item("system-users-symbolic", t("People in this photo"), act(|st, a| viewer_extra::faces(&st.win, st.client.clone(), a.id, st.again()))));
        }
        if mine {
            v.push(item("tag-symbolic", t("Tags"), act(|st, a| crate::ui::tags::edit(&st.win, &st.client, &[a], || {}))));
            v.push(item("x-office-calendar-symbolic", t("Change date and time"), act(|st, a| actions::set_date(&st.win, &st.client, vec![a], st.again()))));
            v.push(item("mark-location-symbolic", t("Change location"), act(|st, a| actions::set_location(&st.win, &st.client, vec![a], st.again()))));
            if a.visibility == "archive" {
                v.push(item("package-x-generic-symbolic", t("Unarchive"), act(|st, a| actions::set_visibility(&st.win, &st.client, &[a], "timeline", t("Moved back to Photos").into()))));
            } else if !locked {
                v.push(item("package-x-generic-symbolic", t("Archive"), act(|st, a| actions::set_visibility(&st.win, &st.client, &[a], "archive", t("Archived").into()))));
            }
            if !locked {
                v.push(item("system-lock-screen-symbolic", t("Move to locked folder"), act(|st, a| actions::set_visibility(&st.win, &st.client, &[a], "locked", t("Moved to the locked folder").into()))));
            }
        }
        if let (Some(s), true) = (self.stack.borrow().as_ref(), mine) {
            if s.primary_asset_id != a.id {
                v.push(item("go-top-symbolic", t("Show this on top of the stack"), act(|st, a| st.on_stack(t("Stack cover changed"), move |c, s| Box::pin(async move { c.set_stack_primary(&s, &a.id).await })))));
            }
            v.push(item("list-remove-symbolic", t("Take out of the stack"), act(|st, a| st.on_stack(t("Removed from the stack"), move |c, s| Box::pin(async move { c.remove_from_stack(&s, &a.id).await })))));
            v.push(item("view-paged-symbolic", t("Unstack all"), act(|st, _| st.on_stack(t("Unstacked"), move |c, s| Box::pin(async move { c.delete_stack(&s).await })))));
        }
        if let Place::Album { id, can_edit: true } = &self.place {
            let (st, album, aid) = (self.clone(), id.clone(), a.id.clone());
            v.push(item("image-x-generic-symbolic", t("Use as album cover"), move || {
                let (c, album, aid) = (st.client.clone(), album.clone(), aid.clone());
                sheet::task(&st.win, t("Album cover changed").into(), async move { c.update_album(&album, json!({"albumThumbnailAssetId": aid})).await }, crate::ui::library::reload_albums);
            }));
            let (st, album, a) = (self.clone(), id.clone(), a.clone());
            v.push(item("list-remove-symbolic", t("Remove from album"), move || actions::remove_from_album(&st.win, &st.client, album.clone(), std::slice::from_ref(&a))));
        }
        if !crate::backup::phone_copies(&self.client.owner, std::slice::from_ref(&a.id)).is_empty() {
            v.push(item("phone-symbolic", t("Delete from this phone only"), act(|st, a| actions::delete_from_phone(&st.win, &st.client, &[a]))));
        }
        if mine {
            v.push(item("view-refresh-symbolic", t("Refresh metadata"), job("Metadata refresh queued", "refresh-metadata")));
            v.push(item("view-refresh-symbolic", t("Regenerate thumbnails"), job("Thumbnails queued", "regenerate-thumbnail")));
            v.push(danger("user-trash-full-symbolic", t("Delete permanently"), act(|st, a| actions::ask_trash(&st.win, &st.client, vec![a], true, || {}))));
        }
        sheet::actions(&self.win, &util::date_label(&a.created), v);
    }

    /// Changes the stack of the photo on screen, then shows what is left of it.
    fn on_stack(self: &Rc<Self>, said: &str, run: impl FnOnce(Client, String) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>>) {
        let Some(id) = self.stack.borrow().as_ref().map(|s| s.id.clone()) else { return };
        let st = self.clone();
        sheet::task(&self.win, said.into(), run(self.client.clone(), id), move || {
            st.show(st.index.get(), gtk::StackTransitionType::None);
            grid::refresh_all();
        });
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
            crate::ui::quiet::video(&v);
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
        let path = thumbs::video_path(&self.client.owner, &a.id, 0);
        let size = if actions::server().streams { crate::data::prefs::load().video_size } else { 0 };
        let small = (size > 0).then(|| (size, thumbs::video_path(&self.client.owner, &a.id, size)));
        let (client, id, stack2, win, spin) = (self.client.clone(), a.id.clone(), stack.clone(), self.win.clone(), spin.clone());
        rt::spawn_local(async move {
            let res = rt::run(async move {
                let p = path;
                // (The whole one is there already: that is the better one, and nothing to fetch.)
                if tokio::fs::metadata(&p).await.is_ok() {
                    return Ok(p);
                }
                if thumbs::is_private(&id) {
                    if let Some(d) = p.parent() {
                        tokio::fs::create_dir_all(d).await?;
                    }
                } else {
                    crate::data::kept::make(&crate::data::kept::cache(&client.owner), "video")?;
                }
                if let Some((size, small)) = small {
                    if tokio::fs::metadata(&small).await.is_ok() {
                        return Ok(small);
                    }
                    match crate::data::stream::fetch(&client, &id, size, &small).await {
                        Ok(()) => return Ok(small),
                        // The server can't make a smaller one: the whole video, as ever.
                        Err(e) if crate::data::stream::cannot(&e) => {}
                        Err(e) => return Err(e),
                    }
                }
                client.download(&format!("/assets/{id}/video/playback"), &p).await.map(|_| p)
            })
            .await;
            match res {
                Ok(path) => {
                    let video = gtk::Video::for_filename(Some(&path));
                    let p = crate::data::prefs::load();
                    video.set_autoplay(p.auto_play_videos);
                    video.set_loop(p.loop_videos);
                    crate::ui::quiet::video(&video);
                    stack2.add_named(&video, Some("video"));
                    stack2.set_visible_child_name("video");
                }
                Err(e) => {
                    // Nothing is on its way any more.
                    spin.set_visible(false);
                    win.toast(&util::humanize(&e));
                }
            }
        });
        stack.upcast()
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
}

/// "0:01:23.456" → seconds.
fn parse_duration(d: &str) -> f64 {
    crate::api::models::duration_secs(&json!(d)).unwrap_or(0.0)
}
