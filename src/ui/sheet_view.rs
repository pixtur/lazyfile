//! Inside a table: the cell cursor, the whole cell below, the filter.
use super::*;

/// Lines the whole text of a cell takes at most.
const CELL_ROWS: usize = 4;

/// The frame around a file gone into, as the list's: its name, the way to what the cursor is on
/// and its value, if it is a plain one, in the top rule; how much there is and the filter (or how to start one) in the bottom one,
/// (`hint`; while typing, what would complete it), and at its right `parts`, each with how much it matters where there is no room for all.
/// Returns whether the whole value is there.
pub(super) fn draw_frame(f: &mut Frame, panel: Rect, file: &Path, (way, value, style): (&str, &str, Style), count: &str, (filter, typing, hint): (&crate::input::TextInput, bool, &str), mut parts: Vec<(String, Color, u8)>) -> bool {
    let width = (panel.width as usize).saturating_sub(4);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let kind = kind_of(&name, false);
    let after = if way.is_empty() { value } else { way };
    let shown = trunc(&name, if after.is_empty() { width.saturating_sub(4) } else { (width / 2).max(width.saturating_sub(after.width() + 6)) });
    let room = width.saturating_sub(shown.width() + 6);
    let mut top = vec![
        Span::raw(" "),
        Span::styled(format!("{} ", file_icon(&name, kind)), fg(crate::theme::file_color(&name, kind))),
        Span::styled(shown, fg(LAVENDER).bold()),
        Span::raw(" "),
    ];
    if !way.is_empty() && room > 3 {
        top.push(Span::styled(format!(" {} ", trunc_middle(way, room.saturating_sub(value.width() + 2).max(room / 2))), fg(SUBTEXT)));
    }
    // (only as much of a long one as may show)
    let end = value.char_indices().nth(width).map_or(value.len(), |x| x.0);
    let text = crate::table::shown(&value[..end]);
    let room = (width + 1).saturating_sub(top.iter().map(|s| s.width()).sum::<usize>() + 2);
    let whole = end == value.len() && text.width() <= room;
    if !value.is_empty() && (whole || room > 8) {
        top.extend(crate::table::in_colors(Span::styled(format!(" {} ", trunc(&text, room)), style)));
    }

    parts.retain(|p| !p.0.is_empty());
    let active = typing || !filter.text().is_empty();
    // (a filter keeps some room to be read and typed in)
    let least = count.width() + 8 + if active { (filter.text().width() + 6).min(30) } else { 0 };
    let wide = |parts: &[(String, Color, u8)]| parts.iter().map(|p| p.0.width() + 3).sum::<usize>();
    while !parts.is_empty() && wide(&parts) + least > width {
        let at = parts.iter().enumerate().min_by_key(|(_, p)| p.2).map_or(0, |(i, _)| i);
        parts.remove(at);
    }
    let room = width.saturating_sub(wide(&parts) + count.width() + 8);
    let dot = || Span::styled(" · ", fg(blend(LAVENDER, BASE, 0.6)));
    let mut left = vec![Span::styled("─ ", fg(LAVENDER)), Span::styled(count.to_string(), fg(SUBTEXT))];
    if active {
        left.extend([dot(), Span::styled(format!("{} ", icons().search), fg(PEACH).bold())]);
        let mut typed = input_line(filter, room.saturating_sub(2)).spans;
        // what Tab adds, shaded behind the cursor, whose own cell is the first of it
        let used = typed.iter().map(|s| s.width()).sum::<usize>() + 3;
        let more: Vec<char> = if filter.selected.is_none() { trunc(hint, room.saturating_sub(used)).chars().collect() } else { Vec::new() };
        if let Some((first, rest)) = more.split_first() {
            typed.retain(|s| !s.content.is_empty());
            typed.pop();
            let near = fg(blend(TEXT, BASE, 0.5));
            typed.extend([Span::styled(first.to_string(), at_cursor(near)), Span::styled(rest.iter().collect::<String>(), near)]);
        }
        left.extend(typed);
    } else if hint.width() <= room {
        left.extend([dot(), Span::styled(hint.to_string(), fg(OVERLAY0))]);
    }
    left.push(Span::raw(" "));
    let parts: Vec<(String, Color)> = parts.into_iter().map(|p| (p.0, p.1)).collect();
    let block = panel_block(LAVENDER).title(Line::from(top)).title_bottom(segs(&parts, LAVENDER)).title_bottom(Line::from(left).left_aligned());
    f.render_widget(block, panel);
    whole
}

/// At the bottom of `area`: a whole text on a few lines, after a label. Returns the lines taken,
/// one blank above them too.
pub(super) fn draw_below(f: &mut Frame, area: Rect, label: Span<'static>, text: &str) -> u16 {
    let width = area.width as usize;
    // (only as much of a long text as may show)
    let end = text.char_indices().nth((CELL_ROWS + 1) * width).map_or(text.len(), |x| x.0);
    let text = Line::from(vec![label, Span::styled(crate::table::shown(&text[..end]).into_owned(), fg(TEXT))]);
    let mut rows = crate::markdown::wrap_rows(text, width, false);
    if rows.len() > CELL_ROWS {
        rows.truncate(CELL_ROWS);
        if let Some(l) = rows.last_mut() {
            l.spans.push(Span::styled("…", fg(OVERLAY0)));
            // (the row is full: the mark takes its last place)
            while l.width() > width && l.spans.len() > 1 {
                let at = l.spans.len() - 2;
                let mut s = l.spans[at].content.to_string();
                if s.pop().is_none() {
                    l.spans.remove(at);
                    continue;
                }
                l.spans[at].content = s.into();
            }
        }
    }
    let low = rows.len() as u16 + 1;
    f.render_widget(Paragraph::new(rows), Rect { y: area.bottom() + 1 - low, height: low - 1, ..area });
    low
}

/// "1 row", "2 rows".
pub(super) fn rows_text(n: usize) -> String {
    format!("{} row{}", group_digits(n as u64), if n == 1 { "" } else { "s" })
}

fn columns_text(n: usize) -> String {
    format!("{n} column{}", if n == 1 { "" } else { "s" })
}

/// Finds any of these words.
pub(super) fn marks(words: &[String]) -> Option<regex::Regex> {
    let words: Vec<String> = words.iter().map(|w| regex::escape(w)).collect();
    (!words.is_empty()).then(|| regex::RegexBuilder::new(&words.join("|")).case_insensitive(true).build().ok()).flatten()
}

pub(super) fn draw_sheet(f: &mut Frame, area: Rect, panel: Rect, app: &mut App) {
    let below = app.below.take();
    draw(f, area, panel, app, below.as_ref());
    app.below = below;
}

fn draw(f: &mut Frame, area: Rect, panel: Rect, app: &mut App, below: Option<&crate::app::tree::Below>) {
    let Mode::Table(s) = &mut app.mode else { return };
    if area.height < 8 || area.width < 12 {
        return;
    }
    let width = area.width as usize;
    let preview = s.preview.clone();
    let crate::preview::Body::Table(t) = &preview.body else { return };
    let about = match s.view.len() == t.len() {
        true => rows_text(t.len()),
        false => format!("{} of {} rows", group_digits(s.view.len() as u64), group_digits(t.len() as u64)),
    };
    let sorted = s.sort.map_or(String::new(), |(c, down)| format!("by {} {}", trunc(&t.columns[c].name, 24), if down { "↓" } else { "↑" }));
    let way = match &preview.json {
        Some(j) => j.path(s.at().unwrap_or(s.node)),
        None if s.head => String::new(),
        None => t.columns[s.col].name.clone(),
    };
    // several selected: what the numbers of this column come to, in all of them
    let sum = s.picked_stats.get(s.col).filter(|_| s.picked.len() > 1).map_or(String::new(), |k| t.summary(s.col, k));
    let chosen = match (s.picked.len(), s.cols.len()) {
        (0, 0) => String::new(),
        (n, 0) => format!("{} selected", group_digits(n as u64)),
        (0, n) => format!("{} selected", columns_text(n)),
        (r, c) => format!("{} · {} selected", rows_text(r), columns_text(c)),
    };
    let parts = vec![
        (if s.edit.as_ref().is_some_and(|e| e.saving) { "saving…" } else if s.working { "working…" } else { "" }.to_string(), YELLOW, 6),
        (if t.left_out > 0 { format!("{} columns left out", t.left_out) } else { String::new() }, PEACH, 1),
        (chosen, YELLOW, 5),
        (sum, YELLOW, 4),
        (if s.named.is_empty() { String::new() } else { format!("in the name of {}", columns_text(s.named.len())) }, PEACH, 4),
        (sorted, PEACH, 3),
        (format!("column {} of {}", s.col + 1, t.columns.len()), OVERLAY0, 2),
    ];
    let hint = if s.typing || !s.filter.text().is_empty() { "" } else if app.cfg.vim_keys() { "/ finds rows and columns" } else { "type to find rows and columns" };
    // (JSON: the whole value, unless it shows as a table below)
    let cell = match (s.at(), &preview.json) {
        _ if s.head => t.columns[s.col].name.clone(),
        (Some(n), Some(j)) if below.is_none() => j.peek(n),
        _ => s.table_row().map(|r| t.cell(r, s.col)).unwrap_or_default(),
    };
    // (a table shown below says what it is)
    let cell = if below.is_some() { String::new() } else { cell };
    let whole = draw_frame(f, panel, &preview.path, (&way, &cell, if s.head { fg(TEXT).bold() } else { fg(t.color(s.col, cell.trim())) }), &about, (&s.filter, s.typing, hint), parts);
    let low = if whole { 0 } else { draw_below(f, area, Span::raw(""), &cell) };

    // the table: the cursor's column and row on screen
    let whole = Rect { height: area.height.saturating_sub(low), ..area };
    let whole = tree_view::draw_table_below(f, whole, panel, below, app.measure, &mut app.hits.areas);
    if whole.height < 3 {
        return;
    }
    let body = Rect { y: whole.y + 1, height: whole.height - 2, ..whole };
    // the selected rows out of sight stay at the edges
    if s.follow {
        s.left = t.left_for(s.left, s.col, width, &s.look(app.measure));
    }
    s.place(body.height as usize);
    let stuck = s.stuck(s.top, body.height as usize);
    let h = body.height as usize - stuck.lines_above - stuck.lines_below;
    let layout = t.layout_from(s.left, width, &s.look(app.measure));
    let (layout, shapes) = s.columns_now(layout, width, app.cfg.tree_transition());
    let words = s.words();
    // (`name:value`: the value in the columns it is looked for in, the name in theirs)
    let attributes: Vec<(&str, &str)> = words.iter().filter_map(|w| crate::table::attribute(w)).collect();
    let cell_marks: Vec<Option<regex::Regex>> = (layout.iter())
        .map(|&(c, _)| {
            let name = t.columns[c].name.to_lowercase();
            let values = attributes.iter().filter(|(n, v)| !v.is_empty() && name.contains(n)).map(|a| a.1.to_string());
            marks(&words.iter().cloned().chain(values).collect::<Vec<_>>())
        })
        .collect();
    let name_marks = marks(&words.iter().cloned().chain(attributes.iter().map(|a| a.0.to_string())).collect::<Vec<_>>());
    // all lines, each with its row of the table (None: the one that counts the rest)
    let scrolled = s.view.iter().skip(s.top).take(h).copied();
    let rest = h - s.view.len().saturating_sub(s.top).min(h);
    let mut rows: Vec<Option<u32>> = Vec::with_capacity(body.height as usize);
    let (more_above, more_below) = (stuck.above.len() > stuck.lines_above, stuck.below.len() > stuck.lines_below);
    let kept = stuck.lines_above - usize::from(more_above);
    rows.extend(more_above.then_some(None));
    rows.extend(stuck.above[stuck.above.len() - kept..].iter().map(|&r| Some(r)));
    rows.extend(scrolled.map(Some));
    rows.extend(std::iter::repeat_n(None, rest));
    let kept = stuck.lines_below - usize::from(more_below);
    rows.extend(stuck.below[..kept].iter().map(|&r| Some(r)));
    rows.extend(more_below.then_some(None));
    // (selected ones compared: what is the same in all of them is faint)
    let alike = t.alike(&s.picked[..s.picked.len().min(1000)]);
    let picked: std::collections::HashSet<u32> = s.picked.iter().copied().collect();
    let more = |n: usize| Line::styled(format!("{} more selected", group_digits(n as u64)), fg(YELLOW));
    let last = rows.len().saturating_sub(1);
    let shown: Vec<Line> = (rows.iter().enumerate())
        .map(|(k, r)| {
            let Some(r) = r else {
                return match k {
                    0 if more_above => more(stuck.above.len() + 1 - stuck.lines_above),
                    k if k == last && more_below => more(stuck.below.len() + 1 - stuck.lines_below),
                    _ => Line::raw(""),
                };
            };
            let mut l = t.line(*r as usize, &layout, &shapes);
            // (cells and the gaps between them by turns)
            let same = |k: usize| picked.contains(r) && k.is_multiple_of(2) && layout.get(k / 2).is_some_and(|l| alike[l.0]);
            l.spans = (l.spans.into_iter().enumerate())
                .flat_map(|(k, s)| {
                    let spans = if same(k) { vec![s.style(fg(OVERLAY0))] } else { crate::table::in_colors(s) };
                    match cell_marks.get(k / 2).and_then(|m| m.as_ref()).filter(|_| k.is_multiple_of(2)) {
                        Some(re) => preview_view::mark_matches(Line::from(spans), re).spans,
                        None => spans,
                    }
                })
                .collect();
            l
        })
        .collect();
    f.render_widget(Paragraph::new(shown), body);
    let empty = s.view.is_empty();
    if empty && h > 0 {
        let why = if t.len() > 0 { format!("No row and no column has this. Esc shows all {}", group_digits(t.len() as u64)) } else { "No rows".into() };
        f.render_widget(Paragraph::new(Line::styled(why, fg(OVERLAY0))), Rect { y: body.y + stuck.lines_above as u16, height: 1, ..body });
    }
    // (what says why there are none is a line, too)
    let used = rows.len() - rest + usize::from(empty);
    let [names, sums] = t.head(&layout, width, &crate::table::Look { shapes: &shapes, ..s.look(app.measure) });
    let names = name_marks.as_ref().map_or(names.clone(), |re| preview_view::mark_matches(names, re));
    let (_, foot) = preview_view::draw_table_ends(f, [names, sums], whole, used);
    // after each name the mark that closes its column; selected columns tinted
    let places = preview_view::table_places(&layout, &shapes, body.x);
    let folds: Vec<(Rect, usize)> = (places.iter())
        .map(|&(c, x, w)| match shapes[c] {
            crate::table::Shape::Closed => (Rect { x, y: whole.y, width: w, height: 1 }, c),
            _ => (Rect { x: x + w, y: whole.y, width: 1, height: 1 }, c),
        })
        .filter(|(r, _)| r.right() <= body.right())
        .collect();
    for (r, _) in folds.iter().filter(|(r, c)| shapes[*c] != crate::table::Shape::Closed && r.width == 1) {
        f.buffer_mut()[(r.x, r.y)].set_symbol("‹").set_fg(blend(OVERLAY0, BASE, 0.6));
    }
    // closed columns: a faint line down the rows
    for &(_, x, _) in places.iter().filter(|p| shapes[p.0] == crate::table::Shape::Closed && p.1 < body.right()) {
        for k in (0..rows.len()).filter(|&k| rows[k].is_some()) {
            f.buffer_mut()[(x, body.y + k as u16)].set_symbol("│").set_fg(blend(OVERLAY0, BASE, 0.4));
        }
    }
    // (a name's ground goes on below the mark after it)
    let name = |c: usize, x: u16, w: u16| {
        let mark = u16::from(shapes[c] != crate::table::Shape::Closed);
        Rect { x, y: whole.y, width: (w + mark).min(body.right().saturating_sub(x)), height: 1 }
    };
    for &(c, x, w) in places.iter().filter(|p| s.cols.contains(&p.0)) {
        let width = w.min(body.right().saturating_sub(x));
        f.buffer_mut().set_style(name(c, x, w), fg(YELLOW).bg(blend(YELLOW, BASE, 0.28)));
        f.buffer_mut().set_style(Rect { x, y: body.y, width, height: foot - body.y }, Style::default().bg(blend(YELLOW, BASE, 0.12)));
    }
    // selected rows tinted, their cells in the cursor's column (what the sum is of) more so
    for (k, _) in rows.iter().enumerate().filter(|(_, r)| r.is_some_and(|r| picked.contains(&r))) {
        let y = body.y + k as u16;
        f.buffer_mut().set_style(Rect { y, height: 1, ..body }, Style::default().bg(blend(YELLOW, BASE, 0.12)));
        for (_, x, w) in places.iter().filter(|p| p.0 == s.col) {
            f.buffer_mut().set_style(Rect { x: *x, y, width: *w, height: 1 }, fg(YELLOW).bg(blend(YELLOW, BASE, 0.28)).bold());
        }
    }
    // the cursor: its row faintly, its cell and the column's name clearly
    if s.head {
        for (c, x, w) in places.into_iter().filter(|p| p.0 == s.col) {
            f.buffer_mut().set_style(name(c, x, w), fg(BASE).bg(if s.cols.contains(&s.col) { YELLOW } else { LAVENDER }));
        }
    } else if (s.top..s.top + h).contains(&s.row) && !empty {
        let y = body.y + (stuck.lines_above + s.row - s.top) as u16;
        let on_picked = s.table_row().is_some_and(|r| picked.contains(&(r as u32)));
        let bg = if on_picked { blend(YELLOW, BASE, 0.22) } else { blend(SURFACE0, BASE, 0.6) };
        f.buffer_mut().set_style(Rect { y, height: 1, ..body }, Style::default().bg(bg));
        for (c, x, w) in places.into_iter().filter(|p| p.0 == s.col) {
            f.buffer_mut().set_style(Rect { x, y, width: w, height: 1 }, fg(BASE).bg(LAVENDER));
            f.buffer_mut().set_style(name(c, x, w), Style::default().underlined());
        }
    }
    // its text being edited: right there, over what is beside it where that is longer
    if let Some(e) = &s.edit
        && let Some(&(_, x, w)) = preview_view::table_places(&layout, &shapes, body.x).iter().find(|p| p.0 == s.col)
    {
        let y = if s.head { whole.y } else { body.y + (stuck.lines_above + s.row.saturating_sub(s.top)) as u16 };
        let least = (e.input.chars.iter().collect::<String>().width() as u16 + 2).max(w).min(body.width);
        let x = x.min(body.right() - least);
        let at = Rect { x, y: y.min(body.bottom() - 1), width: least, height: 1 };
        f.render_widget(ratatui::widgets::Clear, at);
        f.render_widget(Paragraph::new(input_line(&e.input, at.width as usize)).style(Style::default().bg(blend(LAVENDER, BASE, 0.2))), at);
    }
    let (len, top) = (s.view.len(), s.top);
    // (a line without a row: a click there goes to the nearest one)
    let near = |k: usize| rows.get(k).copied().flatten().or_else(|| if k == 0 { rows.get(1).copied().flatten() } else { None });
    let lines = if rest > 0 && stuck.lines_below == 0 { rows.len() - rest } else { rows.len() };
    preview_view::table_clicks(&mut app.hits.areas, &layout, &shapes, Rect { height: lines as u16, ..body }, t.summed().then_some(foot), |k| near(k).map(|r| r as usize));
    app.hits.areas.extend(folds.into_iter().map(|(r, c)| (r, crate::app::OnClick::Fold(c))));
    app.hits.areas.extend(preview_view::more_click(t, None, &layout, whole, &crate::table::Look { shapes: &shapes, ..s.look(app.measure) }));
    app.hits.preview = Rect { height: h as u16, ..body };
    scrollbar(f, &mut app.hits.scrollbars, Rect { y: body.y, height: body.height, ..panel }, crate::app::Scrolls::Sheet, [len, h, top], LAVENDER);
}
