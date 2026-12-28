// SPDX-License-Identifier: GPL-3.0-only
//! Offline albums (OfflineStore.kt): an album's photos kept on the phone. Each album's
//! list (its name and which photos are in it) is sealed with AES-256-GCM under a data
//! key kept in the keyring; the photos themselves are ordinary files in the app's data.

use std::path::PathBuf;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::data::kept;

const MARKER: &[u8] = b"IMMICHCTRL-REST1";

#[derive(Clone, Serialize, Deserialize)]
pub struct OfflineAlbum {
    pub id: String,
    pub name: String,
    pub files: Vec<String>,
}

fn root(owner: &str) -> PathBuf {
    kept::data(owner).join("offline")
}

/// Where versions before accounts were kept apart put them.
fn old_root() -> PathBuf {
    gtk::glib::user_data_dir().join("immichctrl").join("offline")
}

/// An album's id as the name of its folder.
fn folder(id: &str) -> String {
    crate::data::files::safe_name(id, "album")
}

/// The folder for this album's photos, made if needed (not once the account is signed out).
pub fn make(owner: &str, id: &str) -> std::io::Result<PathBuf> {
    kept::make(&kept::data(owner), &format!("offline/{}", folder(id)))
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
    let _one_at_a_time = GETTING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = *KEY.lock().unwrap_or_else(|e| e.into_inner()) {
        return Some(k);
    }
    let label = crate::i18n::t("ImmichCtrl offline albums").to_string();
    let k = block(async move {
        use crate::data::guard::{keyring, Secret};
        let id = crate::app_id();
        // (No answer is never "there is none": a new key in its place would shut every album.)
        if let Some(k) = keyring(id, "data-key", Secret::GetKey).await? {
            return <[u8; 32]>::try_from(k).map_err(|_| ());
        }
        let mut k = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut k);
        keyring(id, "data-key", Secret::PutNew { label, value: k.to_vec() }).await?;
        // Only one that reads back is used.
        match keyring(id, "data-key", Secret::GetKey).await? {
            Some(b) if b == k => Ok(k),
            _ => Err(()),
        }
    })
    .ok()?;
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

pub fn save(owner: &str, album: &OfflineAlbum) -> std::io::Result<()> {
    let json = serde_json::to_vec(album).unwrap_or_default();
    // (Without the key it isn't written: never a plain list in the place of a sealed one.)
    let Some(sealed) = seal(&json) else { return Err(std::io::Error::other(crate::api::Said::t("This phone's keyring isn't answering, so this can't be saved now. Try again in a moment."))) };
    if kept::write_checked(&kept::data(owner), &format!("offline/{}/album.json", folder(&album.id)), &sealed) {
        Ok(())
    } else {
        Err(std::io::ErrorKind::NotFound.into())
    }
}

fn read(dir: &std::path::Path) -> Option<OfflineAlbum> {
    let mut a: OfflineAlbum = serde_json::from_slice(&open(&std::fs::read(dir.join("album.json")).ok()?)?).ok()?;
    // The photos are next to the list, also when the folder has moved since.
    a.files = a.files.iter().filter_map(|f| Some(dir.join(std::path::Path::new(f).file_name()?))).filter(|f| f.exists()).map(|f| f.display().to_string()).collect();
    Some(a)
}

/// Every offline album of this account (a sealed list that can't be opened is left alone and not listed).
pub fn list(owner: &str) -> Vec<OfflineAlbum> {
    std::fs::read_dir(root(owner)).into_iter().flatten().flatten().filter_map(|e| read(&e.path())).collect()
}

/// There are albums here that can't be listed while the keyring keeps their key to itself.
pub fn shut(owner: &str) -> bool {
    let sealed = |d: PathBuf| std::fs::read(d.join("album.json")).is_ok_and(|b| b.starts_with(MARKER));
    std::fs::read_dir(root(owner)).into_iter().flatten().flatten().any(|e| sealed(e.path())) && data_key().is_none()
}

/// Removes these photos' files from every offline album (they went into the locked folder).
pub fn drop_photos(ids: &[String]) {
    let roots = std::fs::read_dir(old_root().with_file_name("accounts")).into_iter().flatten().flatten().map(|a| a.path().join("offline")).chain([old_root()]);
    for f in roots.filter_map(|r| std::fs::read_dir(r).ok()).flatten().flatten().filter_map(|d| std::fs::read_dir(d.path()).ok()).flatten().flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        if ids.iter().any(|i| name.strip_prefix(i.as_str()).is_some_and(|r| r.starts_with('-'))) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

pub fn remove(owner: &str, id: &str) {
    let _ = std::fs::remove_dir_all(root(owner).join(folder(id)));
}

/// Albums from a version that didn't note whose they are go to the account whose server has them. One that
/// no signed-in account can open (kept by somebody who signed out since) goes to the phone's trash. While
/// a server can't be asked, they stay where they are and aren't listed.
pub async fn adopt_old(clients: &[crate::api::Client]) {
    let gone = |p: &std::path::Path| gtk::gio::prelude::FileExt::trash(&gtk::gio::File::for_path(p), gtk::gio::Cancellable::NONE).is_ok();
    adopt_in(&old_root(), clients, &gone).await
}

async fn adopt_in(old: &std::path::Path, clients: &[crate::api::Client], trash: &(dyn Fn(&std::path::Path) -> bool + Sync)) {
    let dirs: Vec<PathBuf> = std::fs::read_dir(old).into_iter().flatten().flatten().map(|e| e.path()).collect();
    for dir in dirs {
        let id = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
        let (mut whose, mut sure) = (None, !clients.is_empty());
        for c in clients {
            match c.album(&id).await {
                Ok(a) if a.id == id => {
                    whose = Some(c.owner.clone());
                    break;
                }
                // Immich says 400 for an album that isn't there or isn't yours. Anything else (a page of
                // something in between, a server that doesn't know the call) says nothing about the album.
                Err(e) if e.downcast_ref::<crate::api::ApiError>().is_some_and(|e| e.told && e.status.as_u16() == 400) => {}
                _ => sure = false,
            }
        }
        match whose {
            Some(owner) => {
                if let Ok(to) = make(&owner, &id) {
                    // (Onto the empty folder just made; one that has photos already stays as it is.)
                    if let Err(e) = std::fs::rename(&dir, &to) {
                        tracing::warn!("offline album not taken over: {e}");
                    }
                }
            }
            None if sure => {
                trash(&dir);
            }
            None => {}
        }
    }
    let _ = std::fs::remove_dir(old); // (only when empty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::fake::{serve, Answer};

    #[tokio::test]
    async fn old_albums_find_their_account() {
        let _turn = kept::TURN.lock().await;
        // (Next to where they go: they are moved, not copied.)
        let d = old_root().with_file_name(format!("offline-test-{}", std::process::id()));
        for a in ["mine", "theirs", "unknown"] {
            std::fs::create_dir_all(d.join(a)).unwrap();
            std::fs::write(d.join(a).join("p1-a.jpg"), b"x").unwrap();
        }
        let trashed = std::sync::Mutex::new(vec![]);
        let trash = |p: &std::path::Path| {
            trashed.lock().unwrap().push(p.file_name().unwrap().to_string_lossy().to_string());
            std::fs::remove_dir_all(p).is_ok()
        };
        let has = |id: &'static str, owner: &str| {
            let mut c = serve(move |_, path, _| if path.contains(id) { Answer::Json(200, format!(r#"{{"id":"{id}","albumName":"A"}}"#)) } else { Answer::Json(400, r#"{"message":"Not found or no album.read access"}"#.into()) }).client;
            c.owner = owner.into();
            c
        };
        let (a, b) = (kept::mark("offline-test-a"), kept::mark("offline-test-b"));
        kept::open(&a);
        kept::open(&b);
        // A server that doesn't answer: nothing is thrown away.
        let dead = serve(|_, _, _| Answer::HangUp).client;
        adopt_in(&d, &[has("mine", &a), dead], &trash).await;
        assert!(root(&a).join("mine/p1-a.jpg").exists() && !d.join("mine").exists());
        assert!(d.join("theirs/p1-a.jpg").exists() && d.join("unknown/p1-a.jpg").exists() && trashed.lock().unwrap().is_empty());
        // Refusals that aren't Immich's word about the album: they stay too.
        for (code, body) in [(404, r#"{"message":"Cannot GET /api/albums/unknown"}"#), (404, "<html>"), (400, "<html>"), (403, "{}")] {
            adopt_in(&d, &[serve(move |_, _, _| Answer::Json(code, body.into())).client], &trash).await;
            assert!(d.join("unknown/p1-a.jpg").exists() && trashed.lock().unwrap().is_empty(), "{code} {body}");
        }
        // Nobody signed in: not known either.
        adopt_in(&d, &[], &trash).await;
        assert!(d.join("unknown").exists());
        adopt_in(&d, &[has("mine", &a), has("theirs", &b)], &trash).await;
        assert!(root(&b).join("theirs/p1-a.jpg").exists());
        assert_eq!(*trashed.lock().unwrap(), ["unknown"]);
        assert!(!d.exists());
        // Each account sees its own only.
        save(&b, &OfflineAlbum { id: "theirs".into(), name: "T".into(), files: vec!["/old/place/p1-a.jpg".into()] }).ok();
        kept::forget(&a);
        assert!(!root(&a).exists() && root(&b).join("theirs/p1-a.jpg").exists());
        kept::forget(&b);
        assert!(!root(&b).exists());
    }
}
