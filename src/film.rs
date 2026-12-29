//! The film strip: positions in a video, or a PDF's pages, as a row of thumbnails below the
//! preview. Here: which ones, and how big the cells are (`src/ui/film_view.rs` draws it). See
//! `agentic/plans/film-strip.md`.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::preview::VIDEO_STEPS;
use crate::strip::{Place, Strip, GAP, INSET, SQUARE};

/// Thumbnails of a video, unless it is shorter than [`SHORT`] seconds: then its first and
/// last frame.
pub const FEWEST: usize = 8;
const MOST: usize = 20;
const SHORT: f64 = 3.0;
/// How long a file is looked at before its thumbnails are made: going through files stays
/// as fast as without them.
pub const REST: Duration = Duration::from_millis(150);

/// The strip on screen, and what it shows.
#[derive(Default)]
pub struct Film {
    /// On screen in this frame.
    pub active: bool,
    pub places: Vec<Place>,
    /// Something is still on its way or fading in.
    pub moving: bool,
    /// The file, as it was, and since when it's shown.
    of: Option<(PathBuf, Option<SystemTime>, Instant)>,
    /// The position of each thumbnail the keys go to (of [`VIDEO_STEPS`]); empty with a PDF,
    /// which goes by pages anyway, and beside the list.
    steps: Vec<u32>,
    /// How a page is shaped (the first one seen: the cells stay when others differ), and
    /// the pages sliding by.
    pub aspect: f32,
    pub slide: Strip,
    /// The file is on a drive that answers slowly.
    pub slow: bool,
    /// The large pictures of the positions beside were asked for (once the steps are known).
    pub ahead: bool,
}

impl Film {
    /// `path` is shown with thumbnails at `steps`. True when it's another file than before.
    pub fn show(&mut self, path: &Path, modified: Option<SystemTime>, steps: Vec<u32>, now: Instant) -> bool {
        self.active = true;
        let new = !self.of.as_ref().is_some_and(|(p, m, _)| p == path && *m == modified);
        if new {
            self.slide.leave();
            self.aspect = 0.0;
            self.of = Some((path.to_path_buf(), modified, now));
        }
        if new || self.steps != steps {
            self.ahead = false;
            self.steps = steps;
        }
        new
    }

    pub fn rested(&self, now: Instant) -> bool {
        self.of.as_ref().is_some_and(|(_, _, since)| now.saturating_duration_since(*since) >= REST)
    }

    /// The thumbnail's position `by` (±1) on from position `at` of `path`; at the ends it
    /// stays. None when that file has no strip.
    pub fn step(&self, path: &Path, at: u32, by: isize) -> Option<u32> {
        if self.steps.is_empty() || !self.of.as_ref().is_some_and(|(p, ..)| p == path) {
            return None;
        }
        let to = if by < 0 { self.steps.iter().rev().find(|s| **s < at) } else { self.steps.iter().find(|s| **s > at) };
        Some(to.copied().unwrap_or(at))
    }
}

/// Where a video's thumbnails are, of [`VIDEO_STEPS`], when `fits` have room.
pub fn positions(seconds: f64, fits: usize) -> Vec<u32> {
    let last = VIDEO_STEPS as usize - 1;
    if seconds < SHORT {
        return vec![0, last as u32];
    }
    let n = fits.clamp(FEWEST, MOST);
    (0..n).map(|i| ((i * last * 2 + n - 1) / (2 * (n - 1))) as u32).collect()
}

/// The first of `n` pages shown when `fits` have room: the current one in the middle, except
/// near the ends.
pub fn first_page(at: usize, n: usize, fits: usize) -> usize {
    at.saturating_sub(fits / 2).min(n.saturating_sub(fits))
}

/// The time under a thumbnail; with tenths (`fine`) where whole seconds would repeat.
pub fn stamp(seconds: f64, fine: bool) -> String {
    let tenths = (seconds * 10.0 + 1e-6) as u64 % 10;
    let clock = crate::preview::clock(seconds + 1e-7);
    if fine { format!("{clock}.{tenths}") } else { clock }
}

/// Which of `steps` position `at` is nearest to.
pub fn nearest(steps: &[u32], at: u32) -> usize {
    (0..steps.len()).min_by_key(|&i| steps[i].abs_diff(at)).unwrap_or(0)
}

/// A thumbnail's cell in pixels, and how many text rows it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub w: u32,
    pub h: u32,
    pub rows: u16,
    /// How many fit side by side.
    pub fits: usize,
}

impl Cell {
    /// For pictures `aspect` wide (to 1 high) below a preview of `columns` × `rows`, with
    /// `font` pixels each: a seventh of its height, less when [`FEWEST`] wouldn't fit.
    /// `wide`: the file is being read, else beside the list, where they are smaller.
    pub fn of(columns: u16, rows: u16, font: (u16, u16), aspect: f32, wide: bool) -> Cell {
        let (width, fh) = (columns as u32 * font.0 as u32, font.1.max(1) as u32);
        // (a panorama, or a very narrow one: with a margin in its cell)
        let aspect = aspect.clamp(0.4, 2.4);
        let high = |w: u32| ((w.saturating_sub(2 * INSET)) as f32 / aspect).round() as u32 + 2 * INSET;
        let most = ((width + GAP) / FEWEST as u32).saturating_sub(GAP).min(SQUARE);
        let h = ((rows / 7).clamp(2, if wide { 6 } else { 3 }) as u32 * fh).min(SQUARE);
        let w = ((h.saturating_sub(2 * INSET)) as f32 * aspect).round() as u32 + 2 * INSET;
        let (w, h) = if w > most { (most, high(most).min(h)) } else { (w, h) };
        Cell { w, h, rows: h.div_ceil(fh) as u16, fits: ((width + GAP) / (w + GAP).max(1)) as usize }
    }

    /// The box its picture is made to fit.
    pub fn room(&self) -> (u32, u32) {
        (self.w.saturating_sub(2 * INSET).max(1), self.h.saturating_sub(2 * INSET).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_go_from_the_first_to_the_last() {
        assert_eq!(positions(2.9, 12), [0, 49]);
        for (fits, n) in [(3, 8), (12, 12), (40, 20)] {
            let p = positions(60.0, fits);
            assert_eq!((p.len(), p[0], p[n - 1]), (n, 0, 49));
            assert!(p.windows(2).all(|w| w[0] < w[1]));
        }
        assert_eq!(nearest(&[0, 7, 14], 9), 1);
        assert_eq!([stamp(62.5, false), stamp(1.9, true), stamp(3661.0, false)], ["1:02", "0:01.9", "1:01:01"]);
        assert_eq!([0, 5, 6, 50, 97, 99].map(|at| first_page(at, 100, 11)), [0, 0, 1, 45, 89, 89]);
        assert_eq!(first_page(3, 5, 11), 0, "all of them");
    }

    #[test]
    fn steps_go_by_thumbnail_from_anywhere() {
        let (mut f, p, now) = (Film::default(), Path::new("/clip.mov"), Instant::now());
        assert_eq!(f.step(p, 0, 1), None, "no strip");
        assert!(f.show(p, None, vec![0, 7, 14], now));
        assert!(!f.show(p, None, vec![0, 7, 14], now), "still the same");
        assert_eq!([(0, 1), (7, 1), (9, 1), (9, -1), (7, -1), (0, -1), (14, 1)].map(|(at, by)| f.step(p, at, by).unwrap()), [7, 14, 14, 7, 0, 0, 14]);
        assert_eq!(f.step(Path::new("/other.mov"), 0, 1), None);
        assert!(!f.rested(now) && f.rested(now + REST));
    }

    #[test]
    fn cells_keep_the_shape_and_at_least_eight_fit() {
        // 1500 × 900 pixels
        let c = Cell::of(150, 45, (10, 20), 16.0 / 9.0, true);
        assert!(c.fits >= 8 && c.rows <= 6, "{c:?}");
        let (w, h) = c.room();
        assert!((w as f32 / h as f32 - 16.0 / 9.0).abs() < 0.05, "{c:?}");
        // upright: narrower, more of them
        assert!(Cell::of(150, 45, (10, 20), 9.0 / 16.0, true).fits > 2 * c.fits);
        let narrow = Cell::of(60, 45, (10, 20), 16.0 / 9.0, false);
        assert!(narrow.fits >= 8 && narrow.h < c.h, "{narrow:?}");
    }
}
