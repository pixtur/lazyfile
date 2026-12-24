//! The picture strip beside the wide preview (`src/strip.rs` says where things are).
use super::*;
use crate::strip::{self, Large, Pic, Px};
use crate::thumbs::{self, Want};

/// Columns between the preview and the strip.
const GAP: u16 = 2;

/// Cuts the strip off the wide preview's `area` and draws it while a picture, video or PDF
/// is read in a list; returns what is left for the file.
pub(super) fn draw_strip(f: &mut Frame, area: Rect, app: &mut App) -> Rect {
    let font = app.picker.as_ref().map(|p| (p.font_size().width.max(1), p.font_size().height.max(1)));
    let on = app.cfg.picture_strip && app.reading && app.image_mode == ImageMode::Direct && matches!(app.mode, Mode::Normal) && app.archive.is_none() && area.width >= 70 && area.height >= 10;
    let focused = app.focused().filter(|e| thumbs::has_picture(e.kind)).cloned();
    let (Some(font), Some(e), true) = (font, focused, on) else {
        app.strip.leave();
        return area;
    };
    let width = (area.width / 5).clamp(14, 30);
    let left = Rect { width: area.width - width - GAP, ..area };
    // the first column marks what is selected
    let col = Rect { x: area.right() - width, width, ..area };
    let inner = Rect { x: col.x + 1, width: width - 1, ..col };

    let (now, time) = (std::time::Instant::now(), app.cfg.layout_transition());
    let cursor = app.cursor;
    let folder = app.cwd.clone();
    let pos = app.strip.advance(&folder, cursor, now, time);
    let within = Px::of(inner, font);
    let row = font.1 as f32;
    let mut places = Vec::new();
    let mut fading = false;
    let first = (pos.floor() as usize).saturating_sub(30);
    for r in first..first + 62 {
        let Some(item) = app.row(r) else { break };
        let slot = strip::slot(within, r as f32 - pos, row);
        if slot.y + slot.h <= within.y || slot.y >= within.y + within.h {
            continue;
        }
        // in cells, for what is drawn as text
        // (within the box: a card doesn't touch the next)
        let cell = |v: f32, size: u16| (v / size as f32).round().max(0.0) as u16;
        let (y0, y1) = (((slot.y / row).ceil().max(0.0) as u16).max(inner.y), (((slot.y + slot.h) / row).floor().max(0.0) as u16).min(inner.bottom()));
        let card = Rect { x: cell(slot.x, font.0), y: y0, width: cell(slot.w, font.0), height: y1.saturating_sub(y0) }.intersection(inner);
        if card.height == 0 {
            continue;
        }
        if app.selection.contains(&item.path) {
            f.render_widget(Paragraph::new(vec![Line::styled("▌", fg(YELLOW)); card.height as usize]), Rect { x: col.x, width: 1, ..card });
        }
        let known = app.thumbs.get(&(item.path.clone(), item.modified));
        if let Some((Some(t), came)) = known {
            let at = slot.fit(t.px);
            // (its number tells the tiles over different pictures apart)
            places.extend(strip::place(Pic::Thumb(t.clone()), 1, t.px, at, within, font, 1));
            let k = if time.is_zero() { 1.0 } else { now.saturating_duration_since(*came).as_secs_f32() / time.as_secs_f32() };
            if k < 1.0 {
                fading = true;
                let step = ((1.0 - k) * strip::TILES as f32).ceil().clamp(1.0, strip::TILES as f32) as u8;
                places.extend(strip::place(Pic::Tile(step), t.n + 1, (8, 8), at, within, font, 2));
            }
            continue;
        }
        // not read yet, or nothing to show: a card with its icon and name
        f.render_widget(Block::default().style(Style::default().bg(SURFACE0)), card);
        let color = crate::theme::file_color(&item.name, item.kind);
        let mut lines = vec![Line::styled(file_icon(&item.name, item.kind).to_string(), fg(color)).centered()];
        if card.height > 1 && card.width > 4 {
            lines.push(Line::styled(trunc_middle(&item.name, card.width as usize - 2), fg(SUBTEXT)).centered());
        }
        let top = (card.height as usize).saturating_sub(lines.len()) as u16 / 2;
        f.render_widget(Paragraph::new(lines), Rect { y: card.y + top, height: card.height - top, ..card });
    }

    // the large picture: the thumbnail grows out of the strip into its place
    let thumb = app.thumbs.get(&(e.path.clone(), e.modified)).and_then(|t| t.0.clone());
    let sharp = app.preview.as_ref().is_some_and(|p| p.path == e.path && p.encoded.is_some());
    let (large, k) = app.strip.step(&e.path, thumb.is_some(), sharp, cursor, now, time);
    if let Some(t) = thumb.filter(|_| k > 0.0 && large != Large::Sharp) {
        let body = if app.strip.body.width > 0 { app.strip.body.intersection(left) } else { left };
        let room = (body.width as u32 * font.0 as u32, body.height as u32 * font.1 as u32);
        let size = strip::shown_size(t.full, room, app.cfg.preview_enlarge);
        let (cols, rows) = crate::kitty::fit(size, body, font);
        let to = Px::of(Rect { width: cols, height: rows, ..body }, font);
        let at = strip::slot(within, 0.0, row).fit(t.px).lerp(to, k);
        places.extend(strip::place(Pic::Thumb(t.clone()), 2, t.px, at, Px::of(area, font), font, 3));
    }
    app.strip.large = large;
    app.strip.places = places;
    app.strip.active = true;
    ask(app);
    // (also while thumbnails are on their way: they fade in the moment they come)
    app.strip.moving = pos != cursor as f32 || large == Large::Keep || fading || app.thumbs.pending();
    left
}

/// Ask for the thumbnails around the focus, the nearest first.
fn ask(app: &mut App) {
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
                wants.push(Want { path: e.path.clone(), modified: e.modified, size: e.size, kind: e.kind, encode, keep });
            }
        }
    }
    let tx = app.tx.clone();
    app.thumbs.ask(wants, move |k, t| {
        let _ = tx.send(crate::app::Msg::Thumb(k, t));
    });
}
