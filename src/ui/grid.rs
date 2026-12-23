// SPDX-License-Identifier: GPL-3.0-only
//! The photo grid used everywhere (AssetGrid.kt): the timeline by day or month, albums,
//! favourites, search results. Months load as they scroll into view (cached on disk,
//! so the timeline opens instantly), this phone's photos that aren't backed up are
//! merged in, changes from other devices appear by themselves, a month bubble shows
//! while scrolling, pinch for 2 to 7 photos per row, long-press to select.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::api::calls::TimelineQuery;
use crate::api::models::{Asset, TimeBucket};
use crate::api::Client;
use crate::data::{prefs, thumbs};
use crate::rt;
use crate::ui::{util, viewer, window::Window};

pub enum Source {
    /// The server's timeline with filters (albums, favourites, archive, trash, a person).
    Timeline(TimelineQuery),
    /// The main Photos timeline: cached, with this phone's photos merged in.
    Photos(TimelineQuery),
    /// A fixed list (search results, a memory).
    List(Vec<Asset>),
}

#[derive(Clone)]
enum Row {
    Header { label: String, day: bool, bucket: usize },
    Cells { bucket: usize, start: usize, len: usize },
}

impl Row {
    fn bucket(&self) -> usize {
        match self {
            Row::Header { bucket, .. } | Row::Cells { bucket, .. } => *bucket,
        }
    }
}

struct Bucket {
    key: String,
    label: String,
    /// Assets on the server in this month.
    server_count: usize,
    /// This phone's photos from this month that aren't backed up.
    local: Vec<Asset>,
    assets: Option<Vec<Asset>>,
    loading: bool,
}

impl Bucket {
    fn count(&self) -> usize {
        self.assets.as_ref().map(|a| a.len()).unwrap_or(self.server_count + self.local.len())
    }
}

pub struct Grid {
    pub widget: gtk::Widget,
    /// The grid's scroll position (the Photos tab folds its title away once you scroll).
    pub vadj: gtk::Adjustment,
    pub selection: Rc<RefCell<BTreeSet<String>>>,
    inner: Rc<Inner>,
}

struct Inner {
    win: Window,
    client: Client,
    query: Option<TimelineQuery>,
    photos: bool,
    buckets: RefCell<Vec<Bucket>>,
    rows: gio::ListStore,
    columns: Cell<u32>,
    selecting: Cell<bool>,
    selection: Rc<RefCell<BTreeSet<String>>>,
    on_selection: RefCell<Option<Box<dyn Fn(usize)>>>,
    on_selection_extra: RefCell<Vec<Box<dyn Fn(usize)>>>,
    trash_view: bool,
    /// The rows GTK has built (about 200, far more than fit the screen) and their pictures.
    built: RefCell<Vec<BuiltRow>>,
    viewport: glib::WeakRef<gtk::ScrolledWindow>,
    /// A [Inner::show_near] is on its way.
    near_soon: Cell<bool>,
    /// The months were thrown away ([Grid::reload]): the rows are built again even when the counts are the same.
    changed: Cell<bool>,
}

/// A row of photos GTK has built. Its pictures are fetched and held only near the visible part.
struct BuiltRow {
    line: glib::WeakRef<gtk::Box>,
    pics: Vec<(glib::WeakRef<gtk::Picture>, Asset)>,
    on: Rc<Cell<bool>>,
    /// A picture couldn't be fetched: tried again with the check once a minute.
    failed: Rc<Cell<bool>>,
}

/// What a row does with its pictures when it lies from `top` to `bottom` in a viewport `page` high:
/// Some(true) fetch and show, Some(false) let go, None leave as it is.
fn near(top: f32, bottom: f32, page: f32) -> Option<bool> {
    if bottom > -page && top < 2.0 * page {
        Some(true)
    } else if bottom < -2.0 * page || top > 3.0 * page {
        Some(false)
    } else {
        None
    }
}

fn month_label(key: &str) -> String {
    let date = key.get(..10).unwrap_or(key);
    glib::DateTime::from_iso8601(&format!("{date}T12:00:00Z"), None)
        .ok()
        .map(|d| crate::i18n::format_date(&d, "%B %Y"))
        .map(|s| s.to_string())
        .unwrap_or_else(|| key.to_string())
}

/// The local calendar day of an asset ("2026-05-14"), and its heading ("Thu 14 May").
fn day_of(created: &str) -> (String, String) {
    let d = glib::DateTime::from_iso8601(created, Some(&glib::TimeZone::utc())).ok().and_then(|d| d.to_local().ok());
    match d {
        Some(d) => (
            d.format("%Y-%m-%d").map(|s| s.to_string()).unwrap_or_default(),
            {
                let today = glib::DateTime::now_local().ok().map(|n| n.format("%Y-%m-%d").map(|s| s.to_string()).unwrap_or_default());
                let key = d.format("%Y-%m-%d").map(|s| s.to_string()).unwrap_or_default();
                if today.as_deref() == Some(key.as_str()) {
                    crate::i18n::t("Today").to_string()
                } else {
                    crate::i18n::format_date(&d, "%a %e %B").replace("  ", " ")
                }
            },
        ),
        None => (String::new(), String::new()),
    }
}

fn month_key(created: &str) -> String {
    format!("{}-01", created.get(..7).unwrap_or("1970-01"))
}

fn cache_dir() -> std::path::PathBuf {
    glib::user_cache_dir().join("immichctrl").join("timeline")
}

fn query_key(q: &TimelineQuery) -> String {
    use sha1::Digest;
    hex::encode(&sha1::Sha1::digest(format!("{q:?}").as_bytes())[..8])
}

/// This phone's photos and videos that aren't backed up, newest first.
fn local_assets() -> Vec<Asset> {
    let p = prefs::load();
    let backed = crate::backup::backed_up_paths();
    let mut out = vec![];
    for folder in &p.backup_folders {
        for f in crate::backup::media_in(std::path::Path::new(folder)) {
            let key = f.display().to_string();
            if backed.contains(&key) {
                continue;
            }
            let created = std::fs::metadata(&f)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| glib::DateTime::from_unix_utc(d.as_secs() as i64).ok())
                .and_then(|d| d.format_iso8601().ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            out.push(Asset { id: format!("local:{key}"), is_image: !["mp4", "mov", "mkv", "webm", "3gp", "avi", "m4v"].contains(&ext.as_str()), created, local: Some(key), ..Default::default() });
        }
    }
    out.sort_by(|a, b| b.created.cmp(&a.created));
    out
}

impl Grid {
    pub fn new(win: &Window, client: Client, source: Source) -> Self {
        let trash_view = matches!(&source, Source::Timeline(q) if q.is_trashed == Some(true));
        let selection: Rc<RefCell<BTreeSet<String>>> = Default::default();
        let inner = Rc::new(Inner {
            win: win.clone(),
            client,
            query: match &source {
                Source::Timeline(q) | Source::Photos(q) => Some(q.clone()),
                Source::List(_) => None,
            },
            photos: matches!(source, Source::Photos(_)),
            buckets: RefCell::new(vec![]),
            rows: gio::ListStore::new::<glib::BoxedAnyObject>(),
            columns: Cell::new(prefs::load().columns.clamp(2, 7)),
            selecting: Cell::new(false),
            selection: selection.clone(),
            on_selection: RefCell::new(None),
            on_selection_extra: RefCell::new(vec![]),
            trash_view,
            built: RefCell::new(vec![]),
            viewport: glib::WeakRef::new(),
            near_soon: Cell::new(false),
            changed: Cell::new(false),
        });

        let factory = gtk::SignalListItemFactory::new();
        {
            let inner = inner.clone();
            factory.connect_bind(move |_, li| {
                let li = li.downcast_ref::<gtk::ListItem>().unwrap();
                let Some(obj) = li.item().and_downcast::<glib::BoxedAnyObject>() else { return };
                let row = obj.borrow::<Row>().clone();
                #[cfg(feature = "testhooks")]
                let t0 = glib::monotonic_time();
                li.set_child(Some(&inner.build_row(&row)));
                #[cfg(feature = "testhooks")]
                crate::ui::frametest::note(|| format!("row {:.1} ms", (glib::monotonic_time() - t0) as f64 / 1000.0));
            });
        }
        // The photos run behind the tab bar: the room under the last ones is the list's padding
        // (style.css), which rows scroll through. A margin would cut them off at the bar.
        let list = gtk::ListView::builder().model(&gtk::NoSelection::new(Some(inner.rows.clone()))).factory(&factory).css_classes(["asset-grid"]).build();
        let scrolled = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();

        inner.viewport.set(Some(&scrolled));
        {
            let weak = Rc::downgrade(&inner);
            let soon = move |_: &gtk::Adjustment| {
                if let Some(i) = weak.upgrade() {
                    i.near_later();
                }
            };
            scrolled.vadjustment().connect_value_changed(soon.clone());
            scrolled.vadjustment().connect_changed(soon);
        }

        // The month bubble while scrolling (fast scroll).
        let bubble = gtk::Label::builder().css_classes(["scroll-bubble"]).halign(gtk::Align::End).valign(gtk::Align::Start).visible(false).build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scrolled));
        overlay.add_overlay(&bubble);
        {
            let (inner, bubble) = (inner.clone(), bubble.clone());
            let hide_at = Rc::new(Cell::new(0i64));
            let last = Rc::new(Cell::new(0.0f64));
            scrolled.vadjustment().connect_value_changed(move |adj| {
                // Rows loading move the value a little; only a real scroll shows the bubble.
                if (adj.value() - last.replace(adj.value())).abs() < 4.0 {
                    return;
                }
                let n = inner.rows.n_items();
                if n == 0 || adj.upper() <= adj.page_size() {
                    return;
                }
                let frac = adj.value() / (adj.upper() - adj.page_size()).max(1.0);
                let idx = ((frac * n as f64) as u32).min(n - 1);
                let bi = inner.rows.item(idx).and_downcast::<glib::BoxedAnyObject>().map(|o| o.borrow::<Row>().bucket()).unwrap_or(0);
                if let Some(b) = inner.buckets.borrow().get(bi) {
                    if !b.label.is_empty() {
                        bubble.set_label(&b.label);
                        bubble.set_margin_top(((adj.page_size() - 40.0) * frac).max(0.0) as i32);
                        bubble.set_visible(true);
                    }
                }
                let t = glib::monotonic_time();
                hide_at.set(t);
                let (bubble, hide_at) = (bubble.clone(), hide_at.clone());
                glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
                    if hide_at.get() == t {
                        bubble.set_visible(false);
                    }
                });
            });
        }

        // Pinch to change how many photos fit in a row (2 to 7).
        let zoom = gtk::GestureZoom::new();
        {
            let inner = inner.clone();
            let start = Rc::new(Cell::new(4u32));
            let (s2, i2) = (start.clone(), inner.clone());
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
        stack.add_named(&util::loading_page(crate::i18n::t("Loading photos…")), Some("loading"));
        stack.add_named(&overlay, Some("grid"));
        stack.add_named(&adw::StatusPage::builder().icon_name("image-x-generic-symbolic").title(crate::i18n::t("Nothing here")).build(), Some("empty"));

        match source {
            Source::List(items) => {
                let mut by_month: Vec<Bucket> = vec![];
                for a in items {
                    let key = month_key(&a.created);
                    match by_month.last_mut() {
                        Some(b) if b.key == key => b.assets.as_mut().unwrap().push(a),
                        _ => by_month.push(Bucket { label: month_label(&key), key, server_count: 0, local: vec![], assets: Some(vec![a]), loading: false }),
                    }
                }
                let any = !by_month.is_empty();
                inner.buckets.replace(by_month);
                inner.rebuild_rows();
                stack.set_visible_child_name(if any { "grid" } else { "empty" });
            }
            Source::Timeline(_) | Source::Photos(_) => {
                // What was there last time, straight away.
                if inner.photos {
                    if let Some(cached) = inner.read_cache() {
                        inner.apply_buckets(cached, vec![]);
                        stack.set_visible_child_name("grid");
                    }
                }
                inner.refresh(&stack);
                // Changes from other devices appear by themselves.
                let (weak, st) = (Rc::downgrade(&inner), stack.downgrade());
                // Only while the grid is on screen: no timer with the window closed.
                crate::ui::util::every_while_mapped(&stack, 60, move || {
                    let (Some(inner), Some(stack)) = (weak.upgrade(), st.upgrade()) else { return };
                    if inner.win.widget().is_active() {
                        inner.refresh(&stack);
                    }
                });
            }
        }
        Grid { widget: stack.upcast(), vadj: scrolled.vadjustment(), selection, inner }
    }

    pub fn on_selection(&self, f: impl Fn(usize) + 'static) {
        self.inner.on_selection.replace(Some(Box::new(f)));
    }

    /// Another listener for the selection count (album "Remove", the photo picker).
    pub fn on_selection_extra(&self, f: impl Fn(usize) + 'static) {
        self.inner.on_selection_extra.borrow_mut().push(Box::new(f));
    }

    pub fn start_selecting(&self) {
        self.inner.selecting.set(true);
    }

    pub fn clear_selection(&self) {
        self.inner.selection.borrow_mut().clear();
        self.inner.selecting.set(false);
        self.inner.notify_selection();
        self.inner.rebuild_rows();
    }

    pub fn reload(&self) {
        let Some(stack) = self.widget.downcast_ref::<gtk::Stack>() else { return };
        for b in self.inner.buckets.borrow_mut().iter_mut() {
            b.assets = None;
        }
        self.inner.changed.set(true);
        self.inner.refresh(stack);
    }

    pub fn is_trash(&self) -> bool {
        self.inner.trash_view
    }

    /// Everything loaded so far (for a slideshow of this view).
    pub fn loaded(&self) -> Vec<Asset> {
        self.inner.loaded_assets()
    }
}

impl Inner {
    fn read_cache(&self) -> Option<Vec<TimeBucket>> {
        let q = self.query.as_ref()?;
        let bytes = std::fs::read(cache_dir().join(format!("{}.json", query_key(q)))).ok()?;
        let list: Vec<(String, usize)> = serde_json::from_slice(&bytes).ok()?;
        Some(list.into_iter().map(|(k, c)| TimeBucket { time_bucket: k, count: c }).collect())
    }

    fn write_cache(&self, bs: &[TimeBucket]) {
        let Some(q) = &self.query else { return };
        let _ = std::fs::create_dir_all(cache_dir());
        let list: Vec<(&String, usize)> = bs.iter().map(|b| (&b.time_bucket, b.count)).collect();
        let _ = std::fs::write(cache_dir().join(format!("{}.json", query_key(q))), serde_json::to_vec(&list).unwrap_or_default());
    }

    fn bucket_cache_path(&self, key: &str, count: usize) -> Option<std::path::PathBuf> {
        let q = self.query.as_ref()?;
        Some(cache_dir().join(format!("{}-{}-{count}.json", query_key(q), key.get(..10).unwrap_or(key))))
    }

    /// Fetches the month list; keeps loaded months whose count didn't change.
    fn refresh(self: &Rc<Self>, stack: &gtk::Stack) {
        let Some(q) = self.query.clone() else { return };
        let (this, stack) = (self.clone(), stack.clone());
        let with_local = self.photos && prefs::load().show_local;
        rt::spawn_local(async move {
            let client = this.client.clone();
            let res = rt::run(async move {
                let bs = client.buckets(&q).await?;
                let local = if with_local { tokio::task::spawn_blocking(local_assets).await.unwrap_or_default() } else { vec![] };
                Ok::<_, anyhow::Error>((bs, local))
            })
            .await;
            match res {
                Ok((bs, local)) => {
                    if this.photos {
                        this.write_cache(&bs);
                    }
                    let total = bs.iter().map(|b| b.count).sum::<usize>() + local.len();
                    this.apply_buckets(bs, local);
                    if let Some(p) = stack.child_by_name("empty").and_downcast::<adw::StatusPage>() {
                        p.set_title(crate::i18n::t("Nothing here"));
                        p.set_description(None);
                    }
                    stack.set_visible_child_name(if total > 0 { "grid" } else { "empty" });
                }
                Err(e) => {
                    if stack.visible_child_name().as_deref() == Some("loading") {
                        // Not known whether there is anything: the page says why, not "Nothing here".
                        if let Some(p) = stack.child_by_name("empty").and_downcast::<adw::StatusPage>() {
                            p.set_title(crate::i18n::t("The photos couldn't be loaded"));
                            p.set_description(Some(&glib::markup_escape_text(&util::humanize(&e))));
                        }
                        stack.set_visible_child_name("empty");
                    }
                }
            }
        });
    }

    fn apply_buckets(self: &Rc<Self>, bs: Vec<TimeBucket>, local: Vec<Asset>) {
        let old: Vec<(String, usize, Option<Vec<Asset>>, usize)> = self.buckets.borrow().iter().map(|b| (b.key.clone(), b.server_count, b.assets.clone(), b.local.len())).collect();
        let mut map: std::collections::BTreeMap<String, Bucket> = std::collections::BTreeMap::new();
        for b in bs {
            let key = b.time_bucket.get(..10).unwrap_or(&b.time_bucket).to_string();
            map.insert(key.clone(), Bucket { label: month_label(&key), key: b.time_bucket, server_count: b.count, local: vec![], assets: None, loading: false });
        }
        for a in local {
            let key = month_key(&a.created);
            map.entry(key.clone()).or_insert_with(|| Bucket { label: month_label(&key), key: key.clone(), server_count: 0, local: vec![], assets: None, loading: false }).local.push(a);
        }
        let mut list: Vec<Bucket> = map.into_values().rev().collect();
        // Nothing changed (the check once a minute): the rows stay as they are.
        let same = {
            let now = self.buckets.borrow();
            !self.changed.replace(false)
                && self.rows.n_items() > 0
                && now.len() == list.len()
                && now.iter().zip(&list).all(|(a, b)| a.key == b.key && a.server_count == b.server_count && a.local.iter().map(|x| &x.id).eq(b.local.iter().map(|x| &x.id)))
        };
        if same {
            for r in self.built.borrow().iter().filter(|r| r.failed.replace(false)) {
                r.on.set(false);
            }
            self.near_later();
            return;
        }
        // Months that didn't change keep what's loaded.
        for b in &mut list {
            if let Some((_, _, Some(assets), lc)) = old.iter().find(|(k, c, _, lc)| *k == b.key && *c == b.server_count && *lc == b.local.len()) {
                let _ = lc;
                b.assets = Some(assets.clone());
            }
        }
        self.buckets.replace(list);
        self.rebuild_rows();
    }

    fn rows_for(&self, bi: usize, b: &Bucket) -> Vec<glib::BoxedAnyObject> {
        let cols = self.columns.get() as usize;
        let mut rows = vec![];
        if !b.label.is_empty() {
            rows.push(glib::BoxedAnyObject::new(Row::Header { label: b.label.clone(), day: false, bucket: bi }));
        }
        let by_day = prefs::load().group_by == "day";
        match (&b.assets, by_day) {
            (Some(assets), true) => {
                let mut i = 0;
                while i < assets.len() {
                    let (day, label) = day_of(&assets[i].created);
                    let mut j = i;
                    while j < assets.len() && day_of(&assets[j].created).0 == day {
                        j += 1;
                    }
                    rows.push(glib::BoxedAnyObject::new(Row::Header { label, day: true, bucket: bi }));
                    let mut s = i;
                    while s < j {
                        let len = cols.min(j - s);
                        rows.push(glib::BoxedAnyObject::new(Row::Cells { bucket: bi, start: s, len }));
                        s += len;
                    }
                    i = j;
                }
            }
            _ => {
                let n = b.count();
                let mut s = 0;
                while s < n {
                    let len = cols.min(n - s);
                    rows.push(glib::BoxedAnyObject::new(Row::Cells { bucket: bi, start: s, len }));
                    s += len;
                }
            }
        }
        rows
    }

    fn rebuild_rows(self: &Rc<Self>) {
        let mut rows = vec![];
        for (bi, b) in self.buckets.borrow().iter().enumerate() {
            rows.extend(self.rows_for(bi, b));
        }
        self.rows.splice(0, self.rows.n_items(), &rows);
    }

    /// Replaces only one month's rows (so the view doesn't jump).
    fn rebuild_bucket(self: &Rc<Self>, bi: usize) {
        let (mut first, mut count) = (None, 0u32);
        for i in 0..self.rows.n_items() {
            let Some(obj) = self.rows.item(i).and_downcast::<glib::BoxedAnyObject>() else { continue };
            if obj.borrow::<Row>().bucket() == bi {
                first.get_or_insert(i);
                count += 1;
            } else if first.is_some() {
                break;
            }
        }
        let Some(first) = first else { return };
        let rows = { let bs = self.buckets.borrow(); bs.get(bi).map(|b| self.rows_for(bi, b)).unwrap_or_default() };
        #[cfg(feature = "testhooks")]
        let t0 = glib::monotonic_time();
        self.rows.splice(first, count, &rows);
        #[cfg(feature = "testhooks")]
        crate::ui::frametest::note(|| format!("month {bi} rebuilt, {count} rows: {:.1} ms", (glib::monotonic_time() - t0) as f64 / 1000.0));
    }

    fn load_bucket(self: &Rc<Self>, bi: usize) {
        let (key, q, server_count, local) = {
            let mut bs = self.buckets.borrow_mut();
            let Some(b) = bs.get_mut(bi) else { return };
            if b.assets.is_some() || b.loading {
                return;
            }
            b.loading = true;
            (b.key.clone(), self.query.clone().unwrap_or_default(), b.server_count, b.local.clone())
        };
        let cache = self.bucket_cache_path(&key, server_count);
        let this = self.clone();
        rt::spawn_local(async move {
            let client = this.client.clone();
            let res = rt::run(async move {
                if server_count == 0 {
                    return Ok(vec![]);
                }
                if let Some(c) = &cache {
                    if let Ok(b) = tokio::fs::read(c).await {
                        if let Ok(v) = serde_json::from_slice::<Vec<Asset>>(&b) {
                            return Ok(v);
                        }
                    }
                }
                let v = client.bucket(&q, &key).await?;
                if let Some(c) = &cache {
                    let _ = tokio::fs::create_dir_all(cache_dir()).await;
                    let _ = tokio::fs::write(c, serde_json::to_vec(&v).unwrap_or_default()).await;
                }
                Ok::<_, anyhow::Error>(v)
            })
            .await;
            if let Some(b) = this.buckets.borrow_mut().get_mut(bi) {
                b.loading = false;
                match res {
                    Ok(mut a) => {
                        a.extend(local);
                        a.sort_by(|x, y| y.created.cmp(&x.created));
                        b.assets = Some(a);
                    }
                    Err(e) => {
                        tracing::warn!("loading {} failed: {e:#}", b.key);
                        this.changed.set(true);
                    }
                }
            }
            this.rebuild_bucket(bi);
        });
    }

    fn loaded_assets(&self) -> Vec<Asset> {
        self.buckets.borrow().iter().filter_map(|b| b.assets.clone()).flatten().collect()
    }

    fn notify_selection(&self) {
        let n = if self.selecting.get() { self.selection.borrow().len().max(1) } else { 0 };
        if let Some(f) = self.on_selection.borrow().as_ref() {
            f(n);
        }
        let count = self.selection.borrow().len();
        for f in self.on_selection_extra.borrow().iter() {
            f(count);
        }
    }

    fn build_row(self: &Rc<Self>, row: &Row) -> gtk::Widget {
        match row {
            Row::Header { label, day, .. } => gtk::Label::builder().label(label).xalign(0.0).css_classes(if *day { ["grid-day"] } else { ["grid-header"] }).build().upcast(),
            Row::Cells { bucket, start, len } => {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                line.set_homogeneous(true);
                line.set_margin_bottom(2);
                let cols = self.columns.get() as i32;
                let width = self.win.widget().width().max(self.win.widget().default_width()).max(320);
                line.set_size_request(-1, ((width - 2 * (cols - 1)) / cols).max(40));
                let assets = self.buckets.borrow().get(*bucket).and_then(|b| b.assets.clone());
                if assets.is_none() {
                    self.load_bucket(*bucket);
                }
                let mut pics = vec![];
                for i in 0..self.columns.get() as usize {
                    let cell = gtk::AspectFrame::new(0.5, 0.5, 1.0, false);
                    if i < *len {
                        cell.set_child(Some(&self.cell(assets.as_ref().and_then(|a| a.get(start + i).cloned()), &mut pics)));
                    }
                    line.append(&cell);
                }
                if !pics.is_empty() {
                    self.built.borrow_mut().push(BuiltRow { line: line.downgrade(), pics, on: Rc::default(), failed: Rc::default() });
                    self.near_later();
                }
                line.upcast()
            }
        }
    }

    /// Soon (after the layout, at most 20 times a second): [Self::show_near].
    fn near_later(self: &Rc<Self>) {
        if self.near_soon.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(this) = weak.upgrade() else { return };
            this.show_near();
            let weak = Rc::downgrade(&this);
            glib::timeout_add_local_once(std::time::Duration::from_millis(50), move || {
                let Some(this) = weak.upgrade() else { return };
                this.near_soon.set(false);
                this.show_near();
            });
        });
    }

    /// Fetches the pictures of the rows within a screen of the visible part, and lets go of those
    /// more than two screens away. GTK builds some 200 rows, up to 1400 photos: fetching them all
    /// at once cost the network, the processor and hundreds of megabytes.
    fn show_near(self: &Rc<Self>) {
        let Some(view) = self.viewport.upgrade() else { return };
        let page = view.height() as f32;
        if page <= 0.0 {
            return;
        }
        let mut built = self.built.borrow_mut();
        built.retain(|r| r.line.upgrade().is_some());
        for r in built.iter() {
            let Some(b) = r.line.upgrade().filter(|l| l.height() > 0).and_then(|l| l.compute_bounds(&view)) else { continue };
            let Some(on) = near(b.y(), b.y() + b.height(), page) else { continue };
            if r.on.replace(on) == on {
                continue;
            }
            for (pic, asset) in &r.pics {
                let Some(pic) = pic.upgrade() else { continue };
                if !on {
                    pic.set_paintable(gdk::Paintable::NONE);
                } else if let Some(path) = &asset.local {
                    load_local_thumb(&pic, path.clone(), asset.is_image);
                } else {
                    let (pic, on, failed) = (pic.downgrade(), r.on.clone(), r.failed.clone());
                    thumbs::load(&self.client, &asset.id, thumbs::Size::Thumb, move |t| {
                        if t.is_none() {
                            failed.set(true);
                        }
                        if let (Some(pic), Some(t), true) = (pic.upgrade(), t, on.get()) {
                            pic.set_paintable(Some(&t));
                        }
                    });
                }
            }
        }
    }

    fn cell(self: &Rc<Self>, asset: Option<Asset>, pics: &mut Vec<(glib::WeakRef<gtk::Picture>, Asset)>) -> gtk::Widget {
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("asset-cell");
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).build();
        overlay.set_child(Some(&pic));
        let Some(asset) = asset else { return overlay.upcast() };
        pics.push((pic.downgrade(), asset.clone()));
        if asset.local.is_some() && prefs::load().storage_indicator {
            overlay.add_overlay(&gtk::Image::builder().icon_name("cloud-disabled-symbolic").halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["cell-heart"]).tooltip_text(crate::i18n::t("Only on this phone")).build());
        }
        if !asset.is_image {
            let d = asset.duration.as_deref().map(util::short_duration).unwrap_or_default();
            overlay.add_overlay(&gtk::Label::builder().label(format!("▶ {d}")).halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["cell-badge"]).build());
        }
        if asset.is_favorite {
            overlay.add_overlay(&gtk::Image::builder().icon_name("emblem-favorite-symbolic").halign(gtk::Align::Start).valign(gtk::Align::End).css_classes(["cell-heart"]).build());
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
        if !prefs::load().read_only {
            let press = gtk::GestureLongPress::new();
            let (this, asset, overlay2, check) = (self.clone(), asset.clone(), overlay.clone(), check.clone());
            press.connect_pressed(move |_, _, _| {
                this.selecting.set(true);
                this.toggle(&asset.id, &overlay2, &check);
            });
            overlay.add_controller(press);
        }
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

/// A small decoded copy of a photo on the phone (videos show their icon).
pub fn load_local_thumb(pic: &gtk::Picture, path: String, is_image: bool) {
    if !is_image {
        if let Some(d) = gdk::Display::default() {
            pic.set_paintable(Some(&gtk::IconTheme::for_display(&d).lookup_icon("video-x-generic-symbolic", &[], 64, 1, gtk::TextDirection::None, gtk::IconLookupFlags::empty())));
        }
        return;
    }
    let w = pic.downgrade();
    rt::spawn_local(async move {
        let px = rt::run(async move {
            tokio::task::spawn_blocking(move || {
                let img = image::open(&path).ok()?.thumbnail(256, 256).to_rgba8();
                Some((img.width(), img.height(), img.into_raw()))
            })
            .await
            .ok()
            .flatten()
        })
        .await;
        if let (Some((w0, h0, data)), Some(p)) = (px, w.upgrade()) {
            p.set_paintable(Some(&gdk::MemoryTexture::new(w0 as i32, h0 as i32, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(data), (w0 * 4) as usize)));
        }
    });
}

/// The selection bar shown over a grid: count, and actions on the selected photos.
pub fn selection_actions(win: &Window, client: &Client, grid: &Rc<Grid>, header: &adw::HeaderBar, default_title: &gtk::Widget) {
    let count = gtk::Label::builder().css_classes(["heading"]).build();
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let trash = grid.is_trash();
    let buttons: Vec<(&str, &str, &str)> = if trash {
        vec![("edit-undo-symbolic", crate::i18n::t("Restore"), "restore"), ("user-trash-full-symbolic", crate::i18n::t("Delete permanently"), "purge")]
    } else {
        vec![
            ("emblem-favorite-symbolic", crate::i18n::t("Favourite"), "favorite"),
            ("folder-symbolic", crate::i18n::t("Add to album"), "album"),
            ("package-x-generic-symbolic", crate::i18n::t("Archive"), "archive"),
            ("user-trash-symbolic", crate::i18n::t("Move to trash"), "delete"),
            ("x-office-calendar-symbolic", crate::i18n::t("Change date and time"), "date"),
            ("mark-location-symbolic", crate::i18n::t("Change location"), "location"),
            ("view-paged-symbolic", crate::i18n::t("Stack"), "stack"),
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
            let done = { let grid = grid.clone(); move || { grid.clear_selection(); grid.reload(); } };
            if what == "date" {
                return crate::ui::viewer_extra::change_date(&win, client.clone(), ids, "", done);
            }
            if what == "location" {
                return crate::ui::viewer_extra::change_location(&win, client.clone(), ids, done);
            }
            if what == "stack" {
                if ids.len() < 2 {
                    return win.toast(crate::i18n::t("Pick two or more photos to stack"));
                }
                let (c, w) = (client.clone(), win.clone());
                rt::spawn_local(async move {
                    match rt::run(async move { c.create_stack(&ids).await }).await {
                        Ok(_) => { w.toast(crate::i18n::t("Stacked")); done(); }
                        Err(e) => w.toast(&util::humanize(&e)),
                    }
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
                            "favorite" => crate::i18n::f("{a0} added to favourites", &[("a0", &ids.len() as &dyn std::fmt::Display)]),
                            "archive" => crate::i18n::f("{a0} archived", &[("a0", &ids.len() as &dyn std::fmt::Display)]),
                            "delete" => crate::i18n::f("{a0} moved to the trash", &[("a0", &ids.len() as &dyn std::fmt::Display)]),
                            "restore" => crate::i18n::f("{a0} restored", &[("a0", &ids.len() as &dyn std::fmt::Display)]),
                            _ => crate::i18n::f("{a0} deleted", &[("a0", &ids.len() as &dyn std::fmt::Display)]),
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
    // Slideshow of what this view shows (Android: any album, search or the timeline).
    let slideshow = gtk::Button::builder().icon_name("media-playback-start-symbolic").tooltip_text(crate::i18n::t("Slideshow")).css_classes(["flat"]).build();
    {
        let (win, client, grid) = (win.clone(), client.clone(), grid.clone());
        slideshow.connect_clicked(move |_| crate::ui::viewer_extra::slideshow(&win, client.clone(), grid.loaded(), 0));
    }
    header.pack_end(&slideshow);
    actions.set_visible(false);
    let cancel = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text(crate::i18n::t("Cancel")).visible(false).build();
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
        slideshow.set_visible(!on);
        if on {
            count.set_label(&crate::i18n::f("{n} selected", &[("n", &n as &dyn std::fmt::Display)]));
            header.set_title_widget(Some(&count));
        } else {
            header.set_title_widget(Some(&default_title));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::near;

    #[test]
    fn rows_near_the_screen_have_pictures() {
        assert_eq!(near(0.0, 100.0, 800.0), Some(true));
        assert_eq!(near(1500.0, 1600.0, 800.0), Some(true));
        assert_eq!(near(-850.0, -750.0, 800.0), Some(true));
        assert_eq!(near(2000.0, 2100.0, 800.0), None);
        assert_eq!(near(2500.0, 2600.0, 800.0), Some(false));
        assert_eq!(near(-1800.0, -1700.0, 800.0), Some(false));
    }
}
