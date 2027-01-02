// SPDX-License-Identifier: GPL-3.0-only
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

/// Runs `f` every `secs` seconds while `w` is on screen (mapped); no timer at all while it's hidden,
/// so a closed window doesn't wake the phone.
pub fn every_while_mapped(w: &impl IsA<gtk::Widget>, secs: u32, f: impl Fn() + 'static) {
    let f = std::rc::Rc::new(f);
    let src: std::rc::Rc<std::cell::RefCell<Option<glib::SourceId>>> = Default::default();
    let start = {
        let (f, src) = (f.clone(), src.clone());
        move || {
            if src.borrow().is_none() {
                let f = f.clone();
                let id = glib::timeout_add_seconds_local(secs, move || {
                    f();
                    glib::ControlFlow::Continue
                });
                src.replace(Some(id));
            }
        }
    };
    if w.is_mapped() {
        start();
    }
    w.connect_map(move |_| start());
    w.connect_unmap(move |_| {
        if let Some(id) = src.take() {
            id.remove();
        }
    });
}

pub fn humanize(err: &anyhow::Error) -> String {
    if let Some(said) = err.downcast_ref::<crate::api::Said>() {
        return said.0.clone();
    }
    if let Some(api) = err.downcast_ref::<crate::api::ApiError>() {
        return match api.status.as_u16() {
            // (From something in between, such as a proxy's own sign-in: not about the account here.)
            401 | 403 if !api.told => crate::i18n::t("The server's answer wasn't understood. Check the server's address.").into(),
            401 => crate::i18n::t("Your sign-in has expired or is wrong. Sign in again.").into(),
            403 => crate::i18n::t("You don't have permission to do that.").into(),
            404 => crate::i18n::t("Not found on the server.").into(),
            413 => crate::i18n::t("The file is too large for the server").into(),
            s if s >= 500 => crate::i18n::f("The server has a problem (HTTP {a0}). Try again later.", &[("a0", &s)]),
            _ => api.message.clone(),
        };
    }
    let t = format!("{err:#}");
    let l = t.to_lowercase();
    if l.contains("dns") || l.contains("connect") || l.contains("timed out") {
        crate::i18n::t("Couldn't reach the server. Check the address and your connection.").into()
    } else if l.contains("certificate") {
        crate::i18n::t("The server's certificate isn't trusted.").into()
    } else if crate::plain::known(&t).is_none() && err.chain().any(|c| c.downcast_ref::<reqwest::Error>().is_some_and(|r| r.is_decode()) || c.is::<serde_json::Error>()) {
        // Not the answer an Immich server gives (a sign-in page of a proxy, say).
        crate::i18n::t("The server's answer wasn't understood. Check the server's address.").into()
    } else {
        crate::plain::cause(&t)
    }
}

pub fn loading_page(text: &str) -> adw::StatusPage {
    let s = adw::Spinner::new();
    s.set_size_request(48, 48);
    adw::StatusPage::builder().title(text).child(&s).build()
}

/// "0:01:23.456000" → "1:23"
pub fn short_duration(d: &str) -> String {
    let parts: Vec<&str> = d.split(':').collect();
    if parts.len() != 3 {
        return String::new();
    }
    let h: u32 = parts[0].parse().unwrap_or(0);
    let m: u32 = parts[1].parse().unwrap_or(0);
    let s: u32 = parts[2].split('.').next().and_then(|x| x.parse().ok()).unwrap_or(0);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn date_label(iso: &str) -> String {
    glib::DateTime::from_iso8601(iso, Some(&glib::TimeZone::utc()))
        .ok()
        .and_then(|d| d.to_local().ok())
        .map(|d| crate::i18n::format_date(&d, "%A %e %B %Y, %H:%M"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| iso.to_string())
}

/// "1.2 MB", with the language's decimal comma (musl has no locale numbers of its own).
pub fn bytes(n: i64) -> String {
    let s = glib::format_size(n.max(0) as u64);
    // (Below a kilobyte GLib writes the word out, in English.)
    if let Some(n) = s.strip_suffix(" bytes").or(s.strip_suffix(" byte")) {
        return match crate::i18n::language() {
            "de" => format!("{n} Byte"),
            "fr" => format!("{n} octet{}", if n == "0" || n == "1" { "" } else { "s" }),
            _ => s.to_string(),
        };
    }
    decimal(&s)
}

/// A number with the phone's decimal mark ("1,5" in Dutch, French and German).
pub fn decimal(s: &str) -> String {
    if crate::i18n::language() == "en" { s.to_string() } else { s.replace('.', ",") }
}

/// At large text a long word of a page's rows ("Vorschaubilder") lost its last letters to the next line: it gets smaller letters
/// instead, and breaks only when they'd be too small.
pub fn whole_words(page: &impl IsA<gtk::Widget>) {
    fn look(w: &gtk::Widget) {
        if let Some(l) = w.downcast_ref::<gtk::Label>() {
            let room = l.width();
            if !(l.wraps() && room > 0 && (l.ancestor(adw::PreferencesRow::static_type()).is_some() || l.has_css_class("face-name")) && l.wrap_mode() == gtk::pango::WrapMode::WordChar) {
                return;
            }
            l.set_attributes(None);
            // (Cut with "…" it asks for no room at all.)
            let cut = l.ellipsize();
            l.set_ellipsize(gtk::pango::EllipsizeMode::None);
            l.set_wrap_mode(gtk::pango::WrapMode::Word);
            let mut scale = 1.0;
            for _ in 0..3 {
                let word = l.measure(gtk::Orientation::Horizontal, -1).0;
                if word <= room {
                    break;
                }
                // (Not in one go: the space between the letters doesn't get smaller with them.)
                scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.6);
                let small = gtk::pango::AttrList::new();
                small.insert(gtk::pango::AttrFloat::new_scale(scale));
                l.set_attributes(Some(&small));
            }
            l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            l.set_ellipsize(cut);
            return;
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            look(&x);
            c = x.next_sibling();
        }
    }
    crate::ui::fit::when_sized(page, |r, _| {
        // (On a page that was just opened the row has no width yet: one frame later.)
        r.add_tick_callback(|r, _| {
            if r.width() == 0 {
                return gtk::glib::ControlFlow::Continue;
            }
            look(r.upcast_ref());
            gtk::glib::ControlFlow::Break
        });
    });
}

/// A long heading goes over two lines (GTK's own cuts it off with "…").
pub fn wrap_title(w: &gtk::Widget) {
    let mut c = w.first_child();
    while let Some(ch) = c {
        match ch.downcast_ref::<gtk::Label>() {
            Some(l) if l.has_css_class("heading") && l.ancestor(adw::PreferencesGroup::static_type()).is_some() => {
                l.set_ellipsize(gtk::pango::EllipsizeMode::None);
                l.set_wrap(true);
                l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            }
            Some(_) => {}
            None => wrap_title(&ch),
        }
        c = ch.next_sibling();
    }
}

pub fn toolbar_page(title: &str, header: &adw::HeaderBar, child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(header);
    tv.set_content(Some(child));
    wrap_title(child.upcast_ref());
    whole_words(child);
    adw::NavigationPage::builder().title(title).child(&tv).build()
}

/// Another content for the page of [toolbar_page] that `in_it` is on, scrolled to where it was.
pub fn refill(in_it: &impl IsA<gtk::Widget>, child: &impl IsA<gtk::Widget>) {
    fn scroller(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
        w.downcast_ref().cloned().or_else(|| std::iter::successors(w.first_child(), |c| c.next_sibling()).find_map(|c| scroller(&c)))
    }
    let Some(tv) = in_it.as_ref().ancestor(adw::ToolbarView::static_type()).and_downcast::<adw::ToolbarView>() else { return };
    let at = tv.content().and_then(|c| scroller(&c)).map(|s| s.vadjustment().value());
    wrap_title(child.upcast_ref());
    whole_words(child);
    tv.set_content(Some(child));
    if let (Some(at), Some(s)) = (at, scroller(child.upcast_ref())) {
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || s.vadjustment().set_value(at));
    }
}

/// A row for a whole number: one that can't be is said below its title, and the last good one stays saved.
pub fn says_range(row: &adw::SpinRow) -> crate::ui::number::Field<adw::SpinRow> {
    let field = crate::ui::number::guard(row, 1);
    // (The row is no number field itself: it holds one.)
    if let Some(spin) = row.delegate().and_downcast::<gtk::SpinButton>() {
        crate::ui::passing::by(&spin);
    }
    // (GTK takes a typed number over only when the cursor leaves the field: closing the app before that lost it.)
    let take = {
        let (n, r) = (field.clone(), row.downgrade());
        move || {
            if let (Some(v), Some(r)) = (n.number(), r.upgrade())
                && r.value() != v
            {
                r.set_value(v);
            }
        }
    };
    let t = take.clone();
    row.connect_unmap(move |_| t());
    let typed = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let (n, r, usual) = (field.clone(), row.downgrade(), row.subtitle().unwrap_or_default());
    field.on_change(move || {
        if let Some(r) = r.upgrade() {
            let a = r.adjustment();
            let range = crate::i18n::f("A number from {lowest} to {highest}", &[("lowest", &(a.lower() as i64)), ("highest", &(a.upper() as i64))]);
            r.set_subtitle(if n.number().is_some() { &usual } else { &range });
            // (Once typing has stopped: "500" isn't 5 first.)
            typed.set(typed.get().wrapping_add(1));
            let (now, typed, take) = (typed.get(), typed.clone(), take.clone());
            let (n, r) = (n.clone(), r.downgrade());
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
                // (Written as the field writes it, else the text would change under the cursor: "05" waits until it leaves.)
                if typed.get() == now && n.number().is_some_and(|v| n.typed() == v.to_string()) && r.upgrade().is_some_and(|r| r.is_mapped()) {
                    take();
                }
            });
        }
    });
    field
}

/// A light haptic tick through feedbackd (the system switches' and tab bar's tick on Android).
pub fn haptic(event: &'static str) {
    crate::haptic::haptic(crate::app_id(), event);
}

unsafe extern "C" fn switch_tick(_hint: *mut glib::gobject_ffi::GSignalInvocationHint, n: u32, params: *const glib::gobject_ffi::GValue, _data: glib::ffi::gpointer) -> glib::ffi::gboolean {
    // SAFETY: GLib hands the emission's instance and arguments as `n` initialised GValues.
    let vals = unsafe { std::slice::from_raw_parts(params as *const glib::Value, n as usize) };
    if let (Some(Ok(sw)), Some(Ok(on))) = (vals.first().map(|v| v.get::<gtk::Switch>()), vals.get(1).map(|v| v.get::<bool>())) {
        // Only what the user flips: a switch on screen (not rows being built).
        if sw.is_mapped() {
            haptic(if on { crate::haptic::ON } else { crate::haptic::OFF });
        }
    }
    glib::ffi::GTRUE
}

/// Every switch in the app ticks when flipped, like CtrlSwitch (once, at startup).
pub fn tick_switches() {
    use glib::translate::IntoGlib;
    let Some(id) = glib::subclass::signal::SignalId::lookup("state-set", gtk::Switch::static_type()) else { return };
    // SAFETY: a plain C callback without user data, for the life of the program.
    unsafe {
        glib::gobject_ffi::g_signal_add_emission_hook(id.into_glib(), 0, Some(switch_tick), std::ptr::null_mut(), None);
    }
}

/// A row's icon in its small rounded tile (GroupRow: 36, 12 corners, the raised tone).
pub fn row_tile(name: &str) -> gtk::Image {
    let i = gtk::Image::from_icon_name(name);
    i.add_css_class("row-tile");
    i.set_valign(gtk::Align::Center);
    i
}

/// A small square picture of a photo on the server (an album's cover, a person's photo).
pub fn thumb(client: &crate::api::Client, id: Option<&str>, size: i32) -> gtk::Widget {
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).width_request(size).height_request(size).build();
    if let Some(id) = id {
        let p = pic.downgrade();
        crate::data::thumbs::load(client, id, crate::data::thumbs::Size::Thumb, move |t| {
            if let (Some(p), Some(t)) = (p.upgrade(), t) {
                p.set_paintable(Some(&t));
            }
        });
    }
    gtk::Frame::builder().child(&pic).css_classes(["album-thumb"]).valign(gtk::Align::Center).halign(gtk::Align::Center).overflow(gtk::Overflow::Hidden).build().upcast()
}

/// Milliseconds since the phone started, the time asleep included.
pub fn since_boot() -> i64 {
    let up = std::fs::read_to_string("/proc/uptime").ok();
    let secs = up.and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok());
    secs.map(|s| (s * 1000.0) as i64).unwrap_or_else(|| gtk::glib::monotonic_time() / 1000)
}

/// Does `then` once `page` is left for good: gone from the pages one can go back to, not only covered by another
/// one. (When a page says it is hidden it still has its parent, so that can't tell the two apart.) Call it when
/// the page is on the stack or about to be pushed.
pub fn on_left(win: &crate::ui::window::Window, page: &adw::NavigationPage, then: impl FnOnce() + 'static) {
    use std::{cell::Cell, cell::RefCell, rc::Rc};
    let nav = win.nav();
    let then = Rc::new(Cell::new(Some(then)));
    let ids: Rc<RefCell<Vec<gtk::glib::SignalHandlerId>>> = Rc::default();
    let (n, i) = (nav.downgrade(), ids.clone());
    let check = Rc::new(move |p: &adw::NavigationPage| {
        let nav = n.upgrade();
        if nav.as_ref().is_some_and(|n| n.navigation_stack().iter::<adw::NavigationPage>().flatten().any(|q| q == *p)) {
            return;
        }
        if let Some(f) = then.take() {
            for id in i.take() {
                if let Some(n) = &nav {
                    n.disconnect(id);
                }
            }
            f();
        }
    });
    let c = check.clone();
    page.connect_hidden(move |p| c(p));
    // One that was covered when it went was hidden long before. (One on screen says so after its animation.)
    let (c, me) = (check.clone(), page.downgrade());
    let popped = nav.connect_popped(move |_, q| {
        if me.upgrade().is_some_and(|p| p == *q && !p.is_mapped()) {
            c(q);
        }
    });
    let me = page.downgrade();
    let replaced = nav.connect_replaced(move |_| {
        if let Some(p) = me.upgrade().filter(|p| !p.is_mapped()) {
            check(&p);
        }
    });
    ids.borrow_mut().extend([popped, replaced]);
}

/// Up to three lines at large text, two else, then "…". A word that alone is wider than the room gets smaller letters first,
/// and breaks only when they'd be too small.
fn fit_title(l: &gtk::Label, room: i32) {
    use gtk::pango::{AttrFloat, AttrList, EllipsizeMode, WrapMode};
    l.set_attributes(None);
    if room <= 0 {
        return;
    }
    l.set_lines(if gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 98304) { 3 } else { 2 });
    l.set_ellipsize(EllipsizeMode::None);
    l.set_wrap_mode(WrapMode::Word);
    let mut scale = 1.0;
    for _ in 0..3 {
        let word = l.measure(gtk::Orientation::Horizontal, -1).0;
        if word <= room {
            break;
        }
        scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.65);
        let small = AttrList::new();
        small.insert(AttrFloat::new_scale(scale));
        l.set_attributes(Some(&small));
    }
    l.set_wrap_mode(WrapMode::WordChar);
    l.set_ellipsize(EllipsizeMode::End);
}

/// The title of a top bar keeps to the room that the bar's buttons leave ([fit_title]).
fn title_fits(title: &gtk::Label, bar: &adw::HeaderBar) {
    // (The bar's own padding, and the gaps between what stands in it.)
    fn beside(l: &gtk::Label, bar: &adw::HeaderBar) -> i32 {
        fn walk(w: &gtk::Widget, title: &gtk::Widget) -> i32 {
            if w == title || !w.is_visible() {
                return 0;
            }
            if w.is::<gtk::Button>() || w.is::<gtk::MenuButton>() {
                return w.measure(gtk::Orientation::Horizontal, -1).1 + 7;
            }
            let (mut sum, mut c) = (0, w.first_child());
            while let Some(x) = c {
                sum += walk(&x, title);
                c = x.next_sibling();
            }
            sum
        }
        walk(bar.upcast_ref(), l.upcast_ref()) + 52
    }
    let b = bar.downgrade();
    let again = move |l: &gtk::Label, width: i32| {
        if let Some(b) = b.upgrade().filter(|_| width > 0) {
            fit_title(l, width - beside(l, &b));
        }
    };
    let b2 = again.clone();
    crate::ui::fit::when_sized(title, move |l, width| again(l, width));
    title.connect_label_notify(move |l| {
        if l.is_mapped() {
            b2(l, l.root().map_or(0, |r| r.width()));
        }
    });
}

/// A sub screen's top bar (ScreenTopBar): a 44 square back button with a thin edge, then the page's
/// title on the left (titleLarge). The title follows the navigation page's; a title widget set later
/// (a selection count) takes its place, an adw::WindowTitle only gives it its text. No back button on
/// the first page.
pub fn back_bar() -> adw::HeaderBar {
    let hb = adw::HeaderBar::builder().show_back_button(false).show_start_title_buttons(false).show_end_title_buttons(false).css_classes(["ctrl-backbar"]).build();
    let empty = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    hb.set_title_widget(Some(&empty));
    let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text(crate::i18n::t("Back")).css_classes(["square-button", "back"]).valign(gtk::Align::Center).visible(false).build();
    // While photos are selected, back only ends that (as on Android).
    back.connect_clicked(|b| {
        if !crate::ui::grid::back_clears_selection() {
            let _ = b.activate_action("navigation.pop", None);
        }
    });
    hb.pack_start(&back);
    // A title that doesn't fit beside the buttons goes on in a second line (with large text a third) instead of being cut off.
    let lines = if gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 98304) { 3 } else { 2 };
    let title = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(lines).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-title"]).build();
    let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-sub"]).visible(false).build();
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
    texts.set_valign(gtk::Align::Center);
    texts.append(&title);
    texts.append(&sub);
    hb.pack_start(&super::title_slot::Slot::around(&texts));
    title_fits(&title, &hb);
    {
        let (texts, title, empty) = (texts.clone(), title.clone(), empty.clone());
        let bindings: std::cell::RefCell<Vec<glib::Binding>> = Default::default();
        hb.connect_title_widget_notify(move |hb| {
            let Some(w) = hb.title_widget() else { return };
            if w == empty.clone().upcast::<gtk::Widget>() {
                return;
            }
            if let Some(wt) = w.downcast_ref::<adw::WindowTitle>() {
                // Its title and subtitle show on the left (and follow it when it changes).
                for b in bindings.borrow_mut().drain(..) {
                    b.unbind();
                }
                bindings.borrow_mut().push(wt.bind_property("title", &title, "label").sync_create().build());
                bindings.borrow_mut().push(wt.bind_property("subtitle", &sub, "label").sync_create().build());
                sub.set_visible(!wt.subtitle().is_empty());
                texts.set_visible(true);
                hb.set_title_widget(Some(&empty));
            } else {
                texts.set_visible(false);
            }
        });
    }
    let bound = std::cell::Cell::new(false);
    hb.connect_map(move |hb| {
        let Some(page) = hb.ancestor(adw::NavigationPage::static_type()).and_downcast::<adw::NavigationPage>() else { return };
        let first = page.ancestor(adw::NavigationView::static_type()).and_downcast::<adw::NavigationView>().map(|nav| nav.previous_page(&page).is_none()).unwrap_or(true);
        back.set_visible(!first);
        if !bound.replace(true) && title.label().is_empty() {
            page.bind_property("title", &title, "label").sync_create().build();
        }
    });
    hb
}

/// Opens a page of the server in the browser; this trip isn't leaving the app.
pub fn browse(win: &crate::ui::window::Window, url: &str, failed: impl FnOnce() + 'static) {
    crate::data::away::expect_return();
    // Test instances only: this program gets the page instead of the browser.
    if let Ok(p) = crate::hook!("IMMICHCTRL_BROWSER") {
        let _ = std::process::Command::new(p).arg(url).spawn();
        return;
    }
    let w = win.clone();
    gtk::UriLauncher::new(url).launch(Some(win.widget()), gtk::gio::Cancellable::NONE, move |r| {
        if r.is_err() {
            failed();
            w.toast(crate::i18n::t("No browser found on this phone"));
        }
    });
}

thread_local! {
    static SECRET: std::cell::RefCell<Option<(gtk::gdk::ContentProvider, glib::SourceId)>> = const { std::cell::RefCell::new(None) };
}

/// Copies an API key: marked as secret for clipboard histories (the
/// password-manager hint) and taken off the clipboard again after a minute, if it is still what
/// ImmichCtrl put there.
pub fn copy_secret(win: &crate::ui::window::Window, text: &str) {
    use gtk::gdk;
    let cb = win.widget().clipboard();
    let plain = gdk::ContentProvider::for_value(&text.to_value());
    let hint = gdk::ContentProvider::for_bytes("x-kde-passwordManagerHint", &glib::Bytes::from_static(b"secret"));
    let provider = gdk::ContentProvider::new_union(&[plain, hint]);
    if cb.set_content(Some(&provider)).is_err() {
        cb.set_text(text);
    }
    let cb2 = cb.clone();
    let id = glib::timeout_add_seconds_local_once(60, move || {
        if let Some((ours, _)) = SECRET.with(|s| s.borrow_mut().take()) {
            if cb2.is_local() && cb2.content().as_ref() == Some(&ours) {
                let _ = cb2.set_content(None::<&gdk::ContentProvider>);
            }
        }
    });
    if let Some((_, old)) = SECRET.with(|s| s.replace(Some((provider, id)))) {
        old.remove();
    }
    win.toast(crate::i18n::t("Copied. It leaves the clipboard after a minute."));
}

/// A row that is a button, with words that take more lines when they don't fit on one.
pub fn button_row(b: adw::builders::ButtonRowBuilder) -> adw::ButtonRow {
    fn wrap(w: &gtk::Widget) {
        if let Some(l) = w.downcast_ref::<gtk::Label>() {
            l.set_ellipsize(gtk::pango::EllipsizeMode::None);
            l.set_wrap(true);
            l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            l.set_justify(gtk::Justification::Center);
            // (Without this words that fit on one line are broken too.)
            l.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            wrap(&x);
            c = x.next_sibling();
        }
    }
    let row = b.build();
    wrap(row.upcast_ref());
    row
}

/// A whole picture (an original, a profile picture), decoded off the main thread; None when it is damaged or too large.
pub async fn picture(bytes: Vec<u8>) -> Option<gtk::gdk::Texture> {
    if !crate::picsize::opens(&bytes, crate::picsize::OWN) {
        return None;
    }
    crate::rt::run(async move { tokio::task::spawn_blocking(move || decode(bytes)).await.ok().flatten() }).await
}

/// The same for a picture that is a file on this phone.
pub async fn file_picture(path: std::path::PathBuf) -> Option<gtk::gdk::Texture> {
    crate::rt::run(async move {
        tokio::task::spawn_blocking(move || if crate::picsize::file_opens(&path, crate::picsize::OWN) { decode(std::fs::read(&path).ok()?) } else { None }).await.ok().flatten()
    })
    .await
}

/// Every kind of picture the phone can read, turned the way the photo says. Not on the main thread.
fn decode(bytes: Vec<u8>) -> Option<gtk::gdk::Texture> {
    let _turn = crate::picsize::turn_for(&bytes);
    let from = gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
    texture(gtk::gdk_pixbuf::Pixbuf::from_stream(&from, gtk::gio::Cancellable::NONE).ok()?)
}

fn texture(p: gtk::gdk_pixbuf::Pixbuf) -> Option<gtk::gdk::Texture> {
    let p = p.apply_embedded_orientation()?;
    let format = if p.has_alpha() { gtk::gdk::MemoryFormat::R8g8b8a8 } else { gtk::gdk::MemoryFormat::R8g8b8 };
    Some(gtk::gdk::MemoryTexture::new(p.width(), p.height(), format, &p.read_pixel_bytes(), p.rowstride() as usize).upcast())
}

/// A photo that is a file on this phone, whole: a spinner until it is read, a sentence when it can't be shown.
/// With `zoom` it zooms like the viewer's photos.
pub fn phone_photo(path: &std::path::Path, zoom: Option<&Rc<Cell<f64>>>) -> gtk::Widget {
    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).build();
    let spin = adw::Spinner::builder().width_request(48).height_request(48).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    stack.add_child(&spin);
    let (w, path, zoom) = (stack.downgrade(), path.to_path_buf(), zoom.cloned());
    crate::rt::spawn_local(async move {
        let file = path.clone();
        let t = file_picture(path).await;
        let Some(stack) = w.upgrade() else { return };
        let shown: gtk::Widget = if let Some(t) = t {
            let pic = gtk::Picture::builder().paintable(&t).content_fit(gtk::ContentFit::Contain).can_shrink(true).hexpand(true).vexpand(true).build();
            match zoom {
                Some(z) => zoomable(&pic, &z, |_| {}).upcast(),
                None => pic.upcast(),
            }
        } else {
            let text = if crate::picsize::file_jpeg_xl(&file) { crate::i18n::t("JPEG XL pictures can't be shown") } else { crate::i18n::t("Can't show this picture") };
            gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).css_classes(["viewer-badge"]).halign(gtk::Align::Center).valign(gtk::Align::Center).build().upcast()
        };
        stack.add_child(&shown);
        stack.set_visible_child(&shown);
    });
    stack.upcast()
}

/// Pinch or double-tap to zoom `pic`, in the scroller this gives; `zoom` is how far, and `pinched` hears of each change by a pinch.
pub fn zoomable(pic: &gtk::Picture, zoom: &Rc<Cell<f64>>, pinched: impl Fn(f64) + 'static) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::builder().child(pic).hexpand(true).vexpand(true).build();
    // (Weak: the scroller holds the gestures.)
    let size = {
        let (pic, sc) = (pic.downgrade(), scroller.downgrade());
        // `at`: what comes to the middle, as a part of the width and of the height; else what is there now stays there.
        move |z: f64, at: Option<(f64, f64)>| {
            if let (Some(pic), Some(sc)) = (pic.upgrade(), sc.upgrade()) {
                // (Before the page is laid out again: a place that is set during or after that isn't shown.)
                for (adj, at) in [(sc.hadjustment(), at.map(|a| a.0)), (sc.vadjustment(), at.map(|a| a.1))] {
                    let page = adj.page_size();
                    let part = at.unwrap_or((adj.value() + page / 2.0) / adj.upper().max(1.0));
                    adj.set_upper(page * z);
                    adj.set_value(part * page * z - page / 2.0);
                }
                pic.set_size_request((sc.width() as f64 * z) as i32, (sc.height() as f64 * z) as i32);
            }
        }
    };
    let pinch = gtk::GestureZoom::new();
    let base = Rc::new(Cell::new(1.0));
    {
        let (base, zoom) = (base.clone(), zoom.clone());
        pinch.connect_begin(move |_, _| base.set(zoom.get()));
    }
    {
        let (zoom, size) = (zoom.clone(), size.clone());
        pinch.connect_scale_changed(move |_, s| {
            let z = (base.get() * s).clamp(1.0, 6.0);
            zoom.set(z);
            pinched(z);
            size(z, None);
        });
    }
    scroller.add_controller(pinch);
    let dbl = gtk::GestureClick::new();
    {
        let (pic, zoom, sc) = (pic.downgrade(), zoom.clone(), scroller.downgrade());
        dbl.connect_pressed(move |_, n, x, y| {
            if n != 2 {
                return;
            }
            if zoom.get() > 1.05 {
                zoom.set(1.0);
                if let Some(pic) = pic.upgrade() {
                    pic.set_size_request(-1, -1);
                }
            } else {
                zoom.set(2.5);
                size(2.5, sc.upgrade().map(|sc| (x / sc.width().max(1) as f64, y / sc.height().max(1) as f64)));
            }
        });
    }
    scroller.add_controller(dbl);
    scroller
}

thread_local! {
    /// Small pictures that still have to be read, and how many are being read.
    static WAITING: RefCell<Vec<(glib::WeakRef<gtk::Picture>, std::path::PathBuf)>> = const { RefCell::new(vec![]) };
    static READING: Cell<usize> = const { Cell::new(0) };
}

/// The small picture of a photo that is a file on this phone; a plain picture icon when there is none.
/// The widget's name says whose picture it waits for: one that was given to another photo, or to none, is left alone.
pub fn phone_thumb(pic: &gtk::Picture, path: std::path::PathBuf) {
    pic.set_widget_name(&path.display().to_string());
    WAITING.with_borrow_mut(|w| {
        w.retain(|(p, _)| p.upgrade().is_some_and(|p| p != *pic));
        w.push((pic.downgrade(), path));
    });
    // (Not before the rows have their places: only then it's known which ones are on the screen.)
    glib::idle_add_local_once(next_thumbs);
}

/// Three at a time, and those on the screen first: a list has some 200 cells ready around it.
fn next_thumbs() {
    let on_screen = |p: &gtk::Picture| {
        p.ancestor(gtk::ScrolledWindow::static_type()).is_some_and(|s| p.compute_bounds(&s).is_some_and(|b| b.y() < s.height() as f32 && b.y() + b.height() > 0.0))
    };
    let waits = |p: &gtk::Picture, path: &std::path::Path| p.widget_name() == path.display().to_string();
    while READING.get() < 3 {
        let next = WAITING.with_borrow_mut(|w| {
            w.retain(|(p, path)| p.upgrade().is_some_and(|p| waits(&p, path)));
            let i = w.iter().position(|(p, _)| p.upgrade().is_some_and(|p| on_screen(&p))).unwrap_or(0);
            (!w.is_empty()).then(|| w.remove(i))
        });
        let Some((pic, path)) = next else { return };
        READING.set(READING.get() + 1);
        crate::rt::spawn_local(async move {
            let of = path.clone();
            let t = crate::rt::run(async move { tokio::task::spawn_blocking(move || small(&of)).await.ok().flatten() }).await;
            READING.set(READING.get() - 1);
            if let Some(p) = pic.upgrade().filter(|p| waits(p, &path)) {
                match t {
                    Some(t) => {
                        p.set_content_fit(gtk::ContentFit::Cover);
                        p.set_paintable(Some(&t));
                    }
                    None => phone_icon(&p, "image-x-generic-symbolic"),
                }
            }
            next_thumbs();
        });
    }
}

/// Takes the picture away again; an answer that is still on its way is dropped.
pub fn no_thumb(pic: &gtk::Picture) {
    pic.set_widget_name("");
    pic.set_paintable(gtk::gdk::Paintable::NONE);
}

/// (Whole and in the middle, not filling the cell like a photo.)
pub fn phone_icon(pic: &gtk::Picture, name: &str) {
    if let Some(d) = gtk::gdk::Display::default() {
        pic.set_content_fit(gtk::ContentFit::ScaleDown);
        pic.set_paintable(Some(&gtk::IconTheme::for_display(&d).lookup_icon(name, &[], 64, 1, gtk::TextDirection::None, gtk::IconLookupFlags::empty())));
    }
}

fn small(path: &std::path::Path) -> Option<gtk::gdk::Texture> {
    use image::ImageDecoder;
    if !crate::picsize::file_opens(path, crate::picsize::SENT) {
        return None;
    }
    // The usual kinds here, without a helper program for each one; the others as in [decode].
    let quick = || {
        let mut d = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
        let (w, h) = d.dimensions();
        let _turn = crate::picsize::turn(w, h);
        let way = d.orientation().ok()?;
        let mut img = image::DynamicImage::from_decoder(d).ok()?.thumbnail(256, 256);
        img.apply_orientation(way);
        let img = img.to_rgba8();
        let (w, h) = img.dimensions();
        Some(gtk::gdk::MemoryTexture::new(w as i32, h as i32, gtk::gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(img.into_raw()), (w * 4) as usize).upcast())
    };
    quick().or_else(|| {
        let bytes = std::fs::read(path).ok()?;
        let _turn = crate::picsize::turn_for(&bytes);
        let from = gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
        texture(gtk::gdk_pixbuf::Pixbuf::from_stream_at_scale(&from, 256, 256, true, gtk::gio::Cancellable::NONE).ok()?)
    })
}

/// A text view knows how tall its text is only once it has its width, and what it stands in doesn't ask again: after the
/// screen was turned, the last lines of a text were gone or had a gap below them. So it asks when its width changes,
/// also the first time: in an app's settings a long text was cut from the start.
pub fn follows_width(view: &gtk::TextView) {
    use gtk::prelude::*;
    let Some(a) = view.hadjustment() else { return };
    let (width, view) = (std::cell::Cell::new(0.0), view.downgrade());
    a.connect_page_size_notify(move |a| {
        let before = width.replace(a.page_size());
        if let (Some(v), true) = (view.upgrade(), before != a.page_size()) {
            // (After this layout.)
            v.add_tick_callback(|v, _| {
                v.queue_resize();
                gtk::glib::ControlFlow::Break
            });
        }
    });
}

/// A text view without a scroller of its own only knows its own lines: while you type past the edge, its page stays where it
/// is and you no longer see what you write. So after each change you make, the page follows the line with the cursor, if that
/// is out of sight or under the floating tab bar.
pub fn follows_cursor(view: &gtk::TextView) {
    use gtk::prelude::*;
    let (view, asked) = (view.downgrade(), std::rc::Rc::new(std::cell::Cell::new(false)));
    let Some(buffer) = view.upgrade().map(|v| v.buffer()) else { return };
    // (Typing, Enter, deleting and pasting; not a text the app puts in.)
    buffer.connect_end_user_action(move |_| {
        let Some(v) = view.upgrade().filter(|v| v.has_focus() && !asked.replace(true)) else { return };
        // The text, and with it the page, gets its new height in the frames after this.
        let (asked, height, frames) = (asked.clone(), std::cell::Cell::new(-1.0), std::cell::Cell::new(0));
        v.add_tick_callback(move |v, _| {
            frames.set(frames.get() + 1);
            let page = v.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
            let upper = page.as_ref().map_or(0.0, |p| p.vadjustment().upper());
            if frames.get() < 3 || (height.replace(upper) != upper && frames.get() < 12) {
                return gtk::glib::ControlFlow::Continue;
            }
            asked.set(false);
            if let Some(page) = page {
                line_in_sight(v, &page);
            }
            gtk::glib::ControlFlow::Break
        });
    });
}

fn line_in_sight(v: &gtk::TextView, page: &gtk::ScrolledWindow) {
    use gtk::prelude::*;
    let line = v.cursor_locations(None).0;
    let (x, y) = v.buffer_to_window_coords(gtk::TextWindowType::Widget, line.x(), line.y());
    let at = |w: &gtk::Widget, x: i32, y: i32| v.compute_point(w, &gtk::graphene::Point::new(x as f32, y as f32));
    let Some(top) = at(page.upcast_ref(), x, y).map(|p| f64::from(p.y())) else { return };
    let (a, bottom) = (page.vadjustment(), top + f64::from(line.height()));
    let room = a.page_size();
    // The tab bar lies over the middle of the end of the page.
    let covered = || {
        let root = v.root()?.upcast::<gtk::Widget>();
        let p = at(&root, v.width() / 2, y + line.height() / 2)?;
        let on = root.pick(f64::from(p.x()), f64::from(p.y()), gtk::PickFlags::INSENSITIVE)?;
        Some(on != *v.upcast_ref::<gtk::Widget>() && !on.is_ancestor(v) && !v.is_ancestor(&on))
    };
    let by = if top < 0.0 {
        top - 8.0
    } else if bottom > room {
        bottom + 8.0 - room
    } else if top > room / 2.0 && covered().unwrap_or(false) {
        (bottom + 96.0 - room).clamp(0.0, top)
    } else {
        return;
    };
    a.set_value(a.value() + by);
}

/// The name of a field for a screen reader, where the field shows it as a hint only.
pub fn said_as(e: &impl IsA<gtk::Editable>, name: &str) {
    let e: &gtk::Editable = e.as_ref();
    // (An entry has the focus itself; in an entry row it is the text in it, named by a label that may be empty.)
    e.update_property(&[gtk::accessible::Property::Label(name)]);
    if let Some(typed) = e.delegate().and_downcast::<gtk::Text>() {
        typed.reset_relation(gtk::AccessibleRelation::LabelledBy);
        typed.update_property(&[gtk::accessible::Property::Label(name)]);
    }
}
