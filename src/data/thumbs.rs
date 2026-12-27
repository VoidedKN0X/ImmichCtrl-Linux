// SPDX-License-Identifier: GPL-3.0-only
//! Thumbnails and previews: fetched once, kept on disk and in memory. Immich serves
//! WebP thumbnails, decoded here (GTK's own loaders may not have WebP).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::api::Client;
use crate::data::kept;
use crate::rt;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Size {
    Thumb,
    Preview,
}

impl Size {
    fn name(self) -> &'static str {
        match self {
            Size::Thumb => "thumbnail",
            Size::Preview => "preview",
        }
    }
}

impl Size {
    /// What may stay decoded in memory, in bytes: about five screens of thumbnails, and the last few
    /// previews (6 MB each). What is on screen stays anyway, the rest is on disk. A limit in pictures
    /// let the viewer's previews pile up to gigabytes.
    fn budget(self) -> usize {
        match self {
            Size::Thumb => 64 << 20,
            Size::Preview => 32 << 20,
        }
    }
}

/// Pictures in memory, the least recently used first out when `bytes` goes over the budget.
struct Recent<T> {
    items: HashMap<String, (T, usize)>,
    order: VecDeque<String>,
    bytes: usize,
}

impl<T> Default for Recent<T> {
    fn default() -> Self {
        Self { items: HashMap::new(), order: VecDeque::new(), bytes: 0 }
    }
}

impl<T: Clone> Recent<T> {
    fn get(&mut self, id: &str) -> Option<T> {
        let t = self.items.get(id)?.0.clone();
        if let Some(i) = self.order.iter().rposition(|x| x == id) {
            if let Some(k) = self.order.remove(i) {
                self.order.push_back(k);
            }
        }
        Some(t)
    }

    fn drop(&mut self, id: &str) {
        if let Some((_, n)) = self.items.remove(id) {
            self.bytes -= n;
            self.order.retain(|x| x != id);
        }
    }

    fn put(&mut self, id: &str, t: T, size: usize, budget: usize) {
        if let Some((_, old)) = self.items.insert(id.to_string(), (t, size)) {
            self.bytes -= old;
            self.order.retain(|x| x != id);
        }
        self.order.push_back(id.to_string());
        self.bytes += size;
        while self.bytes > budget && self.order.len() > 1 {
            let Some(old) = self.order.pop_front() else { break };
            if let Some((_, n)) = self.items.remove(&old) {
                self.bytes -= n;
            }
        }
    }
}

thread_local! {
    static MEM: RefCell<HashMap<Size, Recent<gdk::Texture>>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<HashMap<(String, Size), Vec<Box<dyn FnOnce(Option<gdk::Texture>)>>>> = RefCell::new(HashMap::new());
}

/// Photos of the locked folder: never written to this phone, and forgotten on leaving it.
static PRIVATE: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

pub fn keep_private(ids: impl Iterator<Item = String>) {
    PRIVATE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().extend(ids);
}

pub fn is_private(id: &str) -> bool {
    PRIVATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|p| p.contains(id))
}

/// Where a video is kept to play it: private ones in the memory-backed runtime folder only.
/// `size` 0: the whole video.
pub fn video_path(owner: &str, id: &str, size: u32) -> PathBuf {
    let dir = if is_private(id) { glib::user_runtime_dir().join("immichctrl-locked") } else { kept::cache(owner).join("video") };
    dir.join(if size == 0 { format!("{id}.mp4") } else { format!("{id}-{size}.mp4") })
}

/// Takes everything the app kept of these photos off the phone: pictures in memory, thumbnails,
/// previews, fetched videos and copies in offline albums.
pub fn forget(ids: &[String]) {
    MEM.with(|m| m.borrow_mut().values_mut().for_each(|r| ids.iter().for_each(|i| r.drop(i))));
    for dir in ["thumbnail", "preview"].into_iter().flat_map(kept::everywhere) {
        for id in ids {
            let _ = std::fs::remove_file(dir.join(id));
        }
    }
    for dir in kept::everywhere("video") {
        for id in ids {
            let _ = std::fs::remove_file(dir.join(format!("{id}.mp4")));
            for size in super::stream::SIZES {
                let _ = std::fs::remove_file(dir.join(format!("{id}-{size}.mp4")));
            }
        }
    }
    crate::data::offline::drop_photos(ids);
}

/// The locked folder is closed: its pictures leave the memory, its videos the runtime folder.
pub fn forget_private() {
    let ids: Vec<String> = PRIVATE.lock().unwrap_or_else(|e| e.into_inner()).take().into_iter().flatten().collect();
    MEM.with(|m| m.borrow_mut().values_mut().for_each(|r| ids.iter().for_each(|i| r.drop(i))));
    let _ = std::fs::remove_dir_all(glib::user_runtime_dir().join("immichctrl-locked"));
}

/// Another account is in use, or none: no picture of the last one stays in memory.
pub fn forget_memory() {
    MEM.with(|m| m.borrow_mut().clear());
}

pub fn cached(id: &str, size: Size) -> Option<gdk::Texture> {
    MEM.with(|m| m.borrow_mut().entry(size).or_default().get(id))
}

fn remember(id: &str, size: Size, tex: &gdk::Texture) {
    let bytes = tex.width() as usize * tex.height() as usize * 4;
    MEM.with(|m| m.borrow_mut().entry(size).or_default().put(id, tex.clone(), bytes, size.budget()));
}

/// Decodes image bytes (WebP, JPEG, PNG) into a texture. Runs off the main thread.
fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    Some((img.width(), img.height(), img.into_raw()))
}

fn to_texture(w: u32, h: u32, rgba: Vec<u8>) -> gdk::Texture {
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(rgba), (w * 4) as usize).upcast()
}

/// Gets the texture for `id`, calling `done` on the main loop (immediately when cached).
pub fn load(client: &Client, id: &str, size: Size, done: impl FnOnce(Option<gdk::Texture>) + 'static) {
    if let Some(t) = cached(id, size) {
        done(Some(t));
        return;
    }
    let key = (id.to_string(), size);
    let first = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let waiting = p.entry(key.clone()).or_default();
        waiting.push(Box::new(done));
        waiting.len() == 1
    });
    if !first {
        return;
    }
    let (client, id2) = (client.clone(), id.to_string());
    let private = is_private(id);
    rt::spawn_local(async move {
        let decoded = rt::run(async move {
            if private {
                let b = client.bytes(&format!("/assets/{id2}/thumbnail"), &[("size", size.name())]).await.ok()?;
                return tokio::task::spawn_blocking(move || decode(&b)).await.ok().flatten();
            }
            let (root, name) = (kept::cache(&client.owner), format!("{}/{id2}", size.name()));
            let bytes = match tokio::fs::read(root.join(&name)).await {
                Ok(b) => b,
                Err(_) => {
                    let b = client.bytes(&format!("/assets/{id2}/thumbnail"), &[("size", size.name())]).await.ok()?;
                    let b2 = b.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        // (Not when it went into the locked folder in the meantime.)
                        if !is_private(&id2) && kept::write(&root, &name, &b2) {
                            kept::wrote(b2.len());
                        }
                    })
                    .await;
                    b
                }
            };
            tokio::task::spawn_blocking(move || decode(&bytes)).await.ok().flatten()
        })
        .await;
        let tex = decoded.map(|(w, h, px)| to_texture(w, h, px));
        // Not when the locked folder was closed in the meantime.
        if let Some(t) = tex.as_ref().filter(|_| !private || is_private(&key.0)) {
            remember(&key.0, size, t);
        }
        #[cfg(feature = "testhooks")]
        crate::ui::frametest::note(|| "thumb".into());
        let waiters = PENDING.with(|p| p.borrow_mut().remove(&key)).unwrap_or_default();
        for w in waiters {
            w(tex.clone());
        }
    });
}


#[cfg(test)]
mod tests {
    use super::Recent;

    #[test]
    fn memory_stays_within_the_budget() {
        let mut r = Recent::default();
        for i in 0..10 {
            r.put(&i.to_string(), i, 10, 35);
        }
        assert_eq!((r.bytes, r.items.len(), r.order.len()), (30, 3, 3));
        // Used again: stays, the next one goes.
        assert_eq!(r.get("7"), Some(7));
        r.put("x", 99, 10, 35);
        assert_eq!((r.get("7"), r.get("8"), r.get("x")), (Some(7), None, Some(99)));
        // The same picture again counts once; one over the budget by itself is kept until the next.
        r.put("x", 98, 10, 35);
        assert_eq!(r.bytes, 30);
        r.put("big", 1, 100, 35);
        assert_eq!((r.bytes, r.items.len()), (100, 1));
        r.put("y", 2, 10, 35);
        assert_eq!((r.bytes, r.items.len()), (10, 1));
        // Forgotten (moved into the locked folder): gone, also from the count.
        r.drop("y");
        r.drop("never there");
        assert_eq!((r.bytes, r.items.len(), r.order.len()), (0, 0, 0));
    }
}
