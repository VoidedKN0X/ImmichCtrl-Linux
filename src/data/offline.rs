// SPDX-License-Identifier: GPL-3.0-only
//! Offline albums (OfflineStore.kt): an album's photos kept on the phone. Each album's
//! list (its name and which photos are in it) is sealed with AES-256-GCM under a data
//! key kept in the keyring; the photos themselves are ordinary files in the app's data.

use std::path::PathBuf;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};

const MARKER: &[u8] = b"IMMICHCTRL-REST1";

#[derive(Clone, Serialize, Deserialize)]
pub struct OfflineAlbum {
    pub id: String,
    pub name: String,
    pub files: Vec<String>,
}

fn root() -> PathBuf {
    gtk::glib::user_data_dir().join("immichctrl").join("offline")
}

pub fn album_dir(id: &str) -> PathBuf {
    root().join(id)
}

static KEY: std::sync::Mutex<Option<[u8; 32]>> = std::sync::Mutex::new(None);
/// One look-up (and at most one new key) at a time: a save on Tokio and the list on the main
/// thread must not each make (and store) a key, or what the first one sealed can't be opened.
static GETTING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs a keyring future to the end. Inside Tokio (saving an album) on a thread with a runtime of its
/// own: the shared one can't be blocked on from within, and may have every worker waiting.
fn block<T: Send + 'static>(fut: impl std::future::Future<Output = T> + Send + 'static) -> T {
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(fut)).join().expect("keyring thread")
    } else {
        crate::rt::rt().block_on(fut)
    }
}

/// The data key: 32 random bytes, created once, kept in the keyring.
fn data_key() -> Option<[u8; 32]> {
    use std::collections::HashMap;
    let _one_at_a_time = GETTING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = *KEY.lock().unwrap_or_else(|e| e.into_inner()) {
        return Some(k);
    }
    let label = crate::i18n::t("ImmichCtrl offline albums");
    let k = block(async move {
        let kr = crate::keyring_open().await?;
        kr.unlock().await.ok();
        let attrs = HashMap::from([("application", crate::app_id()), ("kind", "data-key")]);
        if let Some(item) = kr.search_items(&attrs).await.ok()?.first() {
            let s = item.secret().await.ok()?;
            return s.as_ref().try_into().ok();
        }
        let mut k = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut k);
        kr.create_item(label, &attrs, k.to_vec(), true).await.ok()?;
        Some(k)
    })?;
    *KEY.lock().unwrap_or_else(|e| e.into_inner()) = Some(k);
    Some(k)
}

fn seal(plain: &[u8]) -> Option<Vec<u8>> {
    let key = data_key()?;
    let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher.encrypt(&Nonce::from(nonce), plain).ok()?;
    let mut out = MARKER.to_vec();
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Some(out)
}

fn open(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(MARKER) {
        return Some(bytes.to_vec()); // an ordinary (unsealed) list
    }
    let key = data_key()?;
    let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
    let rest = &bytes[MARKER.len()..];
    let (nonce, ct) = rest.split_at(12.min(rest.len()));
    // A cut-off file is unreadable, not a crash.
    let nonce = Nonce::try_from(nonce).ok()?;
    cipher.decrypt(&nonce, ct).ok()
}

pub fn save(album: &OfflineAlbum) -> std::io::Result<()> {
    let dir = album_dir(&album.id);
    std::fs::create_dir_all(&dir)?;
    let json = serde_json::to_vec(album).unwrap_or_default();
    let sealed = seal(&json).unwrap_or(json);
    let tmp = dir.join("album.json.tmp");
    std::fs::write(&tmp, &sealed)?;
    std::fs::rename(tmp, dir.join("album.json"))
}

/// Every offline album (a sealed list that can't be opened is left alone and not listed).
pub fn list() -> Vec<OfflineAlbum> {
    let Ok(rd) = std::fs::read_dir(root()) else { return vec![] };
    rd.flatten()
        .filter_map(|e| std::fs::read(e.path().join("album.json")).ok())
        .filter_map(|b| open(&b))
        .filter_map(|j| serde_json::from_slice(&j).ok())
        .map(|mut a: OfflineAlbum| {
            a.files.retain(|f| std::path::Path::new(f).exists());
            a
        })
        .collect()
}

/// Removes these photos' files from every offline album (they went into the locked folder).
pub fn drop_photos(ids: &[String]) {
    let Ok(rd) = std::fs::read_dir(root()) else { return };
    for f in rd.flatten().filter_map(|d| std::fs::read_dir(d.path()).ok()).flatten().flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        if ids.iter().any(|i| name.strip_prefix(i.as_str()).is_some_and(|r| r.starts_with('-'))) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

pub fn remove(id: &str) {
    let _ = std::fs::remove_dir_all(album_dir(id));
}
