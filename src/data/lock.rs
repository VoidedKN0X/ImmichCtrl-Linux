// SPDX-License-Identifier: GPL-3.0-only
//! The app lock (AppLock.kt / LockVault.kt): an app PIN of its own, kept as a salted
//! SHA-256 in the keyring, optional fingerprint unlock through fprintd, and the
//! "lock again" timer.

use std::cell::Cell;
use std::collections::HashMap;

use rand::RngCore;
use sha2::Digest;

pub const MIN_PIN: usize = 4;

thread_local! {
    static LEFT_AT: Cell<Option<i64>> = const { Cell::new(None) };
    static UNLOCKED: Cell<bool> = const { Cell::new(false) };
}

fn attrs() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", crate::app_id()), ("kind", "app-lock")])
}

fn hash(salt: &[u8], pin: &str) -> String {
    // Many rounds, so a copied hash can't be brute-forced quickly.
    let mut h = sha2::Sha256::new().chain_update(salt).chain_update(pin.as_bytes()).finalize().to_vec();
    for _ in 0..100_000 {
        h = sha2::Sha256::digest(&h).to_vec();
    }
    hex::encode(h)
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    crate::rt::rt().block_on(f)
}

pub fn set_pin(pin: &str) -> bool {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let value = format!("{}:{}", hex::encode(salt), hash(&salt, pin));
    block(async {
        let Some(kr) = crate::keyring_open().await else { return false };
        kr.unlock().await.ok();
        kr.create_item(crate::i18n::t("ImmichCtrl app PIN"), &attrs(), value.into_bytes(), true).await.is_ok()
    })
}

pub fn check_pin(pin: &str) -> bool {
    let stored = block(async {
        let kr = crate::keyring_open().await?;
        kr.unlock().await.ok();
        let items = kr.search_items(&attrs()).await.ok()?;
        let s = items.first()?.secret().await.ok()?;
        String::from_utf8(s.to_vec()).ok()
    });
    let Some(stored) = stored else { return false };
    let Some((salt, h)) = stored.split_once(':') else { return false };
    let Ok(salt) = hex::decode(salt) else { return false };
    hash(&salt, pin) == h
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

pub fn folder_pin() -> Option<String> {
    block(async {
        let kr = crate::keyring_open().await?;
        kr.unlock().await.ok();
        let s = kr.search_items(&folder_attrs()).await.ok()?.first()?.secret().await.ok()?;
        String::from_utf8(s.to_vec()).ok()
    })
}

pub fn clear_pin() {
    block(async {
        if let Some(kr) = crate::keyring_open().await {
            let _ = kr.delete(&attrs()).await;
        }
    });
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
