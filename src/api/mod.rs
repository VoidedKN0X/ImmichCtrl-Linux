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
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(std::time::Duration::from_secs(15))
            .build()?;
        Ok(Self { base: base.trim_end_matches('/').to_string(), auth, http })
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
pub async fn discover(input: &str) -> Result<String> {
    let mut s = input.trim().trim_end_matches('/').to_string();
    if s.is_empty() {
        bail!("Enter your server's address");
    }
    if !s.starts_with("http://") && !s.starts_with("https://") {
        s = format!("https://{s}");
    }
    let http = reqwest::Client::builder().user_agent(USER_AGENT).connect_timeout(std::time::Duration::from_secs(15)).build()?;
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
    bail!("Couldn't find an Immich server at {origin}")
}

async fn ping(http: &reqwest::Client, api: &str) -> bool {
    match http.get(format!("{api}/server/ping")).send().await {
        Ok(r) if r.status().is_success() => r.json::<Value>().await.ok().and_then(|v| v.get("res").cloned()).is_some(),
        _ => false,
    }
}
