// SPDX-License-Identifier: GPL-3.0-only
//! The Photos tab (PhotosScreen.kt): memories ("On this day") along the top, then the timeline.

use std::rc::Rc;

use adw::prelude::*;

use crate::api::calls::TimelineQuery;
use crate::api::models::Memory;
use crate::api::Client;
use crate::data::thumbs;
use crate::rt;
use crate::ui::{grid, window::Window};

pub fn view(win: &Window, header: &adw::HeaderBar) -> gtk::Widget {
    let Some(client) = win.client() else { return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() };
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let p = crate::data::prefs::load();
    // The head (PhotosScreen.kt): the backup state as a label, the big "Photos" title, then the
    // memories. On Android it scrolls away with the grid; here it folds away once you scroll down.
    let head = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let top = gtk::Box::new(gtk::Orientation::Vertical, 6);
    top.add_css_class("tab-head");
    let state = gtk::Label::builder().xalign(0.0).css_classes(["ctrl-label"]).build();
    top.append(&state);
    top.append(&gtk::Label::builder().label(crate::i18n::t("Photos")).xalign(0.0).css_classes(["photos-title"]).build());
    head.append(&top);
    let (l, owner) = (state.downgrade(), client.owner.clone());
    crate::backup::follow(&state, client.owner.clone(), move |s| {
        let Some(l) = l.upgrade() else { return };
        let p = crate::data::prefs::load();
        let text = if p.read_only { crate::i18n::t("Read-only mode").to_string() } else { s.badge(p.backs_up(&owner)).1 };
        l.set_label(&text.to_uppercase());
    });
    let memories = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    memories.set_margin_start(20);
    memories.set_margin_end(20);
    memories.set_margin_top(8);
    memories.set_margin_bottom(8);
    let mem_scroll = gtk::ScrolledWindow::builder().child(&memories).vscrollbar_policy(gtk::PolicyType::Never).visible(false).build();
    head.append(&mem_scroll);
    let fold = gtk::Revealer::builder().child(&head).reveal_child(true).transition_type(gtk::RevealerTransitionType::SlideUp).build();
    root.append(&fold);
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Photos(TimelineQuery {
        visibility: Some("timeline".into()),
        with_stacked: Some(true),
        with_partners: p.with_partners.then_some(true),
        ..Default::default()
    })));
    mem_scroll.set_visible(false);
    let show_memories = p.show_memories;
    root.append(&g.widget);
    {
        let fold = fold.downgrade();
        g.vadj.connect_value_changed(move |a| {
            let Some(f) = fold.upgrade() else { return };
            // Folded past the first rows, back at the very top.
            if a.value() > 120.0 && f.reveals_child() {
                f.set_reveal_child(false);
            } else if a.value() <= 0.5 && !f.reveals_child() {
                f.set_reveal_child(true);
            }
        });
    }
    crate::ui::actions::attach(win, &client, &g, header);

    // "On this day".
    let (win2, c2) = (win.clone(), client.clone());
    rt::spawn_local(async move {
        let now = crate::api::calls::now_iso();
        let day = gtk::glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d").ok()).map(|s| s.to_string()).unwrap_or_default();
        let c = c2.clone();
        let Ok(list) = rt::run(async move { c.memories(&day, &now).await }).await else { return };
        for m in list.into_iter().filter(|m| !m.assets.is_empty()) {
            let card = memory_card(&win2, &c2, m);
            memories.append(&card);
            mem_scroll.set_visible(show_memories);
        }
    });
    // Held sideways there is no room for both the head and photos: then only the photos.
    let low = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxHeight, 420.0, adw::LengthUnit::Px));
    low.add_setter(&fold, "visible", Some(&false.to_value()));
    let page = adw::BreakpointBin::builder().child(&root).width_request(200).height_request(150).build();
    page.add_breakpoint(low);
    page.upcast()
}

/// "3 years ago" over a memory's first photo; a tap plays it.
pub fn memory_card(win: &Window, client: &Client, m: Memory) -> gtk::Overlay {
    let this_year = gtk::glib::DateTime::now_local().map(|d| d.year() as i64).unwrap_or(0);
    let year = m.data.get("year").and_then(|y| y.as_i64());
    let years = year.map(|y| {
        let n = this_year - y;
        if n == 1 { crate::i18n::t("1 year ago").to_string() } else { crate::i18n::f("{n} years ago", &[("n", &n as &dyn std::fmt::Display)]) }
    }).unwrap_or_else(|| crate::i18n::t("On this day").into());
    let card = gtk::Overlay::new();
    card.add_css_class("memory-card");
    card.set_size_request(110, 150);
    card.set_overflow(gtk::Overflow::Hidden);
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).build();
    card.set_child(Some(&pic));
    card.add_overlay(&gtk::Label::builder().label(&years).wrap(true).xalign(0.0).valign(gtk::Align::End).halign(gtk::Align::Start).css_classes(["memory-label"]).build());
    let p = pic.downgrade();
    if let Some(a) = m.assets.first() {
        thumbs::load(client, &a.id, thumbs::Size::Thumb, move |t| {
            if let (Some(p), Some(t)) = (p.upgrade(), t) {
                p.set_paintable(Some(&t));
            }
        });
    }
    let click = gtk::GestureClick::new();
    let (win, c) = (win.clone(), client.clone());
    // Easter egg: an "on this day" memory from exactly one year ago gets confetti.
    let one_year = m.kind == "on_this_day" && year == Some(this_year - 1);
    let kept = Rc::new(std::cell::Cell::new(m.is_saved));
    // Only a tap: a finger that moves up or down from here (nothing scrolls under it) doesn't play the memory.
    let at = Rc::new(std::cell::Cell::new((0.0, 0.0)));
    let a = at.clone();
    click.connect_pressed(move |_, _, x, y| a.set((x, y)));
    click.connect_released(move |_, _, x, y| {
        let (x0, y0) = at.get();
        if (x - x0).hypot(y - y0) > 12.0 {
            return;
        }
        let keep = (!crate::data::prefs::load().read_only).then(|| keep_button(&win, &c, m.id.clone(), kept.clone()).upcast());
        crate::ui::viewer_extra::play(&win, c.clone(), m.assets.iter().map(|a| a.to_asset()).collect(), 0, keep);
        if one_year {
            crate::ui::egg::confetti(&win, crate::i18n::t("One year ago today 🎉"));
        }
    });
    card.add_controller(click);
    card
}

/// The bookmark on a playing memory: the server keeps it.
fn keep_button(win: &Window, client: &Client, id: String, kept: Rc<std::cell::Cell<bool>>) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["circular", "osd"]).halign(gtk::Align::End).valign(gtk::Align::Start).margin_top(12).margin_end(12).build();
    let show = |b: &gtk::Button, on: bool| {
        b.set_icon_name(if on { "bookmark-filled-symbolic" } else { "bookmark-outline-symbolic" });
        b.set_tooltip_text(Some(crate::i18n::t(if on { "Stop keeping this memory" } else { "Keep this memory" })));
    };
    show(&b, kept.get());
    let (win, client) = (win.clone(), client.clone());
    b.connect_clicked(move |b| {
        let (c, id, kept, w, on, weak) = (client.clone(), id.clone(), kept.clone(), win.clone(), !kept.get(), b.downgrade());
        b.set_sensitive(false);
        crate::ui::sheet::change(&win, async move { c.keep_memory(&id, on).await }, {
            let weak = weak.clone();
            move |_| {
                kept.set(on);
                if let Some(b) = weak.upgrade() {
                    show(&b, on);
                }
                w.toast(crate::i18n::t(if on { "Memory kept" } else { "Memory no longer kept" }));
            }
        }, move || {
            if let Some(b) = weak.upgrade() {
                b.set_sensitive(true);
            }
        });
    });
    b
}

/// The memories that were kept with the bookmark.
pub fn kept_memories(win: &Window, client: Client) {
    let flow = gtk::FlowBox::builder().min_children_per_line(3).max_children_per_line(8).selection_mode(gtk::SelectionMode::None).homogeneous(true).column_spacing(10).row_spacing(10).valign(gtk::Align::Start).margin_start(12).margin_end(12).margin_top(8).margin_bottom(16).build();
    let stack = gtk::Stack::new();
    stack.add_named(&crate::ui::util::loading_page(crate::i18n::t("Loading…")), Some("wait"));
    stack.add_named(&gtk::ScrolledWindow::builder().child(&flow).hscrollbar_policy(gtk::PolicyType::Never).build(), Some("list"));
    stack.add_named(&adw::StatusPage::builder().icon_name("bookmark-outline-symbolic").title(crate::i18n::t("No kept memories yet")).description(crate::i18n::t("Tap the bookmark while a memory plays to keep it here.")).build(), Some("none"));
    let nav = crate::ui::util::toolbar_page(crate::i18n::t("Kept memories"), &crate::ui::util::back_bar(), &stack);
    let (w, stack, flow) = (win.clone(), stack.downgrade(), flow.downgrade());
    // Also when coming back from a memory: it may not be kept any more.
    nav.connect_shown(move |_| {
        let (c, c2, w2, stack, flow) = (client.clone(), client.clone(), w.clone(), stack.clone(), flow.clone());
        crate::ui::sheet::run(&w, async move { c.kept_memories().await }, move |list| {
            let (Some(stack), Some(flow)) = (stack.upgrade(), flow.upgrade()) else { return };
            flow.remove_all();
            stack.set_visible_child_name(if list.is_empty() { "none" } else { "list" });
            for m in list {
                flow.append(&memory_card(&w2, &c2, m));
            }
        });
    });
    win.push(&nav);
}
