//! The picture strip: the files around the focused one as a column of square cells on the
//! left of the wide preview, the focused one highlighted in the middle. Here: where
//! everything is at a moment, in pixels (`src/ui/strip_view.rs` draws it, `kitty.rs` sends
//! it). See `agentic/plans/preview-strip.md`.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use crate::thumbs::Thumb;

/// Files before and after the focused one that get thumbnails.
pub const BEFORE: usize = 10;
pub const AFTER: usize = 20;
/// The steps a picture fades in with.
pub const FADES: u8 = 7;
/// Pixels between two cells, and around the picture in its cell.
pub const GAP: u32 = 5;
pub const INSET: u32 = 4;
/// Pixels a side of the plain squares sent for [`Pic::Cell`] and the like, cut to size where
/// they are placed: no cell is bigger.
pub const SQUARE: u32 = 512;

/// What is placed.
#[derive(Clone)]
pub enum Pic {
    Thumb(Arc<Thumb>),
    /// A cell's background, and the focused one's.
    Cell,
    Active,
    /// The cell's color over a picture (1: nearly clear … [`FADES`]: nearly solid), which is
    /// how it fades in.
    Fade(u8),
}

/// A picture somewhere on the screen, in pixels, at its own size (nothing is scaled: the
/// terminal could only scale to whole text cells).
#[derive(Clone)]
pub struct Place {
    pub pic: Pic,
    /// Which placement of the picture (one can be placed several times).
    pub p: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// Rows of pixels cut off its top, and columns off its left.
    pub cut: u32,
    pub left: u32,
    pub z: i32,
}

#[derive(Default)]
pub struct Strip {
    /// On screen in this frame.
    pub active: bool,
    pub places: Vec<Place>,
    /// Something still moves or fades.
    pub moving: bool,
    /// Several files behind (a key held down): the large picture stays as it is till the
    /// strip has nearly caught up.
    pub behind: bool,
    /// The row in the middle, between two while moving.
    pos: f32,
    last: Option<Instant>,
    folder: PathBuf,
    /// The focused file in the last frame, its row, and how many rows there were.
    was: Option<(PathBuf, usize, usize)>,
    /// Where one just went (trashed, moved away), and how far it is still open: the rows
    /// from there on slide up into it.
    hole: (usize, f32),
}

impl Strip {
    /// Off the screen: next time it starts in place.
    pub fn leave(&mut self) {
        *self = Strip::default();
    }

    /// Before [`advance`](Self::advance): `path` has the focus, row `at` of `rows`. When the
    /// one that had it is gone, its place closes.
    pub fn focus(&mut self, path: &std::path::Path, at: usize, rows: usize, still: impl Fn(usize) -> bool) {
        if let Some((old, k, n)) = &self.was
            && old != path
            && rows + 1 == *n
            && at.abs_diff(*k) <= 1
            && !still(*k)
        {
            self.hole = (*k, 1.0);
        }
        self.was = Some((path.to_path_buf(), at, rows));
    }

    pub fn focused_before(&self) -> Option<PathBuf> {
        self.was.as_ref().map(|w| w.0.clone())
    }

    /// How many rows from the middle row `r` is now.
    pub fn offset(&self, r: usize) -> f32 {
        r as f32 - self.pos + if r >= self.hole.0 { self.hole.1 } else { 0.0 }
    }

    /// Nothing slides any more.
    pub fn settled(&self, target: usize) -> bool {
        self.pos == target as f32 && self.hole.1 == 0.0
    }

    /// Move towards row `target`; returns the row in the center now. `time`: how long a
    /// step takes about (zero: at once).
    pub fn advance(&mut self, folder: &std::path::Path, target: usize, now: Instant, time: Duration) -> f32 {
        let to = target as f32;
        let dt = self.last.map(|l| now.saturating_duration_since(l).as_secs_f32().min(0.05));
        self.last = Some(now);
        match dt {
            // far away it jumps: a slide past fifty pictures says nothing
            Some(dt) if self.folder == folder && !time.is_zero() && (to - self.pos).abs() <= 8.0 => {
                let k = 1.0 - (-dt * 4.0 / time.as_secs_f32()).exp();
                self.pos += (to - self.pos) * k;
                self.hole.1 *= 1.0 - k;
                if self.hole.1 < 0.01 {
                    self.hole.1 = 0.0;
                }
                if (to - self.pos).abs() < 0.01 {
                    self.pos = to;
                }
            }
            _ => (self.pos, self.hole.1) = (to, 0.0),
        }
        self.folder = folder.to_path_buf();
        self.behind = (to - self.pos).abs() > 1.2;
        self.pos
    }
}

/// The strip's measures in an area of the wide preview.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cells {
    /// A cell's side.
    pub side: u32,
    /// The left edge, and the top of the middle one.
    pub x: u32,
    pub mid: u32,
    /// Nothing shows above and below these.
    pub top: u32,
    pub bottom: u32,
}

impl Cells {
    /// In `area` (text cells) with `font` pixels each: a tenth of the width or so, one
    /// column left free on the left (what is selected is marked there).
    pub fn of(area: Rect, font: (u16, u16)) -> Cells {
        let (fw, fh) = (font.0 as u32, font.1 as u32);
        let wide = (area.width as u32 / 5).clamp(14, 30) * fw;
        let side = (wide * 2 / 5).min(SQUARE);
        let (top, bottom) = (area.y as u32 * fh, area.bottom() as u32 * fh);
        Cells { side, x: (area.x as u32 + 1) * fw, mid: top + (bottom - top).saturating_sub(side) / 2, top, bottom }
    }

    /// Text columns it takes.
    pub fn columns(&self, font: (u16, u16)) -> u16 {
        1 + self.side.div_ceil(font.0.max(1) as u32) as u16
    }

    /// The top of the cell `d` rows from the middle (between two while moving).
    pub fn y(&self, d: f32) -> i32 {
        self.mid as i32 + (d * (self.side + GAP) as f32).round() as i32
    }

    /// `pic`, `w` × `h` pixels, in the middle of the cell with its top at `y`, cut off at
    /// the strip's ends; None when nothing of it is left.
    pub fn place(&self, pic: Pic, p: u32, (w, h): (u32, u32), y: i32, z: i32) -> Option<Place> {
        let y = y + (self.side.saturating_sub(h) / 2) as i32;
        let (from, to) = (y.max(self.top as i32), (y + h as i32).min(self.bottom as i32));
        (to > from).then(|| Place { pic, p, x: self.x + self.side.saturating_sub(w) / 2, y: from as u32, w, h: (to - from) as u32, cut: (from - y) as u32, left: 0, z })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const T: Duration = Duration::from_millis(150);

    #[test]
    fn slides_there_and_jumps_when_far() {
        let (mut s, f) = (Strip::default(), Path::new("/p"));
        let mut now = Instant::now();
        assert_eq!(s.advance(f, 5, now, T), 5.0, "opened in place");
        let mut before = 5.0;
        for _ in 0..60 {
            now += Duration::from_millis(16);
            let at = s.advance(f, 6, now, T);
            assert!(at >= before && at <= 6.0);
            before = at;
        }
        assert_eq!(before, 6.0, "arrives");
        now += Duration::from_millis(16);
        assert_eq!(s.advance(f, 60, now, T), 60.0, "far: at once");
        assert_eq!(s.advance(f, 61, now, Duration::ZERO), 61.0, "without transitions: at once");
        assert_eq!(s.advance(Path::new("/q"), 60, now, T), 60.0, "another folder: at once");
    }

    #[test]
    fn the_large_picture_waits_only_while_a_key_is_held() {
        let (mut s, f) = (Strip::default(), Path::new("/p"));
        let mut now = Instant::now();
        s.advance(f, 0, now, T);
        now += Duration::from_millis(16);
        s.advance(f, 1, now, T);
        assert!(!s.behind, "one step: at once");
        for i in 2..6 {
            s.advance(f, i, now, T);
        }
        assert!(s.behind);
        for _ in 0..20 {
            now += Duration::from_millis(16);
            s.advance(f, 5, now, T);
        }
        assert!(!s.behind);
    }

    #[test]
    fn the_place_of_one_that_went_closes() {
        let (mut s, f) = (Strip::default(), Path::new("/p"));
        let mut now = Instant::now();
        s.focus(Path::new("/p/b"), 1, 4, |_| true);
        s.advance(f, 1, now, T);
        // b trashed: c takes its row, coming from below; a stays
        s.focus(Path::new("/p/c"), 1, 3, |_| false);
        assert_eq!((s.offset(0), s.offset(1), s.offset(2)), (-1.0, 1.0, 2.0));
        for _ in 0..60 {
            now += Duration::from_millis(16);
            s.advance(f, 1, now, T);
        }
        assert!(s.settled(1) && s.offset(1) == 0.0);
        // only moved on (another one went elsewhere): no hole
        s.focus(Path::new("/p/d"), 2, 2, |_| true);
        assert_eq!(s.hole.1, 0.0);
    }

    #[test]
    fn square_cells_five_pixels_apart() {
        let c = Cells::of(Rect::new(40, 1, 100, 40), (10, 20));
        assert_eq!((c.side, c.x, c.mid), (80, 410, 380));
        assert_eq!(c.columns((10, 20)), 9);
        assert_eq!((c.y(0.0), c.y(1.0), c.y(-1.0)), (380, 465, 295));
        // a wide picture in its cell: in the middle, its own size
        let p = c.place(Pic::Cell, 1, (72, 48), c.y(1.0), 1).unwrap();
        assert_eq!((p.x, p.y, p.w, p.h, p.cut), (414, 481, 72, 48, 0));
        // cut off to the pixel at both ends
        let p = c.place(Pic::Cell, 1, (80, 80), 0, 1).unwrap();
        assert_eq!((p.y, p.h, p.cut), (20, 60, 20));
        let p = c.place(Pic::Cell, 1, (80, 80), 790, 1).unwrap();
        assert_eq!((p.y, p.h, p.cut), (790, 30, 0));
        assert!(c.place(Pic::Cell, 1, (80, 80), -60, 1).is_none() && c.place(Pic::Cell, 1, (80, 80), 820, 1).is_none());
    }
}
