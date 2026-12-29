// SPDX-License-Identifier: GPL-3.0-only
//! A map (libshumate) in a page you can swipe back from: by finger a drag to the right went to the page, which closed
//! instead of the map moving. So the page's own swipe rests while a finger is on the map. (Taking the finger for the map's
//! drag, as aside.rs does, broke its zooming with two fingers.) A finger at the left edge still means "back".

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

/// How far from the left edge of the window a drag still means "back" (as in aside.rs).
const EDGE: f64 = 24.0;

/// What rests, and who hears the fingers go up: the outermost NavigationView. (The map itself doesn't, when something
/// around it, such as a page that scrolls, has taken the finger meanwhile.)
#[derive(Default)]
struct Resting {
    swipes: Vec<(glib::WeakRef<gtk::GestureDrag>, gtk::PropagationPhase)>,
    ear: Option<(adw::NavigationView, gtk::EventControllerLegacy)>,
}

/// Once, for the shumate::Map or the SimpleMap around it.
pub fn keep(map: &impl IsA<gtk::Widget>) {
    let resting = Rc::new(RefCell::new(Resting::default()));
    let c = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let r = resting.clone();
    c.connect_event(move |c, e| {
        if e.event_type() == gdk::EventType::TouchBegin && r.borrow().ear.is_none() && !from_edge(c, e) {
            rest(c.widget(), e.event_sequence(), &r);
        }
        glib::Propagation::Proceed
    });
    map.add_controller(c);
    // The page went away under the finger.
    map.connect_unmap(move |_| back(&resting));
}

fn rest(map: Option<gtk::Widget>, first: gdk::EventSequence, resting: &Rc<RefCell<Resting>>) {
    let mut outer = None;
    let mut at = map.and_then(|w| w.parent());
    while let Some(w) = at {
        at = w.parent();
        let Ok(nav) = w.downcast::<adw::NavigationView>() else { continue };
        for g in nav.observe_controllers().iter::<glib::Object>().flatten().filter_map(|c| c.downcast::<gtk::GestureDrag>().ok()) {
            resting.borrow_mut().swipes.push((g.downgrade(), g.propagation_phase()));
            g.set_propagation_phase(gtk::PropagationPhase::None);
        }
        outer = Some(nav);
    }
    let Some(nav) = outer else { return };
    let ear = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let fingers = RefCell::new(vec![first]);
    let r = Rc::downgrade(resting);
    ear.connect_event(move |_, e| {
        // (Only a touch has a sequence.)
        match e.event_type() {
            gdk::EventType::TouchBegin => fingers.borrow_mut().push(e.event_sequence()),
            gdk::EventType::TouchEnd | gdk::EventType::TouchCancel => {
                let up = e.event_sequence();
                fingers.borrow_mut().retain(|x| *x != up);
                if let Some(r) = r.upgrade().filter(|_| fingers.borrow().is_empty()) {
                    back(&r);
                }
            }
            _ => {}
        }
        glib::Propagation::Proceed
    });
    nav.add_controller(ear.clone());
    resting.borrow_mut().ear = Some((nav, ear));
}

fn back(resting: &RefCell<Resting>) {
    let was = resting.take();
    for (g, phase) in was.swipes {
        if let Some(g) = g.upgrade() {
            g.set_propagation_phase(phase);
        }
    }
    if let Some((nav, ear)) = was.ear {
        nav.remove_controller(&ear);
    }
}

fn from_edge(c: &gtk::EventControllerLegacy, e: &gdk::Event) -> bool {
    let (Some((x, _)), Some(n)) = (e.position(), c.widget().and_then(|w| w.native())) else { return false };
    x - n.surface_transform().0 < EDGE
}
