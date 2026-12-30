// SPDX-License-Identifier: GPL-3.0-only
//! What the app keeps on this phone of each signed-in account, apart from the others: a folder in the cache
//! (the list of photos, thumbnails, previews, videos) and one in the data (what was backed up, offline
//! albums). Signing out removes both, and nothing else does: an account that is missing from the keyring may
//! come back.
//!
//! An account's folder is made when it signs in and at no other time: something that still comes in after
//! signing out (a thumbnail on its way, a backup that was running) finds no folder and isn't kept.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

/// Writers go together; removing an account waits for them, and they for it.
static GATE: RwLock<()> = RwLock::new(());
/// Bytes of pictures written since the cache was last measured (it is with the first one after a start).
static WRITTEN: AtomicU64 = AtomicU64::new(STEP);
/// Tests that use the accounts' folders take turns: a sweep takes those of the others.
#[cfg(test)]
pub static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const STEP: u64 = 32 << 20;

/// What earlier versions kept in the cache, of all accounts together.
const OLD_CACHE: [&str; 4] = ["timeline", "thumbnail", "preview", "video"];
/// Copies on their way to another app or to the server; and the tiles of the map in a photo's details, which
/// say where photos were taken ([MAP_TILES] is part of the name libshumate gives their folder).
const PASSING: [&str; 2] = ["shared", "trim"];
pub const MAP_TILES: &str = "immichctrl";

/// The name of an account's folders: says nothing about the server or the person.
pub fn mark(account_key: &str) -> String {
    use sha2::Digest;
    hex::encode(&sha2::Sha256::digest(account_key.as_bytes())[..12])
}

fn app(base: PathBuf) -> PathBuf {
    base.join("immichctrl")
}
fn cache_root() -> PathBuf {
    app(gtk::glib::user_cache_dir())
}
pub fn data_root() -> PathBuf {
    app(gtk::glib::user_data_dir())
}

/// A name that is one folder below its parent, whatever it holds.
fn folder(owner: &str) -> &str {
    if !owner.is_empty() && owner.bytes().all(|b| b.is_ascii_hexdigit()) { owner } else { "none" }
}

/// Thumbnails and lists: can be fetched again.
pub fn cache(owner: &str) -> PathBuf {
    cache_root().join("accounts").join(folder(owner))
}

/// What was backed up, and offline albums.
pub fn data(owner: &str) -> PathBuf {
    data_root().join("accounts").join(folder(owner))
}

/// Makes the account's folders (it signed in, or the app started with it).
pub fn open(owner: &str) {
    if folder(owner) == "none" {
        return;
    }
    let _in = GATE.write().unwrap_or_else(|e| e.into_inner());
    // (Signed in again: what a sign-out couldn't remove stays now.)
    let _ = std::fs::remove_file(signed_out(&data_root()).join(owner));
    for d in [cache(owner), data(owner)] {
        // (Offline albums and thumbnails: for this user only.)
        let _ = crate::data::guard::private_dir(&d);
    }
}

/// Where a file is written before it is whole: a name of its own for each writer, so two that fetch the same thing
/// don't write into each other's.
pub fn unfinished(path: &Path) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.part", N.fetch_add(1, Ordering::Relaxed)));
    tmp.into()
}

/// At the start, before anything is fetched: what an ImmichCtrl that was ended in the middle left unfinished in its
/// own folders (videos, offline albums).
pub fn clear_unfinished() {
    clear_unfinished_in(&cache_root(), &data_root());
}

fn clear_unfinished_in(cache: &Path, data: &Path) {
    let inside = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path());
    let videos = inside(cache.join("accounts")).map(|a| a.join("video"));
    let albums = inside(data.join("accounts")).flat_map(|a| inside(a.join("offline")));
    for f in videos.chain(albums).flat_map(inside).filter(|f| f.extension().is_some_and(|e| e == "part")) {
        let _ = std::fs::remove_file(f);
    }
}

/// Writes `root/name` whole or not at all, if the account is still there. `root` is [cache] or [data].
pub fn write(root: &Path, name: &str, bytes: &[u8]) -> bool {
    let _in = GATE.read().unwrap_or_else(|e| e.into_inner());
    if !root.is_dir() {
        return false;
    }
    let path = root.join(name);
    let tmp = unfinished(&path);
    let done = path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &path).is_ok();
    if !done {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// [write] for what can't be fetched again: on the disk before it counts, private, and never over a file
/// that couldn't be read (intact.rs).
pub fn write_checked(root: &Path, name: &str, bytes: &[u8]) -> bool {
    let _in = GATE.read().unwrap_or_else(|e| e.into_inner());
    root.is_dir() && crate::intact::write(&root.join(name), bytes).is_ok()
}

/// Makes `root/name` for files that come in one by one, if the account is still there.
pub fn make(root: &Path, name: &str) -> std::io::Result<PathBuf> {
    let _in = GATE.read().unwrap_or_else(|e| e.into_inner());
    if !root.is_dir() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let d = root.join(name);
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

/// Removes a folder or file; true when it isn't there (any more).
fn gone(p: &Path) -> bool {
    let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
    std::fs::symlink_metadata(p).is_err()
}

/// Whose folder this is, for [left]: its name and its server.
pub fn name(owner: &str, name: &str, server: &str) {
    write(&data(owner), WHO, format!("{name}\n{server}").as_bytes());
}
const WHO: &str = "account";

/// An account that isn't signed in, of which there still is something here: its sign-in was lost.
#[derive(Clone, Debug, PartialEq)]
pub struct Left {
    pub owner: String,
    /// (Both empty: from a version that didn't note them.)
    pub name: String,
    pub server: String,
}

/// `owners`: everyone who is signed in.
pub fn left(owners: &[String]) -> Vec<Left> {
    left_in(&cache_root(), &data_root(), owners)
}

fn left_in(cache: &Path, data: &Path, owners: &[String]) -> Vec<Left> {
    let dirs = [data, cache].into_iter().flat_map(|r| std::fs::read_dir(r.join("accounts")).into_iter().flatten().flatten());
    let mut names: Vec<String> = dirs.map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| folder(n) == n && !owners.contains(n)).collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|owner| {
            let who = std::fs::read_to_string(data.join("accounts").join(&owner).join(WHO)).unwrap_or_default();
            let (name, server) = who.split_once('\n').unwrap_or_default();
            Left { owner, name: name.into(), server: server.into() }
        })
        .collect()
}

/// The accounts that are being signed out, a file each, until nothing of them is left.
fn signed_out(data: &Path) -> PathBuf {
    data.join("signed-out")
}
/// Stands there for what earlier versions kept without saying whose it was: it goes with the last account.
const UNKNOWN: &str = "last";

/// You sign this account out, `last` when no other one stays: noted before it leaves the keyring, so that [sweep]
/// finishes it when ImmichCtrl is ended in between.
pub fn leaving(owner: &str, last: bool) -> std::io::Result<()> {
    leaving_in(&data_root(), owner, last)
}

fn leaving_in(data: &Path, owner: &str, last: bool) -> std::io::Result<()> {
    let d = signed_out(data);
    std::fs::create_dir_all(&d)?;
    std::fs::write(d.join(folder(owner)), b"")?;
    if last { std::fs::write(d.join(UNKNOWN), b"") } else { Ok(()) }
}

/// The account stays after all.
pub fn staying(owner: &str) {
    for n in [folder(owner), UNKNOWN] {
        let _ = std::fs::remove_file(signed_out(&data_root()).join(n));
    }
}

/// Signed out: nothing of this account stays. False when something couldn't be removed.
pub fn forget(owner: &str) -> bool {
    let tiles = std::fs::read_dir(gtk::glib::user_cache_dir().join("shumate")).into_iter().flatten().flatten();
    for t in tiles.filter(|t| t.file_name().to_string_lossy().contains(MAP_TILES)) {
        gone(&t.path());
    }
    // libshumate's own list of tiles goes too, unless there are tiles of other apps in it.
    let maps = gtk::glib::user_cache_dir().join("shumate");
    if std::fs::read_dir(&maps).is_ok_and(|mut d| !d.any(|e| e.is_ok_and(|e| e.path().is_dir()))) {
        gone(&maps);
    }
    forget_in(&cache_root(), &data_root(), owner)
}

fn forget_in(cache: &Path, data: &Path, owner: &str) -> bool {
    let _in = GATE.write().unwrap_or_else(|e| e.into_inner());
    let mut ok = true;
    for root in [cache, data] {
        ok &= gone(&root.join("accounts").join(folder(owner)));
    }
    for d in OLD_CACHE.iter().chain(&PASSING) {
        ok &= gone(&cache.join(d));
    }
    let notes = signed_out(data);
    if notes.join(UNKNOWN).exists() && gone(&data.join("offline")) & gone(&data.join("backup.json")) {
        ok &= gone(&notes.join(UNKNOWN));
    }
    if ok {
        gone(&notes.join(folder(owner)));
        let _ = std::fs::remove_dir(notes); // (only when empty)
    }
    ok
}

/// At the start: removes what is left of accounts you signed out ([leaving]), and what earlier versions kept in
/// the cache of all accounts together (it can't be told whose that is; it is fetched again when needed).
/// `owners`: everyone who is signed in, as the keyring said it. An account that is neither signed in nor signed
/// out keeps everything: its sign-in was lost, and it may sign in again.
pub fn sweep(owners: &[String]) {
    let old = sweep_in(&cache_root(), &data_root(), owners);
    // (Up to a gigabyte of small files: not while the app waits to show itself.)
    if !old.is_empty() {
        std::thread::spawn(move || old.iter().for_each(|p| { gone(p); }));
    }
}

/// Returns what is out of the way but still has to be deleted.
fn sweep_in(cache: &Path, data: &Path, owners: &[String]) -> Vec<PathBuf> {
    let _in = GATE.write().unwrap_or_else(|e| e.into_inner());
    for d in OLD_CACHE.iter().chain(&PASSING) {
        let _ = std::fs::rename(cache.join(d), cache.join(format!("old-{}-{d}", std::process::id())));
    }
    let notes = signed_out(data);
    for e in std::fs::read_dir(&notes).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let done = if name == UNKNOWN {
            // (Somebody is signed in: ended before the last account left the keyring.)
            !owners.is_empty() || gone(&data.join("offline")) & gone(&data.join("backup.json"))
        } else {
            owners.contains(&name) || folder(&name) != name || [cache, data].iter().all(|r| gone(&r.join("accounts").join(&name)))
        };
        if done {
            gone(&e.path());
        }
    }
    let _ = std::fs::remove_dir(notes); // (only when empty)
    std::fs::read_dir(cache).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("old-")).map(|e| e.path()).collect()
}

/// "Clear the cache": every account's, and the folders are there again for what comes next.
pub fn clear() {
    let _in = GATE.write().unwrap_or_else(|e| e.into_inner());
    let accounts = cache_root().join("accounts");
    let names: Vec<_> = std::fs::read_dir(&accounts).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
    gone(&cache_root());
    for n in names {
        let _ = crate::data::guard::private_dir(&accounts.join(n));
    }
}

/// The same file in every account's cache (`sub`: "thumbnail", "timeline").
pub fn everywhere(sub: &str) -> Vec<PathBuf> {
    std::fs::read_dir(cache_root().join("accounts")).into_iter().flatten().flatten().map(|e| e.path().join(sub)).collect()
}

/// A picture was written: now and then the cache is brought back under the size chosen in Settings.
pub fn wrote(bytes: usize) {
    if WRITTEN.fetch_add(bytes as u64, Ordering::Relaxed) + bytes as u64 >= STEP {
        WRITTEN.store(0, Ordering::Relaxed);
        trim(&["thumbnail", "preview", "video"].map(everywhere).concat(), (crate::data::prefs::load().cache_mb as u64) << 20);
    }
}

/// Removes the oldest files until 90% of `max` bytes is left, when there are more than `max`.
fn trim(dirs: &[PathBuf], max: u64) {
    let mut files: Vec<_> = dirs
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
        .filter_map(|e| e.metadata().ok().filter(|m| m.is_file()).map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), e.path())))
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= max {
        return;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= max / 10 * 9 {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("immichctrl-kept-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for p in ["c/accounts/aa/thumbnail", "c/accounts/bb/timeline", "c/timeline", "c/thumbnail", "c/preview", "d/accounts/aa/offline/al1", "d/accounts/bb", "d/offline/old"] {
            std::fs::create_dir_all(d.join(p)).unwrap();
            std::fs::write(d.join(p).join("f"), b"x").unwrap();
        }
        std::fs::write(d.join("d/backup.json"), b"{}").unwrap();
        std::fs::write(d.join("d/lock.json"), b"{}").unwrap();
        (d.join("c"), d.join("d"))
    }

    #[test]
    fn what_was_left_unfinished_goes_at_the_start() {
        let (c, d) = dirs("part");
        let (v, o) = (c.join("accounts/aa/video"), d.join("accounts/aa/offline/al1"));
        std::fs::create_dir_all(&v).unwrap();
        for f in [v.join("x.mp4"), v.join("x.mp4.part"), v.join("x-720.mp4.3.part"), o.join("a.jpg"), o.join("a.jpg.0.part")] {
            std::fs::write(f, b"x").unwrap();
        }
        clear_unfinished_in(&c, &d);
        let left = |p: &Path| { let mut l: Vec<_> = std::fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect(); l.sort(); l };
        assert_eq!((left(&v), left(&o)), (vec!["x.mp4".to_string()], vec!["a.jpg".to_string(), "f".to_string()]));
        let _ = std::fs::remove_dir_all(c.parent().unwrap());
    }

    #[test]
    fn signing_out_leaves_nothing_and_nothing_comes_back() {
        let (c, d) = dirs("out");
        let mine = c.join("accounts/aa");
        assert!(write(&mine, "thumbnail/p1", b"picture"));
        assert!(forget_in(&c, &d, "aa"));
        for gone in ["accounts/aa", "timeline", "thumbnail", "preview"] {
            assert!(!c.join(gone).exists(), "{gone}");
        }
        assert!(!d.join("accounts/aa").exists());
        // The other account keeps its own, and the app lock isn't touched.
        assert!(c.join("accounts/bb/timeline/f").exists() && d.join("accounts/bb/f").exists() && d.join("lock.json").exists());
        // A thumbnail that was still on its way.
        assert!(!write(&mine, "thumbnail/p2", b"late"));
        assert!(make(&d.join("accounts/aa"), "offline/al1").is_err());
        assert!(!mine.exists());
        let _ = std::fs::remove_dir_all(c.parent().unwrap());
    }

    #[test]
    fn only_accounts_that_were_signed_out_are_swept() {
        let (c, d) = dirs("sweep");
        // Not signed in, but never signed out either: the keyring lost them, or somebody else signed in.
        for owners in [vec![], vec!["cc".to_string()]] {
            sweep_in(&c, &d, &owners);
            for a in ["c/accounts/aa/thumbnail/f", "c/accounts/bb/timeline/f", "d/accounts/aa/offline/al1/f", "d/accounts/bb/f", "d/offline/old/f", "d/backup.json"] {
                assert!(c.parent().unwrap().join(a).exists(), "{a}");
            }
        }
        write(&d.join("accounts/aa"), WHO, b"Alice\nhttps://alice.example.org");
        let l = left_in(&c, &d, &["bb".into()]);
        assert_eq!(l, [Left { owner: "aa".into(), name: "Alice".into(), server: "https://alice.example.org".into() }]);
        assert_eq!(left_in(&c, &d, &[]).len(), 2);
        // Noted, but ended before it left the keyring: still signed in.
        leaving_in(&d, "aa", true).unwrap();
        sweep_in(&c, &d, &["aa".into(), "bb".into()]);
        assert!(d.join("accounts/aa/offline/al1/f").exists() && d.join("backup.json").exists() && !signed_out(&d).exists());
        let _ = std::fs::remove_dir_all(c.parent().unwrap());

        let (c, d) = dirs("sweep");
        leaving_in(&d, "aa", false).unwrap();
        let old = sweep_in(&c, &d, &["bb".into()]);
        assert_eq!(old.len(), 3);
        // Cut off before they were deleted: the next start finds them.
        assert_eq!(sweep_in(&c, &d, &["bb".into()]).len(), 3);
        assert!(!c.join("accounts/aa").exists() && !d.join("accounts/aa").exists() && !c.join("thumbnail").exists());
        assert!(c.join("accounts/bb/timeline/f").exists());
        // Someone is signed in: these may be theirs, and find their account later.
        assert!(d.join("offline/old/f").exists() && d.join("backup.json").exists());
        leaving_in(&d, "bb", true).unwrap();
        sweep_in(&c, &d, &[]);
        assert!(!signed_out(&d).exists());
        assert!(!c.join("accounts/bb").exists() && !d.join("offline").exists() && !d.join("backup.json").exists());
        assert!(d.join("lock.json").exists());
        let _ = std::fs::remove_dir_all(c.parent().unwrap());
    }

    #[test]
    fn the_cache_stays_under_its_size() {
        let (c, _) = dirs("trim");
        let t = c.join("accounts/aa/thumbnail");
        for i in 0..20u64 {
            let p = t.join(format!("{i:02}"));
            std::fs::write(&p, vec![0; 100]).unwrap();
            std::fs::File::open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(i)).unwrap();
        }
        let left = || std::fs::read_dir(&t).unwrap().count();
        trim(std::slice::from_ref(&t), 5000);
        assert_eq!(left(), 21);
        trim(std::slice::from_ref(&t), 1000);
        // The oldest go first ("f" was written last).
        assert!(!t.join("00").exists() && t.join("19").exists() && t.join("f").exists());
        assert!(left() <= 10);
        let _ = std::fs::remove_dir_all(c.parent().unwrap());
    }

    #[test]
    fn an_account_has_one_folder_of_its_own() {
        assert_eq!(mark("https://a.example.org/api|u1"), mark("https://a.example.org/api|u1"));
        assert_ne!(mark("https://a.example.org/api|u1"), mark("https://b.example.org/api|u1"));
        for bad in ["", "../x", "/etc", "a/b", "."] {
            assert_eq!(folder(bad), "none");
        }
    }
}
