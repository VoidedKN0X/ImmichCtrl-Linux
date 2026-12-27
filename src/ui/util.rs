// SPDX-License-Identifier: GPL-3.0-only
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
    if crate::i18n::language() == "en" { s.to_string() } else { s.replace('.', ",") }
}

pub fn toolbar_page(title: &str, header: &adw::HeaderBar, child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(header);
    tv.set_content(Some(child));
    adw::NavigationPage::builder().title(title).child(&tv).build()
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
    let title = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-title"]).build();
    let sub = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-sub"]).visible(false).build();
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
    texts.set_valign(gtk::Align::Center);
    texts.append(&title);
    texts.append(&sub);
    hb.pack_start(&texts);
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
    crate::rt::run(async move {
        tokio::task::spawn_blocking(move || {
            let _turn = crate::picsize::turn_for(&bytes);
            gtk::gdk::Texture::from_bytes(&gtk::glib::Bytes::from_owned(bytes)).ok()
        })
        .await
        .ok()
        .flatten()
    })
    .await
}
