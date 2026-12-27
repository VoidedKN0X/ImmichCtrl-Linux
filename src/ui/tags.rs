// SPDX-License-Identifier: GPL-3.0-only
//! Choosing tags (TagPickerSheet): to put on photos or take off them, and to search by.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use adw::prelude::*;

use crate::api::models::{Asset, Tag};
use crate::api::Client;
use crate::i18n::{f, items, plural, t};
use crate::rt;
use crate::ui::{actions, grid, sheet, util, window::Window};

fn name(x: &Tag) -> &str {
    if x.value.is_empty() { &x.name } else { &x.value }
}

/// A row with a tick; `on` hears of each change.
fn tick(x: &Tag, ticked: bool, note: &str, on: impl Fn(bool) + 'static) -> adw::ActionRow {
    let c = gtk::CheckButton::builder().active(ticked).valign(gtk::Align::Center).build();
    let r = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(name(x))).subtitle(note).activatable_widget(&c).build();
    r.add_prefix(&c);
    c.connect_toggled(move |c| on(c.is_active()));
    r
}

fn waiting() -> adw::Spinner {
    adw::Spinner::builder().height_request(32).margin_top(16).margin_bottom(16).build()
}

fn said(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).wrap(true).xalign(0.0).margin_start(20).margin_end(20).margin_top(4).margin_bottom(12).build()
}

async fn sorted(c: Client) -> anyhow::Result<Vec<Tag>> {
    let mut v = c.tags().await?;
    v.sort_by_key(|t| t.value.to_lowercase());
    Ok(v)
}

/// Tags to search by: `then` gets the ids and names of what is ticked when the sheet closes.
pub fn choose(win: &Window, client: &Client, now: Vec<String>, then: impl Fn(Vec<(String, String)>) + 'static) {
    let lb = sheet::list();
    let d = sheet::open(win, t("Tags"), &sheet::scrolling(&lb), 480);
    let spin = waiting();
    lb.append(&spin);
    let c = client.clone();
    rt::spawn_local(async move {
        let r = rt::run(sorted(c)).await;
        lb.remove_all();
        let tags = match r {
            Ok(v) if v.is_empty() => return lb.append(&said(t("No tags yet"))),
            Ok(v) => Rc::new(v),
            Err(e) => return lb.append(&said(&util::humanize(&e))),
        };
        let ticked = Rc::new(RefCell::new(now.into_iter().collect::<BTreeSet<_>>()));
        for x in tags.iter() {
            let (set, id) = (ticked.clone(), x.id.clone());
            lb.append(&tick(x, ticked.borrow().contains(&x.id), "", move |on| _ = if on { set.borrow_mut().insert(id.clone()) } else { set.borrow_mut().remove(&id) }));
        }
        d.connect_closed(move |_| then(tags.iter().filter(|x| ticked.borrow().contains(&x.id)).map(|x| (x.id.clone(), name(x).to_string())).collect()));
    });
}

struct Sheet {
    win: Window,
    client: Client,
    assets: Vec<Asset>,
    dialog: gtk::glib::WeakRef<adw::Dialog>,
    list: gtk::ListBox,
    note: gtk::Label,
    go: gtk::Button,
    removing: Cell<bool>,
    ticked: RefCell<BTreeSet<String>>,
    /// The tags, once they are there; and on how many of the photos each one is (None: this server can't say).
    tags: RefCell<Option<Result<Vec<Tag>, String>>>,
    on: RefCell<Option<Result<Option<BTreeMap<String, usize>>, String>>>,
    done: Box<dyn Fn()>,
}

/// Puts tags on these photos, or takes them off.
pub fn edit(win: &Window, client: &Client, assets: &[Asset], done: impl Fn() + 'static) {
    let assets: Vec<Asset> = assets.iter().filter(|a| a.is_remote()).cloned().collect();
    if assets.is_empty() {
        return win.toast(t("Photos only on this phone need uploading first"));
    }
    let ids: Vec<String> = assets.iter().map(|a| a.id.clone()).collect();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let add = gtk::ToggleButton::builder().label(t("Add tags")).active(true).hexpand(true).build();
    let take = gtk::ToggleButton::builder().label(t("Remove tags")).group(&add).hexpand(true).build();
    crate::ui::fit::button(add.upcast_ref());
    crate::ui::fit::button(take.upcast_ref());
    let which = gtk::Box::builder().css_classes(["linked"]).margin_start(12).margin_end(12).margin_bottom(12).build();
    which.append(&add);
    which.append(&take);
    let new = sheet::row("list-add-symbolic", t("New tag"));
    let top = sheet::list();
    top.append(&new);
    let note = said("");
    let list = sheet::list();
    let scroll = sheet::scrolling(&list);
    scroll.set_vexpand(true);
    let go = gtk::Button::builder().css_classes(["pill", "suggested-action"]).margin_start(12).margin_end(12).margin_top(8).margin_bottom(16).build();
    for w in [which.upcast_ref::<gtk::Widget>(), top.upcast_ref(), note.upcast_ref(), scroll.upcast_ref(), go.upcast_ref()] {
        col.append(w);
    }
    let d = sheet::open(win, &f("Tag {a0}", &[("a0", &items(ids.len()))]), &col, 560);
    let s = Rc::new(Sheet {
        win: win.clone(),
        client: client.clone(),
        assets,
        dialog: d.downgrade(),
        list,
        note,
        go: go.clone(),
        removing: Cell::new(false),
        ticked: Default::default(),
        tags: Default::default(),
        on: Default::default(),
        done: Box::new(done),
    });
    s.show();
    {
        let s = s.clone();
        take.connect_toggled(move |b| {
            s.removing.set(b.is_active());
            s.ticked.take();
            top.set_visible(!b.is_active());
            s.show();
        });
    }
    {
        let s = s.clone();
        new.connect_activated(move |_| {
            let s2 = s.clone();
            sheet::ask_text(&s.win, t("New tag"), t("Tag (use / for nested tags)"), "", t("Create"), false, move |name| s2.apply(Some(name)));
        });
    }
    {
        let s = s.clone();
        go.connect_clicked(move |_| s.apply(None));
    }
    let (c, c2) = (client.clone(), client.clone());
    let s2 = s.clone();
    rt::spawn_local(async move {
        let r = rt::run(sorted(c)).await;
        s2.tags.replace(Some(r.map_err(|e| util::humanize(&e))));
        s2.show();
    });
    rt::spawn_local(async move {
        let r = rt::run(async move { c2.tags_on(&ids).await }).await;
        s.on.replace(Some(r.map_err(|e| util::humanize(&e))));
        s.show();
    });
}

impl Sheet {
    fn show(self: &Rc<Self>) {
        self.list.remove_all();
        self.note.set_visible(false);
        let removing = self.removing.get();
        self.go.set_label(t(if removing { "Remove tags" } else { "Add tags" }));
        crate::ui::fit::button(&self.go);
        self.go.set_sensitive(!self.ticked.borrow().is_empty());
        let say = |text: &str| {
            self.note.set_label(text);
            self.note.set_visible(true);
        };
        let (tags, on) = (self.tags.borrow(), self.on.borrow());
        let known = match (&*tags, &*on) {
            (Some(Err(e)), _) => return say(e),
            (_, Some(Err(e))) if removing => return say(e),
            (None, _) => return self.list.append(&waiting()),
            (_, None) if removing => return self.list.append(&waiting()),
            (_, Some(Ok(k))) => k.as_ref(),
            _ => None,
        };
        let Some(Ok(tags)) = &*tags else { return };
        let mut any = false;
        for x in tags {
            let n = known.and_then(|k| k.get(&x.id)).copied();
            if removing && known.is_some() && n.is_none() {
                continue;
            }
            any = true;
            let all = self.assets.len();
            let note = match n {
                Some(_) if all == 1 => t("On this photo").to_string(),
                Some(n) => f("On {a0} of {a1}", &[("a0", &n), ("a1", &all)]),
                None => String::new(),
            };
            let (s, id) = (self.clone(), x.id.clone());
            self.list.append(&tick(x, self.ticked.borrow().contains(&x.id), &note, move |on| {
                if on {
                    s.ticked.borrow_mut().insert(id.clone());
                } else {
                    s.ticked.borrow_mut().remove(&id);
                }
                s.go.set_sensitive(!s.ticked.borrow().is_empty());
            }));
        }
        self.list.set_visible(any);
        if removing && known.is_none() {
            say(t("Your server can't say which tags these photos have. Tags they don't have are left alone."));
        } else if removing && !any {
            say(t("No tags on this selection"));
        }
    }

    fn apply(&self, new: Option<String>) {
        if let Some(d) = self.dialog.upgrade() {
            d.close();
        }
        let ids = actions::own(&self.win, &self.assets);
        (self.done)();
        if ids.is_empty() {
            return;
        }
        let (c, mut tags, removing) = (self.client.clone(), self.ticked.borrow().iter().cloned().collect::<Vec<_>>(), self.removing.get());
        let w = self.win.clone();
        sheet::change(
            &self.win,
            async move {
                if !removing {
                    if let Some(n) = new {
                        tags.push(c.create_tag(&n).await?.id);
                    }
                    c.tag_assets(&tags, &ids).await?;
                    return Ok(plural("{a0} tag added", "{a0} tags added", tags.len()));
                }
                let mut refused = false;
                for x in &tags {
                    refused |= c.untag_assets(x, &ids).await?.iter().any(|r| !r.success && r.error.as_deref() != Some("not_found"));
                }
                Ok(if refused { t("Not every tag could be removed").to_string() } else { plural("{a0} tag removed", "{a0} tags removed", tags.len()) })
            },
            move |text| w.toast(&text),
            grid::refresh_all,
        );
    }
}
