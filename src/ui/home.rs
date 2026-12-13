// SPDX-License-Identifier: GPL-3.0-only
//! Photos, Search and Library on the floating glass tab bar; your picture opens You (AppRoot.kt).

use adw::prelude::*;

use crate::ui::{library, photos, search, window::Window, you};

pub fn page(win: &Window) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    let titles = [crate::i18n::t("Photos"), crate::i18n::t("Search"), crate::i18n::t("Library")];
    // Each tab's header has its title before the tab is built (the Photos tab swaps it for a
    // selection count and back).
    let headers: Vec<adw::HeaderBar> = titles
        .iter()
        .map(|t| {
            let h = adw::HeaderBar::new();
            h.set_title_widget(Some(&adw::WindowTitle::new(t, "")));
            h
        })
        .collect();
    let pages: [gtk::Widget; 3] = [photos::view(win, &headers[0]), search::view(win), library::view(win)];
    for (i, (name, icon)) in [("photos", "image-x-generic-symbolic"), ("search", "system-search-symbolic"), ("library", "folder-pictures-symbolic")].iter().enumerate() {
        let tv = adw::ToolbarView::new();
        let h = &headers[i];
        // Your profile picture at the top right opens You.
        let me = adw::Avatar::new(32, win.account().map(|a| a.name).as_deref(), true);
        let b = gtk::Button::builder().child(&me).css_classes(["flat", "circular"]).tooltip_text("You").build();
        let w = win.clone();
        b.connect_clicked(move |_| w.push(&you::page(&w)));
        h.pack_end(&b);
        tv.add_top_bar(h);
        tv.set_content(Some(&pages[i]));
        stack.add_titled_with_icon(&tv, Some(name), titles[i], icon);
    }
    let read_only = crate::data::prefs::load().read_only;
    if read_only {
        // Read-only mode: just the timeline, nothing can be changed.
        for name in ["search", "library"] {
            if let Some(c) = stack.child_by_name(name) {
                stack.remove(&c);
            }
        }
    }
    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Narrow).build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("ctrl-tabbar");
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    bar.append(&switcher);
    bar.set_visible(!read_only);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&bar);
    // Tablets and foldables: the tabs move to the header, the floating bar goes.
    let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MinWidth, 700.0, adw::LengthUnit::Sp));
    wide.add_setter(&bar, "visible", Some(&false.to_value()));
    for h in &headers {
        let top = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).visible(false).build();
        h.pack_start(&top);
        if !read_only {
            wide.add_setter(&top, "visible", Some(&true.to_value()));
        }
    }
    win.widget().add_breakpoint(wide);
    // For checking screens on a device: IMMICHCTRL_TAB=library, IMMICHCTRL_PAGE=you|settings|backup.
    if let Ok(t) = std::env::var("IMMICHCTRL_TAB") {
        stack.set_visible_child_name(&t);
    }
    if let Ok(p) = std::env::var("IMMICHCTRL_PAGE") {
        let w = win.clone();
        gtk::glib::idle_add_local_once(move || match p.as_str() {
            "settings" => w.push(&crate::ui::settings::page(&w)),
            "backup" => w.push(&crate::ui::backup_page::page(&w)),
            _ => w.push(&you::page(&w)),
        });
    }
    adw::NavigationPage::builder().title("ImmichCtrl").tag("home").child(&overlay).build()
}
