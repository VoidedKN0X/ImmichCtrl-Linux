// SPDX-License-Identifier: GPL-3.0-only
//! The parts of Immich's API objects ImmichCtrl uses (Models.kt). Unknown fields are ignored.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerFeatures {
    pub oauth: bool,
    pub oauth_auto_launch: bool,
    pub password_login: bool,
    pub smart_search: bool,
    pub facial_recognition: bool,
    pub map: bool,
    pub trash: bool,
    pub search: bool,
    pub duplicate_detection: bool,
    pub ocr: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerStorage {
    pub disk_size: String,
    pub disk_use: String,
    pub disk_available: String,
    pub disk_usage_percentage: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    pub access_token: String,
    pub user_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub user_email: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserMe {
    pub id: String,
    pub name: String,
    pub email: String,
    pub is_admin: bool,
    pub profile_image_path: String,
    pub quota_size_in_bytes: Option<i64>,
    pub quota_usage_in_bytes: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeBucket {
    pub time_bucket: String,
    pub count: usize,
}

/// One bucket's assets, column by column (Immich 2.x/3.x).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TimeBucketAssets {
    pub id: Vec<String>,
    pub is_image: Vec<bool>,
    pub ratio: Vec<Option<f64>>,
    pub is_favorite: Vec<bool>,
    pub is_trashed: Vec<bool>,
    pub visibility: Vec<Option<String>>,
    pub duration: Vec<Option<serde_json::Value>>,
    pub file_created_at: Vec<String>,
    pub live_photo_video_id: Vec<Option<String>>,
    pub owner_id: Vec<String>,
}

/// An asset as the grid knows it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    pub is_image: bool,
    pub is_favorite: bool,
    pub duration: Option<String>,
    pub created: String,
    /// A file on this phone that isn't on the server (yet).
    #[serde(default)]
    pub local: Option<String>,
}

impl Asset {
    pub fn remote(id: String, is_image: bool) -> Self {
        Self { id, is_image, ..Default::default() }
    }
}

impl TimeBucketAssets {
    pub fn into_assets(self) -> Vec<Asset> {
        let n = self.id.len();
        (0..n)
            .map(|i| Asset {
                id: self.id[i].clone(),
                is_image: self.is_image.get(i).copied().unwrap_or(true),
                is_favorite: self.is_favorite.get(i).copied().unwrap_or(false),
                duration: self.duration.get(i).cloned().flatten().and_then(|d| d.as_str().map(str::to_owned)),
                created: self.file_created_at.get(i).cloned().unwrap_or_default(),
                local: None,
            })
            .collect()
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Exif {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens_model: Option<String>,
    pub f_number: Option<f64>,
    pub focal_length: Option<f64>,
    pub iso: Option<i64>,
    pub exposure_time: Option<String>,
    pub exif_image_width: Option<i64>,
    pub exif_image_height: Option<i64>,
    pub file_size_in_byte: Option<i64>,
    pub date_time_original: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersonRef {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AssetDto {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub original_file_name: String,
    pub original_mime_type: Option<String>,
    pub file_created_at: String,
    pub local_date_time: String,
    pub is_favorite: bool,
    pub is_archived: bool,
    pub is_trashed: bool,
    pub visibility: String,
    pub duration: Option<serde_json::Value>,
    pub live_photo_video_id: Option<String>,
    pub exif_info: Option<Exif>,
    pub people: Option<Vec<PersonRef>>,
    pub owner_id: String,
    pub stack: Option<StackRef>,
    pub owner: Option<User>,
    pub is_edited: bool,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub checksum: String,
    pub file_modified_at: String,
    pub created_at: String,
}

impl AssetDto {
    pub fn to_asset(&self) -> Asset {
        Asset {
            id: self.id.clone(),
            is_image: self.kind == "IMAGE",
            is_favorite: self.is_favorite,
            duration: self.duration.as_ref().and_then(|d| d.as_str().map(str::to_owned)),
            created: self.file_created_at.clone(),
            local: None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Album {
    pub id: String,
    pub album_name: String,
    pub description: String,
    pub album_thumbnail_asset_id: Option<String>,
    pub asset_count: usize,
    pub shared: bool,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub updated_at: String,
    pub created_at: String,
    pub last_modified_asset_timestamp: Option<String>,
    pub owner_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub is_hidden: bool,
    pub is_favorite: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct People {
    pub people: Vec<Person>,
    pub total: usize,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchAssets {
    pub items: Vec<AssetDto>,
    pub total: usize,
    pub next_page: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchResponse {
    pub assets: SearchAssets,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Memory {
    pub id: String,
    /// "on_this_day" for the "N years ago" memories.
    #[serde(default, rename = "type")]
    pub kind: String,
    pub memory_at: String,
    pub assets: Vec<AssetDto>,
    pub data: serde_json::Value,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthAuthorize {
    pub url: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MapMarker {
    pub id: String,
    pub lat: f64,
    pub lon: f64,
    pub city: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BulkCheckResult {
    pub id: String,
    pub action: String,
    pub asset_id: Option<String>,
    pub reason: Option<String>,
    /// The server's copy is in its trash (and will be deleted from there).
    pub is_trashed: bool,
}

impl BulkCheckResult {
    /// The server says it has this very file, and not in its trash: only then is the phone's copy
    /// "backed up". A file it refuses for another reason (a format it doesn't take) is not.
    pub fn safely_on_server(&self) -> bool {
        self.action != "accept" && self.reason.as_deref() == Some("duplicate") && self.asset_id.as_deref().is_some_and(|i| !i.is_empty()) && !self.is_trashed
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BulkCheck {
    pub results: Vec<BulkCheckResult>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StackRef {
    pub id: String,
    pub primary_asset_id: String,
    pub asset_count: usize,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Stack {
    pub id: String,
    pub primary_asset_id: String,
    pub assets: Vec<AssetDto>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Face {
    pub id: String,
    pub bounding_box_x1: i64,
    pub bounding_box_y1: i64,
    pub bounding_box_x2: i64,
    pub bounding_box_y2: i64,
    pub image_width: i64,
    pub image_height: i64,
    pub person: Option<Person>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OcrBox {
    pub id: String,
    pub text: String,
    pub y1: f64,
    pub x1: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Edit {
    pub action: String,
    pub parameters: serde_json::Value,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Edits {
    pub asset_id: String,
    pub edits: Vec<Edit>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct User {
    pub id: String,
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlbumUser {
    pub user: User,
    pub role: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlbumFull {
    pub id: String,
    pub album_name: String,
    pub description: String,
    pub asset_count: usize,
    pub album_users: Vec<AlbumUser>,
    pub owner: Option<User>,
    pub owner_id: String,
    pub shared: bool,
    pub is_activity_enabled: bool,
    pub order: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SharedLink {
    pub id: String,
    pub key: String,
    pub slug: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub description: Option<String>,
    pub expires_at: Option<String>,
    pub created_at: String,
    pub allow_download: bool,
    pub allow_upload: bool,
    pub show_metadata: bool,
    pub password: Option<String>,
    pub album: Option<Album>,
    pub assets: Vec<AssetDto>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Activity {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub created_at: String,
    pub comment: Option<String>,
    pub asset_id: Option<String>,
    pub user: User,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DuplicateGroup {
    pub duplicate_id: String,
    pub assets: Vec<AssetDto>,
    pub suggested_keep_asset_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Partner {
    pub id: String,
    pub name: String,
    pub email: String,
    pub in_timeline: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub value: String,
    pub color: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    pub id: String,
    pub current: bool,
    pub device_type: String,
    #[serde(rename = "deviceOS")]
    pub device_os: String,
    pub app_version: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApiKey {
    pub id: String,
    pub name: String,
    pub permissions: Vec<String>,
    pub created_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApiKeyCreated {
    pub secret: String,
    pub api_key: ApiKey,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Notification {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub level: String,
    pub created_at: Option<String>,
    pub read_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Place {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
    pub admin1name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerStats {
    pub photos: i64,
    pub videos: i64,
    pub usage: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VersionCheck {
    pub release_version: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QueueStats {
    pub active: i64,
    pub completed: i64,
    pub failed: i64,
    pub delayed: i64,
    pub waiting: i64,
    pub paused: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Queue {
    pub name: String,
    pub is_paused: bool,
    pub statistics: QueueStats,
}
