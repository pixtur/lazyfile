//! Images placed directly with the kitty graphics protocol (no unicode placeholders).
//!
//! Konsole (and some others) understand kitty's graphics commands but not the
//! placeholder variant ratatui-image uses, so lazyfile places the image itself after
//! each frame: transmit a PNG (Konsole: or a JPEG) at the preview's position, delete it when it should go.
use base64::Engine;
use ratatui::layout::Rect;
use std::io::Write;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::strip::{Pic, Place, FADES, SQUARE};

/// Two image ids, used in turn: the next picture is sent and placed before the one on
/// screen is deleted, so stepping through pictures never shows an empty panel between.
const IDS: [u32; 2] = [7311, 7312];

/// An image to show: path, cell area, PNG or JPEG bytes, pixel size.
pub type Want<'a> = Option<(&'a PathBuf, Rect, &'a [u8], (u32, u32))>;

#[derive(Default)]
pub struct Direct {
    /// What is on screen now: (path, cell area, which picture: its bytes' address and
    /// length, so another page of the same file is placed anew).
    placed: Option<(PathBuf, Rect, usize, usize)>,
    /// Which of [`IDS`] the picture on screen has.
    slot: usize,
    /// The strip's pictures.
    pub strip: Pictures,
}

/// Cell size of an image of `px` pixels fitted into `area` (font cell `font` pixels).
pub fn fit(px: (u32, u32), area: Rect, font: (u16, u16)) -> (u16, u16) {
    let (fw, fh) = (font.0.max(1) as f64, font.1.max(1) as f64);
    let (w, h) = (px.0.max(1) as f64, px.1.max(1) as f64);
    let scale = (area.width as f64 * fw / w).min(area.height as f64 * fh / h).min(1.0);
    let cols = ((w * scale / fw).ceil() as u16).clamp(1, area.width.max(1));
    let rows = ((h * scale / fh).ceil() as u16).clamp(1, area.height.max(1));
    (cols, rows)
}

/// A picture file sent with the command `keys`, in chunks of 4096 bytes. (`f=100` is PNG;
/// Konsole reads any picture format there.)
fn transmit(out: &mut impl Write, keys: &str, data: &[u8]) -> std::io::Result<()> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(data);
    let chunks: Vec<&[u8]> = b64.as_bytes().chunks(4096).collect();
    for (i, c) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        if i == 0 {
            write!(out, "\x1b_G{keys},m={more};")?;
        } else {
            write!(out, "\x1b_Gm={more};")?;
        }
        out.write_all(c)?;
        write!(out, "\x1b\\")?;
    }
    Ok(())
}

/// The ids of the strip's plain squares and thumbnails (by their numbers) start here.
const SQUARE_ID: u32 = 7400;
const THUMB_ID: u32 = 8000;
/// Thumbnails the terminal keeps at most.
const KEPT: usize = 80;
/// Thumbnails sent in one frame at most: the rest follow in the next ones, so moving
/// stays smooth.
const SENT_AT_ONCE: usize = 3;

/// Where a picture is: column, row, pixels into that cell, width, height, cut off (top, left), z.
type At = (u32, u32, u32, u32, u32, u32, (u32, u32), i32);

/// Many small pictures: each sent once, then only placed (which costs next to nothing).
#[derive(Default)]
pub struct Pictures {
    /// What the terminal holds: the frame each was last used in.
    sent: HashMap<u32, u64>,
    placed: HashMap<(u32, u32), At>,
    frame: u64,
    /// The window (columns, rows, cell size) they were sent in: another one starts anew.
    window: (u16, u16, u16, u16),
}

impl Pictures {
    /// Show exactly `places`. Returns false when some have to wait for the next frame.
    pub fn sync(&mut self, out: &mut impl Write, places: &[Place], font: (u16, u16), size: (u16, u16)) -> std::io::Result<bool> {
        let window = (size.0, size.1, font.0, font.1);
        if window != self.window {
            self.clear(out);
            self.window = window;
        }
        if places.is_empty() && self.placed.is_empty() {
            return Ok(true);
        }
        self.frame += 1;
        let (mut new, mut all) = (0, true);
        let mut keep: Vec<(u32, u32)> = Vec::with_capacity(places.len());
        write!(out, "\x1b7")?;
        for p in places {
            let id = match &p.pic {
                Pic::Thumb(t) => THUMB_ID + t.n,
                Pic::Cell => SQUARE_ID,
                Pic::Active => SQUARE_ID + 1,
                Pic::Fade(step) => SQUARE_ID + 1 + *step as u32,
            };
            if !self.sent.contains_key(&id) {
                match &p.pic {
                    Pic::Thumb(_) if new == SENT_AT_ONCE => {
                        all = false;
                        continue;
                    }
                    Pic::Thumb(t) => {
                        new += 1;
                        transmit(out, &format!("a=t,f=100,t=d,q=2,i={id}"), &t.data)?;
                    }
                    plain => transmit(out, &format!("a=t,f=100,t=d,q=2,i={id}"), &square(plain))?,
                }
            }
            self.sent.insert(id, self.frame);
            keep.push((id, p.p));
            let (fw, fh) = (font.0.max(1) as u32, font.1.max(1) as u32);
            let at: At = (p.x / fw, p.y / fh, p.x % fw, p.y % fh, p.w, p.h, (p.cut, p.left), p.z);
            if self.placed.get(&(id, p.p)) == Some(&at) {
                continue;
            }
            // (no c= and r=: at its own size, not scaled to whole cells)
            write!(out, "\x1b[{};{}H\x1b_Ga=p,q=2,C=1,i={id},p={},x={},y={},w={},h={},X={},Y={},z={}\x1b\\", at.1 + 1, at.0 + 1, p.p, at.6.1, at.6.0, at.4, at.5, at.2, at.3, at.7)?;
            self.placed.insert((id, p.p), at);
        }
        let gone: Vec<(u32, u32)> = self.placed.keys().filter(|k| !keep.contains(k)).copied().collect();
        for (id, p) in gone {
            // (d=i: off the screen, still kept)
            write!(out, "\x1b_Ga=d,d=i,i={id},p={p},q=2\x1b\\")?;
            self.placed.remove(&(id, p));
        }
        if self.sent.len() > KEPT + FADES as usize + 2 {
            let mut old: Vec<(u64, u32)> = self.sent.iter().filter(|(_, f)| **f != self.frame).map(|(id, f)| (*f, *id)).collect();
            old.sort();
            old.truncate(self.sent.len() - KEPT);
            for (_, id) in old {
                write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\")?;
                self.sent.remove(&id);
            }
        }
        write!(out, "\x1b8")?;
        out.flush()?;
        Ok(all)
    }

    pub fn clear(&mut self, out: &mut impl Write) {
        for id in self.sent.keys() {
            let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
        }
        if !self.sent.is_empty() {
            let _ = out.flush();
        }
        self.sent.clear();
        self.placed.clear();
    }
}

/// A plain square: a cell's background, the focused one's, or the first more or less clear.
fn square(pic: &Pic) -> Vec<u8> {
    let (color, a) = match pic {
        Pic::Active => (crate::theme::blend(crate::theme::LAVENDER, crate::theme::BASE, 0.55), 255),
        Pic::Fade(step) => (crate::theme::SURFACE0, (*step as u32 * 255 / (FADES as u32 + 1)) as u8),
        _ => (crate::theme::SURFACE0, 255),
    };
    let ratatui::style::Color::Rgb(r, g, b) = color else { return Vec::new() };
    let img = image::DynamicImage::from(image::RgbaImage::from_pixel(SQUARE, SQUARE, image::Rgba([r, g, b, a])));
    crate::preview::encode(&img, crate::preview::Encode::Png, 0).unwrap_or_default()
}

impl Direct {
    /// Show `want` (path, area, bytes, pixel size), or nothing. Writes only on change.
    pub fn sync(&mut self, out: &mut impl Write, want: Want, font: (u16, u16)) -> std::io::Result<()> {
        let key = want.map(|(p, r, data, _)| (p.clone(), r, data.as_ptr() as usize, data.len()));
        if key == self.placed {
            return Ok(());
        }
        let old = self.placed.take().map(|_| IDS[self.slot]);
        if let Some((path, area, data, px)) = want {
            self.slot = 1 - self.slot;
            let id = IDS[self.slot];
            let (cols, rows) = fit(px, area, font);
            // save cursor, go to the area, transmit, restore
            write!(out, "\x1b7\x1b[{};{}H", area.y + 1, area.x + 1)?;
            transmit(out, &format!("a=T,f=100,t=d,q=2,C=1,i={id},c={cols},r={rows}"), data)?;
            write!(out, "\x1b8")?;
            self.placed = Some((path.clone(), area, data.as_ptr() as usize, data.len()));
        }
        // the old picture goes once the new one is there
        if let Some(id) = old {
            write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\")?;
        }
        out.flush()
    }

    /// Remove the image (before quitting or handing the terminal to another program).
    pub fn clear(&mut self, out: &mut impl Write) {
        self.strip.clear(out);
        if self.placed.take().is_some() {
            let _ = write!(out, "\x1b_Ga=d,d=I,i={},q=2\x1b\\", IDS[self.slot]);
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_keeping_aspect() {
        let area = Rect::new(0, 0, 40, 20);
        // 10×20 px cells: the area is 400×400 px; a 800×400 image becomes 400×200 px
        assert_eq!(fit((800, 400), area, (10, 20)), (40, 10));
        // small images aren't enlarged
        assert_eq!(fit((50, 40), area, (10, 20)), (5, 2));
    }

    #[test]
    fn strip_pictures_are_sent_once_and_then_only_moved() {
        let thumb = |b: &[u8]| Pic::Thumb(std::sync::Arc::new(crate::thumbs::Thumb::new(b.to_vec(), (60, 40))));
        let at = |pic: &Pic, y| Place { pic: pic.clone(), p: 1, x: 105, y, w: 60, h: 40, cut: 0, left: 0, z: 1 };
        let pics: Vec<Pic> = (0..5).map(|i| thumb(&[i; 30])).collect();
        let (mut s, mut out) = (Pictures::default(), Vec::new());
        let mut run = |s: &mut Pictures, places: &[Place]| {
            out.clear();
            let all = s.sync(&mut out, places, (10, 20), (100, 40)).unwrap();
            (all, String::from_utf8_lossy(&out).to_string())
        };
        let n = |s: &str, what: &str| s.matches(what).count();
        let places: Vec<Place> = pics.iter().enumerate().map(|(i, p)| at(p, 45 + i as u32 * 60)).collect();
        let (all, o) = run(&mut s, &places);
        assert_eq!((all, n(&o, "a=t,"), n(&o, "a=p,")), (false, 3, 3), "three in one frame");
        assert!(o.contains("\x1b[3;11H") && o.contains("X=5,Y=5"), "to the pixel: {o:?}");
        let (all, o) = run(&mut s, &places);
        assert_eq!((all, n(&o, "a=t,"), n(&o, "a=p,")), (true, 2, 2));
        let (_, o) = run(&mut s, &places);
        assert_eq!((n(&o, "a=t,"), n(&o, "a=p,"), n(&o, "a=d,")), (0, 0, 0), "nothing moved");
        // one moves, the others go: kept by the terminal, not sent again when they're back
        let (_, o) = run(&mut s, &[at(&pics[0], 46)]);
        assert_eq!((n(&o, "a=t,"), n(&o, "a=p,"), n(&o, "d=i,")), (0, 1, 4));
        let (_, o) = run(&mut s, &places);
        assert_eq!((n(&o, "a=t,"), n(&o, "a=p,")), (0, 5));
        out.clear();
        s.clear(&mut out);
        assert_eq!(n(&String::from_utf8_lossy(&out), "d=I,"), 5);
    }

    #[test]
    fn writes_once_and_deletes() {
        let mut d = Direct::default();
        let mut out = Vec::new();
        let p = PathBuf::from("/x.png");
        let area = Rect::new(5, 3, 10, 10);
        d.sync(&mut out, Some((&p, area, b"PNGDATA", (10, 10))), (10, 20)).unwrap();
        let s = String::from_utf8_lossy(&out).to_string();
        assert!(s.contains("a=T,f=100"));
        assert!(s.contains("\x1b[4;6H"));
        out.clear();
        d.sync(&mut out, Some((&p, area, b"PNGDATA", (10, 10))), (10, 20)).unwrap();
        assert!(out.is_empty(), "nothing changed: nothing written");
        // another picture: placed under the other id, then the first one deleted
        out.clear();
        let q = PathBuf::from("/y.png");
        d.sync(&mut out, Some((&q, area, b"OTHER", (10, 10))), (10, 20)).unwrap();
        let s = String::from_utf8_lossy(&out).to_string();
        let (put, del) = (s.find("a=T").unwrap(), s.find("a=d").unwrap());
        assert!(put < del, "new first, then the old one goes: {s:?}");
        assert!(s[put..].contains(&format!("i={}", IDS[0])) || s[put..].contains(&format!("i={}", IDS[1])));
        assert_ne!(s[put..del].contains(&format!("i={}", IDS[0])), s[del..].contains(&format!("i={}", IDS[0])), "two different ids");
        out.clear();
        d.sync(&mut out, None, (10, 20)).unwrap();
        assert!(String::from_utf8_lossy(&out).contains("a=d"));
    }
}
