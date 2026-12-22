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
            last.error = Some(crate::ui::util::humanize(&e));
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
    let (wifi, since) = (on_wifi(), since_secs(&p.backup_since));
    let mut todo = vec![];
    for f in files {
        let Ok(md) = std::fs::metadata(&f) else { continue };
        let mtime = mtime_secs(&md);
        let key = f.display().to_string();
        if !wanted(db.files.get(&key), md.len(), mtime, is_video(&f), &p, wifi, since) {
            continue;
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
        // Only what the server really has (and not in its trash) counts as backed up: "Free up space"
        // goes by this list.
        let safe: std::collections::HashSet<String> = check.results.iter().filter(|r| r.safely_on_server()).map(|r| r.id.clone()).collect();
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
                if safe.contains(&key) {
                    db.files.insert(key, Done { size: *size, mtime: *mtime, checksum: sum.clone() });
                }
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
                Err(e) => st.error = Some(format!("{}: {}", st.current, crate::ui::util::humanize(&e))),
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

/// Backed-up files still on the phone (for Free up space), with their total size.
pub fn freeable() -> (Vec<PathBuf>, u64) {
    freeable_in(&load_db())
}

/// Only files that are still exactly what was backed up: same size and same change time. One that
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
        let status = resp.status();
        return Err(crate::api::ApiError { status, message: status.canonical_reason().unwrap_or("error").into() }.into());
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

    #[test]
    fn what_a_run_uploads() {
        let mut p = prefs::Prefs::default();
        p.backup_max_video_mb = 0;
        p.backup_videos_wifi_only = false;
        p.backup_since = String::new();
        let done = Done { size: 100, mtime: 5000, checksum: "x".into() };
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
        db.files.insert(same.clone(), Done { size: s1, mtime: t1, checksum: String::new() });
        // Backed up when it was larger, and edited (same size) after its backup.
        db.files.insert(resized, Done { size: s2 + 7, mtime: t2, checksum: String::new() });
        db.files.insert(touched, Done { size: s3, mtime: t3 - 60, checksum: String::new() });
        db.files.insert(d.join("gone.jpg").display().to_string(), Done { size: 4, mtime: 1, checksum: String::new() });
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
        scan(&d, &mut out);
        let mut names: Vec<String> = out.iter().map(|p| p.strip_prefix(&d).unwrap().display().to_string()).collect();
        names.sort();
        assert_eq!(names, ["Trip/c.png", "a.JPG", "b.heic", "clip.MP4"]);
        assert!(is_video(Path::new("x/clip.MP4")) && !is_video(Path::new("x/a.JPG")));
        scan(&d.join("missing"), &mut out);
        assert_eq!(out.len(), 4);
        let _ = std::fs::remove_dir_all(&d);
    }
}
