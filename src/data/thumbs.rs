// SPDX-License-Identifier: GPL-3.0-only
//! Thumbnails and previews: fetched once, kept on disk and in memory. Immich serves
//! WebP thumbnails, decoded here (GTK's own loaders may not have WebP).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use gtk::{gdk, glib};

use crate::api::Client;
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

const MEMORY_ITEMS: usize = 600;

thread_local! {
    static MEM: RefCell<(HashMap<(String, Size), gdk::Texture>, VecDeque<(String, Size)>)> = RefCell::new((HashMap::new(), VecDeque::new()));
    static PENDING: RefCell<HashMap<(String, Size), Vec<Box<dyn FnOnce(Option<gdk::Texture>)>>>> = RefCell::new(HashMap::new());
}

fn disk_path(id: &str, size: Size) -> PathBuf {
    glib::user_cache_dir().join("immichctrl").join(size.name()).join(id)
}

pub fn cached(id: &str, size: Size) -> Option<gdk::Texture> {
    MEM.with(|m| m.borrow().0.get(&(id.to_string(), size)).cloned())
}

fn remember(id: &str, size: Size, tex: &gdk::Texture) {
    MEM.with(|m| {
        let mut m = m.borrow_mut();
        let key = (id.to_string(), size);
        if m.0.insert(key.clone(), tex.clone()).is_none() {
            m.1.push_back(key);
        }
        while m.1.len() > MEMORY_ITEMS {
            if let Some(old) = m.1.pop_front() {
                m.0.remove(&old);
            }
        }
    });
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
    rt::spawn_local(async move {
        let decoded = rt::run(async move {
            let path = disk_path(&id2, size);
            let bytes = match tokio::fs::read(&path).await {
                Ok(b) => b,
                Err(_) => {
                    let b = client.bytes(&format!("/assets/{id2}/thumbnail"), &[("size", size.name())]).await.ok()?;
                    if let Some(d) = path.parent() {
                        let _ = tokio::fs::create_dir_all(d).await;
                    }
                    let _ = tokio::fs::write(&path, &b).await;
                    b
                }
            };
            tokio::task::spawn_blocking(move || decode(&bytes)).await.ok().flatten()
        })
        .await;
        let tex = decoded.map(|(w, h, px)| to_texture(w, h, px));
        if let Some(t) = &tex {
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

use gtk::prelude::*;
