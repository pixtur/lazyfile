//! The film strip below the wide preview (`src/film.rs` says which thumbnails).
use super::*;
use crate::film::{self, Cell};
use crate::preview::{clock, video_time, Part};
use crate::strip::{Pic, Place, FADES, GAP};
use crate::thumbs::Want;

/// The rows the picture above keeps at least.
const ABOVE: u16 = 12;
/// Placements of the cells' background: beyond those the picture strip numbers.
const CELL: u32 = 1 << 30;

/// Whether a file read wide may have the strip, with `rows` left below its facts.
pub(super) fn has_film(app: &App, columns: u16, rows: u16) -> bool {
    app.cfg.film_strip && app.reading && app.image_mode == ImageMode::Direct && app.picker.is_some() && app.archive.is_none() && matches!(app.mode, Mode::Normal | Mode::Search(_) | Mode::Confirm { .. } | Mode::Input { .. }) && columns >= 40 && rows >= ABOVE + 5
}

/// Cuts the strip off the bottom of `body` for a video `seconds` long with a picture of
/// `px`, and draws it; returns what is left for the picture.
pub(super) fn draw_film(f: &mut Frame, body: Rect, app: &mut App, e: &crate::listing::Entry, seconds: f64, px: (u32, u32)) -> Rect {
    let Some(font) = app.picker.as_ref().map(|p| (p.font_size().width.max(1), p.font_size().height.max(1))) else { return body };
    let (now, time) = (std::time::Instant::now(), app.cfg.layout_transition());
    let cell = Cell::of(body.width, body.height, font, px.0.max(1) as f32 / px.1.max(1) as f32);
    let steps = film::positions(seconds, cell.fits);
    if app.film.show(&e.path, e.modified, steps.clone(), now) {
        app.film.slow = app.slow_drive(&e.path);
    }
    let (fw, fh) = (font.0 as u32, font.1 as u32);
    let width = ((steps.len() as u32 * (cell.w + GAP) - GAP).div_ceil(fw) as u16).min(body.width);
    let strip = Rect { y: body.bottom() - cell.rows - 2, height: cell.rows + 2, width, ..body };
    let at = app.preview_offset(&e.path) as u32;
    let on = film::nearest(&steps, at);

    // the film: there before any thumbnail is
    let holes: String = "▪ ".chars().cycle().take(width as usize).collect();
    let mut rows = vec![Line::raw(""); strip.height as usize];
    rows[0] = Line::styled(holes.clone(), fg(OVERLAY0));
    rows[strip.height as usize - 1] = Line::styled(holes, fg(OVERLAY0));
    f.render_widget(Paragraph::new(rows).style(Style::default().bg(MANTLE)), strip);
    // the time over the current one
    let label = Line::from(vec![Span::styled(format!(" {}", clock(video_time(at, seconds))), fg(LAVENDER).bold()), Span::styled(format!(" / {} ", clock(seconds)), fg(SUBTEXT))]).style(Style::default().bg(MANTLE));
    let w = (label.width() as u16).min(body.width);
    let middle = ((on as u32 * (cell.w + GAP) + cell.w / 2) / fw) as u16;
    // (within the film; a short one gives it the room beside)
    let x = middle.saturating_sub(w / 2).min(width.max(w) - w);
    f.render_widget(Paragraph::new(label), Rect { x: body.x + x, y: strip.y, width: w, height: 1 });

    let y = (strip.y as u32 + 1) * fh + (cell.rows as u32 * fh - cell.h) / 2;
    let room = cell.room();
    let mut places = Vec::new();
    let mut fading = false;
    let mut wants: Vec<Want> = Vec::new();
    for (i, &step) in steps.iter().enumerate() {
        let x = body.x as u32 * fw + i as u32 * (cell.w + GAP);
        let mut put = |pic: Pic, p: u32, (w, h): (u32, u32), z: i32| places.push(Place { pic, p, x: x + cell.w.saturating_sub(w) / 2, y: y + cell.h.saturating_sub(h) / 2, w, h, cut: 0, z });
        put(if i == on { Pic::Active } else { Pic::Cell }, CELL + i as u32, (cell.w, cell.h), 0);
        let want = Want {
            path: e.path.clone(),
            modified: e.modified,
            size: e.size,
            kind: e.kind,
            encode: if app.takes_jpeg { crate::preview::Encode::PngOrJpeg } else { crate::preview::Encode::Png },
            side: room.0.max(room.1),
            keep: false,
            part: Some(Part { step, seconds, fit: room }),
        };
        match app.film_thumbs.get(&want.key()) {
            Some((Some(t), came)) => {
                put(Pic::Thumb(t.clone()), 1, t.px, 2);
                let k = if time.is_zero() { 1.0 } else { now.saturating_duration_since(*came).as_secs_f32() / time.as_secs_f32() };
                if k < 1.0 {
                    fading = true;
                    put(Pic::Fade(((1.0 - k) * FADES as f32).ceil().clamp(1.0, FADES as f32) as u8), CELL + i as u32, t.px, 3);
                }
            }
            // (no picture there: the cell stays empty)
            Some((None, _)) => {}
            None => wants.push(want),
        }
    }
    app.film.places = places;
    // the large picture first, and nothing for files only passed by
    let rested = app.film.rested(now) && !app.preview_waiting;
    if !rested {
        wants.clear();
    } else if app.film.slow {
        wants.truncate(1);
    }
    if rested && !std::mem::replace(&mut app.film.ahead, true) {
        // the large pictures of the positions beside: known only now
        app.preview_asked = None;
    }
    let tx = app.tx.clone();
    app.film_thumbs.ask(wants, move |k, t| {
        let _ = tx.send(crate::app::Msg::Film(k, t));
    });
    app.film.moving = !rested || fading || app.film_thumbs.pending();
    Rect { height: body.height - strip.height - 1, ..body }
}
