// SPDX-License-Identifier: GPL-3.0-only
//! Cuts a piece out of a video without decoding it: no quality is lost, and it begins at the last whole picture
//! (key frame) before the chosen start. The new file has another name until it is whole, and never takes the place
//! of one that is there.

use crate::api::Said;
use anyhow::{Result, bail};
use gst::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

/// What is being written now: quitting takes it away.
static OPEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static QUIT: AtomicBool = AtomicBool::new(false);
const UNFINISHED: &str = ".unfinished-trim";
/// Longest time in which nothing at all moves.
const STALL: Duration = Duration::from_secs(60);

/// How far past the end it is read, in seconds: pictures aren't stored in the order they are shown in.
const AHEAD: f64 = 2.0;

/// Why a video can't be cut at all.
const SOUND: &str = "This video's sound can't be put into an MP4, so the video can't be trimmed here. Nothing was saved.";
const KIND: &str = "Videos of this kind can't be trimmed here. Nothing was saved.";

/// A file or folder that goes when this does.
pub struct Passing(PathBuf);
impl Passing {
    fn new(p: PathBuf) -> Self {
        OPEN.lock().unwrap_or_else(|e| e.into_inner()).push(p.clone());
        Self(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Passing {
    fn drop(&mut self) {
        remove(&self.0);
        OPEN.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != self.0);
    }
}

fn remove(p: &Path) {
    let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
}

fn number() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// A folder of its own for one job: the same video can be trimmed twice at a time.
pub fn folder() -> std::io::Result<Passing> {
    let d = root().join(number());
    std::fs::create_dir_all(&d)?;
    Ok(Passing::new(d))
}

fn root() -> PathBuf {
    gtk::glib::user_cache_dir().join("immichctrl").join("trim")
}

/// At the start: what an ImmichCtrl that was ended in the middle left in its cache.
pub fn clear() {
    let _ = std::fs::remove_dir_all(root());
}

/// ImmichCtrl quits: a trim that still runs leaves nothing.
pub fn quit() {
    QUIT.store(true, Ordering::SeqCst);
    for p in OPEN.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        remove(p);
    }
}

/// Cuts `src` to [start, end] seconds into `dir/name` (or "name (2)" …). `taken` is when `src` began: the new file
/// gets the time its own first picture was taken. Returns the file and that picture's place in `src` in seconds.
pub fn cut(src: &Path, work: &Path, dir: &Path, name: &str, start: f64, end: f64, taken: SystemTime) -> Result<(PathBuf, f64)> {
    let not_saved = |e: std::io::Error| match crate::plain::known(&e.to_string()) {
        Some(why) => Said(crate::i18n::f("The trimmed video wasn't saved: {a0}", &[("a0", &why)])),
        None => Said::t("The video couldn't be trimmed. Nothing was saved."),
    };
    std::fs::create_dir_all(dir).map_err(not_saved)?;
    leftovers(dir);
    let short: String = name.chars().take(50).collect();
    let part = Passing::new(dir.join(format!(".{short}.{}{UNFINISHED}", number())));
    std::fs::File::create_new(part.path()).map_err(not_saved)?;
    let began = match remux(src, part.path(), &work.join("faststart"), start, end) {
        Ok(b) => b,
        // (The muxer doesn't say why it couldn't write.)
        Err(_) if full(dir) || full(work) => return Err(not_saved(std::io::Error::from_raw_os_error(28)).into()),
        Err(e) => return Err(e),
    };
    let done = || -> std::io::Result<PathBuf> {
        let f = std::fs::File::options().write(true).open(part.path())?;
        f.set_modified(taken + Duration::from_secs_f64(began))?;
        f.sync_all()?;
        loop {
            let to = crate::data::files::free_path(dir, name);
            // An empty file of our own keeps the name, then the whole one takes its place.
            match std::fs::File::create_new(&to) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                r => r?,
            };
            if let Err(e) = std::fs::rename(part.path(), &to) {
                let _ = std::fs::remove_file(&to);
                return Err(e);
            }
            return Ok(to);
        }
    };
    Ok((done().map_err(not_saved)?, began))
}

/// Of a trim that was ended in the middle (only names this file gives).
fn leftovers(dir: &Path) {
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name();
        let ours = name.to_str().is_some_and(|n| n.starts_with('.') && n.ends_with(UNFINISHED));
        if ours && f.file_type().is_ok_and(|t| t.is_file()) && !open.contains(&f.path()) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

fn full(dir: &Path) -> bool {
    use gtk::gio::prelude::*;
    const FREE: &str = "filesystem::free";
    let info = gtk::gio::File::for_path(dir).query_filesystem_info(FREE, gtk::gio::Cancellable::NONE);
    info.is_ok_and(|i| i.has_attribute(FREE) && i.attribute_uint64(FREE) < 1 << 20)
}

/// Stops the pipeline however the cut ends.
struct Running(gst::Pipeline);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

struct Stream {
    pad: gst::Pad,
    held: gst::PadProbeId,
}

fn remux(src: &Path, out: &Path, faststart: &Path, start: f64, end: f64) -> Result<f64> {
    let failed = |why: &str| {
        tracing::warn!("trim: {why}");
        Said::t("The video couldn't be trimmed. Nothing was saved.")
    };
    gst::init()?;
    let run = Running(gst::Pipeline::new());
    let pipeline = &run.0;
    let filesrc = gst::ElementFactory::make("filesrc").property("location", src.to_string_lossy().to_string()).build()?;
    let parse = gst::ElementFactory::make("parsebin").build()?;
    // (Its helper file goes beside the download: /tmp may be memory.)
    let mux = gst::ElementFactory::make("mp4mux").property("faststart", true).property("faststart-file", faststart.to_string_lossy().to_string()).build()?;
    let sink = gst::ElementFactory::make("filesink").property("location", out.to_string_lossy().to_string()).build()?;
    pipeline.add_many([&filesrc, &parse, &mux, &sink])?;
    filesrc.link(&parse)?;
    mux.link(&sink)?;

    // Picture and sound are held behind a queue each until the piece is chosen: the muxer can't take a jump.
    let streams: Arc<Mutex<Vec<Stream>>> = Arc::default();
    let (tell, held) = mpsc::channel();
    let (to, weak) = (streams.clone(), pipeline.downgrade());
    parse.connect_pad_added(move |_, pad| {
        let Some(pipeline) = weak.upgrade() else { return };
        if !["video/", "audio/"].iter().any(|k| kind(pad).starts_with(k)) {
            return;
        }
        let queue = gst::ElementFactory::make("queue").property("max-size-time", 0u64).property("max-size-buffers", 0u32).property("max-size-bytes", 64u32 << 20).build();
        let Ok(queue) = queue else { return };
        if pipeline.add(&queue).is_err() || queue.sync_state_with_parent().is_err() {
            return;
        }
        let (Some(first), Some(last)) = (queue.static_pad("sink"), queue.static_pad("src")) else { return };
        if pad.link(&first).is_err() {
            return;
        }
        let tell = tell.clone();
        let held = last.add_probe(gst::PadProbeType::BLOCK_DOWNSTREAM, move |_, _| {
            let _ = tell.send(());
            gst::PadProbeReturn::Ok
        });
        if let Some(held) = held {
            to.lock().unwrap_or_else(|e| e.into_inner()).push(Stream { pad: last, held });
        }
    });
    let bus = pipeline.bus().ok_or_else(|| failed("no bus"))?;
    let look = |wait: u64| -> Result<bool, String> {
        match bus.timed_pop_filtered(gst::ClockTime::from_mseconds(wait), &[gst::MessageType::Error, gst::MessageType::Eos]) {
            Some(m) => match m.view() {
                gst::MessageView::Error(e) => Err(format!("{} ({:?})", e.error(), e.debug())),
                _ => Ok(true),
            },
            None => Ok(false),
        }
    };
    let unread = |why: &str| {
        tracing::warn!("trim: {why}");
        Said::t("The video couldn't be read")
    };
    let _ = pipeline.set_state(gst::State::Paused);
    // (All streams are there before the first of them flows.)
    let began = Instant::now();
    while held.try_recv().is_err() {
        look(20).map_err(|e| unread(&e))?;
        if began.elapsed() > Duration::from_secs(20) {
            bail!(unread("no streams"));
        }
    }
    let streams = std::mem::take(&mut *streams.lock().unwrap_or_else(|e| e.into_inner()));
    let Some(lead) = streams.iter().find(|s| kind(&s.pad).starts_with("video/")) else { bail!(unread("no picture")) };
    let at = |s: f64| gst::ClockTime::from_nseconds((s.max(0.0) * 1e9) as u64);
    // (A start right on a key frame falls into the sound packet before it, and that would go back one key frame more.)
    let from = at(start.max(0.0) + 0.03);
    let jump = gst::event::Seek::new(1.0, gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::SeekType::Set, from, gst::SeekType::Set, at(end + AHEAD));
    if !lead.pad.send_event(jump) {
        bail!(failed("can't seek"));
    }
    let decoded = decoding_times(src, from, at(end + AHEAD), at(end))?;
    let first = Arc::new(Mutex::new(None));
    let moved = Arc::new(AtomicU64::new(0));
    // A picture that doesn't say when it is shown (AVI): the muxer stops at it.
    let unmarked = Arc::new(AtomicBool::new(false));
    for s in &streams {
        let (first, moved, is_lead) = (first.clone(), moved.clone(), s.pad == lead.pad);
        let (mut piece, picture, end) = (Piece::default(), kind(&s.pad).starts_with("video/"), at(end));
        let piece = Mutex::new(move |t| piece.takes(t, picture, end));
        let (decoded, unmarked) = (if is_lead { decoded.clone() } else { None }, unmarked.clone());
        s.pad.add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
            let Some(b) = info.buffer_mut() else { return gst::PadProbeReturn::Ok };
            moved.fetch_add(1, Ordering::Relaxed);
            if picture && b.pts().is_none() {
                unmarked.store(true, Ordering::Relaxed);
            }
            if let (Some(all), Some(t)) = (&decoded, b.pts()) {
                b.make_mut().set_dts(all.get(&t).copied());
            }
            if let Some(t) = b.pts().map(|t| shown(pad, t)) {
                if !(piece.lock().unwrap_or_else(|e| e.into_inner()))(t) {
                    return gst::PadProbeReturn::Drop;
                }
                if is_lead {
                    first.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(t);
                }
            }
            gst::PadProbeReturn::Ok
        });
        // The form the decoder of this phone would like isn't always the one an MP4 holds: the parser turns it.
        let caps = s.pad.current_caps().unwrap_or_else(|| s.pad.query_caps(None));
        let mut from = s.pad.clone();
        if let Some(turn) = parser(&caps).and_then(|n| gst::ElementFactory::make(n).build().ok()) {
            pipeline.add(&turn)?;
            turn.sync_state_with_parent()?;
            let (Some(first), Some(last)) = (turn.static_pad("sink"), turn.static_pad("src")) else { bail!(failed("no pads")) };
            from.link(&first).map_err(|e| failed(&format!("{caps} {e}")))?;
            from = last;
        }
        // (A sound the new file can't hold isn't left out in silence.)
        let (template, why) = if kind(&s.pad).starts_with("video/") { ("video_%u", KIND) } else { ("audio_%u", SOUND) };
        let to = mux.request_pad_simple(template).ok_or_else(|| failed("no pad"))?;
        from.link(&to).map_err(|e| {
            tracing::warn!("trim: {caps} {e}");
            Said::t(why)
        })?;
    }
    for s in streams {
        s.pad.remove_probe(s.held);
    }
    let _ = pipeline.set_state(gst::State::Playing);
    let (mut last, mut since) = ((0, 0, 0), Instant::now());
    let broke = |e: String| {
        let said = failed(&e);
        if unmarked.load(Ordering::Relaxed) { Said::t(KIND) } else { said }
    };
    while !look(500).map_err(broke)? {
        let size = |p: &Path| p.metadata().map_or(0, |m| m.len());
        let now = (moved.load(Ordering::Relaxed), size(out), size(faststart));
        if now != last {
            (last, since) = (now, Instant::now());
        }
        if QUIT.load(Ordering::SeqCst) || since.elapsed() > STALL {
            bail!(failed("stopped"));
        }
    }
    // (Closes the file.)
    drop(run);
    let first = *first.lock().unwrap_or_else(|e| e.into_inner());
    match first {
        Some(t) if out.metadata().is_ok_and(|m| m.len() > 0) => Ok(t.nseconds() as f64 / 1e9),
        _ => bail!(failed("empty")),
    }
}

/// An MKV only says when a picture is shown, not when it is decoded, and the muxer would then take the order of storing
/// for the order in time: the piece ran for twice its length. This goes through the piece once before and gives the
/// time to decode each picture by the time it is shown; None where the film says it itself.
fn decoding_times(src: &Path, from: gst::ClockTime, to: gst::ClockTime, end: gst::ClockTime) -> Result<Option<Arc<HashMap<gst::ClockTime, gst::ClockTime>>>> {
    let run = Running(gst::Pipeline::new());
    let filesrc = gst::ElementFactory::make("filesrc").property("location", src.to_string_lossy().to_string()).build()?;
    let parse = gst::ElementFactory::make("parsebin").build()?;
    let sink = gst::ElementFactory::make("fakesink").property("sync", false).build()?;
    run.0.add_many([&filesrc, &parse, &sink])?;
    filesrc.link(&parse)?;
    let Some(into) = sink.static_pad("sink") else { return Ok(None) };
    let weak = into.downgrade();
    parse.connect_pad_added(move |_, pad| {
        let to = weak.upgrade().filter(|to| kind(pad).starts_with("video/") && !to.is_linked());
        if to.is_none_or(|to| pad.link(&to).is_err()) {
            pad.add_probe(gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST, |_, _| gst::PadProbeReturn::Drop);
        }
    });
    let unread = |why: &str| {
        tracing::warn!("trim: {why}");
        Said::t("The video couldn't be read")
    };
    let _ = run.0.set_state(gst::State::Paused);
    let first = match run.0.state(gst::ClockTime::from_seconds(20)).0 {
        Ok(gst::StateChangeSuccess::Success) => sink.property::<Option<gst::Sample>>("last-sample"),
        _ => bail!(unread("not opened for its times")),
    };
    match first.as_ref().and_then(|s| s.buffer()).map(|b| (b.pts(), b.dts())) {
        Some((Some(_), None)) => {}
        Some((None, _)) => bail!(Said::t(KIND)),
        _ => return Ok(None),
    }
    let kept = Arc::new(Mutex::new((Piece::default(), vec![])));
    let list = kept.clone();
    into.add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
        if let Some(t) = info.buffer().and_then(|b| b.pts()) {
            let (piece, all) = &mut *list.lock().unwrap_or_else(|e| e.into_inner());
            if piece.takes(shown(pad, t), true, end) {
                all.push(t);
            }
        }
        gst::PadProbeReturn::Ok
    });
    if run.0.seek(1.0, gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::SeekType::Set, from, gst::SeekType::Set, to).is_err() {
        bail!(unread("can't seek for its times"));
    }
    let _ = run.0.set_state(gst::State::Playing);
    let Some(bus) = run.0.bus() else { return Ok(None) };
    let (mut last, mut since) = (0, Instant::now());
    loop {
        match bus.timed_pop_filtered(gst::ClockTime::from_mseconds(200), &[gst::MessageType::Error, gst::MessageType::Eos]) {
            Some(m) if m.type_() == gst::MessageType::Eos => break,
            Some(_) => bail!(unread("its times can't be read")),
            None => {}
        }
        let now = kept.lock().unwrap_or_else(|e| e.into_inner()).1.len();
        if now != last {
            (last, since) = (now, Instant::now());
        }
        if QUIT.load(Ordering::SeqCst) || since.elapsed() > STALL {
            bail!(unread("stopped"));
        }
    }
    let all = std::mem::take(&mut kept.lock().unwrap_or_else(|e| e.into_inner()).1);
    Ok(Some(Arc::new(in_time(&all))))
}

/// When to decode each picture, from when they are shown, in the order they are stored in: in even steps, always
/// rising, and no picture later than it is shown.
fn in_time(shown: &[gst::ClockTime]) -> HashMap<gst::ClockTime, gst::ClockTime> {
    let mut sorted = shown.to_vec();
    sorted.sort_unstable();
    let ahead = sorted.iter().zip(shown).map(|(s, t)| s.saturating_sub(*t)).max().unwrap_or_default();
    let mut last = None;
    let one = |(s, t): (&gst::ClockTime, &gst::ClockTime)| {
        let mut d = s.saturating_sub(ahead);
        // (At the film's very beginning there is no room before the first picture.)
        if let Some(l) = last.filter(|l| d <= *l) {
            d = l + gst::ClockTime::MSECOND;
        }
        last = Some(d);
        (*t, d.min(*t))
    };
    sorted.iter().zip(shown).map(one).collect()
}

/// When something with this mark is shown: a film may count from another number than 0.
fn shown(pad: &gst::Pad, t: gst::ClockTime) -> gst::ClockTime {
    let segment = pad.sticky_event::<gst::event::Segment>(0);
    let at = segment.as_ref().and_then(|e| e.segment().downcast_ref::<gst::ClockTime>()?.to_stream_time_full(t));
    at.map_or(t, |at| at.positive().unwrap_or_default())
}

/// What of a stream belongs to the piece, asked in the order it is stored in. A picture may need one that is shown
/// after it: the piece ends with the first picture at or past its end and those that are shown before that one.
#[derive(Default)]
struct Piece {
    first: Option<gst::ClockTime>,
    last: Option<gst::ClockTime>,
    over: bool,
}
impl Piece {
    fn takes(&mut self, t: gst::ClockTime, picture: bool, end: gst::ClockTime) -> bool {
        if !picture {
            return t < end;
        }
        // (Shown before the key frame it begins with: they need what is cut off.)
        if self.over || t < *self.first.get_or_insert(t) {
            return false;
        }
        match self.last {
            Some(last) => self.over = t > last,
            None if t >= end => self.last = Some(t),
            None => {}
        }
        !self.over
    }
}

fn parser(caps: &gst::Caps) -> Option<&'static str> {
    let s = caps.structure(0)?;
    Some(match s.name().as_str() {
        "video/x-h264" => "h264parse",
        "video/x-h265" => "h265parse",
        "video/x-av1" => "av1parse",
        "video/x-vp9" => "vp9parse",
        "audio/mpeg" if s.get::<i32>("mpegversion").is_ok_and(|v| v != 1) => "aacparse",
        _ => return None,
    })
}

fn kind(pad: &gst::Pad) -> String {
    let caps = pad.current_caps().unwrap_or_else(|| pad.query_caps(None));
    caps.structure(0).map(|s| s.name().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(e: &str) -> bool {
        gst::ElementFactory::find(e).is_some()
    }
    fn wait(line: &str) -> Vec<gst::Message> {
        let p = gst::parse::launch(line).unwrap().downcast::<gst::Pipeline>().unwrap();
        let run = Running(p);
        run.0.set_state(gst::State::Playing).unwrap();
        let mut all = vec![];
        for m in run.0.bus().unwrap().iter_timed(gst::ClockTime::from_seconds(60)) {
            if let gst::MessageView::Error(e) = m.view() {
                panic!("{line}: {} {:?}", e.error(), e.debug());
            }
            let eos = m.type_() == gst::MessageType::Eos;
            all.push(m);
            if eos {
                return all;
            }
        }
        panic!("{line}: no end");
    }
    fn work(name: &str) -> PathBuf {
        gst::init().unwrap();
        let d = std::env::temp_dir().join(format!("immich-trim-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("work")).unwrap();
        d
    }
    /// 6 seconds with a key frame every second.
    fn film(d: &Path, sound: bool, mux: &str) -> PathBuf {
        let f = d.join("film.mp4");
        let picture = [("x264enc", "x264enc speed-preset=ultrafast key-int-max=15 ! h264parse"), ("openh264enc", "openh264enc gop-size=15 ! h264parse"), ("avenc_mpeg4", "avenc_mpeg4 gop-size=15 ! mpeg4videoparse")];
        let picture = picture.into_iter().find(|(e, _)| has(e)).expect("an encoder").1;
        let tone = ["voaacenc", "fdkaacenc", "avenc_aac"].into_iter().find(|e| has(e)).expect("an AAC encoder");
        let tone = if sound { format!("audiotestsrc num-buffers=300 samplesperbuffer=960 ! audio/x-raw,rate=48000,channels=1 ! {tone} ! aacparse ! queue ! m.") } else { String::new() };
        wait(&format!("{mux} name=m ! filesink location={} videotestsrc num-buffers=90 ! video/x-raw,width=160,height=120,framerate=15/1 ! {picture} ! queue ! m. {tone}", f.display()));
        f
    }
    /// Plays it to its end without showing it: the pictures, and how long picture and sound last.
    fn read(f: &Path, sound: bool) -> (usize, f64, f64) {
        let (n, v, a) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let s = if sound { "d. ! queue ! audioconvert ! fakesink name=a" } else { "" };
        let p = gst::parse::launch(&format!("filesrc location=\"{}\" ! decodebin name=d d. ! queue ! videoconvert ! fakesink name=v {s}", f.display())).unwrap().downcast::<gst::Pipeline>().unwrap();
        for (name, end, n) in [("v", v.clone(), Some(n.clone())), ("a", a.clone(), None)] {
            let Some(e) = p.by_name(name) else { continue };
            e.static_pad("sink").unwrap().add_probe(gst::PadProbeType::BUFFER, move |_, i| {
                let b = i.buffer().unwrap();
                end.fetch_max((b.pts().unwrap() + b.duration().unwrap_or_default()).mseconds(), Ordering::Relaxed);
                if let Some(n) = &n {
                    n.fetch_add(1, Ordering::Relaxed);
                }
                gst::PadProbeReturn::Ok
            });
        }
        let run = Running(p);
        run.0.set_state(gst::State::Playing).unwrap();
        let end = run.0.bus().unwrap().timed_pop_filtered(gst::ClockTime::from_seconds(60), &[gst::MessageType::Error, gst::MessageType::Eos]);
        assert_eq!(end.expect("an end").type_(), gst::MessageType::Eos);
        let s = |x: &AtomicU64| x.load(Ordering::Relaxed) as f64 / 1000.0;
        (n.load(Ordering::Relaxed) as usize, s(&v), s(&a))
    }
    fn names(d: &Path) -> Vec<String> {
        let mut l: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        l.sort();
        l
    }

    #[test]
    fn a_piece_of_a_film_plays() {
        let taken = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        for sound in [true, false] {
            let d = work(if sound { "sound" } else { "mute" });
            let src = film(&d, sound, "mp4mux");
            let before = std::fs::read(&src).unwrap();
            let near = |a: f64, b: f64| assert!((a - b).abs() < 0.2, "{a} is not {b}, sound {sound}");
            // From the start, from between two key frames, to the end; the same name each time.
            for (i, (s, e, from, long)) in [(0.0, 6.0, 0.0, 6.0), (2.5, 5.0, 2.0, 3.0), (3.0, 6.0, 3.0, 3.0)].into_iter().enumerate() {
                let (f, began) = cut(&src, &d.join("work"), &d, "film-trimmed.mp4", s, e, taken).unwrap();
                assert_eq!(f.file_name().unwrap().to_str().unwrap(), ["film-trimmed.mp4", "film-trimmed (2).mp4", "film-trimmed (3).mp4"][i]);
                near(began, from);
                near(f.metadata().unwrap().modified().unwrap().duration_since(taken).unwrap().as_secs_f64(), from);
                let (n, v, a) = read(&f, sound);
                near(v, long);
                near(n as f64 / 15.0, long);
                if sound {
                    near(a, long);
                }
            }
            assert_eq!(std::fs::read(&src).unwrap(), before);
            assert_eq!(names(&d), ["film-trimmed (2).mp4", "film-trimmed (3).mp4", "film-trimmed.mp4", "film.mp4", "work"]);
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    /// What it holds is in another form than an MP4's (as the phone's own decoders make parsebin hand it out).
    #[test]
    fn a_film_in_another_form_plays_too() {
        let d = work("form");
        let src = film(&d, true, "mpegtsmux");
        let (f, _) = cut(&src, &d.join("work"), &d, "film-trimmed.mp4", 0.0, 6.0, SystemTime::now()).unwrap();
        let (n, v, a) = read(&f, true);
        assert!((85..=90).contains(&n) && v > 5.6 && a > 5.6, "{n} {v} {a}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn no_picture_goes_without_the_one_it_needs() {
        let ms = gst::ClockTime::from_mseconds;
        let kept = |order: &[u64], end| {
            let mut p = Piece::default();
            order.iter().copied().filter(|t| p.takes(ms(*t), true, ms(end))).collect::<Vec<_>>()
        };
        // Stored: key frame, the two shown before it, then each time one ahead and the two between.
        assert_eq!(kept(&[60, 40, 50, 90, 70, 80, 120, 100, 110, 150, 130, 140], 105), [60, 90, 70, 80, 120, 100, 110]);
        assert_eq!(kept(&[60, 70, 80, 90, 100], 80), [60, 70, 80]);
        assert_eq!(kept(&[0, 30, 10, 20], 1000), [0, 30, 10, 20]);
        let mut sound = Piece::default();
        assert_eq!([0, 20, 40].map(|t| sound.takes(ms(t), false, ms(40))), [true, true, false]);
    }

    /// Stored 0 3 1 2 6 4 5 (in fortieths): each is decoded before it is shown, and one after the other.
    #[test]
    fn decoded_before_shown() {
        let ms = |all: &[u64]| all.iter().map(|m| gst::ClockTime::from_mseconds(*m)).collect::<Vec<_>>();
        let times = |all: &[u64]| {
            let m = in_time(&ms(all));
            ms(all).iter().map(|t| m[t].mseconds()).collect::<Vec<_>>()
        };
        assert_eq!(times(&[2000, 2120, 2040, 2080, 2240, 2160, 2200]), [1960, 2000, 2040, 2080, 2120, 2160, 2200]);
        assert_eq!(times(&[0, 120, 40, 80, 240, 160, 200]), [0, 1, 40, 80, 120, 160, 200]);
        assert_eq!(times(&[0, 40, 80]), [0, 40, 80]);
    }

    /// An MKV doesn't say when to decode a picture: the piece ran for twice its length.
    #[test]
    fn a_piece_of_an_mkv_lasts_as_long() {
        let d = work("mkv");
        if !has("x264enc") || !has("h264parse") {
            return;
        }
        let src = d.join("film.mkv");
        wait(&format!("videotestsrc num-buffers=180 ! video/x-raw,width=160,height=120,framerate=30/1 ! x264enc bframes=3 b-adapt=false key-int-max=30 ! h264parse ! matroskamux ! filesink location={}", src.display()));
        for (from, long) in [(0.0, 3.0), (2.0, 2.0)] {
            let (f, began) = cut(&src, &d.join("work"), &d, "film-trimmed.mp4", from, from + long, SystemTime::now()).unwrap();
            let (n, v, _) = read(&f, false);
            assert!((began - from).abs() < 0.1 && (v - long).abs() < 0.2, "{began} {n} {v}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn what_fails_leaves_nothing() {
        let d = work("fails");
        let src = d.join("film.mp4");
        std::fs::write(&src, "not a film").unwrap();
        std::fs::write(d.join(format!(".x.1-1{UNFINISHED}")), "cut off").unwrap();
        std::fs::write(d.join("film-trimmed.mp4"), "older").unwrap();
        assert!(cut(&src, &d.join("work"), &d, "film-trimmed.mp4", 0.0, 1.0, SystemTime::now()).unwrap_err().is::<Said>());
        assert_eq!(names(&d), ["film-trimmed.mp4", "film.mp4", "work"]);
        assert_eq!(std::fs::read(d.join("film-trimmed.mp4")).unwrap(), b"older");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
