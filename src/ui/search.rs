// SPDX-License-Identifier: GPL-3.0-only
//! The Search tab (SearchScreen.kt): smart search ("dog on a beach") or file names, and people.

use std::rc::Rc;

use adw::prelude::*;
use serde_json::json;

use crate::rt;
use crate::ui::{grid, library, util, window::Window};

pub fn view(win: &Window) -> gtk::Widget {
    let Some(client) = win.client() else { return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() };
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let entry = gtk::SearchEntry::builder().placeholder_text("Search your photos").margin_start(12).margin_end(12).margin_top(6).build();
    let mode = gtk::DropDown::from_strings(&["Smart search", "File name", "Description", "Text in photo"]);
    mode.set_margin_start(12);
    mode.set_halign(gtk::Align::Start);
    root.append(&entry);
    root.append(&mode);
    let results = gtk::Box::new(gtk::Orientation::Vertical, 0);
    results.set_vexpand(true);
    // Before searching: people, as on Android.
    results.append(&library::people_strip(win, client.clone()));
    root.append(&results);
    let win2 = win.clone();
    entry.connect_activate(move |e| {
        let q = e.text().trim().to_string();
        if q.is_empty() {
            return;
        }
        let m = mode.selected();
        let (win, client, results) = (win2.clone(), client.clone(), results.clone());
        while let Some(c) = results.first_child() {
            results.remove(&c);
        }
        results.append(&util::loading_page("Searching…"));
        rt::spawn_local(async move {
            let c = client.clone();
            let res = rt::run(async move {
                match m {
                    0 => c.smart_search(&q, 1).await,
                    1 => c.metadata_search(json!({"originalFileName": q, "size": 200})).await,
                    2 => c.metadata_search(json!({"description": q, "size": 200})).await,
                    _ => c.metadata_search(json!({"ocr": q, "size": 200})).await,
                }
            })
            .await;
            while let Some(c) = results.first_child() {
                results.remove(&c);
            }
            match res {
                Ok(r) => {
                    let assets = r.items.iter().map(|a| a.to_asset()).collect();
                    let g = Rc::new(grid::Grid::new(&win, client, grid::Source::List(assets)));
                    results.append(&g.widget);
                }
                Err(e) => win.toast(&util::humanize(&e)),
            }
        });
    });
    root.upcast()
}
