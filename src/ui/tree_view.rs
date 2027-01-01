//! Inside a JSON file: the tree, the way to the cursor's value and the value below.
use super::*;

pub(super) fn draw_tree(f: &mut Frame, area: Rect, panel: Rect, app: &mut App) {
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

    let (label, text) = match t.node() {
        // (what is in an object or a list is in the tree)
        Some(n) => (t.json.path_line(n), if t.json.opens(n) { String::new() } else { t.json.value(n) }),
        None => (Span::raw(""), String::new()),
    };
    let hint = if app.cfg.vim_keys() { "/ finds keys and values" } else { "type to find keys and values" };
    let low = sheet_view::draw_below(f, area, label, &text, (&t.filter, t.typing, hint), Vec::new());

    let body = Rect { y: area.y + 2, height: area.height.saturating_sub(2 + low), ..area };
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
        f.buffer_mut().set_style(Rect { y, height: 1, ..body }, Style::default().bg(cursor_bg()));
    }
    let (len, top) = (t.rows.len(), t.top);
    for k in 0..h.min(len - top.min(len)) {
        app.hits.areas.push((Rect { y: body.y + k as u16, height: 1, ..body }, crate::app::OnClick::Node(top + k)));
    }
    app.hits.preview = body;
    scrollbar(f, &mut app.hits.scrollbars, Rect { y: body.y, height: body.height, ..panel }, crate::app::Scrolls::Tree, [len, h, top], SURFACE1);
}
