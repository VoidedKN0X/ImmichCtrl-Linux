// SPDX-License-Identifier: GPL-3.0-only
//! Sign in (SignInScreen.kt): server address, then email and password, OAuth or an API key.

use adw::prelude::*;
use base64::Engine;
use rand::RngCore;
use sha2::Digest;

use crate::api::{self, AuthType, Client};
use crate::data::account::{self, Account};
use crate::rt;
use crate::ui::{util, window::Window};

/// Immich's mobile redirect, which servers already allow for the official app (SessionManager.kt).
pub const OAUTH_REDIRECT: &str = "app.immich:///oauth-callback";

pub fn page(win: &Window) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    let intro = adw::PreferencesGroup::new();
    let status = adw::StatusPage::builder()
        .icon_name("com.vknxworks.ImmichCtrl")
        .title("ImmichCtrl")
        .description("Your Immich photo library and backup.")
        .build();
    status.add_css_class("compact");
    intro.add(&status);
    page.add(&intro);
    let g = adw::PreferencesGroup::builder().title("Server").description("The address you open Immich at, like photos.example.com").build();
    let server = adw::EntryRow::builder().title("Server address").show_apply_button(true).build();
    server.set_input_purpose(gtk::InputPurpose::Url);
    g.add(&server);
    page.add(&g);
    let win2 = win.clone();
    server.connect_apply(move |e| {
        let text = e.text().to_string();
        e.set_sensitive(false);
        let (win, e) = (win2.clone(), e.clone());
        rt::spawn_local(async move {
            let res = rt::run(async move {
                let base = api::discover(&text).await?;
                let c = Client::new(&base, None)?;
                let f = c.features().await.unwrap_or_default();
                Ok::<_, anyhow::Error>((c, f))
            })
            .await;
            e.set_sensitive(true);
            match res {
                Ok((c, f)) => win.push(&methods_page(&win, c, f)),
                Err(err) => win.toast(&util::humanize(&err)),
            }
        });
    });
    util::toolbar_page("Sign in", &adw::HeaderBar::new(), &page)
}

fn methods_page(win: &Window, client: Client, f: api::models::ServerFeatures) -> adw::NavigationPage {
    let page = adw::PreferencesPage::new();
    page.add(&adw::PreferencesGroup::builder().title(glib_escape(&client.base)).build());
    if f.oauth {
        let g = adw::PreferencesGroup::builder().description("Sign in through your server's own sign-in page.").build();
        let b = gtk::Button::builder().label("Sign in with OAuth").css_classes(["suggested-action", "pill"]).build();
        g.add(&b);
        page.add(&g);
        let (win, client) = (win.clone(), client.clone());
        b.connect_clicked(move |_| start_oauth(&win, client.clone()));
    }
    if f.password_login || !f.oauth {
        let g = adw::PreferencesGroup::new();
        let email = adw::EntryRow::builder().title("Email").build();
        email.set_input_purpose(gtk::InputPurpose::Email);
        let pass = adw::PasswordEntryRow::builder().title("Password").build();
        g.add(&email);
        g.add(&pass);
        page.add(&g);
        let bg = adw::PreferencesGroup::new();
        let b = gtk::Button::builder().label("Sign in").css_classes(["suggested-action", "pill"]).build();
        bg.add(&b);
        page.add(&bg);
        let go = {
            let (win, client, email, pass) = (win.clone(), client.clone(), email.clone(), pass.clone());
            move |w: &gtk::Widget| {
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
                        Ok(r) => complete(&win, client, AuthType::Bearer, r.access_token),
                        Err(err) => win.toast(&util::humanize(&err)),
                    }
                });
            }
        };
        let g2 = go.clone();
        b.connect_clicked(move |b| g2(b.upcast_ref()));
        pass.connect_entry_activated(move |e| go(e.upcast_ref()));
    }
    // API key (Settings in Immich → API keys), as on Android.
    let g = adw::PreferencesGroup::builder().title("Or use an API key").build();
    let key = adw::PasswordEntryRow::builder().title("API key").show_apply_button(true).build();
    g.add(&key);
    page.add(&g);
    {
        let (win, client) = (win.clone(), client.clone());
        key.connect_apply(move |e| {
            let k = e.text().trim().to_string();
            if !k.is_empty() {
                complete(&win, client.clone(), AuthType::ApiKey, k);
            }
        });
    }
    util::toolbar_page("Sign in", &adw::HeaderBar::new(), &page)
}

fn start_oauth(win: &Window, client: Client) {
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
                win.set_oauth(Some((client, state, verifier)));
                win.toast("Finish signing in in the browser. You'll come back here automatically.");
                gtk::UriLauncher::new(&a.url).launch(Some(win.widget()), gtk::gio::Cancellable::NONE, |_| {});
            }
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

pub fn finish_oauth(win: &Window, client: Client, url: String, state: String, verifier: String) {
    let win = win.clone();
    rt::spawn_local(async move {
        let c = client.clone();
        match rt::run(async move { c.oauth_callback(&url, &state, &verifier).await }).await {
            Ok(r) => complete(&win, client, AuthType::Bearer, r.access_token),
            Err(e) => win.toast(&util::humanize(&e)),
        }
    });
}

/// Checks the credentials, saves the account to the keyring and opens the library.
fn complete(win: &Window, client: Client, auth: AuthType, secret: String) {
    let win = win.clone();
    rt::spawn_local(async move {
        let c = client.with_auth((auth, secret.clone()));
        let res = rt::run(async move {
            let me = c.me().await?;
            let a = Account { server: c.base.clone(), auth, secret, user_id: me.id, name: me.name, email: me.email };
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
