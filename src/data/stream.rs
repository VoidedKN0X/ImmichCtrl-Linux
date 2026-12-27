// SPDX-License-Identifier: GPL-3.0-only
//! A video in a smaller size, made by the server while it is asked for (Immich 4, where its administrator has
//! turned that on): its lists (HLS) name the sizes and the pieces, and the pieces after each other are the file.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use reqwest::Method;
use tokio::io::AsyncWriteExt;

use crate::api::{not_understood, ApiError, Client, Said, ANSWER};
use crate::data::{kept, parts};

/// The sizes to choose from: the shorter side of the picture.
pub const SIZES: [u32; 5] = [2160, 1440, 1080, 720, 480];

/// Fetches the video no larger than `size` (the smallest there is when all are larger). An error: nothing was
/// kept; [cannot] says whether the whole video is worth asking for.
pub async fn fetch(client: &Client, id: &str, size: u32, dest: &Path) -> Result<()> {
    let list = text(client, &format!("/assets/{id}/video/stream/main.m3u8")).await?;
    let (session, variant) = choose(&list, size).ok_or_else(not_understood)?;
    let tmp = kept::unfinished(dest);
    let r = pieces(client, id, &session, variant, &tmp).await;
    // The server needn't keep it ready any longer. (Said or not: it forgets it by itself, too.)
    let _ = tokio::time::timeout(Duration::from_secs(5), client.send_unit(Method::DELETE, &format!("/assets/{id}/video/stream/{session}"), None)).await;
    let r = match r {
        Ok(()) => tokio::fs::rename(&tmp, dest).await.map_err(Into::into),
        e => e,
    };
    if r.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    r
}

async fn text(client: &Client, path: &str) -> Result<String> {
    let resp = client.sent(client.request(Method::GET, path).timeout(parts::limit(ANSWER))).await?;
    String::from_utf8(Client::check_file(resp).await?.bytes().await?.to_vec()).map_err(|_| not_understood())
}

/// The server answered, and it can't make this one smaller. (A lost connection says nothing about that, and the
/// whole video isn't what was asked for then.)
pub fn cannot(e: &anyhow::Error) -> bool {
    e.is::<ApiError>() || e.is::<Said>()
}

async fn pieces(client: &Client, id: &str, session: &str, variant: u32, to: &Path) -> Result<()> {
    let list = text(client, &format!("/assets/{id}/video/stream/{session}/{variant}/playlist.m3u8")).await?;
    let names = files(&list).ok_or_else(not_understood)?;
    let mut file = tokio::fs::File::create(to).await?;
    for n in names {
        let mut resp = client.sent(client.request(Method::GET, &format!("/assets/{id}/video/stream/{session}/{variant}/{n}")).timeout(parts::limit(ANSWER))).await?;
        resp = Client::check_file(resp).await?;
        while let Some(b) = resp.chunk().await? {
            file.write_all(&b).await?;
        }
    }
    file.flush().await?;
    Ok(())
}

/// The session and the variant to ask for. Only these two are taken from the list, never an address.
fn choose(list: &str, size: u32) -> Option<(String, u32)> {
    // Sound apart from the picture: that isn't put together here.
    if list.lines().any(|l| l.starts_with("#EXT-X-MEDIA:") && l.contains("TYPE=AUDIO") && l.contains("URI=")) {
        return None;
    }
    let mut all: Vec<(u32, u64, String, u32)> = vec![];
    let mut now = None;
    for l in list.lines().map(str::trim) {
        if let Some(a) = l.strip_prefix("#EXT-X-STREAM-INF:") {
            let is = |name: &str| a.split(',').find_map(|p| p.strip_prefix(name));
            let side = is("RESOLUTION=").and_then(|r| r.split_once('x')).and_then(|(w, h)| Some(w.parse::<u32>().ok()?.min(h.parse().ok()?)));
            now = side.map(|s| (s, is("BANDWIDTH=").and_then(|b| b.parse().ok()).unwrap_or(0)));
        } else if !l.is_empty() && !l.starts_with('#') {
            if let (Some((side, rate)), Some((session, variant))) = (now.take(), parts(l)) {
                all.push((side, rate, session, variant));
            }
        }
    }
    // The largest that fits; of the same size the one with the fewest bytes.
    let fits = all.iter().filter(|v| v.0 <= size).max_by_key(|v| (v.0, std::cmp::Reverse(v.1)));
    fits.or_else(|| all.iter().min_by_key(|v| (v.0, v.1))).map(|v| (v.2.clone(), v.3))
}

/// ".../{session}/{variant}/playlist.m3u8"
fn parts(address: &str) -> Option<(String, u32)> {
    let mut p = address.split(['?', '#']).next()?.rsplit('/');
    if p.next()? != "playlist.m3u8" {
        return None;
    }
    let variant = p.next()?.parse().ok()?;
    Some((uuid::Uuid::parse_str(p.next()?).ok()?.to_string(), variant))
}

/// The beginning and the pieces, in their order. None: not all of the video is in the list, or it is put
/// together in a way that isn't known here.
fn files(list: &str) -> Option<Vec<String>> {
    let name = |s: &str| {
        let n = s.split(['?', '#']).next()?.rsplit('/').next()?;
        let k = n.strip_prefix("seg_").and_then(|k| k.strip_suffix(".m4s"));
        (n == "init.mp4" || k.is_some_and(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))).then(|| n.to_string())
    };
    let mut l = vec![];
    for line in list.lines().map(str::trim) {
        if let Some(m) = line.strip_prefix("#EXT-X-MAP:") {
            if !l.is_empty() {
                return None;
            }
            l.push(name(m.split("URI=\"").nth(1)?.split('"').next()?)?);
        } else if line.starts_with("#EXT-X-KEY") || line.starts_with("#EXT-X-BYTERANGE") {
            return None;
        } else if !line.is_empty() && !line.starts_with('#') {
            l.push(name(line)?);
        }
    }
    (l.len() > 1 && l[0] == "init.mp4" && list.lines().any(|l| l.trim() == "#EXT-X-ENDLIST")).then_some(l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::fake::{serve, Answer};

    const S: &str = "11111111-2222-4333-8444-555555555555";

    fn main() -> String {
        format!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=854x480,CODECS=\"avc1.64001f,mp4a.40.2\"\n{S}/0/playlist.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1080x1920\n/api/assets/x/video/stream/{S}/1/playlist.m3u8?a=b\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1920x1080\n{S}/2/playlist.m3u8\n")
    }
    const LIST: &str = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:6.0,\nseg_0.m4s\n#EXTINF:2.0,\nseg_1.m4s\n#EXT-X-ENDLIST\n";

    #[test]
    fn the_size_that_fits() {
        let v = |size| choose(&main(), size).unwrap().1;
        assert_eq!((v(2160), v(1080), v(720), v(240)), (2, 2, 0, 0));
        assert_eq!(choose(&main(), 480).unwrap().0, S);
        assert!(choose("#EXTM3U\n", 720).is_none());
        assert!(choose(&format!("#EXT-X-MEDIA:TYPE=AUDIO,URI=\"a.m3u8\"\n{}", main()), 720).is_none());
        // Only a session and a number are taken from it.
        assert!(choose("#EXT-X-STREAM-INF:RESOLUTION=640x480\nhttps://elsewhere.example.org/../0/playlist.m3u8\n", 720).is_none());
    }

    #[test]
    fn only_a_whole_list_of_known_pieces() {
        assert_eq!(files(LIST).unwrap(), ["init.mp4", "seg_0.m4s", "seg_1.m4s"]);
        for (from, to) in [("#EXT-X-ENDLIST", ""), ("seg_1.m4s", "../../../users/me"), ("seg_1.m4s", "seg_.m4s"), ("init.mp4", "other.mp4"), ("#EXTINF:6.0,", "#EXT-X-KEY:METHOD=AES-128"), ("#EXTINF:2.0,", "#EXT-X-MAP:URI=\"init.mp4\"")] {
            assert!(files(&LIST.replacen(from, to, 1)).is_none(), "{to}");
        }
    }

    /// The whole video only when the server says that it can't, never for a lost connection.
    #[tokio::test]
    async fn what_the_server_cannot_and_what_got_lost() {
        let to = std::env::temp_dir().join(format!("immichctrl-cannot-{}.mp4", std::process::id()));
        for (n, whole) in [(404, true), (500, true), (200, true), (0, false)] {
            let f = serve(move |_, _, _| if n == 0 { Answer::HangUp } else { Answer::Of("application/vnd.apple.mpegurl", n, "#EXTM3U\n".into()) });
            let e = fetch(&f.client, "x", 720, &to).await.unwrap_err();
            assert_eq!(cannot(&e), whole, "{n} {e:?}");
        }
        assert!(!to.exists());
    }

    #[tokio::test]
    async fn two_at_once_leave_it_whole() {
        let dir = std::env::temp_dir().join(format!("immichctrl-stream2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let piece = "0123456789".repeat(200_000);
        let whole = piece.repeat(3);
        let f = serve(move |_, p, _| match p.rsplit('/').next().unwrap() {
            "main.m3u8" => Answer::Of("application/vnd.apple.mpegurl", 200, main()),
            "playlist.m3u8" => Answer::Of("application/vnd.apple.mpegurl", 200, LIST.into()),
            p if p.ends_with(".mp4") || p.ends_with(".m4s") => Answer::Of("video/mp4", 200, piece.clone()),
            _ => Answer::Json(204, String::new()),
        });
        let to = dir.join("a.mp4");
        let (a, b) = tokio::join!(fetch(&f.client, "x", 720, &to), fetch(&f.client, "x", 720, &to));
        assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
        assert!(std::fs::read_to_string(&to).unwrap() == whole && std::fs::read_dir(&dir).unwrap().count() == 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn the_pieces_are_the_file_and_nothing_half_stays() {
        let dir = std::env::temp_dir().join(format!("immichctrl-stream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for broken in [false, true] {
            let f = serve(move |_, p, _| match p.rsplit('/').next().unwrap() {
                "version" => Answer::Json(200, r#"{"major":4,"minor":0,"patch":0}"#.into()),
                "main.m3u8" => Answer::Of("application/vnd.apple.mpegurl", 200, main()),
                "playlist.m3u8" => Answer::Of("application/vnd.apple.mpegurl", 200, LIST.into()),
                "seg_1.m4s" if broken => Answer::Cut(b"th".to_vec()),
                "init.mp4" => Answer::Of("video/mp4", 200, "one ".into()),
                "seg_0.m4s" => Answer::Of("video/iso.segment", 200, "two ".into()),
                "seg_1.m4s" => Answer::Of("video/iso.segment", 200, "three".into()),
                _ => Answer::Json(204, String::new()),
            });
            let to = dir.join(if broken { "b.mp4" } else { "a.mp4" });
            assert_eq!(fetch(&f.client, "x", 720, &to).await.map_err(|e| cannot(&e)), if broken { Err(false) } else { Ok(()) });
            assert_eq!(std::fs::read_to_string(&to).ok().as_deref(), (!broken).then_some("one two three"));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
            assert!(f.asked.lock().unwrap().iter().any(|a| a.starts_with(&format!("DELETE /api/assets/x/video/stream/{S}"))));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
