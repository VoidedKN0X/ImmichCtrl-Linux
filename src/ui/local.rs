// SPDX-License-Identifier: GPL-3.0-only
//! Photos and videos that are files on this phone (On this device, offline albums).

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::api::Client;
use crate::rt;
use crate::ui::{util, window::Window};

const VIDEO: &[&str] = &["mp4", "mov", "mkv", "webm", "3gp", "avi", "m4v"];

fn is_video(p: &std::path::Path) -> bool {
    p.extension().map(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

/// A grid of local files; tap to view, with upload for what isn't backed up.
pub fn folder_page(win: &Window, client: Client, files: Vec<PathBuf>) {
    let flow = gtk::FlowBox::builder().min_children_per_line(3).max_children_per_line(7).selection_mode(gtk::SelectionMode::None).homogeneous(true).column_spacing(2).row_spacing(2).build();
    let files = Rc::new(files);
    let backed = crate::backup::backed_up_paths(&client.owner);
    for (i, f) in files.iter().enumerate().take(2000) {
        let ov = gtk::Overlay::new();
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).height_request(110).build();
        ov.set_child(Some(&pic));
        if !backed.contains(&f.display().to_string()) {
            ov.add_overlay(&gtk::Image::builder().icon_name("cloud-disabled-symbolic").halign(gtk::Align::End).valign(gtk::Align::Start).css_classes(["cell-heart"]).tooltip_text(crate::i18n::t("Not backed up")).build());
        }
        load_local(&pic, f.clone());
        let b = gtk::Button::builder().child(&ov).css_classes(["flat", "asset-cell"]).build();
        let (w, files) = (win.clone(), files.clone());
        b.connect_clicked(move |_| view(&w, files.clone(), i));
        flow.append(&b);
    }
    let header = crate::ui::util::back_bar();
    let upload = gtk::Button::builder().icon_name("send-to-symbolic").tooltip_text(crate::i18n::t("Back up what isn't yet")).build();
    header.pack_end(&upload);
    {
        let w = win.clone();
        upload.connect_clicked(move |_| {
            crate::api::ask_again();
            crate::backup::run_now(&w);
        });
    }
    let _ = client;
    win.push(&util::toolbar_page(crate::i18n::t("On this device"), &header, &gtk::ScrolledWindow::builder().child(&flow).vexpand(true).build()));
}

/// A small decoded copy of a local photo (videos show their icon).
fn load_local(pic: &gtk::Picture, path: PathBuf) {
    if is_video(&path) {
        // (Whole and in the middle, not filling the cell like a photo.)
        pic.set_content_fit(gtk::ContentFit::ScaleDown);
        pic.set_paintable(Some(&gtk::IconTheme::for_display(&gdk::Display::default().unwrap()).lookup_icon("video-x-generic-symbolic", &[], 64, 1, gtk::TextDirection::None, gtk::IconLookupFlags::empty())));
        return;
    }
    let w = pic.downgrade();
    rt::spawn_local(async move {
        let px = rt::run(async move {
            tokio::task::spawn_blocking(move || {
                let img = image::open(&path).ok()?.thumbnail(256, 256).to_rgba8();
                Some((img.width(), img.height(), img.into_raw()))
            })
            .await
            .ok()
            .flatten()
        })
        .await;
        if let (Some((w0, h0, data)), Some(p)) = (px, w.upgrade()) {
            let tex = gdk::MemoryTexture::new(w0 as i32, h0 as i32, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(data), (w0 * 4) as usize);
            p.set_paintable(Some(&tex));
        }
    });
}

/// Full-screen view of local files: swipe, zoom by double-tap, videos play.
fn view(win: &Window, files: Rc<Vec<PathBuf>>, start: usize) {
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::SlideLeftRight).build();
    stack.add_css_class("viewer");
    let index = Rc::new(std::cell::Cell::new(start));
    let show = {
        let (stack, files) = (stack.clone(), files.clone());
        move |i: usize| {
            let f = &files[i];
            let w: gtk::Widget = if is_video(f) {
                let v = gtk::Video::for_file(Some(&gio::File::for_path(f)));
                v.set_autoplay(true);
                crate::ui::quiet::video(&v);
                v.upcast()
            } else {
                gtk::Picture::builder().file(&gio::File::for_path(f)).content_fit(gtk::ContentFit::Contain).build().upcast()
            };
            let name = format!("f{i}");
            stack.add_named(&w, Some(&name));
            stack.set_visible_child_name(&name);
        }
    };
    show(start);
    let swipe = gtk::GestureSwipe::new();
    {
        let (index, files) = (index.clone(), files.clone());
        swipe.connect_swipe(move |_, vx, vy| {
            if vx.abs() < vy.abs() || vx.abs() < 300.0 {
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
    stack.add_controller(swipe);
    win.push(&util::toolbar_page(crate::i18n::t("Photo"), &crate::ui::util::back_bar(), &stack));
}

/// "Use without a server": this phone's photos and videos as a gallery, by date.
pub fn phone_home(win: &Window) {
    let p = crate::data::prefs::load();
    let mut files: Vec<PathBuf> = p.backup_folders.iter().flat_map(|f| crate::backup::media_in(std::path::Path::new(f))).collect();
    files.sort_by_key(|f| std::cmp::Reverse(std::fs::metadata(f).and_then(|m| m.modified()).ok()));
    let flow = gtk::FlowBox::builder().min_children_per_line(3).max_children_per_line(7).selection_mode(gtk::SelectionMode::None).homogeneous(true).column_spacing(2).row_spacing(2).build();
    let files = Rc::new(files);
    for (i, f) in files.iter().enumerate().take(5000) {
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).height_request(110).build();
        load_local(&pic, f.clone());
        let b = gtk::Button::builder().child(&pic).css_classes(["flat", "asset-cell"]).build();
        let (w, files) = (win.clone(), files.clone());
        b.connect_clicked(move |_| view(&w, files.clone(), i));
        flow.append(&b);
    }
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
    let page = util::toolbar_page(crate::i18n::t("Photos"), &header, &gtk::ScrolledWindow::builder().child(&flow).vexpand(true).build());
    win.nav().replace(&[page]);
}
