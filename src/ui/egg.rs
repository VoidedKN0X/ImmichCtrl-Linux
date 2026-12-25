// SPDX-License-Identifier: GPL-3.0-only
//! The Ctrl easter egg (EasterEgg.kt): a burst of confetti over the whole window with a short line in
//! a bubble at the top, for 2.8 seconds, then it goes away by itself. It never changes any data.
//! ImmichCtrl fires it when an "on this day" memory from exactly one year ago opens.

use std::f64::consts::PI;

use adw::prelude::*;
use gtk::glib;

use crate::ui::window::Window;

struct Bit {
    vx: f64,
    vy: f64,
    color: (f64, f64, f64),
    spin: f64,
    turn: f64,
    size: f64,
}

/// A small, seeded random source (the same burst for the same start time, as on Android).
struct Rand(u64);

impl Rand {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Plays the confetti egg with [text] in the bubble.
pub fn confetti(win: &Window, text: &str) {
    let pal = crate::theme::palette();
    let c = |r: crate::theme::Rgb| (r.0 as f64, r.1 as f64, r.2 as f64);
    // The accent, the second hue, gold, white and coral (EggOverlay).
    let colors = [c(pal.primary), c(pal.tertiary), (1.0, 0.835, 0.31), (1.0, 1.0, 1.0), (1.0, 0.54, 0.5)];
    let start = glib::monotonic_time();
    let mut r = Rand(start as u64 | 1);
    let bits: Vec<Bit> = (0..90)
        .map(|_| {
            let a = -PI / 2.0 + (r.next() - 0.5) * 2.2;
            let v = 900.0 + r.next() * 900.0;
            Bit { vx: a.cos() * v, vy: a.sin() * v, color: colors[(r.next() * colors.len() as f64) as usize % colors.len()], spin: r.next() * 360.0, turn: (r.next() - 0.5) * 720.0, size: 6.0 + r.next() * 8.0 }
        })
        .collect();
    let area = gtk::DrawingArea::builder().hexpand(true).vexpand(true).can_target(false).build();
    // Android draws in pixels on a ~3x screen; scaled to this window's logical pixels.
    const SCALE: f64 = 1.0 / 2.6;
    area.set_draw_func(move |_, cr, w, h| {
        let t = (glib::monotonic_time() - start) as f64 / 1e6;
        let (ox, oy) = (w as f64 / 2.0, h as f64 * 0.38);
        for b in &bits {
            let x = ox + b.vx * t * SCALE;
            let y = oy + (b.vy * t + 1500.0 * t * t) * SCALE;
            let s = b.size * SCALE * 1.6;
            cr.save().ok();
            cr.translate(x, y);
            cr.rotate((b.spin + b.turn * t) * PI / 180.0);
            cr.set_source_rgb(b.color.0, b.color.1, b.color.2);
            cr.rectangle(-s / 2.0, -s / 4.0, s, s / 2.0);
            let _ = cr.fill();
            cr.restore().ok();
        }
    });
    let layer = gtk::Overlay::builder().can_target(false).build();
    layer.set_child(Some(&area));
    let bubble = gtk::Label::builder().label(text).css_classes(["egg-bubble"]).halign(gtk::Align::Center).valign(gtk::Align::Start).wrap(true).justify(gtk::Justification::Center).build();
    layer.add_overlay(&bubble);
    let over = win.overlay().clone();
    over.add_overlay(&layer);
    crate::ui::util::haptic(crate::haptic::FIRM);
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let t = (glib::monotonic_time() - start) as f64 / 1e6;
        if t > 2.8 {
            over.remove_overlay(&layer);
            return glib::ControlFlow::Break;
        }
        area.queue_draw();
        glib::ControlFlow::Continue
    });
}
