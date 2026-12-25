// SPDX-License-Identifier: GPL-3.0-only
//! GTK's own player goes on when the app lock or another app covers it. These pause it then, and let it go on
//! from the same place afterwards, only if it was playing. (With covered.rs; the same file in every app that
//! plays with gtk::Video or gtk::MediaFile: ~/ctrl-tools/linux-shared/quiet.rs.)

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

fn watch(w: &impl IsA<gtk::Widget>, stream: impl Fn() -> Option<gtk::MediaStream> + 'static) {
    let stream = Rc::new(stream);
    let played = Rc::new(Cell::new(false));
    let (s, p) = (stream.clone(), played.clone());
    super::covered::watch(
        w,
        move || {
            if let Some(m) = s().filter(|m| m.is_playing()) {
                p.set(true);
                m.pause();
            }
        },
        move || {
            if let Some(m) = stream().filter(|_| played.take()) {
                m.play();
            }
        },
    );
}

/// A video on a page.
pub fn video(v: &gtk::Video) {
    let weak: glib::WeakRef<gtk::Video> = v.downgrade();
    watch(v, move || {
        let m = weak.upgrade()?.media_stream()?;
        // It has started: shown again after the lock, a video the user paused must stay so.
        if m.is_prepared() {
            weak.upgrade()?.set_autoplay(false);
        }
        Some(m)
    });
}

/// A sound with its controls.
#[allow(dead_code)]
pub fn sound(controls: &gtk::MediaControls) {
    let weak = controls.downgrade();
    watch(controls, move || weak.upgrade()?.media_stream());
}
