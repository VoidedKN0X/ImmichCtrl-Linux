// SPDX-License-Identifier: GPL-3.0-only
//! One album (AlbumScreen.kt): its photos, sharing with people (editors and viewers),
//! comments and likes, shared link, rename, description, order, offline and delete.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::json;

use crate::api::calls::TimelineQuery;
use crate::api::Client;
use crate::rt;
use crate::ui::{grid, library, util, viewer_extra, window::Window};

fn run<T: Send + 'static>(win: &Window, fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static, ok: impl FnOnce(T) + 'static) {
    let win = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(v) => ok(v),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

pub fn open(win: &Window, client: Client, id: String, name: String) {
    let header = crate::ui::util::back_bar();
    let title = adw::WindowTitle::new(&name, "");
    header.set_title_widget(Some(&title));
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(TimelineQuery { album_id: Some(id.clone()), ..Default::default() })));
    grid::selection_actions(win, &client, &g, &header, title.upcast_ref());
    // Remove the selected photos from this album.
    let remove = gtk::Button::builder().icon_name("list-remove-symbolic").tooltip_text(crate::i18n::t("Remove from album")).visible(false).build();
    header.pack_end(&remove);
    {
        let (win, client, id, g) = (win.clone(), client.clone(), id.clone(), g.clone());
        remove.connect_clicked(move |_| {
            let ids: Vec<String> = g.selection.borrow().iter().cloned().collect();
            let (c, id, g2, w) = (client.clone(), id.clone(), g.clone(), win.clone());
            run(&win, async move { c.remove_from_album(&id, &ids).await }, move |_| {
                w.toast(crate::i18n::t("Removed from the album"));
                g2.clear_selection();
                g2.reload();
            });
        });
    }
    {
        let remove = remove.clone();
        let g2 = g.clone();
        let prev = g2.selection.clone();
        let _ = prev;
        g.on_selection_extra(move |n| remove.set_visible(n > 0));
    }
    let menu = gio::Menu::new();
    let s1 = gio::Menu::new();
    s1.append(Some(crate::i18n::t("Add photos")), Some("album.add"));
    s1.append(Some(crate::i18n::t("Share with people")), Some("album.people"));
    s1.append(Some(crate::i18n::t("Share a link")), Some("album.link"));
    s1.append(Some(crate::i18n::t("Comments and likes")), Some("album.comments"));
    menu.append_section(None, &s1);
    let s2 = gio::Menu::new();
    s2.append(Some(crate::i18n::t("Rename")), Some("album.rename"));
    s2.append(Some(crate::i18n::t("Description")), Some("album.description"));
    s2.append(Some(crate::i18n::t("Newest or oldest first")), Some("album.order"));
    s2.append(Some(crate::i18n::t("Keep offline")), Some("album.offline"));
    menu.append_section(None, &s2);
    let s3 = gio::Menu::new();
    s3.append(Some(crate::i18n::t("Delete album")), Some("album.delete"));
    menu.append_section(None, &s3);
    header.pack_end(&gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(crate::i18n::t("More")).menu_model(&menu).build());

    let page = util::toolbar_page(&name, &header, &g.widget);
    let group = gio::SimpleActionGroup::new();
    let add = |n: &str, f: Box<dyn Fn()>| {
        let a = gio::SimpleAction::new(n, None);
        a.connect_activate(move |_, _| f());
        group.add_action(&a);
    };
    {
        let (w, c, id, g) = (win.clone(), client.clone(), id.clone(), g.clone());
        add("add", Box::new(move || pick_photos(&w, c.clone(), id.clone(), g.clone())));
    }
    {
        let (w, c, id) = (win.clone(), client.clone(), id.clone());
        add("people", Box::new(move || share_people(&w, c.clone(), id.clone())));
    }
    {
        let (w, c, id) = (win.clone(), client.clone(), id.clone());
        add("link", Box::new(move || viewer_extra::shared_link_dialog(&w, c.clone(), Some(id.clone()), None)));
    }
    {
        let (w, c, id) = (win.clone(), client.clone(), id.clone());
        add("comments", Box::new(move || comments(&w, c.clone(), id.clone())));
    }
    {
        let (w, c, id, title) = (win.clone(), client.clone(), id.clone(), title.clone());
        add("rename", Box::new(move || {
            let (w2, c, id, title) = (w.clone(), c.clone(), id.clone(), title.clone());
            library::ask_name(&w, crate::i18n::t("Rename album"), move |n| {
                let (c, id, title, n2) = (c.clone(), id.clone(), title.clone(), n.clone());
                run(&w2, async move { c.update_album(&id, json!({"albumName": n})).await }, move |_| {
                    title.set_title(&n2);
                    library::reload_albums();
                });
            });
        }));
    }
    {
        let (w, c, id, title) = (win.clone(), client.clone(), id.clone(), title.clone());
        add("description", Box::new(move || {
            let entry = gtk::Entry::builder().placeholder_text(crate::i18n::t("Description")).activates_default(true).build();
            let d = adw::AlertDialog::new(Some(crate::i18n::t("Description")), None);
            d.set_extra_child(Some(&entry));
            d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Save"))]);
            d.set_default_response(Some("ok"));
            let (w2, c, id, title) = (w.clone(), c.clone(), id.clone(), title.clone());
            d.connect_response(None, move |_, r| {
                if r != "ok" {
                    return;
                }
                let (c, id, title, text) = (c.clone(), id.clone(), title.clone(), entry.text().to_string());
                let t2 = text.clone();
                run(&w2, async move { c.update_album(&id, json!({"description": text})).await }, move |_| title.set_subtitle(&t2));
            });
            d.present(Some(w.widget()));
        }));
    }
    {
        let (w, c, id, g) = (win.clone(), client.clone(), id.clone(), g.clone());
        add("order", Box::new(move || {
            let (c, id, g, w2) = (c.clone(), id.clone(), g.clone(), w.clone());
            run(&w, async move {
                let a = c.album_full(&id).await?;
                let next = if a.order.as_deref() == Some("asc") { "desc" } else { "asc" };
                c.update_album(&id, json!({"order": next})).await?;
                Ok(next)
            }, move |next| {
                w2.toast(if next == "asc" { crate::i18n::t("Oldest first") } else { crate::i18n::t("Newest first") });
                g.reload();
            });
        }));
    }
    {
        let (w, c, id, name) = (win.clone(), client.clone(), id.clone(), name.clone());
        add("offline", Box::new(move || keep_offline(&w, c.clone(), id.clone(), name.clone())));
    }
    {
        let (w, c, id) = (win.clone(), client.clone(), id.clone());
        add("delete", Box::new(move || {
            let d = adw::AlertDialog::new(Some(crate::i18n::t("Delete this album?")), Some(crate::i18n::t("The photos stay in your library.")));
            d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Delete"))]);
            d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
            let (w2, c, id) = (w.clone(), c.clone(), id.clone());
            d.connect_response(None, move |_, r| {
                if r != "ok" {
                    return;
                }
                let (c, id, w3) = (c.clone(), id.clone(), w2.clone());
                run(&w2, async move { c.delete_album(&id).await }, move |_| {
                    w3.nav().pop();
                    library::reload_albums();
                });
            });
            d.present(Some(w.widget()));
        }));
    }
    page.insert_action_group("album", Some(&group));
    {
        let (c, id, title) = (client.clone(), id.clone(), title.clone());
        run(win, async move { c.album_full(&id).await }, move |a| {
            if !a.description.is_empty() {
                title.set_subtitle(&a.description);
            } else if a.shared {
                title.set_subtitle(&crate::i18n::f("Shared with {a0}", &[("a0", &a.album_users.len() as &dyn std::fmt::Display)]));
            }
        });
    }
    win.push(&page);
}

/// Pick photos from the timeline to add.
fn pick_photos(win: &Window, client: Client, album: String, target: Rc<grid::Grid>) {
    let header = crate::ui::util::back_bar();
    let t = adw::WindowTitle::new(crate::i18n::t("Add photos"), crate::i18n::t("Long-press, then tap to choose"));
    header.set_title_widget(Some(&t));
    let g = Rc::new(grid::Grid::new(win, client.clone(), grid::Source::Timeline(TimelineQuery { visibility: Some("timeline".into()), ..Default::default() })));
    g.start_selecting();
    let done = gtk::Button::builder().label(crate::i18n::t("Add")).css_classes(["suggested-action"]).build();
    header.pack_end(&done);
    let page = util::toolbar_page(crate::i18n::t("Add photos"), &header, &g.widget);
    {
        let t = t.clone();
        g.on_selection_extra(move |n| t.set_subtitle(&crate::i18n::f("{n} chosen", &[("n", &n as &dyn std::fmt::Display)])));
    }
    let w = win.clone();
    done.connect_clicked(move |_| {
        let ids: Vec<String> = g.selection.borrow().iter().cloned().collect();
        if ids.is_empty() {
            return;
        }
        let (c, album, target, w2) = (client.clone(), album.clone(), target.clone(), w.clone());
        run(&w, async move { c.add_to_album(&album, &ids).await.map(|_| ids.len()) }, move |n| {
            w2.toast(&crate::i18n::f("Added {n}", &[("n", &n as &dyn std::fmt::Display)]));
            w2.nav().pop();
            target.reload();
            library::reload_albums();
        });
    });
    win.push(&page);
}

/// Share with other people on the server, as editors or viewers.
fn share_people(win: &Window, client: Client, album: String) {
    let page = adw::PreferencesPage::new();
    let shared = adw::PreferencesGroup::builder().title(crate::i18n::t("Shared with")).build();
    let others = adw::PreferencesGroup::builder().title(crate::i18n::t("Add people")).build();
    page.add(&shared);
    page.add(&others);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&page));
    let d = adw::Dialog::builder().title(crate::i18n::t("Share with people")).content_height(560).child(&tv).build();
    d.present(Some(win.widget()));
    let (w, c) = (win.clone(), client.clone());
    run(win, async move { Ok((client.album_full(&album).await?, client.users().await?, album)) }, move |(a, users, album)| {
        let in_album: Vec<String> = a.album_users.iter().map(|u| u.user.id.clone()).collect();
        for u in &a.album_users {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&u.user.name)).subtitle(if u.role == "editor" { crate::i18n::t("Can add and remove photos") } else { crate::i18n::t("Can view") }).build();
            let rm = gtk::Button::builder().icon_name("list-remove-symbolic").tooltip_text(crate::i18n::t("Remove")).valign(gtk::Align::Center).css_classes(["flat"]).build();
            row.add_suffix(&rm);
            let (w, c, album, uid, group, row2) = (w.clone(), c.clone(), album.clone(), u.user.id.clone(), shared.clone(), row.clone());
            rm.connect_clicked(move |_| {
                let (c, album, uid, shared, row2) = (c.clone(), album.clone(), uid.clone(), group.clone(), row2.clone());
                run(&w, async move { c.remove_album_user(&album, &uid).await }, move |_| shared.remove(&row2));
            });
            shared.add(&row);
        }
        for u in users.into_iter().filter(|u| !in_album.contains(&u.id) && Some(&u.id) != a.owner.as_ref().map(|o| &o.id)) {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&u.name)).subtitle(glib::markup_escape_text(&u.email)).build();
            for (label, role) in [(crate::i18n::t("Viewer"), "viewer"), (crate::i18n::t("Editor"), "editor")] {
                let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).css_classes(["flat"]).build();
                let (w, c, album, uid) = (w.clone(), c.clone(), album.clone(), u.id.clone());
                b.connect_clicked(move |b| {
                    let (c, album, uid, b2, w2) = (c.clone(), album.clone(), uid.clone(), b.clone(), w.clone());
                    run(&w, async move { c.add_album_users(&album, &[uid], role).await }, move |_| {
                        b2.set_sensitive(false);
                        w2.toast(crate::i18n::t("Shared"));
                    });
                });
                row.add_suffix(&b);
            }
            others.add(&row);
        }
    });
}

/// Comments and likes on a shared album.
fn comments(win: &Window, client: Client, album: String) {
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).margin_start(12).margin_end(12).build();
    let entry = gtk::Entry::builder().placeholder_text(crate::i18n::t("Add a comment")).hexpand(true).build();
    let like = gtk::Button::builder().icon_name("emblem-favorite-symbolic").tooltip_text(crate::i18n::t("Like")).build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.set_margin_start(12);
    bar.set_margin_end(12);
    bar.set_margin_bottom(12);
    bar.append(&entry);
    bar.append(&like);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).build());
    col.append(&bar);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&col));
    let d = adw::Dialog::builder().title(crate::i18n::t("Comments and likes")).content_height(560).child(&tv).build();
    d.present(Some(win.widget()));
    let load: Rc<dyn Fn()> = Rc::new({
        let (w, c, album, list) = (win.clone(), client.clone(), album.clone(), list.clone());
        move || {
            let (c, album, list) = (c.clone(), album.clone(), list.clone());
            run(&w, async move { c.activities(&album, None).await }, move |acts| {
                while let Some(ch) = list.first_child() {
                    list.remove(&ch);
                }
                if acts.is_empty() {
                    list.append(&adw::ActionRow::builder().title(crate::i18n::t("No comments yet")).build());
                }
                for a in acts {
                    let text = if a.kind == "like" { "❤️".to_string() } else { a.comment.clone().unwrap_or_default() };
                    list.append(&adw::ActionRow::builder().title(glib::markup_escape_text(&a.user.name)).subtitle(glib::markup_escape_text(&text)).subtitle_lines(0).build());
                }
            });
        }
    });
    load();
    {
        let (w, c, album, load) = (win.clone(), client.clone(), album.clone(), load.clone());
        entry.connect_activate(move |e| {
            let t = e.text().trim().to_string();
            if t.is_empty() {
                return;
            }
            e.set_text("");
            let (c, album, load) = (c.clone(), album.clone(), load.clone());
            run(&w, async move { c.add_activity(&album, None, Some(&t)).await }, move |_| load());
        });
    }
    let (w, c) = (win.clone(), client);
    like.connect_clicked(move |_| {
        let (c, album, load) = (c.clone(), album.clone(), load.clone());
        run(&w, async move { c.add_activity(&album, None, None).await }, move |_| load());
    });
}

/// Downloads every photo in the album for viewing without a connection.
fn keep_offline(win: &Window, client: Client, album: String, name: String) {
    win.toast(&crate::i18n::f("Saving {name} on this phone…", &[("name", &name as &dyn std::fmt::Display)]));
    let w = win.clone();
    run(win, async move {
        let q = TimelineQuery { album_id: Some(album.clone()), ..Default::default() };
        let mut ids = vec![];
        for b in client.buckets(&q).await? {
            for a in client.bucket(&q, &b.time_bucket).await? {
                ids.push(a.id);
            }
        }
        let dir = crate::data::offline::album_dir(&album);
        tokio::fs::create_dir_all(&dir).await?;
        let mut files = vec![];
        for id in ids {
            let d = client.asset(&id).await?;
            let path = dir.join(format!("{id}-{}", d.original_file_name));
            if tokio::fs::metadata(&path).await.is_err() {
                client.download(&format!("/assets/{id}/original"), &path).await?;
            }
            files.push(path.display().to_string());
        }
        let n = files.len();
        crate::data::offline::save(&crate::data::offline::OfflineAlbum { id: album, name, files })?;
        Ok(n)
    }, move |n| w.toast(&crate::i18n::f("{n} photos and videos are now available offline", &[("n", &n as &dyn std::fmt::Display)])));
}
