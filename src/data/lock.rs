// SPDX-License-Identifier: GPL-3.0-only
//! The app lock (AppLock.kt / LockVault.kt): an app PIN of its own, optional fingerprint unlock
//! through fprintd, and the "lock again" timer.
//!
//! - The PIN is never stored. The keyring holds a check value made from it: PBKDF2-HMAC-SHA256
//!   (600 000 rounds, random salt), then keyed with a pepper that is a keyring item of its own.
//!   A check value from an older release (repeated SHA-256) is still accepted once and replaced.
//! - At least 6 digits. A shorter PIN from an older release still unlocks; the app then asks for
//!   a new one.
//! - Wrong PINs: after 5 tries a 30 second wait, doubling up to 15 minutes. The count and the wait
//!   are kept in a file and in the keyring (guard.rs), measured with the boot clock, so restarting
//!   the app, changing the clock or deleting the file doesn't skip them.
//! - That a lock is set is also kept in the keyring, so editing the settings file doesn't turn it off.

use std::cell::Cell;
use std::collections::HashMap;

use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::data::guard;

pub const MIN_PIN: usize = 6;
const ROUNDS: u32 = 600_000;
const MAX_TRIES: u32 = 5;

thread_local! {
    static LEFT_AT: Cell<Option<i64>> = const { Cell::new(None) };
    static UNLOCKED: Cell<bool> = const { Cell::new(false) };
}

fn attrs() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", crate::app_id()), ("kind", "app-lock")])
}

/// The check value of releases up to 1.0.7: SHA-256 of salt and PIN, repeated.
fn old_hash(salt: &[u8], pin: &str) -> String {
    let mut h = sha2::Sha256::new().chain_update(salt).chain_update(pin.as_bytes()).finalize().to_vec();
    for _ in 0..100_000 {
        h = sha2::Sha256::digest(&h).to_vec();
    }
    hex::encode(h)
}

/// The check value: the PIN stretched (PBKDF2), then keyed with the pepper from the keyring
/// (HMAC-SHA256, as one PBKDF2 round), so the stored value alone isn't enough to try PINs against.
fn hash(salt: &[u8], pin: &str, pepper: &[u8; 32]) -> String {
    let mut stretched = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pin.as_bytes(), salt, ROUNDS, &mut stretched);
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(&stretched, pepper, 1, &mut out);
    guard::wipe(&mut stretched);
    hex::encode(out)
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    crate::rt::rt().block_on(f)
}

// ---------- Wrong tries (not secret) ----------

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
struct State {
    failed: u32,
    lockout_remaining: i64,
    lockout_base: i64,
    lockout_boot: String,
}

fn state_path() -> std::path::PathBuf {
    gtk::glib::user_config_dir().join("immichctrl").join("lock.json")
}

fn load_state() -> State {
    std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_state(s: &State) {
    let _ = guard::write_private(&state_path(), &serde_json::to_vec(s).unwrap_or_default());
}

/// Milliseconds since boot, counting suspend.
fn elapsed() -> i64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|x| x.parse::<f64>().ok()))
        .map(|s| (s * 1000.0) as i64)
        .unwrap_or_else(|| gtk::glib::monotonic_time() / 1000)
}

fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").map(|s| s.trim().to_string()).unwrap_or_default()
}

fn save_mark(s: &State) {
    guard::mark_save(crate::app_id(), &guard::Mark { on: true, failed: s.failed, wait_ms: s.lockout_remaining.max(0) });
}

/// Milliseconds of wrong-PIN wait left (0 when none).
pub fn lockout_remaining() -> i64 {
    let mut s = load_state();
    if s.lockout_remaining <= 0 {
        return 0;
    }
    let now = elapsed();
    let rebooted = s.lockout_boot != boot_id() || now < s.lockout_base;
    let left = if rebooted { s.lockout_remaining } else { (s.lockout_remaining - (now - s.lockout_base)).max(0) };
    if left <= 0 {
        s.lockout_remaining = 0;
        s.lockout_base = 0;
        s.lockout_boot.clear();
    } else {
        s.lockout_remaining = left;
        s.lockout_base = now;
        s.lockout_boot = boot_id();
    }
    save_state(&s);
    left
}

/// Call once at start (on a thread: it asks the keyring): a lock the keyring knows of is on even when the
/// settings file says otherwise (or is gone), and the larger wrong-PIN count and wait win. A lock
/// set by an older release is written to the keyring here.
pub fn reconcile() -> bool {
    let mut restored = false;
    guard::make_private(&state_path());
    let mut p = crate::data::prefs::load();
    let mut s = load_state();
    match guard::mark_load(crate::app_id()) {
        Ok(Some(m)) if m.on => {
            if !p.app_lock {
                restored = true;
                p.app_lock = true;
                crate::data::prefs::save(&p);
            }
            let mut changed = false;
            if m.failed > s.failed {
                s.failed = m.failed;
                changed = true;
            }
            if m.wait_ms > s.lockout_remaining.max(0) {
                s.lockout_remaining = m.wait_ms;
                s.lockout_base = elapsed();
                s.lockout_boot = boot_id();
                changed = true;
            }
            if changed {
                save_state(&s);
            }
        }
        Ok(_) if p.app_lock => save_mark(&s),
        _ => {}
    }
    restored
}

fn store(pin: &str) -> bool {
    let Some(pepper) = guard::pepper(crate::app_id(), true) else { return false };
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let value = format!("v2:{}:{}", hex::encode(salt), hash(&salt, pin, &pepper));
    block(async {
        let Some(kr) = crate::keyring_open().await else { return false };
        kr.unlock().await.ok();
        kr.create_item(crate::i18n::t("ImmichCtrl app PIN"), &attrs(), value.into_bytes(), true).await.is_ok()
    })
}

/// Sets (or changes) the PIN. Slow on purpose; call it off the main thread.
pub fn set_pin(pin: &str) -> bool {
    if pin.len() < MIN_PIN || !pin.chars().all(|c| c.is_ascii_digit()) || !store(pin) {
        return false;
    }
    let s = State::default();
    save_state(&s);
    save_mark(&s);
    true
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum PinResult {
    Ok,
    /// Right, but shorter than [MIN_PIN] (set with an older release): choose a new one.
    OkShort,
    Wrong,
    LockedOut,
}

/// Checks `pin` (slow on purpose; call it off the main thread). Every try is counted before it's
/// checked.
pub fn check_pin(pin: &str) -> PinResult {
    if lockout_remaining() > 0 {
        return PinResult::LockedOut;
    }
    let stored = block(async {
        let kr = crate::keyring_open().await?;
        kr.unlock().await.ok();
        let items = kr.search_items(&attrs()).await.ok()?;
        let s = items.first()?.secret().await.ok()?;
        String::from_utf8(s.to_vec()).ok()
    });
    // No answer from the keyring isn't a wrong PIN: the try doesn't count.
    let Some(stored) = stored else { return PinResult::Wrong };
    let mut s = load_state();
    s.failed += 1;
    let fails = s.failed;
    save_state(&s);
    let parts: Vec<&str> = stored.split(':').collect();
    let (right, old) = match parts.as_slice() {
        ["v2", salt, h] => match (hex::decode(salt), guard::pepper(crate::app_id(), false)) {
            (Ok(salt), Some(pepper)) => (hash(&salt, pin, &pepper) == *h, false),
            // Without the pepper the PIN can't be checked: not a counted try.
            _ => {
                let mut s = load_state();
                s.failed = s.failed.saturating_sub(1);
                save_state(&s);
                return PinResult::Wrong;
            }
        },
        [salt, h] => (hex::decode(salt).is_ok_and(|salt| old_hash(&salt, pin) == *h), true),
        _ => (false, false),
    };
    if !right {
        if fails >= MAX_TRIES {
            // 30 s, doubling for every further batch of wrong PINs, capped at 15 minutes.
            let shift = ((fails - MAX_TRIES) / MAX_TRIES).min(5);
            let mut s = load_state();
            s.lockout_remaining = (30_000i64 << shift).min(900_000);
            s.lockout_base = elapsed();
            s.lockout_boot = boot_id();
            save_state(&s);
        }
        save_mark(&load_state());
        return PinResult::Wrong;
    }
    let s = State::default();
    save_state(&s);
    // A check value from an older release is replaced by the stronger one (the old one stays
    // and keeps working when that can't be written now).
    if old && pin.len() >= MIN_PIN {
        let _ = store(pin);
    }
    save_mark(&s);
    super::reset::cancel();
    if pin.len() < MIN_PIN { PinResult::OkShort } else { PinResult::Ok }
}

fn folder_attrs() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", crate::app_id()), ("kind", "locked-folder-pin")])
}

/// The locked folder's PIN, remembered for fingerprint unlock (only after it worked once).
pub fn remember_folder_pin(pin: &str) {
    let pin = pin.to_string();
    block(async move {
        if let Some(kr) = crate::keyring_open().await {
            kr.unlock().await.ok();
            let _ = kr.create_item("ImmichCtrl locked folder", &folder_attrs(), pin.into_bytes(), true).await;
        }
    });
}

/// The PIN isn't there any more on the server: what was remembered of it goes.
pub fn forget_folder_pin() {
    block(async {
        let Some(kr) = crate::keyring_open().await else { return };
        for i in kr.search_items(&folder_attrs()).await.into_iter().flatten() {
            let _ = i.delete().await;
        }
    });
}

pub fn folder_pin() -> Option<String> {
    block(async {
        let kr = crate::keyring_open().await?;
        kr.unlock().await.ok();
        let s = kr.search_items(&folder_attrs()).await.ok()?.first()?.secret().await.ok()?;
        String::from_utf8(s.to_vec()).ok()
    })
}

/// Turns the lock off: the check value, the pepper, the wrong-try count and the keyring's note of
/// the lock all go.
pub fn clear_pin() {
    block(async {
        if let Some(kr) = crate::keyring_open().await {
            let _ = kr.delete(&attrs()).await;
        }
    });
    guard::mark_clear(crate::app_id());
    guard::pepper_clear(crate::app_id());
    let _ = std::fs::remove_file(state_path());
}

/// The phone locked its screen or went to sleep: the lock screen is due again.
pub fn lock_now() {
    UNLOCKED.with(|u| u.set(false));
}

/// Whether the lock screen should show now (on start, or after the "lock again" time away).
pub fn needs_unlock() -> bool {
    let p = crate::data::prefs::load();
    if !p.app_lock {
        return false;
    }
    if !UNLOCKED.with(|u| u.get()) {
        return true;
    }
    match LEFT_AT.with(|l| l.get()) {
        Some(t) if p.app_lock_timeout != u32::MAX => gtk::glib::monotonic_time() / 1_000_000 - t >= p.app_lock_timeout as i64,
        _ => false,
    }
}

pub fn unlocked() {
    UNLOCKED.with(|u| u.set(true));
    LEFT_AT.with(|l| l.set(None));
}

pub fn left_app() {
    LEFT_AT.with(|l| l.set(Some(gtk::glib::monotonic_time() / 1_000_000)));
}

/// Fingerprint check through fprintd (net.reactivated.Fprint), when the phone has it.
pub async fn verify_fingerprint() -> bool {
    use gtk::gio;
    let Ok(conn) = gio::bus_get_future(gio::BusType::System).await else { return false };
    let Ok(dev) = conn
        .call_future(Some("net.reactivated.Fprint"), "/net/reactivated/Fprint/Manager", "net.reactivated.Fprint.Manager", "GetDefaultDevice", None, None, gio::DBusCallFlags::NONE, 5000)
        .await
    else {
        return false;
    };
    let Some((path,)) = dev.get::<(gtk::glib::variant::ObjectPath,)>() else { return false };
    let path = path.as_str().to_string();
    let iface = "net.reactivated.Fprint.Device";
    let user = gtk::glib::user_name().to_string_lossy().to_string();
    if conn.call_future(Some("net.reactivated.Fprint"), &path, iface, "Claim", Some(&(user,).into()), None, gio::DBusCallFlags::NONE, 5000).await.is_err() {
        return false;
    }
    let (tx, rx) = async_channel::bounded::<bool>(1);
    #[allow(deprecated)] // subscribe_to_signal needs a 'static closure type we can't name here
    let sub = conn.signal_subscribe(Some("net.reactivated.Fprint"), Some(iface), Some("VerifyStatus"), Some(&path), None, gio::DBusSignalFlags::NONE, move |_, _, _, _, _, params| {
        if let Some((result, done)) = params.get::<(String, bool)>() {
            if done || result == "verify-match" {
                let _ = tx.try_send(result == "verify-match");
            }
        }
    });
    let started = conn.call_future(Some("net.reactivated.Fprint"), &path, iface, "VerifyStart", Some(&("any",).into()), None, gio::DBusCallFlags::NONE, 5000).await.is_ok();
    let ok = if started {
        futures_util::future::select(Box::pin(rx.recv()), Box::pin(gtk::glib::timeout_future_seconds(30))).await.into_inner_first().unwrap_or(false)
    } else {
        false
    };
    #[allow(deprecated)]
    #[allow(deprecated)]
    conn.signal_unsubscribe(sub);
    let _ = conn.call_future(Some("net.reactivated.Fprint"), &path, iface, "VerifyStop", None, None, gio::DBusCallFlags::NONE, 5000).await;
    let _ = conn.call_future(Some("net.reactivated.Fprint"), &path, iface, "Release", None, None, gio::DBusCallFlags::NONE, 5000).await;
    ok
}

trait FirstOf {
    fn into_inner_first(self) -> Result<bool, ()>;
}
impl<A, B> FirstOf for futures_util::future::Either<(Result<bool, async_channel::RecvError>, A), ((), B)> {
    fn into_inner_first(self) -> Result<bool, ()> {
        match self {
            futures_util::future::Either::Left((r, _)) => r.map_err(|_| ()),
            futures_util::future::Either::Right(_) => Err(()),
        }
    }
}
