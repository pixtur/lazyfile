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
    let name = t.preview.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let kind = kind_of(&name, false);
    let about = match &t.found {
        Some(found) => format!("  {} found", group_digits(found.hits.len() as u64)),
        None => format!("  {} values", group_digits(t.json.len() as u64 - 1)),
    };
    let head = vec![
        Span::styled(format!("{} ", file_icon(&name, kind)), fg(crate::theme::file_color(&name, kind))),
        Span::styled(trunc(&name, width.saturating_sub(about.width() + 14)), fg(LAVENDER).bold()),
        Span::styled(about, fg(SUBTEXT)),
        Span::styled(if t.working { "  working…" } else { "" }, fg(YELLOW)),
    ];
    f.render_widget(Paragraph::new(Line::from(head)), Rect { height: 1, ..area });

    let (label, text) = match t.at() {
        // (what is in an object or a list is in the tree)
        Some(n) => (t.json.path_line(n), if t.json.opens(n) { String::new() } else { t.json.value(n) }),
        None => (Span::raw(""), String::new()),
    };
    let hint = if app.cfg.vim_keys() { "/ finds keys and values" } else { "type to find keys and values" };
    let low = sheet_view::draw_below(f, area, label, &text, (&t.filter, t.typing, hint), Vec::new());

    let body = Rect { y: area.y + 2, height: area.height.saturating_sub(2 + low), ..area };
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
        for x in body.left()..body.right() {
            // (what has a ground of its own, a capsule, keeps it)
            if let Some(c) = f.buffer_mut().cell_mut((x, y)).filter(|c| matches!(c.bg, Color::Reset | BASE | MANTLE)) {
                c.set_bg(cursor_bg());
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
        Some((t, json)) => format!(" {}  {} rows ", trunc(&json.path(b.node), (body.width as usize).saturating_sub(30)), group_digits(t.len() as u64)),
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
