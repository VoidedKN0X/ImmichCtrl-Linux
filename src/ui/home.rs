// SPDX-License-Identifier: GPL-3.0-only
//! Photos, Search and Library on the floating glass tab bar; your picture opens You (AppRoot.kt).

use adw::prelude::*;

use crate::ui::{library, photos, search, window::Window, you};

pub fn page(win: &Window) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    let titles = ["Photos", "Search", "Library"];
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
    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("ctrl-tabbar");
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    bar.append(&switcher);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&bar);
    adw::NavigationPage::builder().title("ImmichCtrl").tag("home").child(&overlay).build()
}
