// SPDX-License-Identifier: GPL-3.0-only
//! What the app sends and reads, against the Immich versions it is made for. tests/routes has every call of
//! a version as "METHOD /path/{id}", from open-api/immich-openapi-specs.json in Immich's repository; for a
//! next version its file goes there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::fake::{serve, Answer, Fake};
use super::models::*;
use super::*;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn sources(dir: &Path, all: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let (p, name) = (e.path(), e.file_name().to_string_lossy().to_string());
        if p.is_dir() {
            sources(&p, all);
        } else if name.ends_with(".rs") && !name.ends_with("-test.rs") && name != "fake.rs" {
            let s = std::fs::read_to_string(&p).unwrap();
            all.push((name, s.split("#[cfg(test)]\nmod ").next().unwrap().to_string()));
        }
    }
}

/// The major version of each list in tests/routes, and what is in it.
fn versions() -> BTreeMap<u32, BTreeSet<String>> {
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap().lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
    std::fs::read_dir(root().join("tests/routes")).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().split('.').next().unwrap().parse().unwrap(), read(e.path()))).collect()
}

/// Every call written in the app: (method or UPDATE, path, file).
fn calls() -> BTreeSet<(String, String, String)> {
    let parts: BTreeSet<String> = versions().values().flatten().map(|r| r.split('/').nth(1).unwrap().to_string()).collect();
    let mut all = vec![];
    sources(&root().join("src"), &mut all);
    let mut found = BTreeSet::new();
    for (file, src) in &all {
        for (at, _) in src.match_indices("\"/") {
            let text = src[at + 1..].split('"').next().unwrap();
            let first = text[1..].split('/').next().unwrap();
            if !parts.contains(first) || src[..at].ends_with("{base}") {
                continue;
            }
            // "/people/{id}/merge", whatever the variable is called.
            let path: Vec<&str> = text.split('/').map(|p| if p.starts_with('{') { "{id}" } else { p }).collect();
            let before = src[..at].trim_end().trim_end_matches("&format!(").trim_end();
            let method = if let Some(m) = before.strip_suffix(',').and_then(|b| b.rsplit_once("Method::")).map(|b| b.1).filter(|m| m.chars().all(|c| c.is_ascii_uppercase())) {
                m.to_string()
            } else if before.ends_with(".update(") {
                "UPDATE".into()
            } else if before.ends_with(".patch(") {
                "PATCH".into()
            } else if [".get(", ".said(", ".bytes(", ".download(", " text(client,"].iter().any(|b| before.ends_with(b)) || (before.ends_with(">(") && before.rsplit(".get::").next().is_some_and(|b| b.len() < 60)) {
                "GET".into()
            } else {
                panic!("{file}: how is \"{text}\" asked for?");
            };
            found.insert((method, path.join("/"), file.clone()));
        }
    }
    found
}

/// Asked only of a server from Immich 4 on (each asks `at_least` first, or belongs to a page that did).
const FROM_4: [&str; 13] = ["/assets/{id}/video/stream/main.m3u8", "/assets/{id}/video/stream/{id}", "/assets/{id}/video/stream/{id}/{id}/playlist.m3u8", "/assets/{id}/video/stream/{id}/{id}/{id}", "/uploads", "/uploads/{id}", "/config", "/public/config", "/auth/exchange", "/passkeys", "/passkeys/{id}", "/tags/assets/search", "/auth/passkey"];

/// The same from Immich 3 on (3.2 and 3.3).
fn from_3(path: &str) -> bool {
    path == "/albums/{id}/map-markers" || path == "/people/users" || path.starts_with("/cluster-groups/")
}

#[test]
fn every_call_is_there_in_every_version() {
    let (calls, versions) = (calls(), versions());
    assert!(calls.len() > 90, "only {} calls found", calls.len());
    assert_eq!(versions.keys().copied().collect::<Vec<_>>(), (2..=NEWEST_MAJOR).collect::<Vec<_>>());
    let mut missing = vec![];
    for (major, routes) in &versions {
        for (method, path, file) in calls.iter().filter(|c| *major >= 4 || !FROM_4.contains(&c.1.as_str())).filter(|c| *major >= 3 || !from_3(&c.1)) {
            let method = if method == "UPDATE" { update_method(*major).to_string() } else { method.clone() };
            // (Tried only when the other one isn't there.)
            let instead = path == "/people/merge" && routes.contains("POST /people/{id}/merge") || path == "/people/{id}/merge" && routes.contains("POST /people/merge");
            if !routes.contains(&format!("{method} {path}")) && !instead {
                missing.push(format!("Immich {major}: {method} {path} ({file})"));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}

#[test]
fn only_the_moved_calls_change_their_method() {
    let newest = &versions()[&NEWEST_MAJOR];
    let updates: BTreeSet<String> = calls().into_iter().filter(|c| c.0 == "UPDATE").map(|c| c.1).collect();
    assert_eq!(updates.iter().map(String::as_str).collect::<Vec<_>>(), ["/api-keys/{id}", "/assets", "/assets/{id}", "/memories/{id}", "/people/{id}", "/stacks/{id}", "/tags/{id}", "/users/me"]);
    for u in &updates {
        assert!(!newest.contains(&format!("PUT {u}")) && newest.contains(&format!("PATCH {u}")), "{u}");
    }
    let methods: Vec<Method> = [2, 3, 4, 5, 12].into_iter().map(update_method).collect();
    assert_eq!(methods, [Method::PUT, Method::PUT, Method::PATCH, Method::PATCH, Method::PATCH]);
}

/// A server of this version: it has only its own way to change things.
fn immich(major: u32) -> Fake {
    serve(move |m, p, _| match (m, p) {
        ("GET", "/api/server/version") => Answer::Json(200, json!({"major": major, "minor": 0, "patch": 1, "prerelease": null}).to_string()),
        ("PUT" | "PATCH", "/api/assets/gone") if m == update_method(major).as_str() => Answer::Json(404, r#"{"message":"Asset not found"}"#.into()),
        ("PUT" | "PATCH", _) if m != update_method(major).as_str() => Answer::Json(404, json!({"message": format!("Cannot {m} {p}")}).to_string()),
        _ => Answer::Json(200, "{}".into()),
    })
}

fn asked(f: &Fake) -> Vec<String> {
    std::mem::take(&mut *f.asked.lock().unwrap()).iter().map(|a| a.trim().to_string()).collect()
}

#[tokio::test]
async fn a_change_goes_out_the_way_the_server_wants_it() {
    for major in [2, 3, 4, 5] {
        let f = immich(major);
        f.client.version().await.unwrap();
        asked(&f);
        f.client.update_assets(&["a".into()], json!({"isFavorite": true})).await.unwrap();
        assert_eq!(asked(&f), [format!(r#"{} /api/assets {{"ids":["a"],"isFavorite":true}}"#, update_method(major))]);
    }
}

#[tokio::test]
async fn a_version_that_isnt_known_or_has_changed() {
    // Not asked yet, and it is Immich 3: found out first.
    let f = immich(3);
    f.client.update_asset("a", json!({"description": ""})).await.unwrap();
    assert_eq!(asked(&f), ["GET /api/server/version", r#"PUT /api/assets/a {"description":""}"#]);
    f.client.update_me("Sam").await.unwrap();
    assert_eq!(asked(&f), [r#"PUT /api/users/me {"name":"Sam"}"#]);
    // It doesn't say: spoken to like the newest one.
    let f = serve(|m, _, _| if m == "GET" { Answer::Json(500, "{}".into()) } else { Answer::Json(200, "{}".into()) });
    f.client.update_asset("a", json!({"rating": 0})).await.unwrap();
    assert_eq!(asked(&f), ["GET /api/server/version", r#"PATCH /api/assets/a {"rating":null}"#]);
    // Known as Immich 2, updated to 4 since: "no stars" was 0 there and is refused as that now.
    let f = immich(4);
    f.client.learn(2, 0);
    f.client.update_asset("a", json!({"rating": 0})).await.unwrap();
    assert_eq!(asked(&f), [r#"PUT /api/assets/a {"rating":0}"#, "GET /api/server/version", r#"PATCH /api/assets/a {"rating":null}"#]);
    // Known as Immich 3, updated to 4 since.
    let f = immich(4);
    f.client.learn(3, 0);
    f.client.rename_person("p", "").await.unwrap();
    assert_eq!(asked(&f), [r#"PUT /api/people/p {"name":""}"#, "GET /api/server/version", r#"PATCH /api/people/p {"name":null}"#]);
}

#[tokio::test]
async fn a_server_that_never_tells_its_version() {
    // Its "no such call" says which way it isn't: the other one is tried, once.
    let silent = |major: u32| {
        serve(move |m, p, _| match m {
            "GET" => Answer::Json(500, "{}".into()),
            _ if m != update_method(major).as_str() => Answer::Json(404, json!({"message": format!("Cannot {m} {p}")}).to_string()),
            _ => Answer::Json(200, "{}".into()),
        })
    };
    let f = silent(3);
    f.client.update_asset("a", json!({"description": ""})).await.unwrap();
    assert_eq!(asked(&f), ["GET /api/server/version", r#"PATCH /api/assets/a {"description":null}"#, "GET /api/server/version", r#"PUT /api/assets/a {"description":""}"#]);
    // Known as Immich 3 from before, updated since.
    let f = silent(4);
    f.client.learn(3, 0);
    f.client.update_asset("a", json!({"description": ""})).await.unwrap();
    assert_eq!(asked(&f), [r#"PUT /api/assets/a {"description":""}"#, "GET /api/server/version", r#"PATCH /api/assets/a {"description":null}"#]);
    // Neither way is there: two tries, then the answer.
    let f = serve(|m, p, _| if m == "GET" { Answer::Json(500, "{}".into()) } else { Answer::Json(404, json!({"message": format!("Cannot {m} {p}")}).to_string()) });
    assert!(f.client.update_asset("a", json!({"isFavorite": true})).await.is_err());
    assert_eq!(asked(&f).iter().filter(|a| !a.starts_with("GET")).count(), 2);
}

#[tokio::test]
async fn a_refused_change_isnt_sent_again() {
    // The photo isn't there.
    let f = immich(4);
    f.client.learn(4, 0);
    assert!(f.client.update_asset("gone", json!({"rating": 3})).await.is_err());
    assert_eq!(asked(&f).len(), 1);
    // A page of something in between, an answer that never came, a server without that call at all.
    let others: [(fn() -> Answer, usize); 3] = [(|| Answer::Json(404, "<h1>Cannot PATCH /api/assets</h1>".into()), 1), (|| Answer::HangUp, 1), (|| Answer::Json(405, "{}".into()), 2)];
    for (answer, n) in others {
        let f = serve(move |m, _, _| if m == "GET" { Answer::Json(200, r#"{"major":4}"#.into()) } else { answer() });
        f.client.learn(4, 0);
        assert!(f.client.update_assets(&["a".into()], json!({"isFavorite": true})).await.is_err());
        let sent = asked(&f);
        assert_eq!(sent.len(), n, "{sent:?}");
        assert_eq!(sent.iter().filter(|s| !s.starts_with("GET")).count(), 1, "{sent:?}");
    }
}

#[tokio::test]
async fn values_each_version_says_differently() {
    let f = immich(4);
    f.client.learn(4, 0);
    f.client.update_album("a", json!({"description": ""})).await.unwrap();
    f.client.update_shared_link("l", json!({"description": "x", "password": "", "allowUpload": false})).await.unwrap();
    assert_eq!(asked(&f), [r#"PATCH /api/albums/a {"description":null}"#, r#"PATCH /api/shared-links/l {"allowUpload":false,"description":"x","password":null}"#]);
    f.client.learn(3, 0);
    f.client.update_album("a", json!({"description": ""})).await.unwrap();
    assert_eq!(asked(&f), [r#"PATCH /api/albums/a {"description":""}"#]);
    // A link's end date, or none, and "no stars".
    let link = json!({"expiresAt": null, "password": ""});
    assert_eq!(wanted(&link, 2), json!({"expiresAt": null, "password": "", "changeExpiryTime": true}));
    assert_eq!(wanted(&link, 3), link);
    assert_eq!(wanted(&json!({"allowUpload": true}), 2), json!({"allowUpload": true}));
    let stars = |n: u32, major| wanted(&json!({"rating": n}), major)["rating"].clone();
    assert_eq!([stars(0, 2), stars(0, 3), stars(0, 4), stars(4, 2), stars(4, 4)], [json!(0), Value::Null, Value::Null, json!(4), json!(4)]);
}

#[tokio::test]
async fn memories_are_asked_for_the_way_each_version_reads_a_day() {
    let (day, now) = ("2026-12-25", "2026-12-25T10:00:00Z");
    let server = |major: u32| {
        let f = serve(move |_, p, _| if p.contains('T') == (major < 3) { Answer::Json(200, "[]".into()) } else { Answer::Json(400, r#"{"message":"Validation failed"}"#.into()) });
        f.client.learn(major, 0);
        f
    };
    for major in [2, 3, 4, 5] {
        let f = server(major);
        f.client.memories(day, now).await.unwrap();
        assert_eq!(asked(&f).len(), 1, "Immich {major}");
    }
    // Told wrong: the other way, once.
    let f = server(2);
    f.client.learn(4, 0);
    f.client.memories(day, now).await.unwrap();
    assert_eq!(asked(&f).len(), 2);
}

#[test]
fn why_a_change_was_refused() {
    let said = |v: Value| message(&v.to_string());
    assert_eq!(said(json!({"message": "Album not found"})).as_deref(), Some("Album not found"));
    assert_eq!(said(json!({"message": ["a is wrong", "b is wrong"]})).as_deref(), Some("a is wrong; b is wrong"));
    assert_eq!(said(json!({"message": "Validation failed", "errors": [{"path": ["rating"], "message": "Too big"}, {"message": null}, 3]})).as_deref(), Some("Validation failed: Too big"));
    assert_eq!(said(json!({"message": ""})), None);
    assert_eq!(said(json!({"message": {"x": 1}, "errors": "no"})), None);
    assert_eq!(message("<html>"), None);
}

fn read_as<T: serde::de::DeserializeOwned>(v: Value) -> T {
    read(v.to_string().as_bytes()).unwrap()
}

#[test]
fn answers_of_immich_4() {
    // Without "albums", "facets" and "total"; with nulls where there was a text.
    let r: SearchResponse = read_as(json!({"assets": {"count": 1, "nextCursor": "c", "nextPage": "2", "items": [{"id": "a", "type": "IMAGE", "duration": null, "width": null, "stack": null, "libraryId": null, "duplicateId": null, "people": [{"id": "p", "name": null, "thumbnailPath": null}]}]}}));
    assert_eq!((r.assets.items[0].id.as_str(), r.assets.next_page.as_deref()), ("a", Some("2")));
    assert_eq!(r.assets.items[0].people.as_ref().unwrap()[0].name, "");
    // One album without a description doesn't cost the others.
    let a: Vec<Album> = read_as(json!([{"id": "a", "albumName": "Trip", "description": null, "albumThumbnailAssetId": null, "isPinned": true, "assetCount": 3, "albumUsers": [{"role": "steward", "user": {"id": "u", "name": null, "email": "u@example.org", "profileImagePath": null}}]}, {"id": "b", "albumName": "Home", "description": "x"}]));
    assert_eq!((a.len(), a[0].description.as_str(), a[0].asset_count, a[1].description.as_str()), (2, "", 3, "x"));
    assert!(!a[0].can_edit("u"), "a role that isn't known may not edit");
    let me: UserMe = read_as(json!({"id": "u", "name": null, "email": "u@example.org", "profileImagePath": null, "quotaSizeInBytes": null}));
    assert_eq!((me.id.as_str(), me.name.as_str(), me.profile_image_path.as_str()), ("u", "", ""));
    let l: LoginResponse = read_as(json!({"accessToken": "t", "userId": "u", "userEmail": "u@example.org", "name": null, "profileImagePath": null}));
    assert_eq!((l.access_token.as_str(), l.name.as_str()), ("t", ""));
    let p: People = read_as(json!({"people": [{"id": "p", "name": null, "birthDate": null, "thumbnailPath": null, "isHidden": false}], "hidden": 0, "total": 1}));
    assert_eq!(p.people[0].name, "");
    let s: Vec<Session> = read_as(json!([{"id": "s", "deviceType": null, "deviceOS": null, "appVersion": null, "current": true}]));
    assert!(s[0].current);
    let p: Vec<Partner> = read_as(json!([{"id": "u", "name": null, "email": "u@example.org", "profileImagePath": null, "inTimeline": true}]));
    assert_eq!(p[0].in_timeline, Some(true));
    let l: Vec<SharedLink> = read_as(json!([{"id": "l", "key": "k", "type": "ALBUM", "description": null, "password": null, "slug": null, "expiresAt": null, "assets": [], "album": {"id": "a", "albumName": "Trip", "description": null}}]));
    assert_eq!(l[0].album.as_ref().unwrap().album_name, "Trip");
}

#[test]
fn values_and_fields_nobody_knows_yet() {
    let b: TimeBucketAssets = read_as(json!({"id": ["a", "b"], "isImage": [true, false], "visibility": ["shelved", null], "duration": [null, 2000], "ratio": [1.5, null], "ownerId": null, "somethingNew": [{"x": 1}], "fileCreatedAt": ["2026-12-25T10:00:00.000Z", "2026-12-24T10:00:00.000Z"]}));
    let v = b.into_assets();
    assert_eq!((v.len(), v[0].visibility.as_str(), v[1].visibility.as_str(), v[1].is_image), (2, "shelved", "", false));
    let v: ServerVersion = read_as(json!({"major": 5, "minor": 1, "patch": 0, "prerelease": "rc.1"}));
    assert_eq!(v.major, 5);
    assert!(read::<Vec<Album>>(b"<html>").is_err() && read::<Vec<Album>>(br#"{"message":"x"}"#).is_err());
}
