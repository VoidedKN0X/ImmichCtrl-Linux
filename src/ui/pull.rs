// SPDX-License-Identifier: GPL-3.0-only
//! Pull down to refresh. The pull itself is GTK's own (the list gives a little past its top, with
//! the glow the theme draws); what is asked is up to the list. While the answer is on its way a
//! small round spinner sits at the top and the old list stays; one request at a time.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;

/// How far a pull goes before it counts (GTK's own limit past a list's edge).
pub const DISTANCE: f64 = 100.0;

/// Pull down at the top of `s` to call `f`. GTK reports the edge only for a finger (or a touchpad)
/// that goes on well past it, never for a fling that ends there; a mouse wheel doesn't count.
pub fn on_pull(s: &gtk::ScrolledWindow, f: impl Fn() + 'static) {
    // A list shorter than the screen has no scroll bar, and GTK then takes no drag at all. "External"
    // (scrolls, never a bar) keeps it pullable; a longer one has its bar as before.
    let fit = |s: &gtk::ScrolledWindow| {
        let a = s.vadjustment();
        let want = if a.upper() - a.lower() > a.page_size() { gtk::PolicyType::Automatic } else { gtk::PolicyType::External };
        if s.vscrollbar_policy() != want {
            s.set_vscrollbar_policy(want);
        }
    };
    let waiting = Rc::new(Cell::new(false));
    let weak = s.downgrade();
    s.vadjustment().connect_changed(move |_| {
        // Not while the list is being laid out.
        if waiting.replace(true) {
            return;
        }
        let (weak, waiting) = (weak.clone(), waiting.clone());
        glib::idle_add_local_once(move || {
            waiting.set(false);
            if let Some(s) = weak.upgrade() {
                fit(&s);
            }
        });
    });
    let wheel = Rc::new(Cell::new(0i64));
    let sc = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    sc.set_propagation_phase(gtk::PropagationPhase::Capture);
    let w = wheel.clone();
    sc.connect_scroll(move |c, _, _| {
        if c.unit() == gtk::gdk::ScrollUnit::Wheel {
            w.set(glib::monotonic_time());
        }
        glib::Propagation::Proceed
    });
    s.add_controller(sc);
    let last = Cell::new(0i64);
    s.connect_edge_overshot(move |_, pos| {
        let now = glib::monotonic_time();
        // One refresh per pull, however long the overshoot lasts.
        if pos == gtk::PositionType::Top && now - wheel.get() > 200_000 && now - last.get() > 1_500_000 {
            last.set(now);
            crate::api::ask_again();
            f();
        }
    });
}

/// The list that scrolls up and down in `w` (shown or not).
pub fn list_in(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
    if let Some(s) = w.downcast_ref::<gtk::ScrolledWindow>() {
        if s.vscrollbar_policy() != gtk::PolicyType::Never {
            return Some(s.clone());
        }
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        if let Some(s) = list_in(&x) {
            return Some(s);
        }
        c = x.next_sibling();
    }
    None
}

/// A screen area with the round spinner over its top, and whether a request is under way.
pub struct Refresh {
    pub root: gtk::Overlay,
    pill: gtk::Box,
    arrow: gtk::Image,
    spinner: adw::Spinner,
    busy: Cell<bool>,
}

impl Refresh {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Rc<Self> {
        let arrow = gtk::Image::builder().icon_name("view-refresh-symbolic").pixel_size(18).build();
        let spinner = adw::Spinner::builder().visible(false).width_request(22).height_request(22).build();
        let pill = gtk::Box::builder().css_classes(["pull-pill"]).halign(gtk::Align::Center).valign(gtk::Align::Start).can_target(false).visible(false).build();
        for w in [arrow.upcast_ref::<gtk::Widget>(), spinner.upcast_ref()] {
            w.set_hexpand(true);
            w.set_halign(gtk::Align::Center);
            w.set_valign(gtk::Align::Center);
            pill.append(w);
        }
        pill.update_property(&[gtk::accessible::Property::Label(t("Refresh"))]);
        let root = gtk::Overlay::builder().child(child).vexpand(true).hexpand(true).build();
        root.add_overlay(&pill);
        Rc::new(Self { root, pill, arrow, spinner, busy: Cell::new(false) })
    }

    /// A request may start: false when one is under way. `spin`: with the round spinner.
    pub fn begin(&self, spin: bool) -> bool {
        if self.busy.replace(true) {
            return false;
        }
        if spin {
            self.arrow.set_visible(false);
            self.spinner.set_visible(true);
            self.pill.set_opacity(1.0);
            self.pill.set_margin_top(12);
            self.pill.set_visible(true);
        }
        true
    }

    pub fn end(&self) {
        self.busy.set(false);
        self.pill.set_visible(false);
        self.spinner.set_visible(false);
    }

    pub fn busy(&self) -> bool {
        self.busy.get()
    }

    /// Follows a pull of `dy` that isn't a list's own (Shorts): the arrow comes down with the finger.
    pub fn follow(&self, dy: f64) {
        if self.busy.get() {
            return;
        }
        let part = (dy / DISTANCE).clamp(0.0, 1.0);
        self.arrow.set_visible(true);
        self.spinner.set_visible(false);
        self.pill.set_margin_top((part * 48.0) as i32);
        self.pill.set_opacity(part);
        self.pill.set_visible(part > 0.0);
    }

    /// The finger is up (or went elsewhere): the arrow goes, unless a request started.
    pub fn let_go(&self) {
        if !self.busy.get() {
            self.pill.set_visible(false);
        }
    }
}

/// Why a refresh failed, said over the list that stays.
pub fn failed(e: &anyhow::Error) {
    if let Some(w) = crate::ui::window::Window::current() {
        w.toast(&crate::ui::util::humanize(e));
    }
}
