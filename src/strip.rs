//! The picture strip: the files around the focused one as a column of pictures at the right
//! edge of the wide preview, the focused one enlarged in its center. Here: where everything
//! is at a moment, in pixels (`src/ui/strip_view.rs` draws it, `kitty.rs` sends it).
//! See `agentic/plans/preview-strip.md`.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use crate::thumbs::Thumb;

/// Files before and after the focused one that get thumbnails.
pub const BEFORE: usize = 10;
pub const AFTER: usize = 20;
/// The steps a picture fades in with.
pub const TILES: u8 = 7;

/// What is placed: a thumbnail, or a tile in the placeholder's color over it (1: nearly
/// clear … [`TILES`]: nearly solid), which is how a picture fades in.
#[derive(Clone)]
pub enum Pic {
    Thumb(Arc<Thumb>),
    Tile(u8),
}

/// A picture somewhere on the screen: its corner in pixels, its size in cells (the
/// terminal scales to whole cells only).
#[derive(Clone)]
pub struct Place {
    pub pic: Pic,
    /// Which placement of the picture (one can be placed several times).
    pub p: u32,
    pub x: u32,
    pub y: u32,
    pub cols: u16,
    pub rows: u16,
    /// Only these rows of the picture, in its own pixels (from, how many): cut off at the edge.
    pub crop: Option<(u32, u32)>,
    pub z: i32,
}

/// What the large picture does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Large {
    /// The sharp one, as without the strip.
    #[default]
    Sharp,
    /// What was there stays: the strip still moves, or the thumbnail grows over it.
    Keep,
    /// The thumbnail stands in for it until it's there.
    StandIn,
}

#[derive(Default)]
pub struct Strip {
    /// On screen in this frame.
    pub active: bool,
    pub places: Vec<Place>,
    pub large: Large,
    /// Something still moves or fades.
    pub moving: bool,
    /// Where the large picture was drawn last.
    pub body: Rect,
    /// The row in the center, between two while moving.
    pos: f32,
    last: Option<Instant>,
    folder: PathBuf,
    /// The file the large picture is of, and since when the thumbnail has been growing.
    shown: Option<PathBuf>,
    grow: Option<Instant>,
}

impl Strip {
    /// Off the screen: next time it starts in place.
    pub fn leave(&mut self) {
        let body = self.body;
        *self = Strip { body, ..Default::default() };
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
                self.pos += (to - self.pos) * (1.0 - (-dt * 4.0 / time.as_secs_f32()).exp());
                if (to - self.pos).abs() < 0.01 {
                    self.pos = to;
                }
            }
            _ => self.pos = to,
        }
        self.folder = folder.to_path_buf();
        self.pos
    }

    /// What the large picture does now that `path` has the focus. `thumb`: its thumbnail
    /// is there; `sharp`: the large one is. Returns that, and how far the thumbnail has grown.
    pub fn step(&mut self, path: &std::path::Path, thumb: bool, sharp: bool, to: usize, now: Instant, time: Duration) -> (Large, f32) {
        if self.shown.is_none() {
            // just opened: nothing to grow from
            self.shown = Some(path.to_path_buf());
        }
        if self.shown.as_deref() != Some(path) {
            self.grow = None;
            // keys held down: only the strip runs along
            if (to as f32 - self.pos).abs() > 0.35 {
                return (Large::Keep, 0.0);
            }
            if thumb && !time.is_zero() {
                self.grow = Some(now);
            }
            self.shown = Some(path.to_path_buf());
        }
        let k = self.grow.map_or(1.0, |g| now.saturating_duration_since(g).as_secs_f32() / time.as_secs_f32().max(1e-3));
        if k < 1.0 {
            return (Large::Keep, 1.0 - (1.0 - k).powi(3));
        }
        self.grow = None;
        (if thumb && !sharp { Large::StandIn } else { Large::Sharp }, 1.0)
    }
}

/// A box in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Px {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Px {
    pub fn of(r: Rect, font: (u16, u16)) -> Px {
        Px { x: r.x as f32 * font.0 as f32, y: r.y as f32 * font.1 as f32, w: r.width as f32 * font.0 as f32, h: r.height as f32 * font.1 as f32 }
    }

    pub fn lerp(self, to: Px, k: f32) -> Px {
        let l = |a: f32, b: f32| a + (b - a) * k;
        Px { x: l(self.x, to.x), y: l(self.y, to.y), w: l(self.w, to.w), h: l(self.h, to.h) }
    }

    /// The largest box of `px`'s shape in the middle of this one.
    pub fn fit(self, px: (u32, u32)) -> Px {
        let (w, h) = (px.0.max(1) as f32, px.1.max(1) as f32);
        let k = (self.w / w).min(self.h / h);
        let (w, h) = (w * k, h * k);
        Px { x: self.x + (self.w - w) / 2.0, y: self.y + (self.h - h) / 2.0, w, h }
    }
}

/// The box of the item `d` rows from the center (between two while moving), in the strip's
/// `area`: full width in the center, two thirds of that from one row away on, about 3:2.
/// Whole text rows of `row` pixels high, as the pictures are drawn, half a row between them.
pub fn slot(area: Px, d: f32, row: f32) -> Px {
    let (big, small) = (area.w, (area.w * 0.66).floor());
    let high = |w: f32| (w * 2.0 / 3.0 / row).round().max(1.0) * row;
    let (big_h, small_h, gap) = (high(big), high(small), row / 2.0);
    let a = d.abs();
    let near = 1.0 - a.min(1.0);
    let (w, h) = (small + (big - small) * near, small_h + (big_h - small_h) * near);
    let off = a.min(1.0) * ((big_h + small_h) / 2.0 + gap) + (a - 1.0).max(0.0) * (small_h + gap);
    let cy = area.y + area.h / 2.0 + off * d.signum();
    Px { x: area.x + (area.w - w) / 2.0, y: cy - h / 2.0, w, h }
}

/// `pic` of `px` pixels placed over `at`, cut off at the top and bottom of `within`; None
/// when nothing of it is left. Whole cells in size, the position to the pixel.
pub fn place(pic: Pic, p: u32, px: (u32, u32), at: Px, within: Px, font: (u16, u16), z: i32) -> Option<Place> {
    let (fw, fh) = (font.0.max(1) as f32, font.1.max(1) as f32);
    let (cols, rows) = ((at.w / fw).round().max(1.0), (at.h / fh).round().max(1.0));
    let x = (at.x + (at.w - cols * fw) / 2.0).round().max(0.0);
    let mut y = (at.y + (at.h - rows * fh) / 2.0).round();
    let (mut from, mut to) = (0.0, rows);
    // whole rows only: a gap of less than a row at the edge, but nothing stretched
    if y < within.y {
        from = ((within.y - y) / fh).ceil();
        y += from * fh;
    }
    let over = y + (to - from) * fh - (within.y + within.h);
    if over > 0.0 {
        to -= (over / fh).ceil();
    }
    if to <= from {
        return None;
    }
    let crop = (from > 0.0 || to < rows).then(|| {
        let h = px.1 as f32 / rows;
        ((from * h) as u32, (((to - from) * h) as u32).max(1))
    });
    Some(Place { pic, p, x: x as u32, y: y as u32, cols: cols as u16, rows: (to - from) as u16, crop, z })
}

/// The size a picture of `full` pixels is drawn at in a preview of `room` pixels, as
/// `preview::finish` makes it (`enlarge`: `preview_enlarge`).
pub fn shown_size(full: (u32, u32), room: (u32, u32), enlarge: u32) -> (u32, u32) {
    let (w, h) = (full.0.max(1) as f32, full.1.max(1) as f32);
    let k = (room.0 as f32 / w).min(room.1 as f32 / h);
    let k = if enlarge == 0 { k } else { k.min(enlarge as f32) };
    (((w * k) as u32).max(1), ((h * k) as u32).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const T: Duration = Duration::from_millis(150);
    const AREA: Px = Px { x: 1000.0, y: 100.0, w: 240.0, h: 800.0 };
    const FONT: (u16, u16) = (10, 20);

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
    fn the_large_picture_waits_grows_and_is_replaced() {
        let (mut s, f) = (Strip::default(), Path::new("/p"));
        let (a, b, mut now) = (Path::new("/p/1"), Path::new("/p/2"), Instant::now());
        s.advance(f, 0, now, T);
        assert_eq!(s.step(a, true, true, 0, now, T), (Large::Sharp, 1.0));
        // the next one: first the strip moves
        now += Duration::from_millis(16);
        s.advance(f, 1, now, T);
        assert_eq!(s.step(b, true, false, 1, now, T), (Large::Keep, 0.0));
        while s.pos < 0.9 {
            now += Duration::from_millis(16);
            s.advance(f, 1, now, T);
            assert_eq!(s.step(b, true, false, 1, now, T).0, Large::Keep);
        }
        now += Duration::from_millis(200);
        s.advance(f, 1, now, T);
        assert_eq!(s.step(b, true, false, 1, now, T), (Large::StandIn, 1.0), "until the sharp one comes");
        assert_eq!(s.step(b, true, true, 1, now, T), (Large::Sharp, 1.0));
        // without a thumbnail or transitions: as without the strip
        now += Duration::from_millis(500);
        s.advance(f, 0, now, Duration::ZERO);
        assert_eq!(s.step(a, false, false, 0, now, Duration::ZERO), (Large::Sharp, 1.0));
    }

    #[test]
    fn slots_line_up_without_overlap() {
        for shift in [0.0, 0.3, 0.7] {
            let boxes: Vec<Px> = (-3..=3).map(|i| slot(AREA, i as f32 - shift, 20.0)).collect();
            for w in boxes.windows(2) {
                assert!((w[1].y - (w[0].y + w[0].h)) > 5.0, "{w:?}");
            }
        }
        let c = slot(AREA, 0.0, 20.0);
        assert_eq!((c.x, c.w, c.y + c.h / 2.0), (1000.0, 240.0, 500.0));
    }

    #[test]
    fn cut_off_at_the_edge_by_whole_rows() {
        let put = |y: f32| place(Pic::Tile(1), 1, (300, 200), Px { x: 1000.0, y, w: 150.0, h: 100.0 }, AREA, FONT, 1);
        let p = put(200.0).unwrap();
        assert_eq!((p.x, p.y, p.cols, p.rows, p.crop), (1000, 200, 15, 5, None));
        // 30 px above the top: two of its five rows go
        let p = put(70.0).unwrap();
        assert_eq!((p.y, p.rows, p.crop), (110, 3, Some((80, 120))));
        let p = put(850.0).unwrap();
        assert_eq!((p.y, p.rows, p.crop), (850, 2, Some((0, 80))));
        assert!(p.y + 2 * 20 <= 900);
        assert!(put(-20.0).is_none() && put(900.0).is_none());
    }

    #[test]
    fn sizes_as_the_preview_makes_them() {
        assert_eq!(shown_size((6000, 4000), (900, 900), 4), (900, 600));
        assert_eq!(shown_size((16, 16), (900, 900), 4), (64, 64));
        assert_eq!(shown_size((16, 16), (900, 900), 0), (900, 900));
        assert_eq!(shown_size((500, 500), (900, 900), 1), (500, 500));
    }
}
