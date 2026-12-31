// SPDX-License-Identifier: GPL-3.0-only
//! The rules of hwseek.rs for GTK's own player (gtk::Video), which lets nobody choose the decoder: with a jump, and
//! with a film that starts over, the picture stood still for good, and closing it could hold the whole app. (The same
//! file in every app that shows films with gtk::Video.)
//!
//! Hardware is the normal state. While a film opens that the rules send to software, or one whose kind and size can't
//! be read, the hardware decoders have no rank. Another film opened meanwhile gets software too, which always works.

use std::cell::{Cell, RefCell};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Duration;

use gst::prelude::*;
use gtk::prelude::*;
use gtk::{gio, glib};

use super::hwseek::{jump_fails, jump_hangs};

/// The longest a film may take to open with the hardware decoders put aside.
const LONGEST: Duration = Duration::from_secs(30);
/// A jump takes well under a second, also in a 4K film.
const PATIENCE: Duration = Duration::from_secs(4);
const LOOK: Duration = Duration::from_millis(500);

/// How many films are opening in software, and the ranks to give back after the last one.
static ASIDE: Mutex<(usize, Vec<(gst::ElementFactory, gst::Rank)>)> = Mutex::new((0, Vec::new()));

thread_local! {
    /// Films of these sizes went wrong in hardware all the same: software for them until the app starts again.
    static WENT_WRONG: RefCell<Vec<(i32, i32)>> = const { RefCell::new(Vec::new()) };
}

/// The hardware decoders are put aside as long as one of these is there.
struct Aside;

impl Aside {
    fn new() -> Option<Aside> {
        gst::init().ok()?;
        let mut a = ASIDE.lock().unwrap_or_else(|e| e.into_inner());
        if a.0 == 0 {
            let all = gst::ElementFactory::factories_with_type(gst::ElementFactoryType::DECODER, gst::Rank::MARGINAL);
            a.1 = all.into_iter().filter(|f| f.name().starts_with("v4l2")).map(|f| (f.clone(), f.rank())).collect();
            a.1.iter().for_each(|(f, _)| f.set_rank(gst::Rank::NONE));
        }
        a.0 += 1;
        Some(Aside)
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        let mut a = ASIDE.lock().unwrap_or_else(|e| e.into_inner());
        a.0 -= 1;
        if a.0 == 0 {
            a.1.drain(..).for_each(|(f, rank)| f.set_rank(rank));
        }
    }
}

/// `video` shows this file, with `again` over and over. (gtk::Video's own "loop" opens the file anew for each round, and
/// by then the hardware may be back.)
pub fn show(video: &gtk::Video, file: &Path, again: bool) {
    let film = film_of(file);
    let software = film.as_ref().is_none_or(|f| f.software() || WENT_WRONG.with_borrow(|w| w.contains(&(f.width, f.height))));
    if software {
        in_software(video, file, again, |_| ());
    } else {
        open(video, file, again);
        net(video, file, film, again);
    }
}

fn open(video: &gtk::Video, file: &Path, again: bool) -> Option<gtk::MediaStream> {
    video.set_file(Some(&gio::File::for_path(file)));
    let s = video.media_stream()?;
    if again {
        s.connect_ended_notify(|s| {
            if s.is_ended() {
                let s = s.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(s) = s.upgrade().filter(|s| s.is_ended()) {
                        s.play();
                    }
                });
            }
        });
    }
    Some(s)
}

/// Opens the file with the hardware put aside until it is open, or gone. `opened` then gets it.
fn in_software(video: &gtk::Video, file: &Path, again: bool, opened: impl Fn(&gtk::MediaStream) + 'static) {
    let aside = Rc::new(Cell::new(Aside::new()));
    let Some(s) = open(video, file, again) else { return };
    at_most(LONGEST, &aside);
    let ready = move |s: &gtk::MediaStream| {
        if aside.take().is_some() && s.error().is_none() {
            opened(s);
        }
    };
    if s.is_prepared() {
        return ready(&s);
    }
    // (An error makes it "prepared" too. The film holds these two, and with them what is put aside.)
    s.connect_prepared_notify(ready);
}

fn at_most(time: Duration, aside: &Rc<Cell<Option<Aside>>>) {
    let a = Rc::downgrade(aside);
    glib::timeout_add_local_once(time, move || drop(a.upgrade().and_then(|a| a.take())));
}

/// A film in hardware whose picture stands still, or that stops with an error, is opened again in software and goes on
/// from about the same place. The page keeps this one.
///
/// It is for sizes the rules don't know, and can't save everything: when the video chip gets stuck at a jump in a film
/// that plays, or the page is closed meanwhile, GTK lets go of an earlier picture and that already holds the whole app
/// (seen with the rules switched off; keeping hold of the pictures didn't help).
struct Net {
    video: glib::WeakRef<gtk::Video>,
    file: PathBuf,
    film: Option<Film>,
    again: bool,
    stream: RefCell<Option<gtk::MediaStream>>,
    /// A picture came since the last look, and how many looks ago the last one did.
    picture: Cell<bool>,
    still: Cell<u32>,
    looking: Cell<bool>,
    /// It played when it was last seen, before an error stopped it.
    played: Cell<bool>,
}

fn net(video: &gtk::Video, file: &Path, film: Option<Film>, again: bool) {
    let Some(s) = video.media_stream() else { return };
    let net = Rc::new(Net {
        video: video.downgrade(),
        file: file.into(),
        film,
        again,
        stream: RefCell::new(Some(s.clone())),
        picture: Cell::new(false),
        still: Cell::new(0),
        looking: Cell::new(false),
        played: Cell::new(false),
    });
    let n = Rc::downgrade(&net);
    s.connect_invalidate_contents(move |_| {
        if let Some(n) = n.upgrade() {
            n.picture.set(true);
        }
    });
    let n = Rc::downgrade(&net);
    s.connect_error_notify(move |_| {
        let n = n.clone();
        glib::idle_add_local_once(move || {
            if let Some(n) = n.upgrade() {
                n.again(false);
            }
        });
    });
    // At its end GTK jumps back to the start, and gives that picture.
    let n = Rc::downgrade(&net);
    s.connect_ended_notify(move |s| {
        if let Some(n) = n.upgrade().filter(|_| s.is_ended()) {
            n.picture.set(false);
        }
    });
    // (It tells nobody of that jump: only the picture that stands still shows when it hangs.)
    let look = |n: &std::rc::Weak<Net>| {
        if let Some(n) = n.upgrade() {
            n.look();
        }
    };
    let n = Rc::downgrade(&net);
    s.connect_playing_notify(move |_| look(&n));
    let n = Rc::downgrade(&net);
    s.connect_seeking_notify(move |_| look(&n));
    let n = Rc::downgrade(&net);
    video.connect_map(move |_| look(&n));
    net.look();
    video.connect_destroy(move |_| drop(net.stream.take()));
}

impl Net {
    fn remember(&self) {
        if let Some(s) = self.stream.borrow().as_ref().filter(|s| s.error().is_none()) {
            self.played.set(s.is_playing() && !s.is_ended());
        }
    }

    /// Only a film that plays on a page in sight, or that jumps, has to give new pictures.
    fn has_to_move(&self) -> bool {
        let shown = self.video.upgrade().is_some_and(|v| v.is_mapped());
        self.stream.borrow().as_ref().is_some_and(|s| s.error().is_none() && (s.is_seeking() || shown && s.is_playing() && !s.is_ended()))
    }

    fn look(self: &Rc<Self>) {
        if self.video.upgrade().is_some_and(|v| v.is_mapped()) {
            self.remember();
        }
        if !self.has_to_move() || self.looking.replace(true) {
            return;
        }
        self.picture.set(false);
        self.still.set(0);
        let n = Rc::downgrade(self);
        glib::timeout_add_local(LOOK, move || {
            let Some(n) = n.upgrade() else { return glib::ControlFlow::Break };
            if !n.has_to_move() {
                n.looking.set(false);
                return glib::ControlFlow::Break;
            }
            n.still.set(if n.picture.take() { 0 } else { n.still.get() + 1 });
            if n.still.get() * LOOK < PATIENCE {
                return glib::ControlFlow::Continue;
            }
            n.again(true);
            glib::ControlFlow::Break
        });
    }

    fn again(&self, hangs: bool) {
        let (Some(v), Some(s)) = (self.video.upgrade(), self.stream.take()) else { return };
        if v.media_stream().as_ref() != Some(&s) {
            return;
        }
        WENT_WRONG.with_borrow_mut(|w| w.extend(self.film.as_ref().map(|f| (f.width, f.height))));
        let (muted, volume, played) = (s.is_muted(), s.volume(), self.played.get());
        // (At the end it was on its way back to the start.)
        let from = if s.timestamp() + 500_000 > s.duration() { 0 } else { s.timestamp() };
        if hangs {
            // (Ending it, or letting go of the picture on the screen, would wait for ever: they stay until the app ends.)
            s.pause();
            std::mem::forget((s, gtk::WidgetPaintable::new(Some(&v)).current_image()));
        }
        if !played {
            v.set_autoplay(false);
        }
        in_software(&v, &self.file, self.again, move |s| {
            if from > 0 {
                s.seek(from);
            }
            if played {
                s.play();
            }
        });
        if let Some(s) = v.media_stream() {
            s.set_volume(volume);
            s.set_muted(muted);
        }
    }
}

/// What the rules need to know of a film.
#[derive(Clone, Debug, PartialEq)]
struct Film {
    kind: &'static str,
    width: i32,
    height: i32,
    ten_bit: bool,
    /// H.264 of the (constrained) baseline profile with level 3.
    baseline_3: bool,
}

impl Film {
    fn software(&self) -> bool {
        // (Caps can't be written before; without GStreamer no film plays at all.)
        if gst::init().is_err() {
            return false;
        }
        let mut caps = gst::Structure::new_empty(self.kind);
        if self.baseline_3 {
            caps.set("profile", "baseline");
            caps.set("level", "3");
        }
        jump_fails(&caps, self.width, self.height) || jump_hangs(self.width, self.height, self.ten_bit)
    }
}

/// The film in an MP4 or MOV file with H.264 or HEVC, the only ones that may go to the hardware. (Everything else is
/// unknown, and so in software: VP9 has to be, and the phone has no hardware for the rest.)
fn film_of(file: &Path) -> Option<Film> {
    let mut f = std::fs::File::open(file).ok()?;
    let end = f.metadata().ok()?.len();
    let (at, end) = inside(&mut f, 0, end, b"moov", 0)?;
    let mut next = at;
    while let Some((at, stop)) = inside(&mut f, next, end, b"trak", 0) {
        next = stop;
        let Some(d) = [b"mdia", b"minf", b"stbl"].iter().try_fold((at, stop), |(a, e), name| inside(&mut f, a, e, name, 0)) else { continue };
        // (Version, flags and number of entries come first; then the first entry, a box of its own.)
        let Some((at, stop)) = inside(&mut f, d.0, d.1, b"stsd", 8) else { continue };
        let mut e = vec![0; (stop - at).min(64 * 1024) as usize];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut e).ok()?;
        let Some(name) = e.get(4..8) else { continue };
        let kind = match name {
            b"avc1" | b"avc3" => "video/x-h264",
            b"hvc1" | b"hev1" => "video/x-h265",
            // Sound, or a film in another format.
            _ => continue,
        };
        let side = |i: usize| e.get(i..i + 2).map(|b| i32::from(u16::from_be_bytes([b[0], b[1]])));
        // (hvcC: 17 bytes on is the bit depth minus 8. H.264 with 10 bit isn't for the hardware.)
        let ten_bit = e.windows(4).position(|w| w == b"hvcC").and_then(|p| e.get(p + 4 + 17)).is_some_and(|b| b & 7 > 0);
        // (avcC: version, profile, its flags, level times ten.)
        let baseline_3 = e.windows(4).position(|w| w == b"avcC").and_then(|p| e.get(p + 5..p + 8)).is_some_and(|b| b[0] == 66 && b[2] == 30);
        return Some(Film { kind, width: side(32)?, height: side(34)?, ten_bit, baseline_3 });
    }
    None
}

/// The first box `name` in `at..end` of the file: where its content starts (`skip` bytes further in) and ends.
fn inside(f: &mut std::fs::File, mut at: u64, end: u64, name: &[u8; 4], skip: u64) -> Option<(u64, u64)> {
    while at + 8 <= end {
        let mut h = [0; 16];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut h[..8]).ok()?;
        let (mut size, mut head) = (u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]])), 8);
        if size == 1 {
            f.read_exact(&mut h[8..]).ok()?;
            (size, head) = (u64::from_be_bytes(h[8..].try_into().ok()?), 16);
        } else if size == 0 {
            size = end - at;
        }
        let stop = at.checked_add(size).filter(|s| size >= head && *s <= end)?;
        if h[4..8] == *name {
            return Some((at + head + skip, stop)).filter(|(a, s)| a <= s);
        }
        at = stop;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (Only this test touches the ranks.)
    #[test]
    fn the_hardware_is_aside_until_the_last_film_is_open() {
        gst::init().unwrap();
        // A stand-in for the phone's: there is none here, or it has its own rank.
        let ranks = || ASIDE.lock().unwrap().0;
        let made = gst::ElementFactory::find("v4l2h264dec").map(|f| (f.clone(), f.rank()));
        let a = Aside::new().unwrap();
        let b = Aside::new().unwrap();
        assert_eq!(ranks(), 2);
        drop(a);
        assert_eq!(ranks(), 1);
        if let Some((f, _)) = &made {
            assert_eq!(f.rank(), gst::Rank::NONE);
        }
        drop(b);
        assert_eq!(ranks(), 0);
        // A film whose page is closed takes it along at once; one that never opens has it for so long and no longer.
        let film = Rc::new(Cell::new(Aside::new()));
        at_most(LONGEST, &film);
        assert_eq!(ranks(), 1);
        drop(film);
        assert_eq!(ranks(), 0);
        let film = Rc::new(Cell::new(Aside::new()));
        at_most(Duration::from_millis(50), &film);
        let start = std::time::Instant::now();
        while ranks() == 1 && start.elapsed() < Duration::from_secs(20) {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ranks() == 0 && film.take().is_none());
        if let Some((f, r)) = made {
            assert_eq!(f.rank(), r);
        }
    }

    fn boxed(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
        [&(content.len() as u32 + 8).to_be_bytes()[..], name, content].concat()
    }

    /// A track with this entry in its table of formats.
    fn track(name: &[u8; 4], w: u16, h: u16, more: &[u8]) -> Vec<u8> {
        let entry = boxed(name, &[&[0; 24][..], &w.to_be_bytes(), &h.to_be_bytes(), &[0; 50], more].concat());
        let table = boxed(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1][..], &entry].concat());
        boxed(b"trak", &[boxed(b"tkhd", &[0; 84]), boxed(b"mdia", &boxed(b"minf", &boxed(b"stbl", &table)))].concat())
    }

    fn read(parts: &[Vec<u8>]) -> Option<Film> {
        let p = std::env::temp_dir().join(format!("hwgtk-{}-{}", std::process::id(), glib::random_int()));
        std::fs::write(&p, parts.concat()).unwrap();
        let film = film_of(&p);
        std::fs::remove_file(p).unwrap();
        film
    }

    #[test]
    fn the_film_in_a_file() {
        let start = [boxed(b"ftyp", b"isom"), boxed(b"mdat", &[7; 999])];
        let of = |tracks: &[Vec<u8>]| read(&[start.concat(), boxed(b"moov", &tracks.concat())]);
        let sound = track(b"mp4a", 0, 0, &[]);
        let film = of(&[sound.clone(), track(b"avc1", 640, 352, &[])]).unwrap();
        assert_eq!(film, Film { kind: "video/x-h264", width: 640, height: 352, ten_bit: false, baseline_3: false });
        assert!(film.software() && !of(&[track(b"avc1", 1280, 720, &[])]).unwrap().software());
        // Profile 66 is baseline (with the flag 0x40: constrained), 77 main, 100 high.
        for (profile, flags, level, software) in [(66, 0xc0, 30, true), (66, 0, 30, true), (66, 0xc0, 31, false), (66, 0xc0, 13, false), (77, 0, 30, false), (100, 0, 30, false)] {
            let kind = boxed(b"avcC", &[1, profile, flags, level, 0xff, 0xe1]);
            assert_eq!(of(&[track(b"avc1", 1280, 720, &kind)]).unwrap().software(), software, "{profile} {level}");
        }
        let depth = |d: u8| boxed(b"hvcC", &[&[1; 17][..], &[0xf8 | d], &[0; 5]].concat());
        assert!(of(&[track(b"hvc1", 640, 352, &depth(0))]).unwrap().software());
        assert!(!of(&[track(b"hvc1", 640, 352, &depth(2))]).unwrap().software());
        assert!(of(&[track(b"hvc1", 3840, 2160, &depth(2))]).unwrap().software());
        // Sound only, another format, no film at all, and a file that ends too early: unknown.
        assert_eq!(of(&[sound]), None);
        assert_eq!(of(&[track(b"vp09", 1280, 720, &[])]), None);
        assert_eq!(read(&[b"no film, just text that goes on for a while".to_vec()]), None);
        assert_eq!(read(&[]), None);
        let whole = boxed(b"moov", &track(b"avc1", 1280, 720, &[]));
        assert_eq!(read(&[whole[..whole.len() - 60].to_vec()]), None);
    }
}
