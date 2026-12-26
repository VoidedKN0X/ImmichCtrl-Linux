// SPDX-License-Identifier: GPL-3.0-only
//! Files that come from the server or go to other apps (Exporter.kt): names made safe, never one over
//! another, and photos without the place they were taken.

use std::path::{Path, PathBuf};

/// A file name from the server, made safe to use as one path segment.
pub fn safe_name(name: &str, fallback: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let cleaned: String = cleaned.trim().trim_start_matches('.').chars().take(150).collect();
    // No longer than a file system takes (255 bytes), the ending kept.
    let (stem, ext) = split(&cleaned);
    let mut stem = stem.to_string();
    while stem.len() + ext.len() > 200 && stem.pop().is_some() {}
    let out = format!("{stem}{ext}");
    if out.trim().is_empty() { fallback.to_string() } else { out }
}

/// "photo.jpg" → ("photo", ".jpg")
pub fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 12 => name.split_at(i),
        _ => (name, ""),
    }
}

/// `dir/name`, or "name (2)" and so on when that is taken.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = split(name);
    (2..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| std::fs::symlink_metadata(p).is_err()).unwrap_or(first)
}

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]) as usize)
}

/// An APP1 segment's EXIF.
struct ExifData<'a> {
    t: &'a [u8],
    le: bool,
}

impl<'a> ExifData<'a> {
    fn of(app1: &'a [u8]) -> Option<Self> {
        let t = app1.strip_prefix(b"Exif\0\0")?;
        let le = match t.get(..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        Some(Self { t, le })
    }
    fn u16(&self, i: usize) -> Option<usize> {
        let b: [u8; 2] = self.t.get(i..i.checked_add(2)?)?.try_into().ok()?;
        Some(if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) } as usize)
    }
    fn u32(&self, i: usize) -> Option<usize> {
        let b: [u8; 4] = self.t.get(i..i.checked_add(4)?)?.try_into().ok()?;
        Some(if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) } as usize)
    }
    /// Where the value of `tag` is, in the list at `ifd`.
    fn find(&self, ifd: usize, tag: usize) -> Option<usize> {
        for i in 0..self.u16(ifd)? {
            let e = ifd.checked_add(2 + i * 12)?;
            if self.u16(e)? == tag {
                return Some(e + 8);
            }
        }
        None
    }
}

/// The way up a photo is stored (EXIF orientation, 1 to 8), from an APP1 segment's data.
fn orientation(app1: &[u8]) -> Option<u8> {
    let x = ExifData::of(app1)?;
    x.u16(x.find(x.u32(4)?, 0x0112)?).filter(|o| (1..=8).contains(o)).map(|o| o as u8)
}

/// When a photo says it was taken, by the clock of that place: "2024-05-01T12:30:00". Only a JPEG's.
pub fn taken(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut b = vec![];
    std::fs::File::open(path).ok()?.take(1 << 18).read_to_end(&mut b).ok()?;
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    // Up to the picture itself.
    while *b.get(i)? == 0xFF && *b.get(i + 1)? != 0xDA {
        let len = be16(&b, i + 2)?;
        if let (0xE1, Some(x)) = (b[i + 1], b.get(i + 4..i + 2 + len).and_then(ExifData::of)) {
            let sub = x.u32(x.find(x.u32(4)?, 0x8769)?)?;
            let at = x.u32(x.find(sub, 0x9003)?)?;
            let s = std::str::from_utf8(x.t.get(at..at.checked_add(19)?)?).ok()?;
            let good = s.char_indices().all(|(i, c)| match i { 4 | 7 | 13 | 16 => c == ':', 10 => c == ' ', _ => c.is_ascii_digit() });
            return (good && !s.starts_with("0000")).then(|| format!("{}-{}-{}T{}", &s[..4], &s[5..7], &s[8..10], &s[11..]));
        }
        i += 2 + len;
    }
    None
}

/// A JPEG without its metadata: the picture itself is copied as it is (no loss), its colour profile
/// and which way up it goes stay. What some phones add after the picture (a second one, a clip) goes too.
fn jpeg_clean(b: &[u8]) -> Option<Vec<u8>> {
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut out = vec![0xFF, 0xD8];
    let (mut i, mut turned) = (2, None);
    let mut body = Vec::with_capacity(b.len());
    loop {
        if *b.get(i)? != 0xFF {
            return None;
        }
        while *b.get(i + 1)? == 0xFF {
            i += 1;
        }
        let m = b[i + 1];
        if m == 0xD9 {
            body.extend([0xFF, 0xD9]);
            break;
        }
        let len = be16(b, i + 2)?;
        let seg = b.get(i..i + 2 + len)?;
        let data = seg.get(4..)?;
        let keep = match m {
            0xE1 => {
                turned = turned.or_else(|| orientation(data));
                false
            }
            0xE0 => data.starts_with(b"JFIF"),
            0xE2 => data.starts_with(b"ICC_PROFILE"),
            0xEE => data.starts_with(b"Adobe"),
            0xE3..=0xEF | 0xFE => false,
            _ => true,
        };
        if keep {
            body.extend_from_slice(seg);
        }
        i += 2 + len;
        if m == 0xDA {
            // The picture's data, up to the next real marker.
            let from = i;
            while !(*b.get(i)? == 0xFF && !matches!(*b.get(i + 1)?, 0x00 | 0xD0..=0xD7 | 0xFF)) {
                i += 1;
            }
            body.extend_from_slice(&b[from..i]);
        }
    }
    if let Some(o) = turned.filter(|o| *o != 1) {
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        exif.extend([o, 0, 0, 0, 0, 0, 0]);
        out.extend([0xFF, 0xE1]);
        out.extend(((exif.len() + 2) as u16).to_be_bytes());
        out.extend(exif);
    }
    out.extend(body);
    Some(out)
}

fn png_clean(b: &[u8]) -> Option<Vec<u8>> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    let mut out = b.strip_prefix(SIG).map(|_| SIG.to_vec())?;
    let mut i = SIG.len();
    loop {
        let len = u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize;
        let kind = b.get(i + 4..i + 8)?;
        let whole = b.get(i..i.checked_add(len)?.checked_add(12)?)?;
        if !matches!(kind, b"eXIf" | b"tEXt" | b"zTXt" | b"iTXt" | b"tIME") {
            out.extend_from_slice(whole);
        }
        if kind == b"IEND" {
            return Some(out);
        }
        i += whole.len();
    }
}

fn webp_clean(b: &[u8]) -> Option<Vec<u8>> {
    if b.get(..4)? != b"RIFF" || b.get(8..12)? != b"WEBP" {
        return None;
    }
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    let mut i = 12;
    while i + 8 <= b.len() {
        let len = u32::from_le_bytes(b.get(i + 4..i + 8)?.try_into().ok()?) as usize;
        let end = i.checked_add(8)?.checked_add(len)?;
        let seg = b.get(i..end)?;
        if !matches!(&seg[..4], b"EXIF" | b"XMP ") {
            let at = out.len();
            out.extend_from_slice(seg);
            if &seg[..4] == b"VP8X" {
                *out.get_mut(at + 8)? &= !0x0C;
            }
            if len % 2 == 1 {
                out.push(0);
            }
        }
        i = end + len % 2;
    }
    let size = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Some(out)
}

/// The photo without the place it was taken (and without its other metadata), or None when that can't
/// be done for sure: then the file isn't sent as it is.
pub fn without_location(b: &[u8]) -> Option<Vec<u8>> {
    let out = if b.starts_with(&[0xFF, 0xD8]) {
        jpeg_clean(b)?
    } else if b.starts_with(b"\x89PNG") {
        png_clean(b)?
    } else if b.starts_with(b"RIFF") {
        webp_clean(b)?
    } else if b.starts_with(b"GIF8") || b.starts_with(b"BM") {
        b.to_vec()
    } else {
        return None;
    };
    // Checked afterwards: no position as text (XMP) anywhere.
    let has = |n: &[u8]| out.windows(n.len()).any(|w| w == n);
    (!has(b"GPSLatitude") && !has(b"GPSLongitude")).then_some(out)
}

/// A picture as a new JPEG, without any metadata.
pub fn as_jpeg(b: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(b).ok()?.to_rgb8();
    let mut out = std::io::Cursor::new(vec![]);
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92)).ok()?;
    Some(out.into_inner())
}

/// The server's checksum of a file (base64 of its SHA-1) as the app writes it (hex).
pub fn checksum_hex(server: &str) -> Option<String> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(server).ok().filter(|b| b.len() == 20).map(hex::encode)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The start of a JPEG taken at `at` ("2024:05:01 12:30:00").
    pub fn taken_at(at: &str, le: bool) -> Vec<u8> {
        let n16 = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let n32 = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let mut t = if le { b"II".to_vec() } else { b"MM".to_vec() };
        t.extend(n16(42));
        t.extend(n32(8));
        // One entry (the list with the date is at 26), then that list with one entry (the date is at 44).
        for (tag, kind, n, v) in [(0x8769, 4, 1, 26), (0x9003, 2, 20, 44)] {
            t.extend(n16(1));
            t.extend(n16(tag));
            t.extend(n16(kind));
            t.extend(n32(n));
            t.extend(n32(v));
            t.extend(n32(0));
        }
        t.extend(at.as_bytes());
        t.push(0);
        let mut b = b"\xFF\xD8\xFF\xE1".to_vec();
        b.extend(((t.len() + 8) as u16).to_be_bytes());
        b.extend(b"Exif\0\0");
        b.extend(t);
        b.extend(b"\xFF\xDA\0\x02picture");
        b
    }

    #[test]
    fn when_a_photo_was_taken() {
        let p = std::env::temp_dir().join(format!("immichctrl-taken-{}.jpg", std::process::id()));
        for (b, want) in [
            (taken_at("2024:05:01 12:30:00", true), Some("2024-05-01T12:30:00")),
            (taken_at("2024:05:01 12:30:00", false), Some("2024-05-01T12:30:00")),
            (taken_at("0000:00:00 00:00:00", true), None),
            (taken_at("yesterday, at noon.", true), None),
            (jpeg(), None),
            (b"\x89PNG".to_vec(), None),
        ] {
            std::fs::write(&p, &b).unwrap();
            assert_eq!(taken(&p).as_deref(), want);
            // Cut off anywhere: never a wrong date, never a crash.
            for n in 0..b.len().min(90) {
                std::fs::write(&p, &b[..n]).unwrap();
                assert!(taken(&p).is_none() || taken(&p).as_deref() == want);
            }
        }
        std::fs::remove_file(&p).unwrap();
    }

    fn jpeg() -> Vec<u8> {
        let img = image::RgbImage::from_fn(48, 32, |x, y| image::Rgb([x as u8 * 5, y as u8 * 7, 90]));
        let mut out = std::io::Cursor::new(vec![]);
        img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)).unwrap();
        out.into_inner()
    }

    /// An EXIF segment with an orientation and a (made-up) GPS position as XMP next to it.
    fn with_metadata(j: &[u8], o: u8) -> Vec<u8> {
        let mut exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend([o, 0, 0, 0, 0, 0, 0, 0]);
        let xmp = b"http://ns.adobe.com/xap/1.0/\0<x exif:GPSLatitude='0,0N'/>";
        let mut out = j[..2].to_vec();
        for d in [&exif[..], xmp] {
            out.extend([0xFF, 0xE1]);
            out.extend(((d.len() + 2) as u16).to_be_bytes());
            out.extend(d);
        }
        out.extend(&j[2..]);
        // A second picture after the first, as phones add for HDR.
        out.extend(b"\xFF\xD8 GPSLatitude \xFF\xD9");
        out
    }

    #[test]
    fn the_place_goes_and_the_picture_stays() {
        let j = jpeg();
        let clean = without_location(&with_metadata(&j, 6)).unwrap();
        assert_eq!(image::load_from_memory(&clean).unwrap().to_rgb8(), image::load_from_memory(&j).unwrap().to_rgb8());
        // Still the right way up.
        let app1 = &clean[6..6 + be16(&clean, 4).unwrap() - 2];
        assert_eq!(orientation(app1), Some(6));
        // Upright: no EXIF at all.
        assert_eq!(without_location(&with_metadata(&j, 1)).unwrap(), without_location(&j).unwrap());
        // Cut off halfway: not sent rather than sent with who knows what.
        assert!(without_location(&with_metadata(&j, 6)[..120]).is_none());
        // A format whose metadata can't be taken out for sure (HEIC).
        assert!(without_location(b"\0\0\0\x18ftypheic\0\0\0\0").is_none());
    }

    #[test]
    fn png_and_webp() {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        let mut c = std::io::Cursor::new(vec![]);
        img.write_to(&mut c, image::ImageFormat::Png).unwrap();
        let png = c.into_inner();
        let mut dirty = png[..33].to_vec();
        let text = b"XML:com.adobe.xmp\0GPSLatitude";
        dirty.extend((text.len() as u32).to_be_bytes());
        dirty.extend(b"tEXt");
        dirty.extend(text);
        dirty.extend([0; 4]);
        dirty.extend(&png[33..]);
        assert_eq!(without_location(&dirty).unwrap(), png);
        let mut c = std::io::Cursor::new(vec![]);
        img.write_to(&mut c, image::ImageFormat::WebP).unwrap();
        let webp = c.into_inner();
        let mut dirty = webp.clone();
        dirty.extend(b"EXIF\x0b\0\0\0GPSLatitude\0");
        assert_eq!(without_location(&dirty).unwrap(), webp);
    }

    #[test]
    fn names_from_the_server() {
        assert_eq!(safe_name("../../.bashrc", "x"), "_.._.bashrc");
        assert_eq!(safe_name("/etc/passwd", "x"), "_etc_passwd");
        assert_eq!(safe_name("..", "id.jpg"), "id.jpg");
        assert_eq!(safe_name("", "id.jpg"), "id.jpg");
        assert_eq!(safe_name("a\nb.jpg", "x"), "a_b.jpg");
        assert!(safe_name(&format!("{}.jpg", "é".repeat(400)), "x").len() <= 204);
        let d = std::env::temp_dir().join(format!("immichctrl-names-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(free_path(&d, "a.jpg"), d.join("a.jpg"));
        std::fs::write(d.join("a.jpg"), "").unwrap();
        assert_eq!(free_path(&d, "a.jpg"), d.join("a (2).jpg"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn checksums() {
        assert_eq!(checksum_hex("qZk+NkcGgWq6PiVxeFDCbJzQ2J0=").as_deref(), Some("a9993e364706816aba3e25717850c26c9cd0d89d"));
        assert_eq!(checksum_hex("abc"), None);
    }
}
