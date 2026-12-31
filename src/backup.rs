// SPDX-License-Identifier: GPL-3.0-only
//! Automatic backup (BackupWorker.kt): finds new photos and videos in the chosen
//! folders, skips what the server already has (checksums, bulk-upload-check) and
//! uploads the rest. Runs every 15 minutes while ImmichCtrl runs, also with the
//! window closed (background mode, started at login).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use futures_util::StreamExt;
use gtk::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use sha1::Digest;

use crate::api::Client;
use crate::data::{kept, prefs};
use crate::rt;
use crate::ui::window::Window;

const PHOTO_EXT: &[&str] = &["jpg", "jpeg", "png", "heic", "heif", "webp", "gif", "dng", "raw", "tif", "tiff", "avif"];
const VIDEO_EXT: &[&str] = &["mp4", "mov", "mkv", "webm", "3gp", "avi", "m4v"];

#[derive(Clone, Default, Serialize, Deserialize)]
struct Done {
    size: u64,
    mtime: i64,
    checksum: String,
    /// The photo's id on the server (empty when backed up by a version that didn't note it).
    #[serde(default)]
    id: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Db {
    files: HashMap<String, Done>,
    /// From a version that didn't note whose server these files are on: asked first ([fill_ids]).
    #[serde(default)]
    unsure: bool,
}

/// What each account's server has of this phone, in the account's own folder.
const DB: &str = "backup.json";

fn load_db(owner: &str) -> Db {
    let path = kept::data(owner).join(DB);
    let (mut db, state) = crate::intact::load_checked::<Db>(&path);
    // Rows are missing: the server is asked about the others too before they count for a backup.
    db.unsure |= state.suspect();
    db
}

/// Why "Free up space" waits then.
pub const LIST_LOST: &str = "The list of what this phone backed up couldn't be read completely, so nothing is removed from this phone. Tap \"Check everything again\" in Backup first.";

/// Whether everything that was noted as backed up is known. False after the list couldn't be read: then
/// nothing is offered to be removed from the phone, until "Check everything again".
pub fn list_complete(owner: &str) -> bool {
    // (Read first: that is what finds the damage.)
    load_db(owner);
    crate::intact::complete(&kept::data(owner).join(DB))
}

/// One change at a time, on what is on disk now: a backup run, an upload you picked and a photo saved
/// to the phone can all note something at once. Written whole or not at all.
fn change_db(owner: &str, f: impl FnOnce(&mut Db)) -> bool {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut db = load_db(owner);
    f(&mut db);
    serde_json::to_vec(&db).is_ok_and(|j| kept::write_checked(&kept::data(owner), DB, &j))
}

/// The list of earlier versions, which didn't say whose it was, goes to the account in use. Its server is
/// asked about every file before the list counts for a backup ([fill_ids]).
pub fn adopt_old(owner: &str) {
    let old = glib::user_data_dir().join("immichctrl").join(DB);
    let Ok(b) = std::fs::read(&old) else { return };
    if !kept::data(owner).join(DB).exists() {
        let (mut db, state) = crate::intact::parse::<Db>(&old, &b);
        if state == crate::intact::State::Untouchable {
            return;
        }
        db.unsure = true;
        let Ok(j) = serde_json::to_vec(&db) else { return };
        if !kept::write_checked(&kept::data(owner), DB, &j) {
            return;
        }
    }
    let _ = std::fs::remove_file(old);
}

/// Backup was on in a version that didn't note for whom: it is for the account in use at the first start.
pub fn note_account(owner: &str) {
    let mut p = prefs::load();
    if p.backup_enabled && p.backup_account.is_empty() {
        p.backup_account = owner.into();
        prefs::save(&p);
    }
}

/// The account signed out: automatic backup, if it was for this one, is off, and doesn't start by itself
/// when somebody signs in again.
pub fn account_gone(owner: &str) {
    let mut p = prefs::load();
    if p.backup_enabled && p.backup_account == owner {
        p.backup_enabled = false;
        p.backup_account = String::new();
        prefs::save(&p);
        crate::set_resident(false);
    }
}

/// Notes that the server has this file.
fn note(owner: &str, path: &Path, size: u64, mtime: i64, checksum: &str, id: &str) {
    let done = Done { size, mtime, checksum: checksum.into(), id: id.into() };
    change_db(owner, |db| {
        db.files.insert(path.display().to_string(), done);
    });
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub uploaded: usize,
    pub current: String,
    pub error: Option<String>,
    /// Photos and videos that should be on the server but couldn't be backed up (they are part of `total`).
    pub failed: usize,
    /// Videos that only go on Wi-Fi, while there is none (part of `total` too).
    pub for_wifi: usize,
    /// A folder that couldn't be opened, and why.
    pub folder: Option<String>,
    /// Why photos that are backed up aren't in their albums (said until they were filed again).
    pub albums: Option<String>,
    /// What the backup waits for (Wi-Fi, charging); what went wrong before stays said beside it.
    pub waiting: Option<String>,
    pub last_run: Option<String>,
    /// Whose backup it is.
    pub owner: String,
}

/// What came of the last check, kept in the account's folder: a photo that couldn't be backed up is said
/// until it is, also after the app was closed.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Last {
    /// When (Unix time).
    at: i64,
    total: usize,
    /// The files that aren't on the server. While a backup runs: all it has to do, so one that was cut
    /// off is known.
    failed: std::collections::BTreeSet<String>,
    /// The videos that wait for Wi-Fi.
    for_wifi: std::collections::BTreeSet<String>,
    /// A folder that couldn't be opened, and why.
    folder: Option<String>,
    /// Why the last one of the files isn't there, or what else went wrong.
    why: Option<String>,
    /// Why photos aren't in their albums.
    albums: Option<String>,
    /// The problems the notification told already.
    told: usize,
}

const LAST: &str = "backup-last.json";

fn cut_off() -> Option<String> {
    Some(crate::i18n::t("The last backup stopped before it was done.").into())
}

/// The notes that couldn't be written (a full phone): these count, not the older ones on the disk.
static UNSAVED: std::sync::Mutex<std::collections::BTreeMap<String, Last>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

fn load_last(owner: &str) -> Last {
    let dir = kept::data(owner);
    {
        let mut m = UNSAVED.lock().unwrap_or_else(|e| e.into_inner());
        if !dir.is_dir() {
            m.remove(owner); // (signed out)
        } else if let Some(l) = m.get(owner) {
            return l.clone();
        }
    }
    // (One that can't be read never says that all is well.)
    let lost = || Last { why: cut_off(), ..Default::default() };
    match std::fs::read(dir.join(LAST)) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| lost()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Last::default(),
        Err(_) => lost(),
    }
}

fn save_last(owner: &str, l: &Last) {
    let dir = kept::data(owner);
    let ok = serde_json::to_vec(l).is_ok_and(|j| kept::write(&dir, LAST, &j));
    let mut m = UNSAVED.lock().unwrap_or_else(|e| e.into_inner());
    if ok || !dir.is_dir() {
        m.remove(owner);
    } else {
        m.insert(owner.into(), l.clone());
        // What the older one says isn't true any more, for the next start neither.
        let _ = std::fs::remove_file(dir.join(LAST));
    }
}

/// Not backed up since, and still on the phone.
fn still_missing(f: &str, db: &Db) -> bool {
    std::fs::metadata(f).map_or_else(|e| e.kind() != std::io::ErrorKind::NotFound, |m| !db.files.get(f).is_some_and(|d| d.size == m.len() && d.mtime == mtime_secs(&m)))
}

/// "Last checked at" this: the time, with the day when it wasn't today.
fn when(at: i64) -> Option<String> {
    let (t, now) = (glib::DateTime::from_unix_local(at).ok()?, glib::DateTime::now_local().ok()?);
    Some(crate::i18n::format_date(&t, if t.ymd() == now.ymd() { "%H:%M" } else { "%e %b, %H:%M" }).trim().to_string())
}

/// What is known of `owner`'s last backup, from the disk (not on the main thread: the list can be long).
fn known(owner: &str) -> Status {
    let l = load_last(owner);
    let had = l.failed.len();
    let (mut failed, mut for_wifi) = (0, 0);
    if had + l.for_wifi.len() > 0 {
        let db = load_db(owner);
        let count = |s: &std::collections::BTreeSet<String>| s.iter().filter(|f| still_missing(f, &db)).count();
        (failed, for_wifi) = (count(&l.failed), count(&l.for_wifi));
    }
    Status { total: l.total, failed, for_wifi, folder: l.folder, albums: l.albums, error: l.why.filter(|_| had == 0 || failed > 0), last_run: (l.at > 0).then(|| when(l.at)).flatten(), owner: owner.into(), ..Default::default() }
}

/// What the Photos tab says of the backup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Badge {
    Off,
    On,
    Running,
    Problem,
}

impl Status {
    /// `on`: automatic backup is on for this account; the status is this account's.
    pub fn badge(&self, on: bool) -> (Badge, String) {
        let t = |s| crate::i18n::t(s).to_string();
        if self.running {
            (Badge::Running, t("Backing up"))
        } else if !on {
            (Badge::Off, t("Backup is off"))
        } else if self.failed > 0 {
            (Badge::Problem, couldnt(self.failed))
        } else if self.error.is_some() || self.folder.is_some() {
            (Badge::Problem, t("Backup isn't complete"))
        } else {
            (Badge::On, t("Backup is on"))
        }
    }

    /// The bar: full only when everything is backed up.
    pub fn part(&self) -> f64 {
        let of = |n: usize| if self.total == 0 { 0.0 } else { n as f64 / self.total as f64 };
        if self.running {
            of(self.done)
        } else if self.failed + self.for_wifi > 0 {
            of(self.total.saturating_sub(self.failed + self.for_wifi))
        } else if self.error.is_none() && self.folder.is_none() && self.last_run.is_some() {
            1.0
        } else {
            0.0
        }
    }

    /// What the Backup page says of a backup that isn't running.
    pub fn text(&self) -> String {
        let mut t = match &self.last_run {
            Some(t) => crate::i18n::f("Last checked at {t}", &[("t", &t as &dyn std::fmt::Display)]),
            None => crate::i18n::t("Idle").into(),
        };
        if self.uploaded > 0 {
            t = crate::i18n::f("{t} · {a0} backed up", &[("t", &t as &dyn std::fmt::Display), ("a0", &self.uploaded as &dyn std::fmt::Display)]);
        }
        if self.failed > 0 {
            t = format!("{t} · {}", couldnt(self.failed));
        }
        if self.for_wifi > 0 {
            t = format!("{t} · {}", crate::i18n::plural("1 waits for Wi-Fi", "{a0} wait for Wi-Fi", self.for_wifi));
        }
        for e in self.folder.iter().chain(&self.error) {
            t = crate::i18n::f("{t}\nProblem: {e}", &[("t", &t as &dyn std::fmt::Display), ("e", &e as &dyn std::fmt::Display)]);
        }
        if let Some(e) = &self.albums {
            t = format!("{t}\n{}", crate::i18n::f("Backed up, but not all of it is in its album: {e}\nTap \"Reorganise into albums\" to try again.", &[("e", e)]));
        }
        if let Some(w) = &self.waiting {
            t = format!("{t}\n{w}");
        }
        t
    }
}

/// (Android's words, couldn_t_be_uploaded.)
fn couldnt(n: usize) -> String {
    crate::i18n::plural("1 couldn't be uploaded", "{a0} couldn't be uploaded", n)
}

thread_local! {
    static STATUS: RefCell<Status> = RefCell::new(Status::default());
    static LISTENERS: RefCell<Vec<std::rc::Weak<dyn Fn(&Status)>>> = RefCell::new(vec![]);
    static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How often a status was told.
    static TOLD: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn status() -> Status {
    STATUS.with(|s| s.borrow().clone())
}

/// For `owner`'s Backup page: a backup that runs, else what came of this account's last one.
pub async fn status_of(owner: &str) -> Status {
    newest(owner, async || {
        let o = owner.to_string();
        rt::run(async move { tokio::task::spawn_blocking(move || known(&o)).await }).await.unwrap_or_default()
    })
    .await
}

/// `read`: what the disk says. While a backup runs that is all it still has to do; when it ends meanwhile,
/// the disk is read again, or the count from before would take the place of what came of it.
async fn newest(owner: &str, read: impl AsyncFn() -> Status) -> Status {
    loop {
        let told = TOLD.get();
        let mut s = read().await;
        let now = status();
        if now.running {
            return now;
        }
        if TOLD.get() != told {
            continue;
        }
        if now.owner == owner {
            s.uploaded = now.uploaded;
            s.waiting = now.waiting;
        }
        return s;
    }
}

/// `f` runs on every status change for as long as `owner`'s screen is open (release::tie: the list
/// holds it weakly, so a closed screen isn't kept).
pub fn on_status(owner: &impl IsA<gtk::Widget>, f: impl Fn(&Status) + 'static) {
    let f: std::rc::Rc<dyn Fn(&Status)> = std::rc::Rc::new(f);
    let w = crate::ui::release::tie(owner, f);
    LISTENERS.with(|l| {
        let mut l = l.borrow_mut();
        l.retain(|f| f.strong_count() > 0);
        l.push(w);
    });
}

/// For the Photos tab: `show` gets what is known of `owner`'s backup now, and on every change. What another
/// account's backup does isn't told as this one's.
pub fn follow(widget: &impl IsA<gtk::Widget>, owner: std::sync::Arc<str>, show: impl Fn(&Status) + 'static) {
    let last = std::rc::Rc::new(RefCell::new(Some(status()).filter(|s| s.owner == *owner)));
    show(&last.borrow().clone().unwrap_or_default());
    let show = std::rc::Rc::new(show);
    let (o, l, s) = (owner.clone(), last.clone(), show.clone());
    on_status(widget, move |now| {
        if now.owner == *o {
            l.replace(Some(now.clone()));
        }
        // (Also when it is another's: whose backup is on may have changed.)
        s(&l.borrow().clone().unwrap_or_default());
    });
    // What came of the last one, from the disk, unless something newer was told meanwhile.
    rt::spawn_local(async move {
        let s = rt::run(async move { tokio::task::spawn_blocking(move || known(&owner)).await }).await.unwrap_or_default();
        if last.borrow().is_none() {
            show(&s);
            last.replace(Some(s));
        }
    });
}

/// Reads again what is known of `owner`'s backup, and tells the screens (not while one runs: it tells itself).
pub fn look_again(owner: &str) {
    let owner = owner.to_string();
    rt::spawn_local(async move {
        let s = status_of(&owner).await;
        if !s.running && !status().running {
            publish(s);
        }
    });
}

fn publish(s: Status) {
    TOLD.set(TOLD.get() + 1);
    STATUS.with(|x| x.replace(s.clone()));
    // Collected first: a listener may register another one.
    let all: Vec<_> = LISTENERS.with(|l| l.borrow().iter().filter_map(|f| f.upgrade()).collect());
    for f in all {
        f(&s);
    }
}

/// "Reorganise into albums" went through: what the last backup said of the albums is over.
pub fn albums_filed() {
    publish(Status { albums: None, ..status() });
}

/// Starts the 15-minute schedule (once per run of the app).
pub fn start(win: &Window) {
    if STARTED.with(|s| s.replace(true)) {
        return;
    }
    run_auto(win);
    let win = win.clone();
    glib::timeout_add_seconds_local(15 * 60, move || {
        run_auto(&win);
        glib::ControlFlow::Continue
    });
}

/// Wi-Fi (an unmetered network) and charging, for the backup rules.
pub fn on_wifi() -> bool {
    !gio::NetworkMonitor::default().is_network_metered()
}

pub fn charging() -> bool {
    let Ok(conn) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) else { return true };
    conn.call_sync(Some("org.freedesktop.UPower"), "/org/freedesktop/UPower", "org.freedesktop.DBus.Properties", "Get", Some(&("org.freedesktop.UPower", "OnBattery").to_variant()), None, gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE)
        .ok()
        .and_then(|v| v.child_value(0).as_variant())
        .and_then(|v| v.get::<bool>())
        .map(|on_battery| !on_battery)
        .unwrap_or(true)
}

/// The backup that goes by itself: only for the account it was turned on for. Changing to another account
/// or server never starts uploading the phone's photos there.
pub fn run_auto(win: &Window) {
    if win.client().is_some_and(|c| prefs::load().backs_up(&c.owner)) {
        run_now(win);
    }
}

pub fn run_now(win: &Window) {
    if status().running {
        return;
    }
    let p = prefs::load();
    let Some(client) = win.client() else { return };
    let owner = client.owner.to_string();
    let wait = |why: &'static str| {
        let owner = owner.clone();
        rt::spawn_local(async move {
            let s = status_of(&owner).await;
            if !s.running {
                publish(Status { waiting: Some(why.into()), ..s });
            }
        });
    };
    if p.backup_wifi_only && !on_wifi() {
        return wait(crate::i18n::t("Waiting for Wi-Fi"));
    }
    if p.backup_charging_only && !charging() {
        return wait(crate::i18n::t("Waiting until the phone is charging"));
    }
    let app = win.app().clone();
    let (tx, rx) = async_channel::unbounded::<Status>();
    publish(Status { running: true, owner: owner.clone(), ..Default::default() });
    let work = rt::rt().spawn(async move { run(client, p, tx).await });
    rt::spawn_local(async move {
        while let Ok(s) = rx.recv().await {
            publish(s);
        }
        // (Without an answer it broke off: what was noted at its start says so.)
        let (uploaded, tell) = work.await.unwrap_or_default();
        let o = owner.clone();
        let fin = rt::run(async move { tokio::task::spawn_blocking(move || known(&o)).await }).await.unwrap_or_default();
        let fin = Status { uploaded, owner, ..fin };
        if uploaded > 0 || (tell && fin.failed > 0) {
            let n = gio::Notification::new(crate::i18n::t("Backup finished"));
            let text = if fin.failed == 0 {
                crate::i18n::f("{uploaded} photos and videos backed up to Immich", &[("uploaded", &uploaded as &dyn std::fmt::Display)])
            } else if uploaded == 0 {
                couldnt(fin.failed)
            } else {
                format!("{}, {}", crate::i18n::f("{a0} backed up", &[("a0", &uploaded as &dyn std::fmt::Display)]), couldnt(fin.failed))
            };
            n.set_body(Some(&text));
            n.set_icon(&gio::ThemedIcon::new("com.vknxworks.ImmichCtrl"));
            app.send_notification(Some("backup"), &n);
        }
        publish(fin);
        // Photos no longer calls them "not backed up" (deleting one says that it is gone for good then).
        if uploaded > 0 {
            crate::ui::grid::refresh_all();
        }
    });
}

/// The photos and videos in `dir`. `shut`: the folders that couldn't be opened, and why.
fn scan(dir: &Path, out: &mut Vec<PathBuf>, shut: &mut Vec<(PathBuf, std::io::Error)>) {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => return shut.push((dir.into(), e)),
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            scan(&p, out, shut);
        } else if let Some(ext) = p.extension().map(|x| x.to_string_lossy().to_lowercase()) {
            if PHOTO_EXT.contains(&ext.as_str()) || VIDEO_EXT.contains(&ext.as_str()) {
                out.push(p);
            }
        }
    }
}

fn mtime_secs(md: &std::fs::Metadata) -> i64 {
    md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn is_video(p: &Path) -> bool {
    p.extension().map(|x| VIDEO_EXT.contains(&x.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

fn sha1_file(p: &Path) -> Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let mut h = sha1::Sha1::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

pub(crate) fn rfc3339(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    glib::DateTime::from_unix_utc(secs).ok().and_then(|d| d.format_iso8601().ok()).map(|s| s.to_string()).unwrap_or_default()
}

/// One backup, and the note of what came of it, however it ends. Returns how many were uploaded, and
/// whether there are problems the notification didn't tell yet.
async fn run(client: Client, p: prefs::Prefs, tx: async_channel::Sender<Status>) -> (usize, bool) {
    let owner = client.owner.to_string();
    let mut st = Status { running: true, owner: owner.clone(), ..Default::default() };
    // (Until the files are looked through, what was missing is missing still.)
    let Last { failed: mut left, mut for_wifi, told, albums, .. } = load_last(&owner);
    st.albums = albums.filter(|_| p.album_sync);
    let ended = go(&client, &p, &tx, &mut st, &mut left, &mut for_wifi).await;
    // (As on Android: a backup that found no server is tried again without a word outside the app.)
    let tell = ended.is_ok() && !left.is_empty() && left.len() != told;
    if let Err(e) = ended {
        st.error = Some(crate::ui::util::humanize(&e));
    }
    let last = Last { at: glib::real_time() / 1_000_000, total: st.total.max(left.len()) + for_wifi.len(), for_wifi, folder: st.folder.clone(), why: st.error.clone(), albums: st.albums.clone(), told: if tell || left.is_empty() { left.len() } else { told }, failed: left };
    let _ = tokio::task::spawn_blocking(move || save_last(&owner, &last)).await;
    (st.uploaded, tell)
}

fn name_of(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn said(path: &str, e: &anyhow::Error) -> String {
    format!("{}: {}", name_of(path), crate::ui::util::humanize(e))
}

/// `left`: what should be on the server and isn't (yet); `for_wifi`: the videos that wait for it.
async fn go(client: &Client, p: &prefs::Prefs, tx: &async_channel::Sender<Status>, st: &mut Status, left: &mut std::collections::BTreeSet<String>, for_wifi: &mut std::collections::BTreeSet<String>) -> Result<()> {
    let (mut files, mut shut) = (vec![], vec![]);
    for f in &p.backup_folders {
        scan(Path::new(f), &mut files, &mut shut);
    }
    // (A phone without a Videos folder has no videos: that is no problem.)
    let usual = prefs::Prefs::default().backup_folders;
    shut.retain(|(d, e)| e.kind() != std::io::ErrorKind::NotFound || d.is_symlink() || !usual.iter().any(|u| Path::new(u) == d));
    st.folder = shut.last().map(|(d, e)| format!("{}: {}", d.display(), crate::plain::cause(&e.to_string())));
    let filled = fill_ids(client).await;
    let db = read_db(client).await?;
    // From here on anew, except for what is in a folder that can't be looked into now.
    for l in [&mut *left, &mut *for_wifi] {
        l.retain(|f| shut.iter().any(|(d, _)| Path::new(f).starts_with(d)));
    }
    // What's new or changed since the last run.
    let (wifi, since) = (on_wifi(), since_secs(&p.backup_since));
    let mut todo = vec![];
    for f in files {
        let key = f.display().to_string();
        let md = match std::fs::metadata(&f) {
            Ok(md) => md,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                st.error = Some(said(&key, &e.into()));
                left.insert(key);
                continue;
            }
        };
        let mtime = mtime_secs(&md);
        if !wanted(db.files.get(&key), md.len(), mtime, is_video(&f), p, wifi, since) {
            if wanted(db.files.get(&key), md.len(), mtime, is_video(&f), p, true, since) {
                for_wifi.insert(key);
            }
            continue;
        }
        left.insert(key);
        todo.push((f, md.len(), mtime, md.modified().unwrap_or(std::time::UNIX_EPOCH)));
    }
    st.total = todo.len();
    let _ = tx.send(st.clone()).await;
    filled?;
    if !todo.is_empty() {
        let (owner, told) = (client.owner.to_string(), load_last(&client.owner).told);
        let start = Last { at: glib::real_time() / 1_000_000, total: todo.len() + for_wifi.len(), failed: left.clone(), for_wifi: for_wifi.clone(), folder: st.folder.clone(), why: cut_off(), albums: st.albums.clone(), told };
        tokio::task::spawn_blocking(move || save_last(&owner, &start)).await?;
    }
    crate::data::parts::tidy(client, &[]).await;
    let device_id = format!("immichctrl-linux-{}", glib::host_name());
    let mut synced: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for chunk in todo.chunks(50) {
        // Checksums, then ask the server which ones it already has.
        // A file that can't be read (gone in the meantime, no permission) doesn't stop the others.
        let (mut sums, mut readable) = (vec![], vec![]);
        for item in chunk {
            let f2 = item.0.clone();
            match tokio::task::spawn_blocking(move || sha1_file(&f2)).await? {
                Ok(s) => {
                    sums.push(s);
                    readable.push(item.clone());
                }
                Err(e) => {
                    st.done += 1;
                    st.error = Some(said(&item.0.display().to_string(), &e));
                }
            }
        }
        let chunk = &readable[..];
        let check_items: Vec<(String, String)> = chunk.iter().zip(&sums).map(|((f, ..), s)| (f.display().to_string(), s.clone())).collect();
        let check = client.bulk_upload_check(&check_items).await?;
        let accepted: std::collections::HashSet<String> = check.results.iter().filter(|r| r.action == "accept").map(|r| r.id.clone()).collect();
        // Only what the server really has (and not in its trash) counts as backed up: "Free up space"
        // goes by this list.
        let safe: HashMap<String, String> = check.results.iter().filter(|r| r.safely_on_server()).map(|r| (r.id.clone(), r.asset_id.clone().unwrap_or_default())).collect();
        let there: Vec<String> = chunk.iter().zip(&sums).filter(|((f, ..), _)| safe.contains_key(&*f.to_string_lossy())).map(|(_, s)| s.clone()).collect();
        crate::data::parts::tidy(client, &there).await;
        let mut noted: Vec<(String, Done)> = vec![];
        // What was edited since it was backed up: the file, its new photo and the one before.
        let mut edited: Vec<(PathBuf, String, String)> = vec![];
        // Already on the server: still goes into its folder's album.
        for r in check.results.iter().filter(|r| r.safely_on_server()) {
            if let (Some(id), Some(folder)) = (&r.asset_id, Path::new(&r.id).parent()) {
                synced.entry(folder.to_path_buf()).or_default().push(id.clone());
            }
        }
        let mut uploads = vec![];
        for ((f, size, mtime, modified), sum) in chunk.iter().zip(&sums) {
            let key = f.display().to_string();
            if accepted.contains(&key) {
                uploads.push((f.clone(), *size, *mtime, *modified, sum.clone()));
            } else {
                if let Some(id) = safe.get(&key) {
                    left.remove(&key);
                    noted.push((key, Done { size: *size, mtime: *mtime, checksum: sum.clone(), id: id.clone() }));
                } else {
                    // In the server's trash, or a kind of file it doesn't take.
                    let r = check.results.iter().find(|r| r.id == key);
                    st.error = Some(if r.is_some_and(|r| r.is_trashed) { in_trash(1) } else { format!("{}: {}", name_of(&key), crate::i18n::t("The server doesn't take this file.")) });
                }
                st.done += 1;
            }
        }
        let client2 = client.clone();
        let device_id2 = device_id.clone();
        let mut results = futures_util::stream::iter(uploads.into_iter().map(|(f, size, mtime, modified, sum)| {
            let (client, device_id) = (client2.clone(), device_id2.clone());
            async move {
                let r = upload(&client, &device_id, &f, size, modified, &sum, "").await;
                (f, size, mtime, sum, r)
            }
        }))
        .buffer_unordered(p.backup_parallel.clamp(1, 4) as usize);
        while let Some((f, size, mtime, sum, r)) = results.next().await {
            st.done += 1;
            st.current = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            match r {
                Ok(s) if s.safe => {
                    st.uploaded += s.new as usize;
                    if let Some(folder) = f.parent() {
                        synced.entry(folder.to_path_buf()).or_default().push(s.id.clone());
                    }
                    left.remove(&f.display().to_string());
                    if let (true, Some(old)) = (p.stack_edited && s.new, db.files.get(&*f.to_string_lossy()).filter(|d| !d.id.is_empty() && d.id != s.id)) {
                        edited.push((f.clone(), s.id.clone(), old.id.clone()));
                    }
                    noted.push((f.display().to_string(), Done { size, mtime, checksum: sum, id: s.id }));
                }
                Ok(_) => st.error = Some(in_trash(1)),
                Err(e) => st.error = Some(format!("{}: {}", st.current, crate::ui::util::humanize(&e))),
            }
            let _ = tx.send(st.clone()).await;
        }
        let owner = client.owner.clone();
        tokio::task::spawn_blocking(move || change_db(&owner, |db| db.files.extend(noted))).await?;
        for (f, new, old) in edited {
            // Safe on the server by now, whatever comes of this: then the two are next to each other.
            if let Err(e) = stack_on_original(client, f, new, old).await {
                tracing::info!("not stacked: {e:#}");
            }
        }
    }
    // Album sync: each phone folder becomes an Immich album of the same name.
    // A bonus: the photos themselves are already uploaded, so a failure here isn't one of the backup,
    // but it is said.
    if p.album_sync && !synced.is_empty() {
        if let Err(e) = file_into_albums(client, synced).await {
            st.albums = Some(crate::ui::util::humanize(&e));
        }
    }
    Ok(())
}

/// Puts an edited photo on top of the one that was backed up before. A file's name can be given to another photo
/// later on, so both must have been taken at the same second.
async fn stack_on_original(client: &Client, file: PathBuf, new: String, old: String) -> Result<()> {
    let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let Some(taken) = tokio::task::spawn_blocking(move || crate::data::files::taken(&file)).await? else { return Ok(()) };
    let a = client.asset(&old).await?;
    if !a.is_trashed && a.visibility != "locked" && a.original_file_name == name && a.local_date_time.starts_with(&taken) {
        client.create_stack(&[new, old]).await?;
    }
    Ok(())
}

/// Puts photos into your own Immich albums named like the phone folders they came from, creating the
/// albums when needed. It only adds. (Never into an album of the same name that someone shares with you.)
async fn file_into_albums(client: &Client, by_folder: HashMap<PathBuf, Vec<String>>) -> Result<()> {
    let me = client.me().await?.id;
    let albums = client.albums(None).await?;
    let mut by_name: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (folder, ids) in by_folder {
        let name = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if !name.trim().is_empty() {
            by_name.entry(name).or_default().extend(ids.into_iter().filter(|i| !i.is_empty()));
        }
    }
    let mut not_added = 0;
    for (name, ids) in by_name {
        if ids.is_empty() {
            continue;
        }
        let album = match albums.iter().find(|a| a.album_name == name && a.owner_user() == me) {
            Some(a) => a.id.clone(),
            None => client.create_album(&name, &[]).await?.id,
        };
        for part in ids.chunks(500) {
            // The backup's list also has photos that were deleted on the server since, or moved to the locked
            // folder: Immich answers "no_permission" for those (addAssets in its asset.util.ts).
            not_added += client.add_to_album(&album, part).await?.iter().filter(|r| !r.success && !matches!(r.error.as_deref(), Some("duplicate" | "no_permission" | "not_found"))).count();
        }
    }
    anyhow::ensure!(not_added == 0, crate::api::Said(crate::ui::actions::not_added(not_added)));
    Ok(())
}

/// "Reorganise into albums": also files everything that was backed up from this phone before.
pub async fn reorganise(client: &Client) -> Result<()> {
    fill_ids(client).await?;
    let db = read_db(client).await?;
    let mut by: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for (p, d) in db.files {
        let p = PathBuf::from(p);
        if let (true, Some(folder)) = (p.exists(), p.parent()) {
            by.entry(folder.to_path_buf()).or_default().push(d.id);
        }
    }
    file_into_albums(client, by).await?;
    let owner = client.owner.to_string();
    tokio::task::spawn_blocking(move || {
        let l = load_last(&owner);
        if l.albums.is_some() {
            save_last(&owner, &Last { albums: None, ..l });
        }
    })
    .await?;
    Ok(())
}

/// "Check everything again": forgets what was backed up from this phone. The next backup compares every
/// photo with the server by its content, so nothing is uploaded twice.
pub fn forget_all(owner: &str) {
    if change_db(owner, |db| *db = Db::default()) {
        // (The next backup compares every photo, so what couldn't be read isn't missed any more.)
        crate::intact::forget(&kept::data(owner));
    }
}

/// What "Free up space" leaves on the phone.
#[derive(Clone, Debug, Default)]
pub struct FreeUp {
    /// Only what was taken more than this many days ago.
    pub days: Option<i64>,
    pub keep_favourites: bool,
    pub keep_photos: bool,
    pub keep_videos: bool,
    pub keep_folders: std::collections::HashSet<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    pub videos: usize,
}

/// The folders on this phone with backed-up photos and videos in them, and how many.
pub fn backed_up_folders(owner: &str) -> std::collections::BTreeMap<String, usize> {
    let mut v = std::collections::BTreeMap::new();
    for f in freeable_in(&load_db(owner)).0 {
        *v.entry(folder_of(&f)).or_insert(0) += 1;
    }
    v
}

fn folder_of(p: &Path) -> String {
    p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// What could go from this phone with these choices: backed up from here, unchanged since, and on the
/// server outside its trash (asked now). [remove_copies] reads and asks again when it really happens.
pub async fn plan_free_up(client: &Client, opt: FreeUp, now: i64, progress: impl Fn(usize, usize)) -> Result<Plan> {
    let owner = client.owner.clone();
    if !tokio::task::spawn_blocking(move || list_complete(&owner)).await? {
        return Err(crate::api::Said::t(LIST_LOST).into());
    }
    fill_ids(client).await?;
    let db = read_db(client).await?;
    plan_from(client, &db, opt, now, progress).await
}

async fn plan_from(client: &Client, db: &Db, opt: FreeUp, now: i64, progress: impl Fn(usize, usize)) -> Result<Plan> {
    let mut files: Vec<PathBuf> = freeable_in(db).0;
    files.retain(|f| {
        let Some(d) = db.files.get(&f.display().to_string()) else { return false };
        opt.days.is_none_or(|n| d.mtime < now - n * 86_400) && !(opt.keep_photos && !is_video(f)) && !(opt.keep_videos && is_video(f)) && !opt.keep_folders.contains(&folder_of(f))
    });
    files.sort();
    // Which ones are favourites is known to the server only. Can't it say, then nothing is offered.
    let mut favourites = std::collections::HashSet::new();
    if opt.keep_favourites && !files.is_empty() {
        for archived in [None, Some("archive".to_string())] {
            let q = crate::api::calls::TimelineQuery { is_favorite: Some(true), visibility: archived, ..Default::default() };
            for b in client.buckets(&q).await? {
                favourites.extend(client.bucket(&q, &b.time_bucket).await?.into_iter().map(|a| a.id));
            }
        }
    }
    let mut plan = Plan::default();
    let total = files.len();
    for (i, part) in files.chunks(100).enumerate() {
        progress(((i + 1) * 100).min(total), total);
        let ask: Vec<(String, String)> = part.iter().filter_map(|f| { let k = f.display().to_string(); db.files.get(&k).map(|d| (k.clone(), d.checksum.clone())) }).collect();
        let check = client.bulk_upload_check(&ask).await?;
        for f in part {
            let k = f.display().to_string();
            let mut said = check.results.iter().filter(|r| r.id == k).peekable();
            let ok = said.peek().is_some() && said.all(|r| r.safely_on_server() && !r.asset_id.as_ref().is_some_and(|i| favourites.contains(i)));
            if ok {
                plan.bytes += db.files.get(&k).map(|d| d.size).unwrap_or(0);
                plan.videos += is_video(f) as usize;
                plan.files.push(f.clone());
            }
        }
    }
    Ok(plan)
}

/// A file is uploaded in this run: new or changed since it was backed up, not a video that is too
/// large or waits for Wi-Fi, and not older than the "since" date.
fn wanted(done: Option<&Done>, size: u64, mtime: i64, video: bool, p: &prefs::Prefs, wifi: bool, since: i64) -> bool {
    if done.is_some_and(|d| d.size == size && d.mtime == mtime) {
        return false;
    }
    if video && p.backup_max_video_mb > 0 && size > p.backup_max_video_mb * 1024 * 1024 {
        return false;
    }
    if video && p.backup_videos_wifi_only && !wifi {
        return false;
    }
    mtime >= since
}

/// "Only from this day on" (yyyy-MM-dd, UTC midnight) in seconds; 0 when empty or not a date.
fn since_secs(day: &str) -> i64 {
    if day.is_empty() {
        return 0;
    }
    glib::DateTime::from_iso8601(&format!("{day}T00:00:00Z"), None).map(|d| d.to_unix()).unwrap_or(0)
}

/// Backed-up files still on the phone (for Free up space), with their total size: only files that are still exactly what was backed up: same size and same change time. One that
/// was edited since is a new file as far as the server goes, and stays.
fn freeable_in(db: &Db) -> (Vec<PathBuf>, u64) {
    let mut size = 0;
    let files: Vec<PathBuf> = db
        .files
        .iter()
        .filter_map(|(k, d)| {
            let p = PathBuf::from(k);
            std::fs::metadata(&p).ok().filter(|m| m.len() == d.size && mtime_secs(m) == d.mtime).map(|m| {
                size += m.len();
                p
            })
        })
        .collect();
    (files, size)
}

/// What came of sending one file.
struct Stored {
    id: String,
    /// The server made it just now (it didn't have it yet).
    new: bool,
    /// The server has it, and not in its trash.
    safe: bool,
}

fn in_trash(n: usize) -> String {
    crate::i18n::f("{a0} in the server's trash (not backed up: restore them there)", &[("a0", &crate::i18n::items(n))])
}

async fn upload(client: &Client, device_id: &str, f: &Path, size: u64, modified: std::time::SystemTime, sum: &str, visibility: &str) -> Result<Stored> {
    let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let when = rfc3339(modified);
    let big = crate::data::parts::File { path: f, name: &name, size, when: &when, sum, visibility };
    if let Some(v) = crate::data::parts::send(client, big, crate::data::parts::FROM).await? {
        return stored(client, &v, sum, true).await;
    }
    let file = tokio::fs::File::open(f).await?;
    let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::from(file), size).file_name(name.clone());
    let form = reqwest::multipart::Form::new()
        .text("deviceAssetId", format!("{name}-{size}"))
        .text("deviceId", device_id.to_string())
        .text("fileCreatedAt", when.clone())
        .text("fileModifiedAt", when)
        .text("isFavorite", "false")
        .part("assetData", part);
    let form = if visibility.is_empty() { form } else { form.text("visibility", visibility.to_string()) };
    let resp = client.change(client.request(reqwest::Method::POST, "/assets").header("x-immich-checksum", sum).multipart(form)).await?;
    // (With the server's own words: a full quota, say.)
    let resp = Client::check(resp).await?;
    stored(client, &resp.json().await?, sum, false).await
}

/// An answer that can't be read, or that names no photo, is not "backed up". `ask`: "made just now" isn't enough
/// either (a file that went in parts), the server is asked for it by its checksum.
async fn stored(client: &Client, v: &serde_json::Value, sum: &str, ask: bool) -> Result<Stored> {
    let id = v["id"].as_str().unwrap_or_default().to_string();
    if id.is_empty() {
        return Err(crate::api::Said::t("The server's answer wasn't understood. Check the server's address.").into());
    }
    let new = v["status"].as_str() == Some("created");
    // "I have this already" doesn't say where: it may be in the server's trash.
    let safe = if new && !ask {
        true
    } else {
        let check = client.bulk_upload_check(&[("0".into(), sum.to_string())]).await?;
        if ask && check.results.iter().any(|r| r.action == "accept") {
            return Err(crate::api::Said::t("The server doesn't have this file after all. The next backup sends it again.").into());
        }
        check.results.iter().any(|r| r.safely_on_server())
    };
    Ok(Stored { id, new, safe })
}

/// Uploads one file now (a trimmed video), `visibility` with it: a piece of an archived or locked one never shows
/// in the timeline, not even for a moment. Returns its id.
pub async fn upload_file(client: &Client, path: &Path, visibility: &str) -> Result<String> {
    Ok(send_file(client, path, visibility).await?.0.id)
}

async fn send_file(client: &Client, path: &Path, visibility: &str) -> Result<(Stored, u64, i64, String)> {
    let md = tokio::fs::metadata(path).await?;
    let p2 = path.to_path_buf();
    let sum = tokio::task::spawn_blocking(move || sha1_file(&p2)).await??;
    let device_id = format!("immichctrl-linux-{}", glib::host_name());
    let s = upload(client, &device_id, path, md.len(), md.modified().unwrap_or(std::time::SystemTime::now()), &sum, visibility).await?;
    if !s.safe {
        return Err(crate::api::Said(in_trash(1)).into());
    }
    Ok((s, md.len(), mtime_secs(&md), sum))
}

/// Uploads the phone's photos you picked, whatever the backup rules say. Returns their ids on the
/// server, and why the last one that failed did.
pub async fn upload_picked(client: &Client, paths: Vec<PathBuf>) -> (Vec<String>, Option<anyhow::Error>) {
    let (mut ids, mut failed) = (vec![], None);
    for p in paths {
        match send_file(client, &p, "").await {
            Ok((s, size, mtime, sum)) => {
                ids.push(s.id.clone());
                let owner = client.owner.clone();
                let _ = tokio::task::spawn_blocking(move || note(&owner, &p, size, mtime, &sum, &s.id)).await;
            }
            Err(e) => failed = Some(e),
        }
    }
    (ids, failed)
}

/// A photo saved from the server to this phone: it is backed up already. `checksum` is the server's.
/// False when the file isn't what the server has (cut off, or changed on the way).
pub fn saved_from_server(owner: &str, path: &Path, checksum: &str, id: &str) -> Result<bool> {
    let sum = sha1_file(path)?;
    if crate::data::files::checksum_hex(checksum).is_some_and(|s| s != sum) {
        return Ok(false);
    }
    let md = std::fs::metadata(path)?;
    note(owner, path, md.len(), mtime_secs(&md), &sum, id);
    Ok(true)
}

/// This phone's copies of these photos that are still what was backed up: (id, file).
pub fn phone_copies(owner: &str, ids: &[String]) -> Vec<(String, PathBuf)> {
    let want: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
    load_db(owner)
        .files
        .into_iter()
        .filter(|(p, d)| want.contains(d.id.as_str()) && std::fs::metadata(p).is_ok_and(|m| m.len() == d.size && mtime_secs(&m) == d.mtime))
        .map(|(p, d)| (d.id, PathBuf::from(p)))
        .collect()
}

/// What came of removing files from this phone.
#[derive(Default, Debug)]
pub struct Removed {
    pub files: Vec<PathBuf>,
    pub size: u64,
    /// Files left alone: the server doesn't have them (any more), or they changed.
    pub kept: usize,
    /// Why it stopped before the end, or why a file couldn't go.
    pub error: Option<anyhow::Error>,
}

/// Moves copies of backed-up photos to the phone's trash. Every file is read again and the server asked
/// about exactly that content just before: one it doesn't have, or has in its trash, stays.
pub async fn remove_copies(client: &Client, files: Vec<PathBuf>) -> Removed {
    let out = remove_with(client, files, std::sync::Arc::new(|p: &Path| Ok(gio::File::for_path(p).trash(gio::Cancellable::NONE)?))).await;
    let gone: Vec<String> = out.files.iter().map(|p| p.display().to_string()).collect();
    let owner = client.owner.clone();
    let _ = tokio::task::spawn_blocking(move || {
        change_db(&owner, |db| {
            for g in &gone {
                db.files.remove(g);
            }
        })
    })
    .await;
    out
}

type Trash = std::sync::Arc<dyn Fn(&Path) -> Result<()> + Send + Sync>;

async fn remove_with(client: &Client, files: Vec<PathBuf>, trash: Trash) -> Removed {
    let mut out = Removed::default();
    let total = files.len();
    for chunk in files.chunks(50) {
        let mut items = vec![];
        for (i, f) in chunk.iter().enumerate() {
            let f2 = f.clone();
            let read = tokio::task::spawn_blocking(move || -> Result<_> {
                let m = std::fs::metadata(&f2)?;
                Ok((m.len(), mtime_secs(&m), sha1_file(&f2)?))
            })
            .await;
            if let Ok(Ok((size, mtime, sum))) = read {
                items.push((i.to_string(), f.clone(), size, mtime, sum));
            } else {
                out.kept += 1;
            }
        }
        let ask: Vec<(String, String)> = items.iter().map(|x| (x.0.clone(), x.4.clone())).collect();
        let check = match client.bulk_upload_check(&ask).await {
            Ok(c) => c,
            Err(e) => {
                // Not known what the server has: this file and all after it stay.
                out.error = Some(e);
                out.kept = total - out.files.len();
                return out;
            }
        };
        for (key, f, size, mtime, _) in items {
            // Every answer about this file has to say it is there.
            let there = {
                let mut said = check.results.iter().filter(|r| r.id == key).peekable();
                said.peek().is_some() && said.all(|r| r.safely_on_server())
            };
            if !there {
                out.kept += 1;
                continue;
            }
            let (f2, trash) = (f.clone(), trash.clone());
            let done = tokio::task::spawn_blocking(move || -> Result<bool> {
                let m = std::fs::metadata(&f2)?;
                if m.len() != size || mtime_secs(&m) != mtime {
                    return Ok(false);
                }
                trash(&f2)?;
                Ok(true)
            })
            .await;
            match done {
                Ok(Ok(true)) => {
                    out.size += size;
                    out.files.push(f);
                }
                Ok(Ok(false)) | Err(_) => out.kept += 1,
                Ok(Err(e)) => {
                    out.kept += 1;
                    out.error = Some(e);
                }
            }
        }
    }
    out
}

/// Photos that are only on this phone go to the phone's trash (you were asked, and told so).
pub fn trash_local(files: &[PathBuf]) -> (Vec<Moved>, Option<anyhow::Error>) {
    use std::os::unix::fs::MetadataExt;
    let (mut moved, mut failed) = (vec![], None);
    for f in files {
        let was = std::fs::symlink_metadata(f).map(|m| (m.dev(), m.ino())).ok();
        match gio::File::for_path(f).trash(gio::Cancellable::NONE) {
            Ok(()) => moved.push(Moved { from: f.clone(), was, at: None }),
            Err(e) => failed = Some(e.into()),
        }
    }
    let mut trashes: Vec<PathBuf> = vec![];
    for m in &moved {
        for t in trashes_for(&m.from) {
            if !trashes.contains(&t) {
                trashes.push(t);
            }
        }
    }
    find_moved(&mut moved, &trashes);
    (moved, failed)
}

/// A file that went to the phone's trash, and where it is there (when that was found).
#[derive(Clone, Debug)]
pub struct Moved {
    from: PathBuf,
    /// Its number on its disk, which stays when it is moved.
    was: Option<(u64, u64)>,
    at: Option<PathBuf>,
}

/// The trash folders a file can go to: the home folder's, or one at the top of the memory card it is on.
fn trashes_for(f: &Path) -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let mut v = vec![glib::user_data_dir().join("Trash")];
    if let Ok(uid) = std::fs::metadata("/proc/self").map(|m| m.uid()) {
        for d in f.ancestors().skip(1) {
            v.push(d.join(".Trash").join(uid.to_string()));
            v.push(d.join(format!(".Trash-{uid}")));
        }
    }
    v
}

fn find_moved(moved: &mut [Moved], trashes: &[PathBuf]) {
    use std::os::unix::fs::MetadataExt;
    for e in trashes.iter().filter_map(|t| std::fs::read_dir(t.join("files")).ok()).flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if let Some(f) = moved.iter_mut().find(|f| f.was == Some((m.dev(), m.ino()))) {
            f.at = Some(e.path());
        }
    }
}

/// Puts files back from the phone's trash where they were; never over a file that is there now. How many are back.
pub fn untrash(moved: &[Moved]) -> usize {
    use std::os::unix::fs::MetadataExt;
    let mut n = 0;
    for m in moved {
        let Some(at) = &m.at else { continue };
        // Still that file: the trash may have been emptied and used again.
        if std::fs::symlink_metadata(at).map(|x| (x.dev(), x.ino())).ok() != m.was {
            continue;
        }
        let to = gio::File::for_path(&m.from);
        if gio::File::for_path(at).move_(&to, gio::FileCopyFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE, None).is_err() {
            continue;
        }
        n += 1;
        // The trash's own note about it.
        if let (Some(t), Some(name)) = (at.parent().and_then(Path::parent), at.file_name()) {
            let _ = std::fs::remove_file(t.join("info").join(format!("{}.trashinfo", name.to_string_lossy())));
        }
    }
    n
}

async fn read_db(client: &Client) -> Result<Db> {
    let owner = client.owner.clone();
    Ok(tokio::task::spawn_blocking(move || load_db(&owner)).await?)
}

/// Asks the server about files backed up by a version that didn't note their ids (only what was noted
/// already is sent: the checksums). A list of which it isn't sure whose it is ([adopt_old]) is asked
/// about whole, and what this server doesn't have leaves it: it is backed up like any new file.
async fn fill_ids(client: &Client) -> Result<()> {
    let db = read_db(client).await?;
    let unsure = db.unsure;
    let ask: Vec<(String, String)> = db.files.into_iter().filter(|(_, d)| (unsure || d.id.is_empty()) && !d.checksum.is_empty()).map(|(p, d)| (p, d.checksum)).collect();
    if ask.is_empty() && !unsure {
        return Ok(());
    }
    let mut found: HashMap<String, String> = HashMap::new();
    for chunk in ask.chunks(500) {
        found.extend(client.bulk_upload_check(chunk).await?.results.into_iter().filter(|r| r.safely_on_server()).map(|r| (r.id.clone(), r.asset_id.unwrap_or_default())));
    }
    let owner = client.owner.clone();
    tokio::task::spawn_blocking(move || change_db(&owner, |db| merge_ids(db, unsure, found))).await?;
    Ok(())
}

fn merge_ids(db: &mut Db, unsure: bool, mut found: HashMap<String, String>) {
    if unsure {
        db.files.retain(|p, _| found.contains_key(p));
        db.unsure = false;
    }
    for (p, d) in &mut db.files {
        if let Some(id) = found.remove(p) {
            d.id = id;
        }
    }
}

/// Every phone file that's backed up (or found on the server), for "On this device".
pub fn backed_up_paths(owner: &str) -> std::collections::HashSet<String> {
    load_db(owner).files.into_keys().collect()
}

/// The same, each with its photo's id on the server (empty when that isn't known).
pub fn backed_up_ids(owner: &str) -> HashMap<String, String> {
    load_db(owner).files.into_iter().map(|(p, d)| (p, d.id)).collect()
}

/// The photos and videos in `dir` and its subfolders.
pub fn media_in(dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    scan(dir, &mut v, &mut vec![]);
    v.sort();
    v.reverse();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::BulkCheckResult;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("immichctrl-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[tokio::test]
    async fn an_old_list_is_checked_with_the_account_it_goes_to() {
        let _turn = crate::data::kept::TURN.lock().await;
        use crate::api::fake::{serve, Answer};
        let owner = kept::mark("backup-test");
        kept::open(&owner);
        let d = |sum: &str, id: &str| Done { size: 1, mtime: 1, checksum: sum.into(), id: id.into() };
        change_db(&owner, |db| {
            db.unsure = true;
            db.files = HashMap::from([("/p/here.jpg".into(), d("s1", "old-1")), ("/p/other-server.jpg".into(), d("s2", "old-2"))]);
        });
        let with = |answer: fn(&str, &str, &str) -> Answer| {
            let mut c = serve(answer).client;
            c.owner = owner.as_str().into();
            c
        };
        // Cut off: nothing is decided.
        assert!(fill_ids(&with(|_, _, _| Answer::Cut(b"{\"results\":[".to_vec()))).await.is_err());
        assert!(load_db(&owner).unsure && load_db(&owner).files.len() == 2);
        let c = with(|_, _, _| Answer::Json(200, r#"{"results":[{"id":"/p/here.jpg","action":"reject","reason":"duplicate","assetId":"new-1"},{"id":"/p/other-server.jpg","action":"accept"}]}"#.into()));
        fill_ids(&c).await.unwrap();
        let db = load_db(&owner);
        assert!(!db.unsure && db.files.len() == 1 && db.files["/p/here.jpg"].id == "new-1");
        // Another account has its own list, and after signing out nothing is noted any more.
        assert!(backed_up_paths(&kept::mark("backup-test-2")).is_empty());
        kept::forget(&owner);
        note(&owner, Path::new("/p/late.jpg"), 1, 1, "s3", "x");
        assert!(backed_up_paths(&owner).is_empty() && !kept::data(&owner).exists());
    }

    #[tokio::test]
    async fn a_damaged_list_frees_nothing_and_is_asked_about_again() {
        let _turn = crate::data::kept::TURN.lock().await;
        use crate::api::fake::{serve, Answer};
        let owner = kept::mark("damaged-test");
        kept::open(&owner);
        let file = kept::data(&owner).join(DB);
        let mut c = serve(|_, _, _| Answer::Json(200, r#"{"results":[]}"#.into())).client;
        c.owner = owner.as_str().into();
        let row = r#""/p/a.jpg":{"size":1,"mtime":1,"checksum":"s1","id":"i1"}"#;
        // Cut off, empty, not JSON, one bad row.
        for (text, rows) in [(format!("{{\"files\":{{{row},\"/p/b"), 0), (String::new(), 0), ("\0\0".into(), 0), (format!("{{\"files\":{{{row},\"/p/b.jpg\":{{\"size\":\"x\"}}}}}}"), 1)] {
            std::fs::write(&file, &text).unwrap();
            let db = load_db(&owner);
            assert!(db.unsure && db.files.len() == rows && !list_complete(&owner), "{text}");
            assert!(crate::intact::take_notice(&kept::data(&owner)));
            // Nothing is offered, before and after a new row was noted.
            let e = plan_free_up(&c, FreeUp::default(), 1 << 40, |_, _| {}).await.unwrap_err();
            assert_eq!(e.to_string(), crate::i18n::t(LIST_LOST));
            note(&owner, Path::new("/p/new.jpg"), 1, 1, "s9", "i9");
            assert!(load_db(&owner).unsure && load_db(&owner).files.len() == rows + 1);
            assert!(plan_free_up(&c, FreeUp::default(), 1 << 40, |_, _| {}).await.is_err());
            // "Check everything again": from then on the list is whole.
            forget_all(&owner);
            assert!(list_complete(&owner) && !load_db(&owner).unsure);
            assert!(plan_free_up(&c, FreeUp::default(), 1 << 40, |_, _| {}).await.unwrap().files.is_empty());
        }
        // One that can't be opened is left as it is.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(!list_complete(&owner));
        note(&owner, Path::new("/p/new.jpg"), 1, 1, "s9", "i9");
        assert!(file.is_dir());
        kept::forget(&owner);
    }

    /// A photo changed in its place: a new one on the server, and on top of the first only when it is the same photo.
    #[tokio::test]
    async fn an_edited_photo_goes_on_top_of_the_first() {
        let _turn = crate::data::kept::TURN.lock().await;
        use crate::api::fake::{serve, Answer};
        let dir = std::env::temp_dir().join(format!("immichctrl-edited-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.jpg");
        std::fs::write(&file, crate::data::files::tests::taken_at("2024:05:01 12:30:00", true)).unwrap();
        for (on, old, stacked) in [
            (true, r#""originalFileName":"a.jpg","localDateTime":"2024-05-01T12:30:00.123Z""#, true),
            (false, r#""originalFileName":"a.jpg","localDateTime":"2024-05-01T12:30:00.123Z""#, false),
            // Another photo that had this name before, one in the trash.
            (true, r#""originalFileName":"a.jpg","localDateTime":"2024-05-02T12:30:00.000Z""#, false),
            (true, r#""originalFileName":"b.jpg","localDateTime":"2024-05-01T12:30:00.000Z""#, false),
            (true, r#""originalFileName":"a.jpg","localDateTime":"2024-05-01T12:30:00.000Z","isTrashed":true"#, false),
        ] {
            let owner = kept::mark("edited-test");
            kept::open(&owner);
            note(&owner, &file, 1, 1, "before", "old-1");
            let key = file.display().to_string();
            let mut f = serve(move |m, p, _| match p {
                "/api/assets/bulk-upload-check" => Answer::Json(200, serde_json::json!({"results": [{"id": key, "action": "accept"}]}).to_string()),
                "/api/assets" if m == "POST" => Answer::Json(201, r#"{"id":"new-1","status":"created"}"#.into()),
                "/api/assets/old-1" => Answer::Json(200, format!(r#"{{"id":"old-1",{old}}}"#)),
                "/api/stacks" => Answer::Json(201, r#"{"id":"s","primaryAssetId":"new-1","assets":[]}"#.into()),
                _ => Answer::Json(404, "{}".into()),
            });
            f.client.owner = owner.as_str().into();
            let p = prefs::Prefs { backup_folders: vec![dir.display().to_string()], stack_edited: on, ..Default::default() };
            let (tx, _rx) = async_channel::unbounded();
            let mut st = Status::default();
            go(&f.client, &p, &tx, &mut st, &mut Default::default(), &mut Default::default()).await.unwrap();
            assert_eq!((st.uploaded, load_db(&owner).files[&file.display().to_string()].id.as_str()), (1, "new-1"));
            let asked = f.asked.lock().unwrap().join("|");
            assert_eq!(asked.contains("/api/stacks"), stacked, "{asked}");
            if stacked {
                assert!(asked.contains(r#"["new-1","old-1"]"#), "{asked}");
            }
            kept::forget(&owner);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_come_back_from_the_phones_trash_and_never_over_another() {
        use std::os::unix::fs::MetadataExt;
        let d = std::env::temp_dir().join(format!("immichctrl-untrash-{}", std::process::id()));
        let t = d.join("Trash");
        for x in ["files", "info"] {
            std::fs::create_dir_all(t.join(x)).unwrap();
        }
        let mut moved = vec![];
        for n in ["a.jpg", "b.jpg", "c.jpg"] {
            let from = d.join(n);
            std::fs::write(&from, n).unwrap();
            let m = std::fs::metadata(&from).unwrap();
            // As the phone's trash does it, with another name.
            std::fs::rename(&from, t.join("files").join(format!("2-{n}"))).unwrap();
            std::fs::write(t.join("info").join(format!("2-{n}.trashinfo")), "x").unwrap();
            moved.push(Moved { from, was: Some((m.dev(), m.ino())), at: None });
        }
        std::fs::write(t.join("files/a.jpg"), "another a").unwrap();
        find_moved(&mut moved, &[d.join("none"), t.clone()]);
        assert!(moved.iter().all(|m| m.at.is_some()));
        // A new b by now; c went out of the trash for good.
        std::fs::write(d.join("b.jpg"), "new b").unwrap();
        std::fs::rename(t.join("files/2-c.jpg"), d.join("elsewhere")).unwrap();
        assert_eq!(untrash(&moved), 1);
        assert_eq!(std::fs::read(d.join("a.jpg")).unwrap(), b"a.jpg");
        assert_eq!(std::fs::read(d.join("b.jpg")).unwrap(), b"new b");
        assert!(!t.join("info/2-a.jpg.trashinfo").exists() && t.join("info/2-b.jpg.trashinfo").exists() && t.join("files/a.jpg").exists() && t.join("files/2-b.jpg").exists());
        assert_eq!(untrash(&moved), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn backup_is_for_the_account_it_was_turned_on_for() {
        let mut p = prefs::Prefs { backup_enabled: true, backup_account: "a1".into(), ..Default::default() };
        assert!(p.backs_up("a1") && !p.backs_up("b2") && !p.backs_up(""));
        p.backup_enabled = false;
        assert!(!p.backs_up("a1"));
    }

    #[test]
    fn what_a_run_uploads() {
        let mut p = prefs::Prefs::default();
        p.backup_max_video_mb = 0;
        p.backup_videos_wifi_only = false;
        p.backup_since = String::new();
        let done = Done { size: 100, mtime: 5000, checksum: "x".into(), id: String::new() };
        // New: yes. Backed up and unchanged: no. Changed in size or time: again.
        assert!(wanted(None, 100, 5000, false, &p, false, 0));
        assert!(!wanted(Some(&done), 100, 5000, false, &p, false, 0));
        assert!(wanted(Some(&done), 101, 5000, false, &p, false, 0));
        assert!(wanted(Some(&done), 100, 5001, false, &p, false, 0));
        // Videos over the size limit wait; photos of any size go.
        p.backup_max_video_mb = 1;
        assert!(!wanted(None, 1024 * 1024 + 1, 5000, true, &p, true, 0));
        assert!(wanted(None, 1024 * 1024, 5000, true, &p, true, 0));
        assert!(wanted(None, 50 * 1024 * 1024, 5000, false, &p, true, 0));
        // Videos only on Wi-Fi.
        p.backup_max_video_mb = 0;
        p.backup_videos_wifi_only = true;
        assert!(!wanted(None, 10, 5000, true, &p, false, 0));
        assert!(wanted(None, 10, 5000, true, &p, true, 0));
        assert!(wanted(None, 10, 5000, false, &p, false, 0));
        // "Only from this day on": the day itself counts, the evening before doesn't.
        let since = since_secs("2026-10-11");
        assert_eq!(since, 1_791_676_800);
        assert!(wanted(None, 10, since, false, &p, false, since));
        assert!(!wanted(None, 10, since - 1, false, &p, false, since));
        assert_eq!((since_secs(""), since_secs("not a date")), (0, 0));
    }

    #[test]
    fn only_what_the_server_has_counts_as_backed_up() {
        let r = |action: &str, reason: Option<&str>, id: Option<&str>, trashed: bool| BulkCheckResult { id: "/p/a.jpg".into(), action: action.into(), asset_id: id.map(String::from), reason: reason.map(String::from), is_trashed: trashed };
        assert!(r("reject", Some("duplicate"), Some("abc"), false).safely_on_server());
        // To be uploaded: not there yet.
        assert!(!r("accept", None, None, false).safely_on_server());
        // Refused because the server doesn't take the format: not there at all.
        assert!(!r("reject", Some("unsupported-format"), None, false).safely_on_server());
        // There, but in the server's trash: it will be gone.
        assert!(!r("reject", Some("duplicate"), Some("abc"), true).safely_on_server());
        assert!(!r("reject", Some("duplicate"), None, false).safely_on_server());
        assert!(!r("reject", None, Some("abc"), false).safely_on_server());
        // As the server sends it.
        let v: crate::api::models::BulkCheck = serde_json::from_str(r#"{"results":[{"id":"/p/a.jpg","action":"reject","reason":"duplicate","assetId":"abc","isTrashed":true},{"id":"/p/b.jpg","action":"reject","reason":"duplicate","assetId":"abd"}]}"#).unwrap();
        assert_eq!(v.results.iter().map(|x| x.safely_on_server()).collect::<Vec<_>>(), [false, true]);
    }

    #[test]
    fn free_up_space_takes_only_untouched_backed_up_files() {
        let d = dir("free");
        let file = |name: &str, bytes: &[u8]| {
            let p = d.join(name);
            std::fs::write(&p, bytes).unwrap();
            let m = std::fs::metadata(&p).unwrap();
            (p.display().to_string(), m.len(), mtime_secs(&m))
        };
        let (same, s1, t1) = file("same.jpg", b"0123456789");
        let (resized, s2, t2) = file("resized.jpg", b"01234");
        let (touched, s3, t3) = file("touched.jpg", b"abcdef");
        let (never, ..) = file("never.jpg", b"zzz");
        let mut db = Db::default();
        db.files.insert(same.clone(), Done { size: s1, mtime: t1, checksum: String::new(), id: String::new() });
        // Backed up when it was larger, and edited (same size) after its backup.
        db.files.insert(resized, Done { size: s2 + 7, mtime: t2, checksum: String::new(), id: String::new() });
        db.files.insert(touched, Done { size: s3, mtime: t3 - 60, checksum: String::new(), id: String::new() });
        db.files.insert(d.join("gone.jpg").display().to_string(), Done { size: 4, mtime: 1, checksum: String::new(), id: String::new() });
        let (files, size) = freeable_in(&db);
        assert_eq!(files, [PathBuf::from(&same)]);
        assert_eq!(size, 10);
        assert!(!files.contains(&PathBuf::from(never)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scanning_folders() {
        let d = dir("scan");
        std::fs::create_dir_all(d.join("Trip/.thumbnails")).unwrap();
        for f in ["a.JPG", "b.heic", "clip.MP4", "notes.txt", ".hidden.jpg", "Trip/c.png", "Trip/.thumbnails/t.jpg", "noext"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        let mut out = vec![];
        scan(&d, &mut out, &mut vec![]);
        let mut names: Vec<String> = out.iter().map(|p| p.strip_prefix(&d).unwrap().display().to_string()).collect();
        names.sort();
        assert_eq!(names, ["Trip/c.png", "a.JPG", "b.heic", "clip.MP4"]);
        assert!(is_video(Path::new("x/clip.MP4")) && !is_video(Path::new("x/a.JPG")));
        let mut shut = vec![];
        scan(&d.join("missing"), &mut out, &mut shut);
        assert_eq!(shut.len(), 1);
        assert_eq!(out.len(), 4);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_photos_tab_says_what_failed() {
        let s = |failed, for_wifi, error: Option<&str>, folder: Option<&str>| Status { failed, for_wifi, total: 9, error: error.map(Into::into), folder: folder.map(Into::into), last_run: Some("12:00".into()), ..Default::default() };
        assert_eq!(s(0, 0, None, None).badge(true), (Badge::On, "Backup is on".into()));
        assert_eq!(s(2, 0, Some("x"), None).badge(true), (Badge::Problem, "2 couldn't be uploaded".into()));
        // A backup that found no server, one that was cut off, a folder that can't be opened.
        assert_eq!(s(0, 0, Some("x"), None).badge(true), (Badge::Problem, "Backup isn't complete".into()));
        assert_eq!(s(0, 0, None, Some("x")).badge(true).0, Badge::Problem);
        // Waiting for Wi-Fi is as it was asked to be. Off is off, whatever came of the last one.
        assert_eq!(s(0, 3, None, None).badge(true).0, Badge::On);
        assert_eq!(s(2, 0, Some("x"), None).badge(false), (Badge::Off, "Backup is off".into()));
        assert_eq!(Status { running: true, ..s(2, 0, None, None) }.badge(true).0, Badge::Running);
        assert_eq!(Status::default().badge(true).0, Badge::On);
    }

    #[tokio::test]
    async fn a_count_from_before_the_end_of_a_backup_is_not_told_after_it() {
        let s = |failed, uploaded, running| Status { failed, uploaded, running, owner: "me".into(), ..Default::default() };
        publish(s(0, 0, true));
        // It ends while the disk is read: what was read then is all it still had to do.
        let n = std::cell::Cell::new(0);
        let got = newest("me", async || {
            n.set(n.get() + 1);
            if n.get() == 1 {
                publish(s(1, 479, false));
                return s(480, 0, false);
            }
            s(1, 0, false)
        })
        .await;
        assert_eq!((got.failed, got.uploaded, n.get()), (1, 479, 2));
        // Nothing told meanwhile: read once. A running one is told as it is.
        assert_eq!(newest("me", async || s(3, 0, false)).await.failed, 3);
        publish(s(0, 5, true));
        assert!(newest("me", async || s(3, 0, false)).await.running);
    }

    use crate::api::fake::{serve, Answer};

    /// Files with contents of their own, and a "trash" that notes what went into it.
    fn three(name: &str) -> (PathBuf, Vec<PathBuf>, Trash, std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>>) {
        let d = dir(name);
        let files: Vec<PathBuf> = (0..3).map(|i| d.join(format!("p{i}.jpg"))).collect();
        for (i, f) in files.iter().enumerate() {
            std::fs::write(f, format!("photo {i}")).unwrap();
        }
        let bin: std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>> = Default::default();
        let b = bin.clone();
        (d, files, std::sync::Arc::new(move |p: &Path| { b.lock().unwrap().push(p.to_path_buf()); Ok(()) }), bin)
    }

    fn has(id: u8) -> String {
        format!(r#"{{"id":"{id}","action":"reject","reason":"duplicate","assetId":"x{id}","isTrashed":false}}"#)
    }

    #[tokio::test]
    async fn only_what_the_server_has_leaves_the_phone() {
        let (d, files, trash, bin) = three("rm1");
        // 0: has it. 1: in the server's trash. 2: doesn't have it.
        let f = serve(|_, _, _| Answer::Json(200, format!(r#"{{"results":[{},{{"id":"1","action":"reject","reason":"duplicate","assetId":"y","isTrashed":true}},{{"id":"2","action":"accept"}}]}}"#, has(0))));
        let r = remove_with(&f.client, files.clone(), trash).await;
        assert_eq!((r.files.len(), r.kept), (1, 2));
        assert_eq!(*bin.lock().unwrap(), vec![files[0].clone()]);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Three files as they were backed up, taken 10 days ago.
    fn noted(files: &[PathBuf]) -> Db {
        let mut db = Db::default();
        for (i, f) in files.iter().enumerate() {
            let m = std::fs::metadata(f).unwrap();
            db.files.insert(f.display().to_string(), Done { size: m.len(), mtime: mtime_secs(&m), checksum: format!("s{i}"), id: format!("x{i}") });
        }
        db
    }

    /// The server has all three; x1 is a favourite.
    fn has_all(files: &[PathBuf]) -> crate::api::fake::Fake {
        let all: Vec<String> = files.iter().enumerate().map(|(i, f)| format!(r#"{{"id":"{}","action":"reject","reason":"duplicate","assetId":"x{i}","isTrashed":false}}"#, f.display())).collect();
        serve(move |_, p, _| {
            Answer::Json(200, if p.contains("/buckets") { r#"[{"timeBucket":"2026-10-01","count":1}]"#.into() } else if p.contains("/bucket?") { r#"{"id":["x1"],"isImage":[true]}"#.into() } else { format!(r#"{{"results":[{}]}}"#, all.join(",")) })
        })
    }

    #[tokio::test]
    async fn free_up_keeps_what_was_asked_to_stay() {
        let (d, files, ..) = three("plan1");
        let (f, db) = (has_all(&files), noted(&files));
        let now = db.files.values().next().unwrap().mtime + 10 * 86_400;
        let plan = |o: FreeUp| { let (c, db) = (f.client.clone(), &db); async move { plan_from(&c, db, o, now, |_, _| {}).await.unwrap().files.len() } };
        assert_eq!(plan(FreeUp::default()).await, 3);
        assert_eq!(plan(FreeUp { keep_favourites: true, ..Default::default() }).await, 2);
        assert_eq!(plan(FreeUp { days: Some(30), ..Default::default() }).await, 0);
        assert_eq!(plan(FreeUp { days: Some(5), ..Default::default() }).await, 3);
        assert_eq!(plan(FreeUp { keep_photos: true, ..Default::default() }).await, 0);
        assert_eq!(plan(FreeUp { keep_folders: [folder_of(&files[0])].into(), ..Default::default() }).await, 0);
        std::fs::write(&files[2], "edited since the backup").unwrap();
        assert_eq!(plan(FreeUp::default()).await, 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn free_up_offers_nothing_when_the_server_cannot_say() {
        let (d, files, ..) = three("plan2");
        let db = noted(&files);
        for how in 0..3 {
            let f = serve(move |_, p, _| match how {
                // The favourites don't come: nothing is offered, or a favourite could go.
                0 if p.contains("bucket") => Answer::Json(500, "{}".into()),
                1 => Answer::HangUp,
                2 if p.contains("check") => Answer::Cut(br#"{"results":["#.to_vec()),
                _ => Answer::Json(200, "[]".into()),
            });
            assert!(plan_from(&f.client, &db, FreeUp { keep_favourites: true, ..Default::default() }, i64::MAX, |_, _| {}).await.is_err(), "case {how}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn half_an_answer_keeps_the_rest() {
        let (d, files, trash, bin) = three("rm2");
        let f = serve(|_, _, _| Answer::Json(200, format!(r#"{{"results":[{}]}}"#, has(1))));
        let r = remove_with(&f.client, files.clone(), trash).await;
        assert_eq!(*bin.lock().unwrap(), vec![files[1].clone()]);
        assert_eq!(r.kept, 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_server_that_refuses_or_hangs_up_keeps_everything() {
        for how in 0..4 {
            let (d, files, trash, bin) = three("rm3");
            let f = serve(move |_, _, _| match how {
                0 => Answer::Json(500, "{}".into()),
                1 => Answer::HangUp,
                2 => Answer::Cut(br#"{"results":["#.to_vec()),
                _ => Answer::Json(200, "<html>sign in</html>".into()),
            });
            let r = remove_with(&f.client, files, trash).await;
            assert!(r.error.is_some() && r.files.is_empty() && bin.lock().unwrap().is_empty(), "case {how}");
            assert_eq!(r.kept, 3);
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[tokio::test]
    async fn a_photo_changed_meanwhile_stays() {
        let (d, files, trash, bin) = three("rm4");
        let hit = files[0].clone();
        let f = serve(move |_, _, _| {
            std::fs::write(&hit, "edited just now, and longer").unwrap();
            Answer::Json(200, format!(r#"{{"results":[{},{},{}]}}"#, has(0), has(1), has(2)))
        });
        let r = remove_with(&f.client, files.clone(), trash).await;
        assert_eq!(r.kept, 1);
        assert!(!bin.lock().unwrap().contains(&files[0]));
        let _ = std::fs::remove_dir_all(d);
    }

    /// It answers "created", but holds only half of the photo: what it has is asked by content, so the phone's
    /// copy stays. The same photo kept whole may go.
    #[tokio::test]
    async fn half_an_upload_that_was_called_a_success_keeps_the_photo() {
        for (kept, goes) in [("half of ", 0), ("half of a photo", 1)] {
            let d = dir("up3");
            let p = d.join("a.jpg");
            std::fs::write(&p, "half of a photo").unwrap();
            let has: String = sha1::Sha1::digest(kept.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            let f = serve(move |_, path, body| {
                let a = if !path.contains("bulk-upload-check") {
                    assert!(body.contains("name=\"visibility\"\r\n\r\narchive\r\n"));
                    r#"{"id":"x","status":"created"}"#
                } else if body.contains(&has) {
                    r#"{"results":[{"id":"0","action":"reject","reason":"duplicate","assetId":"x","isTrashed":false}]}"#
                } else {
                    r#"{"results":[{"id":"0","action":"accept"}]}"#
                };
                Answer::Json(200, a.into())
            });
            assert!(send_file(&f.client, &p, "archive").await.unwrap().0.safe);
            let bin: std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>> = Default::default();
            let b = bin.clone();
            let r = remove_with(&f.client, vec![p.clone()], std::sync::Arc::new(move |p: &Path| { b.lock().unwrap().push(p.to_path_buf()); Ok(()) })).await;
            assert_eq!((r.files.len(), r.kept, bin.lock().unwrap().len()), (goes, 1 - goes, goes), "{kept}");
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// a.jpg goes through; the others end as their names say.
    fn run_server(dir: &Path) -> crate::api::fake::Fake {
        use crate::api::fake::{serve, Answer};
        let dir = dir.display().to_string();
        serve(move |_, path, body| match path {
            _ if path.ends_with("/assets/bulk-upload-check") => {
                let row = |n: &str| {
                    let rest = match n {
                        "bin" => r#""action":"reject","reason":"duplicate","assetId":"t1","isTrashed":true"#,
                        "odd" => r#""action":"reject","reason":"unsupported-format""#,
                        _ => r#""action":"accept""#,
                    };
                    format!("{{\"id\":\"{dir}/{n}.jpg\",{rest}}}")
                };
                Answer::Json(200, format!("{{\"results\":[{}]}}", ["a", "full", "bin", "odd"].iter().filter(|n| body.contains(&format!("/{n}.jpg"))).map(|n| row(n)).collect::<Vec<_>>().join(",")))
            }
            _ if body.contains("full.jpg") => Answer::Json(400, r#"{"message":"Quota has been exceeded!"}"#.into()),
            _ => Answer::Json(201, r#"{"id":"n1","status":"created"}"#.into()),
        })
    }

    async fn run_with(owner: &str, dir: &Path, names: &[&str], change: impl FnOnce(&mut Client, &mut prefs::Prefs)) -> ((usize, bool), Status) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        for n in names {
            std::fs::write(dir.join(format!("{n}.jpg")), n).unwrap();
        }
        let mut c = run_server(dir).client;
        c.owner = owner.into();
        let mut p = prefs::Prefs { backup_folders: vec![dir.display().to_string()], album_sync: false, backup_since: String::new(), ..Default::default() };
        change(&mut c, &mut p);
        let (tx, _rx) = async_channel::unbounded();
        (run(c, p, tx).await, known(owner))
    }

    #[tokio::test]
    async fn a_photo_the_server_no_longer_has_isnt_missing_in_its_album() {
        use crate::api::fake::{serve, Answer};
        let _turn = crate::data::kept::TURN.lock().await;
        let owner = kept::mark("run-reorganise");
        let d = std::env::temp_dir().join(format!("immichctrl-reorganise-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (left, over) in [("", true), ("duplicate", true), ("unknown", false)] {
            kept::forget(&owner);
            kept::open(&owner);
            let row = move |id: &str, e: &str| if e.is_empty() { format!(r#"{{"id":"{id}","success":true}}"#) } else { format!(r#"{{"id":"{id}","success":false,"error":"{e}"}}"#) };
            let mut c = serve(move |method, path, _| match path {
                _ if path.ends_with("/users/me") => Answer::Json(200, r#"{"id":"me"}"#.into()),
                _ if path.ends_with("/al/assets") => Answer::Json(200, format!("[{},{}]", row("good", left), row("gone", "no_permission"))),
                _ if path.contains("/albums") && method == "POST" => Answer::Json(201, r#"{"id":"al"}"#.into()),
                _ => Answer::Json(200, "[]".into()),
            })
            .client;
            c.owner = owner.as_str().into();
            change_db(&owner, |db| {
                for id in ["good", "gone"] {
                    let f = d.join(format!("{id}.jpg"));
                    std::fs::write(&f, id).unwrap();
                    db.files.insert(f.display().to_string(), Done { size: 4, mtime: 1, checksum: id.into(), id: id.into() });
                }
            });
            save_last(&owner, &Last { at: 1, albums: Some("x".into()), ..Default::default() });
            let r = reorganise(&c).await;
            assert_eq!((r.is_ok(), known(&owner).albums.is_none()), (over, over), "{left} {r:?}");
        }
        kept::forget(&owner);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Safe on the server but not in their album: said beside the backup, not as a photo that is missing.
    #[tokio::test]
    async fn photos_that_didnt_get_into_their_album_are_said() {
        let _turn = crate::data::kept::TURN.lock().await;
        let owner = kept::mark("run-albums");
        let d = std::env::temp_dir().join(format!("immichctrl-run-albums-{}", std::process::id()));
        kept::forget(&owner);
        kept::open(&owner);
        // (The stand-in has no albums, so this step fails.)
        let (r, st) = run_with(&owner, &d, &["a"], |_, p| p.album_sync = true).await;
        assert_eq!((r, st.failed, st.error.is_none(), st.part()), ((1, false), 0, true, 1.0));
        assert!(st.albums.is_some() && st.text().contains("Reorganise into albums") && st.badge(true).0 == Badge::On);
        // Still said by a check with nothing to do, and gone once album sync is off.
        let mut p = prefs::Prefs { backup_folders: vec![d.display().to_string()], album_sync: true, backup_since: String::new(), ..Default::default() };
        let mut c = run_server(&d).client;
        c.owner = owner.as_str().into();
        run(c.clone(), p.clone(), async_channel::unbounded().0).await;
        assert!(known(&owner).albums.is_some());
        p.album_sync = false;
        run(c, p, async_channel::unbounded().0).await;
        assert!(known(&owner).albums.is_none());
        kept::forget(&owner);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn what_couldnt_be_backed_up_is_said_until_it_is() {
        let _turn = crate::data::kept::TURN.lock().await;
        let owner = kept::mark("run-test");
        kept::forget(&owner);
        kept::open(&owner);
        let d = std::env::temp_dir().join(format!("immichctrl-run-{}", std::process::id()));
        assert_eq!(known(&owner).text(), "Idle");
        // Each way one photo can fail beside one that goes through: a full server, its trash, an odd file.
        for (n, why) in [("full", "full.jpg: Quota has been exceeded!".to_string()), ("bin", in_trash(1)), ("odd", "odd.jpg: The server doesn't take this file.".to_string())] {
            kept::forget(&owner);
            kept::open(&owner);
            let (r, st) = run_with(&owner, &d, &["a", n], |_, _| ()).await;
            assert_eq!((r, st.failed, st.error.as_deref()), ((1, true), 1, Some(why.as_str())), "{n}");
            assert!(st.text().contains(" · 1 couldn't be uploaded\nProblem: ") && st.part() < 1.0);
            assert_eq!(load_db(&owner).files.len(), 1);
            // The next check says it again on the page, but not in a notification.
            let (r, st) = run_with(&owner, &d, &["a", n], |_, _| ()).await;
            assert_eq!((r.1, st.failed), (false, 1), "{n}");
            // Put on the server in another way since: said no more.
            let f = d.join(format!("{n}.jpg"));
            let md = std::fs::metadata(&f).unwrap();
            note(&owner, &f, md.len(), mtime_secs(&md), "s", "i");
            let st = known(&owner);
            assert!(st.failed == 0 && st.error.is_none() && st.part() == 1.0);
        }
        // No server: nothing goes, all is counted, and no notification.
        kept::forget(&owner);
        kept::open(&owner);
        let gone = |c: &mut Client, _: &mut prefs::Prefs| c.base = "http://127.0.0.1:9/api".into();
        let (r, st) = run_with(&owner, &d, &["a", "b"], gone).await;
        assert_eq!((r, st.failed, st.part()), ((0, false), 2, 0.0));
        assert!(st.error.is_some() && st.text().contains("2 couldn't be uploaded"));
        // A folder that was chosen and isn't there; a phone without a Videos folder is fine.
        kept::forget(&owner);
        kept::open(&owner);
        let (r, st) = run_with(&owner, &d, &["a"], |_, p| p.backup_folders.push("/nowhere/card".into())).await;
        assert!(r == (1, false) && st.failed == 0 && st.folder.as_deref().is_some_and(|e| e.starts_with("/nowhere/card: ")) && st.part() == 0.0);
        // It is still said when the file that failed beside it got there another way.
        let (_, st) = run_with(&owner, &d, &["a", "full"], |_, p| p.backup_folders.push("/nowhere/card".into())).await;
        assert!(st.failed == 1 && st.error.is_some() && st.folder.is_some() && st.text().matches("Problem: ").count() == 2);
        let f = d.join("full.jpg");
        let md = std::fs::metadata(&f).unwrap();
        note(&owner, &f, md.len(), mtime_secs(&md), "s", "i");
        let st = known(&owner);
        assert!(st.failed == 0 && st.error.is_none() && st.folder.is_some() && st.part() == 0.0);
        // Videos that wait for Wi-Fi: said, apart from what failed. The note is what a run on mobile data leaves.
        let clip = d.join("clip.mp4");
        std::fs::write(&clip, "clip").unwrap();
        save_last(&owner, &Last { at: 1, total: 2, for_wifi: [clip.display().to_string()].into(), ..Default::default() });
        let st = known(&owner);
        assert!(st.failed == 0 && st.for_wifi == 1 && st.part() == 0.5 && st.text().ends_with(" · 1 waits for Wi-Fi"), "{}", st.text());
        // A note that can't be written (its place is taken) counts all the same, over the older good one.
        kept::forget(&owner);
        kept::open(&owner);
        run_with(&owner, &d, &["a"], |_, _| ()).await;
        assert_eq!(known(&owner).part(), 1.0);
        let at = kept::data(&owner).join(LAST);
        std::fs::remove_file(&at).unwrap();
        std::fs::create_dir_all(at.join("x")).unwrap();
        assert_eq!(known(&owner).error, cut_off());
        let (_, st) = run_with(&owner, &d, &["a", "full"], |_, _| ()).await;
        assert!(st.failed == 1 && st.part() < 1.0 && st.error.as_deref().is_some_and(|e| e.starts_with("full.jpg: ")));
        std::fs::remove_dir_all(&at).unwrap();
        run_with(&owner, &d, &["a"], |_, _| ()).await;
        assert!(UNSAVED.lock().unwrap().get(&owner).is_none() && at.is_file());
        // Cut off halfway: what it had to do counts, less what was noted.
        std::fs::write(d.join("late.jpg"), "late").unwrap();
        let all = ["a", "late"].iter().map(|n| d.join(format!("{n}.jpg")).display().to_string()).collect();
        save_last(&owner, &Last { at: 1, total: 2, failed: all, why: cut_off(), ..Default::default() });
        let st = known(&owner);
        assert!(st.failed == 1 && st.error == cut_off() && st.part() == 0.5);
        // A note that can't be read doesn't say that all is well.
        std::fs::write(kept::data(&owner).join(LAST), "{\"at\":").unwrap();
        assert_eq!(known(&owner).error, cut_off());
        // Signed out: gone with the account.
        kept::forget(&owner);
        assert_eq!(known(&owner).text(), "Idle");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn an_upload_without_a_clear_answer_is_not_backed_up() {
        for answer in ["{}", "<html></html>", r#"{"status":"created"}"#] {
            let d = dir("up1");
            std::fs::write(d.join("a.jpg"), "a").unwrap();
            let f = serve(move |_, _, _| Answer::Json(200, answer.into()));
            assert!(send_file(&f.client, &d.join("a.jpg"), "").await.is_err(), "{answer}");
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[tokio::test]
    async fn an_upload_the_server_has_in_its_trash_is_not_backed_up() {
        let d = dir("up2");
        std::fs::write(d.join("a.jpg"), "a").unwrap();
        let f = serve(|_, p, _| Answer::Json(200, if p.contains("bulk-upload-check") { r#"{"results":[{"id":"0","action":"reject","reason":"duplicate","assetId":"x","isTrashed":true}]}"#.into() } else { r#"{"id":"x","status":"duplicate"}"#.into() }));
        assert!(send_file(&f.client, &d.join("a.jpg"), "").await.is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
