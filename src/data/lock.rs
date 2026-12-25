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
//! - That a lock is set is also kept in the keyring, so editing the files doesn't turn it off, and a damaged
//!   or missing one never does (lockstate.rs, intact.rs).

use std::cell::Cell;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::data::guard;
use crate::data::intact::Start;
use crate::data::lockstate::{Counter, LockFile, Record};

pub const MIN_PIN: usize = 6;
const ROUNDS: u32 = 600_000;
const MAX_TRIES: u32 = 5;

thread_local! {
    static UNLOCKED: Cell<bool> = const { Cell::new(false) };
}

/// The keyring items: the PIN's check value, and the locked folder's PIN.
const PIN: &str = "app-lock";
const FOLDER: &str = "locked-folder-pin";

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
    /// The switch. (Versions up to 1.0.17 had it in the settings: none here.)
    app_lock: Option<bool>,
    failed: u32,
    lockout_remaining: i64,
    lockout_base: i64,
    lockout_boot: String,
}

impl Record for State {
    fn on(&self) -> Option<bool> {
        self.app_lock
    }
    fn turn_on(&mut self) {
        self.app_lock = Some(true);
    }
    fn off() -> Self {
        State { app_lock: Some(false), ..Default::default() }
    }
    fn counter(&self) -> Counter {
        Counter { failed: self.failed, wait: self.lockout_remaining, base: self.lockout_base, boot: self.lockout_boot.clone() }
    }
    fn set_counter(&mut self, c: Counter) {
        (self.failed, self.lockout_remaining, self.lockout_base, self.lockout_boot) = (c.failed, c.wait, c.base, c.boot);
    }
    fn pin_used(&mut self, _: i64, _: String) {}
}

/// lock.json (lockstate.rs).
static FILE: LazyLock<LockFile<State>> = LazyLock::new(|| {
    let config = gtk::glib::user_config_dir().join("immichctrl");
    // Data from before: anything else in the app's own folders.
    let others = |d: std::fs::ReadDir| d.flatten().any(|e| !e.file_name().to_string_lossy().starts_with("lock.json"));
    let used = [&config, &gtk::glib::user_data_dir().join("immichctrl")].iter().any(|d| std::fs::read_dir(d).is_ok_and(others));
    LockFile::new(config.join("lock.json"), Some(crate::data::prefs::old_lock), used, elapsed, boot_id)
});
/// The right PIN opened, but that couldn't be saved.
static UNSAVED: AtomicBool = AtomicBool::new(false);

/// First of all, before anything is written.
pub fn begin() {
    LazyLock::force(&FILE);
}

/// The lock is on, or it isn't known yet ([asking]).
pub fn enabled() -> bool {
    FILE.status() != Start::Open
}

/// Whether there is a lock can't be read, and the keyring hasn't answered yet.
pub fn asking() -> bool {
    FILE.status() == Start::AskKeyring
}

pub fn take_unsaved() -> bool {
    UNSAVED.swap(false, SeqCst)
}

/// The lock is off because its file was damaged and the keyring knew of no lock.
pub fn lost() -> bool {
    FILE.lost() && !enabled()
}

/// "Forgot PIN?", when everything else is gone.
pub fn forget() -> bool {
    FILE.forget()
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

fn save_mark() {
    guard::mark_save(crate::app_id(), &FILE.mark());
}

/// Milliseconds of wrong-PIN wait left (0 when none).
pub fn lockout_remaining() -> i64 {
    FILE.wait_left()
}

/// Call at start and for "Try again" (on a thread: it asks the keyring): a lock the keyring knows of is on
/// even when the files say otherwise (or can't be read), and the larger wrong-PIN count and wait win.
/// Afterwards what shows is looked at again.
pub fn reconcile() {
    if let Ok(mark) = guard::mark_load(crate::app_id()) {
        // (Asked only when it matters: a lock from before there was a mark.)
        let kept = mark.is_none() && asking() && !matches!(block(guard::keyring(crate::app_id(), PIN, guard::Secret::Get)), Ok(None));
        FILE.settle(mark.as_ref(), kept);
        if mark.is_none() && enabled() {
            save_mark();
        }
    }
    FILE.take_over();
    crate::data::prefs::repair();
}

fn store(pin: &str) -> bool {
    let Ok(Some(pepper)) = guard::pepper(crate::app_id(), true) else { return false };
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let value = format!("v2:{}:{}", hex::encode(salt), hash(&salt, pin, &pepper));
    block(guard::keyring(crate::app_id(), PIN, guard::Secret::Put { label: crate::i18n::t("ImmichCtrl app PIN").into(), value: value.into_bytes() })).is_ok()
}

/// Sets (or changes) the PIN. Slow on purpose; call it off the main thread.
pub fn set_pin(pin: &str) -> bool {
    if pin.len() < MIN_PIN || !pin.chars().all(|c| c.is_ascii_digit()) || !store(pin) {
        return false;
    }
    // (The new PIN is in the keyring already: when the lock was on, it holds, saved here or not.)
    let on = FILE.by_pin(|_| {}) || enabled();
    if on {
        save_mark();
        crate::data::prefs::save(&crate::data::prefs::load());
    }
    on
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum PinResult {
    Ok,
    /// Right, but shorter than [MIN_PIN] (set with an older release): choose a new one.
    OkShort,
    Wrong,
    LockedOut,
    /// The keyring didn't answer, so the PIN couldn't be checked. Not counted.
    NoKeyring,
    /// What the PIN is checked with is gone from the keyring. The PIN isn't wrong; not counted.
    KeyGone,
}

/// Checks `pin` (slow on purpose; call it off the main thread). Every try is counted before it's
/// checked.
pub fn check_pin(pin: &str) -> PinResult {
    if lockout_remaining() > 0 {
        return PinResult::LockedOut;
    }
    // No answer from the keyring isn't a wrong PIN: the try doesn't count.
    // (Said soon: other questions of the start may be waiting for it too.)
    let ask = async { tokio::time::timeout(std::time::Duration::from_secs(6), guard::keyring(crate::app_id(), PIN, guard::Secret::Get)).await.unwrap_or(Err(())) };
    let stored = match block(ask) {
        Ok(Some(v)) => String::from_utf8(v).unwrap_or_default(),
        Ok(None) => return PinResult::KeyGone,
        Err(()) => return PinResult::NoKeyring,
    };
    let (fails, counted) = FILE.count();
    let parts: Vec<&str> = stored.split(':').collect();
    let (right, old) = match parts.as_slice() {
        ["v2", salt, h] => match (hex::decode(salt), guard::pepper(crate::app_id(), false)) {
            (Ok(salt), Ok(Some(pepper))) => (hash(&salt, pin, &pepper) == *h, false),
            // Without the pepper the PIN can't be checked: not a counted try.
            (_, r) => {
                FILE.uncount(counted);
                return if r.is_err() { PinResult::NoKeyring } else { PinResult::KeyGone };
            }
        },
        [salt, h] => (hex::decode(salt).is_ok_and(|salt| old_hash(&salt, pin) == *h), true),
        _ => (false, false),
    };
    if !right {
        // 30 s after five, doubling for every further batch of wrong PINs, capped at 15 minutes.
        let wait = if fails >= MAX_TRIES { (30_000i64 << ((fails - MAX_TRIES) / MAX_TRIES).min(5)).min(900_000) } else { 0 };
        FILE.wrong(wait, counted);
        save_mark();
        return PinResult::Wrong;
    }
    if !FILE.by_pin(|_| {}) {
        UNSAVED.store(true, SeqCst);
    }
    // A check value from an older release is replaced by the stronger one (the old one stays
    // and keeps working when that can't be written now).
    if old && pin.len() >= MIN_PIN {
        let _ = store(pin);
    }
    save_mark();
    super::reset::cancel();
    if pin.len() < MIN_PIN { PinResult::OkShort } else { PinResult::Ok }
}

/// The locked folder's PIN, remembered for fingerprint unlock (only after it worked once).
pub fn remember_folder_pin(pin: &str) {
    let _ = block(guard::keyring(crate::app_id(), FOLDER, guard::Secret::Put { label: "ImmichCtrl locked folder".into(), value: pin.as_bytes().to_vec() }));
}

/// The PIN isn't there any more on the server: what was remembered of it goes.
pub fn forget_folder_pin() {
    let _ = block(guard::keyring(crate::app_id(), FOLDER, guard::Secret::Delete));
}

/// None: none was remembered, or the keyring didn't answer (then it is typed).
pub fn folder_pin() -> Option<String> {
    String::from_utf8(block(guard::keyring(crate::app_id(), FOLDER, guard::Secret::Get)).ok()??).ok()
}

/// Turns the lock off: the check value, the pepper, the wrong-try count and the keyring's note of
/// the lock all go. False: the keyring didn't answer, and the lock is still on.
pub fn clear_pin() -> bool {
    // The note first: alone it would bring the lock back, with no PIN that opens it.
    if !guard::mark_clear(crate::app_id()) {
        return false;
    }
    if !FILE.turn_off() {
        save_mark();
        return false;
    }
    let _ = block(guard::keyring(crate::app_id(), PIN, guard::Secret::Delete));
    guard::pepper_clear(crate::app_id());
    crate::data::prefs::save(&crate::data::prefs::load());
    true
}

/// The phone locked its screen or went to sleep: the lock screen is due again.
pub fn lock_now() {
    UNLOCKED.with(|u| u.set(false));
}

/// Whether the lock screen should show now (on start, or after the "lock again" time away).
pub fn needs_unlock() -> bool {
    if !enabled() {
        return false;
    }
    let p = crate::data::prefs::load();
    if !UNLOCKED.with(|u| u.get()) {
        return true;
    }
    super::away::must_lock((p.app_lock_timeout != u32::MAX).then_some(p.app_lock_timeout as i64 * 1000))
}

pub fn unlocked() {
    UNLOCKED.with(|u| u.set(true));
    super::away::here();
}

pub use super::away::left as left_app;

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
