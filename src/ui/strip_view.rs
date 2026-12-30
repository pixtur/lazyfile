//! The picture strip beside the wide preview (`src/strip.rs` says where things are).
use super::*;
use crate::strip::{self, Cells, Pic};
use crate::thumbs::{self, Want};

/// Columns between the strip and the preview.
const SPACE: u16 = 2;

/// Cuts the strip off the wide preview's `area` and draws it while a picture, video or PDF
/// is read in a list; returns what is left for the file.
pub(super) fn draw_strip(f: &mut Frame, area: Rect, app: &mut App) -> Rect {
    let font = app.picker.as_ref().map(|p| (p.font_size().width.max(1), p.font_size().height.max(1)));
    let on = app.cfg.picture_strip && app.reading && app.image_mode == ImageMode::Direct && matches!(app.mode, Mode::Normal | Mode::Confirm { .. } | Mode::Input { .. }) && app.search().is_none() && app.archive.is_none() && area.width >= 60 && area.height >= 10;
    let shows = app.focused().is_some_and(|e| thumbs::has_picture(e.kind));
    let (Some(font), true, true) = (font, shows, on) else {
        app.strip.leave();
        return area;
    };
    let cells = Cells::of(area, font);
    let width = cells.columns(font);
    let left = Rect { x: area.x + width + SPACE, width: area.width - width - SPACE, ..area };
    let room = cells.side.saturating_sub(2 * strip::INSET).max(1);

    let (now, time) = (std::time::Instant::now(), app.cfg.layout_transition());
    let cursor = app.cursor;
    let folder = app.cwd.clone();
    if let Some(e) = app.focused().cloned() {
        // (whether the file focused before is still in the list, beside where it was)
        let before = app.strip.focused_before();
        let still = |k: usize| before.as_ref().is_some_and(|b| (k.saturating_sub(1)..=k + 1).any(|r| app.view.get(r).and_then(|&i| app.entries.get(i)).is_some_and(|e| e.path == *b)));
        app.strip.focus(&e.path, cursor, app.view.len(), still);
    }
    let pos = app.strip.advance(&folder, cursor, now, time);
    let square = (cells.side, cells.side);
    // the highlight stays in the middle, the cells slide through it
    let mut places: Vec<_> = cells.place(Pic::Active, 1, square, cells.y(0.0), 1).into_iter().collect();
    let mut fading = false;
    let around = (area.height as u32 * font.1 as u32 / (cells.side + strip::GAP) / 2 + 2) as usize;
    let first = (pos.floor() as usize).saturating_sub(around);
    for r in first..first + 2 * around + 2 {
        if r >= app.view.len() {
            break;
        }
        // (a folder line has none)
        let Some(item) = app.row(r) else { continue };
        let y = cells.y(app.strip.offset(r));
        let bottom = y + cells.side as i32;
        if bottom <= cells.top as i32 || y >= cells.bottom as i32 {
            continue;
        }
        // what is drawn as text: the whole rows inside the cell
        let (fh, top) = (font.1 as i32, y.max(cells.top as i32));
        let (y0, y1) = ((top + fh - 1) / fh, bottom.min(cells.bottom as i32) / fh);
        let card = Rect { x: area.x + 1, y: y0 as u16, width: width - 1, height: (y1 - y0).max(0) as u16 };
        if app.selection.contains(&item.path) && card.height > 0 {
            f.render_widget(Paragraph::new(vec![Line::styled("▌", fg(YELLOW)); card.height as usize]), Rect { x: area.x, width: 1, ..card });
        }
        if let Some((Some(t), came)) = app.thumbs.get(&(item.path.clone(), item.modified, room, None)) {
            places.extend(cells.place(Pic::Cell, r as u32 + 1, square, y, 0));
            places.extend(cells.place(Pic::Thumb(t.clone()), 1, t.px, y, 2));
            let k = if time.is_zero() { 1.0 } else { now.saturating_duration_since(*came).as_secs_f32() / time.as_secs_f32() };
            if k < 1.0 {
                fading = true;
                let step = ((1.0 - k) * strip::FADES as f32).ceil().clamp(1.0, strip::FADES as f32) as u8;
                places.extend(cells.place(Pic::Fade(step), r as u32 + 1, t.px, y, 3));
            }
            continue;
        }
        // not read yet, or nothing to show: a card with its icon and name
        f.render_widget(Block::default().style(Style::default().bg(SURFACE0)), card);
        let color = crate::theme::file_color(&item.name, item.kind);
        let mut lines = vec![Line::styled(file_icon(&item.name, item.kind).to_string(), fg(color)).centered()];
        if card.height > 1 {
            lines.push(Line::styled(trunc_middle(&item.name, card.width as usize), fg(SUBTEXT)).centered());
        }
        let above = (card.height as usize).saturating_sub(lines.len()) as u16 / 2;
        f.render_widget(Paragraph::new(lines), Rect { y: card.y + above, height: card.height - above, ..card });
    }
    app.strip.places = places;
    app.strip.active = true;
    ask(app, room);
    // (also while thumbnails are on their way: they fade in the moment they come)
    app.strip.moving = !app.strip.settled(cursor) || fading || app.thumbs.pending();
    left
}

/// Ask for the thumbnails around the focus, the nearest first.
fn ask(app: &mut App, side: u32) {
    // a phone or a network drive answers slowly: only the next ones
    let slow = app.strip_slow();
    let (before, after) = if slow { (1, 3) } else { (strip::BEFORE, strip::AFTER) };
    let encode = if app.takes_jpeg { crate::preview::Encode::PngOrJpeg } else { crate::preview::Encode::Png };
    let keep = !slow && app.on_own_disk(&app.cwd);
    let mut wants = Vec::new();
    for d in 0..=before.max(after) {
        let next = (d <= after).then(|| app.cursor + d);
        let prev = if d > 0 && d <= before { app.cursor.checked_sub(d) } else { None };
        for e in [next, prev].into_iter().flatten().filter_map(|r| app.row(r)) {
            if thumbs::has_picture(e.kind) && !e.is_dir && !e.broken {
                wants.push(Want { path: e.path.clone(), modified: e.modified, size: e.size, kind: e.kind, encode, side, keep, part: None });
            }
        }
    }
    let tx = app.tx.clone();
    app.thumbs.ask(wants, move |k, t| {
        let _ = tx.send(crate::app::Msg::Thumb(k, t));
    });
}
