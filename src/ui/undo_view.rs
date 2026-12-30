//! The undo popup: the end of the queue, the next step to undo marked, what was just
//! undone (or can be redone) struck out below.
use super::*;
use crate::ops::{Batch, DoneKind};

/// The steps shown of the queue.
const SHOWN: usize = 5;
/// How long the strike (first half) and the fading take.
const ANIMATION: std::time::Duration = std::time::Duration::from_millis(1000);

/// `label` with its last part struck out (`struck`: how much of it, 0 to 1).
fn strike(label: &str, struck: f32, style: Style) -> Vec<Span<'static>> {
    let chars: Vec<char> = label.chars().collect();
    let keep = (chars.len() as f32 * (1.0 - struck.clamp(0.0, 1.0))).round() as usize;
    let part = |c: &[char]| c.iter().collect::<String>();
    vec![Span::styled(part(&chars[..keep]), style), Span::styled(part(&chars[keep..]), style.add_modifier(Modifier::CROSSED_OUT))]
}

/// At the bottom right of `area`. Returns its height (0: not shown).
pub(super) fn draw_undo(f: &mut Frame, area: Rect, app: &mut App) -> u16 {
    app.hits.undo = Rect::default();
    let Some(v) = &app.undo_view else { return 0 };
    if !matches!(app.mode, Mode::Normal | Mode::Search(_) | Mode::Compare(_)) || area.width < 36 || area.height < 10 {
        return 0;
    }
    let w = area.width.saturating_sub(2).min(64);
    let inner_w = w as usize - 2;
    let now = SystemTime::now();
    // marker, label, age
    let row = |mark: Span<'static>, b: &Batch, struck: f32, style: Style, age_c: Color| -> Line<'static> {
        let age = dates::ago(std::time::UNIX_EPOCH + std::time::Duration::from_secs(b.time.max(0) as u64), now);
        let label = trunc(&b.label, inner_w.saturating_sub(age.width() + 6));
        let gap = inner_w.saturating_sub(3 + label.width() + age.width() + 1);
        let mut spans = vec![Span::raw(" "), mark, Span::raw(" ")];
        spans.extend(strike(&label, struck, style));
        spans.push(Span::styled(format!("{}{age} ", " ".repeat(gap)), fg(age_c)));
        Line::from(spans)
    };
    let faint = blend(SUBTEXT, MANTLE, 0.45);
    // how far the animation is (0 to 1)
    let t = v.done.map_or(1.0, |(_, at)| if app.cfg.transitions { (at.elapsed().as_secs_f32() / ANIMATION.as_secs_f32()).min(1.0) } else { 1.0 });
    let (line, fade) = ((t * 2.0).min(1.0), blend(faint, TEXT, t));
    let (u, y) = if app.cfg.vim_keys() { ("u", "y") } else { ("U", "Y") };
    let refused = v.refused.as_ref();

    let from = app.undo.len().saturating_sub(SHOWN);
    let tail = &app.undo[from..];
    let mut lines = Vec::new();
    for (i, b) in tail.iter().enumerate() {
        let next = i + 1 == tail.len();
        // where this session began
        if i > 0 && !b.earlier && tail[i - 1].earlier {
            let rule = "─".repeat(inner_w.saturating_sub(26));
            lines.push(Line::styled(format!("   ↑ earlier session {rule}"), fg(blend(OVERLAY0, MANTLE, 0.6))));
        }
        // more above: the top ones fade out
        let share = if from > 0 { [0.25, 0.5, 0.75].get(i).copied().unwrap_or(1.0) } else { 1.0 };
        let mark = if next { Span::styled(u, fg(LAVENDER).bold()) } else { Span::raw(" ") };
        let age_c = blend(OVERLAY0, MANTLE, share);
        lines.push(if refused.is_some_and(|(_, at)| *at == Some(from + i)) {
            row(mark, b, 0.0, fg(RED), age_c)
        } else if next && matches!(v.done, Some((DoneKind::Redo, _))) {
            // back: the strike goes, left to right, and the color comes
            row(mark, b, 1.0 - line, fg(blend(TEXT, faint, t)), age_c)
        } else {
            row(mark, b, 0.0, fg(blend(if next { TEXT } else { SUBTEXT }, MANTLE, share)), age_c)
        });
    }
    let next_row = (!tail.is_empty()).then(|| lines.len() - 1);
    if tail.is_empty() {
        lines.push(Line::styled("   nothing left to undo", fg(OVERLAY0)));
    }
    if v.asks {
        lines.push(Line::styled("   From an earlier session. Undo it?", fg(YELLOW)));
    }
    match (app.undoing.back(), app.redo.last()) {
        // on its way: struck out only once it's done
        (Some(o), _) => lines.push(row(super::list::busy_mark(true, MANTLE), &o.batch, if o.kind == DoneKind::Undo { 0.0 } else { 1.0 }, fg(if o.kind == DoneKind::Undo { TEXT } else { faint }), OVERLAY0)),
        (None, Some(b)) if matches!(v.done, Some((DoneKind::Undo, _))) => lines.push(row(Span::raw(" "), b, line, fg(fade), faint)),
        (None, Some(b)) => lines.push(row(Span::raw(" "), b, 1.0, fg(faint), faint)),
        _ => {}
    }
    if let Some((why, _)) = refused {
        for l in wrap_words(why, inner_w - 4).into_iter().take(4) {
            lines.push(Line::styled(format!("   {l}"), fg(RED)));
        }
    }
    // the keys, in the lower frame (clicked, too)
    let mut keys: Vec<(&str, String, Option<OnClick>)> = Vec::new();
    if v.asks {
        keys.push(("y", "undo it".into(), Some(OnClick::UndoEarlier)));
    } else if !app.undo.is_empty() {
        keys.push((u, "undo".into(), Some(OnClick::Undo)));
    }
    if !app.redo.is_empty() {
        keys.push((y, format!("redo ({})", app.redo.len()), Some(OnClick::Redo)));
    }
    if refused.is_some_and(|(_, at)| at.is_some()) {
        keys.push(("bksp", "forget it".into(), None));
    }
    if v.pinned || refused.is_some() {
        keys.push(("esc", if v.asks { "leave it" } else { "close" }.into(), Some(OnClick::UndoList)));
    }
    let h = lines.len() as u16 + 2;
    let r = Rect { x: area.right() - w - 1, y: area.bottom().saturating_sub(h + 1).max(area.y), width: w, height: h.min(area.height) };
    let mut areas = Vec::new();
    let mut spans = vec![Span::raw(" ")];
    let mut x = r.x + 2;
    for (i, (k, d, click)) in keys.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" · ", fg(OVERLAY0)));
            x += 3;
        }
        let kw = (k.width() + 1 + d.width()) as u16;
        if let Some(c) = click {
            areas.push((Rect { x, y: r.bottom() - 1, width: kw, height: 1 }, c));
        }
        x += kw;
        spans.extend([Span::styled(k.to_string(), fg(LAVENDER).bold()), Span::styled(format!(" {d}"), fg(SUBTEXT))]);
    }
    spans.push(Span::raw(" "));
    if let Some(n) = next_row {
        areas.push((Rect { x: r.x + 1, y: r.y + 1 + n as u16, width: r.width - 2, height: 1 }, OnClick::Undo));
    }
    let count = if app.undo.len() > SHOWN { format!(" Undo ({}) ", app.undo.len()) } else { " Undo ".into() };
    let color = if refused.is_some() { RED } else { LAVENDER };
    let block = panel_block(color).style(Style::default().bg(MANTLE)).title(Span::styled(count, fg(color).bold())).title_bottom(Line::from(spans).left_aligned());
    f.render_widget(Clear, r);
    f.render_widget(Paragraph::new(lines).block(block), r);
    app.hits.undo = r;
    app.hits.areas.extend(areas);
    h + 1
}
