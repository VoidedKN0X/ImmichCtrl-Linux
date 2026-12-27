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
    /// "createdAt" sorts by upload date (Immich 3 and newer); None means date taken.
    pub order_by: Option<String>,
    pub user_id: Option<String>,
    /// "asc" or "desc" (an album's own order).
    pub order: Option<String>,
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
        put("orderBy", &self.order_by);
        put("userId", &self.user_id);
        put("order", &self.order);
        for (k, b) in [("isFavorite", self.is_favorite), ("isTrashed", self.is_trashed), ("withPartners", self.with_partners), ("withStacked", self.with_stacked)] {
            if let Some(b) = b {
                v.push((k, b.to_string()));
            }
        }
        v
    }
}

impl Client {
    pub async fn version(&self) -> Result<ServerVersion> {
        let v: ServerVersion = self.get("/server/version", &[]).await?;
        self.learn(v.major, v.minor);
        Ok(v)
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
        self.update("/assets", &body).await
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
    pub async fn album(&self, id: &str) -> Result<Album> {
        self.get(&format!("/albums/{id}"), &[("withoutAssets", "true".into())]).await
    }
    pub async fn create_album(&self, name: &str, asset_ids: &[String]) -> Result<Album> {
        self.send(Method::POST, "/albums", &json!({"albumName": name, "assetIds": asset_ids})).await
    }
    pub async fn add_to_album(&self, album: &str, ids: &[String]) -> Result<Vec<BulkIdResult>> {
        self.send(Method::PUT, &format!("/albums/{album}/assets"), &json!({"ids": ids})).await
    }
    pub async fn remove_from_album(&self, album: &str, ids: &[String]) -> Result<Vec<BulkIdResult>> {
        self.send(Method::DELETE, &format!("/albums/{album}/assets"), &json!({"ids": ids})).await
    }
    pub async fn delete_album(&self, album: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/albums/{album}"), None).await
    }
    pub async fn people(&self) -> Result<People> {
        self.get("/people", &[("withHidden", "false".into()), ("size", "500".into())]).await
    }
    /// Everyone, page after page.
    pub async fn all_people(&self, hidden: bool) -> Result<Vec<Person>> {
        let mut all: Vec<Person> = vec![];
        for page in 1..=50 {
            let p: People = self.get("/people", &[("withHidden", hidden.to_string()), ("size", "1000".into()), ("page", page.to_string())]).await?;
            let n = p.people.len();
            all.extend(p.people);
            if !p.has_next_page || n == 0 {
                break;
            }
        }
        Ok(all)
    }
    pub async fn rename_person(&self, id: &str, name: &str) -> Result<()> {
        self.update(&format!("/people/{id}"), &json!({"name": name})).await
    }
    /// The memories that were kept, newest first; the server deletes the others after a while.
    pub async fn kept_memories(&self) -> Result<Vec<Memory>> {
        let mut v: Vec<Memory> = self.get("/memories", &[("isSaved", "true".into())]).await?;
        v.retain(|m| !m.assets.is_empty());
        v.sort_by(|a, b| b.memory_at.cmp(&a.memory_at));
        Ok(v)
    }
    pub async fn keep_memory(&self, id: &str, keep: bool) -> Result<()> {
        self.update(&format!("/memories/{id}"), &json!({"isSaved": keep})).await
    }
    /// Where an album's photos were taken. From Immich 3 on.
    pub async fn album_markers(&self, id: &str) -> Result<Vec<MapMarker>> {
        self.get(&format!("/albums/{id}/map-markers"), &[]).await
    }
    /// The memories of a day: from Immich 3.1 on it is asked for as a date (`day`), before as a moment (`now`).
    pub async fn memories(&self, day: &str, now: &str) -> Result<Vec<Memory>> {
        let (first, second) = if self.ask_major().await >= 3 { (day, now) } else { (now, day) };
        match self.get("/memories", &[("for", first.to_string())]).await {
            // Not said in this server's way (3.0, or a version that isn't known yet).
            Err(e) if e.downcast_ref::<super::ApiError>().is_some_and(|a| a.status.as_u16() == 400) => self.get("/memories", &[("for", second.to_string())]).await,
            r => r,
        }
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

impl Client {
    pub async fn ocr(&self, id: &str) -> Result<Vec<OcrBox>> {
        self.get(&format!("/assets/{id}/ocr"), &[]).await
    }
    pub async fn faces(&self, asset: &str) -> Result<Vec<Face>> {
        self.get("/faces", &[("id", asset.to_string())]).await
    }
    pub async fn reassign_face(&self, face: &str, person: &str) -> Result<()> {
        self.send_unit(Method::PUT, &format!("/faces/{face}"), Some(&json!({"id": person}))).await
    }
    pub async fn create_person(&self, name: &str) -> Result<Person> {
        self.send(Method::POST, "/people", &json!({"name": name})).await
    }
    pub async fn update_person(&self, id: &str, fields: Value) -> Result<()> {
        self.update(&format!("/people/{id}"), &fields).await
    }
    /// Folds `ids` into `into`: their faces become that person's.
    pub async fn merge_people(&self, into: &str, ids: &[String]) -> Result<Vec<BulkIdResult>> {
        // From Immich 3.2.1 on; the first one is the person that stays.
        let all: Vec<&str> = std::iter::once(into).chain(ids.iter().map(String::as_str)).collect();
        match self.send(Method::POST, "/people/merge", &json!({"ids": all})).await {
            // Not there yet: nothing was done.
            Err(e) if is_404(&e) => self.send(Method::POST, &format!("/people/{into}/merge"), &json!({"ids": ids})).await,
            r => r,
        }
    }
    /// Hides or shows several people in one request.
    pub async fn set_people_hidden(&self, ids: &[String], hidden: bool) -> Result<Vec<BulkIdResult>> {
        let people: Vec<Value> = ids.iter().map(|id| json!({"id": id, "isHidden": hidden})).collect();
        self.send(Method::PUT, "/people", &json!({"people": people})).await
    }
    pub async fn person(&self, id: &str) -> Result<Person> {
        self.get(&format!("/people/{id}"), &[]).await
    }
    pub async fn person_photos(&self, id: &str) -> Result<i64> {
        Ok(self.get::<Value>(&format!("/people/{id}/statistics"), &[]).await?["assets"].as_i64().unwrap_or(0))
    }
    /// Lets a user see a person (or changes what they may do): `role` is read, write or admin.
    pub async fn share_person(&self, person: &str, user: &str, role: &str) -> Result<()> {
        self.send_unit(Method::PUT, "/people/users", Some(&json!({"personIds": [person], "role": role, "sharedWithIds": [user]}))).await
    }
    /// Takes it back. `by`: who gave it, when that wasn't you (you no longer want to see that person).
    pub async fn unshare_person(&self, person: &str, user: &str, by: Option<&str>) -> Result<()> {
        let mut one = json!({"personId": person, "sharedWithId": user});
        if let Some(b) = by { one["sharedById"] = json!(b); }
        self.send_unit(Method::DELETE, "/people/users", Some(&json!([one]))).await
    }
    pub async fn group_users(&self, group: &str) -> Result<Vec<User>> {
        self.get(&format!("/cluster-groups/{group}/users"), &[]).await
    }
    /// Whom your group has asked, and who hasn't answered yet.
    pub async fn group_asked(&self, group: &str) -> Result<Vec<GroupRequest>> {
        self.get(&format!("/cluster-groups/{group}/requests"), &[]).await
    }
    pub async fn ask_into_group(&self, group: &str, user: &str) -> Result<()> {
        self.send_unit(Method::PUT, &format!("/cluster-groups/{group}/requests"), Some(&json!({"userId": user}))).await
    }
    pub async fn leave_group(&self, group: &str) -> Result<()> {
        self.send_unit(Method::POST, &format!("/cluster-groups/{group}/leave"), None).await
    }
    /// The groups that ask you.
    pub async fn group_requests(&self) -> Result<Vec<GroupRequest>> {
        self.get("/cluster-groups/requests", &[]).await
    }
    pub async fn join_group(&self, request: &str) -> Result<()> {
        self.send_unit(Method::POST, &format!("/cluster-groups/requests/{request}/accept"), None).await
    }
    pub async fn drop_group_request(&self, request: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/cluster-groups/requests/{request}"), None).await
    }
    pub async fn stack(&self, id: &str) -> Result<Stack> {
        self.get(&format!("/stacks/{id}"), &[]).await
    }
    pub async fn create_stack(&self, ids: &[String]) -> Result<Stack> {
        self.send(Method::POST, "/stacks", &json!({"assetIds": ids})).await
    }
    pub async fn set_stack_primary(&self, id: &str, asset: &str) -> Result<()> {
        self.update(&format!("/stacks/{id}"), &json!({"primaryAssetId": asset})).await
    }
    pub async fn remove_from_stack(&self, id: &str, asset: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/stacks/{id}/assets/{asset}"), None).await
    }
    /// Takes a face that isn't one (or isn't theirs) off the photo.
    pub async fn delete_face(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/faces/{id}"), Some(&json!({"force": false}))).await
    }
    /// One photo's own fields (description, rating).
    pub async fn update_asset(&self, id: &str, fields: Value) -> Result<()> {
        self.update(&format!("/assets/{id}"), &fields).await
    }
    /// "refresh-metadata" or "regenerate-thumbnail".
    pub async fn asset_job(&self, id: &str, job: &str) -> Result<()> {
        self.send_unit(Method::POST, "/assets/jobs", Some(&json!({"assetIds": [id], "name": job}))).await
    }
    /// The albums a photo is in.
    pub async fn albums_with(&self, asset: &str) -> Result<Vec<Album>> {
        self.get("/albums", &[("assetId", asset.to_string())]).await
    }
    pub async fn delete_stack(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/stacks/{id}"), None).await
    }
    pub async fn edits(&self, id: &str) -> Result<Edits> {
        self.get(&format!("/assets/{id}/edits"), &[]).await
    }
    pub async fn set_edits(&self, id: &str, edits: &[Edit]) -> Result<()> {
        self.send_unit(Method::PUT, &format!("/assets/{id}/edits"), Some(&json!({"edits": edits}))).await
    }
    pub async fn revert_edits(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/assets/{id}/edits"), None).await
    }
    pub async fn shared_links(&self) -> Result<Vec<SharedLink>> {
        self.get("/shared-links", &[]).await
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn create_shared_link(&self, album: Option<&str>, assets: Option<&[String]>, description: Option<&str>, expires_at: Option<&str>, allow_download: bool, allow_upload: bool, show_metadata: bool, password: Option<&str>) -> Result<SharedLink> {
        let mut body = json!({
            "type": if album.is_some() { "ALBUM" } else { "INDIVIDUAL" },
            "allowDownload": allow_download,
            "allowUpload": allow_upload && album.is_some(),
            "showMetadata": show_metadata,
        });
        if let Some(a) = album { body["albumId"] = json!(a); }
        if let Some(a) = assets { body["assetIds"] = json!(a); }
        if let Some(d) = description.filter(|d| !d.is_empty()) { body["description"] = json!(d); }
        if let Some(e) = expires_at { body["expiresAt"] = json!(e); }
        if let Some(p) = password.filter(|p| !p.is_empty()) { body["password"] = json!(p); }
        self.send(Method::POST, "/shared-links", &body).await
    }
    pub async fn update_shared_link(&self, id: &str, fields: Value) -> Result<()> {
        self.patch(&format!("/shared-links/{id}"), &fields).await
    }
    pub async fn delete_shared_link(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/shared-links/{id}"), None).await
    }
    pub async fn album_full(&self, id: &str) -> Result<AlbumFull> {
        self.get(&format!("/albums/{id}"), &[("withoutAssets", "true".into())]).await
    }
    pub async fn update_album(&self, id: &str, fields: Value) -> Result<()> {
        self.patch(&format!("/albums/{id}"), &fields).await
    }
    pub async fn users(&self) -> Result<Vec<User>> {
        self.get("/users", &[]).await
    }
    pub async fn add_album_users(&self, id: &str, users: &[String], role: &str) -> Result<()> {
        let list: Vec<Value> = users.iter().map(|u| json!({"userId": u, "role": role})).collect();
        self.send_unit(Method::PUT, &format!("/albums/{id}/users"), Some(&json!({"albumUsers": list}))).await
    }
    /// (Leaving an album somebody shared: with your own id. "me" only worked until Immich 3.)
    pub async fn remove_album_user(&self, id: &str, user: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/albums/{id}/user/{user}"), None).await
    }
    pub async fn set_album_role(&self, id: &str, user: &str, role: &str) -> Result<()> {
        self.send_unit(Method::PUT, &format!("/albums/{id}/user/{user}"), Some(&json!({"role": role}))).await
    }
    pub async fn activities(&self, album: &str, asset: Option<&str>) -> Result<Vec<Activity>> {
        let mut q = vec![("albumId", album.to_string())];
        if let Some(a) = asset { q.push(("assetId", a.to_string())); }
        self.get("/activities", &q).await
    }
    pub async fn add_activity(&self, album: &str, asset: Option<&str>, comment: Option<&str>) -> Result<Activity> {
        let mut body = json!({"albumId": album, "type": if comment.is_some() { "comment" } else { "like" }});
        if let Some(a) = asset { body["assetId"] = json!(a); }
        if let Some(c) = comment { body["comment"] = json!(c); }
        self.send(Method::POST, "/activities", &body).await
    }
    pub async fn delete_activity(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/activities/{id}"), None).await
    }
    pub async fn duplicates(&self) -> Result<Vec<DuplicateGroup>> {
        self.get("/duplicates", &[]).await
    }
    /// Per group: its id, the ids to keep and the ids to trash. The answer says per group whether it was done.
    pub async fn resolve_duplicates(&self, groups: &[(String, Vec<String>, Vec<String>)]) -> Result<Vec<BulkIdResult>> {
        // Never a group nothing would be left of.
        let groups: Vec<_> = groups.iter().filter(|g| !g.1.is_empty()).collect();
        if groups.is_empty() {
            return Ok(vec![]);
        }
        let body: Vec<Value> = groups.iter().map(|(id, keep, trash)| json!({"duplicateId": id, "keepAssetIds": keep, "trashAssetIds": trash})).collect();
        match self.send(Method::POST, "/duplicates/resolve", &json!({"groups": body})).await {
            // Immich before 2.6: trash the others, then take the kept ones out of the group.
            Err(e) if is_404(&e) => {
                let trash: Vec<String> = groups.iter().flat_map(|g| g.2.clone()).collect();
                if !trash.is_empty() {
                    self.delete_assets(&trash, false).await?;
                }
                let keep: Vec<String> = groups.iter().flat_map(|g| g.1.clone()).collect();
                self.update_assets(&keep, json!({"duplicateId": null})).await?;
                Ok(groups.iter().map(|g| BulkIdResult { id: g.0.clone(), success: true, error: None }).collect())
            }
            r => r,
        }
    }
    pub async fn dismiss_duplicate(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/duplicates/{id}"), None).await
    }
    pub async fn add_partner(&self, user: &str) -> Result<()> {
        self.send_unit(Method::POST, "/partners", Some(&json!({"sharedWithId": user}))).await
    }
    pub async fn remove_partner(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/partners/{id}"), None).await
    }
    pub async fn delete_tag(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/tags/{id}"), None).await
    }
    pub async fn partners(&self, direction: &str) -> Result<Vec<Partner>> {
        self.get("/partners", &[("direction", direction.to_string())]).await
    }
    pub async fn update_partner(&self, id: &str, in_timeline: bool) -> Result<()> {
        self.send_unit(Method::PUT, &format!("/partners/{id}"), Some(&json!({"inTimeline": in_timeline}))).await
    }
    pub async fn tags(&self) -> Result<Vec<Tag>> {
        self.get("/tags", &[]).await
    }
    pub async fn tag_assets(&self, tags: &[String], ids: &[String]) -> Result<()> {
        self.send_unit(Method::PUT, "/tags/assets", Some(&json!({"tagIds": tags, "assetIds": ids}))).await
    }
    /// Takes one tag off these photos. A photo that didn't have it comes back as "not_found".
    pub async fn untag_assets(&self, tag: &str, ids: &[String]) -> Result<Vec<BulkIdResult>> {
        self.send(Method::DELETE, &format!("/tags/{tag}/assets"), &json!({"ids": ids})).await
    }
    /// On how many of these photos each tag is; None: this server can't say it for several photos (before Immich 4).
    pub async fn tags_on(&self, ids: &[String]) -> Result<Option<std::collections::BTreeMap<String, usize>>> {
        if let [one] = ids {
            return Ok(Some(self.asset(one).await?.tags.unwrap_or_default().into_iter().map(|t| (t.id, 1)).collect()));
        }
        self.ask_major().await;
        if !self.at_least(4, 0) {
            return Ok(None);
        }
        let on: Vec<TagOn> = self.send(Method::POST, "/tags/assets/search", &json!({"assetIds": ids})).await?;
        Ok(Some(on.into_iter().map(|t| (t.tag_id, t.asset_ids.len())).collect()))
    }
    /// From Immich 3.2 on; only the last part of a nested tag's name.
    pub async fn rename_tag(&self, id: &str, name: &str) -> Result<()> {
        self.update(&format!("/tags/{id}"), &json!({"name": name})).await
    }
    pub async fn create_tag(&self, name: &str) -> Result<Tag> {
        self.send(Method::POST, "/tags", &json!({"name": name})).await
    }
    pub async fn folder_paths(&self) -> Result<Vec<String>> {
        self.get("/view/folder/unique-paths", &[]).await
    }
    pub async fn folder_assets(&self, path: &str) -> Result<Vec<AssetDto>> {
        self.get("/view/folder", &[("path", path.to_string())]).await
    }
    pub async fn places(&self, name: &str) -> Result<Vec<Place>> {
        self.get("/search/places", &[("name", name.to_string())]).await
    }
    pub async fn suggestions(&self, kind: &str) -> Result<Vec<String>> {
        self.get("/search/suggestions", &[("type", kind.to_string())]).await
    }
    pub async fn random(&self, count: u32) -> Result<Vec<AssetDto>> {
        self.send(Method::POST, "/search/random", &json!({"size": count})).await
    }
    pub async fn sessions(&self) -> Result<Vec<Session>> {
        self.get("/sessions", &[]).await
    }
    pub async fn delete_session(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/sessions/{id}"), None).await
    }
    pub async fn delete_other_sessions(&self) -> Result<()> {
        self.send_unit(Method::DELETE, "/sessions", None).await
    }
    pub async fn api_keys(&self) -> Result<Vec<ApiKey>> {
        self.get("/api-keys", &[]).await
    }
    pub async fn create_api_key(&self, name: &str, permissions: &[String]) -> Result<ApiKeyCreated> {
        self.send(Method::POST, "/api-keys", &json!({"name": name, "permissions": permissions})).await
    }
    /// Changes the name, the permissions, or both.
    pub async fn update_api_key(&self, id: &str, fields: Value) -> Result<()> {
        self.update(&format!("/api-keys/{id}"), &fields).await
    }
    pub async fn delete_api_key(&self, id: &str) -> Result<()> {
        self.send_unit(Method::DELETE, &format!("/api-keys/{id}"), None).await
    }
    pub async fn notifications(&self) -> Result<Vec<Notification>> {
        self.get("/notifications", &[]).await
    }
    pub async fn mark_notifications_read(&self, ids: &[String]) -> Result<()> {
        self.send_unit(Method::PUT, "/notifications", Some(&json!({"ids": ids, "readAt": now_iso()}))).await
    }
    pub async fn delete_notifications(&self, ids: &[String]) -> Result<()> {
        self.send_unit(Method::DELETE, "/notifications", Some(&json!({"ids": ids}))).await
    }
    pub async fn server_stats(&self) -> Result<ServerStats> {
        self.get("/server/statistics", &[]).await
    }
    pub async fn version_check(&self) -> Result<VersionCheck> {
        self.get("/server/version-check", &[]).await
    }
    pub async fn queues(&self) -> Result<Vec<Queue>> {
        self.get("/queues", &[]).await
    }
    pub async fn queue_command(&self, name: &str, command: &str, force: bool) -> Result<()> {
        self.send_unit(Method::PUT, &format!("/jobs/{name}"), Some(&json!({"command": command, "force": force}))).await
    }
    pub async fn change_password(&self, old: &str, new: &str) -> Result<()> {
        self.send_unit(Method::POST, "/auth/change-password", Some(&json!({"password": old, "newPassword": new}))).await
    }
    pub async fn update_me(&self, name: &str) -> Result<()> {
        self.update("/users/me", &json!({"name": name})).await
    }
    pub async fn set_profile_image(&self, bytes: Vec<u8>, name: &str) -> Result<()> {
        let part = reqwest::multipart::Part::bytes(bytes).file_name(name.to_string());
        let form = reqwest::multipart::Form::new().part("file", part);
        let resp = self.change(self.request(Method::POST, "/users/profile-image").multipart(form)).await?;
        Self::done(resp).await
    }
    pub async fn setup_pin(&self, pin: &str) -> Result<()> {
        self.send_unit(Method::POST, "/auth/pin-code", Some(&json!({"pinCode": pin}))).await
    }
    pub async fn auth_status(&self) -> Result<Value> {
        self.get("/auth/status", &[]).await
    }
}

pub fn is_404(e: &anyhow::Error) -> bool {
    e.downcast_ref::<super::ApiError>().is_some_and(|a| a.status.as_u16() == 404)
}

pub fn now_iso() -> String {
    gtk::glib::DateTime::now_utc().ok().and_then(|d| d.format_iso8601().ok()).map(|s| s.to_string()).unwrap_or_default()
}
