// SPDX-License-Identifier: GPL-3.0-only
//! "Forgot PIN?": everything ImmichCtrl keeps on this phone goes first, the app lock last.
//!
//! That a reset has started is written down first, in a file that survives ImmichCtrl being killed, and
//! ImmichCtrl starts again: nothing of the old run (open connections, copies in memory) can write anything
//! back. The erasing happens at that start, before a window shows, and is done again at the next one
//! if it was cut off. The lock is only taken off when everything is gone. Then ImmichCtrl starts once more,
//! as if it was just installed. Only ImmichCtrl's own files and keyring items are touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::data::{guard, lock};

const MARKER: &str = "reset-started";
/// The keyring items that are the app lock itself: they go with the lock, after everything else.
const LOCK_ITEMS: [&str; 3] = ["lock-mark", "lock-pepper", "app-lock"];
/// The last try left something behind (the lock screen says so).
static FAILED: AtomicBool = AtomicBool::new(false);

/// Where the lock's own state is.
fn dir() -> PathBuf {
    gtk::glib::user_data_dir().join("immichctrl")
}

/// Makes a new or removed file in [dir] survive a power cut.
fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Test builds: CTRL_TEST_RESET_KILL=<step> ends the app at that step, with no chance to tidy up.
fn test_kill(step: &str) {
    if crate::hook!("CTRL_TEST_RESET_KILL").as_deref() == Ok(step) {
        std::process::abort();
    }
}

/// Starts ImmichCtrl again in this process's place, also while an update is replacing its file. Only
/// returns when that didn't work.
fn restart(args: impl Iterator<Item = std::ffi::OsString>) {
    use std::os::unix::process::CommandExt;
    let own = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let _ = std::process::Command::new(own.strip_suffix(" (deleted)").unwrap_or(&own)).args(args).exec();
}

/// Writes down that everything has to go. False: that didn't work, so nothing may go.
pub fn note() -> bool {
    if guard::write_private(&dir().join(MARKER), b"1").is_err() {
        return false;
    }
    sync_dir(&dir());
    test_kill("started");
    true
}

/// Writes it down (when [note] hasn't yet) and starts ImmichCtrl again to erase everything. Only returns
/// when that didn't work; nothing has been erased then.
pub fn start() {
    if !dir().join(MARKER).exists() && !note() {
        return;
    }
    // What was just asked of other programs (take back a notification) is on its way before ImmichCtrl ends.
    if let Ok(bus) = gtk::gio::bus_get_sync(gtk::gio::BusType::Session, gtk::gio::Cancellable::NONE) {
        let _ = bus.flush_sync(gtk::gio::Cancellable::NONE);
    }
    restart(std::iter::empty());
    let _ = std::fs::remove_file(dir().join(MARKER));
}

/// The right PIN (or finger) was given after all: what's left stays.
pub fn cancel() {
    let m = dir().join(MARKER);
    if m.exists() {
        let _ = std::fs::remove_file(m);
    }
    FAILED.store(false, Ordering::SeqCst);
}

pub fn failed() -> bool {
    FAILED.load(Ordering::SeqCst)
}

/// At the start, before anything else: finishes a reset that was started. Without one, nothing.
pub fn finish() {
    let marker = dir().join(MARKER);
    if !marker.exists() {
        return;
    }
    if !erase() {
        FAILED.store(true, Ordering::SeqCst);
        return;
    }
    test_kill("erased");
    if !lock::clear_pin() {
        FAILED.store(true, Ordering::SeqCst);
        return;
    }
    let _ = std::fs::remove_file(gtk::glib::user_config_dir().join("immichctrl").join("settings.json"));
    lock::forget();
    crate::intact::forget(&gtk::glib::user_config_dir().join("immichctrl"));
    test_kill("unlocked");
    let _ = std::fs::remove_file(&marker);
    sync_dir(&dir());
    if !marker.exists() {
        // Nothing read before this is left in memory.
        restart(std::env::args_os().skip(1));
    }
}

/// The settings stay until the lock is gone, so before that: can they go at all? False: they couldn't.
fn can_go(file: &Path) -> bool {
    match std::fs::read(file) {
        Ok(b) => crate::intact::write(file, &b).is_ok(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Deletes what is in [dir] except [keep]. True when nothing else is left.
fn empty(dir: &Path, keep: &[&str]) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return !dir.exists() };
    let mut ok = true;
    for e in rd.flatten() {
        if keep.iter().any(|k| e.file_name() == *k) {
            continue;
        }
        // (A link is removed itself, not what it points to.)
        let r = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        ok &= r.is_ok();
    }
    sync_dir(dir);
    ok
}

/// Deletes every keyring item of ours except the lock's. True when the keyring answered and none is left.
async fn forget_items() -> bool {
    let work = async {
        let kr = oo7::Keyring::new().await.ok()?;
        let _ = kr.unlock().await;
        for i in kr.search_items(&std::collections::HashMap::from([("application", crate::app_id())])).await.ok()? {
            let kind = i.attributes().await.ok()?.remove("kind").unwrap_or_default();
            if !LOCK_ITEMS.contains(&kind.as_str()) {
                i.delete().await.ok()?;
            }
        }
        Some(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(15), work).await.ok().flatten().is_some()
}

/// Everything ImmichCtrl keeps on this phone, except the lock and the settings (they hold its switch).
fn erase() -> bool {
    // Its entries for the login and for NtfyCtrl, so neither starts it any more.
    let config = gtk::glib::user_config_dir();
    let _ = std::fs::remove_file(config.join("autostart/com.vknxworks.ImmichCtrl.Background.desktop"));
    let _ = std::fs::remove_file(config.join("ntfyctrl/apps.d").join(format!("{}.json", crate::app_id())));
    // Its entry in the app grid no longer offers to open photos and videos.
    crate::data::openwith::apply(false);
    // Passwords are in the keyring itself, so the lock stays when it doesn't answer.
    let mut ok = crate::rt::rt().block_on(forget_items());
    ok &= empty(&gtk::glib::user_config_dir().join("immichctrl"), &["settings.json", "lock.json", "lock.json.copy", "lock.json.tries", "lock.json.writer"]);
    ok &= can_go(&gtk::glib::user_config_dir().join("immichctrl").join("settings.json"));
    ok &= empty(&gtk::glib::user_data_dir().join("immichctrl"), &["lock.json", MARKER]);
    ok &= empty(&gtk::glib::user_cache_dir().join("immichctrl"), &[]);
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empties_but_keeps() {
        let d = std::env::temp_dir().join(format!("immichctrl-reset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("own/art")).unwrap();
        std::fs::create_dir_all(d.join("other")).unwrap();
        for f in ["own/lock.json", "own/art/a.bin", "own/settings.json", "other/kept.txt"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        std::os::unix::fs::symlink(d.join("other"), d.join("own/link")).unwrap();
        assert!(empty(&d.join("own"), &["lock.json"]));
        assert_eq!(std::fs::read_dir(d.join("own")).unwrap().count(), 1);
        assert!(d.join("other/kept.txt").exists(), "what a link points to stays");
        assert!(empty(&d.join("not-there"), &[]));
        let _ = std::fs::remove_dir_all(&d);
    }
}
