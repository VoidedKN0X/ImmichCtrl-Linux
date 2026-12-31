// SPDX-License-Identifier: GPL-3.0-only
//! Photos and videos that are files on this phone (On this device, offline albums).

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::Client;
use crate::ui::{util, window::Window};

const VIDEO: &[&str] = &["mp4", "mov", "mkv", "webm", "3gp", "avi", "m4v"];

fn is_video(p: &std::path::Path) -> bool {
    p.extension().map(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

/// A grid of local files; tap to view, with upload for what isn't backed up.
pub fn folder_page(win: &Window, client: Client, files: Vec<PathBuf>) {
    let grid = photo_grid(win, files, Some(crate::backup::backed_up_paths(&client.owner)));
    let header = crate::ui::util::back_bar();
    let upload = gtk::Button::builder().icon_name("send-to-symbolic").tooltip_text(crate::i18n::t("Back up what isn't yet")).visible(!crate::data::prefs::load().read_only).build();
    header.pack_end(&upload);
    {
        let w = win.clone();
        upload.connect_clicked(move |_| {
            crate::api::ask_again();
            crate::backup::run_now(&w);
        });
    }
    win.push(&util::toolbar_page(crate::i18n::t("On this device"), &header, &grid));
}

/// The photos and videos in rows; only the rows near the screen hold a picture. `backed`: which ones are on the
/// server, the others get a mark.
fn photo_grid(win: &Window, files: Vec<PathBuf>, backed: Option<HashSet<String>>) -> gtk::ScrolledWindow {
    let names: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    let model = gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let over = gtk::Overlay::builder().margin_top(1).margin_bottom(1).margin_start(1).margin_end(1).css_classes(["asset-cell"]).build();
        over.set_child(Some(&gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).width_request(110).height_request(110).build()));
        over.add_overlay(&gtk::Image::builder().icon_name("cloud-disabled-symbolic").halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["cell-heart"]).tooltip_text(crate::i18n::t("Not backed up")).build());
        item.set_child(Some(&over));
    });
    let files = Rc::new(files);
    let of = |item: &glib::Object| {
        let item = item.downcast_ref::<gtk::ListItem>()?;
        let over = item.child().and_downcast::<gtk::Overlay>()?;
        Some((item.position() as usize, over.child().and_downcast::<gtk::Picture>()?, over.last_child()?))
    };
    {
        let files = files.clone();
        factory.connect_bind(move |_, item| {
            let Some((i, pic, mark)) = of(item) else { return };
            let Some(f) = files.get(i) else { return };
            if let (Some(item), Some(name)) = (item.downcast_ref::<gtk::ListItem>(), f.file_name()) {
                item.set_accessible_label(&name.to_string_lossy());
            }
            mark.set_visible(backed.as_ref().is_some_and(|b| !b.contains(&f.display().to_string())));
            if is_video(f) {
                util::phone_icon(&pic, "video-x-generic-symbolic");
            } else {
                util::phone_thumb(&pic, f.clone());
            }
        });
    }
    factory.connect_unbind(move |_, item| {
        if let Some((_, pic, _)) = of(item) {
            util::no_thumb(&pic);
        }
    });
    let grid = gtk::GridView::builder().model(&gtk::NoSelection::new(Some(model))).factory(&factory).min_columns(3).max_columns(7).single_click_activate(true).build();
    let w = win.clone();
    grid.connect_activate(move |_, i| view(&w, files.clone(), i as usize));
    gtk::ScrolledWindow::builder().child(&grid).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build()
}

/// Full-screen view of local files: swipe, pinch or double-tap to zoom, videos play.
fn view(win: &Window, files: Rc<Vec<PathBuf>>, start: usize) {
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::SlideLeftRight).build();
    stack.add_css_class("viewer");
    let index = Rc::new(std::cell::Cell::new(start));
    let zoom = Rc::new(std::cell::Cell::new(1.0));
    let show = {
        let (stack, files, zoom) = (stack.clone(), files.clone(), zoom.clone());
        move |i: usize| {
            let f = &files[i];
            zoom.set(1.0);
            let w: gtk::Widget = if is_video(f) {
                let v = gtk::Video::new();
                crate::ui::hwgtk::show(&v, f, false);
                v.set_autoplay(true);
                crate::ui::quiet::video(&v);
                v.upcast()
            } else {
                util::phone_photo(f, Some(&zoom))
            };
            stack.add_child(&w);
            stack.set_visible_child(&w);
            // Keep only the last two.
            while stack.observe_children().n_items() > 2 {
                if let Some(first) = stack.first_child() {
                    stack.remove(&first);
                }
            }
        }
    };
    show(start);
    let swipe = gtk::GestureSwipe::new();
    // To the right the page's own "back" swipe would take the finger. (On the first photo it may; from the edge always.)
    let drag = gtk::GestureDrag::new();
    {
        let (index, zoom) = (index.clone(), zoom.clone());
        drag.connect_drag_update(move |g, dx, dy| {
            if zoom.get() <= 1.05 && index.get() > 0 {
                crate::ui::aside::right(g, dx, dy);
            }
        });
    }
    {
        let (index, files) = (index.clone(), files.clone());
        swipe.connect_swipe(move |_, vx, vy| {
            if zoom.get() > 1.05 || vx.abs() < vy.abs() || vx.abs() < 300.0 {
                return;
            }
            let i = index.get();
            if vx < 0.0 && i + 1 < files.len() {
                index.set(i + 1);
                show(i + 1);
            } else if vx > 0.0 && i > 0 {
                index.set(i - 1);
                show(i - 1);
            }
        });
    }
    stack.add_controller(swipe.clone());
    stack.add_controller(drag.clone());
    drag.group_with(&swipe);
    win.push(&util::toolbar_page(crate::i18n::t("Photo"), &crate::ui::util::back_bar(), &stack));
}

/// "Use without a server": this phone's photos and videos as a gallery, by date.
pub fn phone_home(win: &Window) {
    let p = crate::data::prefs::load();
    let mut files: Vec<PathBuf> = p.backup_folders.iter().flat_map(|f| crate::backup::media_in(std::path::Path::new(f))).collect();
    files.sort_by_key(|f| std::cmp::Reverse(std::fs::metadata(f).and_then(|m| m.modified()).ok()));
    let grid = photo_grid(win, files, None);
    let header = crate::ui::util::back_bar();
    let connect = gtk::Button::builder().label(crate::i18n::t("Add a server")).build();
    header.pack_end(&connect);
    {
        let w = win.clone();
        connect.connect_clicked(move |_| {
            let mut p = crate::data::prefs::load();
            p.phone_only = false;
            crate::data::prefs::save(&p);
            w.show_sign_in();
        });
    }
    let page = util::toolbar_page(crate::i18n::t("Photos"), &header, &grid);
    win.nav().replace(&[page]);
}
