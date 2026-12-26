// SPDX-License-Identifier: GPL-3.0-only
//! Searches, a page at a time (SearchForm.kt): with the server's "filter" and "cursor" from Immich 3.2 on, with page
//! numbers before that.

use anyhow::{bail, Result};
use reqwest::Method;
use serde_json::{json, Map, Value};

use super::models::{AssetDto, SearchAssets, SearchResponse};
use super::Client;

/// Where the next page starts: a page number (up to Immich 3.1, and smart search), or the place the server gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Page(u32),
    After(String),
}

/// Can be empty with a next page after it: when nothing of it may be shown.
pub struct Page {
    pub items: Vec<AssetDto>,
    pub next: Option<Place>,
}

impl Page {
    /// The end is where the server sent nothing. In the old form a search that also wants archived photos can't leave
    /// out the locked folder's (they come along while the server has it unlocked) or the video part of live photos.
    fn of(a: SearchAssets, asked: Option<&Place>) -> Self {
        let next = if a.items.is_empty() { None } else { next(&a, asked) };
        Self { next, items: a.items.into_iter().filter(|a| !matches!(a.visibility.as_str(), "locked" | "hidden")).collect() }
    }
}

/// The search fields of Immich 2 and 3 in the form that goes with a cursor; a request can't hold both. What the old
/// form did by itself has to be asked for here: photos in the trash come along unless "trashedAt" leaves them out.
fn new_form(fields: &Map<String, Value>) -> Result<Map<String, Value>> {
    let mut filter = Map::new();
    let (mut taken, mut order) = (Map::new(), json!("desc"));
    for (k, v) in fields.iter().filter(|(_, v)| !v.is_null()) {
        match k.as_str() {
            "personIds" | "tagIds" => _ = filter.insert(k.clone(), json!({"all": v})),
            "country" | "state" | "city" | "make" | "model" | "lensModel" | "type" | "visibility" | "isFavorite" | "rating" => _ = filter.insert(k.clone(), json!({"eq": v})),
            "description" | "originalFileName" => _ = filter.insert(k.clone(), json!({"like": v})),
            "ocr" => _ = filter.insert(k.clone(), json!({"matches": v})),
            "isNotInAlbum" => _ = filter.insert("hasAlbums".into(), json!({"eq": v != true})),
            "takenAfter" => _ = taken.insert("gte".into(), v.clone()),
            "takenBefore" => _ = taken.insert("lte".into(), v.clone()),
            "order" => order = v.clone(),
            // A field left out silently would show photos that weren't asked for.
            _ => bail!("search field {k}"),
        }
    }
    if !taken.is_empty() {
        filter.insert("takenAt".into(), taken.into());
    }
    filter.insert("trashedAt".into(), json!({"eq": null}));
    // Never the locked folder or the hidden parts of live photos.
    filter.entry("visibility").or_insert_with(|| json!({"in": ["timeline", "archive"]}));
    let mut m = Map::new();
    m.insert("filter".into(), filter.into());
    m.insert("orderBy".into(), json!({"field": "fileCreatedAt", "direction": order}));
    Ok(m)
}

/// The body of one page of a search on the photos' details. A search keeps the form it began with.
fn body(fields: &Map<String, Value>, place: Option<&Place>, size: u32, with_cursor: bool) -> Result<Value> {
    let mut m = match place {
        Some(Place::After(c)) => {
            let mut m = new_form(fields)?;
            m.insert("cursor".into(), json!(c));
            m
        }
        None if with_cursor => new_form(fields)?,
        p => {
            let mut m = fields.clone();
            m.insert("page".into(), json!(if let Some(Place::Page(n)) = p { *n } else { 1 }));
            m
        }
    };
    m.insert("size".into(), json!(size));
    Ok(m.into())
}

/// What follows the page that was asked for; None at the end.
fn next(answer: &SearchAssets, asked: Option<&Place>) -> Option<Place> {
    if let Some(c) = answer.next_cursor.as_ref().filter(|c| !c.is_empty()) {
        return Some(Place::After(c.clone()));
    }
    if let Some(Place::After(_)) = asked {
        return None;
    }
    let now = if let Some(Place::Page(n)) = asked { *n } else { 1 };
    answer.next_page.as_ref().map(|p| Place::Page(p.parse().unwrap_or(now + 1)))
}

fn fields(v: &Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

impl Client {
    /// Whether the server searches with "filter" and "cursor". An older one leaves out a field it doesn't know and
    /// would answer with every photo, so an unknown version counts as an older one.
    async fn searches_with_cursor(&self) -> bool {
        self.ask_major().await;
        self.at_least(3, 2)
    }

    /// One page of photos found by what is known about them; `place` None: the first one.
    pub async fn search_page(&self, by: &Value, place: Option<&Place>, size: u32) -> Result<Page> {
        let b = body(&fields(by), place, size, self.searches_with_cursor().await)?;
        let a = self.send::<SearchResponse>(Method::POST, "/search/metadata", &b).await?.assets;
        Ok(Page::of(a, place))
    }

    /// One page of photos that match the words `query`, or look like the photo `like`. By page number in every version:
    /// the cursor Immich 4 has here too passes over photos that match exactly as well as the last one of a page (copies).
    pub async fn smart_page(&self, query: Option<&str>, like: Option<&str>, by: &Value, place: Option<&Place>, size: u32) -> Result<Page> {
        let n = if let Some(Place::Page(n)) = place { *n } else { 1 };
        let mut m = fields(by);
        for (k, v) in [("query", query), ("queryAssetId", like)] {
            if let Some(v) = v {
                m.insert(k.into(), json!(v));
            }
        }
        m.insert("page".into(), json!(n));
        m.insert("size".into(), json!(size));
        let mut a = self.send::<SearchResponse>(Method::POST, "/search/smart", &m.into()).await?.assets;
        a.next_cursor = None;
        Ok(Page::of(a, Some(&Place::Page(n))))
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{serve, Answer};
    use super::*;

    fn all() -> Map<String, Value> {
        fields(&json!({"personIds": ["p"], "city": "Testville", "takenAfter": "a", "takenBefore": "b", "isNotInAlbum": true, "isFavorite": true, "visibility": "timeline",
            "order": "asc", "originalFileName": "img", "ocr": "word", "rating": 4, "tagIds": ["t"], "lensModel": "50mm", "country": null}))
    }

    #[test]
    fn the_new_form_has_no_old_fields() {
        let first = body(&all(), None, 100, true).unwrap();
        assert_eq!(first, json!({"size": 100, "orderBy": {"field": "fileCreatedAt", "direction": "asc"}, "filter": {
            "personIds": {"all": ["p"]}, "city": {"eq": "Testville"}, "hasAlbums": {"eq": false}, "isFavorite": {"eq": true}, "visibility": {"eq": "timeline"},
            "originalFileName": {"like": "img"}, "ocr": {"matches": "word"}, "rating": {"eq": 4}, "tagIds": {"all": ["t"]}, "lensModel": {"eq": "50mm"},
            "takenAt": {"gte": "a", "lte": "b"}, "trashedAt": {"eq": null}}}));
        let mut second = body(&all(), Some(&Place::After("c".into())), 100, true).unwrap();
        assert_eq!(second.as_object_mut().unwrap().remove("cursor"), Some(json!("c")));
        assert_eq!(first, second);
        // The trash stays out, and what isn't known is never dropped silently.
        assert_eq!(body(&Map::new(), None, 1, true).unwrap()["filter"], json!({"trashedAt": {"eq": null}, "visibility": {"in": ["timeline", "archive"]}}));
        assert!(body(&fields(&json!({"somethingNew": 1})), None, 1, true).is_err());
    }

    #[test]
    fn a_search_keeps_its_form_and_ends_where_the_server_says() {
        let old = body(&all(), Some(&Place::Page(2)), 100, true).unwrap();
        assert!(old["page"] == 2 && old["city"] == "Testville" && old.get("filter").is_none());
        assert!(body(&all(), Some(&Place::After("c".into())), 100, false).unwrap().get("cursor").is_some());
        assert_eq!(body(&all(), None, 100, false).unwrap()["page"], 1);
        let a = |page: Option<&str>, cursor: Option<&str>| SearchAssets { next_page: page.map(Into::into), next_cursor: cursor.map(Into::into), ..Default::default() };
        assert_eq!(next(&a(None, Some("c")), None), Some(Place::After("c".into())));
        assert_eq!(next(&a(Some("3"), None), Some(&Place::Page(2))), Some(Place::Page(3)));
        assert_eq!(next(&a(None, None), Some(&Place::After("c".into()))), None);
        assert_eq!(next(&a(None, None), Some(&Place::Page(2))), None);
    }

    #[test]
    fn locked_and_hidden_photos_stay_out_and_only_the_server_ends_a_list() {
        let a = |v: &[&str], page: Option<&str>| SearchAssets { items: v.iter().map(|v| AssetDto { id: "x".into(), visibility: (*v).into(), ..Default::default() }).collect(), next_page: page.map(Into::into), ..Default::default() };
        let p = Page::of(a(&["timeline", "locked", "hidden", "archive", ""], Some("2")), None);
        assert_eq!(p.items.iter().map(|a| a.visibility.as_str()).collect::<Vec<_>>(), ["timeline", "archive", ""]);
        let p = Page::of(a(&["locked"], Some("2")), None);
        assert!(p.items.is_empty() && p.next == Some(Place::Page(2)));
        assert_eq!(Page::of(a(&[], Some("3")), Some(&Place::Page(2))).next, None);
    }

    /// Which form goes to which server, on the wire.
    #[tokio::test]
    async fn each_version_is_asked_its_way() {
        for (version, cursor) in [(Some((2, 7)), false), (Some((3, 1)), false), (Some((3, 2)), true), (Some((4, 0)), true), (Some((5, 0)), true), (None, false)] {
            let f = serve(move |_, p, _| match (p, version) {
                ("/api/server/version", Some((a, b))) => Answer::Json(200, json!({"major": a, "minor": b, "patch": 0}).to_string()),
                ("/api/server/version", None) => Answer::Json(500, "{}".into()),
                _ => Answer::Json(200, json!({"assets": {"items": [{"id": "a", "visibility": "locked"}], "nextPage": if cursor { None } else { Some("2") }, "nextCursor": if cursor { Some("c") } else { None }}}).to_string()),
            });
            let p = f.client.search_page(&json!({"city": "Testville"}), None, 5).await.unwrap();
            assert_eq!(p.next, Some(if cursor { Place::After("c".into()) } else { Place::Page(2) }), "{version:?}");
            // Nothing of it is shown, and it goes on.
            assert!(p.items.is_empty());
            let asked = f.asked.lock().unwrap().last().unwrap().clone();
            assert!(asked.contains("\"filter\"") == cursor && asked.contains("\"page\"") != cursor, "{version:?} {asked}");
            // Smart search: page numbers everywhere, also when a cursor is offered.
            f.client.smart_page(None, Some("a1"), &json!({"visibility": "timeline"}), Some(&Place::Page(3)), 5).await.unwrap();
            let asked = f.asked.lock().unwrap().last().unwrap().clone();
            assert!(asked.contains("\"page\":3") && asked.contains("\"queryAssetId\":\"a1\"") && !asked.contains("cursor"), "{asked}");
        }
    }
}
