// SPDX-License-Identifier: GPL-3.0-only
//! The Immich REST API, as the Android app uses it (data/api/ImmichClient.kt, Endpoints.kt).

pub mod sent_on;
pub mod calls;
#[cfg(test)]
pub mod fake;
pub mod models;

use anyhow::{bail, Context, Result};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const USER_AGENT: &str = concat!("ImmichCtrl/", env!("CARGO_PKG_VERSION"), " (Linux)");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthType {
    Bearer,
    ApiKey,
}

/// How to reach a server besides its address: extra headers (Cloudflare Access, auth
/// proxies) and a client certificate (mutual TLS), as on Android.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    pub headers: Vec<(String, String)>,
    /// PEM: the certificate chain and private key together.
    pub client_cert_pem: Option<String>,
}

impl Connection {
    /// The client for what is read, or the one for changes ([sent_on]).
    fn http(&self, changes: bool) -> Result<reqwest::Client> {
        let mut headers = reqwest::header::HeaderMap::new();
        for (k, v) in &self.headers {
            if k.trim().is_empty() {
                continue;
            }
            headers.insert(
                reqwest::header::HeaderName::from_bytes(k.trim().as_bytes()).with_context(|| format!("header name {k}"))?,
                reqwest::header::HeaderValue::from_str(v.trim()).with_context(|| format!("header value for {k}"))?,
            );
        }
        let mut b = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::custom(move |a| {
                // A redirect is only followed on the same server (scheme, host and port): an answer that
                // points elsewhere never takes the sign-in along (keys sent as headers are not removed by
                // the HTTP library the way a password is).
                let same = a.previous().last().is_some_and(|p| p.origin() == a.url().origin());
                if !same || a.previous().len() > 5 {
                    return a.stop();
                }
                match sent_on::refuse(&a).filter(|_| changes) {
                    Some(e) => a.error(e),
                    None => a.follow(),
                }
            }))
            .connect_timeout(std::time::Duration::from_secs(15));
        if let Some(pem) = &self.client_cert_pem {
            b = b.identity(reqwest::Identity::from_pem(pem.as_bytes()).map_err(|_| Said::t("The client certificate couldn't be read. Choose it again."))?);
        }
        Ok(b.build()?)
    }
}

/// Turns a PKCS#12 (.p12/.pfx) or PEM file into the PEM the client uses.
pub fn client_cert_to_pem(bytes: &[u8], password: &str) -> Result<String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if text.contains("-----BEGIN") {
            return Ok(text.to_string());
        }
    }
    let ks = p12_keystore::KeyStore::from_pkcs12(bytes, password, p12_keystore::Pkcs12ImportPolicy::Relaxed).map_err(|_| Said::t("The certificate couldn't be opened. Is the password right?"))?;
    let (_, chain) = ks.private_key_chain().ok_or_else(|| Said::t("This file has no private key"))?;
    let mut out = pem::encode(&pem::Pem::new("PRIVATE KEY", chain.key().as_der().to_vec()));
    for cert in chain.certs() {
        out.push_str(&pem::encode(&pem::Pem::new("CERTIFICATE", cert.as_der().to_vec())));
    }
    Ok(out)
}

#[derive(Clone)]
pub struct Client {
    /// The server's API root, e.g. https://photos.example.com/api
    pub base: String,
    auth: Option<(AuthType, String)>,
    http: reqwest::Client,
    changes: reqwest::Client,
    /// Whose sign-in this is (kept::mark): what is kept on the phone goes into that account's folder.
    /// Empty before signing in; nothing is kept then.
    pub owner: std::sync::Arc<str>,
}

/// A failure already told in plain words and in the phone's language.
#[derive(Debug)]
pub struct Said(pub String);
impl Said {
    pub fn t(s: &'static str) -> Self {
        Self(crate::i18n::t(s).to_string())
    }
}
impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Said {}

/// An error the server answered with (401, 404, …) and its message.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.status.as_u16())
    }
}
impl std::error::Error for ApiError {}

/// How long a question to the server may take (not a photo or an upload: those take as long as they take).
/// Without it a server that takes the question and never answers kept a page waiting for ever.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(120);

impl Client {
    pub fn new(base: &str, auth: Option<(AuthType, String)>) -> Result<Self> {
        Self::with_connection(base, auth, &Connection::default())
    }

    pub fn with_connection(base: &str, auth: Option<(AuthType, String)>, conn: &Connection) -> Result<Self> {
        Ok(Self { base: base.trim_end_matches('/').to_string(), auth, http: conn.http(false)?, changes: conn.http(true)?, owner: "".into() })
    }

    pub fn with_auth(&self, auth: (AuthType, String)) -> Self {
        Self { base: self.base.clone(), auth: Some(auth), http: self.http.clone(), changes: self.changes.clone(), owner: self.owner.clone() }
    }

    /// Signed in with an API key instead of a password.
    pub fn uses_api_key(&self) -> bool {
        matches!(self.auth, Some((AuthType::ApiKey, _)))
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    pub fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let http = if method == Method::GET { &self.http } else { &self.changes };
        let mut r = http.request(method, self.url(path));
        if let Some((kind, secret)) = &self.auth {
            r = match kind {
                AuthType::ApiKey => r.header("x-api-key", secret),
                AuthType::Bearer => r.bearer_auth(secret),
            };
        }
        r
    }

    /// Sends a change. One that would have gone on as a GET says so.
    pub async fn change(r: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        r.send().await.map_err(|e| match sent_on::message(&e) {
            Some(said) => Said(said).into(),
            None => e.into(),
        })
    }

    pub(crate) async fn check(resp: reqwest::Response) -> Result<reqwest::Response> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let body = resp.text().await.unwrap_or_default();
        let message = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v.get("message").map(|m| match m {
                Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; "),
                other => other.as_str().unwrap_or_default().to_string(),
            }))
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| status.canonical_reason().unwrap_or("error").to_string());
        Err(ApiError { status, message }.into())
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        let resp = self.request(Method::GET, path).query(query).timeout(ANSWER).send().await.with_context(|| format!("GET {path}"))?;
        Ok(Self::check(resp).await?.json().await?)
    }

    pub async fn send<T: DeserializeOwned>(&self, method: Method, path: &str, body: &Value) -> Result<T> {
        let resp = Self::change(self.request(method, path).json(body).timeout(ANSWER)).await.with_context(|| format!("{path}"))?;
        Ok(Self::check(resp).await?.json().await?)
    }

    pub async fn send_unit(&self, method: Method, path: &str, body: Option<&Value>) -> Result<()> {
        let mut r = self.request(method, path).timeout(ANSWER);
        if let Some(b) = body {
            r = r.json(b);
        }
        Self::check(Self::change(r).await.with_context(|| path.to_string())?).await?;
        Ok(())
    }

    pub async fn bytes(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>> {
        let resp = self.request(Method::GET, path).query(query).send().await?;
        Ok(Self::check(resp).await?.bytes().await?.to_vec())
    }

    /// Streams a download to `dest` (originals and videos).
    pub async fn download(&self, path: &str, dest: &std::path::Path) -> Result<()> {
        use futures_util::StreamExt;
        use tokio::io::AsyncWriteExt;
        let resp = Self::check(self.request(Method::GET, path).send().await?).await?;
        // The whole name plus ".part": two files that differ only in their extension don't share one.
        let mut tmp = dest.as_os_str().to_owned();
        tmp.push(".part");
        let tmp = std::path::PathBuf::from(tmp);
        let written: Result<()> = async {
            let mut file = tokio::fs::File::create(&tmp).await?;
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                file.write_all(&chunk?).await?;
            }
            file.flush().await?;
            tokio::fs::rename(&tmp, dest).await?;
            Ok(())
        }
        .await;
        if written.is_err() {
            // Cut off halfway: nothing half stays behind.
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        written
    }
}

/// Finds the API root for what someone typed: adds https:// and /api, follows
/// .well-known/immich (as the official app does) and checks /server/ping.
/// HTTPS didn't work for an address typed without http(s)://; the person may choose
/// to try it unencrypted (SessionManager.kt: HttpFallbackNeeded).
#[derive(Debug)]
pub struct HttpFallbackNeeded {
    pub http_address: String,
    pub reason: String,
}
impl std::fmt::Display for HttpFallbackNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "No secure (HTTPS) connection: {}", self.reason)
    }
}
impl std::error::Error for HttpFallbackNeeded {}

pub async fn discover(input: &str, conn: &Connection) -> Result<String> {
    let raw = input.trim().trim_end_matches('/').to_string();
    if raw.is_empty() {
        bail!(Said::t("Enter your server's address"));
    }
    let explicit = raw.starts_with("http://") || raw.starts_with("https://");
    let s = if explicit { raw.clone() } else { format!("https://{raw}") };
    match discover_at(&s, conn).await {
        Ok(base) => Ok(base),
        Err(e) if !explicit => Err(HttpFallbackNeeded { http_address: format!("http://{raw}"), reason: crate::ui::util::humanize(&e) }.into()),
        Err(e) => Err(e),
    }
}

async fn discover_at(s: &str, conn: &Connection) -> Result<String> {
    let http = conn.http(false)?;
    let origin = s.trim_end_matches("/api").to_string();
    // .well-known/immich may point at the API somewhere else.
    if let Ok(r) = http.get(format!("{origin}/.well-known/immich")).send().await {
        if r.status().is_success() {
            if let Ok(v) = r.json::<Value>().await {
                if let Some(ep) = v.pointer("/api/endpoint").and_then(|e| e.as_str()) {
                    let candidate = if ep.starts_with("http") { ep.to_string() } else { format!("{origin}{ep}") };
                    if ping(&http, &candidate).await {
                        return Ok(candidate.trim_end_matches('/').to_string());
                    }
                }
            }
        }
    }
    for candidate in [format!("{origin}/api"), origin.clone()] {
        if ping(&http, &candidate).await {
            return Ok(candidate);
        }
    }
    // Say why: unreachable, a certificate problem, or not an Immich server.
    match http.get(format!("{origin}/api/server/ping")).send().await {
        Err(e) => Err(Said(root_cause(&e)).into()),
        Ok(r) => Err(Said(crate::i18n::f("There's no Immich server at this address (HTTP {a0})", &[("a0", &r.status().as_u16())])).into()),
    }
}

fn root_cause(e: &reqwest::Error) -> String {
    let why = crate::plain::error(e);
    if why.to_lowercase().contains("certificate") { crate::i18n::t("The server's certificate isn't trusted.").into() } else { why }
}

async fn ping(http: &reqwest::Client, api: &str) -> bool {
    match http.get(format!("{api}/server/ping")).send().await {
        Ok(r) if r.status().is_success() => r.json::<Value>().await.ok().and_then(|v| v.get("res").cloned()).is_some(),
        _ => false,
    }
}

#[cfg(test)]
mod transfer_tests {
    use super::fake::{serve, Answer};

    #[tokio::test]
    async fn a_download_cut_off_halfway_leaves_nothing() {
        let f = serve(|_, _, _| Answer::Cut(vec![7; 5000]));
        let d = std::env::temp_dir().join(format!("immichctrl-dl-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(f.client.download("/assets/a/original", &d.join("a.jpg")).await.is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn duplicates_with_nothing_kept_never_reach_the_server() {
        let f = serve(|_, _, _| Answer::Json(200, "[]".into()));
        f.client.resolve_duplicates(&[("d1".into(), vec![], vec!["a".into(), "b".into()])]).await.unwrap();
        assert!(f.asked.lock().unwrap().is_empty());
        f.client.resolve_duplicates(&[("d1".into(), vec![], vec!["a".into()]), ("d2".into(), vec!["c".into()], vec!["e".into()])]).await.unwrap();
        let asked = f.asked.lock().unwrap().join("|");
        assert!(asked.contains("d2") && !asked.contains("d1"), "{asked}");
    }

    #[tokio::test]
    async fn an_older_server_only_trashes_what_was_not_kept() {
        let f = serve(|_, p, _| if p.ends_with("/duplicates/resolve") { Answer::Json(404, "{}".into()) } else { Answer::Json(200, "{}".into()) });
        let r = f.client.resolve_duplicates(&[("d".into(), vec!["keep".into()], vec!["bin".into()])]).await.unwrap();
        assert!(r.iter().all(|r| r.success));
        let asked = f.asked.lock().unwrap().clone();
        let del = asked.iter().find(|a| a.starts_with("DELETE")).unwrap();
        assert!(del.contains("bin") && !del.contains("keep") && del.contains("\"force\":false"), "{del}");
    }

    #[tokio::test]
    async fn an_older_server_that_refuses_the_trash_is_an_error() {
        let f = serve(|_, p, _| Answer::Json(if p.ends_with("/duplicates/resolve") { 404 } else { 500 }, "{}".into()));
        assert!(f.client.resolve_duplicates(&[("d".into(), vec!["k".into()], vec!["b".into()])]).await.is_err());
        assert_eq!(f.asked.lock().unwrap().len(), 2, "nothing more after the refusal");
    }
}

#[cfg(test)]
mod redirect_tests {
    use super::*;

    async fn send(base: &str, m: Method) -> std::result::Result<(), String> {
        Client::new(base, None).unwrap().send_unit(m, "/old", None).await.map_err(|e| format!("{e:#}"))
    }

    #[tokio::test]
    async fn a_change_that_would_go_on_as_a_get_isnt_done() {
        use reqwest::Method;
        for status in [301, 302, 303] {
            for m in [Method::DELETE, Method::POST, Method::PUT, Method::PATCH] {
                let (base, seen) = sent_on::server(status, "/new", "{}");
                let e = send(&base, m.clone()).await.unwrap_err();
                assert!(e.contains("(127.0.0.1), so it wasn't carried out"), "{status} {m}: {e}");
                // Sent once, and nothing went on.
                let seen = seen.lock().unwrap();
                assert!(seen.len() == 1 && seen[0].ends_with("/old"), "{seen:?}");
            }
        }
        // With 307 and 308 the change itself goes on, and what is only read may always go on.
        for (status, m) in [(307, Method::DELETE), (308, Method::POST), (302, Method::GET)] {
            let (base, seen) = sent_on::server(status, "/new", "{}");
            send(&base, m.clone()).await.unwrap();
            let seen = seen.lock().unwrap();
            assert!(seen.len() == 2 && seen[1] == format!("{m} /new"), "{seen:?}");
        }
        // To another server never, whatever the status.
        for status in [301, 302, 303, 307, 308] {
            let (other, there) = sent_on::server(200, "", "{}");
            let (base, seen) = sent_on::server(status, &format!("{other}/new"), "{}");
            assert!(send(&base, Method::POST).await.is_err());
            assert!(seen.lock().unwrap().len() == 1 && there.lock().unwrap().is_empty());
        }
    }
}
