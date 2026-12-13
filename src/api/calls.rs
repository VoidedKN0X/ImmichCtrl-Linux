// SPDX-License-Identifier: GPL-3.0-only
//! The calls the app makes (Endpoints.kt).

use anyhow::Result;
use reqwest::Method;
use serde_json::{json, Value};

use super::models::*;
use super::Client;

/// Filters shared by the bucket list and each bucket (TimelineQuery in Endpoints.kt).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineQuery {
    pub album_id: Option<String>,
    pub person_id: Option<String>,
    pub tag_id: Option<String>,
    pub is_favorite: Option<bool>,
    pub is_trashed: Option<bool>,
    pub visibility: Option<String>,
    pub with_partners: Option<bool>,
    pub with_stacked: Option<bool>,
}

impl TimelineQuery {
    fn params(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![];
        let mut put = |k, x: &Option<String>| {
            if let Some(x) = x {
                v.push((k, x.clone()))
            }
        };
        put("albumId", &self.album_id);
        put("personId", &self.person_id);
        put("tagId", &self.tag_id);
        put("visibility", &self.visibility);
        for (k, b) in [("isFavorite", self.is_favorite), ("isTrashed", self.is_trashed), ("withPartners", self.with_partners), ("withStacked", self.with_stacked)] {
            if let Some(b) = b {
                v.push((k, b.to_string()));
            }
        }
        v
    }
}

impl Client {
    pub async fn features(&self) -> Result<ServerFeatures> {
        self.get("/server/features", &[]).await
    }
    pub async fn version(&self) -> Result<ServerVersion> {
        self.get("/server/version", &[]).await
    }
    pub async fn storage(&self) -> Result<ServerStorage> {
        self.get("/server/storage", &[]).await
    }
    pub async fn login(&self, email: &str, password: &str) -> Result<LoginResponse> {
        self.send(Method::POST, "/auth/login", &json!({"email": email, "password": password})).await
    }
    pub async fn logout(&self) -> Result<()> {
        self.send_unit(Method::POST, "/auth/logout", None).await
    }
    pub async fn oauth_authorize(&self, redirect: &str, state: &str, challenge: &str) -> Result<OAuthAuthorize> {
        self.send(Method::POST, "/oauth/authorize", &json!({"redirectUri": redirect, "state": state, "codeChallenge": challenge})).await
    }
    pub async fn oauth_callback(&self, url: &str, state: &str, verifier: &str) -> Result<LoginResponse> {
        self.send(Method::POST, "/oauth/callback", &json!({"url": url, "state": state, "codeVerifier": verifier})).await
    }
    pub async fn me(&self) -> Result<UserMe> {
        self.get("/users/me", &[]).await
    }
    pub async fn buckets(&self, q: &TimelineQuery) -> Result<Vec<TimeBucket>> {
        self.get("/timeline/buckets", &q.params()).await
    }
    pub async fn bucket(&self, q: &TimelineQuery, bucket: &str) -> Result<Vec<Asset>> {
        let mut p = q.params();
        p.push(("timeBucket", bucket.to_string()));
        Ok(self.get::<TimeBucketAssets>("/timeline/bucket", &p).await?.into_assets())
    }
    pub async fn asset(&self, id: &str) -> Result<AssetDto> {
        self.get(&format!("/assets/{id}"), &[]).await
    }
    pub async fn update_assets(&self, ids: &[String], fields: Value) -> Result<()> {
        let mut body = fields;
        body["ids"] = json!(ids);
        self.send_unit(Method::PUT, "/assets", Some(&body)).await
    }
    pub async fn delete_assets(&self, ids: &[String], force: bool) -> Result<()> {
        self.send_unit(Method::DELETE, "/assets", Some(&json!({"ids": ids, "force": force}))).await
    }
    pub async fn restore_assets(&self, ids: &[String]) -> Result<()> {
        self.send_unit(Method::POST, "/trash/restore/assets", Some(&json!({"ids": ids}))).await
    }
    pub async fn empty_trash(&self) -> Result<()> {
        self.send_unit(Method::POST, "/trash/empty", None).await
    }
    pub async fn restore_trash(&self) -> Result<()> {
        self.send_unit(Method::POST, "/trash/restore", None).await
    }
    pub async fn albums(&self, shared: Option<bool>) -> Result<Vec<Album>> {
        let q: Vec<(&str, String)> = shared.map(|s| vec![("shared", s.to_string())]).unwrap_or_default();
        self.get("/albums", &q).await
    }
    pub async fn create_album(&self, name: &str, asset_ids: &[String]) -> Result<Album> {
        self.send(Method::POST, "/albums", &json!({"albumName": name, "assetIds": asset_ids})).await
    }
    pub async fn add_to_album(&self, album: &str, ids: &[String]) -> Result<()> {
        self.send_unit(Method::PUT, &format!("/albums/{album}/assets"), Some(&json!({"ids": ids}))).await
    }
    pub async fn remove_from_album(&self, album: &str, ids: &[String]) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/albums/{album}/assets"), Some(&json!({"ids": ids}))).await
    }
    pub async fn delete_album(&self, album: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/albums/{album}"), None).await
    }
    pub async fn people(&self) -> Result<People> {
        self.get("/people", &[("withHidden", "false".into()), ("size", "500".into())]).await
    }
    pub async fn rename_person(&self, id: &str, name: &str) -> Result<()> {
        self.send_unit(Method::PUT, &format!("/people/{id}"), Some(&json!({"name": name}))).await
    }
    pub async fn smart_search(&self, query: &str, page: u32) -> Result<SearchAssets> {
        Ok(self.send::<SearchResponse>(Method::POST, "/search/smart", &json!({"query": query, "page": page, "size": 100})).await?.assets)
    }
    pub async fn metadata_search(&self, body: Value) -> Result<SearchAssets> {
        Ok(self.send::<SearchResponse>(Method::POST, "/search/metadata", &body).await?.assets)
    }
    pub async fn memories(&self, for_iso: &str) -> Result<Vec<Memory>> {
        self.get("/memories", &[("for", for_iso.to_string())]).await
    }
    pub async fn map_markers(&self) -> Result<Vec<MapMarker>> {
        self.get("/map/markers", &[("withPartners", "false".into()), ("withSharedAlbums", "true".into())]).await
    }
    pub async fn bulk_upload_check(&self, items: &[(String, String)]) -> Result<BulkCheck> {
        let assets: Vec<Value> = items.iter().map(|(id, sum)| json!({"id": id, "checksum": sum})).collect();
        self.send(Method::POST, "/assets/bulk-upload-check", &json!({"assets": assets})).await
    }
    pub async fn lock_session(&self) -> Result<()> {
        self.send_unit(Method::POST, "/auth/session/lock", None).await
    }
    pub async fn unlock_session(&self, pin: &str) -> Result<()> {
        self.send_unit(Method::POST, "/auth/session/unlock", Some(&json!({"pinCode": pin}))).await
    }
}
