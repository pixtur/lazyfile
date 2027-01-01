//! The other list (two panels), the jump list, the sidebar (while searching).
use super::*;
use crate::app::groups::PanelRow;

/// A folder line of a collection in the other list, quieter than in the active one.
fn other_group_row(app: &App, p: &crate::app::Panel, g: &crate::app::groups::Group, w: usize, focus: bool) -> Line<'static> {
    let bg = if focus { other_cursor_bg() } else { BASE };
    let n = g.rows.len();
    let picked = g.rows.iter().filter(|&&i| app.selection.contains(&p.entries[i].path)).count();
    let note = if picked > 0 { format!("  {picked} of {n} selected") } else { format!("  {n} file{}", if n == 1 { "" } else { "s" }) };
    let room = w.saturating_sub(4);
    // (narrow: the folder's name matters more)
    let note = if room < note.width() + 16 { String::new() } else { note };
    let (above, last) = g.name.rsplit_once('/').map_or((String::new(), g.name.as_str()), |(a, l)| (format!("{a}/"), l));
    let last = format!("{last}/");
    let color = if g.gone { RED } else { TEXT };
    let room = room.saturating_sub(note.width());
    let folder = if above.is_empty() { Vec::new() } else { crate::ui::folder_spans(&above, &last, room, fg(blend(color, BASE, 0.6)), bg) };
    let left = room.saturating_sub(folder.iter().map(|s| s.width()).sum());
    let mut v = vec![Span::raw(" "), Span::styled(if app.is_collapsed(g) { "▸ " } else { "▾ " }, fg(OVERLAY0))];
    v.extend(folder);
    v.push(Span::styled(trunc_middle(&last, left), fg(color).bold()));
    v.push(Span::styled(note, if picked > 0 { fg(YELLOW) } else { fg(blend(TEXT, bg, 0.4)).italic() }));
    let used: usize = v.iter().map(|s| s.width()).sum();
    v.push(Span::raw(" ".repeat(w.saturating_sub(used))));
    fade_spans(&mut v, bg, 0.85);
    if picked == n {
        v[0] = Span::styled("•", fg(YELLOW));
    }
    Line::from(v).style(Style::default().bg(bg))
}

/// The other list of two panels (narrow): the folder M and C send to, names only.
pub(super) fn draw_panel(f: &mut Frame, area: Rect, app: &mut App) {
    if across(app).is_none() {
        app.across_shot = None;
    }
    let Some(p) = &app.panel else { return };
    let ic = icons();
    // framed like the active list, in quiet colors; its bookmark as a tab in the title. Tab:
    // this list was the active one, its frame fades from the active color
    let leaving = across(app).filter(|_| app.across_shot.is_some());
    let was = if app.selection.is_empty() { LAVENDER } else { YELLOW };
    let line_c = leaving.map_or(SURFACE1, |k| blend(SURFACE1, was, k));
    let mut title = vec![Span::raw(" ")];
    title.extend(path_title_of(app, &p.dir, area.width as usize * 3 / 4, leaving.unwrap_or(1.0)));
    // (of its path only the eject icon is clicked: the rest switches to this list)
    if matches!(app.mode, crate::app::Mode::Normal) {
        let clicks = super::list::path_clicks(app, &p.dir, area.width as usize * 3 / 4).into_iter().filter(|(.., c)| matches!(c, crate::app::OnClick::Eject(_)));
        app.hits.areas.extend(clicks.map(|(at, w, c)| (Rect { x: area.x + 2 + at as u16, y: area.y, width: w as u16, height: 1 }, c)));
    }
    title.push(Span::raw(" "));
    let mut block = panel_block(line_c).title(Line::from(title));
    // bottom left, as the active list: its drive's free space, or that it is read-only
    // (where M and C send to: worth knowing before)
    if let Some((free, total, read_only)) = app.panel_free_space() {
        let text = if read_only { "read-only".to_string() } else { format!("{} free", crate::listing::rough_size(free)) };
        if (area.width as usize) > text.width() + 8 {
            let share = if total == 0 { 1.0 } else { free as f64 / total as f64 };
            // quiet, as the rest of this frame; only a drive running low stands out
            let low = !read_only && share < app.cfg.drive_low_free;
            let c = if low { free_color(share, app.cfg.drive_low_free) } else { OVERLAY0 };
            block = block.title_bottom(Line::from(vec![Span::styled("─ ", fg(line_c)), Span::styled(text, fg(c)), Span::raw(" ")]).left_aligned());
        }
    }
    let Some(p) = &app.panel else { return };
    let rows = block.inner(area);
    f.render_widget(block, area);
    app.hits.panel_close = Rect::default();
    let w = rows.width as usize;
    app.hits.panel = area;
    if let Some(e) = &p.error {
        f.render_widget(Paragraph::new(Line::styled(format!("{} {e}", ic.warn), fg(RED))), rows);
        return;
    }
    // its own filter (kept from when it was the active list)
    let shown = app.other_rows(p);
    if shown.is_empty() {
        f.render_widget(Paragraph::new(Line::styled(if p.reading() { " reading…" } else if !p.entries.is_empty() && p.filter.is_empty() { going_or_hidden(app, &p.entries) } else if p.filter.is_empty() { " empty" } else { " no match" }, fg(OVERLAY0))), rows);
        return;
    }
    let h = rows.height as usize;
    // its cursor stays in view (unless the mouse scrolled away)
    let focus_at = p.focus.as_ref().and_then(|n| shown.iter().position(|r| match r {
        PanelRow::Folder(g) => g.id() == *n,
        PanelRow::Item(e, _) => e.name == *n || e.path.as_os_str() == n.as_str(),
    }));
    let mut offset = p.offset.min(shown.len().saturating_sub(h));
    if let Some(at) = focus_at.filter(|_| !p.scrolled) {
        if at < offset {
            offset = at;
        } else if at >= offset + h {
            offset = at + 1 - h;
        }
    }
    let fade_out = across(app);
    // Tab: this list was the active one; while it narrows it is drawn as it last was, and
    // changes into the other list's look on the way
    if let (Some(k), Some((shot, fixed))) = (fade_out, app.across_shot.as_ref()) {
        let focus_row = focus_at.and_then(|a| a.checked_sub(offset));
        let lines: Vec<Line> = shot.iter().take(h).enumerate().map(|(i, l)| leaving_row(l, fixed.get(i).copied().unwrap_or(0), w, k, Some(i) == focus_row)).collect();
        f.render_widget(Paragraph::new(lines), rows);
        scrollbar(f, &mut Vec::new(), Rect { y: rows.y, height: rows.height, ..area }, crate::app::Scrolls::Panel, [shown.len(), h, offset], line_c);
        return;
    }
    let now = SystemTime::now();
    let lines: Vec<Line> = shown
        .iter()
        .enumerate()
        .skip(offset)
        .take(h)
        .map(|(i, row)| {
            let (e, below) = match row {
                PanelRow::Item(e, below) => (*e, *below),
                PanelRow::Folder(g) => return other_group_row(app, p, g, w, Some(i) == focus_at),
            };
            // one column in from the frame; as in the list: the icon, names gray with a
            // hint of their kind, folders bold, the extension shaded, hidden ones dimmed
            let w = w.saturating_sub(1);
            let label = if e.is_dir { format!("{}/", e.name) } else { e.name.clone() };
            let icon = file_icon(&e.name, e.kind);
            let icon_w = icon.width() + 1;
            let dim = |c: Color| if e.hidden { blend(c, BASE, 0.55) } else { c };
            let mut style = fg(dim(name_tint(e.kind)));
            if e.is_dir {
                style = style.bold();
            }
            // where its cursor is: a faint bar (it isn't the active list)
            let mut bg = BASE;
            if Some(i) == focus_at {
                bg = other_cursor_bg();
            }
            // arrivals glow, as in the list
            if let Some(t) = app.flash.get(&e.path) {
                let k = 1.0 - t.elapsed().as_secs_f32() / FLASH.as_secs_f32();
                bg = blend(GREEN, BASE, 0.45 * k.max(0.0));
            }
            let lead = |room: usize| {
                // (below a folder line: set in)
                let indent = if below { 2.min(room) } else { 0 };
                let room = room - indent;
                let mut v = vec![Span::raw(" "), Span::styled(icon.to_string(), fg(dim(crate::theme::file_color(&e.name, e.kind)))), if app.twin(&e.path) { Span::styled("•", fg(TEAL)) } else { Span::raw(" ") }];
                let names = name_spans(&label, e.is_dir, room, style, bg);
                let used: usize = names.iter().map(|s| s.width()).sum();
                v.extend(names);
                v.push(Span::raw(" ".repeat(room.saturating_sub(used))));
                v.insert(1, Span::raw(" ".repeat(indent)));
                // a little quieter than the active list
                fade_spans(&mut v, bg, 0.85);
                // selected: a yellow dot in the gap before the icon, in full (the
                // selection stays in sight while the other list is active)
                // in a queued operation: its mark there instead (in full too)
                if app.selection.contains(&e.path) {
                    v[0] = Span::styled("•", fg(YELLOW));
                } else if let Some(now) = app.busy(&e.path) {
                    v[0] = busy_mark(now, bg);
                } else if app.selected_through(&e.path).is_some() {
                    v[0] = Span::styled("•", fg(blend(YELLOW, bg, 0.7)));
                }
                v
            };
            let mut row = lead(w.saturating_sub(icon_w));
            // two panels switching: this list was the wide one; its size and date fade
            // out while there's room for them
            if let Some(k) = fade_out.filter(|_| w >= icon_w + 9 + 2 + 16 + 12) {
                let b = if e.is_dir { match app.sizes.get(&e.path) { crate::sizes::Size::Exact(b) | crate::sizes::Size::Estimate(b) => Some(b), _ => None } } else { Some(e.size) };
                let mut right = b.map_or_else(|| vec![Span::raw(" ".repeat(9))], |b| size_cell(&app.cfg, b, false, e.is_dir, 9, |c| c));
                right.push(Span::raw("  "));
                right.push(Span::styled(format!("{:>16}", e.modified.map(|t| dates::list(t, now)).unwrap_or_default()), fg(blend(TEXT, BASE, 0.5))));
                fade_spans(&mut right, bg, 1.0 - k);
                row = lead(w - icon_w - 9 - 2 - 16);
                row.extend(right);
            }
            // (only remembered: not read from the disk yet)
            if p.reading() {
                fade_spans(&mut row, bg, 0.5);
            }
            Line::from(row).style(Style::default().bg(bg))
        })
        .collect();
    f.render_widget(Paragraph::new(lines), rows);
    let mut bars = Vec::new();
    scrollbar(f, &mut bars, Rect { y: rows.y, height: rows.height, ..area }, crate::app::Scrolls::Panel, [shown.len(), h, offset], line_c);
    let marks = list_marks(app, shown.iter().map(|r| match r {
        PanelRow::Item(e, _) => e.path.as_path(),
        PanelRow::Folder(_) => std::path::Path::new(""),
    }));
    scroll_ticks(f, rows.x + rows.width.saturating_sub(1), rows, shown.len(), &marks);
    app.hits.scrollbars.extend(bars);
    app.hits.panel_offset = offset;
}

/// The narrowest the names get while the size and date still show in a leaving row.
/// A row of the list that was active, as last drawn, `k` of the way (0…1) into being a row
/// of the other list, `w` wide:
/// - the right columns (size, bar, date; `fixed` wide) stay at the right and fade into the
///   row's own background; they never cut the name: as the row narrows they get only the
///   room beside it, losing their left part first and fading the more of them is gone;
/// - the notes after a name (`(empty)`, …, in italics) and the cursor's or a selection's
///   mark at the left fade out;
/// - the names fade to the other list's quieter look; the cursor bar to its faint bar, the
///   other rows' ground (a selection) to the plain one; the cursor row's lifted colors
///   ([`lift`]) come back down;
/// - what doesn't fit is cut at the right.
pub(super) fn leaving_row(line: &Line<'static>, fixed: usize, w: usize, k: f32, focus: bool) -> Line<'static> {
    let bg0 = line.style.bg.unwrap_or(BASE);
    let bg = blend(if focus { other_cursor_bg() } else { BASE }, bg0, k);
    let total: usize = line.spans.iter().map(|s| s.width()).sum();
    let left_w = total.saturating_sub(fixed);
    // split where the right columns begin (they are spans of their own)
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let mut at = 0;
    for s in &line.spans {
        if at < left_w { left.push(s.clone()) } else { right.push(s.clone()) }
        at += s.width();
    }
    // the name (and its notes) as wide as it is, the right columns in the room beside it
    // (a space between): their right part shows, fainter the less of them is left
    let text: String = left.iter().map(|s| s.content.as_ref()).collect();
    let name_w = text.trim_end().width();
    let shown = fixed.min(w.saturating_sub(name_w + 1));
    let alpha = if fixed == 0 { 0.0 } else { (1.0 - k) * shown as f32 / fixed as f32 };
    // the cursor row was lifted: back down on the way (before the fades, which blend)
    if focus {
        for s in left.iter_mut().chain(right.iter_mut()) {
            if let Some(c) = s.style.fg {
                s.style.fg = Some(blend(unlift(c), c, k));
            }
        }
    }
    for s in left.iter_mut() {
        if s.style.add_modifier.contains(Modifier::ITALIC) || s.content == "▌" {
            fade_spans(std::slice::from_mut(s), bg, 1.0 - k);
        }
    }
    fade_spans(&mut left, bg, 1.0 - 0.15 * k);
    let names_w = if alpha > 0.0 { w - shown } else { w };
    let mut spans = clip_spans(left, names_w);
    if alpha > 0.0 {
        let mut right = skip_spans(right, fixed - shown);
        fade_spans(&mut right, bg, alpha);
        spans.extend(right);
    }
    Line::from(spans).style(Style::default().bg(bg))
}

/// Spans without their first `n` columns.
fn skip_spans(spans: Vec<Span<'static>>, n: usize) -> Vec<Span<'static>> {
    let mut out = Vec::with_capacity(spans.len());
    let mut skipped = 0;
    for s in spans {
        if skipped >= n {
            out.push(s);
            continue;
        }
        let mut text = String::new();
        for c in s.content.chars() {
            if skipped < n {
                skipped += c.width().unwrap_or(0);
            } else {
                text.push(c);
            }
        }
        if !text.is_empty() {
            out.push(Span::styled(text, s.style));
        }
    }
    out
}

/// Spans cut (or padded with spaces) to `w` columns.
fn clip_spans(spans: Vec<Span<'static>>, w: usize) -> Vec<Span<'static>> {
    let mut out = Vec::with_capacity(spans.len());
    let mut used = 0;
    for s in spans {
        let sw = s.width();
        if used + sw <= w {
            used += sw;
            out.push(s);
            continue;
        }
        let mut text = String::new();
        for c in s.content.chars() {
            let cw = c.width().unwrap_or(0);
            if used + cw > w {
                break;
            }
            used += cw;
            text.push(c);
        }
        out.push(Span::styled(text, s.style));
        break;
    }
    if used < w {
        out.push(Span::raw(" ".repeat(w - used)));
    }
    out
}

/// `` ` ``: the jump list, in a column on the left, one row each: the number (for
/// bookmarks), the name, then where it is (shaded). The first row is where it was
/// opened; then the bookmarks, the drives and the history, each under a heading.
/// How many folders `p` holds (the hidden ones when they show), counted up to 1000; not on
/// a network drive (nothing waits on it).
fn subfolders(p: &Path, hidden: bool) -> Option<usize> {
    if crate::sizes::is_remote(p) {
        return None;
    }
    let rd = std::fs::read_dir(p).ok()?;
    Some(rd.flatten().take(1000).filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && (hidden || !e.file_name().to_string_lossy().starts_with('.'))).count())
}

pub(super) fn draw_history(f: &mut Frame, area: Rect, app: &mut App) {
    app.hits.jump_rows.clear();
    let Mode::History(h) = &app.mode else { return };
    let (cursor, filter, origin) = (h.cursor, h.filter.clone(), h.origin.clone());
    // sending (M / C): the title in the color of what it does
    let sending = h.send.as_ref().map(|s| s.moving);
    let typed = crate::app::is_typed_path(&filter);
    let rows = app.jump_rows();
    let accent = match sending {
        Some(true) => PEACH,
        Some(false) => GREEN,
        // (focused: orange, as the command panel)
        None => PEACH,
    };
    app.hits.jump_eject.clear();
    // (free at the left: a column at the edge, one for the cursor's mark; at the right the
    // gap to the list)
    let inner = Rect { x: area.x + 2, y: area.y + 1, width: area.width.saturating_sub(3), height: area.height.saturating_sub(1) };
    let w = inner.width as usize;
    // no frame, a line free above. What Enter does (lit: this has the keys), and behind it
    // what's typed: it filters the rows, or is a path to go to
    let verb = h.send.as_ref().map_or_else(|| "Go to".to_string(), |s| s.title(&app.count_of(&s.sources)));
    let top_w = w.saturating_sub(EJECT_W as usize + 1);
    let verb = trunc(&verb, top_w.saturating_sub(16).max(5));
    let ic = icons();
    let mut top = vec![Span::styled(verb, fg(accent).bold()), Span::styled(format!(" {} ", ic.search), fg(accent))];
    if filter.is_empty() {
        // (the cursor before the hint's first character)
        let hint = fg(blend(OVERLAY0, BASE, 0.7)).italic();
        top.push(Span::styled("n", super::footer::at_cursor(hint)));
        top.push(Span::styled("ame or path", hint));
    } else {
        let room = top_w.saturating_sub(1 + top.iter().map(|s| s.width()).sum::<usize>());
        top.push(Span::styled(trunc_start(&filter, room), fg(if rows.is_empty() { RED } else { TEXT }).bold()));
        top.push(Span::styled(" ", super::footer::at_cursor(fg(TEXT))));
    }
    let line = Rect { height: inner.height.min(1), ..inner };
    f.render_widget(Paragraph::new(Line::from(top)), Rect { width: top_w as u16, ..line });
    // at its end, above the stars: closes it
    if w >= EJECT_MIN {
        let close = Rect { x: line.right() - EJECT_W, width: EJECT_W + 1, ..line };
        f.render_widget(Paragraph::new(Span::styled(" ×", fg(blend(SUBTEXT, BASE, 0.6)))), close);
        app.hits.areas.push((close, crate::app::OnClick::CloseJump));
    }
    // (gone into a folder: it first, its subfolders hang from it)
    let drilled = rows.first().is_some_and(|r| r.kind == JumpKind::Drilled);
    let tree_c = blend(accent, BASE, 0.45);
    let above = 2 + drilled as u16;
    let area_rows = Rect { y: inner.y + above, height: inner.height.saturating_sub(above), ..inner };
    if rows.is_empty() {
        f.render_widget(Paragraph::new(Line::styled("no match", fg(OVERLAY0))), area_rows);
        return;
    }
    // the cursor's mark goes in the free column, as in the lists: what the rows say
    // starts where the headings do (a folder gone into: its tree hangs there)
    let out = usize::from(!drilled);
    let area_rows = Rect { x: area_rows.x - out as u16, width: area_rows.width + out as u16, ..area_rows };
    // the number column only when a bookmark has one (or for the collection's icon)
    let gutter = if rows.iter().any(|r| r.key.is_some() || r.kind == JumpKind::Collection) { 2 } else { 0 };
    let section = |k: JumpKind| match k {
        JumpKind::Collection | JumpKind::Bookmark(_) | JumpKind::Add => Some("bookmarks"),
        JumpKind::Drive => Some("drives"),
        JumpKind::Recent => Some("recent"),
        JumpKind::Found => Some("found"),
        JumpKind::Here | JumpKind::Typed | JumpKind::Drilled | JumpKind::Sub => None,
    };
    // the shown lines: a heading where a section starts, then its rows
    let mut lines: Vec<(Option<usize>, Line)> = Vec::new();
    let mut last: Option<&str> = None;
    // (row, where in it, how wide, the drive): notes that can be clicked
    let mut notes: Vec<(usize, u16, u16, std::path::PathBuf)> = Vec::new();
    // (not while it is asked where to move or copy)
    let can_star = matches!(&app.mode, Mode::History(h) if h.send.is_none());
    for (i, r) in rows.iter().enumerate() {
        // where you are, with nothing typed: no row (the list shows it already; the cursor
        // there means no row is focused)
        if r.kind == JumpKind::Here && filter.is_empty() {
            continue;
        }
        if let Some(s) = section(r.kind)
            && last != Some(s)
        {
            last = Some(s);
            // (an empty line before each section but the first)
            if !lines.is_empty() {
                lines.push((None, Line::raw("")));
            }
            let head = format!("{s} ");
            lines.push((None, Line::from(vec![Span::raw(" ".repeat(out)), Span::styled(head.clone(), fg(blend(accent, BASE, 0.7))), Span::styled("─".repeat(w.saturating_sub(head.width())), fg(blend(accent, BASE, 0.25)))])));
        }
        // (the collection: under the same heading, a line between it and the bookmarks)
        if r.kind == JumpKind::Collection && i > 0 && matches!(rows[i - 1].kind, JumpKind::Bookmark(_)) {
            lines.push((None, Line::raw("")));
        }
        let bg = if i == cursor { cursor_bg() } else { BASE };
        let dim = fg(blend(OVERLAY0, bg, 0.85));
        let bright = fg(if i == cursor { TEXT } else { SUBTEXT }).bold();
        let mut spans: Vec<Span> = Vec::new();
        // a folder gone into: its subfolders hang from it
        let tree = r.kind == JumpKind::Sub;
        if tree {
            spans.push(Span::styled(if i + 1 == rows.len() { "└─" } else { "├─" }, fg(tree_c)));
        }
        // the focused row: an orange mark (the folder gone into is the heading: none)
        let marked = i == cursor;
        let heading = r.kind == JumpKind::Drilled;
        // (these never have a number or an icon: no column for it)
        let gutter = if matches!(r.kind, JumpKind::Recent | JumpKind::Found) { 0 } else { gutter };
        if !heading {
            spans.push(Span::styled(if marked { "▌" } else { " " }, fg(accent)));
        }
        if gutter > 0 && !tree && !heading {
            spans.push(match r.key {
                Some(k) => Span::styled(format!("{k} "), fg(accent).bold()),
            // an external drive without a number: its icon there
                None if r.kind == JumpKind::Drive && !icons().drive.is_empty() && app.drives.iter().any(|d| d.root == r.path && !d.internal) => Span::styled(format!("{} ", icons().drive), fg(if marked { TEXT } else { SUBTEXT })),
                None if r.kind == JumpKind::Collection => Span::styled("≡ ", fg(if marked { TEXT } else { SUBTEXT })),
                None => Span::raw("  "),
            });
        }
        let w = (w + out).saturating_sub(if tree { 3 } else if heading { 0 } else { 1 + gutter });
        // a drive that can be ejected: its icon at the right edge
        let ejects = can_eject(app, r) && w >= EJECT_MIN;
        // a bookmark, or a folder that could be one: a star there, to click
        let star = can_star && has_star(r) && w >= EJECT_MIN;
        // the collection: a × there, to empty it
        let clears = can_star && r.kind == JumpKind::Collection && w >= EJECT_MIN;
        let w = if ejects || star || clears { w - EJECT_W as usize } else { w };
        // the focused row: how many folders → shows (not a drive: its free space matters, and
        // it would move away for it)
        let more = if marked && !heading && !matches!(r.kind, JumpKind::Drive | JumpKind::Add) { subfolders(&r.path, app.show_hidden).filter(|n| *n > 0).map(|n| format!("  → {n} folder{}", if n == 1 { "" } else { "s" })).unwrap_or_default() } else { String::new() };
        let w = w.saturating_sub(more.width());
        // the name ends in `/` when it's the folder's own; a bookmark's own name or a
        // drive's label doesn't
        let folder = r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.path.display().to_string());
        let drive = if r.kind == JumpKind::Drive { app.drives.iter().find(|d| d.root == r.path) } else { None };
        let own = r.label != folder || drive.is_some();
        let name = if own { r.label.clone() } else { format!("{folder}/") };
        // a drive: whether it has an index (in a narrow list its free space goes first)
        let free_w = drive.map_or(0, |d| if d.read_only { 11 } else { format!("  {} free", crate::listing::rough_size(d.free)).width() });
        // being written to: that first, and its free space only where there is room for both
        let writing = drive.and_then(|d| app.write_note(d));
        let tight = writing.as_ref().is_some_and(|t| name.width() + t.width() + 4 + free_w > w);
        let free_w = if tight { 0 } else { free_w };
        let note = writing.map(|t| (std::borrow::Cow::Owned(t), false)).or_else(|| drive.and_then(|d| app.index_note(&d.root)).map(|(t, offer)| (t.into(), offer))).filter(|(t, _)| name.width() + t.width() + 4 + free_w <= w);
        let note_w = note.as_ref().map_or(0, |(t, _)| t.width() + 3);
        let w = w.saturating_sub(note_w);
        let here: String = if r.kind == JumpKind::Here || (r.path == origin && !typed && r.kind != JumpKind::Add) {
            " here".into()
        } else if i == 0 && typed && !r.path.is_dir() {
            " not found".into()
        } else if let (Some(_), Ok(rest)) = (drive, r.go.strip_prefix(&r.path)) {
            // where picking it goes back to (its free space keeps its room)
            let room = w.saturating_sub(name.width() + free_w + 4);
            let t = if rest.as_os_str().is_empty() { String::new() } else { cut_middle(&format!("{}/", rest.display()), room) };
            if t.is_empty() { String::new() } else { format!("  → {t}") }
        } else {
            String::new()
        };
        let name = trunc(&name, w.saturating_sub(here.width()));
        // where it is: the parent for a folder's name, the whole path for an own name
        // (a drive: its free space, colored as it runs low; read-only: that)
        let parent_full = if let Some(d) = drive.filter(|_| !tight) {
            if d.read_only { "  read-only".to_string() } else { format!("  {} free", crate::listing::rough_size(d.free)) }
        } else if tight || matches!(r.kind, JumpKind::Collection | JumpKind::Add) || r.label == crate::ui::tilde(&r.path) {
            // (where the collection's file is kept says nothing; the others say it already)
            String::new()
        } else if own {
            format!("  {}", crate::ui::tilde(&r.path))
        } else if r.kind == JumpKind::Sub {
            // (inside a folder gone into: its name says it)
            String::new()
        } else {
            on_drive(app, &r.path).unwrap_or_else(|| crate::app::history_parent(&r.path))
        };
        let room = w.saturating_sub(name.width() + here.width());
        let parent = if own || drive.is_some() {
            if room > 2 { trunc_start(&parent_full, room) } else { String::new() }
        } else {
            cut_middle(&parent_full, room)
        };
        let pad = w.saturating_sub(parent.width() + name.width() + here.width());
        // the filter's matches, underlined in orange (as in the list); an own name puts
        // the name first
        let ranges = |s: &str| if typed || filter.is_empty() { Vec::new() } else { crate::filter::matches(s, &filter).unwrap_or_default() };
        let mark = |text: &str, base: Style, ranges: &[(usize, usize)], skip: usize, spans: &mut Vec<Span>| {
            for (j, c) in text.chars().enumerate() {
                let at = j + skip;
                let st = if ranges.iter().any(|&(a, b)| at >= a && at < b) { base.fg(PEACH).underlined() } else { base };
                match spans.last_mut() {
                    Some(l) if l.style == st => l.content.to_mut().push(c),
                    _ => spans.push(Span::styled(c.to_string(), st)),
                }
            }
        };
        if own {
            // (the collection: how many it holds, fainter)
            let (head, count) = name.split_at(if r.kind == JumpKind::Collection { name.find(" (").unwrap_or(name.len()) } else { name.len() });
            mark(head, if r.kind == JumpKind::Add { dim } else { bright }, &ranges(&r.label), 0, &mut spans);
            mark(count, dim, &ranges(&r.label), head.chars().count(), &mut spans);
            spans.push(Span::styled(here, dim.italic()));
            spans.push(Span::raw(" ".repeat(pad)));
            // at the right, before the free space: away from the name, which is clicked to go
            // there
            if let Some((t, offer)) = note {
                if offer {
                    let x: usize = spans.iter().map(|s| s.width()).sum::<usize>() + 1;
                    notes.push((i, x as u16, t.width() as u16 + 2, r.path.clone()));
                }
                // (what can be done: a little brighter than what is)
                spans.push(Span::styled(format!(" ({t})"), if offer { fg(if marked { LAVENDER } else { blend(LAVENDER, bg, 0.6) }) } else { dim.italic() }));
            }
            let low = drive.filter(|d| !d.read_only).map(|d| free_color(d.free_share(), app.cfg.drive_low_free)).filter(|c| *c != OVERLAY0);
            mark(&parent, low.map_or(dim, |c| dim.fg(c)), &[], 0, &mut spans);
            spans.push(Span::styled(more, dim));        } else {
            // (matched by the name only: underlined there)
            spans.push(Span::styled(parent, dim));
            mark(&name, bright, &ranges(&name), 0, &mut spans);
            spans.push(Span::styled(here, dim.italic()));
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(more, dim));
        }
        if ejects {
            // (while it's on its way: as in the lists, a dot while it waits, then the spinner)
            spans.push(Span::raw(" "));
            spans.push(match app.ejecting.get(&r.path) {
                Some(now) => super::list::busy_mark(*now, bg),
                None => Span::styled(icons().eject, fg(if marked { TEXT } else { blend(SUBTEXT, bg, 0.6) })),
            });
        }
        if clears {
            spans.push(Span::styled(" ×", fg(blend(SUBTEXT, bg, if marked { 1.0 } else { 0.6 }))));
        }
        if star {
            let (icon, c) = if matches!(r.kind, JumpKind::Bookmark(_)) { (icons().star, blend(SUBTEXT, bg, if marked { 1.0 } else { 0.6 })) } else { (icons().no_star, blend(SUBTEXT, bg, if marked { 1.0 } else { 0.3 })) };
            spans.push(Span::styled(format!(" {icon}"), fg(c)));
        }
        lines.push((Some(i), Line::from(spans).style(Style::default().bg(bg))));
    }
    // gone into a folder: it on the first line, its subfolders below
    if drilled && !lines.is_empty() {
        let (_, head) = lines.remove(0);
        f.render_widget(Paragraph::new(head), Rect { y: inner.y + 2, height: 1, ..inner });
        if lines.is_empty() {
            let none = if filter.is_empty() { "no folders inside" } else { "no match" };
            f.render_widget(Paragraph::new(Line::from(vec![Span::styled("└─ ", fg(tree_c)), Span::styled(none, fg(OVERLAY0).italic())])), Rect { height: 1, ..area_rows });
            return;
        }
    }
    let h = (area_rows.height as usize).max(1);
    let at = lines.iter().position(|(i, _)| *i == Some(cursor)).unwrap_or(0);
    // the heading above the cursor's row stays in sight when it can
    let at_top = if at > 0 && lines[at - 1].0.is_none() { at - 1 } else { at };
    let h = h.max(1);
    let offset = at.saturating_sub(h - 1).min(at_top);
    // (where each row is: a click goes there)
    app.hits.jump_rows = lines.iter().skip(offset).take(h).enumerate().filter_map(|(k, (i, _))| i.map(|i| (Rect { y: area_rows.y + k as u16, height: 1, ..area_rows }, i))).collect();
    let areas: Vec<_> = app
        .hits
        .jump_rows
        .iter()
        .filter_map(|(r, i)| notes.iter().find(|(n, ..)| n == i).map(|(_, x, w, root)| (Rect { x: r.x + x, width: *w, ..*r }.intersection(*r), crate::app::OnClick::Index(root.clone()))))
        .collect();
    app.hits.areas.extend(areas);
    let wide = |r: &Rect| r.width as usize >= EJECT_MIN + 1 + gutter;
    let areas: Vec<_> = app
        .hits
        .jump_rows
        .iter()
        .filter(|(r, i)| can_star && has_star(&rows[*i]) && (wide(r) || !matches!(rows[*i].kind, JumpKind::Bookmark(_)) && r.width as usize > EJECT_MIN))
        .map(|(r, i)| {
            let path = rows[*i].path.clone();
            let click = if matches!(rows[*i].kind, JumpKind::Bookmark(_)) { crate::app::OnClick::Unbookmark(path) } else { crate::app::OnClick::Bookmark(path) };
            (Rect { x: r.x + r.width - EJECT_W, width: EJECT_W + 1, ..*r }, click)
        })
        .collect();
    app.hits.areas.extend(areas);
    let clear = app.hits.jump_rows.iter().find(|(r, i)| can_star && wide(r) && rows[*i].kind == JumpKind::Collection);
    if let Some(&(r, _)) = clear {
        app.hits.areas.push((Rect { x: r.x + r.width - EJECT_W, width: EJECT_W + 1, ..r }, crate::app::OnClick::DropCollection));
    }
    app.hits.jump_eject = app
        .hits
        .jump_rows
        .iter()
        .filter(|(r, i)| wide(r) && can_eject(app, &rows[*i]))
        .map(|(r, i)| (Rect { x: r.x + r.width - EJECT_W, width: EJECT_W + 1, ..*r }, rows[*i].path.clone()))
        .collect();
    let shown: Vec<Line> = lines.into_iter().skip(offset).take(h).map(|(_, l)| l).collect();
    f.render_widget(Paragraph::new(shown), area_rows);
}

/// The eject icon with a space before it (a click counts on the one after it too); the row's width from which it shows.
const EJECT_W: u16 = 2;
const EJECT_MIN: usize = 20;

/// A row of the jump list with a star: a bookmark's (filled), or one to make it one.
fn has_star(r: &crate::app::JumpRow) -> bool {
    matches!(r.kind, JumpKind::Bookmark(_) | JumpKind::Recent | JumpKind::Found | JumpKind::Add)
}

/// A row of the jump list for a drive lazyfile can eject.
fn can_eject(app: &App, r: &crate::app::JumpRow) -> bool {
    r.kind == JumpKind::Drive && app.drives.iter().any(|d| d.root == r.path && !d.internal)
}

// ----- left: path -----


/// The sidebar, only while searching: the search's summary (its filters, clickable), then
/// the selection.
pub(super) fn draw_sidebar(f: &mut Frame, area: Rect, app: &mut App) {
    let body = Rect { x: area.x + 1, width: area.width.saturating_sub(2), ..area };
    let bottom = body.y + body.height;
    let mut y = body.y;
    if app.search().is_some() {
        let sel_h = if app.selection.is_empty() { 0 } else { (app.selection_dirs().len() as u16 + 2).min(body.height / 3) };
        let h = bottom.saturating_sub(y + sel_h);
        let used = draw_search_summary(f, Rect { y, height: h, ..body }, app);
        app.hits.summary = Rect { y, height: used, ..body };
        y += used + 1;
    }
    if !app.selection.is_empty() && y < bottom {
        draw_selection(f, Rect { y, height: bottom - y, ..body }, app);
    }
}

/// The parent of `path` on a drive that comes and goes, starting with the drive's name
/// (as the breadcrumb does): `Tom-Backup/texts/`. None: not on one.
fn on_drive(app: &App, path: &std::path::Path) -> Option<String> {
    let parent = path.parent()?;
    let d = app.drives.iter().filter(|d| !d.internal && parent.starts_with(&d.root)).max_by_key(|d| d.root.as_os_str().len())?;
    let rest = parent.strip_prefix(&d.root).ok()?;
    let mut s = format!("{}/", d.label);
    for c in rest.components() {
        s.push_str(&c.as_os_str().to_string_lossy());
        s.push('/');
    }
    Some(s)
}

/// A parent path in `room` columns, its start kept (where it is: `~/`, a drive, `/`)
/// and as many folders of its end as fit, `…` between: `Tom-Backup/…/texts/`. Too narrow
/// for the start and one folder of the end: its end only; for nothing at all: empty.
pub(crate) fn cut_middle(s: &str, room: usize) -> String {
    if s.width() <= room {
        return s.to_string();
    }
    if room <= 2 {
        return String::new();
    }
    // the folders, each with its "/" (a leading "/" one of its own)
    let mut parts: Vec<&str> = Vec::new();
    let mut from = 0;
    for (i, c) in s.char_indices() {
        if c == '/' {
            parts.push(&s[from..=i]);
            from = i + 1;
        }
    }
    if from < s.len() {
        parts.push(&s[from..]);
    }
    // the start: "/" goes with the folder after it (/home/)
    let head_n = if parts.first() == Some(&"/") { 2 } else { 1 };
    if parts.len() > head_n {
        let head: String = parts[..head_n].concat();
        let mut tail = String::new();
        for p in parts[head_n..].iter().rev() {
            if head.width() + 2 + p.width() + tail.width() > room {
                break;
            }
            tail.insert_str(0, p);
        }
        // (the start with nothing of the end says nothing: then the end alone)
        if head.width() + 2 <= room && !tail.is_empty() {
            return format!("{head}…/{tail}");
        }
    }
    trunc_start(s, room)
}


/// Why a folder with items shows none.
fn going_or_hidden(app: &App, entries: &[crate::listing::Entry]) -> &'static str {
    if entries.iter().any(|e| app.leaving.contains(&e.path)) { " empty once what goes is gone" } else { " only hidden files" }
}
