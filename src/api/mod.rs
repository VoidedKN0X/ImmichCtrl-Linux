// SPDX-License-Identifier: GPL-3.0-only
//! The Immich REST API, as the Android app uses it (data/api/ImmichClient.kt, Endpoints.kt).

pub mod calls;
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
    fn http(&self) -> Result<reqwest::Client> {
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
            .redirect(reqwest::redirect::Policy::custom(|a| {
                // A redirect is only followed on the same server (scheme, host and port): an answer that
                // points elsewhere never takes the sign-in along (keys sent as headers are not removed by
                // the HTTP library the way a password is).
                let same = a.previous().last().is_some_and(|p| p.origin() == a.url().origin());
                if same && a.previous().len() <= 5 { a.follow() } else { a.stop() }
            }))
            .connect_timeout(std::time::Duration::from_secs(15));
        if let Some(pem) = &self.client_cert_pem {
            b = b.identity(reqwest::Identity::from_pem(pem.as_bytes()).context("the client certificate couldn't be read")?);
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
    let ks = p12_keystore::KeyStore::from_pkcs12(bytes, password, p12_keystore::Pkcs12ImportPolicy::Relaxed).context("couldn't open the certificate (wrong password?)")?;
    let (_, chain) = ks.private_key_chain().context("the file has no private key")?;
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
}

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

impl Client {
    pub fn new(base: &str, auth: Option<(AuthType, String)>) -> Result<Self> {
        Self::with_connection(base, auth, &Connection::default())
    }

    pub fn with_connection(base: &str, auth: Option<(AuthType, String)>, conn: &Connection) -> Result<Self> {
        Ok(Self { base: base.trim_end_matches('/').to_string(), auth, http: conn.http()? })
    }

    pub fn with_auth(&self, auth: (AuthType, String)) -> Self {
        Self { base: self.base.clone(), auth: Some(auth), http: self.http.clone() }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    pub fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, self.url(path));
        if let Some((kind, secret)) = &self.auth {
            r = match kind {
                AuthType::ApiKey => r.header("x-api-key", secret),
                AuthType::Bearer => r.bearer_auth(secret),
            };
        }
        r
    }

    async fn check(resp: reqwest::Response) -> Result<reqwest::Response> {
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
        let resp = self.request(Method::GET, path).query(query).send().await.with_context(|| format!("GET {path}"))?;
        Ok(Self::check(resp).await?.json().await?)
    }

    pub async fn send<T: DeserializeOwned>(&self, method: Method, path: &str, body: &Value) -> Result<T> {
        let resp = self.request(method, path).json(body).send().await.with_context(|| format!("{path}"))?;
        Ok(Self::check(resp).await?.json().await?)
    }

    pub async fn send_unit(&self, method: Method, path: &str, body: Option<&Value>) -> Result<()> {
        let mut r = self.request(method, path);
        if let Some(b) = body {
            r = r.json(b);
        }
        Self::check(r.send().await.with_context(|| path.to_string())?).await?;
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
        let tmp = dest.with_extension("part");
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            file.write_all(&chunk?).await?;
        }
        file.flush().await?;
        tokio::fs::rename(&tmp, dest).await?;
        Ok(())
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
        bail!("Enter your server's address");
    }
    let explicit = raw.starts_with("http://") || raw.starts_with("https://");
    let s = if explicit { raw.clone() } else { format!("https://{raw}") };
    match discover_at(&s, conn).await {
        Ok(base) => Ok(base),
        Err(e) if !explicit => Err(HttpFallbackNeeded { http_address: format!("http://{raw}"), reason: format!("{e:#}") }.into()),
        Err(e) => Err(e),
    }
}

async fn discover_at(s: &str, conn: &Connection) -> Result<String> {
    let http = conn.http()?;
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
        Err(e) => bail!("couldn't reach {origin}: {}", root_cause(&e)),
        Ok(r) => bail!("{origin} answered, but not as an Immich server (HTTP {})", r.status().as_u16()),
    }
}

fn root_cause(e: &dyn std::error::Error) -> String {
    let mut cur: &dyn std::error::Error = e;
    while let Some(next) = cur.source() {
        cur = next;
    }
    cur.to_string()
}

async fn ping(http: &reqwest::Client, api: &str) -> bool {
    match http.get(format!("{api}/server/ping")).send().await {
        Ok(r) if r.status().is_success() => r.json::<Value>().await.ok().and_then(|v| v.get("res").cloned()).is_some(),
        _ => false,
    }
}
