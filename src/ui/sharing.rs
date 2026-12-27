// SPDX-License-Identifier: GPL-3.0-only
//! People shared with other users of the server (Immich 3.3 and later), and the group whose faces are
//! recognised together (3.2 and later).

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::models::{GroupRequest, Person, PersonUser, User};
use crate::api::Client;
use crate::i18n::{f, plural, t};
use crate::ui::{sheet, util, window::Window};

/// What stands under the name on a person's page.
pub fn said(p: &Person) -> Option<String> {
    match (p.shared_by.first(), p.shared_with.len()) {
        (Some(u), _) => Some(f("Shared by {a0}", &[("a0", &named(&u.name, &u.email))])),
        (None, 0) => None,
        (None, n) => Some(plural("Shared with {a0} person", "Shared with {a0} people", n)),
    }
}

fn named(name: &str, email: &str) -> String {
    if name.trim().is_empty() { email.to_string() } else { name.to_string() }
}

/// (A role that isn't known yet is shown as the server names it.)
fn role(r: &str) -> String {
    match r {
        "read" => t("Can view").into(),
        "write" => t("Can edit").into(),
        "admin" => t("Can edit and share").into(),
        r => r.into(),
    }
}

fn user_row(name: &str, email: &str, subtitle: &str) -> adw::ActionRow {
    let shown = named(name, email);
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(&shown)).subtitle_lines(0).build();
    // (Without a name the address stands there already.)
    if subtitle != shown {
        r.set_subtitle(&glib::markup_escape_text(subtitle));
    }
    r.add_prefix(&adw::Avatar::new(40, Some(&shown), true));
    r
}

/// Closes the sheet, then goes on.
fn after(d: &adw::Dialog, then: impl Fn() + 'static) -> impl Fn() + 'static {
    let d = d.downgrade();
    move || {
        if let Some(d) = d.upgrade() {
            d.close();
        }
        then();
    }
}

/// Who sees this person: as the server says it now. `then` shows the page again after a change.
pub fn person(win: &Window, client: &Client, id: &str, then: Rc<dyn Fn()>) {
    let (w, c, c2, id2) = (win.clone(), client.clone(), client.clone(), id.to_string());
    sheet::run(win, async move { c.person(&id2).await }, move |p| {
        let list = sheet::list();
        let d = sheet::open(&w, t("Share this person"), &sheet::scrolling(&list), 0);
        let me = w.account().map(|a| a.user_id).unwrap_or_default();
        for u in &p.shared_by {
            let r = user_row(&u.name, &u.email, t("Shares this person with you"));
            let stop = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).tooltip_text(t("Stop seeing this person")).css_classes(["flat", "circular"]).build();
            r.add_suffix(&stop);
            let (w, c, id, me, by, then) = (w.clone(), c2.clone(), p.id.clone(), me.clone(), u.clone(), then.clone());
            let go = after(&d, move || {
                let (w2, c, id, me, by2, then) = (w.clone(), c.clone(), id.clone(), me.clone(), by.clone(), then.clone());
                sheet::confirm(&w, t("Stop seeing this person?"), &f("Only {a0} can share it with you again.", &[("a0", &named(&by.name, &by.email))]), t("Stop"), true, move || {
                    let (c, id, me, by, then) = (c.clone(), id.clone(), me.clone(), by2.id.clone(), then.clone());
                    sheet::change(&w2, async move { c.unshare_person(&id, &me, Some(&by)).await }, |_| {}, move || then());
                });
            });
            stop.connect_clicked(move |_| go());
            list.append(&r);
        }
        for u in &p.shared_with {
            let r = user_row(&u.name, &u.email, &role(&u.role));
            r.set_activatable(true);
            r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let (w, c, id, u, then) = (w.clone(), c2.clone(), p.id.clone(), u.clone(), then.clone());
            let go = after(&d, move || roles(&w, &c, &id, &u, true, then.clone()));
            r.connect_activated(move |_| go());
            list.append(&r);
        }
        let add = sheet::row("list-add-symbolic", t("Share with someone"));
        let has: Vec<String> = p.shared_with.iter().chain(&p.shared_by).map(|u| u.id.clone()).chain([me]).collect();
        let go = after(&d, {
            let (w, c, id, then) = (w.clone(), c2.clone(), p.id.clone(), then.clone());
            move || {
                let (w2, c2, id, then) = (w.clone(), c.clone(), id.clone(), then.clone());
                pick_user(&w, &c, t("Share with someone"), has.clone(), move |u| roles(&w2, &c2, &id, &PersonUser { id: u.id, name: u.name, email: u.email, role: String::new() }, false, then.clone()));
            }
        });
        add.connect_activated(move |_| go());
        list.append(&add);
    });
}

/// What someone may do with the person. Nothing is shared before one of these is tapped.
fn roles(win: &Window, client: &Client, person: &str, u: &PersonUser, has: bool, then: Rc<dyn Fn()>) {
    let who = named(&u.name, &u.email);
    let mut v: Vec<sheet::Item> = ["read", "write", "admin"]
        .into_iter()
        .map(|r| {
            let (w, c, id, uid, who, then) = (win.clone(), client.clone(), person.to_string(), u.id.clone(), who.clone(), then.clone());
            let icon = if u.role == r { "object-select-symbolic" } else { match r { "read" => "view-reveal-symbolic", "write" => "document-edit-symbolic", _ => "system-users-symbolic" } };
            sheet::item(icon, &role(r), move || {
                let (c, id, uid, then) = (c.clone(), id.clone(), uid.clone(), then.clone());
                sheet::change_task(&w, f("Shared with {a0}", &[("a0", &who)]), async move { c.share_person(&id, &uid, r).await }, move || then());
            })
        })
        .collect();
    if has {
        let (w, c, id, uid) = (win.clone(), client.clone(), person.to_string(), u.id.clone());
        v.push(sheet::danger("user-trash-symbolic", t("Stop sharing"), move || {
            let (c, id, uid, then) = (c.clone(), id.clone(), uid.clone(), then.clone());
            sheet::change(&w, async move { c.unshare_person(&id, &uid, None).await }, |_| {}, move || then());
        }));
    }
    sheet::actions(win, &who, v);
}

/// The server's users without `has`.
fn pick_user(win: &Window, client: &Client, title: &'static str, has: Vec<String>, then: impl Fn(User) + 'static) {
    let (w, c, then) = (win.clone(), client.clone(), Rc::new(then));
    sheet::run(win, async move { c.users().await }, move |users| {
        let list = sheet::list();
        let d = sheet::open(&w, title, &sheet::scrolling(&list), 0);
        let others: Vec<_> = users.into_iter().filter(|u| !has.contains(&u.id)).collect();
        if others.is_empty() {
            list.append(&adw::ActionRow::builder().title(t("No one else to choose.")).build());
        }
        for u in others {
            let r = user_row(&u.name, &u.email, &u.email);
            r.set_activatable(true);
            let then = then.clone();
            let go = after(&d, move || then(u.clone()));
            r.connect_activated(move |_| go());
            list.append(&r);
        }
    });
}

struct Group {
    id: String,
    me: String,
    users: Vec<User>,
    asked: Vec<GroupRequest>,
    /// Who asks you: the invitation, and who is in that group (when the server tells).
    asks: Vec<(GroupRequest, Vec<User>)>,
    everyone: Vec<User>,
}

async fn load(c: Client) -> anyhow::Result<Group> {
    let me = c.me().await?;
    let id = me.cluster_group_id;
    let everyone = c.users().await.unwrap_or_default();
    let (users, asked) = if id.is_empty() { (vec![], vec![]) } else { (c.group_users(&id).await?, c.group_asked(&id).await?) };
    let mut asks = vec![];
    for r in c.group_requests().await? {
        let who = c.group_users(&r.cluster_group_id).await.unwrap_or_default();
        asks.push((r, who));
    }
    Ok(Group { id, me: me.id, users, asked, asks, everyone })
}

/// The group: who is in it, who was asked, and who asks you.
pub fn group(win: &Window, client: Client) {
    let page = adw::PreferencesPage::new();
    let title = t("Recognise faces together");
    win.push(&util::toolbar_page(title, &util::back_bar(), &page));
    page.add(&adw::PreferencesGroup::builder().description(t("Immich looks for faces in each user's photos separately. In a group it does that for everyone's photos together, so the same person is found once.")).build());
    let shown: Rc<RefCell<Vec<adw::PreferencesGroup>>> = Default::default();
    let again: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Default::default();
    let show: Rc<dyn Fn()> = Rc::new({
        let (win, client, page, shown, again) = (win.clone(), client.clone(), page.clone(), shown.clone(), Rc::downgrade(&again));
        move || {
            let (w, c, page, shown, again) = (win.clone(), client.clone(), page.clone(), shown.clone(), again.clone());
            sheet::run(&win, load(client.clone()), move |g| {
                for old in shown.take() {
                    page.remove(&old);
                }
                let again: Rc<dyn Fn()> = Rc::new(move || {
                    if let Some(f) = again.upgrade().and_then(|a| a.borrow().clone()) {
                        f();
                    }
                });
                for p in groups(&w, &c, g, again) {
                    page.add(&p);
                    shown.borrow_mut().push(p);
                }
            });
        }
    });
    again.replace(Some(show.clone()));
    page.connect_destroy(move |_| drop(again.take()));
    show();
}

fn groups(win: &Window, client: &Client, g: Group, again: Rc<dyn Fn()>) -> Vec<adw::PreferencesGroup> {
    let mut all = vec![];
    let small = |icon: &str, tip: &str| gtk::Button::builder().icon_name(icon).valign(gtk::Align::Center).tooltip_text(tip).css_classes(["flat", "circular"]).build();
    if !g.asks.is_empty() {
        let p = adw::PreferencesGroup::builder().title(t("Invitations")).build();
        for (r, who) in g.asks {
            let names: Vec<String> = who.iter().map(|u| named(&u.name, &u.email)).collect();
            let from = if names.is_empty() { t("Another group").to_string() } else { names.join(", ") };
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&from)).subtitle(t("asks you to join")).title_lines(0).build();
            let (no, yes) = (small("window-close-symbolic", t("Decline")), small("object-select-symbolic", t("Join")));
            row.add_suffix(&no);
            row.add_suffix(&yes);
            {
                let (w, c, id, again) = (win.clone(), client.clone(), r.id.clone(), again.clone());
                no.connect_clicked(move |_| {
                    let (c, id, again) = (c.clone(), id.clone(), again.clone());
                    sheet::change(&w, async move { c.drop_group_request(&id).await }, |_| {}, move || again());
                });
            }
            let (w, c, again) = (win.clone(), client.clone(), again.clone());
            yes.connect_clicked(move |_| {
                let (w2, c, id, again) = (w.clone(), c.clone(), r.id.clone(), again.clone());
                sheet::confirm(&w, t("Join this group?"), t("Your photos' faces are then recognised together with theirs. You leave the group you are in now."), t("Join"), false, move || {
                    let (c, id, again) = (c.clone(), id.clone(), again.clone());
                    sheet::change(&w2, async move { c.join_group(&id).await }, |_| {}, move || again());
                });
            });
            p.add(&row);
        }
        all.push(p);
    }
    if g.id.is_empty() {
        return all;
    }
    let p = adw::PreferencesGroup::builder().title(t("In your group")).build();
    for u in &g.users {
        p.add(&user_row(&u.name, &u.email, if u.id == g.me { t("You") } else { &u.email }));
    }
    for r in &g.asked {
        let u = g.everyone.iter().find(|u| u.id == r.user_id).cloned().unwrap_or_default();
        // (The list of users didn't come: still a row that says something.)
        let name = if named(&u.name, &u.email).is_empty() { t("Someone else") } else { &u.name };
        let row = user_row(name, &u.email, t("Asked, no answer yet"));
        let take = small("window-close-symbolic", t("Take the invitation back"));
        row.add_suffix(&take);
        let (w, c, id, again) = (win.clone(), client.clone(), r.id.clone(), again.clone());
        take.connect_clicked(move |_| {
            let (c, id, again) = (c.clone(), id.clone(), again.clone());
            sheet::change(&w, async move { c.drop_group_request(&id).await }, |_| {}, move || again());
        });
        p.add(&row);
    }
    let ask = sheet::row("list-add-symbolic", t("Invite someone"));
    {
        let has: Vec<String> = g.users.iter().map(|u| u.id.clone()).chain(g.asked.iter().map(|r| r.user_id.clone())).chain([g.me.clone()]).collect();
        let (w, c, id, again) = (win.clone(), client.clone(), g.id.clone(), again.clone());
        ask.connect_activated(move |_| {
            let (w2, c2, id, again) = (w.clone(), c.clone(), id.clone(), again.clone());
            pick_user(&w, &c, t("Invite someone"), has.clone(), move |u| {
                let (c, id, again) = (c2.clone(), id.clone(), again.clone());
                let done = f("{a0} was asked", &[("a0", &named(&u.name, &u.email))]);
                sheet::change_task(&w2, done, async move { c.ask_into_group(&id, &u.id).await }, move || again());
            });
        });
    }
    p.add(&ask);
    if g.users.iter().any(|u| u.id != g.me) {
        let leave = sheet::row("system-log-out-symbolic", t("Leave the group"));
        leave.add_css_class("danger");
        let (w, c) = (win.clone(), client.clone());
        leave.connect_activated(move |_| {
            let (w2, c, id, again) = (w.clone(), c.clone(), g.id.clone(), again.clone());
            sheet::confirm(&w, t("Leave the group?"), t("Faces in your photos are then recognised separately again."), t("Leave"), true, move || {
                let (c, id, again) = (c.clone(), id.clone(), again.clone());
                sheet::change(&w2, async move { c.leave_group(&id).await }, |_| {}, move || again());
            });
        });
        p.add(&leave);
    }
    all.push(p);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_sees_a_person() {
        let u = |n: &str| PersonUser { name: n.into(), email: "a@example.org".into(), ..Default::default() };
        assert_eq!(said(&Person::default()), None);
        assert!(said(&Person { shared_with: vec![u("Alex"), u("")], ..Default::default() }).unwrap().contains('2'));
        assert!(said(&Person { shared_by: vec![u("")], ..Default::default() }).unwrap().contains("a@example.org"));
        assert_eq!(role("owner"), "owner");
    }
}
