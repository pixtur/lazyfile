//! Inside a table: the cell cursor, the whole cell below, the filter.
use super::*;

/// Lines the whole text of a cell takes at most.
const CELL_ROWS: usize = 4;

/// At the bottom of `area`: a label and a whole text on a few lines, then the filter (or how to
/// start one) and what is on its right. Returns the lines taken, one blank above them too.
pub(super) fn draw_below(f: &mut Frame, area: Rect, label: Span<'static>, text: &str, (filter, typing, hint): (&crate::input::TextInput, bool, &'static str), right: Vec<Span<'static>>) -> u16 {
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
    let low = rows.len() as u16 + 2;
    f.render_widget(Paragraph::new(rows), Rect { y: area.bottom() - low + 1, height: low - 2, ..area });
    let row = Rect { y: area.bottom() - 1, height: 1, ..area };
    let right = Line::from(right);
    let filter = if filter.text().is_empty() && !typing {
        Line::styled(hint, fg(OVERLAY0))
    } else {
        let mut l = input_line(filter, width.saturating_sub(right.width() + 6));
        l.spans.insert(0, Span::styled("/ ", fg(LAVENDER).bold()));
        l
    };
    f.render_widget(Paragraph::new(filter), row);
    let w = right.width() as u16;
    f.render_widget(Paragraph::new(right), Rect { x: row.right().saturating_sub(w), width: w, ..row });
    low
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
    let name = preview.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let kind = kind_of(&name, false);
    let about = match s.view.len() == t.len() {
        true => format!("  {} rows", group_digits(t.len() as u64)),
        false => format!("  {} of {} rows", group_digits(s.view.len() as u64), group_digits(t.len() as u64)),
    };
    let sorted = s.sort.map_or(String::new(), |(c, down)| format!("  by {} {}", trunc(&t.columns[c].name, 24), if down { "↓" } else { "↑" }));
    let part = preview.json.as_ref().filter(|_| s.node > 0).map_or(String::new(), |j| format!("  {}", trunc(&j.path(s.node), 40)));
    let picked = if s.picked.is_empty() { String::new() } else { format!("  {} selected", group_digits(s.picked.len() as u64)) };
    let head = vec![
        Span::styled(format!("{} ", file_icon(&name, kind)), fg(crate::theme::file_color(&name, kind))),
        Span::styled(trunc(&name, width.saturating_sub(part.width() + about.width() + picked.width() + sorted.width() + 14)), fg(LAVENDER).bold()),
        Span::styled(part, fg(LAVENDER)),
        Span::styled(about, fg(SUBTEXT)),
        Span::styled(picked, fg(YELLOW)),
        Span::styled(sorted, fg(PEACH)),
        Span::styled(if t.left_out > 0 { format!("  {} columns left out", t.left_out) } else { String::new() }, fg(PEACH)),
        Span::styled(if s.working { "  working…" } else { "" }, fg(YELLOW)),
    ];
    f.render_widget(Paragraph::new(Line::from(head)), Rect { height: 1, ..area });

    // (JSON: the whole value, unless it shows as a table below)
    let cell = match (s.at(), &preview.json) {
        (Some(n), Some(j)) if below.is_none() => j.peek(n),
        _ => s.table_row().map(|r| t.cell(r, s.col)).unwrap_or_default(),
    };
    let label = Span::styled(format!("{}  ", trunc(&t.columns[s.col].name, width / 3)), fg(LAVENDER));
    let at = format!("column {} of {}", s.col + 1, t.columns.len());
    // several selected: what the numbers of this column come to, in all of them
    let sum = s.picked_stats.get(s.col).filter(|_| s.picked.len() > 1).map_or(String::new(), |k| t.summary(s.col, k));
    let sum = if sum.is_empty() || sum.width() + at.width() + 32 > width { String::new() } else { format!("{sum}  ") };
    let hint = if app.cfg.vim_keys() { "/ filters the rows" } else { "type to filter the rows" };
    let low = draw_below(f, area, label, &cell, (&s.filter, s.typing, hint), vec![Span::styled(sum, fg(YELLOW).bold()), Span::styled(at, fg(OVERLAY0))]);

    // the table: the cursor's column and row on screen
    let body = Rect { y: area.y + 4, height: area.height.saturating_sub(4 + low), ..area };
    if body.height == 0 {
        return;
    }
    let body = tree_view::draw_table_below(f, body, panel, below, app.measure, &mut app.hits.areas);
    // the selected rows out of sight stay at the edges
    if s.follow {
        s.left = t.left_for(s.left, s.col, width, &s.look(app.measure));
    }
    s.place(body.height as usize);
    let stuck = s.stuck(s.top, body.height as usize);
    let h = body.height as usize - stuck.lines_above - stuck.lines_below;
    let layout = t.layout_from(s.left, width, &s.look(app.measure));
    f.render_widget(Paragraph::new(t.head(&layout, width, &s.look(app.measure)).to_vec()), Rect { y: area.y + 2, height: 2, ..area });
    let re = marks(&s.words());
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
            let mut l = t.line(*r as usize, &layout, &s.shapes);
            if picked.contains(r) {
                for (span, (c, _)) in l.spans.iter_mut().step_by(2).zip(&layout) {
                    if alike[*c] {
                        span.style = fg(OVERLAY0);
                    }
                }
            }
            re.as_ref().map_or(l.clone(), |re| preview_view::mark_matches(l, re))
        })
        .collect();
    f.render_widget(Paragraph::new(shown), body);
    let empty = s.view.is_empty();
    if empty && h > 0 {
        let why = if t.len() > 0 { format!("No row has this. Esc shows all {}", group_digits(t.len() as u64)) } else { "No rows".into() };
        f.render_widget(Paragraph::new(Line::styled(why, fg(OVERLAY0))), Rect { y: body.y + stuck.lines_above as u16, height: 1, ..body });
    }
    // selected rows tinted, their cells in the cursor's column (what the sum is of) more so
    let places = preview_view::table_places(&layout, body.x);
    for (k, _) in rows.iter().enumerate().filter(|(_, r)| r.is_some_and(|r| picked.contains(&r))) {
        let y = body.y + k as u16;
        f.buffer_mut().set_style(Rect { y, height: 1, ..body }, Style::default().bg(blend(YELLOW, BASE, 0.12)));
        for (_, x, w) in places.iter().filter(|p| p.0 == s.col) {
            f.buffer_mut().set_style(Rect { x: *x, y, width: *w, height: 1 }, fg(YELLOW).bg(blend(YELLOW, BASE, 0.28)).bold());
        }
    }
    // the cursor: its row faintly, its cell and the column's name clearly
    if (s.top..s.top + h).contains(&s.row) && !empty {
        let y = body.y + (stuck.lines_above + s.row - s.top) as u16;
        let on_picked = s.table_row().is_some_and(|r| picked.contains(&(r as u32)));
        let bg = if on_picked { blend(YELLOW, BASE, 0.22) } else { blend(SURFACE0, BASE, 0.6) };
        for (c, x, w) in places {
            let on = c == s.col;
            f.buffer_mut().set_style(Rect { x, y, width: w, height: 1 }, if on { fg(BASE).bg(LAVENDER) } else { Style::default().bg(bg) });
            if on {
                f.buffer_mut().set_style(Rect { x, y: area.y + 2, width: w, height: 1 }, Style::default().underlined());
            }
        }
    }
    let (len, top) = (s.view.len(), s.top);
    // (a line without a row: a click there goes to the nearest one)
    let near = |k: usize| rows.get(k).copied().flatten().or_else(|| if k == 0 { rows.get(1).copied().flatten() } else { None });
    let lines = if rest > 0 && stuck.lines_below == 0 { rows.len() - rest } else { rows.len() };
    preview_view::table_clicks(&mut app.hits.areas, &layout, Rect { y: area.y + 2, height: lines as u16 + 2, ..body }, |k| near(k).map(|r| r as usize));
    app.hits.preview = Rect { height: h as u16, ..body };
    scrollbar(f, &mut app.hits.scrollbars, Rect { y: body.y, height: body.height, ..panel }, crate::app::Scrolls::Sheet, [len, h, top], SURFACE1);
}
