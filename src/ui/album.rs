// SPDX-License-Identifier: GPL-3.0-only
//! One album (AlbumScreen.kt): its photos, sharing with people (editors and viewers),
//! comments and likes, shared link, rename, description, order, offline, leaving and deleting.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::json;

use crate::api::calls::TimelineQuery;
use crate::api::models::{Activity, AlbumFull, Asset};
use crate::api::Client;
use crate::i18n::{f, items, t};
use crate::rt;
use crate::ui::actions::{self, Place};
use crate::ui::sheet::{self, danger, item, run};
use crate::ui::{grid, library, util, viewer_extra, window::Window};

thread_local! {
    /// The albums on open pages, so a change made elsewhere shows in them.
    static OPEN: RefCell<Vec<Weak<Page>>> = const { RefCell::new(vec![]) };
}

struct Page {
    win: Window,
    client: Client,
    id: String,
    nav: adw::NavigationPage,
    album: RefCell<AlbumFull>,
    facts: gtk::Label,
    text: gtk::Label,
    faces: gtk::Box,
    /// Who added how many photos.
    added: gtk::Label,
    /// What the page was built for: another order or other rights build it again.
    built: RefCell<Option<Look>>,
}

#[derive(Clone, PartialEq)]
struct Look {
    order: Option<String>,
    owner: bool,
    edit: bool,
    activity: bool,
}

/// Albums changed (photos added, renamed, …): the open album pages follow.
pub fn changed() {
    let open: Vec<Rc<Page>> = OPEN.with(|o| {
        let mut o = o.borrow_mut();
        o.retain(|w| w.strong_count() > 0);
        o.iter().filter_map(|w| w.upgrade()).collect()
    });
    for p in open.into_iter().filter(|p| p.built.borrow().is_some()) {
        p.load();
    }
}

pub fn open(win: &Window, client: Client, id: String, name: String) {
    let name = if name.trim().is_empty() { t("Untitled").to_string() } else { name };
    let spin = adw::Spinner::builder().width_request(48).height_request(48).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    let nav = util::toolbar_page(&name, &util::back_bar(), &spin);
    let p = Rc::new(Page {
        win: win.clone(),
        client,
        id,
        nav: nav.clone(),
        album: Default::default(),
        facts: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label", "heading"]).build(),
        added: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label", "caption"]).margin_top(8).visible(false).build(),
        text: gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(4).ellipsize(gtk::pango::EllipsizeMode::End).margin_top(6).build(),
        faces: gtk::Box::builder().spacing(4).margin_top(10).build(),
        built: Default::default(),
    });
    OPEN.with(|o| o.borrow_mut().push(Rc::downgrade(&p)));
    p.load();
    // The page keeps it for as long as it is open.
    util::on_left(win, &nav, move || drop(p));
    win.push(&nav);
}

/// Who added how many, most first; the people who left the album together at the end.
fn contributions(a: &AlbumFull, me: &str) -> Vec<(String, usize)> {
    let name = |id: &str| a.owner.iter().chain(a.album_users.iter().map(|m| &m.user)).find(|u| u.id == id).map(|u| if id == me { t("You").to_string() } else { u.name.clone() });
    let (mut here, mut left) = (vec![], 0);
    for c in a.contributor_counts.iter().flatten().filter(|c| c.asset_count > 0) {
        match name(&c.user_id) {
            Some(n) => here.push((n, c.asset_count)),
            None => left += c.asset_count,
        }
    }
    here.sort_by_key(|c| std::cmp::Reverse(c.1));
    if left > 0 {
        here.push((t("people who left").into(), left));
    }
    here
}

/// "3 Mar 2024 – 9 Mar 2024", one date when both are the same.
fn range(from: &str, to: &str) -> String {
    match (from, to) {
        ("", x) | (x, "") => x.to_string(),
        (a, b) if a == b => a.to_string(),
        (a, b) => format!("{a} – {b}"),
    }
}

fn day(iso: Option<&str>) -> String {
    iso.and_then(|i| glib::DateTime::from_iso8601(i, Some(&glib::TimeZone::utc())).ok()).map(|d| crate::i18n::format_date(&d, "%e %b %Y").trim().to_string()).unwrap_or_default()
}

impl Page {
    fn me(&self) -> String {
        self.win.account().map(|a| a.user_id).unwrap_or_default()
    }

    fn load(self: &Rc<Self>) {
        let (this, c, id) = (self.clone(), self.client.clone(), self.id.clone());
        rt::spawn_local(async move {
            match rt::run(async move { c.album_full(&id).await }).await {
                Ok(a) => this.show(a),
                Err(e) if this.built.borrow().is_none() => this.failed(&e),
                Err(e) => tracing::info!("album not read again: {e:#}"),
            }
        });
    }

    fn failed(self: &Rc<Self>, e: &anyhow::Error) {
        let s = adw::StatusPage::builder().icon_name("dialog-warning-symbolic").title(t("Couldn't load this")).description(glib::markup_escape_text(&util::humanize(e))).build();
        let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        // No connection, but it's saved on the phone.
        if let Some(o) = crate::data::offline::list(&self.client.owner).into_iter().find(|o| o.id == self.id) {
            let b = gtk::Button::builder().label(t("Offline album")).css_classes(["pill", "suggested-action"]).halign(gtk::Align::Center).build();
            let (w, c) = (self.win.clone(), self.client.clone());
            b.connect_clicked(move |_| crate::ui::local::folder_page(&w, c.clone(), o.files.iter().map(std::path::PathBuf::from).collect()));
            col.append(&b);
        }
        let again = gtk::Button::builder().label(t("Retry")).css_classes(["pill"]).halign(gtk::Align::Center).build();
        let this = self.clone();
        again.connect_clicked(move |_| {
            crate::api::ask_again();
            this.load();
        });
        col.append(&again);
        s.set_child(Some(&col));
        self.set(&util::back_bar(), &s);
    }

    fn set(&self, header: &adw::HeaderBar, child: &impl IsA<gtk::Widget>) {
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(header);
        tv.set_content(Some(child));
        let old = self.nav.child();
        self.nav.set_child(Some(&tv));
        if let Some(old) = old {
            crate::ui::release::removed(&old);
        }
    }

    fn show(self: &Rc<Self>, a: AlbumFull) {
        self.nav.set_title(if a.album_name.trim().is_empty() { t("Untitled") } else { &a.album_name });
        let dates = range(&day(a.start_date.as_deref()), &day(a.end_date.as_deref()));
        let n = items(a.asset_count);
        self.facts.set_label(&if dates.is_empty() { n } else { format!("{dates}  ·  {n}") });
        self.text.set_label(&a.description);
        self.text.set_visible(!a.description.trim().is_empty());
        while let Some(c) = self.faces.first_child() {
            self.faces.remove(&c);
        }
        let members = a.members();
        self.faces.set_visible(!members.is_empty());
        for u in a.owner.iter().chain(members.iter().map(|m| &m.user)) {
            self.faces.append(&adw::Avatar::builder().size(32).text(&u.name).show_initials(true).tooltip_text(&u.name).build());
        }
        let me = self.me();
        let added: Vec<String> = if members.is_empty() { vec![] } else { contributions(&a, &me).iter().map(|(who, n)| format!("{who} ({n})")).collect() };
        self.added.set_visible(!added.is_empty());
        self.added.set_label(&f("Added by {a0}", &[("a0", &added.join(", "))]));
        let ro = crate::data::prefs::load().read_only;
        let look = Look { order: a.order.clone(), owner: a.owner_user() == me && !ro, edit: a.can_edit(&me) && !ro, activity: a.shared && a.is_activity_enabled };
        self.album.replace(a);
        if self.built.borrow().as_ref() != Some(&look) {
            self.build(&look);
            self.built.replace(Some(look));
        }
    }

    fn build(self: &Rc<Self>, look: &Look) {
        let header = util::back_bar();
        let btn = |icon: &str, tip: &str, run: fn(&Rc<Page>)| {
            let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat"]).build();
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    run(&p);
                }
            });
            b
        };
        header.pack_end(&btn("view-more-symbolic", t("More"), |p| p.menu()));
        if look.activity {
            header.pack_end(&btn("chat-message-new-symbolic", t("Activity"), |p| p.activity()));
        }
        if look.owner {
            header.pack_end(&btn("contact-new-symbolic", t("Share"), |p| p.people()));
        }
        if look.edit {
            header.pack_end(&btn("list-add-symbolic", t("Add photos"), |p| p.add_menu()));
        }
        let g = Rc::new(grid::Grid::new(&self.win, self.client.clone(), grid::Source::Timeline(TimelineQuery { album_id: Some(self.id.clone()), order: look.order.clone(), ..Default::default() })));
        g.set_place(Place::Album { id: self.id.clone(), can_edit: look.edit });
        g.set_empty("folder-pictures-symbolic", t("This album is empty"), if look.edit { t("Add photos from your library or this phone.") } else { "" });
        actions::attach_bar(&self.win, &self.client, &g);
        if let Some(p) = self.facts.parent().and_downcast::<gtk::Box>() {
            for w in [self.facts.upcast_ref::<gtk::Widget>(), self.text.upcast_ref(), self.faces.upcast_ref(), self.added.upcast_ref()] {
                p.remove(w);
            }
        }
        let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_start(20).margin_end(20).margin_top(4).margin_bottom(8).build();
        for w in [self.facts.upcast_ref::<gtk::Widget>(), self.text.upcast_ref(), self.faces.upcast_ref(), self.added.upcast_ref()] {
            head.append(w);
        }
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.append(&head);
        col.append(&g.widget);
        self.set(&header, &col);
    }

    /// Changes the album, then shows it.
    fn change(self: &Rc<Self>, v: serde_json::Value) {
        let (c, id) = (self.client.clone(), self.id.clone());
        run(&self.win, async move { c.update_album(&id, v).await }, |_| library::reload_albums());
    }

    fn add_menu(self: &Rc<Self>) {
        let name = self.album.borrow().album_name.clone();
        let (a, b) = (self.clone(), self.clone());
        sheet::actions(&self.win, &f("Add to {a0}", &[("a0", &name)]), vec![
            item("folder-pictures-symbolic", t("From your Immich library"), move || pick_photos(&a)),
            item("phone-symbolic", t("Upload from this phone"), move || b.upload()),
        ]);
    }

    fn upload(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.add_mime_type("image/*");
        filter.add_mime_type("video/*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let this = self.clone();
        let chosen = move |files: Vec<std::path::PathBuf>| {
            let files: Vec<Asset> = files
                .into_iter()
                .map(|p| Asset { id: format!("local:{}", p.display()), is_image: true, local: Some(p.display().to_string()), ..Default::default() })
                .collect();
            let name = this.album.borrow().album_name.clone();
            actions::upload(&this.win, &this.client, &files, Some((this.id.clone(), name)));
        };
        // Test instances only: these files, without the file chooser (it is another program's window).
        if let Ok(v) = crate::hook!("IMMICHCTRL_TEST_FILES") {
            return chosen(v.split(':').map(Into::into).collect());
        }
        crate::data::away::expect_return();
        gtk::FileDialog::builder().title(t("Upload from this phone")).filters(&filters).build().open_multiple(Some(self.win.widget()), gio::Cancellable::NONE, move |r| {
            let Ok(list) = r else { return };
            chosen((0..list.n_items()).filter_map(|i| list.item(i).and_downcast::<gio::File>()?.path()).collect());
        });
    }

    fn menu(self: &Rc<Self>) {
        let a = self.album.borrow().clone();
        let look = self.built.borrow().clone();
        let Some(look) = look else { return };
        let ro = crate::data::prefs::load().read_only;
        let act = |run: fn(&Rc<Page>)| {
            let p = self.clone();
            move || run(&p)
        };
        let mut v = vec![];
        if ro {
            // (Nothing changes, on the phone neither.)
        } else if crate::data::offline::list(&self.client.owner).iter().any(|o| o.id == self.id) {
            v.push(item("folder-download-symbolic", t("Remove offline copy"), act(|p| {
                crate::data::offline::remove(&p.client.owner, &p.id);
                p.win.toast(t("Removed from this phone"));
            })));
        } else {
            v.push(item("folder-download-symbolic", t("Make available offline"), act(|p| keep_offline(&p.win, p.client.clone(), p.id.clone(), p.album.borrow().album_name.clone()))));
        }
        if look.edit {
            v.push(item("document-edit-symbolic", t("Rename"), act(|p| {
                let (this, name) = (p.clone(), p.album.borrow().album_name.clone());
                sheet::ask_text(&p.win, t("Rename album"), t("Name"), &name, t("Save"), false, move |n| this.change(json!({"albumName": n})));
            })));
            v.push(item("insert-text-symbolic", t("Edit description"), act(|p| {
                let (this, text) = (p.clone(), p.album.borrow().description.clone());
                sheet::ask_text(&p.win, t("Description"), t("Description"), &text, t("Save"), true, move |n| this.change(json!({"description": n})));
            })));
        }
        if let (true, Some(pinned)) = (look.edit, a.is_pinned) {
            v.push(item("view-pin-symbolic", t(if pinned { "Unpin album" } else { "Pin album" }), act(|p| p.pin())));
        }
        if look.owner {
            let oldest = a.order.as_deref() == Some("asc");
            let p = self.clone();
            v.push(item("view-sort-descending-symbolic", if oldest { t("Show newest first") } else { t("Show oldest first") }, move || p.change(json!({"order": if oldest { "desc" } else { "asc" }}))));
            v.push(item("insert-link-symbolic", t("Share a link"), act(|p| viewer_extra::shared_link_dialog(&p.win, p.client.clone(), Some(p.id.clone()), None, || {}))));
            let (p, on) = (self.clone(), !a.is_activity_enabled);
            v.push(item("chat-message-new-symbolic", if on { t("Turn on comments and likes") } else { t("Turn off comments and likes") }, move || p.change(json!({"isActivityEnabled": on}))));
            v.push(danger("user-trash-symbolic", t("Delete album"), act(|p| {
                let this = p.clone();
                let name = p.album.borrow().album_name.clone();
                sheet::confirm(&p.win, &f("Delete \"{a0}\"?", &[("a0", &name)]), t("The album goes away for everyone it's shared with. The photos in it stay in your library."), t("Delete"), true, move || {
                    let (c, id) = (this.client.clone(), this.id.clone());
                    let p = this.clone();
                    sheet::task(&this.win, t("Album deleted").into(), async move { c.delete_album(&id).await }, move || p.gone());
                });
            })));
        } else if !ro {
            v.push(danger("system-log-out-symbolic", t("Leave album"), act(|p| {
                let this = p.clone();
                let name = p.album.borrow().album_name.clone();
                sheet::confirm(&p.win, &f("Leave \"{a0}\"?", &[("a0", &name)]), t("You'll no longer see this album unless it's shared with you again."), t("Leave"), true, move || {
                    let (c, id, me) = (this.client.clone(), this.id.clone(), this.me());
                    let p = this.clone();
                    sheet::task(&this.win, t("Left the album").into(), async move { c.remove_album_user(&id, &me).await }, move || p.gone());
                });
            })));
        }
        if cfg!(feature = "maps") && crate::data::prefs::load().show_maps && self.client.at_least(3, 0) && a.asset_count > 0 {
            v.push(item("find-location-symbolic", t("Show on the map"), act(|p| crate::ui::collections::map(&p.win, p.client.clone(), Some((p.id.clone(), p.album.borrow().album_name.clone()))))));
        }
        v.push(item("media-playback-start-symbolic", t("Play as slideshow"), act(|p| p.play())));
        sheet::actions(&self.win, &a.album_name, v);
    }

    /// Pins the album or takes that back: the same for everybody in it, which is said before.
    fn pin(self: &Rc<Self>) {
        let a = self.album.borrow().clone();
        let on = a.is_pinned != Some(true);
        let this = self.clone();
        let go = move || {
            let (c, id) = (this.client.clone(), this.id.clone());
            sheet::change_task(&this.win, t(if on { "Album pinned" } else { "Album unpinned" }).into(), async move { c.update_album(&id, json!({"isPinned": on})).await }, library::reload_albums);
        };
        if !a.shared && a.members().is_empty() {
            return go();
        }
        let (title, body, ok) = if on {
            ("Pin this album for everybody?", "This album is shared. Everybody in it then sees it at the top of their albums.", "Pin album")
        } else {
            ("Unpin this album for everybody?", "This album is shared. It then no longer stays at the top for everybody in it.", "Unpin album")
        };
        sheet::confirm(&self.win, t(title), t(body), t(ok), false, go);
    }

    /// The album is no longer there for you: its page goes, the lists follow.
    fn gone(&self) {
        self.built.replace(None);
        if self.win.nav().visible_page().as_ref() == Some(&self.nav) {
            self.win.nav().pop();
        }
        library::reload_albums();
    }

    fn play(self: &Rc<Self>) {
        let (c, q) = (self.client.clone(), TimelineQuery { album_id: Some(self.id.clone()), order: self.album.borrow().order.clone(), ..Default::default() });
        let (w, c2) = (self.win.clone(), self.client.clone());
        run(&self.win, async move { all_in(&c, &q).await }, move |a| viewer_extra::slideshow(&w, c2, a, 0));
    }

    /// Who it is shared with, what they may do, and adding more people.
    fn people(self: &Rc<Self>) {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let a = self.album.borrow().clone();
        let members = a.members();
        if members.is_empty() {
            col.append(&gtk::Label::builder().label(t("Only you can see this album")).wrap(true).css_classes(["dim-label"]).margin_start(20).margin_end(20).margin_bottom(12).build());
        }
        let list = sheet::list();
        col.append(&list);
        let d = sheet::open(&self.win, t("Shared with"), &sheet::scrolling(&col), 0);
        for m in &members {
            let editor = m.role == "editor";
            let r = adw::ActionRow::builder().title(glib::markup_escape_text(&m.user.name)).subtitle(if editor { t("Can add and remove photos") } else { t("Can view") }).build();
            r.add_prefix(&adw::Avatar::new(40, Some(&m.user.name), true));
            let role = gtk::Button::builder().icon_name(if editor { "view-reveal-symbolic" } else { "document-edit-symbolic" }).tooltip_text(if editor { t("Make viewer") } else { t("Make editor") }).css_classes(["flat", "circular"]).valign(gtk::Align::Center).build();
            let out = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text(f("Remove {a0}", &[("a0", &m.user.name)])).css_classes(["flat", "circular"]).valign(gtk::Align::Center).build();
            r.add_suffix(&role);
            r.add_suffix(&out);
            // Done: the list again, as it is on the server now.
            let done = {
                let (this, d) = (self.clone(), d.downgrade());
                Rc::new(move || {
                    if let Some(d) = d.upgrade() {
                        d.close();
                    }
                    library::reload_albums();
                    let (c, id, this) = (this.client.clone(), this.id.clone(), this.clone());
                    run(&this.win.clone(), async move { c.album_full(&id).await }, move |a| {
                        this.show(a);
                        this.people();
                    });
                })
            };
            {
                let (this, uid, done) = (self.clone(), m.user.id.clone(), done.clone());
                role.connect_clicked(move |_| {
                    let (c, id, uid, done) = (this.client.clone(), this.id.clone(), uid.clone(), done.clone());
                    run(&this.win, async move { c.set_album_role(&id, &uid, if editor { "viewer" } else { "editor" }).await }, move |_| done());
                });
            }
            let (this, uid) = (self.clone(), m.user.id.clone());
            out.connect_clicked(move |_| {
                let (c, id, uid, done) = (this.client.clone(), this.id.clone(), uid.clone(), done.clone());
                run(&this.win, async move { c.remove_album_user(&id, &uid).await }, move |_| done());
            });
            list.append(&r);
        }
        let add = sheet::row("contact-new-symbolic", t("Add people"));
        list.append(&add);
        let this = self.clone();
        let asked = Cell::new(false);
        add.connect_activated(move |_| {
            if asked.replace(true) {
                return;
            }
            let has: Vec<String> = this.album.borrow().album_users.iter().map(|u| u.user.id.clone()).chain([this.me(), this.album.borrow().owner_user()]).collect();
            let (c, list, d, p) = (this.client.clone(), list.clone(), d.downgrade(), this.clone());
            run(&this.win, async move { c.users().await }, move |users| {
                let others: Vec<_> = users.into_iter().filter(|u| !has.contains(&u.id)).collect();
                if others.is_empty() {
                    list.append(&adw::ActionRow::builder().title(t("Everyone on this server already has access.")).css_classes(["dim-label"]).build());
                }
                for u in others {
                    let r = adw::ActionRow::builder().title(glib::markup_escape_text(&u.name)).subtitle(glib::markup_escape_text(&u.email)).activatable(true).build();
                    r.add_prefix(&adw::Avatar::new(40, Some(&u.name), true));
                    let (p, d) = (p.clone(), d.clone());
                    r.connect_activated(move |_| {
                        if let Some(d) = d.upgrade() {
                            d.close();
                        }
                        let (c, id, uid) = (p.client.clone(), p.id.clone(), u.id.clone());
                        sheet::task(&p.win, f("Shared with {a0}", &[("a0", &u.name)]), async move { c.add_album_users(&id, &[uid], "editor").await }, library::reload_albums);
                    });
                    list.append(&r);
                }
            });
        });
    }

    /// Comments and likes on a shared album.
    fn activity(self: &Rc<Self>) {
        let list = sheet::list();
        let entry = gtk::Entry::builder().placeholder_text(t("Say something")).hexpand(true).build();
        crate::ui::hint::fits(&entry);
        let send = gtk::Button::builder().icon_name("send-to-symbolic").tooltip_text(t("Send")).css_classes(["circular", "suggested-action"]).build();
        let bar = gtk::Box::builder().spacing(8).margin_start(12).margin_end(12).margin_top(8).margin_bottom(12).build();
        bar.append(&entry);
        bar.append(&send);
        let scroll = gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        let header = adw::HeaderBar::new();
        let like = gtk::Button::builder().icon_name("heart-outline-symbolic").tooltip_text(t("Like")).css_classes(["flat", "circular"]).sensitive(false).build();
        let ro = crate::data::prefs::load().read_only;
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&scroll));
        // Read-only mode: to be read, nothing else.
        if !ro {
            header.pack_start(&like);
            tv.add_bottom_bar(&bar);
            // The phone on its side with the keyboard open: the field needs the header's room.
            crate::ui::room::only_with(self.win.widget(), &header);
        }
        let d = adw::Dialog::builder().title(t("Activity")).content_height(560).child(&tv).build();
        crate::ui::says::says(&d);
        let my_like: Rc<RefCell<Option<String>>> = Default::default();
        let load: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Default::default();
        let fill: Rc<dyn Fn()> = Rc::new({
            let (this, list, like, my_like, load) = (self.clone(), list.clone(), like.clone(), my_like.clone(), Rc::downgrade(&load));
            move || {
                let (c, id, me) = (this.client.clone(), this.id.clone(), this.me());
                let (win, client, list, like, my_like, load) = (this.win.clone(), this.client.clone(), list.clone(), like.clone(), my_like.clone(), load.clone());
                run(&this.win, async move { c.activities(&id, None).await }, move |mut acts: Vec<Activity>| {
                    acts.sort_by(|a, b| a.created_at.cmp(&b.created_at));
                    list.remove_all();
                    if acts.is_empty() {
                        list.append(&adw::ActionRow::builder().title(t("No comments yet.")).css_classes(["dim-label"]).build());
                    }
                    let mine = acts.iter().find(|a| a.kind == "like" && a.asset_id.is_none() && a.user.id == me).map(|a| a.id.clone());
                    like.set_icon_name(if mine.is_some() { "emblem-favorite-symbolic" } else { "heart-outline-symbolic" });
                    if mine.is_some() { like.add_css_class("error") } else { like.remove_css_class("error") }
                    like.set_sensitive(true);
                    my_like.replace(mine);
                    for a in acts {
                        let liked = a.kind == "like";
                        let text = if !liked { a.comment.clone().unwrap_or_default() } else if a.asset_id.is_none() { t("Liked the album").into() } else { t("Liked a photo").into() };
                        let r = adw::ActionRow::builder().title(glib::markup_escape_text(&text)).title_lines(0).subtitle(glib::markup_escape_text(&format!("{}  ·  {}", a.user.name, day(Some(&a.created_at))))).build();
                        r.add_prefix(&adw::Avatar::new(32, Some(&a.user.name), true));
                        if a.user.id == me && !ro {
                            // Your own: hold it to delete it (or the bin, which says so).
                            let ask = {
                                let (win, client, load, id) = (win.clone(), client.clone(), load.clone(), a.id.clone());
                                Rc::new(move || {
                                    let (w, c, load, id) = (win.clone(), client.clone(), load.clone(), id.clone());
                                    sheet::confirm(&win, t("Delete this?"), if liked { t("Your like will be removed.") } else { t("Your comment will be removed.") }, t("Delete"), true, move || {
                                        let (c, id, load) = (c.clone(), id.clone(), load.clone());
                                        run(&w, async move { c.delete_activity(&id).await }, move |_| {
                                            if let Some(f) = load.upgrade().and_then(|l| l.borrow().clone()) {
                                                f();
                                            }
                                        });
                                    });
                                })
                            };
                            let press = gtk::GestureLongPress::new();
                            {
                                let ask = ask.clone();
                                press.connect_pressed(move |_, _, _| ask());
                            }
                            r.add_controller(press);
                            let bin = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text(t("Delete")).css_classes(["flat", "circular"]).valign(gtk::Align::Center).build();
                            bin.connect_clicked(move |_| ask());
                            r.add_suffix(&bin);
                        }
                        list.append(&r);
                    }
                });
            }
        });
        load.replace(Some(fill.clone()));
        d.connect_closed({
            let load = load.clone();
            move |_| {
                load.take();
            }
        });
        fill();
        {
            let (this, fill) = (self.clone(), fill.clone());
            like.connect_clicked(move |b| {
                // Not twice while the first is under way.
                b.set_sensitive(false);
                let (c, id, was, b, fill, w) = (this.client.clone(), this.id.clone(), my_like.borrow().clone(), b.clone(), fill.clone(), this.win.clone());
                rt::spawn_local(async move {
                    let r = rt::run(async move {
                        match was {
                            Some(l) => c.delete_activity(&l).await,
                            None => c.add_activity(&id, None, None).await.map(|_| ()),
                        }
                    })
                    .await;
                    b.set_sensitive(true);
                    match r {
                        Ok(()) => fill(),
                        Err(e) => w.toast(&util::humanize(&e)),
                    }
                });
            });
        }
        let say = {
            let (this, entry) = (self.clone(), entry.clone());
            Rc::new(move || {
                let s = entry.text().trim().to_string();
                if s.is_empty() || !entry.is_sensitive() {
                    return;
                }
                entry.set_sensitive(false);
                let (c, id, entry, fill, w) = (this.client.clone(), this.id.clone(), entry.clone(), fill.clone(), this.win.clone());
                rt::spawn_local(async move {
                    let r = rt::run(async move { c.add_activity(&id, None, Some(&s)).await }).await;
                    entry.set_sensitive(true);
                    match r {
                        Ok(_) => {
                            entry.set_text("");
                            fill();
                        }
                        // What was written stays.
                        Err(e) => w.toast(&util::humanize(&e)),
                    }
                });
            })
        };
        {
            let say = say.clone();
            entry.connect_activate(move |_| say());
        }
        send.connect_clicked(move |_| say());
        d.present(Some(self.win.widget()));
    }
}

/// Every photo of `q`.
async fn all_in(client: &Client, q: &TimelineQuery) -> anyhow::Result<Vec<Asset>> {
    let mut v = vec![];
    for b in client.buckets(q).await? {
        v.extend(client.bucket(q, &b.time_bucket).await?);
    }
    Ok(v)
}

/// Pick photos from the library to add.
fn pick_photos(p: &Rc<Page>) {
    let win = &p.win;
    let name = p.album.borrow().album_name.clone();
    let add_to = f("Add to {a0}", &[("a0", &name)]);
    let header = util::back_bar();
    let title = adw::WindowTitle::new(&add_to, "");
    header.set_title_widget(Some(&title));
    let g = Rc::new(grid::Grid::new(win, p.client.clone(), grid::Source::Timeline(TimelineQuery { visibility: Some("timeline".into()), with_stacked: Some(true), ..Default::default() })));
    g.start_picking();
    let add = gtk::Button::builder().css_classes(["pill", "suggested-action"]).halign(gtk::Align::Center).valign(gtk::Align::End).margin_bottom(16).visible(false).build();
    g.float(&add);
    {
        let add = add.clone();
        g.on_selection(move |n| {
            title.set_title(&if n > 0 { f("{a0} selected", &[("a0", &n)]) } else { add_to.clone() });
            add.set_visible(n > 0);
            add.set_label(&f("Add {a0}", &[("a0", &items(n))]));
        });
    }
    let page = util::toolbar_page(t("Add photos"), &header, &g.widget);
    let p = p.clone();
    add.connect_clicked(move |_| {
        let chosen = g.selection.borrow().clone();
        if chosen.is_empty() {
            return;
        }
        actions::add_to_album(&p.win, &p.client, p.id.clone(), name.clone(), chosen);
        p.win.nav().pop();
    });
    win.push(&page);
}

/// Downloads every photo in the album for viewing without a connection.
fn keep_offline(win: &Window, client: Client, album: String, name: String) {
    win.toast(&f("Saving {a0} for offline viewing", &[("a0", &name)]));
    let w = win.clone();
    run(win, async move {
        let q = TimelineQuery { album_id: Some(album.clone()), ..Default::default() };
        let all = all_in(&client, &q).await?;
        let dir = crate::data::offline::make(&client.owner, &album)?;
        let mut files = vec![];
        for a in all {
            let id = a.id;
            let d = client.asset(&id).await?;
            let path = dir.join(crate::data::files::safe_name(&format!("{id}-{}", d.original_file_name), &id));
            if tokio::fs::metadata(&path).await.is_err() {
                client.download(&format!("/assets/{id}/original"), &path).await?;
            }
            files.push(path.display().to_string());
        }
        let n = files.len();
        crate::data::offline::save(&client.owner, &crate::data::offline::OfflineAlbum { id: album, name, files })?;
        Ok(n)
    }, move |n| w.toast(&f("{n} photos and videos are now available offline", &[("n", &n)])));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_added_how_many() {
        let a: AlbumFull = serde_json::from_value(serde_json::json!({"id": "a", "albumUsers": [{"user": {"id": "o", "name": "Alex"}, "role": "owner"}, {"user": {"id": "me", "name": "Sam"}, "role": "viewer"}],
            "contributorCounts": [{"userId": "me", "assetCount": 2}, {"userId": "o", "assetCount": 5}, {"userId": "x", "assetCount": 1}, {"userId": "y", "assetCount": 3}, {"userId": "o", "assetCount": 0}]})).unwrap();
        assert_eq!(contributions(&a, "me"), [("Alex".to_string(), 5), (t("You").to_string(), 2), (t("people who left").to_string(), 4)]);
        assert!(contributions(&AlbumFull::default(), "me").is_empty());
    }

    #[test]
    fn dates_of_an_album() {
        assert_eq!(range("1 Mar 2024", "9 Mar 2024"), "1 Mar 2024 – 9 Mar 2024");
        assert_eq!(range("1 Mar 2024", "1 Mar 2024"), "1 Mar 2024");
        assert_eq!(range("", ""), "");
        assert_eq!(range("1 Mar 2024", ""), "1 Mar 2024");
    }
}
