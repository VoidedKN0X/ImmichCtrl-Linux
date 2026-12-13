// SPDX-License-Identifier: GPL-3.0-only
//! The Photos tab (PhotosScreen.kt): memories ("On this day") along the top, then the timeline.

use std::rc::Rc;

use adw::prelude::*;

use crate::api::calls::TimelineQuery;
use crate::data::thumbs;
use crate::rt;
use crate::ui::{grid, viewer, window::Window};

pub fn view(win: &Window, header: &adw::HeaderBar) -> gtk::Widget {
    let Some(client) = win.client() else { return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() };
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let memories = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    memories.set_margin_start(12);
    memories.set_margin_end(12);
    memories.set_margin_top(6);
    memories.set_margin_bottom(6);
    let mem_scroll = gtk::ScrolledWindow::builder().child(&memories).vscrollbar_policy(gtk::PolicyType::Never).visible(false).build();
    root.append(&mem_scroll);
    let p = crate::data::prefs::load();
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Photos(TimelineQuery {
        visibility: Some("timeline".into()),
        with_stacked: Some(true),
        with_partners: p.with_partners.then_some(true),
        ..Default::default()
    })));
    mem_scroll.set_visible(false);
    let show_memories = p.show_memories;
    root.append(&g.widget);
    let title = header.title_widget().unwrap_or_else(|| adw::WindowTitle::new(crate::i18n::t("Photos"), "").upcast());
    grid::selection_actions(win, &client, &g, header, &title);

    // "On this day".
    let (win2, c2) = (win.clone(), client.clone());
    rt::spawn_local(async move {
        let now = gtk::glib::DateTime::now_utc().ok().and_then(|d| d.format_iso8601().ok()).map(|s| s.to_string()).unwrap_or_default();
        let c = c2.clone();
        let Ok(list) = rt::run(async move { c.memories(&now).await }).await else { return };
        for m in list.into_iter().filter(|m| !m.assets.is_empty()) {
            let years = m.data.get("year").and_then(|y| y.as_i64()).map(|y| {
                let this_year = gtk::glib::DateTime::now_local().map(|d| d.year() as i64).unwrap_or(y);
                let n = this_year - y;
                if n == 1 { crate::i18n::t("1 year ago").to_string() } else { crate::i18n::f("{n} years ago", &[("n", &n as &dyn std::fmt::Display)]) }
            }).unwrap_or_else(|| crate::i18n::t("On this day").into());
            let card = gtk::Overlay::new();
            card.add_css_class("memory-card");
            card.set_size_request(110, 150);
            card.set_overflow(gtk::Overflow::Hidden);
            let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).build();
            card.set_child(Some(&pic));
            card.add_overlay(&gtk::Label::builder().label(&years).valign(gtk::Align::End).halign(gtk::Align::Start).css_classes(["memory-label"]).build());
            let p = pic.downgrade();
            thumbs::load(&c2, &m.assets[0].id, thumbs::Size::Thumb, move |t| {
                if let (Some(p), Some(t)) = (p.upgrade(), t) {
                    p.set_paintable(Some(&t));
                }
            });
            let click = gtk::GestureClick::new();
            let (win, c3, assets) = (win2.clone(), c2.clone(), m.assets.iter().map(|a| a.to_asset()).collect::<Vec<_>>());
            click.connect_released(move |_, _, _, _| crate::ui::viewer_extra::slideshow(&win, c3.clone(), assets.clone(), 0));
            card.add_controller(click);
            memories.append(&card);
            mem_scroll.set_visible(show_memories);
        }
    });
    root.upcast()
}
