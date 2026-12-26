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
//! - With a lock on, setting another PIN and turning it off need the current PIN ([Proof]).
//! - That a lock is set is also kept in the keyring, so editing the files doesn't turn it off, and a damaged
//!   or missing one never does (lockstate.rs, intact.rs).

use std::cell::Cell;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};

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

/// How often the app was locked: what was proved before doesn't count after it.
static LOCKS: AtomicU32 = AtomicU32::new(0);

/// The current PIN was entered, since the app was last locked. Only [prove] makes one, and what it allows
/// uses it up.
pub struct Proof(u32);

impl Proof {
    fn holds(&self) -> bool {
        self.0 == LOCKS.load(SeqCst)
    }
}

/// [check_pin], with the proof when it was right.
pub fn prove(pin: &str) -> (PinResult, Option<Proof>) {
    let at = LOCKS.load(SeqCst);
    let r = check_pin(pin);
    let right = matches!(r, PinResult::Ok | PinResult::OkShort);
    (r, right.then_some(Proof(at)))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Change {
    Done,
    /// The keyring didn't answer, or it couldn't be saved. The lock is as it was.
    Failed,
    /// There is a lock, and its PIN wasn't entered since the app was last locked.
    NotAllowed,
}

fn allowed(on: bool, proof: Option<Proof>) -> bool {
    !on || proof.is_some_and(|p| p.holds())
}

/// Sets the PIN; with a lock on only with the proof of the current one. Slow on purpose; call it off the
/// main thread.
pub fn set_pin(pin: &str, proof: Option<Proof>) -> Change {
    if !allowed(enabled(), proof) {
        return Change::NotAllowed;
    }
    if pin.len() < MIN_PIN || !pin.chars().all(|c| c.is_ascii_digit()) {
        return Change::Failed;
    }
    // A new lock starts without the fingerprint, whatever was chosen before it.
    if !enabled() && crate::data::prefs::load().app_lock_fingerprint {
        fingerprint(false);
    }
    if !store(pin) {
        return Change::Failed;
    }
    // (The new PIN is in the keyring already: when the lock was on, it holds, saved here or not.)
    let on = FILE.by_pin(|_| {}) || enabled();
    if on {
        save_mark();
        crate::data::prefs::save(&crate::data::prefs::load());
    }
    if on { Change::Done } else { Change::Failed }
}

/// Turns the lock off, with the proof of its PIN (on a thread: it waits for the keyring).
pub fn turn_off(proof: Proof) -> Change {
    if !allowed(true, Some(proof)) {
        return Change::NotAllowed;
    }
    if clear_pin() { Change::Done } else { Change::Failed }
}

/// A finger may open the app from now on: only with the proof of the lock's PIN.
pub fn allow_fingerprint(proof: Proof) -> Change {
    if !enabled() || !allowed(true, Some(proof)) {
        return Change::NotAllowed;
    }
    fingerprint(true);
    Change::Done
}

fn fingerprint(on: bool) {
    let mut p = crate::data::prefs::load();
    p.app_lock_fingerprint = on;
    crate::data::prefs::save(&p);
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

/// What the keyring keeps of the lock.
trait Kept {
    fn clear_mark(&self) -> bool;
    fn save_mark(&self);
    fn clear_pin(&self);
    fn clear_pepper(&self);
}

struct Keyring;

impl Kept for Keyring {
    fn clear_mark(&self) -> bool {
        guard::mark_clear(crate::app_id())
    }
    fn save_mark(&self) {
        save_mark()
    }
    fn clear_pin(&self) {
        let _ = block(guard::keyring(crate::app_id(), PIN, guard::Secret::Delete));
    }
    fn clear_pepper(&self) {
        guard::pepper_clear(crate::app_id());
    }
}

/// Cut off anywhere, the lock is off, or on with the PIN that opens it.
fn take_off(file: &LockFile<State>, kept: &impl Kept) -> bool {
    // The note first: alone it would bring the lock back, with no PIN that opens it.
    if !kept.clear_mark() {
        return false;
    }
    if !file.turn_off() {
        kept.save_mark();
        return false;
    }
    kept.clear_pin();
    kept.clear_pepper();
    true
}

/// Turns the lock off without asking (for the reset; [turn_off] is the one for a screen): the check value,
/// the pepper, the wrong-try count and the keyring's note of the lock all go. False: the keyring didn't
/// answer, and the lock is still on.
pub(super) fn clear_pin() -> bool {
    let off = take_off(&FILE, &Keyring);
    if off {
        fingerprint(false);
    }
    off
}

/// The phone locked its screen or went to sleep: the lock screen is due again.
pub fn lock_now() {
    UNLOCKED.with(|u| u.set(false));
    locked();
}

/// The lock screen shows: what was proved before doesn't count any more.
pub fn locked() {
    LOCKS.fetch_add(1, SeqCst);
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
    verify_fingerprint_until(std::future::pending()).await
}

/// The same, given up when `left` comes: the reader is stopped and free again.
pub async fn verify_fingerprint_until(left: impl std::future::Future<Output = ()>) -> bool {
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
        futures_util::future::select(Box::pin(rx.recv()), Box::pin(async {
            futures_util::future::select(Box::pin(gtk::glib::timeout_future_seconds(30)), Box::pin(left)).await;
        }))
        .await
        .into_inner_first().unwrap_or(false)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeSet;

    #[test]
    fn a_lock_changes_only_with_its_pin_entered_since_it_was_last_locked() {
        assert!(allowed(false, None));
        assert!(!allowed(true, None));
        let now = || Proof(LOCKS.load(SeqCst));
        assert!(allowed(true, Some(now())));
        let old = now();
        locked();
        assert!(!allowed(true, Some(old)));
        assert_eq!(turn_off(Proof(LOCKS.load(SeqCst).wrapping_sub(1))), Change::NotAllowed);
    }

    /// The keyring of an app with a lock; everything stops when `steps` are used up, before or after
    /// a change.
    struct Fake {
        items: RefCell<BTreeSet<&'static str>>,
        steps: Cell<u32>,
    }

    impl Fake {
        fn step(&self) {
            if self.steps.get() == 0 {
                std::panic::panic_any("cut off");
            }
            self.steps.set(self.steps.get() - 1);
        }
    }

    impl Kept for Fake {
        fn clear_mark(&self) -> bool {
            self.step();
            self.items.borrow_mut().remove("mark");
            self.step();
            true
        }
        fn save_mark(&self) {
            self.step();
            self.items.borrow_mut().insert("mark");
            self.step();
        }
        fn clear_pin(&self) {
            self.step();
            self.items.borrow_mut().remove(PIN);
            self.step();
        }
        fn clear_pepper(&self) {
            self.step();
            self.items.borrow_mut().remove("pepper");
            self.step();
        }
    }

    #[test]
    fn turning_off_cut_off_anywhere_loses_nothing() {
        let d = std::env::temp_dir().join(format!("immichctrl-off-{}", std::process::id()));
        for steps in 0..=6 {
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let open = || LockFile::<State>::new(d.join("lock.json"), None, true, || 1000, || "boot".into());
            let file = open();
            assert!(file.by_pin(|_| {}) && file.status() == Start::Locked);
            let k = Fake { items: RefCell::new(["mark", PIN, "pepper", FOLDER, "sign-in"].into()), steps: Cell::new(steps) };
            let whole = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| take_off(&file, &k))).is_ok_and(|off| off);
            assert_eq!(whole, steps == 6);
            // The next start: read anew from what is there.
            let items = k.items.borrow();
            let on = open().status() != Start::Open;
            assert!(!on || (items.contains(PIN) && items.contains("pepper")), "a lock that no PIN opens after {steps}");
            assert!(on || !items.contains("mark"), "the note would bring the lock back after {steps}");
            // (The note first, then the file; both before the PIN.)
            assert_eq!(on, steps < 2);
            assert!(items.contains(FOLDER) && items.contains("sign-in"));
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
