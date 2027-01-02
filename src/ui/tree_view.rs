//! Inside a JSON file: the tree, the way to the cursor's value and the value below.
use super::*;

pub(super) fn draw_tree(f: &mut Frame, area: Rect, panel: Rect, app: &mut App) {
    let below = app.below.take();
    draw(f, area, panel, app, below.as_ref());
    app.below = below;
}

fn draw(f: &mut Frame, area: Rect, panel: Rect, app: &mut App, below: Option<&crate::app::tree::Below>) {
    let Mode::Tree(t) = &mut app.mode else { return };
    if area.height < 8 || area.width < 12 {
        return;
    }
    let width = area.width as usize;
    let about = match &t.found {
        Some(found) => format!("{} found", group_digits(found.hits.len() as u64)),
        None => format!("{} values", group_digits(t.json.len() as u64 - 1)),
    };
    let way = t.node().map_or(String::new(), |n| t.json.path(n));
    let hint = if t.typing || !t.filter.text().is_empty() { t.hint() } else if app.cfg.vim_keys() { "/ finds keys and values" } else { "type to find keys and values" };
    let working = (if t.edit.as_ref().is_some_and(|e| e.saving) { "saving…" } else if t.working { "working…" } else { "" }.to_string(), YELLOW, 1);
    // (what is in an object or a list is in the tree)
    let plain = t.node().filter(|&n| !t.json.opens(n));
    let value = plain.map_or((String::new(), TEXT), |n| (t.json.value(n), t.json.color(n)));
    let whole = sheet_view::draw_frame(f, panel, &t.preview.path, (&way, &value.0, fg(value.1)), &about, (&t.filter, t.typing, hint), vec![working]);

    // a value that its line and the frame cut off: whole at the bottom
    let cut = t.rows.get(t.row).filter(|r| !whole && t.json.line(r, width + 3).width() > t.json.line(r, width + 1).width());
    let low = cut.map_or(0, |_| sheet_view::draw_below(f, area, Span::raw(""), &value.0));
    let body = Rect { height: area.height.saturating_sub(low), ..area };
    let body = draw_table_below(f, body, panel, below, app.measure, &mut app.hits.areas);
    let text = body;
    let body = beside_frame(body, panel);
    let width = body.width as usize;
    let h = body.height as usize;
    if h == 0 {
        return;
    }
    let lines = t.frame(h, app.cfg.tree_transition());
    let words = sheet::words(&t.filter);
    let marks = sheet_view::marks(&words);
    // (`name:value`: its parts, in the lines that have both)
    let parts = words.iter().filter_map(|w| crate::table::attribute(w)).flat_map(|(n, v)| [n, v]).filter(|p| !p.is_empty()).map(str::to_string);
    let hit_marks = sheet_view::marks(&words.iter().cloned().chain(parts).collect::<Vec<_>>());
    let hit = |r: &crate::json::Row| t.found.as_ref().is_some_and(|f| f.hits.contains(&r.node));
    let shown: Vec<Line> = lines.iter().map(|(r, _)| (t.json.line(r, width), if hit(r) { &hit_marks } else { &marks })).map(|(l, m)| m.as_ref().map_or(l.clone(), |re| preview_view::mark_matches(l, re))).collect();
    f.render_widget(Paragraph::new(shown), body);
    if t.rows.is_empty() {
        f.render_widget(Paragraph::new(Line::styled("Not found. Esc shows all", fg(OVERLAY0))), text);
    } else if let Some(k) = lines.iter().position(|l| l.1 == Some(t.row)) {
        draw_bar(f, Rect { y: body.y + k as u16, height: 1, ..body }, &t.rows[t.row]);
        // its text being edited, right there
        if let Some(e) = &t.edit {
            let least = (e.input.chars.iter().collect::<String>().width() + 2).clamp(12, width.max(12)) as u16;
            let x = (body.x + t.json.value_at(&t.rows[t.row]) as u16).min(body.right().saturating_sub(least)).max(body.x);
            let at = Rect { x, y: body.y + k as u16, width: least.min(body.right() - x), height: 1 };
            f.render_widget(ratatui::widgets::Clear, at);
            f.render_widget(Paragraph::new(super::footer::input_line(&e.input, at.width as usize)).style(Style::default().bg(blend(LAVENDER, BASE, 0.2))), at);
        }
    }
    let (len, top) = (t.rows.len(), t.top);
    for (k, at) in lines.iter().enumerate().filter_map(|(k, l)| Some((k, l.1?))) {
        app.hits.areas.push((Rect { y: body.y + k as u16, height: 1, ..body }, crate::app::OnClick::Node(at)));
    }
    app.hits.areas.extend(lines.iter().enumerate().filter_map(|(k, l)| more_click(&t.json, &l.0, Rect { y: body.y + k as u16, height: 1, ..body })));
    app.hits.preview = body;
    scrollbar(f, &mut app.hits.scrollbars, Rect { y: body.y, height: body.height, ..panel }, crate::app::Scrolls::Tree, [len, h, top], LAVENDER);
}

/// On the line with the names of a table's columns, how many don't fit: a click goes on to them.
pub(super) fn more_click(json: &crate::json::Json, r: &crate::json::Row, line: Rect) -> Option<(Rect, crate::app::OnClick)> {
    let (x, w, col, left) = json.more_columns(r, line.width as usize)?;
    Some((Rect { x: line.x + x as u16, width: w as u16, ..line }.intersection(line), crate::app::OnClick::More { node: Some(r.table), col, left }))
}

/// Where a tree's lines stand: their bars of how much is in them right at the panel's frame.
pub(super) fn beside_frame(body: Rect, panel: Rect) -> Rect {
    let x = body.x.min(panel.x + 1);
    Rect { x, width: body.right() - x, ..body }
}

/// The cursor's bar: brightens what is below it, so the tables a row is in stay to be seen. What
/// opens in this row stands in a capsule; what is open is a tab on its table.
fn draw_bar(f: &mut Frame, area: Rect, row: &crate::json::Row) {
    let lift = |c: Color| blend(LAVENDER, if c == Color::Reset { BASE } else { c }, CURSOR_TINT);
    let level = row.level();
    let buf = f.buffer_mut();
    // the cells with more in them, without what pads them
    let mut nested: Vec<(u16, u16)> = Vec::new();
    if matches!(row.part, crate::json::Part::Entry(_)) && !row.open {
        let colors = [row.nested_color(), crate::json::OPEN_COLOR];
        let mut x = area.left();
        while x < area.right() {
            let from = x;
            x += 1;
            let color = buf[(from, area.y)].fg;
            if !matches!(buf[(from, area.y)].symbol(), "▸" | "▾") || !colors.contains(&color) {
                continue;
            }
            let mut last = from;
            while x < area.right() && buf[(x, area.y)].fg == color {
                if buf[(x, area.y)].symbol() != " " {
                    last = x;
                }
                x += 1;
            }
            nested.push((from, last));
        }
    }
    let corners = crate::theme::corners();
    for x in area.left()..area.right() {
        let c = &mut buf[(x, area.y)];
        // (a corner is ground, too)
        if corners.is_some_and(|k| k.contains(&c.symbol())) {
            c.set_fg(lift(c.fg));
        }
        // (the capsule of a closed list keeps its own)
        if matches!(c.bg, Color::Reset | BASE) || row.is_ground(c.bg) {
            c.set_bg(lift(c.bg));
        }
    }
    let capsule = blend(Color::Rgb(255, 255, 255), lift(row.ground(level)), 0.14);
    // (its text gets as much light as its ground got, so that it stands out as before)
    let lit = |c: Color| match (c, capsule, row.ground(level)) {
        (Color::Rgb(r, g, b), Color::Rgb(r1, g1, b1), Color::Rgb(r0, g0, b0)) => {
            let add = |c: u8, to: u8, from: u8| c.saturating_add(to.saturating_sub(from));
            Color::Rgb(add(r, r1, r0), add(g, g1, g0), add(b, b1, b0))
        }
        _ => c,
    };
    for (from, last) in nested {
        for x in from..=last {
            let c = &mut buf[(x, area.y)];
            c.fg = lit(c.fg);
            c.bg = capsule;
        }
        let [left, right] = icons().caps;
        for (x, end) in [(from - 1, left), (last + 1, right)] {
            if x < area.right() {
                buf[(x, area.y)].set_symbol(end).set_fg(capsule);
            }
        }
    }
}

/// The table in the cell the cursor is on, in the lower part of `body`: as high as its rows,
/// at most half. Returns what is left above it.
pub(super) fn draw_table_below(f: &mut Frame, body: Rect, panel: Rect, below: Option<&crate::app::tree::Below>, measure: crate::table::Measure, areas: &mut Vec<(Rect, crate::app::OnClick)>) -> Rect {
    use crate::app::OnClick;
    let Some(b) = below.filter(|_| body.height >= 10) else { return body };
    let table = b.table.as_ref().and_then(|p| if let crate::preview::Body::Table(t) = &p.body { Some((t, p.json.as_ref()?)) } else { None });
    let rows = table.map_or(1, |(t, _)| t.len().min(body.height as usize));
    let height = (rows as u16 + 3).min(body.height / 2);
    let above = Rect { height: body.height - height, ..body };
    // the line between, from edge to edge of the panel
    let line = Rect { x: panel.x, y: above.bottom(), width: panel.width, height: 1 };
    let title = match table {
        Some((t, json)) => format!(" {}  {} ", trunc(&json.path(b.node), (body.width as usize).saturating_sub(30)), sheet_view::rows_text(t.len())),
        None => " working… ".into(),
    };
    let fill = (line.width as usize).saturating_sub(title.width() + 3);
    f.render_widget(Paragraph::new(Line::from(vec![Span::styled("├─", fg(LAVENDER)), Span::styled(title, fg(SUBTEXT)), Span::styled("─".repeat(fill) + "┤", fg(LAVENDER))])), line);
    let Some((t, _)) = table else { return above };
    let area = Rect { y: line.y + 1, height: height - 1, ..body };
    let look = crate::table::Look { shapes: &[], stats: None, measure };
    let layout = t.layout_from(0, area.width as usize, &look);
    let (rows, foot) = preview_view::draw_table_ends(f, t.head(&layout, area.width as usize, &look), area, t.len());
    let shown = (rows.height as usize).min(t.len());
    f.render_widget(Paragraph::new((0..shown).map(|n| t.line(n, &layout, &[]).spans.into_iter().flat_map(crate::table::in_colors).collect::<Line>()).collect::<Vec<_>>()), rows);
    let mut clicks = Vec::new();
    preview_view::table_clicks(&mut clicks, &layout, &[], rows, t.summed().then_some(foot), |k| (k < shown).then_some(k));
    areas.extend(clicks.into_iter().map(|(r, c)| (r, if let OnClick::Cell(row, col) = c { OnClick::Below(row, col) } else { c })));
    areas.extend(preview_view::more_click(t, Some(b.node), &layout, area, &look));
    above
}
