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

/// The data key: 32 random bytes, created once, kept in the keyring.
fn data_key() -> Option<[u8; 32]> {
    use std::collections::HashMap;
    crate::rt::rt().block_on(async {
        let kr = oo7::Keyring::new().await.ok()?;
        kr.unlock().await.ok();
        let attrs = HashMap::from([("application", "com.vknxworks.ImmichCtrl"), ("kind", "data-key")]);
        if let Some(item) = kr.search_items(&attrs).await.ok()?.first() {
            let s = item.secret().await.ok()?;
            return s.as_ref().try_into().ok();
        }
        let mut k = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut k);
        kr.create_item(crate::i18n::t("ImmichCtrl offline albums"), &attrs, k.to_vec(), true).await.ok()?;
        Some(k)
    })
}

fn seal(plain: &[u8]) -> Option<Vec<u8>> {
    let key = data_key()?;
    let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher.encrypt(Nonce::from_slice(&nonce), plain).ok()?;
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
    cipher.decrypt(Nonce::from_slice(nonce), ct).ok()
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
        .collect()
}

pub fn remove(id: &str) {
    let _ = std::fs::remove_dir_all(album_dir(id));
}
