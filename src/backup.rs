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
use crate::data::prefs;
use crate::rt;
use crate::ui::window::Window;

const PHOTO_EXT: &[&str] = &["jpg", "jpeg", "png", "heic", "heif", "webp", "gif", "dng", "raw", "tif", "tiff", "avif"];
const VIDEO_EXT: &[&str] = &["mp4", "mov", "mkv", "webm", "3gp", "avi", "m4v"];

#[derive(Clone, Default, Serialize, Deserialize)]
struct Done {
    size: u64,
    mtime: i64,
    checksum: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Db {
    files: HashMap<String, Done>,
}

fn db_path() -> PathBuf {
    glib::user_data_dir().join("immichctrl").join("backup.json")
}

fn load_db() -> Db {
    std::fs::read(db_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_db(db: &Db) {
    let p = db_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(j) = serde_json::to_vec(db) {
        let _ = std::fs::write(&p, j);
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub uploaded: usize,
    pub current: String,
    pub error: Option<String>,
    pub last_run: Option<String>,
}

thread_local! {
    static STATUS: RefCell<Status> = RefCell::new(Status::default());
    static LISTENERS: RefCell<Vec<std::rc::Weak<dyn Fn(&Status)>>> = RefCell::new(vec![]);
    static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn status() -> Status {
    STATUS.with(|s| s.borrow().clone())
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

fn publish(s: Status) {
    STATUS.with(|x| x.replace(s.clone()));
    // Collected first: a listener may register another one.
    let all: Vec<_> = LISTENERS.with(|l| l.borrow().iter().filter_map(|f| f.upgrade()).collect());
    for f in all {
        f(&s);
    }
}

/// Starts the 15-minute schedule (once per run of the app).
pub fn start(win: &Window) {
    if STARTED.with(|s| s.replace(true)) {
        return;
    }
    if prefs::load().backup_enabled {
        run_now(win);
    }
    let win = win.clone();
    glib::timeout_add_seconds_local(15 * 60, move || {
        if prefs::load().backup_enabled {
            run_now(&win);
        }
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

pub fn run_now(win: &Window) {
    if status().running {
        return;
    }
    let p = prefs::load();
    if p.backup_wifi_only && !on_wifi() {
        publish(Status { error: Some(crate::i18n::t("Waiting for Wi-Fi").into()), ..status() });
        return;
    }
    if p.backup_charging_only && !charging() {
        publish(Status { error: Some(crate::i18n::t("Waiting until the phone is charging").into()), ..status() });
        return;
    }
    let Some(client) = win.client() else { return };
    let app = win.app().clone();
    let (tx, rx) = async_channel::unbounded::<Status>();
    publish(Status { running: true, ..Default::default() });
    rt::rt().spawn(async move {
        let result = run(client, p, tx.clone()).await;
        let mut last = Status::default();
        last.last_run = glib::DateTime::now_local().ok().and_then(|d| d.format("%H:%M").ok()).map(|s| s.to_string());
        if let Err(e) = result {
            last.error = Some(format!("{e:#}"));
        }
        let _ = tx.send(last).await;
    });
    rt::spawn_local(async move {
        let mut uploaded = 0;
        while let Ok(s) = rx.recv().await {
            if s.running {
                uploaded = s.uploaded;
                publish(s);
            } else {
                let mut fin = s;
                fin.uploaded = uploaded;
                if uploaded > 0 {
                    let n = gio::Notification::new(crate::i18n::t("Backup finished"));
                    n.set_body(Some(&crate::i18n::f("{uploaded} photos and videos backed up to Immich", &[("uploaded", &uploaded as &dyn std::fmt::Display)])));
                    n.set_icon(&gio::ThemedIcon::new("com.vknxworks.ImmichCtrl"));
                    app.send_notification(Some("backup"), &n);
                }
                publish(fin);
                break;
            }
        }
    });
}

fn scan(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            scan(&p, out);
        } else if let Some(ext) = p.extension().map(|x| x.to_string_lossy().to_lowercase()) {
            if PHOTO_EXT.contains(&ext.as_str()) || VIDEO_EXT.contains(&ext.as_str()) {
                out.push(p);
            }
        }
    }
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

fn rfc3339(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    glib::DateTime::from_unix_utc(secs).ok().and_then(|d| d.format_iso8601().ok()).map(|s| s.to_string()).unwrap_or_default()
}

async fn run(client: Client, p: prefs::Prefs, tx: async_channel::Sender<Status>) -> Result<()> {
    let mut files = vec![];
    for f in &p.backup_folders {
        scan(Path::new(f), &mut files);
    }
    let mut db = tokio::task::spawn_blocking(load_db).await?;
    // What's new or changed since the last run.
    let mut todo = vec![];
    for f in files {
        let Ok(md) = std::fs::metadata(&f) else { continue };
        let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        let key = f.display().to_string();
        if db.files.get(&key).is_some_and(|d| d.size == md.len() && d.mtime == mtime) {
            continue;
        }
        if is_video(&f) && p.backup_max_video_mb > 0 && md.len() > p.backup_max_video_mb * 1024 * 1024 {
            continue;
        }
        if is_video(&f) && p.backup_videos_wifi_only && !on_wifi() {
            continue;
        }
        if !p.backup_since.is_empty() {
            let since = glib::DateTime::from_iso8601(&format!("{}T00:00:00Z", p.backup_since), None).map(|d| d.to_unix()).unwrap_or(0);
            if mtime < since {
                continue;
            }
        }
        todo.push((f, md.len(), mtime, md.modified().unwrap_or(std::time::UNIX_EPOCH)));
    }
    let total = todo.len();
    let mut st = Status { running: true, total, ..Default::default() };
    let _ = tx.send(st.clone()).await;
    let device_id = format!("immichctrl-linux-{}", glib::host_name());
    let mut synced: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for chunk in todo.chunks(50) {
        // Checksums, then ask the server which ones it already has.
        let mut sums = vec![];
        for (f, ..) in chunk {
            let f2 = f.clone();
            sums.push(tokio::task::spawn_blocking(move || sha1_file(&f2)).await??);
        }
        let check_items: Vec<(String, String)> = chunk.iter().zip(&sums).map(|((f, ..), s)| (f.display().to_string(), s.clone())).collect();
        let check = client.bulk_upload_check(&check_items).await?;
        let accepted: std::collections::HashSet<String> = check.results.iter().filter(|r| r.action == "accept").map(|r| r.id.clone()).collect();
        // Already on the server: still goes into its folder's album.
        for r in check.results.iter().filter(|r| r.action != "accept") {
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
                db.files.insert(key, Done { size: *size, mtime: *mtime, checksum: sum.clone() });
                st.done += 1;
            }
        }
        let client2 = client.clone();
        let device_id2 = device_id.clone();
        let mut results = futures_util::stream::iter(uploads.into_iter().map(|(f, size, mtime, modified, sum)| {
            let (client, device_id) = (client2.clone(), device_id2.clone());
            async move {
                let r = upload(&client, &device_id, &f, size, modified, &sum).await;
                (f, size, mtime, sum, r)
            }
        }))
        .buffer_unordered(p.backup_parallel.clamp(1, 4) as usize);
        while let Some((f, size, mtime, sum, r)) = results.next().await {
            st.done += 1;
            st.current = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            match r {
                Ok(id) => {
                    st.uploaded += 1;
                    if let Some(folder) = f.parent() {
                        synced.entry(folder.to_path_buf()).or_default().push(id);
                    }
                    db.files.insert(f.display().to_string(), Done { size, mtime, checksum: sum });
                }
                Err(e) => st.error = Some(format!("{}: {e:#}", st.current)),
            }
            let _ = tx.send(st.clone()).await;
        }
        save_db(&db);
    }
    save_db(&db);
    // Album sync: each phone folder becomes an Immich album of the same name.
    if p.album_sync && !synced.is_empty() {
        let albums = client.albums(None).await.unwrap_or_default();
        for (folder, ids) in synced {
            let name = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if name.is_empty() || ids.is_empty() {
                continue;
            }
            match albums.iter().find(|a| a.album_name == name) {
                Some(a) => { let _ = client.add_to_album(&a.id, &ids).await; }
                None => { let _ = client.create_album(&name, &ids).await; }
            }
        }
    }
    Ok(())
}

/// Backed-up files still on the phone (for Free up space), with their total size.
pub fn freeable() -> (Vec<PathBuf>, u64) {
    let db = load_db();
    let mut size = 0;
    let files: Vec<PathBuf> = db
        .files
        .iter()
        .filter_map(|(k, d)| {
            let p = PathBuf::from(k);
            std::fs::metadata(&p).ok().filter(|m| m.len() == d.size).map(|m| {
                size += m.len();
                p
            })
        })
        .collect();
    (files, size)
}

async fn upload(client: &Client, device_id: &str, f: &Path, size: u64, modified: std::time::SystemTime, sum: &str) -> Result<String> {
    let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let file = tokio::fs::File::open(f).await?;
    let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::from(file), size).file_name(name.clone());
    let when = rfc3339(modified);
    let form = reqwest::multipart::Form::new()
        .text("deviceAssetId", format!("{name}-{size}"))
        .text("deviceId", device_id.to_string())
        .text("fileCreatedAt", when.clone())
        .text("fileModifiedAt", when)
        .text("isFavorite", "false")
        .part("assetData", part);
    let resp = client.request(reqwest::Method::POST, "/assets").header("x-immich-checksum", sum).multipart(form).send().await?;
    if !resp.status().is_success() {
        anyhow::bail!("upload failed ({})", resp.status());
    }
    let v: serde_json::Value = resp.json().await.unwrap_or_default();
    Ok(v["id"].as_str().unwrap_or_default().to_string())
}

/// Uploads one file now (a trimmed video, or something shared with ImmichCtrl).
pub async fn upload_file(client: &Client, path: &Path) -> Result<()> {
    let md = tokio::fs::metadata(path).await?;
    let p2 = path.to_path_buf();
    let sum = tokio::task::spawn_blocking(move || sha1_file(&p2)).await??;
    let device_id = format!("immichctrl-linux-{}", glib::host_name());
    upload(client, &device_id, path, md.len(), md.modified().unwrap_or(std::time::SystemTime::now()), &sum).await.map(|_| ())
}

/// Every phone file that's backed up (or found on the server), for "On this device".
pub fn backed_up_paths() -> std::collections::HashSet<String> {
    load_db().files.into_keys().collect()
}

/// The photos and videos in `dir` and its subfolders.
pub fn media_in(dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    scan(dir, &mut v);
    v.sort();
    v.reverse();
    v
}
