// SPDX-License-Identifier: GPL-3.0-only
//! Sign in (SignInScreen.kt): server address, then email and password, OAuth or an API key.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use base64::Engine;
use rand::RngCore;
use sha2::Digest;

use crate::api::passkey::{Answer, Ask, Offer};
use crate::api::{self, AuthType, Client};
use crate::data::account::{self, Account};
use crate::rt;
use crate::ui::{util, window::Window};

/// Immich's mobile redirect, which servers already allow for the official app (SessionManager.kt).
pub const OAUTH_REDIRECT: &str = "app.immich:///oauth-callback";

pub fn page(win: &Window) -> adw::NavigationPage {
    make(win, crate::i18n::t("Your Immich photo library and backup."), "")
}

/// The saved sign-in is gone: says so, with the address of the server filled in.
pub fn again(win: &Window, address: &str) -> adw::NavigationPage {
    make(win, crate::i18n::t("The saved sign-in can't be read any more. Sign in again."), address)
}

fn make(win: &Window, about: &str, address: &str) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let intro = adw::PreferencesGroup::new();
    // (Not a status page: it scrolls by itself, and was cut off as soon as the text needed a second line.)
    let top = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(12).margin_bottom(6).margin_start(12).margin_end(12).build();
    top.append(&gtk::Image::builder().icon_name("com.vknxworks.ImmichCtrl").pixel_size(80).build());
    top.append(&gtk::Label::builder().label("ImmichCtrl").css_classes(["title-2"]).build());
    top.append(&gtk::Label::builder().label(about).wrap(true).justify(gtk::Justification::Center).build());
    intro.add(&top);
    page.add(&intro);

    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Server")).description(crate::i18n::t("The address you open Immich at, like photos.example.com or http://192.168.0.10:2283")).build();
    let server = adw::EntryRow::builder().title(crate::i18n::t("Server address")).text(address).build();
    crate::ui::hint::fits(&server);
    server.set_input_purpose(gtk::InputPurpose::Url);
    g.add(&server);
    page.add(&g);

    // Custom headers and a client certificate, sent with every request to this server.
    let conn_group = adw::PreferencesGroup::new();
    let expander = adw::ExpanderRow::builder().title(crate::i18n::t("Connection")).subtitle(crate::i18n::t("Headers for Cloudflare Access or an auth proxy, and a client certificate")).build();
    let add_header = crate::ui::util::button_row(adw::ButtonRow::builder().title(crate::i18n::t("Add a header")).start_icon_name("list-add-symbolic"));
    let cert_row = adw::ActionRow::builder().title(crate::i18n::t("Client certificate")).subtitle(crate::i18n::t("None")).activatable(true).build();
    cert_row.add_suffix(&gtk::Image::from_icon_name("document-open-symbolic"));
    expander.add_row(&add_header);
    expander.add_row(&cert_row);
    conn_group.add(&expander);
    page.add(&conn_group);
    let headers: Rc<RefCell<Vec<(adw::EntryRow, adw::EntryRow, adw::ActionRow)>>> = Default::default();
    {
        let (expander, headers) = (expander.clone(), headers.clone());
        add_header.connect_activated(move |_| {
            let name = adw::EntryRow::builder().title(crate::i18n::t("Header name")).build();
            crate::ui::hint::fits(&name);
            crate::ui::util::said_as(&name, crate::i18n::t("Header name (e.g. CF-Access-Client-Id)"));
            let example = gtk::Label::builder().label(crate::i18n::t("For example CF-Access-Client-Id")).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).margin_start(12).margin_end(12).margin_top(8).margin_bottom(8).css_classes(["dim-label", "caption"]).build();
            let value = adw::EntryRow::builder().title(crate::i18n::t("Value")).build();
            crate::ui::hint::fits(&value);
            let holder = adw::ActionRow::builder().title(crate::i18n::f("Header {n}", &[("n", &(headers.borrow().len() + 1) as &dyn std::fmt::Display)])).build();
            expander.add_row(&name);
            if headers.borrow().is_empty() {
                expander.add_row(&example);
            }
            expander.add_row(&value);
            headers.borrow_mut().push((name, value, holder));
        });
    }
    let cert_pem: Rc<RefCell<Option<String>>> = Default::default();
    {
        let (win, cert_pem, row2) = (win.clone(), cert_pem.clone(), cert_row.clone());
        cert_row.connect_activated(move |_| {
            let (win2, cert_pem, cert_row) = (win.clone(), cert_pem.clone(), row2.clone());
            crate::data::away::expect_return();
            gtk::FileDialog::builder().title(crate::i18n::t("Client certificate (.p12, .pfx or .pem)")).build().open(Some(win.widget()), gtk::gio::Cancellable::NONE, move |r| {
                let Ok(file) = r else { return };
                let Some(path) = file.path() else { return };
                let Ok(bytes) = std::fs::read(&path) else { return };
                let pass = gtk::PasswordEntry::builder().activates_default(true).show_peek_icon(true).build();
                let d = adw::AlertDialog::new(Some(crate::i18n::t("Certificate password")), Some(crate::i18n::t("Leave empty if the file has no password.")));
                d.set_extra_child(Some(&pass));
                d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Use"))]);
                d.set_default_response(Some("ok"));
                let (win3, name) = (win2.clone(), path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
                d.connect_response(None, move |_, resp| {
                    if resp != "ok" {
                        return;
                    }
                    match api::client_cert_to_pem(&bytes, &pass.text()) {
                        Ok(pem) => {
                            cert_pem.replace(Some(pem));
                            cert_row.set_subtitle(&gtk::glib::markup_escape_text(&name));
                        }
                        Err(e) => win3.toast(&util::humanize(&e)),
                    }
                });
                d.present(Some(win2.widget()));
            });
        });
    }

    let error = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["error"]).visible(false).build();
    let next = gtk::Button::builder().label(crate::i18n::t("Next")).css_classes(["suggested-action", "pill"]).build();
    crate::ui::fit::button(&next);
    let spinner = adw::Spinner::builder().visible(false).build();
    let bg = adw::PreferencesGroup::new();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 12);
    col.append(&error);
    col.append(&next);
    col.append(&spinner);
    bg.add(&col);
    page.add(&bg);

    let go: Rc<dyn Fn(String)> = Rc::new({
        let (win, error, next, spinner, headers, cert_pem) = (win.clone(), error.clone(), next.clone(), spinner.clone(), headers.clone(), cert_pem.clone());
        move |address: String| {
            let conn = api::Connection {
                headers: headers.borrow().iter().map(|(n, v, _)| (n.text().to_string(), v.text().to_string())).filter(|(n, _)| !n.trim().is_empty()).collect(),
                client_cert_pem: cert_pem.borrow().clone(),
            };
            error.set_visible(false);
            next.set_sensitive(false);
            spinner.set_visible(true);
            let (win, error, next, spinner) = (win.clone(), error.clone(), next.clone(), spinner.clone());
            let conn2 = conn.clone();
            rt::spawn_local(async move {
                let res = rt::run(async move {
                    let base = api::discover(&address, &conn2).await?;
                    let c = Client::with_connection(&base, None, &conn2)?;
                    let s = c.settings(false).await.unwrap_or_default();
                    let passkey = c.passkey_offer(s.passkeys, &conn2);
                    // Test instances only: the stand-in server has no https.
                    let passkey = if crate::hook!("IMMICHCTRL_BROWSER").is_ok() && s.passkeys { Offer::Yes } else { passkey };
                    Ok::<_, anyhow::Error>((c, s.features, passkey))
                })
                .await;
                next.set_sensitive(true);
                spinner.set_visible(false);
                match res {
                    Ok((c, f, passkey)) => win.push(&methods_page(&win, c, f, passkey, conn)),
                    Err(e) => {
                        if let Some(fb) = e.downcast_ref::<api::HttpFallbackNeeded>() {
                            // As on Android: offer plain http, after saying what that means.
                            let d = adw::AlertDialog::new(
                                Some(crate::i18n::t("Connect without encryption?")),
                                Some(&crate::i18n::f("A secure (HTTPS) connection didn't work ({a0}).\n\nOver http, your password and photos travel unencrypted. Only do this on your own network.", &[("a0", &fb.reason as &dyn std::fmt::Display)])),
                            );
                            d.connect_map(|d| crate::ui::sheet::whole_buttons(d.upcast_ref()));
                            d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("http", crate::i18n::t("Use http"))]);
                            d.set_response_appearance("http", adw::ResponseAppearance::Destructive);
                            let (addr, error2) = (fb.http_address.clone(), error.clone());
                            let retry = RETRY.with(|r| r.borrow().clone());
                            d.connect_response(None, move |_, r| {
                                if r == "http" {
                                    if let Some(retry) = &retry {
                                        retry(addr.clone());
                                    }
                                } else {
                                    error2.set_label(crate::i18n::t("Couldn't connect over HTTPS."));
                                    error2.set_visible(true);
                                }
                            });
                            d.present(Some(win.widget()));
                        } else {
                            error.set_label(&util::humanize(&e));
                            error.set_visible(true);
                        }
                    }
                }
            });
        }
    });
    RETRY.with(|r| r.replace(Some(go.clone())));
    {
        let (go, server) = (go.clone(), server.clone());
        next.connect_clicked(move |_| {
            let t = server.text().to_string();
            if !t.trim().is_empty() {
                go(t);
            }
        });
    }
    {
        let go = go.clone();
        server.connect_entry_activated(move |e| {
            let t = e.text().to_string();
            if !t.trim().is_empty() {
                go(t);
            }
        });
    }
    // No server: the photos and videos on this phone, as a gallery. A server can be added later.
    let pg = adw::PreferencesGroup::new();
    let phone = gtk::Button::builder().label(crate::i18n::t("Use without a server")).css_classes(["pill"]).build();
    crate::ui::fit::button(&phone);
    if let Some(l) = phone.child().and_downcast::<gtk::Label>() {
        l.set_justify(gtk::Justification::Center);
    }
    pg.add(&phone);
    page.add(&pg);
    {
        let w = win.clone();
        phone.connect_clicked(move |_| {
            let mut p = crate::data::prefs::load();
            p.phone_only = true;
            crate::data::prefs::save(&p);
            crate::ui::local::phone_home(&w);
        });
    }
    if win.account().is_none() {
        crate::ui::account::left(win, &page);
    }
    util::toolbar_page(crate::i18n::t("Sign in"), &crate::ui::util::back_bar(), &page)
}

thread_local! {
    static RETRY: RefCell<Option<Rc<dyn Fn(String)>>> = const { RefCell::new(None) };
}

fn methods_page(win: &Window, client: Client, f: api::models::ServerFeatures, passkey: Offer, conn: api::Connection) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    page.add(&adw::PreferencesGroup::builder().title(glib_escape(&client.base)).build());
    if f.oauth {
        let g = adw::PreferencesGroup::builder().description(crate::i18n::t("Sign in through your server's own sign-in page.")).build();
        let b = gtk::Button::builder().label(crate::i18n::t("Sign in with OAuth")).css_classes(["suggested-action", "pill"]).build();
        crate::ui::fit::button(&b);
        g.add(&b);
        page.add(&g);
        let (win, client) = (win.clone(), client.clone());
        let conn = conn.clone();
        b.connect_clicked(move |_| start_oauth(&win, client.clone(), conn.clone()));
    }
    if f.password_login || !f.oauth {
        let g = adw::PreferencesGroup::new();
        let email = adw::EntryRow::builder().title(crate::i18n::t("Email")).build();
        crate::ui::hint::fits(&email);
        email.set_input_purpose(gtk::InputPurpose::Email);
        let pass = adw::PasswordEntryRow::builder().title(crate::i18n::t("Password")).build();
        crate::ui::hint::fits(&pass);
        g.add(&email);
        g.add(&pass);
        page.add(&g);
        let bg = adw::PreferencesGroup::new();
        let b = gtk::Button::builder().label(crate::i18n::t("Sign in")).css_classes(["suggested-action", "pill"]).build();
        crate::ui::fit::button(&b);
        bg.add(&b);
        page.add(&bg);
        let go = {
            let (win, client, email, pass, conn) = (win.clone(), client.clone(), email.clone(), pass.clone(), conn.clone());
            move |w: &gtk::Widget| {
                let conn = conn.clone();
                let (e, p) = (email.text().to_string(), pass.text().to_string());
                if e.trim().is_empty() || p.is_empty() {
                    return;
                }
                w.set_sensitive(false);
                let (win, client, w) = (win.clone(), client.clone(), w.clone());
                rt::spawn_local(async move {
                    let c = client.clone();
                    let res = rt::run(async move { c.login(e.trim(), &p).await }).await;
                    w.set_sensitive(true);
                    match res {
                        Ok(r) => complete(&win, client, AuthType::Bearer, r.access_token, conn.clone()),
                        Err(err) => win.toast(&util::humanize(&err)),
                    }
                });
            }
        };
        let g2 = go.clone();
        b.connect_clicked(move |b| g2(b.upcast_ref()));
        pass.connect_entry_activated(move |e| go(e.upcast_ref()));
    }
    match passkey {
        Offer::Yes => {
            let g = adw::PreferencesGroup::new();
            let b = gtk::Button::builder().label(crate::i18n::t("Sign in with a passkey")).css_classes(["pill"]).build();
            crate::ui::fit::button(&b);
            g.add(&b);
            page.add(&g);
            let (win, client) = (win.clone(), client.clone());
            b.connect_clicked(move |_| ask_passkey(&win, client.clone()));
        }
        Offer::NeedsDirectAccess => page.add(&adw::PreferencesGroup::builder().description(crate::i18n::t("Signing in with a passkey isn't possible here: it happens in your browser, and that doesn't send your custom headers or client certificate.")).build()),
        Offer::No => {}
    }
    // API key (Settings in Immich → API keys), as on Android.
    let g = adw::PreferencesGroup::builder().title(crate::i18n::t("Or use an API key")).build();
    let key = adw::PasswordEntryRow::builder().title(crate::i18n::t("API key")).show_apply_button(true).build();
    crate::ui::hint::fits(&key);
    g.add(&key);
    page.add(&g);
    {
        let (win, client) = (win.clone(), client.clone());
        key.connect_apply(move |e| {
            let k = e.text().trim().to_string();
            if !k.is_empty() {
                complete(&win, client.clone(), AuthType::ApiKey, k, conn.clone());
            }
        });
    }
    let nav = util::toolbar_page(crate::i18n::t("Sign in"), &crate::ui::util::back_bar(), &page);
    // Left: nobody waits for the browser any more.
    let w = win.clone();
    util::on_left(win, &nav, move || w.set_passkey(None));
    nav
}

/// The passkey is used on the server's own page, in the browser. That page signs in and out again there.
fn ask_passkey(win: &Window, client: Client) {
    let w = win.clone();
    crate::ui::sheet::confirm(
        win,
        crate::i18n::t("Open this in your browser?"),
        crate::i18n::t("Your browser can't keep this page separate. If you're signed in to this server in your browser, that sign-in ends."),
        crate::i18n::t("Continue"),
        false,
        move || {
            let ask = Ask::new(client.clone(), crate::ui::util::since_boot());
            let page = ask.page();
            w.set_passkey(Some(ask));
            w.toast(crate::i18n::t("Finish signing in in the browser. You'll come back here automatically."));
            let w2 = w.clone();
            util::browse(&w, &page, move || w2.set_passkey(None));
        },
    );
}

/// What the server's page came back with, at `at`. A sign-in that is there already is only replaced after a yes.
pub fn finish_passkey(win: &Window, ask: Ask, link: &str, at: i64) {
    let code = match ask.read(link, at) {
        Answer::Code(c) => c,
        Answer::Cancelled => return win.toast(crate::i18n::t("The passkey sign-in was cancelled.")),
        Answer::Failed => return win.toast(crate::i18n::t("The passkey sign-in didn't work. Try again.")),
        Answer::TooLate => return win.toast(crate::i18n::t("The passkey sign-in took too long. Start it again.")),
    };
    let (win, run) = (win.clone(), win.passkey_run());
    rt::spawn_local(async move {
        let client = ask.client.clone();
        let login = match rt::run(async move { ask.exchange(&code).await }).await {
            Ok(l) => l,
            Err(_) if win.passkey_run() != run => return,
            // "Invalid code": it ends after a minute.
            Err(e) if e.downcast_ref::<api::ApiError>().is_some_and(|e| e.status.as_u16() == 401) => return win.toast(crate::i18n::t("The passkey sign-in took too long. Start it again.")),
            Err(e) => return win.toast(&util::humanize(&e)),
        };
        // Signs out again at the server what nobody uses. Without an answer it stays in the account's list of devices.
        let end = {
            let c = client.with_auth((AuthType::Bearer, login.access_token.clone()));
            move || {
                let c = c.clone();
                rt::spawn_local(async move { _ = rt::run(async move { c.logout().await }).await });
            }
        };
        let there = rt::run(account::all()).await;
        // (Right before what follows: the lock can have come on while the keyring was asked.)
        win.unlocked().await;
        // The page was left while the server answered.
        if win.passkey_run() != run {
            return end();
        }
        let key = format!("{}|{}", client.base, login.user_id);
        let there = match there {
            Ok(l) => l.into_iter().find(|a| a.key() == key),
            Err(e) if e.is::<account::Unreadable>() => None,
            Err(e) => {
                end();
                return win.toast(&util::humanize(&e));
            }
        };
        // The account keeps the headers it was saved with.
        let conn = there.as_ref().map(|a| a.connection.clone()).unwrap_or_default();
        let Some(a) = there else { return complete(&win, client, AuthType::Bearer, login.access_token, conn) };
        let server = a.server.trim_end_matches("/api").to_string();
        let d = adw::AlertDialog::new(
            Some(crate::i18n::t("Replace this sign-in?")),
            Some(&crate::i18n::f("{a0} is already signed in to {a1} in ImmichCtrl. Use the new sign-in instead?", &[("a0", &a.email as &dyn std::fmt::Display), ("a1", &server)])),
        );
        d.add_responses(&[("cancel", crate::i18n::t("Cancel")), ("ok", crate::i18n::t("Replace"))]);
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        let w = win.clone();
        d.connect_response(None, move |_, r| {
            // (Not when the page was left with the question open.)
            if r == "ok" && w.passkey_run() == run {
                complete(&w, client.clone(), AuthType::Bearer, login.access_token.clone(), conn.clone());
            } else {
                end();
            }
        });
        d.present(Some(win.widget()));
    });
}

fn start_oauth(win: &Window, client: Client, conn: api::Connection) {
    let mut v = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut v);
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    let mut s = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut s);
    let state = hex::encode(s);
    let win = win.clone();
    rt::spawn_local(async move {
        let (c, st, ch) = (client.clone(), state.clone(), challenge.clone());
        match rt::run(async move { c.oauth_authorize(OAUTH_REDIRECT, &st, &ch).await }).await {
            Ok(a) => {
                win.set_oauth(Some((client, state, verifier, conn)));
                win.toast(crate::i18n::t("Finish signing in in the browser. You'll come back here automatically."));
                crate::data::away::expect_return();
                gtk::UriLauncher::new(&a.url).launch(Some(win.widget()), gtk::gio::Cancellable::NONE, |_| {});
            }
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

pub fn finish_oauth(win: &Window, client: Client, url: String, state: String, verifier: String, conn: api::Connection) {
    let win = win.clone();
    rt::spawn_local(async move {
        let c = client.clone();
        match rt::run(async move { c.oauth_callback(&url, &state, &verifier).await }).await {
            Ok(r) => complete(&win, client, AuthType::Bearer, r.access_token, conn),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

/// Test instances only: signs in with "server|email|password".
pub fn test_login(win: &Window, spec: &str) {
    let mut it = spec.splitn(3, '|').map(str::to_string);
    let (Some(server), Some(email), Some(pass)) = (it.next(), it.next(), it.next()) else { return };
    let win = win.clone();
    rt::spawn_local(async move {
        let conn = api::Connection::default();
        let c2 = conn.clone();
        let res = rt::run(async move {
            let base = api::discover(&server, &c2).await?;
            let c = Client::with_connection(&base, None, &c2)?;
            let r = c.login(&email, &pass).await?;
            Ok::<_, anyhow::Error>((c, r.access_token))
        })
        .await;
        match res {
            Ok((c, token)) => complete(&win, c, AuthType::Bearer, token, conn),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

/// Checks the credentials, saves the account to the keyring and opens the library.
fn complete(win: &Window, client: Client, auth: AuthType, secret: String, connection: api::Connection) {
    let win = win.clone();
    // Somebody signs in: asked anew, also with the key that was refused before.
    api::ask_again();
    rt::spawn_local(async move {
        let c = client.with_auth((auth, secret.clone()));
        let res = rt::run(async move {
            let me = c.me().await?;
            let mut a = Account { server: c.base.clone(), auth, secret, user_id: me.id, name: me.name, email: me.email, connection, local_server: None, use_local: false };
            // Signed in again: its address at home stays. (A list that can't be read is put aside by the saving.)
            if let Some(old) = account::all().await.unwrap_or_default().into_iter().find(|x| x.key() == a.key()) {
                (a.local_server, a.use_local) = (old.local_server, old.use_local);
            }
            account::save(&a).await?;
            Ok::<_, anyhow::Error>(a)
        })
        .await;
        match res {
            Ok(a) => win.signed_in(a),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}
