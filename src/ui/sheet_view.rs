//! Inside a table: the cell cursor, the whole cell below, the filter.
use super::*;

/// Lines the whole text of a cell takes at most.
const CELL_ROWS: usize = 4;

pub(super) fn draw_sheet(f: &mut Frame, area: Rect, panel: Rect, app: &mut App) {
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
    let picked = if s.picked.is_empty() { String::new() } else { format!("  {} selected", group_digits(s.picked.len() as u64)) };
    let head = vec![
        Span::styled(format!("{} ", file_icon(&name, kind)), fg(crate::theme::file_color(&name, kind))),
        Span::styled(trunc(&name, width.saturating_sub(about.width() + picked.width() + sorted.width() + 14)), fg(LAVENDER).bold()),
        Span::styled(about, fg(SUBTEXT)),
        Span::styled(picked, fg(YELLOW)),
        Span::styled(sorted, fg(PEACH)),
        Span::styled(if s.working { "  working…" } else { "" }, fg(YELLOW)),
    ];
    f.render_widget(Paragraph::new(Line::from(head)), Rect { height: 1, ..area });

    // below: the whole cell, then the filter
    let cell = s.table_row().map(|r| t.cell(r, s.col)).unwrap_or_default();
    let label = format!("{}  ", trunc(&t.columns[s.col].name, width / 3));
    let text = Line::from(vec![Span::styled(label, fg(LAVENDER)), Span::styled(crate::table::shown(&cell).into_owned(), fg(TEXT))]);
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
    let bottom = Rect { y: area.bottom() - low, height: low, ..area };
    f.render_widget(Paragraph::new(rows), Rect { y: bottom.y + 1, height: low - 2, ..bottom });
    let row = Rect { y: area.bottom() - 1, height: 1, ..area };
    let at = format!("column {} of {}", s.col + 1, t.columns.len());
    let filter = if s.filter.text().is_empty() && !s.typing {
        Line::styled(if app.cfg.vim_keys() { "/ filters the rows" } else { "type to filter the rows" }, fg(OVERLAY0))
    } else {
        let mut l = input_line(&s.filter, width.saturating_sub(at.width() + 6));
        l.spans.insert(0, Span::styled("/ ", fg(LAVENDER).bold()));
        l
    };
    f.render_widget(Paragraph::new(filter), row);
    let w = at.width() as u16;
    f.render_widget(Paragraph::new(Line::styled(at, fg(OVERLAY0))), Rect { x: row.right().saturating_sub(w), width: w, ..row });

    // the table: the cursor's column and row on screen
    let body = Rect { y: area.y + 4, height: area.height.saturating_sub(4 + low), ..area };
    if body.height == 0 {
        return;
    }
    // the selected rows stay above, at most half of it
    let most = (body.height as usize / 2).max(1);
    let over = s.picked.len() > most;
    let kept = if over { most - 1 } else { s.picked.len() };
    let above = Rect { height: (kept + usize::from(over)) as u16, ..body };
    let body = Rect { y: body.y + above.height, height: body.height - above.height, ..body };
    let h = body.height as usize;
    if s.follow {
        s.left = t.left_for(s.left, s.col, width, &s.look(app.measure));
        s.top = s.top.clamp((s.row + 1).saturating_sub(h), s.row);
    }
    s.top = s.top.min(s.view.len().saturating_sub(h));
    let layout = t.layout_from(s.left, width, &s.look(app.measure));
    f.render_widget(Paragraph::new(t.head(&layout, width, &s.look(app.measure)).to_vec()), Rect { y: area.y + 2, height: 2, ..area });
    let words: Vec<String> = s.words().iter().map(|w| regex::escape(w)).collect();
    let re = (!words.is_empty()).then(|| regex::RegexBuilder::new(&words.join("|")).case_insensitive(true).build().ok()).flatten();
    let shown: Vec<Line> = (s.view.iter().skip(s.top).take(h))
        .map(|&r| {
            let l = t.line(r as usize, &layout, &s.shapes);
            re.as_ref().map_or(l.clone(), |re| preview_view::mark_matches(l, re))
        })
        .collect();
    let empty = shown.is_empty();
    f.render_widget(Paragraph::new(shown), body);
    if empty {
        let why = if s.view.len() < t.len() { format!("No row has this. Esc shows all {}", group_digits(t.len() as u64)) } else { "No rows".into() };
        f.render_widget(Paragraph::new(Line::styled(why, fg(OVERLAY0))), body);
    }
    let tint = blend(YELLOW, BASE, 0.12);
    if above.height > 0 {
        // (compared: what is the same in all of them is faint)
        let alike = t.alike(&s.picked[..s.picked.len().min(1000)]);
        let mut rows: Vec<Line> = s.picked[..kept].iter().map(|&r| t.line(r as usize, &layout, &s.shapes)).collect();
        for l in &mut rows {
            for (span, (c, _)) in l.spans.iter_mut().step_by(2).zip(&layout) {
                span.style = fg(if alike[*c] { OVERLAY0 } else { TEXT });
            }
        }
        if over {
            rows.push(Line::styled(format!("and {} more selected", s.picked.len() - kept), fg(OVERLAY0)));
        }
        f.render_widget(Paragraph::new(rows).style(Style::default().bg(tint)), above);
    }
    for (k, r) in s.view.iter().skip(s.top).take(h).enumerate() {
        if s.picked.contains(r) {
            f.buffer_mut().set_style(Rect { y: body.y + k as u16, height: 1, ..body }, fg(YELLOW));
        }
    }
    // the cursor: its row faintly, its cell and the column's name clearly
    if (s.top..s.top + h).contains(&s.row) && !empty {
        let y = body.y + (s.row - s.top) as u16;
        let places = preview_view::table_places(&layout, body.x);
        for (c, x, w) in places {
            let on = c == s.col;
            f.buffer_mut().set_style(Rect { x, y, width: w, height: 1 }, if on { fg(BASE).bg(LAVENDER) } else { Style::default().bg(blend(SURFACE0, BASE, 0.6)) });
            if on {
                f.buffer_mut().set_style(Rect { x, y: area.y + 2, width: w, height: 1 }, Style::default().underlined());
            }
        }
    }
    let (view, top, picked) = (s.view.clone(), s.top, s.picked[..kept].to_vec());
    let n = above.height as usize;
    preview_view::table_clicks(&mut app.hits.areas, &layout, Rect { y: area.y + 2, height: body.height + above.height + 2, ..body }, |k| match k {
        k if k < kept => Some(picked[k] as usize),
        // (the line that counts the rest: nothing there)
        k if k < n => picked.last().map(|&r| r as usize),
        k => view.get(top + k - n).map(|&r| r as usize),
    });
    app.hits.preview = body;
    scrollbar(f, &mut app.hits.scrollbars, Rect { y: body.y, height: body.height, ..panel }, crate::app::Scrolls::Sheet, [view.len(), h, top], SURFACE1);
}
