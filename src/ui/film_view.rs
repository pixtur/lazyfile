//! The film strip below the picture of a video or PDF (`src/film.rs` says which thumbnails).
use super::*;
use crate::film::{self, Cell};
use crate::preview::{clock, video_time, Part};
use crate::strip::{Pic, Place, FADES, GAP};
use crate::thumbs::Want;

/// Placements of the cells' background: beyond those the picture strip numbers.
const CELL: u32 = 1 << 30;

/// Whether there's room for the strip, with `rows` left below the facts.
pub(super) fn has_film(app: &App, columns: u16, rows: u16) -> bool {
    app.cfg.film_strip && app.image_mode == ImageMode::Direct && app.picker.is_some() && app.archive.is_none() && matches!(app.mode, Mode::Normal | Mode::Search(_) | Mode::Confirm { .. } | Mode::Input { .. }) && columns >= 24 && rows >= if app.reading { 17 } else { 11 }
}

/// What the strip shows: a video so many seconds long, or a PDF of so many pages.
#[derive(Clone, Copy)]
pub(super) enum Reel {
    Video(f64),
    Pages(u32),
}

/// Draws the strip in `body` right below the file's picture of `px` pixels; returns the
/// area for the picture. Beside the list (not reading) it only shows what's in the file:
/// smaller, without times, and the keys don't go along it.
pub(super) fn draw_film(f: &mut Frame, body: Rect, app: &mut App, e: &crate::listing::Entry, reel: Reel, px: (u32, u32)) -> Rect {
    let Some(font) = app.picker.as_ref().map(|p| (p.font_size().width.max(1), p.font_size().height.max(1))) else { return body };
    let (now, time) = (std::time::Instant::now(), app.cfg.layout_transition());
    let (fw, fh) = (font.0 as u32, font.1 as u32);
    let aspect = px.0.max(1) as f32 / px.1.max(1) as f32;
    let at = app.preview_offset(&e.path) as u32;
    let wide = app.reading;
    let of = |aspect: f32| Cell::of(body.width, body.height, font, aspect, wide);
    let fits = |cell: Cell| if wide { cell.fits } else { film::FEWEST };
    let steps = if let Reel::Video(s) = reel { film::positions(s, fits(of(aspect))) } else { Vec::new() };
    if app.film.show(&e.path, e.modified, if wide { steps.clone() } else { Vec::new() }, now) {
        app.film.slow = app.slow_drive(&e.path);
    }
    if matches!(reel, Reel::Video(_)) || app.film.aspect == 0.0 {
        app.film.aspect = aspect;
    }
    let cell = of(app.film.aspect);
    let pitch = cell.w + GAP;
    // the thumbnails in it: which step or page, and how many cells from the left (between
    // two while sliding); and where the highlight is
    let mut sliding = false;
    let (shown, on, n): (Vec<(u32, f32)>, usize, usize) = match reel {
        Reel::Video(_) => (steps.iter().enumerate().map(|(i, s)| (*s, i as f32)).collect(), film::nearest(&steps, at), steps.len()),
        Reel::Pages(pages) => {
            let (pages, at) = (pages as usize, (at as usize).min(pages.saturating_sub(1) as usize));
            let n = pages.min(fits(cell));
            let first = film::first_page(at, pages, n);
            let pos = app.film.slide.advance(&e.path, first, now, time);
            sliding = !app.film.slide.settled(first);
            let from = pos.floor() as usize;
            ((from..(from + n + 1).min(pages)).map(|p| (p as u32, p as f32 - pos)).collect(), at - first, n)
        }
    };
    let cells = n as u32 * pitch - GAP;
    let width = (cells.div_ceil(fw) as u16).min(body.width);
    // right below the picture: the time, or the pages' numbers (beside the list: a few
    // pixels), then the thumbnails
    let (above, gap) = if wide { (1, 0) } else { (0, GAP) };
    // (under a video's thumbnails: the time of each)
    let below = u16::from(wide && matches!(reel, Reel::Video(_)));
    let height = above + (cell.h + gap).div_ceil(fh) as u16 + below;
    let picture = Rect { height: body.height.saturating_sub(height).max(1), ..body };
    let picture = Rect { height: crate::kitty::fit(px, picture, font).1, ..picture };
    let strip = Rect { y: picture.bottom(), height, width, ..body };
    match reel {
        _ if !wide => {}
        Reel::Video(seconds) => {
            // the time over the current one
            let label = Line::from(vec![Span::styled(clock(video_time(at, seconds)), fg(LAVENDER).bold()), Span::styled(format!(" / {}", clock(seconds)), fg(SUBTEXT))]);
            let w = (label.width() as u16).min(body.width);
            let x = ((on as u32 * pitch).div_ceil(fw) as u16).min(body.width - w);
            f.render_widget(Paragraph::new(label), Rect { x: body.x + x, y: strip.y, width: w, height: 1 });
            // the time of each below it, very faint; left out where it would touch the one before
            let fine = seconds < steps.len() as f64;
            let mut end = 0;
            for (i, &step) in steps.iter().enumerate() {
                let text = film::stamp(video_time(step, seconds), fine);
                let (w, middle) = (text.len() as u16, ((i as u32 * pitch + cell.w / 2) / fw) as u16);
                let x = middle.saturating_sub(w / 2);
                if x >= end && x + w <= body.width {
                    f.render_widget(Paragraph::new(Line::styled(text, fg(blend(TEXT, BASE, 0.3)))), Rect { x: body.x + x, y: strip.bottom() - 1, width: w, height: 1 });
                    end = x + w + 1;
                }
            }
        }
        Reel::Pages(_) => {
            for &(page, d) in &shown {
                let text = (page + 1).to_string();
                let x = (d * pitch as f32 + cell.w as f32 / 2.0) / fw as f32 - text.len() as f32 / 2.0;
                let x = x.round() as i32;
                if x >= 0 && x as usize + text.len() <= width as usize {
                    let style = if page == at { fg(LAVENDER).bold() } else { fg(OVERLAY0) };
                    f.render_widget(Paragraph::new(Line::styled(text.clone(), style)), Rect { x: body.x + x as u16, y: strip.y, width: text.len() as u16, height: 1 });
                }
            }
        }
    }

    let y = (strip.y + above) as u32 * fh + gap;
    let room = cell.room();
    let mut places = Vec::new();
    // `w` × `h` pixels in the middle of the cell `d` from the left, cut off at the ends
    let mut put = |pic: Pic, p: u32, (w, h): (u32, u32), d: f32, z: i32| {
        let x = (d * pitch as f32).round() as i32 + (cell.w.saturating_sub(w) / 2) as i32;
        let (from, to) = (x.max(0), (x + w as i32).min(cells as i32));
        if to > from {
            places.push(Place { pic, p, x: body.x as u32 * fw + from as u32, y: y + cell.h.saturating_sub(h) / 2, w: (to - from) as u32, h, cut: 0, left: (from - x) as u32, z });
        }
    };
    // (the highlight stays while the pages slide through it)
    // (beside the list: only once the wheel went somewhere)
    if wide || at > 0 {
        put(Pic::Active, CELL, (cell.w, cell.h), on as f32, 1);
    }
    let mut fading = false;
    let mut wants: Vec<(u32, Want)> = Vec::new();
    for &(step, d) in &shown {
        put(Pic::Cell, CELL + 1 + step, (cell.w, cell.h), d, 0);
        let want = Want {
            path: e.path.clone(),
            modified: e.modified,
            size: e.size,
            kind: e.kind,
            encode: if app.takes_jpeg { crate::preview::Encode::PngOrJpeg } else { crate::preview::Encode::Png },
            side: room.0.max(room.1),
            keep: false,
            part: Some(Part { step, seconds: if let Reel::Video(s) = reel { Some(s) } else { None }, fit: room }),
        };
        match app.film_thumbs.get(&want.key()) {
            Some((Some(t), came)) => {
                put(Pic::Thumb(t.clone()), 1, t.px, d, 2);
                let k = if time.is_zero() { 1.0 } else { now.saturating_duration_since(*came).as_secs_f32() / time.as_secs_f32() };
                if k < 1.0 {
                    fading = true;
                    put(Pic::Fade(((1.0 - k) * FADES as f32).ceil().clamp(1.0, FADES as f32) as u8), CELL + step, t.px, d, 3);
                }
            }
            // (no picture there: the cell stays empty)
            Some((None, _)) => {}
            None => wants.push((step, want)),
        }
    }
    app.film.places = places;
    // a video's from the start on; the pages nearest to the one shown first
    if matches!(reel, Reel::Pages(_)) {
        wants.sort_by_key(|(page, _)| page.abs_diff(at));
    }
    // the large picture first, and nothing for files only passed by
    let rested = app.film.rested(now) && !app.preview_waiting;
    if !rested {
        wants.clear();
    } else if app.film.slow {
        wants.truncate(1);
    }
    if rested && !std::mem::replace(&mut app.film.ahead, true) && wide && !steps.is_empty() {
        // the large pictures of the positions beside: known only now
        app.preview_asked = None;
    }
    let tx = app.tx.clone();
    app.film_thumbs.ask(wants.into_iter().map(|w| w.1).collect(), move |k, t| {
        let _ = tx.send(crate::app::Msg::Film(k, t));
    });
    app.film.moving = !rested || fading || sliding || app.film_thumbs.pending();
    picture
}
