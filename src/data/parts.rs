// SPDX-License-Identifier: GPL-3.0-only
//! Sends a big file in parts (Immich 4, ResumableUpload.kt), so that a lost connection costs one part and not the whole
//! file, also after ImmichCtrl was ended. What counts stays the same: a file is on the server only when the server says
//! so for the whole file, after comparing it with its checksum. Parts alone are never noted as a backup.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use base64::Engine;
use reqwest::header::HeaderMap;
use reqwest::Method;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::api::{ApiError, Client, ANSWER};
use crate::data::kept;

const MB: u64 = 1 << 20;
/// Smaller files go in one go, as before.
pub const FROM: u64 = 32 * MB;
const PART: u64 = 32 * MB;
/// Files that are only begun, by their checksum.
const BEGUN: &str = "uploads.json";
const KEPT: i64 = 30 * 86_400;
/// The longest one part may take: then the connection counts as lost, and the next backup goes on from there.
const PART_TIME: Duration = Duration::from_secs(30 * 60);
/// How often the server may say that it has more or less of a file than was thought.
const MOVES: u32 = 5;

/// One at a time in the whole app, for sending in parts and for taking parts back: two that send the same file, or
/// one that takes back what another one goes on with, would be in each other's way.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Turn {
    _app: tokio::sync::MutexGuard<'static, ()>,
    /// The same against another ImmichCtrl (two run at once only where there is no session bus).
    _file: Option<std::fs::File>,
    /// Something else was under way: what it did isn't known here.
    waited: bool,
}

async fn turn(owner: &str) -> Turn {
    let (app, mut waited) = match TURN.try_lock() {
        Ok(g) => (g, false),
        Err(_) => (TURN.lock().await, true),
    };
    let dir = kept::data(owner);
    let file = dir.is_dir().then(|| std::fs::File::options().create(true).append(true).open(dir.join("uploads.lock")).ok()).flatten();
    if let Some(f) = &file {
        while matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
            waited = true;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    Turn { _app: app, _file: file, waited }
}

/// `d`, or what a test says instead.
pub fn limit(d: Duration) -> Duration {
    crate::hook!("IMMICHCTRL_PART_TIME").ok().and_then(|s| s.parse().ok()).map_or(d, Duration::from_secs)
}

/// The upload's number, since when (seconds), and the file as it was then.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Half {
    id: String,
    at: i64,
    path: String,
    size: u64,
    when: String,
}

type Begun = BTreeMap<String, Half>;

/// What the server allows, in bytes.
#[derive(Debug, PartialEq)]
struct Limits {
    min: u64,
    max: Option<u64>,
    min_part: u64,
    max_part: Option<u64>,
}

/// The server's Upload-Limit; None when this isn't a server that takes files in parts.
fn limits(header: &str) -> Option<Limits> {
    let m: BTreeMap<&str, u64> = header.split(',').filter_map(|x| x.trim().split_once('=')).filter_map(|(k, v)| Some((k.trim(), v.split(';').next()?.trim().parse().ok()?))).collect();
    Some(Limits { min: *m.get("min-size")?, max: m.get("max-size").copied(), min_part: m.get("min-append-size").copied().unwrap_or(0), max_part: m.get("max-append-size").copied() })
}

/// A text for a structured header (RFC 9651): plain when it can be, otherwise as a display string.
fn quoted(text: &str) -> String {
    let plain = |b: u8| (0x20..0x7f).contains(&b);
    if text.bytes().all(plain) {
        return format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
    }
    let s: String = text.bytes().map(|b| if plain(b) && b != b'%' && b != b'"' { (b as char).to_string() } else { format!("%{b:02x}") }).collect();
    format!("%\"{s}\"")
}

/// The upload's number, from the address the server gave. Only the number is used, so nothing is ever sent to another
/// place.
fn number(location: &str) -> Option<String> {
    let id = location.split('?').next()?.trim_end_matches('/').rsplit('/').next()?;
    (id.len() == 36 && uuid::Uuid::try_parse(id).is_ok()).then(|| id.to_string())
}

fn text<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

fn offset(h: &HeaderMap) -> Result<u64> {
    text(h, "upload-offset").parse().map_err(|_| crate::api::not_understood())
}

fn code(e: &anyhow::Error) -> u16 {
    e.downcast_ref::<ApiError>().map_or(0, |e| e.status.as_u16())
}

fn begun(owner: &str) -> Begun {
    std::fs::read(kept::data(owner).join(BEGUN)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Notes the number of a begun upload, or forgets it. Lost, it only costs sending the parts again.
fn note(owner: &str, sum: &str, half: Option<Half>) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let now = gtk::glib::real_time() / 1_000_000;
    let mut b = begun(owner);
    b.retain(|k, h| k != sum && now - h.at < KEPT);
    if let Some(h) = half {
        b.insert(sum.into(), Half { at: now, ..h });
    }
    if let Ok(j) = serde_json::to_vec(&b) {
        kept::write(&kept::data(owner), BEGUN, &j);
    }
}

pub struct File<'a> {
    pub path: &'a Path,
    pub name: &'a str,
    pub size: u64,
    /// When it was made and changed, as the server wants it.
    pub when: &'a str,
    /// SHA-1, in hexadecimal.
    pub sum: &'a str,
    /// "archive" or "locked"; empty: as the server does it (in the timeline).
    pub visibility: &'a str,
}

/// The file is still what it was.
fn same(path: &Path, size: u64, when: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == size && m.modified().is_ok_and(|t| crate::backup::rfc3339(t) == when))
}

/// Takes back what was begun of files that are gone from the phone by now or are different ones, and of those with
/// one of the checksums `there`, which are on the server already. Only what is still half: a whole file is a photo by
/// then, and never touched. (What can't be taken back now stays noted; the server drops parts nobody goes on with by
/// itself, too.)
pub async fn tidy(client: &Client, there: &[String]) {
    if begun(&client.owner).is_empty() {
        return;
    }
    let _turn = turn(&client.owner).await;
    for (sum, h) in begun(&client.owner) {
        if !there.contains(&sum) && same(Path::new(&h.path), h.size, &h.when) {
            continue;
        }
        let gone = match uuid::Uuid::try_parse(&h.id) {
            Ok(_) => match place(client, &h.id).await {
                Ok(Some((_, false))) => client.send_unit(Method::DELETE, &format!("/uploads/{}", h.id), None).await.is_ok(),
                Ok(_) => true,
                Err(_) => false,
            },
            Err(_) => true,
        };
        if gone {
            note(&client.owner, &sum, None);
        }
    }
}

/// The server's answer for the whole file. None: not in parts here, so it has to go in one go.
pub async fn send(client: &Client, file: File<'_>, from: u64) -> Result<Option<Value>> {
    if file.size < from {
        return Ok(None);
    }
    client.ask_major().await;
    if !client.at_least(4, 0) {
        return Ok(None);
    }
    // (Refused: the ordinary way says what is wrong, if anything is.)
    let l = match client.change(client.request(Method::OPTIONS, "/uploads").timeout(ANSWER)).await {
        Ok(r) => Client::check(r).await.ok().and_then(|r| limits(text(r.headers(), "upload-limit"))),
        Err(e) if code(&e) == 0 => return Err(e),
        Err(_) => None,
    };
    let Some(l) = l else { return Ok(None) };
    let part = PART.min(l.max_part.unwrap_or(PART));
    if file.size < l.min || l.max.is_some_and(|m| file.size > m) || part == 0 || l.min_part > part {
        return Ok(None);
    }
    let turn = turn(&client.owner).await;
    if turn.waited {
        // It may have been this very file.
        let there = client.bulk_upload_check(&[("0".into(), file.sum.to_string())]).await?.results.into_iter().find(|r| r.safely_on_server());
        if let Some(r) = there {
            return Ok(Some(json!({"id": r.asset_id, "status": "duplicate"})));
        }
    }
    let owner = client.owner.clone();
    let forget = || note(&owner, file.sum, None);
    let mut at = 0;
    let mut id = begun(&owner).remove(file.sum).map(|h| h.id);
    if let Some(i) = id.clone() {
        match place(client, &i).await? {
            None => {
                forget();
                id = None;
            }
            Some((_, true)) => {
                forget();
                // (It is asked again whether it is really there.)
                return Ok(Some(json!({"id": i, "status": "duplicate"})));
            }
            Some((n, false)) => at = n,
        }
    }
    let id = match id {
        Some(i) => i,
        None => {
            let r = match start(client, &file).await {
                // Not known there, or not allowed to be done this way.
                Err(e) if [400, 404, 405, 411, 415, 501].contains(&code(&e)) => return Ok(None),
                r => r?,
            };
            if r.status().as_u16() != 201 {
                return whole(r).await.map(Some);
            }
            let Some(i) = number(text(r.headers(), "location")) else { return Ok(None) };
            note(&owner, file.sum, Some(Half { id: i.clone(), path: file.path.display().to_string(), size: file.size, when: file.when.into(), at: 0 }));
            i
        }
    };
    let mut moves = 0;
    loop {
        if at > file.size {
            forget();
            return Ok(None);
        }
        let n = part.min(file.size - at);
        let last = at + n == file.size;
        match append(client, &id, &file, at, n, last).await {
            // (To any other part that is no answer about the file.)
            Ok(r) if last && r.status().as_u16() == 200 => {
                let v = whole(r).await?;
                forget();
                return Ok(Some(v));
            }
            Ok(r) => {
                // Anything but an answer about the parts (a page of something in between) says nothing about the file.
                let next = offset(r.headers())?;
                if last || r.status().as_u16() != 204 || next <= at {
                    return Err(crate::api::not_understood());
                }
                at = next;
            }
            Err(e) => match code(&e) {
                // The server has more or less of it than was thought: on from there, but not for ever.
                409 => match place(client, &id).await? {
                    Some((n, false)) if moves < MOVES => {
                        moves += 1;
                        at = n;
                    }
                    _ => return Err(e),
                },
                404 => {
                    forget();
                    return Ok(None);
                }
                // Not the file it was begun with: the server has dropped the parts. From the start next time.
                400 => {
                    forget();
                    if !same(file.path, file.size, file.when) {
                        return Err(crate::api::Said::t("The file changed while it was being uploaded. The next backup sends it again.").into());
                    }
                    return Err(e);
                }
                _ => return Err(e),
            },
        }
    }
}

/// How much of it the server has, and whether that is all. None: it doesn't know this upload any more.
async fn place(client: &Client, id: &str) -> Result<Option<(u64, bool)>> {
    match Client::check(client.sent(client.request(Method::GET, &format!("/uploads/{id}")).timeout(ANSWER)).await?).await {
        Err(e) if code(&e) == 404 => Ok(None),
        r => {
            let r = r?;
            Ok(Some((offset(r.headers())?, text(r.headers(), "upload-complete") == "?1")))
        }
    }
}

async fn start(client: &Client, f: &File<'_>) -> Result<reqwest::Response> {
    let digest = base64::engine::general_purpose::STANDARD.encode(hex::decode(f.sum)?);
    let when = quoted(f.when);
    let kept = if f.visibility.is_empty() { String::new() } else { format!(", visibility={}", quoted(f.visibility)) };
    let r = client
        .request(Method::POST, "/uploads")
        .timeout(ANSWER)
        .header("Repr-Digest", format!("sha=:{digest}:"))
        .header("X-Immich-Asset-Data", format!("original-file-name={}, file-created-at={when}, file-modified-at={when}, is-favorite=?0{kept}", quoted(f.name)))
        .header("Upload-Length", f.size)
        .header("Upload-Complete", "?0")
        .header("Content-Type", "application/octet-stream")
        .body(Vec::new());
    Client::check(client.change(r).await?).await
}

async fn append(client: &Client, id: &str, f: &File<'_>, at: u64, n: u64, last: bool) -> Result<reqwest::Response> {
    let mut file = tokio::fs::File::open(f.path).await?;
    file.seek(std::io::SeekFrom::Start(at)).await?;
    let body = futures_util::stream::try_unfold((file, n), |(mut file, left)| async move {
        if left == 0 {
            return Ok(None);
        }
        let mut b = vec![0u8; left.min(1 << 16) as usize];
        let k = file.read(&mut b).await?;
        if k == 0 {
            // (Shorter than it was.)
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        b.truncate(k);
        Ok(Some((b, (file, left - k as u64))))
    });
    let r = client
        .request(Method::PATCH, &format!("/uploads/{id}"))
        .timeout(limit(PART_TIME))
        .header("Upload-Offset", at)
        .header("Upload-Length", f.size)
        .header("Upload-Complete", if last { "?1" } else { "?0" })
        .header("Content-Type", "application/partial-upload")
        .header("Content-Length", n)
        .body(reqwest::Body::wrap_stream(body));
    Client::check(client.change(r).await?).await
}

/// The answer about the whole file.
async fn whole(r: reqwest::Response) -> Result<Value> {
    serde_json::from_slice(&r.bytes().await?).map_err(|_| crate::api::not_understood())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    use sha1::Digest;

    use super::*;

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    #[derive(Default)]
    struct Server {
        limit: Option<&'static str>,
        major: u32,
        got: Option<Vec<u8>>,
        done: bool,
        heard: Vec<String>,
        /// Hangs up in the part with this number after so many bytes.
        cut: Option<(u32, usize)>,
        parts: u32,
        start: u16,
        /// Says that it has this much, in turn, whatever it has.
        says: Vec<usize>,
        /// Its answer to every part.
        answer: Option<u16>,
    }

    /// Keeps the parts the way Immich 4 says it does.
    fn serve(s: Arc<Mutex<Server>>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/api", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut b = vec![];
                let mut buf = [0u8; 65536];
                let head = loop {
                    if let Some(i) = b.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match c.read(&mut buf) {
                        Ok(n) if n > 0 => b.extend(&buf[..n]),
                        _ => break 0,
                    }
                };
                if head == 0 {
                    continue;
                }
                let h = String::from_utf8_lossy(&b[..head]).to_string();
                assert!(!h.to_lowercase().contains("transfer-encoding"), "{h}");
                let get = |n: &str| h.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case(n)).map(|x| x.1.trim().to_string()));
                let len: usize = get("content-length").map_or(0, |v| v.parse().unwrap());
                let mut s = s.lock().unwrap();
                let cut = s.cut.filter(|c| h.starts_with("PATCH") && c.0 == s.parts + 1).map(|c| c.1);
                while b.len() < head + cut.unwrap_or(len) {
                    match c.read(&mut buf) {
                        Ok(n) if n > 0 => b.extend(&buf[..n]),
                        _ => break,
                    }
                }
                let body = &b[head..];
                let m = h.split(' ').next().unwrap();
                let at = get("upload-offset");
                if !h.contains("/server/version") {
                    s.heard.push([Some(m.to_string()), at.clone(), get("upload-complete")].into_iter().flatten().collect::<Vec<_>>().join(" "));
                }
                let (code, more, text) = match m {
                    "GET" if h.contains("/server/version") => (200, String::new(), format!(r#"{{"major":{},"minor":0,"patch":0}}"#, s.major)),
                    "POST" if h.contains("/bulk-upload-check") => (200, String::new(), if s.done { format!(r#"{{"results":[{{"id":"0","action":"reject","reason":"duplicate","assetId":"{ID}","isTrashed":false}}]}}"#) } else { r#"{"results":[{"id":"0","action":"accept"}]}"#.into() }),
                    "GET" if !s.says.is_empty() => {
                        s.says.rotate_left(1);
                        (204, format!("Upload-Offset: {}\r\nUpload-Complete: ?0\r\n", s.says[0]), String::new())
                    }
                    "PATCH" if s.answer.is_some() => (s.answer.unwrap(), String::new(), String::new()),
                    "OPTIONS" => (200, s.limit.map(|l| format!("Upload-Limit: {l}\r\n")).unwrap_or_default(), String::new()),
                    "POST" if s.start != 201 => (s.start, String::new(), String::new()),
                    "POST" => {
                        assert!(get("repr-digest").unwrap().starts_with("sha=:") && get("x-immich-asset-data").unwrap().starts_with("original-file-name=\"v.mp4\", file-created-at=\"2024-"));
                        assert!(get("x-immich-asset-data").unwrap().ends_with("is-favorite=?0, visibility=\"locked\""));
                        s.got = Some(vec![]);
                        (201, format!("Location: https://elsewhere.example.org/api/uploads/{ID}\r\n"), String::new())
                    }
                    "DELETE" => {
                        s.got = None;
                        (204, String::new(), String::new())
                    }
                    _ if s.got.is_none() => (404, String::new(), String::new()),
                    "GET" => (204, format!("Upload-Offset: {}\r\nUpload-Complete: {}\r\n", s.got.as_ref().unwrap().len(), if s.done { "?1" } else { "?0" }), String::new()),
                    _ if at.unwrap() != s.got.as_ref().unwrap().len().to_string() => (409, String::new(), String::new()),
                    _ => {
                        s.parts += 1;
                        if let Some(n) = cut {
                            s.got.as_mut().unwrap().extend(&body[..n]);
                            continue;
                        }
                        if body.len() != len {
                            continue;
                        }
                        s.got.as_mut().unwrap().extend(body);
                        if get("upload-complete").unwrap() == "?0" {
                            (204, format!("Upload-Offset: {}\r\n", s.got.as_ref().unwrap().len()), String::new())
                        } else if *s.got.as_ref().unwrap() != content() {
                            s.got = None;
                            (400, String::new(), String::new())
                        } else {
                            s.done = true;
                            (200, String::new(), format!(r#"{{"id":"{ID}","status":"created"}}"#))
                        }
                    }
                };
                let _ = write!(c, "HTTP/1.1 {code} x\r\n{more}{}connection: close\r\n\r\n{text}", if code == 204 { String::new() } else { format!("content-length: {}\r\n", text.len()) });
            }
        });
        base
    }

    fn content() -> Vec<u8> {
        (0..250_000u32).map(|i| (i * 31 + i / 1000) as u8).collect()
    }

    struct Set {
        server: Arc<Mutex<Server>>,
        client: Client,
        path: std::path::PathBuf,
    }

    /// Parts of 100,000 bytes.
    fn set(n: &str) -> Set {
        let server = Arc::new(Mutex::new(Server { limit: Some("min-size=1000, max-append-size=100000, max-age=86400;x"), major: 4, start: 201, ..Default::default() }));
        let mut client = Client::new(&serve(server.clone()), None).unwrap();
        let owner = kept::mark(&format!("parts-{n}"));
        kept::open(&owner);
        client.owner = owner.as_str().into();
        let path = std::env::temp_dir().join(format!("immichctrl-parts-{n}-{}", std::process::id()));
        std::fs::write(&path, content()).unwrap();
        let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_714_566_600);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(then).unwrap();
        Set { server, client, path }
    }

    impl Set {
        async fn go(&self) -> Result<Option<String>> {
            self.server.lock().unwrap().heard.clear();
            let size = std::fs::metadata(&self.path).unwrap().len();
            let f = File { path: &self.path, name: "v.mp4", size, when: "2024-05-01T12:30:00Z", sum: &hex::encode(sha1::Sha1::digest(content())), visibility: "locked" };
            Ok(send(&self.client, f, 1000).await?.map(|v| v["status"].as_str().unwrap().to_string()))
        }
        fn heard(&self) -> String {
            self.server.lock().unwrap().heard.join(", ")
        }
        fn change(&self, f: impl FnOnce(&mut Server)) {
            f(&mut self.server.lock().unwrap());
        }
        fn end(self) {
            assert!(begun(&self.client.owner).is_empty());
            kept::forget(&self.client.owner);
            let _ = std::fs::remove_file(&self.path);
        }
    }

    #[tokio::test]
    async fn in_parts_and_on_where_the_connection_was_lost() {
        let _turn = kept::TURN.lock().await;
        let s = set("a");
        assert_eq!(s.go().await.unwrap().unwrap(), "created");
        assert_eq!(s.heard(), "OPTIONS, POST ?0, PATCH 0 ?0, PATCH 100000 ?0, PATCH 200000 ?1");
        // Lost in the second part.
        s.change(|s| (s.got, s.done, s.parts, s.cut) = (None, false, 0, Some((2, 30_000))));
        assert!(s.go().await.is_err());
        assert_eq!(s.go().await.unwrap().unwrap(), "created");
        assert_eq!(s.heard(), "OPTIONS, GET, PATCH 130000 ?0, PATCH 230000 ?1");
        // The last answer was lost: finished, never taken for "made just now".
        note(&s.client.owner, &hex::encode(sha1::Sha1::digest(content())), Some(Half { id: ID.into(), ..Default::default() }));
        assert_eq!(s.go().await.unwrap().unwrap(), "duplicate");
        // The server dropped the parts.
        s.change(|s| (s.got, s.done, s.parts, s.cut) = (None, false, 0, Some((2, 0))));
        assert!(s.go().await.is_err());
        s.change(|s| s.got = None);
        assert_eq!(s.go().await.unwrap().unwrap(), "created");
        assert!(s.heard().starts_with("OPTIONS, GET, POST"));
        s.end();
    }

    #[tokio::test]
    async fn what_was_begun_of_a_file_that_is_gone_is_taken_back() {
        let _turn = kept::TURN.lock().await;
        let s = set("e");
        s.change(|s| s.cut = Some((2, 30_000)));
        assert!(s.go().await.is_err());
        s.change(|s| s.heard.clear());
        // Still there: it goes on with it later.
        tidy(&s.client, &[]).await;
        assert_eq!((s.heard(), begun(&s.client.owner).len()), (String::new(), 1));
        // Another file by now.
        std::fs::write(&s.path, b"x").unwrap();
        tidy(&s.client, &[]).await;
        assert_eq!((s.heard().as_str(), begun(&s.client.owner).len()), ("GET, DELETE", 0));
        // The whole of it had arrived: that is a photo, and stays one.
        s.change(|s| (s.got, s.done) = (Some(vec![]), true));
        s.change(|s| s.heard.clear());
        note(&s.client.owner, "ab", Some(Half { id: ID.into(), ..Default::default() }));
        tidy(&s.client, &[]).await;
        assert_eq!((s.heard().as_str(), begun(&s.client.owner).len()), ("GET", 0));
        s.end();
    }

    #[tokio::test]
    async fn two_at_once_are_one_upload() {
        let _turn = kept::TURN.lock().await;
        let s = set("f");
        let (a, b) = tokio::join!(s.go(), s.go());
        let mut both = [a.unwrap().unwrap(), b.unwrap().unwrap()];
        both.sort();
        assert_eq!(both, ["created", "duplicate"]);
        assert_eq!(s.heard().matches("POST ?0").count(), 1, "{}", s.heard());
        s.end();
    }

    #[tokio::test]
    async fn never_round_for_ever_and_never_done_too_early() {
        let _turn = kept::TURN.lock().await;
        let s = set("g");
        s.change(|s| (s.says, s.answer) = (vec![100_000, 0], Some(409)));
        assert_eq!(code(&s.go().await.unwrap_err()), 409);
        assert_eq!(s.heard().matches("PATCH").count(), 1 + MOVES as usize);
        // "Done" to a part that isn't the last one says nothing about the file.
        s.change(|s| (s.says, s.answer) = (vec![0], Some(200)));
        assert!(s.go().await.is_err());
        assert_eq!(s.heard().matches("PATCH").count(), 1, "{}", s.heard());
        s.change(|s| (s.says, s.answer, s.got) = (vec![], None, None));
        assert_eq!(s.go().await.unwrap().unwrap(), "created");
        s.end();
    }

    #[tokio::test]
    async fn another_file_by_now_is_never_taken_for_this_one() {
        let _turn = kept::TURN.lock().await;
        let s = set("b");
        let mut other = content();
        other[240_000] ^= 1;
        std::fs::write(&s.path, &other).unwrap();
        assert!(s.go().await.unwrap_err().to_string().contains("changed while"));
        s.end();
    }

    #[tokio::test]
    async fn the_ordinary_way_where_parts_arent_known() {
        let _turn = kept::TURN.lock().await;
        let ways: [fn(&mut Server); 5] = [|s| s.major = 3, |s| s.limit = None, |s| s.limit = Some("min-size=1, max-size=1000"), |s| s.limit = Some("min-size=1, min-append-size=99999999999"), |s| s.start = 404];
        for (i, change) in ways.into_iter().enumerate() {
            let s = set(&format!("c{i}"));
            s.change(change);
            assert!(s.go().await.unwrap().is_none(), "{i}");
            s.end();
        }
        let s = set("d");
        s.change(|s| s.start = 401);
        assert!(s.go().await.is_err());
        s.end();
    }

    #[test]
    fn names_and_numbers() {
        assert_eq!(quoted(r#"a "b".jpg"#), r#""a \"b\".jpg""#);
        assert_eq!(quoted("café 100%.mp4"), "%\"caf%c3%a9 100%25.mp4\"");
        assert_eq!(number(&format!("https://elsewhere.example.org/api/uploads/{ID}?x=1")).as_deref(), Some(ID));
        assert_eq!((number("/api/uploads/.."), number("")), (None, None));
        assert_eq!(limits("max-age=3"), None);
    }
}
