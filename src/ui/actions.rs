// SPDX-License-Identifier: GPL-3.0-only
//! What can be done with photos (AssetActions.kt), shared by the grids and the viewer: each changes the
//! server first, then every open grid. And the bar with them while photos are selected.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use serde_json::json;

use crate::api::calls::TimelineQuery;
use crate::api::models::{Album, Asset, ServerConfig};
use crate::api::Client;
use crate::data::{prefs, thumbs};
use crate::i18n::{f, items, plural, t};
use crate::rt;
use crate::ui::sheet::{self, danger, item};
use crate::ui::{grid, util, viewer_extra, window::Window};

/// Where photos are looked at, which decides what can be done with them.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Photos,
    Archive,
    Trash,
    Locked,
    Album { id: String, can_edit: bool },
}

impl Place {
    pub fn of(q: &TimelineQuery) -> Self {
        if q.is_trashed == Some(true) {
            Place::Trash
        } else if q.visibility.as_deref() == Some("archive") {
            Place::Archive
        } else if q.visibility.as_deref() == Some("locked") {
            Place::Locked
        } else if let Some(id) = &q.album_id {
            Place::Album { id: id.clone(), can_edit: false }
        } else {
            Place::Photos
        }
    }
}

// ---------- What the server is like ----------

#[derive(Clone, Debug)]
pub struct Server {
    pub config: ServerConfig,
    /// Deleted photos go to a trash first.
    pub trash: bool,
    pub ocr: bool,
    /// It can look for photos by what is on them.
    pub smart: bool,
    pub passkeys: bool,
    /// It makes smaller videos while they are asked for.
    pub streams: bool,
}

impl Default for Server {
    fn default() -> Self {
        Self { config: ServerConfig::default(), trash: true, ocr: true, smart: false, passkeys: false, streams: false }
    }
}

thread_local! {
    static SERVER: RefCell<Server> = RefCell::default();
}

/// What was learnt of the server in use (the usual, until it has answered).
pub fn server() -> Server {
    SERVER.with(|s| s.borrow().clone())
}

/// Asks the server in use what it can do.
pub fn learn_server(client: Client) {
    SERVER.with(|s| s.take());
    rt::spawn_local(async move {
        let _ = heard(client, 120).await;
    });
}

async fn heard(client: Client, secs: u64) -> anyhow::Result<()> {
    // (Its version is kept by the client.)
    let ask = async move {
        let _ = client.version().await;
        client.settings(true).await.map(|s| (client.at_least(4, 0), s))
    };
    let (four, now) = rt::run(async move { tokio::time::timeout(std::time::Duration::from_secs(secs), ask).await.unwrap_or_else(|_| Err(anyhow::anyhow!("timed out"))) }).await?;
    let f = now.features;
    SERVER.with(|s| s.replace(Server { config: now.config, trash: f.trash, ocr: f.ocr, smart: f.smart_search, passkeys: now.passkeys && four, streams: f.realtime_transcoding && four }));
    Ok(())
}

/// Before a question about deleting: the server's trash may have been switched off since it was last asked, and then what
/// the question calls the trash is for good. So it is asked again first. Without an answer nothing is asked or deleted.
pub fn with_trash_known(win: &Window, client: &Client, then: impl FnOnce() + 'static) {
    thread_local!(static BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if BUSY.replace(true) {
        return;
    }
    let (at, page, w, c) = (crate::data::lock::locks(), win.nav().visible_page(), win.clone(), client.clone());
    // (No taps in this short while: a swipe to another photo, and the question would be about the one before.)
    w.nav().set_can_target(false);
    rt::spawn_local(async move {
        let r = heard(c, 10).await;
        w.nav().set_can_target(true);
        BUSY.set(false);
        // (Locked or gone to another page meanwhile: the question no longer belongs there.)
        if crate::data::lock::locks() != at || w.nav().visible_page() != page {
            return;
        }
        match r {
            Ok(()) => then(),
            Err(e) => w.toast(&util::humanize(&e)),
        }
    });
}

/// The public address of a shared link: the server's own domain for links if it has one.
pub fn link_url(client: &Client, key: &str, slug: Option<&str>) -> String {
    let own = server().config.external_domain.trim().trim_end_matches('/').to_string();
    let base = if own.is_empty() { client.base.trim_end_matches("/api").to_string() } else { own };
    match slug.filter(|s| !s.is_empty()) {
        Some(s) => format!("{base}/s/{s}"),
        None => format!("{base}/share/{key}"),
    }
}

// ---------- Actions ----------

fn me(win: &Window) -> String {
    win.account().map(|a| a.user_id).unwrap_or_default()
}

pub fn is_mine(win: &Window, a: &Asset) -> bool {
    a.owner.is_empty() || a.owner == me(win)
}

/// The photos on the server that are yours. Others are left as they are, with a message; photos only on
/// this phone have their own actions.
pub fn own(win: &Window, assets: &[Asset]) -> Vec<String> {
    let remote: Vec<&Asset> = assets.iter().filter(|a| a.is_remote()).collect();
    let mine: Vec<String> = remote.iter().filter(|a| is_mine(win, a)).map(|a| a.id.clone()).collect();
    let skipped = remote.len() - mine.len();
    if skipped > 0 {
        win.toast(&f("{a0} belong to someone else and were left as they are", &[("a0", &items(skipped))]));
    }
    if remote.len() < assets.len() && mine.is_empty() {
        win.toast(t("Photos only on this phone need uploading first"));
    }
    mine
}

fn remote_ids(assets: &[Asset]) -> Vec<String> {
    assets.iter().filter(|a| a.is_remote()).map(|a| a.id.clone()).collect()
}

fn phone_files(assets: &[Asset]) -> Vec<PathBuf> {
    assets.iter().filter_map(|a| a.local.as_ref().map(PathBuf::from)).collect()
}

pub fn set_favorite(win: &Window, client: &Client, assets: &[Asset], on: bool) {
    let ids = own(win, assets);
    if ids.is_empty() {
        return;
    }
    let c = client.clone();
    grid::edited(&ids, |a| a.is_favorite = on);
    let (w, back) = (win.clone(), ids.clone());
    rt::spawn_local(async move {
        if let Err(e) = rt::run(async move { c.update_assets(&ids, json!({"isFavorite": on})).await }).await {
            grid::edited(&back, |a| a.is_favorite = !on);
            w.toast(&util::humanize(&e));
        }
        grid::refresh_all();
    });
}

/// The photos that a move to `visibility` really changes, by where they were.
fn changed_by(assets: &[Asset], ids: &[String], visibility: &str) -> Vec<(String, Vec<String>)> {
    let mut v: Vec<(String, Vec<String>)> = vec![];
    for a in assets.iter().filter(|a| ids.contains(&a.id)) {
        let was = if a.visibility.is_empty() { "timeline" } else { &a.visibility };
        match v.iter_mut().find(|x| x.0 == was) {
            _ if was == visibility => {}
            Some(x) => x.1.push(a.id.clone()),
            None => v.push((was.to_string(), vec![a.id.clone()])),
        }
    }
    v
}

type TakeBack = Rc<dyn Fn(&Window, Client)>;

/// A message with "Undo" for what is done now; what was offered before goes. Only for the account it was done with.
fn undo(win: &Window, client: &Client) -> impl Fn(&str, TakeBack) + 'static {
    win.no_undo();
    let (w, c, key) = (win.clone(), client.clone(), win.account().map(|a| a.key()));
    move |text, back| {
        let (w2, c, key) = (w.clone(), c.clone(), key.clone());
        if w.account().map(|a| a.key()) == key {
            w.toast_undo(text, move || {
                if w2.account().map(|a| a.key()) == key {
                    back(&w2, c.clone());
                }
            });
        }
    }
}

/// `visibility`: "timeline", "archive" or "locked". Going into the locked folder, the phone's copies go to the
/// phone's trash and what the app kept of the photos is removed.
pub fn set_visibility(win: &Window, client: &Client, assets: &[Asset], visibility: &'static str, done: String) {
    let ids = own(win, assets);
    if ids.is_empty() {
        return;
    }
    let (c, w, ids2, ids3) = (client.clone(), win.clone(), ids.clone(), ids.clone());
    let locking = visibility == "locked";
    // Photos that were archived already stay archived when this is taken back.
    let before = if visibility == "archive" { changed_by(assets, &ids, visibility) } else { vec![] };
    let undo = undo(win, client);
    sheet::change(
        win,
        async move {
            c.update_assets(&ids2, json!({"visibility": visibility})).await?;
            if !locking {
                return Ok(None);
            }
            let copies: Vec<PathBuf> = crate::backup::phone_copies(&c.owner, &ids2).into_iter().map(|(_, p)| p).collect();
            Ok(Some(crate::backup::remove_copies(&c, copies).await))
        },
        move |copies| {
            grid::removed(&ids);
            if before.is_empty() {
                w.toast(&done);
            } else {
                undo(&done, Rc::new(move |w, c| {
                    let before = before.clone();
                    sheet::change_task(w, t("Moved back to Photos").into(), async move {
                        for (was, ids) in &before {
                            c.update_assets(ids, json!({"visibility": was})).await?;
                        }
                        Ok(())
                    }, grid::refresh_all);
                }));
            }
            if let Some(r) = copies.filter(|r| r.kept > 0) {
                w.toast(&f("{a0} stayed on this phone", &[("a0", &items(r.kept))]));
            }
        },
        move || {
            // Also when the answer was cut off: they may be in there.
            if locking {
                thumbs::forget(&ids3);
                let _ = std::fs::remove_dir_all(shared_dir());
            }
            grid::refresh_all();
        },
    );
}

/// Photos on the server go to Immich's trash, or with `force` they are deleted for good; photos only on this phone always
/// go to the phone's trash. What the question said is what happens: it isn't looked at again here whether the server has a trash.
fn trash(win: &Window, client: &Client, assets: &[Asset], force: bool) {
    let local = phone_files(assets);
    let ids = if local.len() == assets.len() { vec![] } else { own(win, assets) };
    let (c, w, ids2) = (client.clone(), win.clone(), ids.clone());
    let undo = undo(win, client);
    let locals: Vec<(String, PathBuf)> = assets.iter().filter_map(|a| Some((a.id.clone(), PathBuf::from(a.local.as_ref()?)))).collect();
    rt::spawn_local(async move {
        let mut said = None;
        if !ids.is_empty() {
            let done = rt::run(async move { c.delete_assets(&ids2, force).await }).await;
            if force {
                thumbs::forget(&ids);
            }
            match done {
                Ok(()) => {
                    grid::removed(&ids);
                    said = Some(f(if force { "Deleted {a0}" } else { "Moved {a0} to the trash" }, &[("a0", &items(ids.len()))]));
                }
                // The phone's files stay too. Cut off, the server may have done it all the same: ask again.
                Err(e) => {
                    w.toast(&util::humanize(&e));
                    return grid::refresh_all();
                }
            }
        }
        let mut moved = vec![];
        if !locals.is_empty() {
            let files: Vec<PathBuf> = locals.iter().map(|l| l.1.clone()).collect();
            let failed;
            (moved, failed) = rt::run(async move { tokio::task::spawn_blocking(move || crate::backup::trash_local(&files)).await.unwrap_or_default() }).await;
            let gone: Vec<String> = locals.iter().filter(|l| !l.1.exists()).map(|l| l.0.clone()).collect();
            grid::removed(&gone);
            // (Together with the server's there is one message, about all of them.)
            if !moved.is_empty() && (said.is_none() || force) {
                let phone = f("Removed {a0} from this phone", &[("a0", &items(moved.len()))]);
                match &said {
                    Some(_) => w.toast(&phone),
                    None => said = Some(phone),
                }
            }
            if let Some(e) = failed {
                w.toast(&util::humanize(&e));
            }
        }
        // Offered once everything is where it goes.
        if let Some(said) = said {
            if force && !ids.is_empty() {
                w.toast(&said);
            } else {
                undo(&said, Rc::new(move |w, c| back_from_trash(w, c, ids.clone(), moved.clone())));
            }
        }
        grid::refresh_all();
    });
}

/// What a question says before `n` photos are removed from the server for good.
pub fn for_good_words(n: usize) -> (String, String) {
    if n == 1 {
        (t("Delete permanently?").to_string(), t("It'll be removed from the server for good. This can't be undone.").to_string())
    } else {
        (f("Delete {a0} permanently?", &[("a0", &items(n))]), t("They'll be removed from the server for good. This can't be undone.").to_string())
    }
}

/// Moves to the trash, or deletes for good: asks first, and says what goes where. `then` runs once it is
/// decided (not when cancelled).
pub fn ask_trash(win: &Window, client: &Client, assets: Vec<Asset>, for_good: bool, then: impl Fn() + 'static) {
    if for_good || assets.iter().all(|a| !a.is_remote()) {
        return ask_now(win, client, assets, for_good, then);
    }
    let (w, c) = (win.clone(), client.clone());
    with_trash_known(win, client, move || ask_now(&w, &c, assets, false, then));
}

fn ask_now(win: &Window, client: &Client, assets: Vec<Asset>, for_good: bool, then: impl Fn() + 'static) {
    let local = assets.iter().filter(|a| !a.is_remote()).count();
    let only_phone = local == assets.len();
    let s = server();
    let gone = (for_good || !s.trash) && !only_phone;
    let go = {
        let (w, c, assets) = (win.clone(), client.clone(), assets.clone());
        move || {
            trash(&w, &c, &assets, gone);
            then();
        }
    };
    if !gone && !only_phone && !prefs::load().confirm_delete {
        return go();
    }
    let n = items(assets.len());
    let one = assets.len() == 1;
    let (title, body, ok) = if gone {
        let (title, body) = for_good_words(assets.len());
        (title, body, t("Delete"))
    } else if only_phone {
        (
            if one { t("Delete from this phone?").to_string() } else { f("Delete {a0} from this phone?", &[("a0", &n)]) },
            t(if one { "It isn't backed up, so it's gone for good once the phone empties its trash." } else { "They aren't backed up, so this removes them for good once the phone empties its trash." }).to_string(),
            t("Delete"),
        )
    } else {
        let days = [("a0", &s.config.trash_days as &dyn std::fmt::Display)];
        (
            if one { t("Move to the trash?").to_string() } else { f("Move {a0} to the trash?", &[("a0", &n)]) },
            if local > 0 {
                f("You can restore them from the trash in Library for {a0} days. Photos only on this phone go to the phone's trash.", &days)
            } else if one {
                f("You can restore it from the trash in Library for {a0} days.", &days)
            } else {
                f("You can restore them from the trash in Library for {a0} days.", &days)
            },
            t("Move to trash"),
        )
    };
    sheet::confirm(win, &title, &body, ok, true, go);
}

/// What an Undo after the trash did: `back` of `n` photos on the server, `phone` of `files` files on this phone.
fn restored(n: usize, back: usize, phone: usize, files: usize) -> Vec<String> {
    let mut said = vec![];
    if n > 0 {
        said.push(match back {
            0 => t("Not restored: the photos aren't in the trash any more").to_string(),
            _ if n > LOOK_AT => t("Restored").to_string(),
            _ => f("Restored {a0}", &[("a0", &items(back))]),
        });
    }
    // (Said by itself only where the first message doesn't cover it.)
    if phone > 0 && back == 0 {
        said.push(f("Back on this phone: {a0}", &[("a0", &items(phone))]));
    }
    if phone < files {
        said.push(f("Still in this phone's trash: {a0}", &[("a0", &items(files - phone))]));
    }
    said
}

/// More than this many aren't looked at again one by one.
const LOOK_AT: usize = 100;

fn back_from_trash(win: &Window, c: Client, ids: Vec<String>, moved: Vec<crate::backup::Moved>) {
    let (w, n, files) = (win.clone(), ids.len(), moved.len());
    sheet::change(win, async move {
        let phone = tokio::task::spawn_blocking(move || crate::backup::untrash(&moved)).await?;
        if ids.is_empty() {
            return Ok((0, phone));
        }
        c.restore_assets(&ids).await?;
        // The server says yes to photos that are gone as well, when the trash was emptied meanwhile: look at them.
        use futures_util::StreamExt;
        let mut looks = futures_util::stream::iter(ids.into_iter().take(LOOK_AT).map(|id| {
            let c = c.clone();
            async move {
                match c.asset(&id).await {
                    Ok(a) => Ok(!a.is_trashed),
                    Err(e) if e.downcast_ref::<crate::api::ApiError>().is_some_and(|e| matches!(e.status.as_u16(), 400 | 404)) => Ok(false),
                    Err(e) => Err(e),
                }
            }
        }))
        .buffer_unordered(6);
        let mut back = 0;
        while let Some(r) = looks.next().await {
            back += r? as usize;
        }
        Ok((back, phone))
    }, move |(back, phone)| {
        for said in restored(n, back, phone, files) {
            w.toast(&said);
        }
    }, grid::refresh_all);
}

pub fn restore(win: &Window, client: &Client, assets: &[Asset]) {
    let ids = remote_ids(assets);
    let (c, w, ids2) = (client.clone(), win.clone(), ids.clone());
    let done = move |_| {
        grid::removed(&ids);
        w.toast(&f("Restored {a0}", &[("a0", &items(ids.len()))]));
    };
    sheet::change(win, async move { c.restore_assets(&ids2).await }, done, grid::refresh_all);
}

/// Removes the phone's copy of photos that are backed up. Each file is compared with the server first.
pub fn delete_from_phone(win: &Window, client: &Client, assets: &[Asset]) {
    let files: Vec<PathBuf> = crate::backup::phone_copies(&client.owner, &remote_ids(assets)).into_iter().map(|(_, p)| p).collect();
    if files.is_empty() {
        return win.toast(t("These aren't backed up from this phone"));
    }
    let (c, w) = (client.clone(), win.clone());
    rt::spawn_local(async move {
        let r = rt::run(async move { crate::backup::remove_copies(&c, files).await }).await;
        if !r.files.is_empty() {
            w.toast(&f("Removed {a0} from this phone", &[("a0", &items(r.files.len()))]));
        }
        if r.kept > 0 {
            w.toast(&f("{a0} stayed on this phone", &[("a0", &items(r.kept))]));
        }
        if let Some(e) = r.error {
            w.toast(&util::humanize(&e));
        }
        grid::refresh_all();
    });
}

/// Uploads photos that are only on this phone, into an album if given.
pub fn upload(win: &Window, client: &Client, assets: &[Asset], album: Option<(String, String)>) {
    let files = phone_files(assets);
    if files.is_empty() {
        return;
    }
    let n = items(files.len());
    win.toast(&match &album {
        Some((_, name)) => f("Uploading {a0} to {a1}", &[("a0", &n), ("a1", name)]),
        None => f("Uploading {a0}", &[("a0", &n)]),
    });
    let (c, w, owner) = (client.clone(), win.clone(), client.owner.clone());
    rt::spawn_local(async move {
        let (done, failed) = rt::run(async move {
            let (ids, mut failed) = crate::backup::upload_picked(&c, files).await;
            if let (Some((album, _)), false) = (&album, ids.is_empty()) {
                match c.add_to_album(album, &ids).await {
                    Ok(r) if refused(&r) == 0 => {}
                    Ok(r) => failed = Some(crate::api::Said(not_added(refused(&r))).into()),
                    Err(e) => failed = Some(e),
                }
            }
            (ids.len(), failed)
        })
        .await;
        if done > 0 {
            w.toast(&f("{a0} backed up", &[("a0", &items(done))]));
        }
        if let Some(e) = failed {
            w.toast(&util::humanize(&e));
        }
        grid::refresh_all();
        crate::ui::library::reload_albums();
        // (What failed in a backup may be there now.)
        crate::backup::look_again(&owner);
    });
}

/// Photos on the server are added; photos only on this phone are uploaded straight into the album.
pub fn add_to_album(win: &Window, client: &Client, album: String, name: String, assets: Vec<Asset>) {
    let remote = remote_ids(&assets);
    upload(win, client, &assets, Some((album.clone(), name.clone())));
    if remote.is_empty() {
        return;
    }
    let (c, w) = (client.clone(), win.clone());
    let again = || {
        grid::refresh_all();
        crate::ui::library::reload_albums();
    };
    sheet::change(win, async move { c.add_to_album(&album, &remote).await }, move |r| {
        let added = r.iter().filter(|r| r.success).count();
        if refused(&r) > 0 {
            w.toast(&not_added(refused(&r)));
            if added == 0 {
                return;
            }
        }
        w.toast(&if added == 0 { f("Already in {a0}", &[("a0", &name)]) } else { f("Added {a0} to {a1}", &[("a0", &items(added)), ("a1", &name)]) });
    }, again);
}

/// How many the server didn't add, other than for being in the album already.
fn refused(r: &[crate::api::models::BulkIdResult]) -> usize {
    r.iter().filter(|r| !r.success && r.error.as_deref() != Some("duplicate")).count()
}

pub(crate) fn not_added(n: usize) -> String {
    f("{a0} couldn't be added to the album", &[("a0", &items(n))])
}

pub fn remove_from_album(win: &Window, client: &Client, album: String, assets: &[Asset]) {
    let ids = remote_ids(assets);
    let (c, w) = (client.clone(), win.clone());
    let again = || {
        grid::refresh_all();
        crate::ui::library::reload_albums();
    };
    sheet::change(win, async move { c.remove_from_album(&album, &ids).await }, move |r| {
        // The server says per photo whether it took it out (not when it is someone else's and you may not).
        let gone: Vec<String> = r.iter().filter(|r| r.success).map(|r| r.id.clone()).collect();
        if gone.len() < r.len() || gone.is_empty() {
            w.toast(&f("{a0} couldn't be removed from the album", &[("a0", &items((r.len() - gone.len()).max(1)))]));
        }
        if !gone.is_empty() {
            w.toast(t("Removed from the album"));
        }
    }, again);
}

/// Saves the originals to Pictures/ImmichCtrl. Each is compared with the server's checksum.
pub fn save_to_phone(win: &Window, client: &Client, assets: &[Asset]) {
    let ids = remote_ids(assets);
    if ids.is_empty() {
        return;
    }
    win.toast(&f("Saving {a0} to Pictures/ImmichCtrl…", &[("a0", &items(ids.len()))]));
    let (c, w) = (client.clone(), win.clone());
    rt::spawn_local(async move {
        let (n, failed) = rt::run(async move {
            let (mut n, mut failed) = (0, None);
            for id in ids {
                match save_one(&c, &id).await {
                    Ok(()) => n += 1,
                    Err(e) => failed = Some(e),
                }
            }
            (n, failed)
        })
        .await;
        w.toast(&if n == 0 { t("Couldn't save to the phone").to_string() } else { f("Saved {a0} to Pictures/ImmichCtrl", &[("a0", &items(n))]) });
        if let Some(e) = failed {
            w.toast(&util::humanize(&e));
        }
    });
}

async fn save_one(c: &Client, id: &str) -> anyhow::Result<()> {
    use crate::data::files;
    let d = c.asset(id).await?;
    let dir = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Pictures).unwrap_or_else(|| gtk::glib::home_dir().join("Pictures")).join("ImmichCtrl");
    tokio::fs::create_dir_all(&dir).await?;
    let ext = if d.kind == "VIDEO" { "mp4" } else { "jpg" };
    let dest = files::free_path(&dir, &files::safe_name(&d.original_file_name, &format!("{id}.{ext}")));
    c.download(&format!("/assets/{id}/original"), &dest).await?;
    let (p, sum, id, owner) = (dest.clone(), d.checksum.clone(), id.to_string(), c.owner.clone());
    if tokio::task::spawn_blocking(move || crate::backup::saved_from_server(&owner, &p, &sum, &id)).await?? {
        return Ok(());
    }
    // Not what the server has: half a file is worse than none.
    let _ = tokio::fs::remove_file(&dest).await;
    Err(crate::api::Said::t("The file didn't arrive whole. Try again.").into())
}

/// Groups photos; the first one shows on top.
fn stack(win: &Window, client: &Client, assets: &[Asset]) {
    let ids = own(win, assets);
    if ids.len() < 2 {
        return win.toast(t("Pick at least two of your photos to stack"));
    }
    let c = client.clone();
    sheet::task(win, f("Stacked {a0}", &[("a0", &plural("{a0} photo", "{a0} photos", ids.len()))]), async move { c.create_stack(&ids).await.map(|_| ()) }, grid::refresh_all);
}

pub fn set_date(win: &Window, client: &Client, assets: Vec<Asset>, then: impl Fn() + 'static) {
    let ids = own(win, &assets);
    if ids.is_empty() {
        return;
    }
    let first = assets.first().map(|a| a.created.clone()).unwrap_or_default();
    viewer_extra::change_date(win, client.clone(), ids, &first, move || {
        grid::refresh_all();
        then();
    });
}

pub fn set_location(win: &Window, client: &Client, assets: Vec<Asset>, then: impl Fn() + 'static) {
    let ids = own(win, &assets);
    if ids.is_empty() {
        return;
    }
    viewer_extra::change_location(win, client.clone(), ids, move || {
        grid::refresh_all();
        then();
    });
}

/// Where copies for other apps are made (emptied when a new share starts).
pub fn shared_dir() -> PathBuf {
    gtk::glib::user_cache_dir().join("immichctrl").join("shared")
}

// ---------- Album picker ----------

/// Pick an album you can add to, or make a new one.
pub fn pick_album(win: &Window, client: &Client, assets: Vec<Asset>, done: impl Fn() + 'static) {
    let done = Rc::new(done);
    let lb = sheet::list();
    let d = sheet::open(win, t("Add to album"), &sheet::scrolling(&lb), 480);
    let new = sheet::row("list-add-symbolic", t("New album"));
    lb.append(&new);
    {
        let (w, c, assets, done, d) = (win.clone(), client.clone(), assets.clone(), done.clone(), d.downgrade());
        new.connect_activated(move |_| {
            let (w2, c, assets, done, d) = (w.clone(), c.clone(), assets.clone(), done.clone(), d.clone());
            sheet::ask_text(&w, t("New album"), t("Album name"), "", t("Create"), false, move |name| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
                let (c2, c3, n2, w3) = (c.clone(), c.clone(), name.clone(), w2.clone());
                let (remote, local): (Vec<Asset>, Vec<Asset>) = assets.iter().cloned().partition(|a| a.is_remote());
                sheet::run(&w2, async move { c2.create_album(&n2, &remote_ids(&remote)).await }, move |a| {
                    w3.toast(&f("Created {a0}", &[("a0", &name)]));
                    upload(&w3, &c3, &local, Some((a.id, name)));
                    grid::refresh_all();
                    crate::ui::library::reload_albums();
                });
                done();
            });
        });
    }
    let spin = adw::Spinner::builder().height_request(32).margin_top(16).margin_bottom(16).build();
    lb.append(&spin);
    let (w, c, me) = (win.clone(), client.clone(), me(win));
    let c2 = client.clone();
    rt::spawn_local(async move {
        let r = rt::run(async move { c2.albums(None).await }).await;
        if let Some(r) = spin.parent() {
            lb.remove(&r);
        }
        let mut albums: Vec<Album> = match r {
            Ok(a) => a.into_iter().filter(|a| a.can_edit(&me)).collect(),
            Err(e) => return lb.append(&adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&util::humanize(&e))).build()),
        };
        crate::ui::library::sort_albums(&mut albums, "activity");
        for a in albums {
            let name = if a.album_name.trim().is_empty() { t("Untitled").to_string() } else { a.album_name.clone() };
            let n = items(a.asset_count);
            let r = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&name)).subtitle(if a.shared { f("{a0}  ·  Shared", &[("a0", &n)]) } else { n }).activatable(true).build();
            r.add_prefix(&util::thumb(&c, a.album_thumbnail_asset_id.as_deref(), 48));
            let (w, c, assets, done, d) = (w.clone(), c.clone(), assets.clone(), done.clone(), d.downgrade());
            r.connect_activated(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
                add_to_album(&w, &c, a.id.clone(), name.clone(), assets.clone());
                done();
            });
            lb.append(&r);
        }
    });
}

// ---------- The selection bar ----------

/// Shows the bar with what can be done over the bottom of `g` while photos are selected in it, and the
/// slideshow button in its header.
pub fn attach(win: &Window, client: &Client, g: &Rc<grid::Grid>, header: &adw::HeaderBar) {
    let slideshow = gtk::Button::builder().icon_name("media-playback-start-symbolic").tooltip_text(t("Slideshow")).css_classes(["flat"]).build();
    {
        let (win, client, g) = (win.clone(), client.clone(), g.clone());
        slideshow.connect_clicked(move |_| viewer_extra::slideshow(&win, client.clone(), g.loaded(), 0));
    }
    header.pack_end(&slideshow);
    attach_bar(win, client, g);
}

/// Only the bar.
pub fn attach_bar(win: &Window, client: &Client, g: &Rc<grid::Grid>) {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("select-bar");
    let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text(t("Clear selection")).css_classes(["flat", "circular"]).build();
    {
        let g = g.clone();
        close.connect_clicked(move |_| g.clear_selection());
    }
    let count = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["heading"]).build();
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    for w in [close.upcast_ref::<gtk::Widget>(), count.upcast_ref(), buttons.upcast_ref()] {
        bar.append(w);
    }
    let blur = crate::ui::blurbar::BlurBar::new(&bar, &g.photos(), 28.0, false);
    g.photos().add_css_class("ctrl-blur-source");
    blur.set_valign(gtk::Align::End);
    blur.set_visible(false);
    g.float(&blur);
    let (win, client, weak) = (win.clone(), client.clone(), Rc::downgrade(g));
    let shown: std::cell::Cell<Option<(bool, bool, bool)>> = Default::default();
    g.on_selection(move |n| {
        let on = n > 0;
        blur.set_visible(on);
        if blur.ancestor(adw::NavigationPage::static_type()).and_downcast::<adw::NavigationPage>().and_then(|p| p.tag()).as_deref() == Some("home") {
            crate::ui::home::hide_tabs(on);
        }
        let Some(g) = weak.upgrade().filter(|_| on) else { return };
        count.set_label(&f("{a0} selected", &[("a0", &n)]));
        let (local, remote, fav) = {
            let s = g.selection.borrow();
            (s.iter().any(|a| !a.is_remote()), s.iter().any(|a| a.is_remote()), s.iter().all(|a| a.is_favorite))
        };
        // The buttons only change with what is selected.
        if shown.replace(Some((local, remote, fav))) == Some((local, remote, fav)) && buttons.first_child().is_some() {
            return;
        }
        while let Some(c) = buttons.first_child() {
            buttons.remove(&c);
        }
        let add = |icon: &str, tip: &str, run: Box<dyn Fn(Vec<Asset>)>| {
            let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat", "circular"]).build();
            let g = g.clone();
            b.connect_clicked(move |_| {
                // Copied first: what runs may clear the selection.
                let chosen = g.selection.borrow().clone();
                run(chosen);
            });
            buttons.append(&b);
        };
        // Does it, and ends the selection.
        let act = |run: fn(&Window, &Client, &[Asset])| -> Box<dyn Fn(Vec<Asset>)> {
            let (w, c, g) = (win.clone(), client.clone(), g.clone());
            Box::new(move |a| {
                run(&w, &c, &a);
                g.clear_selection();
            })
        };
        let bin = |for_good: bool| -> Box<dyn Fn(Vec<Asset>)> {
            let (w, c, g) = (win.clone(), client.clone(), g.clone());
            Box::new(move |a| {
                let g = g.clone();
                ask_trash(&w, &c, a, for_good, move || g.clear_selection());
            })
        };
        match g.place() {
            Place::Trash => {
                add("edit-undo-symbolic", t("Restore"), act(restore));
                add("user-trash-full-symbolic", t("Delete"), bin(true));
            }
            Place::Locked => {
                add("changes-allow-symbolic", t("Unlock"), act(|w, c, a| set_visibility(w, c, a, "timeline", t("Moved out of the locked folder").into())));
                add("folder-download-symbolic", t("Save"), act(save_to_phone));
                add("user-trash-symbolic", t("Delete"), bin(false));
            }
            place => {
                if local {
                    add("cloud-upload-symbolic", t("Upload"), act(|w, c, a| upload(w, c, a, None)));
                }
                {
                    let (w, c, g2) = (win.clone(), client.clone(), g.clone());
                    add("send-to-symbolic", t("Share"), Box::new(move |a| {
                        let g = g2.clone();
                        viewer_extra::share(&w, c.clone(), a, move || g.clear_selection());
                    }));
                }
                if remote {
                    if fav {
                        add("emblem-favorite-symbolic", t("Unfavourite"), act(|w, c, a| set_favorite(w, c, a, false)));
                    } else {
                        add("heart-outline-symbolic", t("Favourite"), act(|w, c, a| set_favorite(w, c, a, true)));
                    }
                }
                {
                    let (w, c, g2) = (win.clone(), client.clone(), g.clone());
                    add("list-add-symbolic", t("Add to album"), Box::new(move |a| {
                        let g = g2.clone();
                        pick_album(&w, &c, a, move || g.clear_selection());
                    }));
                }
                add("user-trash-symbolic", t("Delete"), bin(false));
                if remote {
                    let (w, c, g2) = (win.clone(), client.clone(), g.clone());
                    add("view-more-symbolic", t("More"), Box::new(move |a| more(&w, &c, &g2, &place, a)));
                }
            }
        }
    });
}

/// The rest of what can be done with a selection.
fn more(win: &Window, client: &Client, g: &Rc<grid::Grid>, place: &Place, assets: Vec<Asset>) {
    let assets = Rc::new(assets);
    // Does it with the selection, and ends that.
    let act = |run: Box<dyn Fn(&Window, &Client, &[Asset])>| {
        let (w, c, g, a) = (win.clone(), client.clone(), g.clone(), assets.clone());
        move || {
            run(&w, &c, &a);
            g.clear_selection();
        }
    };
    // The same, for what asks something first: the selection ends when it is answered.
    let ask = |run: Box<dyn Fn(&Window, &Client, Vec<Asset>, Box<dyn Fn()>)>| {
        let (w, c, g, a) = (win.clone(), client.clone(), g.clone(), assets.clone());
        move || {
            let g = g.clone();
            run(&w, &c, a.to_vec(), Box::new(move || g.clear_selection()));
        }
    };
    let n = items(assets.len());
    let mut v = vec![];
    if *place == Place::Archive {
        v.push(item("package-x-generic-symbolic", t("Unarchive"), act(Box::new(|w, c, a| set_visibility(w, c, a, "timeline", t("Moved back to Photos").into())))));
    } else {
        // (Photos only on this phone, and those of others, stay where they are.)
        let said = f("Archived {a0}", &[("a0", &items(assets.iter().filter(|a| a.is_remote() && is_mine(win, a)).count()))]);
        v.push(item("package-x-generic-symbolic", t("Archive"), act(Box::new(move |w, c, a| set_visibility(w, c, a, "archive", said.clone())))));
    }
    v.push(item("folder-download-symbolic", t("Save to phone"), act(Box::new(save_to_phone))));
    v.push(item("insert-link-symbolic", t("Share a link"), ask(Box::new(|w, c, a, done| viewer_extra::shared_link_dialog(w, c.clone(), None, Some(remote_ids(&a)), done)))));
    v.push(item("tag-symbolic", t("Tags"), ask(Box::new(|w, c, a, done| crate::ui::tags::edit(w, c, &a, done)))));
    v.push(item("view-paged-symbolic", t("Stack"), act(Box::new(stack))));
    v.push(item("x-office-calendar-symbolic", t("Change date and time"), ask(Box::new(|w, c, a, done| set_date(w, c, a, done)))));
    v.push(item("mark-location-symbolic", t("Change location"), ask(Box::new(|w, c, a, done| set_location(w, c, a, done)))));
    v.push(item("system-lock-screen-symbolic", t("Move to locked folder"), act(Box::new(|w, c, a| set_visibility(w, c, a, "locked", t("Moved to the locked folder").into())))));
    if !crate::backup::phone_copies(&client.owner, &remote_ids(&assets)).is_empty() {
        v.push(item("phone-symbolic", t("Delete from this phone only"), act(Box::new(delete_from_phone))));
    }
    if let Place::Album { id, can_edit: true } = place {
        let id = id.clone();
        v.push(item("list-remove-symbolic", t("Remove from album"), act(Box::new(move |w, c, a| remove_from_album(w, c, id.clone(), a)))));
    }
    v.push(danger("user-trash-full-symbolic", t("Delete permanently"), ask(Box::new(|w, c, a, done| ask_trash(w, c, a, true, done)))));
    sheet::actions(win, &f("{a0} selected", &[("a0", &n)]), v);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_undo_says_what_came_back_where() {
        let gone = "Not restored: the photos aren't in the trash any more";
        for ((n, back, phone, files), want) in [
            ((3, 3, 0, 0), vec!["Restored 3 items"]),
            ((3, 2, 2, 2), vec!["Restored 2 items"]),
            // Gone at the server, the phone's copies are back: both are said.
            ((2, 0, 2, 2), vec![gone, "Back on this phone: 2 items"]),
            ((2, 0, 1, 2), vec![gone, "Back on this phone: 1 item", "Still in this phone's trash: 1 item"]),
            ((2, 0, 0, 0), vec![gone]),
            ((2, 2, 0, 2), vec!["Restored 2 items", "Still in this phone's trash: 2 items"]),
            // Only on the phone.
            ((0, 0, 1, 1), vec!["Back on this phone: 1 item"]),
            ((0, 0, 0, 1), vec!["Still in this phone's trash: 1 item"]),
            ((LOOK_AT + 1, LOOK_AT, 0, 0), vec!["Restored"]),
        ] {
            assert_eq!(restored(n, back, phone, files), want, "{n} {back} {phone} {files}");
        }
    }

    #[test]
    fn only_what_changed_goes_back() {
        let a = |id: &str, v: &str| Asset { id: id.into(), visibility: v.into(), ..Default::default() };
        let all = [a("1", "timeline"), a("2", "archive"), a("3", ""), a("4", "timeline"), a("5", "hidden")];
        let ids: Vec<String> = ["1", "2", "3", "5"].map(String::from).into();
        assert_eq!(changed_by(&all, &ids, "archive"), [("timeline".to_string(), vec!["1".to_string(), "3".to_string()]), ("hidden".to_string(), vec!["5".to_string()])]);
    }
}
