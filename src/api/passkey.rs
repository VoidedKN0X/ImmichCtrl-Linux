// SPDX-License-Identifier: GPL-3.0-only
//! Signing in with a passkey (Passkey.kt): the server's own page asks for it in the browser and comes back with a code.
//! From Immich 4 on.

use anyhow::Result;
use base64::Engine;
use rand::RngCore;
use reqwest::Method;
use serde_json::{json, Value};
use sha2::Digest;

use super::models::{LoginResponse, Passkey};
use super::{Client, Connection};

/// Whether the sign-in page offers it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Offer {
    No,
    /// Custom headers and a client certificate don't go along to the browser.
    NeedsDirectAccess,
    Yes,
}

/// A passkey belongs to a host name with https. `on`: Immich 4 or newer, with passkeys turned on.
fn offer(base: &str, on: bool, conn: &Connection) -> Offer {
    let Ok(u) = reqwest::Url::parse(base) else { return Offer::No };
    if !on || u.scheme() != "https" || u.path() != "/api" || !matches!(u.host(), Some(url::Host::Domain(_))) {
        return Offer::No;
    }
    if conn.client_cert_pem.is_some() || conn.headers.iter().any(|h| !h.0.trim().is_empty()) { Offer::NeedsDirectAccess } else { Offer::Yes }
}

/// The page's own question ends after 5 minutes.
const LIMIT_MS: i64 = 10 * 60_000;

/// A passkey sign-in that was started and not answered yet. Only in memory, and never shown or logged: the server gives
/// its sign-in for the code only together with `verifier`, so another program that catches the link has nothing to use.
pub struct Ask {
    pub client: Client,
    verifier: String,
    /// Milliseconds since boot.
    started: i64,
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    Code(String),
    Cancelled,
    Failed,
    TooLate,
}

pub fn is_answer(link: &str) -> bool {
    reqwest::Url::parse(link).is_ok_and(|u| u.scheme() == "app.immich" && u.path() == "/passkey-callback")
}

impl Ask {
    pub fn new(client: Client, now: i64) -> Self {
        let mut v = [0u8; 48];
        rand::thread_rng().fill_bytes(&mut v);
        Self { client, verifier: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v), started: now }
    }

    /// The server's page for it, to open in the browser.
    pub fn page(&self) -> String {
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(self.verifier.as_bytes()));
        format!("{}/auth/passkey#codeChallenge={challenge}", self.client.base.trim_end_matches("/api"))
    }

    /// What the page came back with, at `at`.
    pub fn read(&self, link: &str, at: i64) -> Answer {
        if !(0..=LIMIT_MS).contains(&(at - self.started)) {
            return Answer::TooLate;
        }
        let Ok(u) = reqwest::Url::parse(link) else { return Answer::Failed };
        let get = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.to_string());
        match (get("code").filter(|c| !c.trim().is_empty()), get("error")) {
            (Some(c), _) => Answer::Code(c),
            (None, Some(_)) => Answer::Failed,
            (None, None) => Answer::Cancelled,
        }
    }

    /// The sign-in for that code. It counts once, and for a minute.
    pub async fn exchange(&self, code: &str) -> Result<LoginResponse> {
        self.client.send(Method::POST, "/auth/exchange", &json!({"code": code, "codeVerifier": self.verifier})).await
    }
}

impl Client {
    /// Apps can sign in with a passkey at this server.
    pub async fn has_passkeys(&self) -> bool {
        self.ask_major().await;
        self.at_least(4, 0) && self.get::<Value>("/public/config", &[]).await.is_ok_and(|v| v["passkey"]["enabled"] == true)
    }
    pub async fn passkey_offer(&self, conn: &Connection) -> Offer {
        offer(&self.base, self.has_passkeys().await, conn)
    }
    pub async fn passkeys(&self) -> Result<Vec<Passkey>> {
        self.get("/passkeys", &[]).await
    }
    pub async fn rename_passkey(&self, id: &str, name: &str) -> Result<()> {
        self.send_unit(Method::PATCH, &format!("/passkeys/{id}"), Some(&json!({"name": name}))).await
    }
    pub async fn delete_passkey(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/passkeys/{id}"), None).await
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{serve, Answer as Said};
    use super::*;

    #[test]
    fn offered_only_where_it_can_work() {
        let plain = Connection::default();
        let headers = Connection { headers: vec![("CF-Access".into(), "x".into())], ..Default::default() };
        let cert = Connection { client_cert_pem: Some("x".into()), ..Default::default() };
        let good = "https://photos.example.org/api";
        assert_eq!(offer(good, true, &plain), Offer::Yes);
        assert_eq!(offer("https://photos.example.org:8443/api", true, &plain), Offer::Yes);
        assert_eq!(offer(good, true, &headers), Offer::NeedsDirectAccess);
        assert_eq!(offer(good, true, &cert), Offer::NeedsDirectAccess);
        for no in ["http://photos.example.org/api", "https://192.0.2.7/api", "https://[2001:db8::1]/api", "https://example.org/photos/api", "rubbish"] {
            assert_eq!(offer(no, true, &headers), Offer::No, "{no}");
        }
        assert_eq!(offer(good, false, &headers), Offer::No);
    }

    #[test]
    fn the_answer_counts_for_ten_minutes() {
        let a = Ask::new(Client::new("https://photos.example.org/api", None).unwrap(), 1000);
        let link = |q: &str| format!("app.immich:///passkey-callback{q}");
        assert_eq!(a.read(&link("?code=abc%2B1"), 2000), Answer::Code("abc+1".into()));
        assert_eq!(a.read(&link("?code=&error=no"), 2000), Answer::Failed);
        assert_eq!(a.read(&link(""), 2000), Answer::Cancelled);
        assert_eq!(a.read(&link("?code=abc"), 1000 + LIMIT_MS + 1), Answer::TooLate);
        assert_eq!(a.read(&link("?code=abc"), 0), Answer::TooLate);
        assert!(is_answer(&link("?code=1")) && !is_answer("app.immich:///oauth-callback?code=1") && !is_answer("https://x.example/passkey-callback"));
        // The page gets the challenge, never the verifier; each sign-in has its own.
        assert!(a.page().starts_with("https://photos.example.org/auth/passkey#codeChallenge=") && !a.page().contains(&a.verifier));
        assert!((43..=128).contains(&a.verifier.len()) && Ask::new(a.client.clone(), 0).verifier != a.verifier);
    }

    #[tokio::test]
    async fn the_code_goes_to_the_server_that_was_asked_with_its_verifier() {
        let f = serve(|_, p, _| match p {
            "/api/auth/exchange" => Said::Json(201, r#"{"accessToken":"t","userId":"u","name":"Sam","userEmail":"sam@example.org"}"#.into()),
            _ => Said::Json(404, "{}".into()),
        });
        let a = Ask::new(f.client.clone(), 0);
        assert_eq!(a.exchange("c1").await.unwrap().user_id, "u");
        let asked = f.asked.lock().unwrap().join("|");
        assert!(asked.contains("c1") && asked.contains(&a.verifier), "sent with it");
    }

    #[tokio::test]
    async fn an_older_server_isnt_asked_for_its_settings() {
        for (major, on) in [(3, false), (4, true)] {
            let f = serve(move |_, p, _| match p {
                "/api/server/version" => Said::Json(200, json!({"major": major, "minor": 4, "patch": 0}).to_string()),
                _ => Said::Json(200, r#"{"passkey":{"enabled":true}}"#.into()),
            });
            assert_eq!(f.client.has_passkeys().await, on);
            assert_eq!(f.asked.lock().unwrap().iter().any(|a| a.contains("public/config")), on);
        }
    }
}
