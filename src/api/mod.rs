// SPDX-License-Identifier: GPL-3.0-only
//! The Immich REST API, as the Android app uses it (data/api/ImmichClient.kt, Endpoints.kt).

pub mod sent_on;
pub mod calls;
#[cfg(test)]
pub mod fake;
pub mod models;
pub mod passkey;
pub mod search;
pub mod settings;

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
            // (No Referer: after a redirect it would give the full address here to the other server.)
            .referer(false)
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
    /// The message is Immich's own, not a page of something in between.
    pub told: bool,
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.status.as_u16())
    }
}
impl std::error::Error for ApiError {}

/// What the server says is wrong. Immich 4 lists the fields of a request it refuses apart, in "errors".
fn message(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let list = |a: &Value, f: fn(&Value) -> Option<&str>| a.as_array().map(|a| a.iter().filter_map(f).collect::<Vec<_>>().join("; ")).unwrap_or_default();
    let said = v["message"].as_str().map(str::to_string).unwrap_or_else(|| list(&v["message"], Value::as_str));
    let errors = list(&v["errors"], |e| e["message"].as_str());
    let all: Vec<String> = [said, errors].into_iter().filter(|s| !s.trim().is_empty()).collect();
    (!all.is_empty()).then(|| all.join(": "))
}

pub(crate) fn not_understood() -> anyhow::Error {
    Said::t("The server's answer wasn't understood. Check the server's address.").into()
}

/// What the server says its answer is.
fn kind(resp: &reqwest::Response) -> String {
    resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase()
}

/// An answer as the app knows it. A text that says "nothing" as null (Immich 4: names, descriptions) is
/// read like one that isn't there; it doesn't cost the whole list.
pub(crate) fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    fn without_nulls(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.retain(|_, v| !v.is_null());
                m.values_mut().for_each(without_nulls);
            }
            Value::Array(a) => a.iter_mut().for_each(without_nulls),
            _ => {}
        }
    }
    if let Ok(v) = serde_json::from_slice(body) {
        return Ok(v);
    }
    let mut v: Value = serde_json::from_slice(body)?;
    without_nulls(&mut v);
    Ok(serde_json::from_value(v)?)
}

// ---------- The server's version ----------

/// The newest Immich this app has been tested with. A newer or unknown one is spoken to like this one.
pub const NEWEST_MAJOR: u32 = 4;

/// How something that exists is changed: up to Immich 3 with a PUT, from 4 on with a PATCH. Only for the
/// calls that use `update`; the app's other PUTs are the same in every version.
pub(crate) fn update_method(major: u32) -> Method {
    if major >= 4 { Method::PATCH } else { Method::PUT }
}

/// Immich itself says that it has no such call ("Cannot PUT /api/assets"): it did nothing then. A photo
/// that isn't there gets another answer, and so does a page from something in between.
fn no_such_call(e: &anyhow::Error, method: &Method) -> bool {
    e.downcast_ref::<ApiError>().is_some_and(|e| match e.status.as_u16() {
        405 => true,
        404 => e.told && e.message.starts_with(&format!("Cannot {method} /")),
        _ => false,
    })
}

/// The change as this version wants it. Immich 4 says an emptied text with null (before, null wasn't
/// always allowed) and takes no empty password. From 3 on "no stars" is null. Before 3 a new end date of
/// a link, or none, counts only with `changeExpiryTime`.
fn wanted(change: &Value, major: u32) -> Value {
    let mut v = change.clone();
    if major >= 4 {
        for k in ["name", "description", "password"] {
            if v[k] == "" {
                v[k] = Value::Null;
            }
        }
    }
    if major >= 3 && v["rating"] == 0 {
        v["rating"] = Value::Null;
    }
    if major < 3 && v.get("expiresAt").is_some() {
        v["changeExpiryTime"] = true.into();
    }
    v
}

/// The versions the servers have told (the first two numbers), by their address.
static VERSIONS: std::sync::Mutex<std::collections::BTreeMap<String, (u32, u32)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// One sign-in at one server, as a number that says nothing about it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Mark(u64);

fn mark(base: &str, secret: &str) -> Mark {
    use std::hash::BuildHasher;
    static KEYS: std::sync::LazyLock<std::hash::RandomState> = std::sync::LazyLock::new(Default::default);
    Mark(KEYS.hash_one((base, secret)))
}

/// What Immich itself says to a sign-in it doesn't take.
const REFUSES: [&str; 2] = ["Invalid user token", "Invalid API key"];

#[derive(Default)]
struct Known {
    /// The server refused them: not sent again by a timer or a page, until [ask_again], a new sign-in or a new start.
    /// (What stands before a server may block an address after a few tries.)
    refused: std::collections::HashSet<Mark>,
    /// The server answered to them.
    taken: std::collections::HashSet<Mark>,
}

static KNOWN: std::sync::LazyLock<std::sync::Mutex<Known>> = std::sync::LazyLock::new(Default::default);
static FIRST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn known() -> std::sync::MutexGuard<'static, Known> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The person wants it tried again: a pull, "Retry", "Back up now".
pub fn ask_again() {
    known().refused.clear();
    REFUSALS.send_replace(());
}

/// Moves when a sign-in was refused or is tried again: see [Client::is_refused].
pub static REFUSALS: std::sync::LazyLock<tokio::sync::watch::Sender<()>> = std::sync::LazyLock::new(|| tokio::sync::watch::channel(()).0);

/// How long a question to the server may take (not a photo or an upload: those take as long as they take).
/// Without it a server that takes the question and never answers kept a page waiting for ever.
pub(crate) const ANSWER: std::time::Duration = std::time::Duration::from_secs(120);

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

    /// The server refused this sign-in, and nobody asked for another try since.
    pub fn is_refused(&self) -> bool {
        self.auth.as_ref().is_some_and(|(_, secret)| known().refused.contains(&mark(&self.base, secret)))
    }

    /// Every request goes through here. A sign-in the server refused isn't sent again by itself, and until the server
    /// has answered to it once, one request goes ahead of the others.
    pub(crate) async fn sent(&self, r: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        let Some(m) = self.auth.as_ref().map(|(_, secret)| mark(&self.base, secret)) else { return Ok(r.send().await?) };
        let mut first = None;
        if !known().taken.contains(&m) {
            // (Not longer than this for one that gets no answer.)
            first = tokio::time::timeout(std::time::Duration::from_secs(10), FIRST.lock()).await.ok();
            if known().taken.contains(&m) {
                first = None;
            }
        }
        if known().refused.contains(&m) {
            return Err(ApiError { status: StatusCode::UNAUTHORIZED, message: "refused before".into(), told: false }.into());
        }
        let answer = r.send().await;
        let mut refused = None;
        let answer = match answer {
            Ok(resp) if resp.status() == StatusCode::UNAUTHORIZED => {
                let e = Self::check(resp).await.err();
                refused = e.as_ref().and_then(|e| e.downcast_ref::<ApiError>()).map(|e| e.told && REFUSES.contains(&e.message.as_str()));
                Err(e.unwrap_or_else(not_understood))
            }
            r => r.map_err(Into::into),
        };
        // (The locked folder without its PIN is a 401 as well, and so is a proxy's or a VPN's page in between: those
        // aren't the sign-in, and it goes on trying. Without an answer the others don't wait for each other.)
        let mut k = known();
        drop(first);
        if refused == Some(true) {
            k.refused.insert(m);
            k.taken.remove(&m);
            drop(k);
            REFUSALS.send_replace(());
        } else {
            k.taken.insert(m);
        }
        answer
    }

    /// Sends a change. One that would have gone on as a GET says so.
    pub async fn change(&self, r: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        self.sent(r).await.map_err(|e| match e.downcast_ref::<reqwest::Error>().and_then(|e| sent_on::message(e)) {
            Some(said) => Said(said).into(),
            None => e,
        })
    }

    pub(crate) async fn check(resp: reqwest::Response) -> Result<reqwest::Response> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let body = resp.text().await.unwrap_or_default();
        let said = message(&body);
        let told = said.is_some();
        let message = said.unwrap_or_else(|| status.canonical_reason().unwrap_or("error").to_string());
        Err(ApiError { status, message, told }.into())
    }

    /// A change was made: Immich says so with JSON or with an empty answer (2.0, 2.7, 3.4 and 4.0 alike).
    /// Anything else is a page of something in between (a proxy's sign-in, say), whatever its number.
    pub(crate) async fn done(resp: reqwest::Response) -> Result<()> {
        let resp = Self::check(resp).await?;
        if kind(&resp).starts_with("application/json") {
            return Ok(());
        }
        let body = resp.bytes().await?;
        if body.trim_ascii().is_empty() || serde_json::from_slice::<serde::de::IgnoredAny>(&body).is_ok() {
            return Ok(());
        }
        Err(not_understood())
    }

    /// For a photo or a video: a web page isn't one.
    pub(crate) async fn check_file(resp: reqwest::Response) -> Result<reqwest::Response> {
        let resp = Self::check(resp).await?;
        if kind(&resp).starts_with("text/html") { Err(not_understood()) } else { Ok(resp) }
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        let resp = self.sent(self.request(Method::GET, path).query(query).timeout(ANSWER)).await.with_context(|| format!("GET {path}"))?;
        read(&Self::check(resp).await?.bytes().await?)
    }

    pub async fn send<T: DeserializeOwned>(&self, method: Method, path: &str, body: &Value) -> Result<T> {
        let resp = self.change(self.request(method, path).json(body).timeout(ANSWER)).await.with_context(|| format!("{path}"))?;
        read(&Self::check(resp).await?.bytes().await?)
    }

    pub async fn send_unit(&self, method: Method, path: &str, body: Option<&Value>) -> Result<()> {
        let mut r = self.request(method, path).timeout(ANSWER);
        if let Some(b) = body {
            r = r.json(b);
        }
        Self::done(self.change(r).await.with_context(|| path.to_string())?).await
    }

    /// The server's version (its first number); the newest one while it hasn't told.
    fn major(&self) -> u32 {
        self.told().map_or(NEWEST_MAJOR, |v| v.0)
    }

    fn told(&self) -> Option<(u32, u32)> {
        VERSIONS.lock().unwrap_or_else(|e| e.into_inner()).get(&self.base).copied()
    }

    /// For what came with a certain version. False while the server hasn't told its version.
    pub fn at_least(&self, major: u32, minor: u32) -> bool {
        self.told().is_some_and(|v| v >= (major, minor))
    }

    /// The same, asked for first when the server hasn't told it yet.
    pub async fn ask_major(&self) -> u32 {
        if self.told().is_none() {
            let _ = self.version().await;
        }
        self.major()
    }

    fn learn(&self, major: u32, minor: u32) {
        if major > 0 {
            VERSIONS.lock().unwrap_or_else(|e| e.into_inner()).insert(self.base.clone(), (major, minor));
        }
    }

    /// Changes something that exists, the way this server's version wants it. When the server says it has no
    /// such call, it may have been updated since: its version is asked again, and the change goes out once
    /// more only if that version wants it the other way (or the server doesn't tell).
    pub async fn update(&self, path: &str, body: &Value) -> Result<()> {
        let major = self.ask_major().await;
        let first = update_method(major);
        let r = self.send_unit(first.clone(), path, Some(&wanted(body, major))).await;
        if !r.as_ref().is_err_and(|e| no_such_call(e, &first)) {
            return r;
        }
        // (It doesn't say its version now: its answer told that it isn't one with the first way.)
        let major = match self.version().await {
            Ok(_) => self.major(),
            Err(_) if first == update_method(NEWEST_MAJOR) => 3,
            Err(_) => NEWEST_MAJOR,
        };
        let second = update_method(major);
        if second == first {
            return r;
        }
        self.send_unit(second, path, Some(&wanted(body, major))).await
    }

    /// A change whose call is the same in every version.
    pub async fn patch(&self, path: &str, body: &Value) -> Result<()> {
        self.send_unit(Method::PATCH, path, Some(&wanted(body, self.ask_major().await))).await
    }

    pub async fn bytes(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>> {
        let resp = self.sent(self.request(Method::GET, path).query(query)).await?;
        Ok(Self::check_file(resp).await?.bytes().await?.to_vec())
    }

    /// Streams a download to `dest` (originals and videos).
    pub async fn download(&self, path: &str, dest: &std::path::Path) -> Result<()> {
        use futures_util::StreamExt;
        use tokio::io::AsyncWriteExt;
        let resp = Self::check_file(self.sent(self.request(Method::GET, path)).await?).await?;
        let tmp = crate::data::kept::unfinished(dest);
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
#[path = "versions-test.rs"]
mod versions_test;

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
    async fn two_downloads_of_the_same_file_leave_it_whole() {
        let body = "0123456789".repeat(400_000);
        let b2 = body.clone();
        let f = serve(move |_, _, _| Answer::Of("video/mp4", 200, b2.clone()));
        let d = std::env::temp_dir().join(format!("immichctrl-dl2-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let to = d.join("a.mp4");
        let (a, b) = tokio::join!(f.client.download("/assets/a/video/playback", &to), f.client.download("/assets/a/video/playback", &to));
        assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
        assert!(std::fs::read_to_string(&to).unwrap() == body && std::fs::read_dir(&d).unwrap().count() == 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// How Immich answers a change, and what something in between may put in its place.
    #[tokio::test]
    async fn a_change_counts_only_with_an_answer_of_the_server() {
        let page = "<!doctype html><title>Sign in</title>";
        for (kind, code, body, good) in [
            ("", 204, "", true),
            ("", 200, "", true),
            ("application/json; charset=utf-8", 200, r#"{"count":2}"#, true),
            ("application/json", 201, "null", true),
            ("text/plain", 200, "[]", true),
            ("text/html", 200, page, false),
            ("", 200, page, false),
            ("text/plain", 200, "welcome", false),
        ] {
            let f = serve(move |_, _, _| Answer::Of(kind, code, body.into()));
            let ids = ["a".to_string()];
            let r = [f.client.delete_assets(&ids, false).await, f.client.restore_trash().await, f.client.set_profile_image(vec![1], "a.png").await];
            assert!(r.iter().all(|r| r.is_ok() == good), "{kind} {code} {body}: {r:?}");
        }
        // Such a page isn't a photo either.
        let f = serve(move |_, _, _| Answer::Of("text/html", 200, page.into()));
        let d = std::env::temp_dir().join(format!("immichctrl-page-{}", std::process::id()));
        assert!(f.client.bytes("/assets/a/thumbnail", &[]).await.is_err());
        assert!(f.client.download("/assets/a/original", &d).await.is_err() && !d.exists());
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

#[cfg(test)]
mod refused_tests {
    use super::fake::{serve, Answer};
    use super::*;

    /// [ask_again] is for every sign-in: one of these at a time.
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn a_refused_sign_in_is_sent_once() {
        let _turn = TURN.lock().await;
        let f = serve(|_, p, _| match p {
            p if p.starts_with("/api/locked") => Answer::Json(401, r#"{"message":"Elevated permission is required","statusCode":401}"#.into()),
            _ => Answer::Json(401, r#"{"message":"Invalid user token","statusCode":401}"#.into()),
        });
        let c = f.client.with_auth((AuthType::Bearer, "t1".into()));
        let count = || f.asked.lock().unwrap().len();
        // The locked folder's own no doesn't end the sign-in.
        for _ in 0..2 {
            assert!(c.get::<Value>("/locked", &[]).await.is_err());
        }
        assert_eq!(count(), 2);
        for _ in 0..3 {
            let e = c.get::<Value>("/users/me", &[]).await.unwrap_err();
            assert_eq!(e.downcast_ref::<ApiError>().map(|e| e.status.as_u16()), Some(401));
        }
        assert!(c.send_unit(Method::DELETE, "/assets", None).await.is_err() && c.bytes("/assets/1/thumbnail", &[]).await.is_err());
        assert_eq!(count(), 3);
        assert!(c.is_refused());
        // Another sign-in is asked, and the same one again when the person wants it.
        assert!(c.with_auth((AuthType::Bearer, "t2".into())).get::<Value>("/users/me", &[]).await.is_err());
        assert_eq!(count(), 4);
        ask_again();
        assert!(c.get::<Value>("/users/me", &[]).await.is_err() && c.get::<Value>("/users/me", &[]).await.is_err());
        assert_eq!(count(), 5);
        // Asked by many at once: one goes ahead.
        ask_again();
        let many = (0..8).map(|_| c.get::<Value>("/users/me", &[]));
        assert!(futures_util::future::join_all(many).await.iter().all(|r| r.is_err()));
        assert_eq!(count(), 6);
    }
    /// The same key typed again after a refusal, and the server takes it by now.
    #[tokio::test]
    async fn a_refused_key_can_be_typed_again() {
        let _turn = TURN.lock().await;
        let n = std::sync::atomic::AtomicUsize::new(0);
        let f = serve(move |_, _, _| match n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => Answer::Json(401, r#"{"message":"Invalid API key","statusCode":401}"#.into()),
            _ => Answer::Json(200, r#"{"id":"1"}"#.into()),
        });
        let c = f.client.with_auth((AuthType::ApiKey, "typed twice".into()));
        assert!(c.get::<Value>("/users/me", &[]).await.is_err() && c.get::<Value>("/users/me", &[]).await.is_err());
        assert!(c.is_refused() && f.asked.lock().unwrap().len() == 1);
        ask_again();
        assert!(f.client.with_auth((AuthType::ApiKey, "typed twice".into())).get::<Value>("/users/me", &[]).await.is_ok());
        assert!(!c.is_refused() && f.asked.lock().unwrap().len() == 2);
    }
    /// Reached through a VPN or a proxy: what stands in between has its own refusals, and they go away by themselves.
    #[tokio::test]
    async fn a_page_in_between_is_no_refusal() {
        for (status, said) in [
            (401, "<html><title>Sign in</title></html>"),
            (403, "<html><title>Sign in</title></html>"),
            (401, r#"{"message":"Unauthorized"}"#),
            (401, r#"{"message":"Authentication required"}"#),
            (401, ""),
            (200, "<html><title>Sign in</title></html>"),
            (502, "Bad Gateway"),
        ] {
            let n = std::sync::atomic::AtomicUsize::new(0);
            let f = serve(move |_, _, _| match n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0..=2 => Answer::Json(status, said.into()),
                _ => Answer::Json(200, r#"{"id":"1"}"#.into()),
            });
            let c = f.client.with_auth((AuthType::Bearer, format!("between {status} {said}")));
            for _ in 0..3 {
                assert!(c.get::<Value>("/users/me", &[]).await.is_err(), "{status} {said}");
                assert!(!c.is_refused(), "{status} {said}");
            }
            // The server again: it answers without anybody asking for another try.
            assert!(c.get::<Value>("/users/me", &[]).await.is_ok(), "{status} {said}");
            assert_eq!(f.asked.lock().unwrap().len(), 4);
        }
    }
}
