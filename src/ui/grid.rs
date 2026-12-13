// SPDX-License-Identifier: GPL-3.0-only
//! The photo grid used everywhere (AssetGrid.kt): the timeline by month, albums,
//! favourites, search results. Months load as they scroll into view; pinch for 2 to 7
//! photos per row; long-press to select.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::api::calls::TimelineQuery;
use crate::api::models::Asset;
use crate::api::Client;
use crate::data::{prefs, thumbs};
use crate::rt;
use crate::ui::{util, viewer, window::Window};

pub enum Source {
    /// The server's timeline with filters (Photos, albums, favourites, archive, trash, a person).
    Timeline(TimelineQuery),
    /// A fixed list (search results, a memory).
    List(Vec<Asset>),
}

#[derive(Clone)]
enum Row {
    Header(String),
    Cells { bucket: usize, start: usize, len: usize },
}

struct Bucket {
    key: String,
    label: String,
    count: usize,
    assets: Option<Vec<Asset>>,
    loading: bool,
}

pub struct Grid {
    pub widget: gtk::Widget,
    pub selection: Rc<RefCell<BTreeSet<String>>>,
    inner: Rc<Inner>,
}

struct Inner {
    win: Window,
    client: Client,
    query: Option<TimelineQuery>,
    buckets: RefCell<Vec<Bucket>>,
    rows: gio::ListStore,
    columns: Cell<u32>,
    selecting: Cell<bool>,
    selection: Rc<RefCell<BTreeSet<String>>>,
    on_selection: RefCell<Option<Box<dyn Fn(usize)>>>,
    on_selection_extra: RefCell<Vec<Box<dyn Fn(usize)>>>,
    trash_view: bool,
}

fn month_label(key: &str) -> String {
    // "2024-05-01T00:00:00.000Z" → "May 2024"
    let date = key.get(..10).unwrap_or(key);
    glib::DateTime::from_iso8601(&format!("{date}T12:00:00Z"), None)
        .ok()
        .and_then(|d| d.format("%B %Y").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| key.to_string())
}

impl Grid {
    pub fn new(win: &Window, client: Client, source: Source) -> Self {
        let trash_view = matches!(&source, Source::Timeline(q) if q.is_trashed == Some(true));
        let selection: Rc<RefCell<BTreeSet<String>>> = Default::default();
        let inner = Rc::new(Inner {
            win: win.clone(),
            client,
            query: match &source {
                Source::Timeline(q) => Some(q.clone()),
                Source::List(_) => None,
            },
            buckets: RefCell::new(vec![]),
            rows: gio::ListStore::new::<glib::BoxedAnyObject>(),
            columns: Cell::new(prefs::load().columns.clamp(2, 7)),
            selecting: Cell::new(false),
            selection: selection.clone(),
            on_selection: RefCell::new(None),
            on_selection_extra: RefCell::new(vec![]),
            trash_view,
        });

        let factory = gtk::SignalListItemFactory::new();
        {
            let inner = inner.clone();
            factory.connect_bind(move |_, li| {
                let li = li.downcast_ref::<gtk::ListItem>().unwrap();
                let Some(obj) = li.item().and_downcast::<glib::BoxedAnyObject>() else { return };
                let row = obj.borrow::<Row>().clone();
                li.set_child(Some(&inner.build_row(&row)));
            });
        }
        let list = gtk::ListView::builder()
            .model(&gtk::NoSelection::new(Some(inner.rows.clone())))
            .factory(&factory)
            .css_classes(["asset-grid"])
            .build();
        list.set_margin_bottom(90);
        let scrolled = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();

        // Pinch to change how many photos fit in a row (2 to 7).
        let zoom = gtk::GestureZoom::new();
        {
            let inner = inner.clone();
            let start = Rc::new(Cell::new(4u32));
            let s2 = start.clone();
            let i2 = inner.clone();
            zoom.connect_begin(move |_, _| s2.set(i2.columns.get()));
            zoom.connect_scale_changed(move |_, scale| {
                let cols = ((start.get() as f64) / scale).round().clamp(2.0, 7.0) as u32;
                if cols != inner.columns.get() {
                    inner.columns.set(cols);
                    let mut p = prefs::load();
                    p.columns = cols;
                    prefs::save(&p);
                    inner.rebuild_rows();
                }
            });
        }
        scrolled.add_controller(zoom);

        let stack = gtk::Stack::new();
        stack.add_named(&util::loading_page("Loading photos…"), Some("loading"));
        stack.add_named(&scrolled, Some("grid"));
        let empty = adw::StatusPage::builder().icon_name("image-x-generic-symbolic").title("Nothing here").build();
        stack.add_named(&empty, Some("empty"));

        match source {
            Source::List(items) => {
                let n = items.len();
                inner.buckets.replace(vec![Bucket { key: String::new(), label: String::new(), count: n, assets: Some(items), loading: false }]);
                inner.rebuild_rows();
                stack.set_visible_child_name(if n > 0 { "grid" } else { "empty" });
            }
            Source::Timeline(q) => {
                let (inner2, stack2) = (inner.clone(), stack.clone());
                rt::spawn_local(async move {
                    let client = inner2.client.clone();
                    match rt::run(async move { client.buckets(&q).await }).await {
                        Ok(bs) => {
                            let total: usize = bs.iter().map(|b| b.count).sum();
                            inner2.buckets.replace(
                                bs.into_iter()
                                    .map(|b| Bucket { label: month_label(&b.time_bucket), key: b.time_bucket, count: b.count, assets: None, loading: false })
                                    .collect(),
                            );
                            inner2.rebuild_rows();
                            stack2.set_visible_child_name(if total > 0 { "grid" } else { "empty" });
                        }
                        Err(e) => {
                            inner2.win.toast(&util::humanize(&e));
                            stack2.set_visible_child_name("empty");
                        }
                    }
                });
            }
        }
        Grid { widget: stack.upcast(), selection, inner }
    }

    /// Called with the number selected whenever the selection changes (0 = selection mode ended).
    pub fn on_selection(&self, f: impl Fn(usize) + 'static) {
        self.inner.on_selection.replace(Some(Box::new(f)));
    }

    /// Another listener for the selection count (album "Remove", the photo picker).
    pub fn on_selection_extra(&self, f: impl Fn(usize) + 'static) {
        self.inner.on_selection_extra.borrow_mut().push(Box::new(f));
    }

    /// Starts in selection mode (the photo picker).
    pub fn start_selecting(&self) {
        self.inner.selecting.set(true);
    }

    pub fn clear_selection(&self) {
        self.inner.selection.borrow_mut().clear();
        self.inner.selecting.set(false);
        self.inner.notify_selection();
        self.inner.rebuild_rows();
    }

    /// Reloads everything (after a change made elsewhere).
    pub fn reload(&self) {
        let Some(q) = self.inner.query.clone() else { return };
        let inner = self.inner.clone();
        rt::spawn_local(async move {
            let client = inner.client.clone();
            if let Ok(bs) = rt::run(async move { client.buckets(&q).await }).await {
                inner.buckets.replace(
                    bs.into_iter()
                        .map(|b| Bucket { label: month_label(&b.time_bucket), key: b.time_bucket, count: b.count, assets: None, loading: false })
                        .collect(),
                );
                inner.rebuild_rows();
            }
        });
    }

    pub fn is_trash(&self) -> bool {
        self.inner.trash_view
    }
}

impl Inner {
    fn rebuild_rows(self: &Rc<Self>) {
        let cols = self.columns.get() as usize;
        let mut rows = vec![];
        for (bi, b) in self.buckets.borrow().iter().enumerate() {
            if !b.label.is_empty() {
                rows.push(glib::BoxedAnyObject::new(Row::Header(b.label.clone())));
            }
            let mut start = 0;
            while start < b.count {
                let len = cols.min(b.count - start);
                rows.push(glib::BoxedAnyObject::new(Row::Cells { bucket: bi, start, len }));
                start += len;
            }
        }
        self.rows.splice(0, self.rows.n_items(), &rows);
    }

    fn load_bucket(self: &Rc<Self>, bi: usize) {
        let (key, q) = {
            let mut bs = self.buckets.borrow_mut();
            let Some(b) = bs.get_mut(bi) else { return };
            if b.assets.is_some() || b.loading {
                return;
            }
            b.loading = true;
            (b.key.clone(), self.query.clone().unwrap_or_default())
        };
        let this = self.clone();
        rt::spawn_local(async move {
            let client = this.client.clone();
            let res = rt::run(async move { client.bucket(&q, &key).await }).await;
            if let Err(e) = &res {
                tracing::warn!("loading {} failed: {e:#}", this.buckets.borrow().get(bi).map(|b| b.key.clone()).unwrap_or_default());
            }
            if let Some(b) = this.buckets.borrow_mut().get_mut(bi) {
                b.loading = false;
                if let Ok(a) = res {
                    b.count = b.count.min(a.len()).max(a.len());
                    b.assets = Some(a);
                }
            }
            this.refresh_bucket_rows(bi);
        });
    }

    fn refresh_bucket_rows(&self, bi: usize) {
        for i in 0..self.rows.n_items() {
            let Some(obj) = self.rows.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
            let row = obj.borrow::<Row>().clone();
            if matches!(&row, Row::Cells { bucket, .. } if *bucket == bi) {
                // A new object, so the list really rebuilds the row with the loaded photos.
                self.rows.splice(i, 1, &[glib::BoxedAnyObject::new(row)]);
            }
        }
    }

    /// Everything loaded so far, in order, for the viewer to swipe through.
    fn loaded_assets(&self) -> Vec<Asset> {
        self.buckets.borrow().iter().filter_map(|b| b.assets.clone()).flatten().collect()
    }

    fn notify_selection(&self) {
        let n = if self.selecting.get() { self.selection.borrow().len().max(1) } else { 0 };
        if let Some(f) = self.on_selection.borrow().as_ref() {
            f(n);
        }
        for f in self.on_selection_extra.borrow().iter() {
            f(self.selection.borrow().len());
        }
    }

    fn build_row(self: &Rc<Self>, row: &Row) -> gtk::Widget {
        match row {
            Row::Header(label) => gtk::Label::builder().label(label).xalign(0.0).css_classes(["grid-header"]).build().upcast(),
            Row::Cells { bucket, start, len } => {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                line.set_homogeneous(true);
                line.set_margin_bottom(2);
                // Square cells: the row is as tall as one cell is wide.
                let cols = self.columns.get() as i32;
                let width = self.win.widget().width().max(self.win.widget().default_width()).max(320);
                line.set_size_request(-1, ((width - 2 * (cols - 1)) / cols).max(40));
                let assets = self.buckets.borrow().get(*bucket).and_then(|b| b.assets.clone());
                if assets.is_none() {
                    self.load_bucket(*bucket);
                }
                for i in 0..self.columns.get() as usize {
                    let cell = gtk::AspectFrame::new(0.5, 0.5, 1.0, false);
                    if i < *len {
                        let asset = assets.as_ref().and_then(|a| a.get(start + i).cloned());
                        cell.set_child(Some(&self.cell(asset)));
                    }
                    line.append(&cell);
                }
                line.upcast()
            }
        }
    }

    fn cell(self: &Rc<Self>, asset: Option<Asset>) -> gtk::Widget {
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("asset-cell");
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).build();
        overlay.set_child(Some(&pic));
        let Some(asset) = asset else { return overlay.upcast() };
        {
            let pic = pic.downgrade();
            thumbs::load(&self.client, &asset.id, thumbs::Size::Thumb, move |t| {
                if let (Some(pic), Some(t)) = (pic.upgrade(), t) {
                    pic.set_paintable(Some(&t));
                }
            });
        }
        if !asset.is_image {
            let d = asset.duration.as_deref().map(util::short_duration).unwrap_or_default();
            let badge = gtk::Label::builder().label(format!("▶ {d}")).halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["cell-badge"]).build();
            overlay.add_overlay(&badge);
        }
        if asset.is_favorite {
            let heart = gtk::Image::builder().icon_name("emblem-favorite-symbolic").halign(gtk::Align::Start).valign(gtk::Align::End).css_classes(["cell-heart"]).build();
            overlay.add_overlay(&heart);
        }
        let check = gtk::Image::builder().icon_name("object-select-symbolic").halign(gtk::Align::End).valign(gtk::Align::End).css_classes(["cell-check"]).build();
        let selected = self.selection.borrow().contains(&asset.id);
        check.set_visible(selected);
        if selected {
            overlay.add_css_class("selected");
        }
        overlay.add_overlay(&check);

        let click = gtk::GestureClick::new();
        {
            let (this, asset, overlay, check) = (self.clone(), asset.clone(), overlay.clone(), check.clone());
            click.connect_released(move |_, _, _, _| {
                if this.selecting.get() {
                    this.toggle(&asset.id, &overlay, &check);
                } else {
                    let all = this.loaded_assets();
                    let index = all.iter().position(|a| a.id == asset.id).unwrap_or(0);
                    viewer::open(&this.win, this.client.clone(), all, index, this.trash_view);
                }
            });
        }
        overlay.add_controller(click);
        let press = gtk::GestureLongPress::new();
        {
            let (this, asset, overlay, check) = (self.clone(), asset.clone(), overlay.clone(), check.clone());
            press.connect_pressed(move |_, _, _| {
                this.selecting.set(true);
                this.toggle(&asset.id, &overlay, &check);
            });
        }
        overlay.add_controller(press);
        overlay.upcast()
    }

    fn toggle(&self, id: &str, overlay: &gtk::Overlay, check: &gtk::Image) {
        let on = {
            let mut sel = self.selection.borrow_mut();
            if !sel.remove(id) {
                sel.insert(id.to_string());
                true
            } else {
                false
            }
        };
        check.set_visible(on);
        if on { overlay.add_css_class("selected") } else { overlay.remove_css_class("selected") }
        if self.selection.borrow().is_empty() {
            self.selecting.set(false);
        }
        self.notify_selection();
    }
}

/// The selection bar shown over a grid: count, and actions on the selected photos.
pub fn selection_actions(win: &Window, client: &Client, grid: &Rc<Grid>, header: &adw::HeaderBar, default_title: &gtk::Widget) {
    let count = gtk::Label::builder().css_classes(["heading"]).build();
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let trash = grid.is_trash();
    let buttons: Vec<(&str, &str, &str)> = if trash {
        vec![("edit-undo-symbolic", "Restore", "restore"), ("user-trash-full-symbolic", "Delete permanently", "purge")]
    } else {
        vec![
            ("emblem-favorite-symbolic", "Favourite", "favorite"),
            ("folder-symbolic", "Add to album", "album"),
            ("package-x-generic-symbolic", "Archive", "archive"),
            ("user-trash-symbolic", "Move to trash", "delete"),
        ]
    };
    for (icon, tip, what) in buttons {
        let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat"]).build();
        let (win, client, grid) = (win.clone(), client.clone(), grid.clone());
        b.connect_clicked(move |_| {
            let ids: Vec<String> = grid.selection.borrow().iter().cloned().collect();
            if ids.is_empty() {
                return;
            }
            if what == "album" {
                crate::ui::library::pick_album(&win, client.clone(), ids, {
                    let grid = grid.clone();
                    move || grid.clear_selection()
                });
                return;
            }
            let (win, client, grid) = (win.clone(), client.clone(), grid.clone());
            rt::spawn_local(async move {
                let c = client.clone();
                let ids2 = ids.clone();
                let res = rt::run(async move {
                    match what {
                        "favorite" => c.update_assets(&ids2, serde_json::json!({"isFavorite": true})).await,
                        "archive" => c.update_assets(&ids2, serde_json::json!({"visibility": "archive"})).await,
                        "delete" => c.delete_assets(&ids2, false).await,
                        "restore" => c.restore_assets(&ids2).await,
                        "purge" => c.delete_assets(&ids2, true).await,
                        _ => Ok(()),
                    }
                })
                .await;
                match res {
                    Ok(()) => {
                        win.toast(&match what {
                            "favorite" => format!("{} added to favourites", ids.len()),
                            "archive" => format!("{} archived", ids.len()),
                            "delete" => format!("{} moved to the trash", ids.len()),
                            "restore" => format!("{} restored", ids.len()),
                            _ => format!("{} deleted", ids.len()),
                        });
                        grid.clear_selection();
                        grid.reload();
                    }
                    Err(e) => win.toast(&util::humanize(&e)),
                }
            });
        });
        actions.append(&b);
    }
    actions.set_visible(false);
    let cancel = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Cancel").visible(false).build();
    {
        let grid = grid.clone();
        cancel.connect_clicked(move |_| grid.clear_selection());
    }
    header.pack_start(&cancel);
    header.pack_end(&actions);
    let (header, default_title) = (header.clone(), default_title.clone());
    grid.on_selection(move |n| {
        let on = n > 0;
        actions.set_visible(on);
        cancel.set_visible(on);
        if on {
            count.set_label(&format!("{n} selected"));
            header.set_title_widget(Some(&count));
        } else {
            header.set_title_widget(Some(&default_title));
        }
    });
}
