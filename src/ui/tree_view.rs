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
    let hint = if app.cfg.vim_keys() { "/ finds keys and values" } else { "type to find keys and values" };
    let working = (if t.working { "working…" } else { "" }.to_string(), YELLOW, 1);
    // (what is in an object or a list is in the tree)
    let plain = t.node().filter(|&n| !t.json.opens(n));
    let value = plain.map_or((String::new(), TEXT), |n| (t.json.value(n), t.json.color(n)));
    let whole = sheet_view::draw_frame(f, panel, &t.preview.path, (&way, &value.0, value.1), &about, (&t.filter, t.typing, hint), vec![working]);

    // a value that its line and the frame cut off: whole at the bottom
    let cut = t.rows.get(t.row).filter(|r| !whole && t.json.line(r, width + 2).width() > t.json.line(r, width).width());
    let low = cut.map_or(0, |_| sheet_view::draw_below(f, area, Span::raw(""), &value.0));
    let body = Rect { height: area.height.saturating_sub(low), ..area };
    let body = draw_table_below(f, body, panel, below, app.measure, &mut app.hits.areas);
    let h = body.height as usize;
    if h == 0 {
        return;
    }
    if t.follow {
        t.top = t.top.clamp((t.row + 1).saturating_sub(h), t.row);
    }
    t.top = t.top.min(t.rows.len().saturating_sub(h));
    let marks = sheet_view::marks(&sheet::words(&t.filter));
    let shown: Vec<Line> = t.rows.iter().skip(t.top).take(h).map(|r| t.json.line(r, width)).map(|l| marks.as_ref().map_or(l.clone(), |re| preview_view::mark_matches(l, re))).collect();
    f.render_widget(Paragraph::new(shown), body);
    if t.rows.is_empty() {
        f.render_widget(Paragraph::new(Line::styled("Not found. Esc shows all", fg(OVERLAY0))), body);
    } else if (t.top..t.top + h).contains(&t.row) {
        let y = body.y + (t.row - t.top) as u16;
        // (on the bright ground of a table in a table as much brighter than that)
        let level = t.rows[t.row].level();
        let bar = if level > 1 { blend(LAVENDER, crate::json::ground(level), CURSOR_TINT) } else { cursor_bg() };
        for x in body.left()..body.right() {
            let Some(c) = f.buffer_mut().cell_mut((x, y)) else { continue };
            // (no corners in the bar but those of the tab on an open table)
            let tab = t.rows[t.row].tab.then(|| crate::json::tab_ground(level + 1));
            if Some(c.fg) != tab && crate::theme::corners().is_some_and(|k| k.contains(&c.symbol())) {
                c.set_symbol(" ");
            }
            // (what has a ground of its own, a capsule or that tab, keeps it)
            if matches!(c.bg, Color::Reset | BASE) || crate::json::is_ground(c.bg) && Some(c.bg) != tab {
                c.set_bg(bar);
            }
        }
    }
    let (len, top) = (t.rows.len(), t.top);
    for k in 0..h.min(len - top.min(len)) {
        app.hits.areas.push((Rect { y: body.y + k as u16, height: 1, ..body }, crate::app::OnClick::Node(top + k)));
    }
    app.hits.preview = body;
    scrollbar(f, &mut app.hits.scrollbars, Rect { y: body.y, height: body.height, ..panel }, crate::app::Scrolls::Tree, [len, h, top], SURFACE1);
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
    let mut lines = t.head(&layout, area.width as usize, &look).to_vec();
    let shown = (area.height as usize).saturating_sub(2).min(t.len());
    lines.extend((0..shown).map(|n| t.line(n, &layout, &[])));
    f.render_widget(Paragraph::new(lines), area);
    let mut clicks = Vec::new();
    preview_view::table_clicks(&mut clicks, &layout, area, |k| (k < shown).then_some(k));
    areas.extend(clicks.into_iter().map(|(r, c)| (r, if let OnClick::Cell(row, col) = c { OnClick::Below(row, col) } else { c })));
    above
}
