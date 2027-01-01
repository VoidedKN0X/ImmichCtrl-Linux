// SPDX-License-Identifier: GPL-3.0-only
//! Sheets and questions (ActionItem, SheetTitle, ConfirmDialog and TextInputDialog in Ui.kt).

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;
use crate::rt;
use crate::ui::{util, window::Window};

/// One thing to do in a sheet.
pub struct Item {
    icon: &'static str,
    label: String,
    danger: bool,
    run: Rc<dyn Fn()>,
}

pub fn item(icon: &'static str, label: &str, run: impl Fn() + 'static) -> Item {
    Item { icon, label: label.to_string(), danger: false, run: Rc::new(run) }
}

pub fn danger(icon: &'static str, label: &str, run: impl Fn() + 'static) -> Item {
    Item { icon, label: label.to_string(), danger: true, run: Rc::new(run) }
}

/// A dialog (a sheet from the bottom on a phone) with a title; as high as what is in it when `height` is 0.
pub fn open(win: &Window, title: &str, child: &impl IsA<gtk::Widget>, height: i32) -> adw::Dialog {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(child));
    let d = adw::Dialog::builder().title(title).child(&tv).build();
    if height > 0 {
        d.set_content_height(height);
    } else {
        d.set_follows_content_size(true);
        // libadwaita 1.10 keeps the height a sheet opened with, also when its list is filled later:
        // another width makes it measure again (found by MailCtrl's measurements).
        if let Some(s) = child.upcast_ref::<gtk::Widget>().downcast_ref::<gtk::ScrolledWindow>() {
            // (Never wider than the window: on a phone at twice the size its edges were off the screen.)
            let wide = win.widget().width();
            let wide = if wide > 0 { wide.min(480) } else { 480 };
            d.set_content_width(wide);
            let (weak, seen) = (d.downgrade(), std::cell::Cell::new(0.0));
            s.vadjustment().connect_changed(move |a| {
                if a.upper() > a.page_size() && a.upper() > seen.get() {
                    seen.set(a.upper());
                    let weak = weak.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(d) = weak.upgrade() {
                            d.set_content_width(if d.content_width() == wide { wide - 1 } else { wide });
                        }
                    });
                }
            });
        }
    }
    crate::ui::says::says(&d);
    // The sheet itself has the focus, not its first text field: that would bring up the keyboard over it.
    tv.set_focusable(true);
    d.set_focus(Some(&tv));
    d.present(Some(win.widget()));
    d
}

/// A list that takes its own height, and scrolls when that is more than the screen has.
pub fn scrolling(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(child).hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(620).build()
}

pub fn list() -> gtk::ListBox {
    gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).valign(gtk::Align::Start).margin_start(12).margin_end(12).margin_bottom(16).build()
}

/// A row of a sheet: icon and text; `f` runs on a tap (and closes nothing).
pub fn row(icon: &str, label: &str) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(label)).activatable(true).build();
    r.add_prefix(&util::row_tile(icon));
    r
}

/// A sheet of things to do. A tap closes it, then does it.
pub fn actions(win: &Window, title: &str, items: Vec<Item>) -> adw::Dialog {
    let lb = list();
    let d = open(win, title, &scrolling(&lb), 0);
    for i in items {
        let r = row(i.icon, &i.label);
        if i.danger {
            r.add_css_class("danger");
        }
        let d = d.downgrade();
        r.connect_activated(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
            (i.run)();
        });
        lb.append(&r);
    }
    d
}

/// The buttons of a question show their whole text, on two lines when it's long in large text.
pub fn whole_buttons(w: &gtk::Widget) {
    if let Some(l) = w.downcast_ref::<gtk::Button>().and_then(|b| b.child()).and_downcast::<gtk::Label>() {
        l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        l.set_wrap(true);
        l.set_justify(gtk::Justification::Center);
        // (The dialog counts with one line: the room for a second one is asked for when its width is known.)
        l.add_tick_callback(|l, _| {
            if l.width() == 0 {
                return gtk::glib::ControlFlow::Continue;
            }
            l.set_height_request(l.measure(gtk::Orientation::Vertical, l.width()).1);
            gtk::glib::ControlFlow::Break
        });
        return;
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        whole_buttons(&ch);
        c = ch.next_sibling();
    }
}

/// Asks before something happens. `danger`: the button is red.
pub fn confirm(win: &Window, title: &str, body: &str, ok: &str, danger: bool, then: impl Fn() + 'static) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.connect_map(|d| whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", ok)]);
    d.set_response_appearance("ok", if danger { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
    d.set_default_response(Some("cancel"));
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            then();
        }
    });
    d.present(Some(win.widget()));
}

/// Asks for a text, with what there is now filled in. `empty`: nothing is an answer too.
pub fn ask_text(win: &Window, title: &str, hint: &str, now: &str, ok: &str, empty: bool, then: impl Fn(String) + 'static) {
    ask_text_if(win, title, hint, now, ok, move |s| empty || !s.is_empty(), then);
}

/// [ask_text] that only goes on with a text that's `right`; another one is marked and keeps the window open.
pub fn ask_text_if(win: &Window, title: &str, hint: &str, now: &str, ok: &str, right: impl Fn(&str) -> bool + 'static, then: impl Fn(String) + 'static) {
    // A hint too long for the field goes over it.
    let long = hint.chars().count() > 26;
    let entry = gtk::Entry::builder().placeholder_text(if long { "" } else { hint }).text(now).activates_default(true).build();
    crate::ui::hint::fits(&entry);
    entry.update_property(&[gtk::accessible::Property::Label(hint)]);
    let d = adw::AlertDialog::new(Some(title), long.then_some(hint));
    d.set_extra_child(Some(&entry));
    d.set_focus(Some(&entry));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", ok)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    let right = std::rc::Rc::new(right);
    d.set_response_enabled("ok", right(now.trim()));
    let (weak, good) = (d.downgrade(), right.clone());
    entry.connect_changed(move |e| {
        let (text, good) = (e.text(), good(e.text().trim()));
        if let Some(d) = weak.upgrade() {
            d.set_response_enabled("ok", good);
        }
        let fine = good || text.trim().is_empty();
        if fine {
            e.remove_css_class("error");
        } else {
            e.add_css_class("error");
        }
        e.update_state(&[gtk::accessible::State::Invalid(if fine { gtk::AccessibleInvalidState::False } else { gtk::AccessibleInvalidState::True })]);
    });
    d.connect_response(None, move |_, r| {
        let text = entry.text().trim().to_string();
        if r == "ok" && right(&text) {
            then(text);
        }
    });
    d.present(Some(win.widget()));
}

/// Does `fut` in the background, then `ok` with its result; a failure is said in a message.
pub fn run<T: Send + 'static>(win: &Window, fut: impl Future<Output = anyhow::Result<T>> + Send + 'static, ok: impl FnOnce(T) + 'static) {
    let win = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(v) => ok(v),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

/// For changes on the server. `always` runs afterwards whatever came of it: an answer that was cut off says
/// nothing about what the server did, so what is on screen is asked for again.
pub fn change<T: Send + 'static>(win: &Window, fut: impl Future<Output = anyhow::Result<T>> + Send + 'static, ok: impl FnOnce(T) + 'static, always: impl FnOnce() + 'static) {
    let win = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(v) => ok(v),
            Err(e) => win.toast(&util::humanize(&e)),
        }
        always();
    });
}

/// [change] with a message when it worked.
pub fn change_task(win: &Window, done: String, fut: impl Future<Output = anyhow::Result<()>> + Send + 'static, always: impl FnOnce() + 'static) {
    let w = win.clone();
    change(win, fut, move |_| w.toast(&done), always);
}

/// The same as [run], with a message when it worked.
pub fn task(win: &Window, done: String, fut: impl Future<Output = anyhow::Result<()>> + Send + 'static, then: impl FnOnce() + 'static) {
    let w = win.clone();
    run(win, fut, move |_| {
        w.toast(&done);
        then();
    });
}
