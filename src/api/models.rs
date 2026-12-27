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
    /// It makes smaller videos while they are asked for.
    pub realtime_transcoding: bool,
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
    /// The group whose faces are recognised together. From Immich 3.2 on.
    pub cluster_group_id: String,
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
    /// [stack id, number of photos] of photos on top of a stack.
    pub stack: Vec<Option<(String, serde_json::Value)>>,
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
    /// Whose photo it is (a partner's, or in an album someone shared); empty when not known.
    #[serde(default)]
    pub owner: String,
    /// "timeline", "archive", "locked", "hidden"; empty when not known.
    #[serde(default)]
    pub visibility: String,
    /// How many photos are under this one (it is on top of a stack).
    #[serde(default)]
    pub stacked: u32,
}

/// A video's length in seconds: "0:01:23.456" (Immich 2) or milliseconds (Immich 3).
pub fn duration_secs(v: &serde_json::Value) -> Option<f64> {
    let secs = match v {
        serde_json::Value::Number(n) => n.as_f64()? / 1000.0,
        serde_json::Value::String(s) => {
            let s = s.trim();
            if let Ok(ms) = s.parse::<f64>() {
                ms / 1000.0
            } else {
                let p: Vec<f64> = s.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
                let [h, m, sec] = p[..] else { return None };
                h * 3600.0 + m * 60.0 + sec
            }
        }
        _ => return None,
    };
    (secs > 0.0).then_some(secs)
}

/// The length as the app keeps it ("0:01:23.456").
fn duration_text(v: &serde_json::Value) -> Option<String> {
    let s = duration_secs(v)?;
    let whole = s as u64;
    Some(format!("{}:{:02}:{:06.3}", whole / 3600, whole / 60 % 60, s - (whole / 60 * 60) as f64))
}

impl Asset {
    pub fn remote(id: String, is_image: bool) -> Self {
        Self { id, is_image, ..Default::default() }
    }

    /// On the server (not only on this phone).
    pub fn is_remote(&self) -> bool {
        self.local.is_none()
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
                duration: self.duration.get(i).cloned().flatten().and_then(|d| duration_text(&d)),
                created: self.file_created_at.get(i).cloned().unwrap_or_default(),
                local: None,
                owner: self.owner_id.get(i).cloned().unwrap_or_default(),
                visibility: self.visibility.get(i).cloned().flatten().unwrap_or_default(),
                stacked: self.stack.get(i).cloned().flatten().and_then(|(_, n)| n.as_u64().or_else(|| n.as_str()?.parse().ok())).unwrap_or(0) as u32,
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
    pub orientation: Option<String>,
    pub file_size_in_byte: Option<i64>,
    pub date_time_original: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub description: Option<String>,
    pub rating: Option<f64>,
    pub time_zone: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersonRef {
    pub id: String,
    pub name: String,
    pub is_hidden: bool,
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
    pub tags: Option<Vec<Tag>>,
    pub duplicate_id: Option<String>,
}

impl AssetDto {
    pub fn to_asset(&self) -> Asset {
        Asset {
            id: self.id.clone(),
            is_image: self.kind == "IMAGE",
            is_favorite: self.is_favorite,
            duration: self.duration.as_ref().and_then(duration_text),
            created: self.file_created_at.clone(),
            local: None,
            owner: self.owner_id.clone(),
            visibility: if self.visibility.is_empty() && self.is_archived { "archive".into() } else { self.visibility.clone() },
            stacked: self.stack.as_ref().map_or(0, |s| s.asset_count as u32),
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
    pub owner_id: Option<String>,
    pub owner: Option<User>,
    pub album_users: Vec<AlbumUser>,
    /// From Immich 4 on, the same for everybody in the album; None on an older server.
    pub is_pinned: Option<bool>,
}

/// Whose album: Immich 3 only lists the owner among the people of the album.
fn album_owner(id: &Option<String>, owner: &Option<User>, users: &[AlbumUser]) -> String {
    id.clone().filter(|i| !i.is_empty()).or_else(|| owner.as_ref().map(|o| o.id.clone())).or_else(|| users.iter().find(|u| u.role == "owner").map(|u| u.user.id.clone())).unwrap_or_default()
}

impl Album {
    pub fn owner_user(&self) -> String {
        album_owner(&self.owner_id, &self.owner, &self.album_users)
    }
    /// `me` may put photos in it and take them out: its owner and its editors.
    pub fn can_edit(&self, me: &str) -> bool {
        self.owner_user() == me || self.album_users.iter().any(|u| u.user.id == me && u.role == "editor")
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub is_hidden: bool,
    pub is_favorite: bool,
    /// yyyy-MM-dd.
    pub birth_date: Option<String>,
    pub updated_at: Option<String>,
    /// Who gave you this person, and who has them from you. From Immich 3.3 on.
    pub shared_by: Vec<PersonUser>,
    pub shared_with: Vec<PersonUser>,
}

/// Someone who can see a person: `role` is read, write or admin.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersonUser {
    pub id: String,
    pub name: String,
    pub email: String,
    pub role: String,
}

/// An invitation to a group whose faces are recognised together; `user_id` is who is asked.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GroupRequest {
    pub id: String,
    pub cluster_group_id: String,
    pub user_id: String,
}

/// One item's result in a request about many: the server says per item whether it did it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BulkIdResult {
    pub id: String,
    pub success: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerConfig {
    /// Days until the trash is emptied by itself.
    pub trash_days: i64,
    /// The address to use in shared links, when the admin set one.
    pub external_domain: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self { trash_days: 30, external_domain: String::new() }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct People {
    pub people: Vec<Person>,
    pub total: usize,
    pub has_next_page: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchAssets {
    pub items: Vec<AssetDto>,
    pub next_page: Option<String>,
    /// From Immich 3.2 on.
    pub next_cursor: Option<String>,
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
    /// Kept: the server doesn't delete it after a while.
    pub is_saved: bool,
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
#[serde(rename_all = "camelCase")]
pub struct Edits {
    /// (An answer without them isn't "no edits".)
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
    pub owner_id: Option<String>,
    pub shared: bool,
    pub is_activity_enabled: bool,
    pub order: Option<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    /// See [Album].
    pub is_pinned: Option<bool>,
    /// Who added how many photos.
    pub contributor_counts: Option<Vec<Contributor>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Contributor {
    pub user_id: String,
    pub asset_count: usize,
}

impl AlbumFull {
    pub fn owner_user(&self) -> String {
        album_owner(&self.owner_id, &self.owner, &self.album_users)
    }
    pub fn can_edit(&self, me: &str) -> bool {
        self.owner_user() == me || self.album_users.iter().any(|u| u.user.id == me && u.role == "editor")
    }
    /// The people it is shared with (not its owner).
    pub fn members(&self) -> Vec<AlbumUser> {
        let owner = self.owner_user();
        self.album_users.iter().filter(|u| u.role != "owner" && u.user.id != owner).cloned().collect()
    }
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

/// A tag, and which of the photos asked about have it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TagOn {
    pub tag_id: String,
    pub asset_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Passkey {
    pub id: String,
    pub name: Option<String>,
    pub created_at: String,
    pub used_at: Option<String>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lengths_of_videos() {
        assert_eq!(duration_text(&json!("0:01:23.456")).as_deref(), Some("0:01:23.456"));
        assert_eq!(duration_text(&json!(83456)).as_deref(), Some("0:01:23.456"));
        assert_eq!(duration_text(&json!("3683456")).as_deref(), Some("1:01:23.456"));
        assert_eq!(duration_text(&json!("0:00:00.00000")), None);
        assert_eq!(duration_text(&json!("nonsense")), None);
        assert_eq!(duration_text(&json!(null)), None);
    }

    #[test]
    fn a_month_that_says_less_than_usual() {
        // Columns that are missing or shorter leave their field at the careful value.
        let b: TimeBucketAssets = serde_json::from_value(json!({"id": ["a", "b"], "isImage": [true], "ownerId": ["me"], "visibility": ["archive"], "stack": [["s1", "3"], null]})).unwrap();
        let v = b.into_assets();
        assert_eq!((v[0].owner.as_str(), v[0].visibility.as_str(), v[0].stacked), ("me", "archive", 3));
        assert_eq!((v[1].owner.as_str(), v[1].visibility.as_str(), v[1].stacked, v[1].is_image), ("", "", 0, true));
    }

    #[test]
    fn who_owns_an_album() {
        let old: Album = serde_json::from_value(json!({"id": "a", "ownerId": "me", "albumUsers": [{"user": {"id": "bob"}, "role": "editor"}]})).unwrap();
        assert!(old.can_edit("me") && old.can_edit("bob") && !old.can_edit("eve"));
        let new: AlbumFull = serde_json::from_value(json!({"id": "a", "albumUsers": [{"user": {"id": "me"}, "role": "owner"}, {"user": {"id": "bob"}, "role": "viewer"}]})).unwrap();
        assert_eq!(new.owner_user(), "me");
        assert!(new.can_edit("me") && !new.can_edit("bob"));
        assert_eq!(new.members().iter().map(|m| m.user.id.clone()).collect::<Vec<_>>(), ["bob"]);
    }

    #[test]
    fn an_answer_without_success_is_not_a_success() {
        let v: Vec<BulkIdResult> = serde_json::from_value(json!([{"id": "a", "success": true}, {"id": "b", "success": false, "error": "duplicate"}, {"id": "c"}])).unwrap();
        assert_eq!(v.iter().filter(|r| r.success).count(), 1);
    }
}
