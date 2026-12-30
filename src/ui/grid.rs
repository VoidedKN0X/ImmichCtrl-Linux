// SPDX-License-Identifier: GPL-3.0-only
//! The photo grid used everywhere (AssetGrid.kt): the timeline by day or month, albums,
//! favourites, search results. Months load as they scroll into view (cached on disk,
//! so the timeline opens instantly), this phone's photos that aren't backed up are
//! merged in, changes from other devices appear by themselves, a month bubble shows
//! while scrolling, pinch for 2 to 7 photos per row, long-press to select.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::api::calls::TimelineQuery;
use crate::api::models::{Asset, TimeBucket};
use crate::api::search::Place as At;
use crate::api::Client;
use crate::data::{kept, prefs, thumbs};
use crate::rt;
use crate::ui::actions::Place;
use crate::ui::{pull, util, viewer, window::Window};

pub enum Source {
    /// The server's timeline with filters (albums, favourites, archive, trash, a person).
    Timeline(TimelineQuery),
    /// The main Photos timeline: cached, with this phone's photos merged in.
    Photos(TimelineQuery),
    /// A fixed list (search results, a memory).
    List(Vec<Asset>),
    /// A list that can be asked for again (pull down to refresh), a page at a time as it is scrolled.
    Fetch(Fetch),
}

/// The page at that place (None: the first), and where the next one is (None: that was all).
pub type Fetch = Rc<dyn Fn(Option<At>) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<(Vec<Asset>, Option<At>)>> + Send>>>;

thread_local! {
    static NUMBER: Cell<u64> = const { Cell::new(1) };
    /// The grids on open pages: what an action changes shows in all of them.
    static LIVE: RefCell<Vec<std::rc::Weak<Inner>>> = const { RefCell::new(vec![]) };
}

fn live() -> Vec<Rc<Inner>> {
    LIVE.with(|l| {
        let mut l = l.borrow_mut();
        l.retain(|w| w.strong_count() > 0);
        l.iter().filter_map(|w| w.upgrade()).collect()
    })
}

/// These photos went elsewhere (trash, archive, locked folder): out of every open grid.
pub fn removed(ids: &[String]) {
    viewer::removed(ids);
    for g in live() {
        g.take_out(ids);
    }
}

/// The next page of this list, while it still ends with this photo.
pub fn more_after(list: u64, last: &str) {
    for g in live() {
        if g.number == list && g.last_id().as_deref() == Some(last) {
            g.load_more();
        }
    }
}

/// Changes these photos in every open grid (the heart).
pub fn edited(ids: &[String], f: impl Fn(&mut Asset)) {
    viewer::edited(ids, &f);
    for g in live() {
        let changed: Vec<usize> = {
            let mut bs = g.buckets.borrow_mut();
            bs.iter_mut()
                .enumerate()
                .filter_map(|(i, b)| {
                    let mut any = false;
                    for a in b.assets.iter_mut().flatten().filter(|a| ids.contains(&a.id)) {
                        f(a);
                        any = true;
                    }
                    any.then_some(i)
                })
                .collect()
        };
        let place = g.place();
        for i in changed {
            g.rebuild_bucket(i);
        }
        g.back_to(place);
    }
}

/// Something changed on the server: every open grid asks again, and months kept on the phone are
/// thrown away (they are kept by how many photos they have, which a heart doesn't change).
pub fn refresh_all() {
    rt::spawn_local(async {
        rt::run(async { tokio::task::spawn_blocking(purge_months).await.ok() }).await;
        for g in live() {
            g.reload(None);
        }
    });
}

thread_local! {
    /// The server didn't answer the last time, and that was said.
    static AWAY: Cell<bool> = const { Cell::new(false) };
}

/// The kept months go; the list of months stays (Photos opens with it straight away).
fn purge_months() {
    for f in kept::everywhere("timeline").into_iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten() {
        if f.file_name().to_string_lossy().contains('-') {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// The back button while photos are selected: only the selection goes. False when there is none.
pub fn back_clears_selection() -> bool {
    let mut any = false;
    for g in live() {
        if g.selecting.get() && !g.picking.get() && g.viewport.upgrade().is_some_and(|v| v.is_mapped()) {
            g.clear();
            any = true;
        }
    }
    any
}

#[derive(Clone, PartialEq)]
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
    /// What is shown may be old: asked again when it comes into view, and shown until then.
    stale: bool,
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
    pub selection: Rc<RefCell<Vec<Asset>>>,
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
    /// In the order they were tapped (the first one goes on top of a stack).
    selection: Rc<RefCell<Vec<Asset>>>,
    on_selection: RefCell<Vec<Rc<dyn Fn(usize)>>>,
    /// Choosing photos for something (an album): selecting never ends by itself.
    picking: Cell<bool>,
    place: RefCell<Place>,
    fetch: Option<Fetch>,
    /// Where the next page of `fetch` is, whether it is being asked for, and which list that is for.
    next: RefCell<Option<At>>,
    more: Cell<bool>,
    list_run: Cell<u32>,
    /// Which list this is, for the viewer opened from it.
    number: u64,
    stack: glib::WeakRef<gtk::Stack>,
    /// What an empty grid says: icon, title, text.
    empty: RefCell<(&'static str, String, String)>,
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
    pics: Vec<Cellule>,
    on: Rc<Cell<bool>>,
    /// A picture couldn't be fetched: tried again with the check once a minute.
    failed: Rc<Cell<bool>>,
}

/// One photo's widgets in a built row.
struct Cellule {
    pic: glib::WeakRef<gtk::Picture>,
    overlay: glib::WeakRef<gtk::Overlay>,
    asset: Asset,
}

/// The selection mark: shown on every photo while selecting, filled on the selected ones.
fn mark(overlay: &gtk::Overlay, selecting: bool, selected: bool) {
    if selecting { overlay.add_css_class("selecting") } else { overlay.remove_css_class("selecting") }
    if selected { overlay.add_css_class("selected") } else { overlay.remove_css_class("selected") }
    let mut c = overlay.first_child();
    while let Some(w) = c {
        c = w.next_sibling();
        if w.has_css_class("cell-check") {
            w.set_visible(selecting);
        } else if w.has_css_class("cell-cloud") {
            w.set_visible(!selecting);
        }
    }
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

fn list_name(q: &TimelineQuery) -> String {
    format!("timeline/{}.json", query_key(q))
}

fn query_key(q: &TimelineQuery) -> String {
    use sha1::Digest;
    hex::encode(&sha1::Sha1::digest(format!("3{q:?}").as_bytes())[..8])
}

/// This phone's photos and videos that aren't backed up, newest first.
fn local_assets(owner: &str) -> (Vec<Asset>, std::collections::HashMap<String, String>) {
    let p = prefs::load();
    let backed = crate::backup::backed_up_ids(owner);
    let mut out = vec![];
    for folder in &p.backup_folders {
        for f in crate::backup::media_in(std::path::Path::new(folder)) {
            let key = f.display().to_string();
            if backed.contains_key(&key) {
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
    (out, backed)
}

/// Selected photos that were only on this phone and are backed up by now: the selection goes on with the same photo
/// on the server. `backed`: files on this phone and their ids there. True when something changed.
fn on_server_now(selection: &mut Vec<Asset>, backed: &std::collections::HashMap<String, String>) -> bool {
    let mut any = false;
    for a in selection.iter_mut() {
        if let Some(id) = a.local.as_ref().and_then(|p| backed.get(p)).filter(|id| !id.is_empty()) {
            (a.id, a.local) = (id.clone(), None);
            any = true;
        }
    }
    // Two files with the same content are one photo there, and it may have been selected itself.
    if any {
        let mut had = std::collections::HashSet::new();
        selection.retain(|a| had.insert(a.id.clone()));
    }
    any
}

/// Photos with where their row starts on screen, and whether the list has the focus.
type Looked = (Vec<(String, f32)>, bool);

/// How many rows are the same from the start.
fn same_start(old: &[Row], new: &[Row]) -> usize {
    old.iter().zip(new).take_while(|(a, b)| a == b).count()
}

/// The row with the first of `ids` that is still there, and that photo. `month`: the photos of a month, if loaded.
fn row_of<'a>(rows: impl Iterator<Item = Row>, ids: &[String], month: impl Fn(usize) -> Option<&'a [Asset]>) -> Option<(u32, String)> {
    let mut best: Option<(usize, u32)> = None;
    for (n, row) in rows.enumerate() {
        let Row::Cells { bucket, start, len } = row else { continue };
        for a in month(bucket).into_iter().flatten().skip(start).take(len) {
            if let Some(i) = ids.iter().position(|id| *id == a.id).filter(|i| best.is_none_or(|b| *i < b.0)) {
                best = Some((i, n as u32));
            }
        }
        if best.is_some_and(|b| b.0 == 0) {
            break;
        }
    }
    best.map(|(i, n)| (n, ids[i].clone()))
}

impl Grid {
    pub fn new(win: &Window, client: Client, source: Source) -> Self {
        let place = match &source {
            Source::Timeline(q) | Source::Photos(q) => Place::of(q),
            _ => Place::Photos,
        };
        let selection: Rc<RefCell<Vec<Asset>>> = Default::default();
        let stack = gtk::Stack::new();
        let inner = Rc::new(Inner {
            win: win.clone(),
            client,
            query: match &source {
                Source::Timeline(q) | Source::Photos(q) => Some(q.clone()),
                _ => None,
            },
            photos: matches!(source, Source::Photos(_)),
            buckets: RefCell::new(vec![]),
            rows: gio::ListStore::new::<glib::BoxedAnyObject>(),
            columns: Cell::new(prefs::load().columns.clamp(2, 7)),
            selecting: Cell::new(false),
            selection: selection.clone(),
            on_selection: RefCell::new(vec![]),
            picking: Cell::new(false),
            place: RefCell::new(place),
            fetch: match &source {
                Source::Fetch(f) => Some(f.clone()),
                _ => None,
            },
            next: RefCell::new(None),
            more: Cell::new(false),
            list_run: Cell::new(0),
            number: NUMBER.with(|n| n.replace(n.get() + 1)),
            stack: stack.downgrade(),
            empty: RefCell::new(("image-x-generic-symbolic", crate::i18n::t("Nothing here yet").to_string(), String::new())),
            built: RefCell::new(vec![]),
            viewport: glib::WeakRef::new(),
            near_soon: Cell::new(false),
            changed: Cell::new(false),
        });

        LIVE.with(|l| l.borrow_mut().push(Rc::downgrade(&inner)));

        let factory = gtk::SignalListItemFactory::new();
        // (Else a press takes the focus and brings a row that is half in sight wholly into it, and that move ends the long press:
        // letting go then opens the photo.)
        factory.connect_setup(|_, li| {
            if let Some(li) = li.downcast_ref::<gtk::ListItem>() {
                li.set_selectable(false);
                li.set_activatable(false);
            }
        });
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
        // The phone is turned: the rows get the height that goes with the new width. (Not while they are being laid out.)
        {
            let weak = Rc::downgrade(&inner);
            scrolled.hadjustment().connect_page_size_notify(move |_| {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(i) = weak.upgrade() {
                        i.fit_rows();
                    }
                });
            });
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

        stack.add_named(&util::loading_page(crate::i18n::t("Loading photos…")), Some("loading"));
        stack.add_named(&overlay, Some("grid"));
        stack.add_named(&adw::StatusPage::builder().icon_name("image-x-generic-symbolic").title(crate::i18n::t("Nothing here yet")).build(), Some("empty"));
        // Pull down to refresh, on the photos and on "Nothing here yet".
        let refresh = pull::Refresh::new(&stack);
        if !matches!(source, Source::List(_)) {
            for page in ["grid", "empty"] {
                let Some(list) = stack.child_by_name(page).and_then(|p| pull::list_in(&p)) else { continue };
                let (weak, refresh) = (Rc::downgrade(&inner), refresh.clone());
                pull::on_pull(&list, move || {
                    let Some(inner) = weak.upgrade() else { return };
                    if !refresh.begin(true) {
                        return;
                    }
                    AWAY.set(true); // (this one says it itself)
                    let refresh = refresh.clone();
                    rt::spawn_local(async move {
                        rt::run(async { tokio::task::spawn_blocking(purge_months).await.ok() }).await;
                        inner.reload(Some(Box::new(move |failed| {
                            refresh.end();
                            if let Some(e) = failed {
                                pull::failed(&e);
                            } else {
                                AWAY.set(false);
                            }
                        })));
                    });
                });
            }
        }

        match source {
            Source::List(items) => inner.set_list(items),
            Source::Fetch(_) => inner.refresh(None),
            Source::Timeline(_) | Source::Photos(_) => {
                // What was there last time, straight away.
                if inner.photos {
                    if let Some(cached) = inner.read_cache() {
                        inner.apply_buckets(cached, vec![]);
                        stack.set_visible_child_name("grid");
                    }
                }
                inner.refresh(None);
                // Changes from other devices appear by themselves.
                let weak = Rc::downgrade(&inner);
                // Only while the grid is on screen: no timer with the window closed.
                crate::ui::util::every_while_mapped(&stack, 60, move || {
                    let Some(inner) = weak.upgrade() else { return };
                    if inner.win.widget().is_active() {
                        inner.refresh(None);
                    }
                });
            }
        }
        Grid { widget: refresh.root.clone().upcast(), vadj: scrolled.vadjustment(), selection, inner }
    }

    /// `f` hears how many are selected, on every change.
    pub fn on_selection(&self, f: impl Fn(usize) + 'static) {
        self.inner.on_selection.borrow_mut().push(Rc::new(f));
    }

    /// Choosing photos for something: every tap selects.
    pub fn start_picking(&self) {
        self.inner.picking.set(true);
        self.inner.selecting.set(true);
    }

    pub fn clear_selection(&self) {
        self.inner.clear();
    }

    pub fn place(&self) -> Place {
        self.inner.place.borrow().clone()
    }

    pub fn set_place(&self, p: Place) {
        self.inner.place.replace(p);
    }

    /// What it says when there is nothing in it.
    pub fn set_empty(&self, icon: &'static str, title: &str, text: &str) {
        self.inner.empty.replace((icon, title.to_string(), text.to_string()));
        if let Some(s) = self.inner.stack.upgrade() {
            self.inner.empty_page(&s, None);
        }
    }

    /// `child` floats over the photos at the bottom (the selection bar).
    pub fn float(&self, child: &impl IsA<gtk::Widget>) {
        if let Some(o) = self.widget.downcast_ref::<gtk::Overlay>() {
            o.add_overlay(child);
        }
    }

    /// The photos themselves, for a bar that blurs them.
    pub fn photos(&self) -> gtk::Widget {
        self.inner.stack.upgrade().map(|s| s.upcast()).unwrap_or_else(|| self.widget.clone())
    }

    /// Everything loaded so far (for a slideshow of this view).
    pub fn loaded(&self) -> Vec<Asset> {
        self.inner.loaded_assets()
    }
}

impl Inner {
    /// Nothing of the locked folder is kept on the phone.
    fn private(&self) -> bool {
        self.query.as_ref().is_some_and(|q| q.visibility.as_deref() == Some("locked"))
    }

    fn clear(&self) {
        self.selection.borrow_mut().clear();
        self.selecting.set(self.picking.get());
        self.notify_selection();
        self.marks();
    }

    /// The marks on the photos that are built.
    fn marks(&self) {
        let sel = self.selection.borrow();
        let on = self.selecting.get();
        for r in self.built.borrow().iter() {
            for c in &r.pics {
                if let Some(o) = c.overlay.upgrade() {
                    mark(&o, on, sel.iter().any(|a| a.id == c.asset.id));
                }
            }
        }
    }

    /// Asks everything again; what is shown stays until the answer is there.
    fn reload(self: &Rc<Self>, done: Option<Done>) {
        for b in self.buckets.borrow_mut().iter_mut() {
            b.stale = true;
        }
        self.changed.set(true);
        self.refresh(done);
    }

    fn set_list(self: &Rc<Self>, items: Vec<Asset>) {
        let mut by_month: Vec<Bucket> = vec![];
        for a in items {
            let key = month_key(&a.created);
            match by_month.last_mut() {
                Some(b) if b.key == key => b.assets.get_or_insert_default().push(a),
                _ => by_month.push(Bucket { label: month_label(&key), key, server_count: 0, local: vec![], assets: Some(vec![a]), loading: false, stale: false }),
            }
        }
        let any = !by_month.is_empty();
        self.buckets.replace(by_month);
        self.rebuild_rows();
        self.show_page(any, None);
    }

    /// The next page of the list, when the end of what is there comes near.
    fn load_more(self: &Rc<Self>) {
        let (Some(f), false) = (&self.fetch, self.more.get()) else { return };
        let Some(at) = self.next.borrow().clone() else { return };
        self.more.set(true);
        let (fut, run, this) = (f(Some(at)), self.list_run.get(), self.clone());
        rt::spawn_local(async move {
            let r = rt::run(fut).await;
            if this.list_run.get() != run {
                return;
            }
            match r {
                Ok((v, next)) => {
                    this.next.replace(next);
                    this.more.set(false);
                    this.append(v);
                }
                Err(e) => {
                    this.win.toast(&util::humanize(&e));
                    // Not over and over while it stays at the end: with the next scroll after a while.
                    let weak = Rc::downgrade(&this);
                    glib::timeout_add_seconds_local_once(5, move || {
                        if let Some(i) = weak.upgrade().filter(|i| i.list_run.get() == run) {
                            i.more.set(false);
                        }
                    });
                }
            }
        });
    }

    fn last_id(&self) -> Option<String> {
        self.buckets.borrow().last()?.assets.as_ref()?.last().map(|a| a.id.clone())
    }

    fn append(self: &Rc<Self>, mut items: Vec<Asset>) {
        let mut grown = None;
        let last = self.last_id();
        let first_new = self.buckets.borrow().len();
        {
            let mut bs = self.buckets.borrow_mut();
            // (Photos that came in meanwhile move the pages: none twice.)
            let have: std::collections::HashSet<String> = bs.iter().flat_map(|b| b.assets.iter().flatten().map(|a| a.id.clone())).collect();
            items.retain(|a| !have.contains(&a.id));
            for a in items.iter().cloned() {
                let key = month_key(&a.created);
                let last = bs.len();
                match bs.last_mut() {
                    Some(b) if b.key == key => {
                        b.assets.get_or_insert_default().push(a);
                        if last == first_new {
                            grown = Some(last - 1);
                        }
                    }
                    _ => bs.push(Bucket { label: month_label(&key), key, server_count: 0, local: vec![], assets: Some(vec![a]), loading: false, stale: false }),
                }
            }
        }
        if let Some(i) = grown {
            self.grow_bucket(i);
        }
        let mut rows = vec![];
        for (bi, b) in self.buckets.borrow().iter().enumerate().skip(first_new) {
            rows.extend(self.rows_for(bi, b));
        }
        self.rows.extend_from_slice(&rows);
        self.near_later();
        if let Some(last) = last {
            viewer::added(self.number, &last, &items);
        }
    }

    /// The photos, or why there are none.
    fn show_page(&self, any: bool, failed: Option<&anyhow::Error>) {
        let Some(stack) = self.stack.upgrade() else { return };
        if !any {
            self.empty_page(&stack, failed);
        }
        stack.set_visible_child_name(if any { "grid" } else { "empty" });
    }

    fn empty_page(&self, stack: &gtk::Stack, failed: Option<&anyhow::Error>) {
        let Some(p) = stack.child_by_name("empty").and_downcast::<adw::StatusPage>() else { return };
        let (icon, title, text) = self.empty.borrow().clone();
        p.set_icon_name(Some(icon));
        match failed {
            // Not known whether there is anything: the page says why, not "Nothing here".
            Some(e) => {
                p.set_title(crate::i18n::t("The photos couldn't be loaded"));
                p.set_description(Some(&glib::markup_escape_text(&util::humanize(e))));
            }
            None => {
                p.set_title(&title);
                p.set_description((!text.is_empty()).then(|| glib::markup_escape_text(&text)).as_deref());
            }
        }
    }

    fn take_out(self: &Rc<Self>, ids: &[String]) {
        let changed: Vec<usize> = {
            let mut bs = self.buckets.borrow_mut();
            bs.iter_mut()
                .enumerate()
                .filter_map(|(i, b)| {
                    let assets = b.assets.as_mut()?;
                    let before = assets.len();
                    let remote = assets.iter().filter(|a| a.is_remote() && ids.contains(&a.id)).count();
                    assets.retain(|a| !ids.contains(&a.id));
                    b.server_count = b.server_count.saturating_sub(remote);
                    b.local.retain(|a| !ids.contains(&a.id));
                    (assets.len() != before).then_some(i)
                })
                .collect()
        };
        if changed.is_empty() {
            return;
        }
        let place = self.place().map(|p| (p.0, true));
        for i in changed {
            self.rebuild_bucket(i);
        }
        self.back_to(place);
        if self.rows.n_items() == 0 {
            if self.next.borrow().is_some() {
                return self.refresh(None);
            }
            self.show_page(false, None);
        }
    }

    fn read_cache(&self) -> Option<Vec<TimeBucket>> {
        let q = self.query.as_ref()?;
        let bytes = std::fs::read(kept::cache(&self.client.owner).join(list_name(q))).ok()?;
        let list: Vec<(String, usize)> = serde_json::from_slice(&bytes).ok()?;
        Some(list.into_iter().map(|(k, c)| TimeBucket { time_bucket: k, count: c }).collect())
    }

    fn write_cache(&self, bs: &[TimeBucket]) {
        let Some(q) = &self.query else { return };
        let list: Vec<(&String, usize)> = bs.iter().map(|b| (&b.time_bucket, b.count)).collect();
        kept::write(&kept::cache(&self.client.owner), &list_name(q), &serde_json::to_vec(&list).unwrap_or_default());
    }

    /// The file in the account's folder a month is kept in.
    fn bucket_cache_name(&self, key: &str, count: usize) -> Option<String> {
        let q = self.query.as_ref().filter(|_| !self.private())?;
        Some(format!("timeline/{}-{}-{count}.json", query_key(q), key.get(..10).unwrap_or(key)))
    }

    /// Fetches the month list; keeps loaded months whose count didn't change.
    fn refresh(self: &Rc<Self>, done: Option<Done>) {
        let done = done.unwrap_or_else(|| Box::new(|_| {}));
        let this = self.clone();
        if let Some(f) = &self.fetch {
            // As much as there is now, so that what is looked at stays.
            let (f, had) = (f.clone(), self.buckets.borrow().iter().map(|b| b.count()).sum::<usize>());
            let run = self.list_run.get() + 1;
            self.list_run.set(run);
            // No further page of the old list on top of the new one.
            self.more.set(true);
            rt::spawn_local(async move {
                let mut all: Vec<Asset> = vec![];
                let mut at = None;
                let r = loop {
                    match rt::run(f(at.take())).await {
                        Ok((v, next)) => {
                            at = next;
                            let have: std::collections::HashSet<String> = all.iter().map(|a| a.id.clone()).collect();
                            all.extend(v.into_iter().filter(|a| !have.contains(&a.id)));
                            if at.is_none() || all.len() >= had.max(1) || this.list_run.get() != run {
                                break Ok((std::mem::take(&mut all), at));
                            }
                        }
                        Err(e) => break Err(e),
                    }
                };
                match r {
                    // Asked again meanwhile: that answer counts.
                    Ok(_) if this.list_run.get() != run => done(None),
                    Ok((v, next)) => {
                        this.next.replace(next);
                        this.more.set(false);
                        this.set_list(v);
                        done(None);
                    }
                    Err(e) => {
                        if this.list_run.get() == run {
                            this.more.set(false);
                        }
                        this.refresh_failed(e, done)
                    }
                }
            });
            return;
        }
        let Some(q) = self.query.clone() else { return done(None) };
        let with_local = self.photos && prefs::load().show_local;
        rt::spawn_local(async move {
            let client = this.client.clone();
            let res = rt::run(async move {
                let bs = client.buckets(&q).await?;
                let local = if with_local { tokio::task::spawn_blocking(move || local_assets(&client.owner)).await.unwrap_or_default() } else { Default::default() };
                Ok::<_, anyhow::Error>((bs, local))
            })
            .await;
            match res {
                Ok((bs, (local, backed))) => {
                    if on_server_now(&mut this.selection.borrow_mut(), &backed) {
                        this.notify_selection();
                    }
                    if this.photos {
                        this.write_cache(&bs);
                    }
                    let total = bs.iter().map(|b| b.count).sum::<usize>() + local.len();
                    this.apply_buckets(bs, local);
                    this.show_page(total > 0, None);
                    AWAY.set(false);
                    done(None);
                }
                Err(e) => this.refresh_failed(e, done),
            }
        });
    }

    fn refresh_failed(&self, e: anyhow::Error, done: Done) {
        if self.stack.upgrade().and_then(|s| s.visible_child_name()).as_deref() != Some("grid") {
            self.show_page(false, Some(&e));
        } else if !AWAY.replace(true) {
            // What was kept on this phone goes on showing; said once, until the server answers again.
            pull::failed(&e);
        }
        done(Some(e));
    }

    fn apply_buckets(self: &Rc<Self>, bs: Vec<TimeBucket>, local: Vec<Asset>) {
        let mut map: std::collections::BTreeMap<String, Bucket> = std::collections::BTreeMap::new();
        for b in bs {
            let key = b.time_bucket.get(..10).unwrap_or(&b.time_bucket).to_string();
            map.insert(key.clone(), Bucket { label: month_label(&key), key: b.time_bucket, server_count: b.count, local: vec![], assets: None, loading: false, stale: false });
        }
        for a in local {
            let key = month_key(&a.created);
            map.entry(key.clone()).or_insert_with(|| Bucket { label: month_label(&key), key: key.clone(), server_count: 0, local: vec![], assets: None, loading: false, stale: false }).local.push(a);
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
        // Months keep what's loaded; one that changed is asked again when it is in view.
        {
            let mut old = self.buckets.borrow_mut();
            for b in &mut list {
                if let Some(o) = old.iter_mut().find(|o| o.key == b.key) {
                    b.stale = o.stale || o.server_count != b.server_count || !o.local.iter().map(|x| &x.id).eq(b.local.iter().map(|x| &x.id));
                    b.assets = o.assets.take();
                }
            }
        }
        self.buckets.replace(list);
        self.rebuild_rows();
    }

    fn rows_for(&self, bi: usize, b: &Bucket) -> Vec<glib::BoxedAnyObject> {
        let cols = self.columns.get() as usize;
        let mut rows = vec![];
        if b.count() == 0 {
            return rows;
        }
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

    /// The photos on screen, from the top, each with where its row starts, and whether the list has the focus.
    /// None at the top: new photos come in view there.
    fn place(&self) -> Option<Looked> {
        let view = self.viewport.upgrade()?;
        if view.vadjustment().value() < 1.0 {
            return None;
        }
        let built = self.built.borrow();
        let on_screen = built.iter().filter_map(|r| {
            let b = r.line.upgrade().filter(|l| l.is_mapped() && l.height() > 0)?.compute_bounds(&view)?;
            (b.y() + b.height() > 0.0 && b.y() < view.height() as f32).then_some((r, b.y()))
        });
        let mut rows: Vec<_> = on_screen.collect();
        rows.sort_by(|a, b| a.1.total_cmp(&b.1));
        let focus = view.child().is_some_and(|l| l.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN));
        Some((rows.iter().flat_map(|(r, y)| r.pics.iter().map(|c| (c.asset.id.clone(), *y))).collect(), focus))
    }

    /// After the rows were replaced: what was looked at ([Self::place]) is where it was.
    fn back_to(self: &Rc<Self>, place: Option<Looked>) {
        let Some((place, focus)) = place else { return };
        let Some(view) = self.viewport.upgrade() else { return };
        let Some(list) = view.child().and_downcast::<gtk::ListView>() else { return };
        let ids: Vec<String> = place.iter().map(|p| p.0.clone()).collect();
        let found = {
            let months = self.buckets.borrow();
            row_of(self.rows.iter::<glib::BoxedAnyObject>().flatten().map(|o| o.borrow::<Row>().clone()), &ids, |b| months.get(b).and_then(|m| m.assets.as_deref()))
        };
        let Some((at, id)) = found else { return };
        let y = place.iter().find(|p| p.0 == id).map_or(0.0, |p| p.1);
        // The focus too: the list goes to the row that has it, and without this that's the first one (seen when the menu
        // the photo was archived from closed).
        list.scroll_to(at, if focus { gtk::ListScrollFlags::FOCUS } else { gtk::ListScrollFlags::NONE }, None);
        // That only brings it into view. Its exact place, once it is laid out.
        let (weak, tries) = (Rc::downgrade(self), Cell::new(0));
        view.add_tick_callback(move |view, _| {
            let Some(this) = weak.upgrade() else { return glib::ControlFlow::Break };
            let now = this.built.borrow().iter().filter(|r| r.pics.iter().any(|c| c.asset.id == id)).find_map(|r| {
                Some(r.line.upgrade().filter(|l| l.is_mapped() && l.height() > 0)?.compute_bounds(view)?.y())
            });
            let off = now.map(|n| (n - y) as f64);
            if let Some(off) = off.filter(|o| o.abs() >= 1.0) {
                let adj = view.vadjustment();
                adj.set_value(adj.value() + off);
            }
            tries.set(tries.get() + 1);
            if off.is_some_and(|o| o.abs() < 1.0) || tries.get() > 10 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }

    /// More photos at the end of a month: what is there already stays as it is.
    fn grow_bucket(self: &Rc<Self>, bi: usize) {
        let n = self.rows.n_items();
        let row = |i| self.rows.item(i).and_downcast::<glib::BoxedAnyObject>().map(|o| o.borrow::<Row>().clone());
        let first = (0..n).find(|i| row(*i).is_some_and(|r| r.bucket() == bi)).unwrap_or(n);
        let count = (first..n).take_while(|i| row(*i).is_some_and(|r| r.bucket() == bi)).count();
        let old: Vec<Row> = (first..first + count as u32).filter_map(row).collect();
        let rows = { let bs = self.buckets.borrow(); bs.get(bi).map(|b| self.rows_for(bi, b)).unwrap_or_default() };
        let new: Vec<Row> = rows.iter().map(|o| o.borrow::<Row>().clone()).collect();
        let same = same_start(&old, &new);
        self.rows.splice(first + same as u32, (count - same) as u32, &rows[same..]);
    }

    fn rebuild_rows(self: &Rc<Self>) {
        let place = self.place();
        let mut rows = vec![];
        for (bi, b) in self.buckets.borrow().iter().enumerate() {
            rows.extend(self.rows_for(bi, b));
        }
        self.rows.splice(0, self.rows.n_items(), &rows);
        self.back_to(place);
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
            if (b.assets.is_some() && !b.stale) || b.loading {
                return;
            }
            b.loading = true;
            (b.key.clone(), self.query.clone().unwrap_or_default(), b.server_count, b.local.clone())
        };
        let cache = self.bucket_cache_name(&key, server_count);
        let root = kept::cache(&self.client.owner);
        let month = key.clone();
        let private = self.private();
        let this = self.clone();
        rt::spawn_local(async move {
            let client = this.client.clone();
            let res = rt::run(async move {
                if server_count == 0 {
                    return Ok(vec![]);
                }
                if let Some(c) = &cache {
                    if let Ok(b) = tokio::fs::read(root.join(c)).await {
                        if let Ok(v) = serde_json::from_slice::<Vec<Asset>>(&b) {
                            return Ok(v);
                        }
                    }
                }
                let v = client.bucket(&q, &key).await?;
                if let Some(c) = cache {
                    let bytes = serde_json::to_vec(&v).unwrap_or_default();
                    let _ = tokio::task::spawn_blocking(move || kept::write(&root, &c, &bytes)).await;
                }
                Ok::<_, anyhow::Error>(v)
            })
            .await;
            if let (true, Ok(a)) = (private, &res) {
                // Also what an earlier version kept of them.
                let ids: Vec<String> = a.iter().map(|a| a.id.clone()).collect();
                thumbs::keep_private(ids.iter().cloned());
                thumbs::forget(&ids);
            }
            // The months may have been replaced in the meantime (a refresh): by name, not by number.
            let Some(bi) = this.buckets.borrow().iter().position(|b| b.key == month) else { return };
            let failed = res.is_err();
            // A month that was shown already may have other photos now.
            let place = this.buckets.borrow()[bi].assets.is_some().then(|| this.place()).flatten();
            if let Some(b) = this.buckets.borrow_mut().get_mut(bi) {
                b.loading = false;
                match res {
                    Ok(mut a) => {
                        a.extend(local);
                        a.sort_by(|x, y| y.created.cmp(&x.created));
                        b.assets = Some(a);
                        b.stale = false;
                    }
                    Err(e) => {
                        tracing::warn!("loading {} failed: {e:#}", b.key);
                        this.changed.set(true);
                    }
                }
            }
            // Tried again at the next check (once a minute), not straight away.
            if !failed {
                this.rebuild_bucket(bi);
                this.back_to(place);
            }
        });
    }

    fn loaded_assets(&self) -> Vec<Asset> {
        self.buckets.borrow().iter().filter_map(|b| b.assets.clone()).flatten().collect()
    }

    fn notify_selection(&self) {
        let n = self.selection.borrow().len();
        let all = self.on_selection.borrow().clone();
        for f in all {
            f(n);
        }
    }

    /// How high a row of square photos is on this width.
    fn row_height(&self) -> i32 {
        let win = self.win.widget();
        let width = match self.viewport.upgrade().map_or(0, |v| v.width()) {
            0 => win.width().max(win.default_width()),
            w => w,
        };
        let cols = self.columns.get() as i32;
        ((width.max(320) - 2 * (cols - 1)) / cols).max(40)
    }

    fn fit_rows(&self) {
        let (high, list) = (self.row_height(), self.viewport.upgrade().and_then(|v| v.child()));
        let mut item = list.and_then(|l| l.first_child());
        while let Some(i) = item {
            // (A heading is a label, a row of photos a box.)
            if let Some(line) = i.first_child().and_downcast::<gtk::Box>() {
                line.set_height_request(high);
            }
            item = i.next_sibling();
        }
    }

    fn build_row(self: &Rc<Self>, row: &Row) -> gtk::Widget {
        match row {
            Row::Header { label, day, .. } => gtk::Label::builder().label(label).xalign(0.0).css_classes(if *day { ["grid-day"] } else { ["grid-header"] }).build().upcast(),
            Row::Cells { bucket, start, len } => {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                line.set_homogeneous(true);
                line.set_margin_bottom(2);
                line.set_height_request(self.row_height());
                let (assets, stale) = self.buckets.borrow().get(*bucket).map(|b| (b.assets.as_ref().map(|a| a.iter().skip(*start).take(*len).cloned().collect::<Vec<_>>()), b.stale)).unwrap_or_default();
                if assets.is_none() || stale {
                    self.load_bucket(*bucket);
                }
                let mut pics = vec![];
                for i in 0..self.columns.get() as usize {
                    let cell = gtk::AspectFrame::new(0.5, 0.5, 1.0, false);
                    if i < *len {
                        cell.set_child(Some(&self.cell(assets.as_ref().and_then(|a| a.get(i).cloned()), &mut pics)));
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
        let adj = view.vadjustment();
        if self.fetch.is_some() && adj.value() + 3.0 * adj.page_size() > adj.upper() {
            self.load_more();
        }
        let mut built = self.built.borrow_mut();
        built.retain(|r| r.line.upgrade().is_some());
        for r in built.iter() {
            let Some(b) = r.line.upgrade().filter(|l| l.height() > 0).and_then(|l| l.compute_bounds(&view)) else { continue };
            let Some(on) = near(b.y(), b.y() + b.height(), page) else { continue };
            if r.on.replace(on) == on {
                continue;
            }
            for Cellule { pic, asset, .. } in &r.pics {
                let Some(pic) = pic.upgrade() else { continue };
                if !on {
                    util::no_thumb(&pic);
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

    fn cell(self: &Rc<Self>, asset: Option<Asset>, pics: &mut Vec<Cellule>) -> gtk::Widget {
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("asset-cell");
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).build();
        overlay.set_child(Some(&pic));
        let Some(asset) = asset else { return overlay.upcast() };
        pics.push(Cellule { pic: pic.downgrade(), overlay: overlay.downgrade(), asset: asset.clone() });
        if asset.local.is_some() && prefs::load().storage_indicator {
            overlay.add_overlay(&gtk::Image::builder().icon_name("cloud-disabled-symbolic").halign(gtk::Align::Start).valign(gtk::Align::Start).css_classes(["cell-heart", "cell-cloud"]).tooltip_text(crate::i18n::t("Only on this phone")).build());
        }
        if !asset.is_image {
            let d = asset.duration.as_deref().map(util::short_duration).unwrap_or_default();
            overlay.add_overlay(&gtk::Label::builder().label(format!("▶ {d}").trim_end()).halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["cell-badge"]).build());
        }
        if asset.is_favorite {
            overlay.add_overlay(&gtk::Image::builder().icon_name("emblem-favorite-symbolic").halign(gtk::Align::Start).valign(gtk::Align::End).css_classes(["cell-heart"]).build());
        }
        if asset.stacked > 1 && self.columns.get() <= 5 {
            let b = gtk::Box::builder().spacing(3).halign(gtk::Align::End).valign(gtk::Align::End).css_classes(["cell-badge"]).tooltip_text(crate::i18n::t("Stack")).build();
            b.append(&gtk::Image::builder().icon_name("view-paged-symbolic").pixel_size(11).build());
            b.append(&gtk::Label::new(Some(&asset.stacked.to_string())));
            overlay.add_overlay(&b);
        }
        overlay.add_overlay(&gtk::Image::builder().icon_name("object-select-symbolic").halign(gtk::Align::Start).valign(gtk::Align::Start).css_classes(["cell-check"]).build());
        mark(&overlay, self.selecting.get(), self.selection.borrow().iter().any(|a| a.id == asset.id));
        let click = gtk::GestureClick::new();
        {
            let (this, asset, overlay) = (self.clone(), asset.clone(), overlay.clone());
            click.connect_released(move |_, _, _, _| {
                if this.selecting.get() {
                    this.toggle(&asset, &overlay);
                } else {
                    let all = this.loaded_assets();
                    let index = all.iter().position(|a| a.id == asset.id).unwrap_or(0);
                    viewer::open_from(this.number, &this.win, this.client.clone(), all, index, this.place.borrow().clone());
                }
            });
        }
        overlay.add_controller(click);
        if !prefs::load().read_only && !self.picking.get() {
            let press = gtk::GestureLongPress::new();
            let (this, asset, overlay2) = (self.clone(), asset.clone(), overlay.clone());
            press.connect_pressed(move |g, _, _| {
                crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                // The finger going up is part of this, not a tap that takes it off again.
                g.set_state(gtk::EventSequenceState::Claimed);
                if !this.selecting.replace(true) {
                    this.marks();
                }
                this.toggle(&asset, &overlay2);
            });
            overlay.add_controller(press);
        }
        overlay.upcast()
    }

    fn toggle(&self, asset: &Asset, overlay: &gtk::Overlay) {
        let on = {
            let mut sel = self.selection.borrow_mut();
            let before = sel.len();
            sel.retain(|a| a.id != asset.id);
            if sel.len() == before {
                sel.push(asset.clone());
            }
            sel.len() > before
        };
        mark(overlay, true, on);
        if self.selection.borrow().is_empty() && !self.picking.get() {
            self.selecting.set(false);
            self.marks();
        }
        self.notify_selection();
    }
}

type Done = Box<dyn FnOnce(Option<anyhow::Error>)>;

/// A small decoded copy of a photo on the phone (videos show their icon).
pub fn load_local_thumb(pic: &gtk::Picture, path: String, is_image: bool) {
    if is_image {
        util::phone_thumb(pic, path.into());
    } else {
        util::phone_icon(pic, "video-x-generic-symbolic");
    }
}

#[cfg(test)]
mod tests {
    use super::{near, on_server_now, row_of, Row};
    use crate::api::models::Asset;

    #[test]
    fn a_grown_month_keeps_the_rows_it_has() {
        let c = |start, len| Row::Cells { bucket: 1, start, len };
        let old = [c(0, 4), c(4, 2)];
        assert_eq!(super::same_start(&old, &[c(0, 4), c(4, 4), c(8, 1)]), 1);
        assert_eq!(super::same_start(&old, &[c(0, 4), c(4, 2), c(6, 4)]), 2);
        assert_eq!(super::same_start(&old, &[]), 0);
    }

    #[test]
    fn the_row_that_was_looked_at_is_found_again() {
        let months: Vec<Option<Vec<Asset>>> = vec![None, Some(["n", "a", "b", "c", "d"].map(|i| Asset::remote(i.into(), true)).to_vec())];
        let rows = || {
            vec![
                Row::Header { label: "m".into(), day: false, bucket: 0 },
                Row::Cells { bucket: 0, start: 0, len: 2 },
                Row::Cells { bucket: 1, start: 0, len: 2 },
                Row::Cells { bucket: 1, start: 2, len: 2 },
                Row::Cells { bucket: 1, start: 4, len: 1 },
            ]
            .into_iter()
        };
        let find = |ids: &[&str]| row_of(rows(), &ids.iter().map(|i| i.to_string()).collect::<Vec<_>>(), |b| months[b].as_deref());
        assert_eq!(find(&["b", "c"]), Some((3, "b".into())));
        // The first one is gone: the next one of that row counts.
        assert_eq!(find(&["gone", "d", "a"]), Some((4, "d".into())));
        assert_eq!(find(&["gone"]), None);
    }

    #[test]
    fn a_selection_follows_a_photo_that_is_backed_up_now() {
        let on_phone = |p: &str| Asset { id: format!("local:{p}"), local: Some(p.into()), ..Default::default() };
        let mut sel = vec![on_phone("/p/a.jpg"), Asset::remote("s1".into(), true), on_phone("/p/b.jpg"), on_phone("/p/c.jpg")];
        // b isn't backed up, and of c isn't known which photo it is there.
        let backed = [("/p/a.jpg", "s9"), ("/p/c.jpg", ""), ("/p/other.jpg", "s7")].map(|(p, i)| (p.to_string(), i.to_string())).into();
        assert!(on_server_now(&mut sel, &backed));
        assert_eq!(sel.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["s9", "s1", "local:/p/b.jpg", "local:/p/c.jpg"]);
        assert!(sel[0].is_remote() && !sel[2].is_remote());
        assert!(!on_server_now(&mut sel, &backed));
        // The same photo twice on the phone, and the one on the server selected too: once.
        let mut sel = vec![on_phone("/p/a.jpg"), Asset::remote("s9".into(), true), on_phone("/p/a2.jpg"), on_phone("/p/b.jpg")];
        let backed = [("/p/a.jpg", "s9"), ("/p/a2.jpg", "s9")].map(|(p, i)| (p.to_string(), i.to_string())).into();
        assert!(on_server_now(&mut sel, &backed));
        assert_eq!(sel.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["s9", "local:/p/b.jpg"]);
    }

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
