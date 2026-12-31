//! The compare view: two folders side by side, what differs, the diff of a file.
use super::*;

/// A time apart, roughly: `40s`, `5m`, `3h`, `2d`, `3w`, `4mo`, `2y`.
pub(super) fn apart(d: std::time::Duration) -> String {
    let s = d.as_secs();
    let (m, h, day) = (60, 3600, 86400);
    match s {
        _ if s < m => format!("{s}s"),
        _ if s < h => format!("{}m", s / m),
        _ if s < day => format!("{}h", s / h),
        _ if s < 14 * day => format!("{}d", s / day),
        _ if s < 60 * day => format!("{}w", s / (7 * day)),
        _ if s < 365 * day => format!("{}mo", s / (30 * day)),
        _ => format!("{}y", s / (365 * day)),
    }
}

/// What only the older file has.
fn old_color() -> Color {
    blend(BLUE, BASE, 0.75)
}

/// The colors of the left and the right side's lines: the newer green, the older a darker
/// blue. Neither newer: two others, green would claim something.
fn side_colors(newer: Option<bool>) -> [Color; 2] {
    let old = old_color();
    match newer {
        Some(true) => [GREEN, old],
        Some(false) => [old, GREEN],
        None => [YELLOW, MAUVE],
    }
}

/// The narrowest the two sides fit beside each other.
const BESIDE_W: usize = 40;

/// The differences in the order they are shown, and which side is newer in that: one above
/// the other, the old lines come first, whichever side they are on; side by side, left is
/// left.
fn in_order(d: &crate::compare::Diff, newer: Option<bool>, beside: bool, width: usize) -> (std::borrow::Cow<'_, crate::compare::Diff>, Option<bool>) {
    use std::borrow::Cow;
    let beside = beside && width >= BESIDE_W && matches!(d, crate::compare::Diff::Text { .. });
    if newer == Some(true) && !beside { (Cow::Owned(d.mirrored()), Some(false)) } else { (Cow::Borrowed(d), newer) }
}

/// How much differs, by side: `62 new · 11 old lines` when one side is newer (`newer`: the
/// left one), else which side they are on.
fn diff_counts(d: &crate::compare::Diff, newer: Option<bool>) -> Vec<Span<'static>> {
    use crate::compare::Diff;
    let dim = fg(OVERLAY0);
    let [lc, rc] = side_colors(newer);
    match d {
        Diff::None(_) => Vec::new(),
        Diff::Text { left_only: 0, right_only: 0, .. } => vec![Span::styled("only line breaks differ", fg(PEACH))],
        Diff::Text { left_only, right_only, .. } => {
            let (l, r, unit) = match newer {
                Some(true) => ("new", "old", " lines"),
                Some(false) => ("old", "new", " lines"),
                None => ("only left", "only right", ""),
            };
            let mut v = [Span::styled(format!("{left_only} {l}"), fg(lc)), Span::styled(format!("{right_only} {r}"), fg(rc))];
            // (the old first, as below)
            if newer == Some(true) {
                v.reverse();
            }
            let [a, b] = v;
            vec![a, Span::styled(" · ", dim), b, Span::styled(unit, dim)]
        }
        Diff::Binary { differing, .. } => vec![Span::styled(format!("{differing} byte{}", if *differing == 1 { "" } else { "s" }), fg(PEACH)), Span::styled(" differ", dim)],
    }
}

/// Which side of a pair is newer: the left one (true), the right one, neither.
fn newer_side(r: &crate::compare::Row) -> Option<bool> {
    use crate::compare::State;
    match r.state {
        State::Left if r.left.is_some() && r.right.is_some() => Some(true),
        State::Right if r.left.is_some() && r.right.is_some() => Some(false),
        _ => None,
    }
}

/// The differences inside a pair of files, `width` columns wide: how much, where in the file,
/// then what.
fn diff_lines(d: &crate::compare::Diff, width: usize, wrap: bool, newer: Option<bool>) -> Vec<Line<'static>> {
    use crate::compare::Diff;
    let mut out = Vec::new();
    if let Diff::Text { spots, .. } | Diff::Binary { spots, .. } = d {
        out.push(Line::from(diff_counts(d, newer)));
        out.extend(spots_lines(spots, width, side_colors(newer)));
    }
    out.extend(diff_body(d, width, wrap, side_colors(newer)).lines);
    out
}

/// What differs, line by line, and where in the file each line is (as the strip's scale has
/// it: lines, or bytes, of `total`), and whether it is a change.
struct DiffBody {
    lines: Vec<Line<'static>>,
    at: Vec<(u64, bool)>,
    /// Which sides have it (left, right).
    sides: Vec<[bool; 2]>,
    total: u64,
}

/// How the differences are shown.
struct DiffLook {
    colors: [Color; 2],
    wrap: bool,
    /// The two sides next to each other (text, where there's room).
    beside: bool,
    /// Scrolled to this place in the file, whatever row that is.
    keep: Option<u64>,
}

/// `n` unchanged lines left out: a dotted line to the right edge, a cut through the text,
/// with their number at its start, or centered on column `middle`.
fn cut_line(n: usize, width: usize, middle: Option<usize>) -> Line<'static> {
    let text = format!(" {n} unchanged line{} ", if n == 1 { "" } else { "s" });
    let faint = fg(SURFACE1);
    // (below the text, which starts behind the bars)
    let before = middle.map_or(1, |m| m.saturating_sub(text.width() / 2 + 2)).max(1);
    let after = width.saturating_sub(2 + before + text.width());
    Line::from(vec![Span::raw("  "), Span::styled("⋯".repeat(before), faint), Span::styled(text, fg(OVERLAY0).italic()), Span::styled("⋯".repeat(after), faint)])
}

/// The differences of two texts side by side: a changed line beside its new version, what
/// only one side has beside nothing. Wrapped here already (a row is as high as its longer
/// side).
fn beside_body(d: &crate::compare::Diff, lines: &[crate::compare::DLine], width: usize, wrap: bool, colors: [Color; 2]) -> DiffBody {
    use crate::compare::DLine;
    let cell = (width - 1) / 2;
    // each side as in the stacked view, only half as wide
    let body = diff_body(d, cell, wrap, colors);
    let mut out = DiffBody { lines: Vec::new(), at: Vec::new(), sides: Vec::new(), total: body.total };
    let mut all: Vec<Option<Line<'static>>> = body.lines.into_iter().map(Some).collect();
    let rows = |l: Option<Line<'static>>| match l {
        Some(l) if wrap => wrap_change(l, cell),
        Some(l) => vec![l],
        None => Vec::new(),
    };
    // (the ground of a line goes with its spans: the row holds two)
    let spans = |l: Line<'static>| -> Vec<Span<'static>> { l.spans.into_iter().map(|s| Span::styled(s.content, l.style.patch(s.style))).collect() };
    let mut push = |left: Option<Line<'static>>, right: Option<Line<'static>>, across: Option<Line<'static>>, at: (u64, bool)| {
        if let Some(l) = across {
            out.lines.push(l);
            out.at.push(at);
            out.sides.push([true, true]);
        }
        let sides = [left.is_some(), right.is_some()];
        let (mut left, mut right) = (rows(left).into_iter(), rows(right).into_iter());
        loop {
            let (l, r) = (left.next(), right.next());
            if l.is_none() && r.is_none() {
                break;
            }
            let mut row = l.map(spans).unwrap_or_default();
            let used: usize = row.iter().map(|s| s.width()).sum();
            row.push(Span::raw(" ".repeat(cell.saturating_sub(used))));
            row.push(Span::styled("│", fg(SURFACE1)));
            row.extend(r.map(spans).unwrap_or_default());
            out.lines.push(Line::from(row));
            out.at.push(at);
            out.sides.push(sides);
        }
    };
    let mut i = 0;
    while i < lines.len() {
        // (one line through both, across the one between them)
        if let DLine::Skipped(n) = lines[i] {
            push(None, None, Some(cut_line(n, width, Some(cell))), body.at[i]);
            i += 1;
            continue;
        }
        if matches!(lines[i], DLine::Same(_)) {
            let l = all[i].take();
            push(l.clone(), l, None, body.at[i]);
            i += 1;
            continue;
        }
        let end = i + lines[i..].iter().take_while(|l| matches!(l, DLine::Left(_) | DLine::Right(_))).count();
        let of = |left: bool| (i..end).filter(move |&k| matches!(lines[k], DLine::Left(_)) == left).collect::<Vec<_>>();
        let (ls, rs) = (of(true), of(false));
        for k in 0..ls.len().max(rs.len()) {
            let (l, r) = (ls.get(k), rs.get(k));
            let at = body.at[*l.or(r).unwrap_or(&i)];
            push(l.and_then(|&l| all[l].take()), r.and_then(|&r| all[r].take()), None, at);
        }
        i = end;
    }
    out
}

/// The differences below what stays in view: the strip of where the changes are, the part
/// shown lit in it, then the changes, scrolled. Returns how far they are scrolled (kept
/// within bounds), how many there are and how many fit.
fn draw_diff(f: &mut Frame, area: Rect, d: &crate::compare::Diff, look: DiffLook, scroll: usize, strip: &mut Option<crate::app::DiffStrip>) -> (usize, usize, usize) {
    use crate::compare::Diff;
    let width = area.width as usize;
    let DiffLook { colors, wrap, beside, keep } = look;
    let (body, wrap, split) = match d {
        Diff::Text { lines, .. } if beside && width >= BESIDE_W => (beside_body(d, lines, width, wrap, colors), false, Some(area.x + (area.width - 1) / 2)),
        _ => (diff_body(d, width, wrap, colors), wrap, None),
    };
    let scroll = keep.and_then(|k| body.at.iter().position(|a| a.0 >= k)).unwrap_or(scroll);
    let (n, mut area) = (body.lines.len(), area);
    let spots = if let Diff::Text { spots, .. } | Diff::Binary { spots, .. } = d { Some(spots) } else { None };
    let strip_at = Rect { height: 2.min(area.height), ..area };
    if spots.is_some() {
        let taken = strip_at.height;
        area = Rect { y: area.y + taken, height: area.height - taken, ..area };
    }
    // the last start that still fills the view (wrapped, a line is several rows)
    let rows = |l: &Line<'static>| if wrap && l.width() > width { wrap_change(l.clone(), width).len() } else { 1 };
    let fit = |lines: &mut dyn Iterator<Item = &Line<'static>>, room: usize| {
        let mut used = 0;
        lines.take_while(|l| { used += rows(l); used <= room }).count().max(1)
    };
    let h = area.height as usize;
    let fits = fit(&mut body.lines.iter().rev(), h);
    let scroll = scroll.min(n.saturating_sub(fits));
    if let Some(spots) = spots {
        // the part in view, on the strip
        let end = (scroll + fit(&mut body.lines.iter().skip(scroll), h)).min(n);
        // (in a changed part the right lines are beside the left ones: the first line in view
        // isn't always the first in the file)
        let from = body.at[scroll.min(n)..end].iter().map(|a| a.0).min().unwrap_or(0);
        let to = (scroll..end).map(|i| if body.at[i].1 { body.at[i].0 + 1 } else { body.at.get(i + 1).map_or(body.total, |a| a.0) }).max().unwrap_or(body.total);
        let to = if end == n && scroll == 0 { body.total } else { to };
        let col = |at: u64| (at as u128 * width as u128 / body.total.max(1) as u128) as usize;
        let a = col(from).min(width.saturating_sub(1));
        let b = (to as u128 * width as u128).div_ceil(body.total.max(1) as u128) as usize;
        let b = b.clamp(a + 1, width.max(a + 1));
        // the old above the new, side by side as well
        let turned = colors[0] == GREEN;
        let shown = if turned { spots_lines(&[spots[1].clone(), spots[0].clone()], width, [colors[1], colors[0]]) } else { spots_lines(spots, width, colors) };
        f.render_widget(Paragraph::new(shown.to_vec()), strip_at);
        // which spots have a dot (the rest is the faint line)
        let mut is_dot = |row: u16, c: Color| -> Vec<bool> {
            let y = strip_at.y + row;
            (strip_at.x..strip_at.right()).map(|x| y < strip_at.bottom() && f.buffer_mut()[(x, y)].fg == strip_color(c)).collect()
        };
        let top = if turned { [colors[1], colors[0]] } else { colors };
        let dots = [is_dot(0, top[0]), is_dot(1, top[1])];
        // (all of it in view: nothing to say)
        if n > fits {
            let lit = Rect { x: strip_at.x + a as u16, width: (b - a) as u16, height: 2, ..strip_at }.intersection(strip_at);
            for p in lit.positions() {
                strip_ground(&mut f.buffer_mut()[p], SURFACE0, dots[(p.y - strip_at.y) as usize][(p.x - strip_at.x) as usize]);
            }
        }
        *strip = Some(crate::app::DiffStrip { area: strip_at, at: body.at, total: body.total, text: area, rows: Vec::new(), split, turned, dots });
    }
    // the rows shown, each with its line
    let mut shown: Vec<Line> = Vec::new();
    for (i, l) in body.lines.into_iter().enumerate().skip(scroll).take(h) {
        shown.extend(if wrap { wrap_change(l, width) } else { vec![l] });
        shown.truncate(h);
        if let Some(s) = strip {
            let (at, changed) = s.at[i];
            // (up to where the next one is)
            let next = s.at.get(i + 1).map_or(s.total, |a| a.0);
            let lines = if changed { 1 } else { next.saturating_sub(at).max(1) };
            s.rows.resize(shown.len(), crate::app::DiffRow { at, changed, sides: body.sides[i], lines });
        }
    }
    f.render_widget(Paragraph::new(shown), area);
    (scroll, n, fits)
}

/// The name on the left, how much differs in the middle, which is newer on the right; on two
/// lines where one is too narrow. Returns the lines taken.
fn draw_diff_head(f: &mut Frame, area: Rect, name: Line<'static>, counts: Line<'static>, verdict: Line<'static>) -> u16 {
    let (w, cw, vw) = (area.width as usize, counts.width(), verdict.width());
    let one = name.width() + cw + vw + 4 <= w;
    let part = |x: usize, y: u16, width: usize| Rect { x: area.x + x.min(w) as u16, y: area.y + y, width: width.min(w.saturating_sub(x)) as u16, height: 1 }.intersection(area);
    f.render_widget(Paragraph::new(name.clone()), part(0, 0, w));
    let y = u16::from(!one);
    // (centered; next to a long name: between the two)
    let from = if one { name.width() + 2 } else { 0 };
    let last = w.saturating_sub(vw + 2 + cw);
    let x = if one { (w.saturating_sub(cw) / 2).clamp(from.min(last), last) } else { 0 };
    f.render_widget(Paragraph::new(counts), part(x, y, cw));
    if one || cw + 2 + vw <= w {
        f.render_widget(Paragraph::new(verdict), part(w - vw, y, vw));
    }
    (y + 1).min(area.height)
}

/// The thin bar before a changed line, in its side's color.
fn change_bar(col: Color) -> Span<'static> {
    Span::styled("▎ ", fg(blend(col, BASE, 0.55)))
}

/// The ground of a changed line: only a hint, the changed words stand out on it.
fn changed_ground(col: Color) -> Style {
    Style::default().bg(blend(col, BASE, 0.06))
}

/// A line of the differences wrapped to `width`: its rows start under its text, the bar
/// only before the first.
fn wrap_change(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    if line.width() <= width || width < 4 || line.spans.first().is_none_or(|s| s.width() != 2) {
        return vec![line];
    }
    let style = line.style;
    let mut spans = line.spans;
    let lead = spans.remove(0);
    let rows = crate::markdown::wrap_rows(Line::from(spans).style(style), width - 2, false);
    let leads = std::iter::once(lead).chain(std::iter::repeat(Span::raw("  ")));
    leads.zip(rows).map(|(lead, r)| Line::from(std::iter::once(lead).chain(r.spans).collect::<Vec<_>>()).style(style)).collect()
}

/// Text lines with a bar in their side's color (`side_colors`), binary rows in hex
/// with the bytes that differ bright.
fn diff_body(d: &crate::compare::Diff, width: usize, wrap: bool, [lc, rc]: [Color; 2]) -> DiffBody {
    use crate::compare::{DLine, Diff};
    let dim = fg(OVERLAY0);
    // wrapping: whole lines (the paragraph wraps them); else cut at the edge
    let cut = |t: &str, w: usize| -> String {
        let t = t.replace('\t', "    ");
        if wrap { t } else { trunc(&t, w) }
    };
    match d {
        Diff::None(why) => DiffBody { lines: vec![Line::styled(why.clone(), dim)], at: vec![(0, false)], sides: vec![[true, true]], total: 1 },
        Diff::Text { lines, .. } => {
            let mut out = Vec::new();
            let (rows, total) = crate::compare::side_by_side(lines);
            let at = rows.into_iter().zip(lines).map(|(at, l)| (at, matches!(l, DLine::Left(_) | DLine::Right(_)))).collect();
            // a run of left lines followed by a run of right ones: the k-th of each are
            // two versions of a line, compared by words
            let mut partner: Vec<Option<usize>> = vec![None; lines.len()];
            let mut i = 0;
            while i < lines.len() {
                let l0 = i;
                while i < lines.len() && matches!(lines[i], DLine::Left(_)) {
                    i += 1;
                }
                let r0 = i;
                while i < lines.len() && matches!(lines[i], DLine::Right(_)) {
                    i += 1;
                }
                for k in 0..(r0 - l0).min(i - r0) {
                    partner[l0 + k] = Some(r0 + k);
                    partner[r0 + k] = Some(l0 + k);
                }
                if i == l0 {
                    i += 1;
                }
            }
            let text_of = |l: &DLine| match l {
                DLine::Left(t) | DLine::Right(t) | DLine::Same(t) => t.replace('\t', "    "),
                DLine::Skipped(_) => String::new(),
            };
            let room = width.saturating_sub(2);
            // a changed line: its changed words bright on a stronger ground; starting
            // shortly before the first change when that would be past the edge
            // the first change of a pair of lines (both start there, so they line up)
            let first_change = |p: &crate::compare::Marked| p.iter().take_while(|(_, k)| !k).map(|(p, _)| p.width()).sum::<usize>();
            let changed_line = |pieces: crate::compare::Marked, first: usize, col: Color| -> Line<'static> {
                // the words that were replaced: struck through
                let mark = fg(TEXT).bg(blend(col, BASE, 0.28));
                let mark = if col == old_color() { mark.crossed_out() } else { mark };
                let mut skip = if !wrap && first + 8 > room { first.saturating_sub(room / 3) } else { 0 };
                let mut spans = vec![change_bar(col)];
                let mut used = 0;
                if skip > 0 {
                    spans.push(Span::styled("…", fg(OVERLAY0)));
                    used += 1;
                }
                for (p, k) in pieces {
                    let mut p: String = p;
                    if skip > 0 {
                        let n = p.chars().count();
                        let drop = skip.min(n);
                        p = p.chars().skip(drop).collect();
                        skip -= drop;
                        if p.is_empty() {
                            continue;
                        }
                    }
                    if !wrap && used >= room {
                        break;
                    }
                    let p = if wrap { p } else { trunc(&p, room - used) };
                    used += p.width();
                    spans.push(Span::styled(p, if k { mark } else { fg(TEXT) }));
                }
                Line::from(spans).style(changed_ground(col))
            };
            for (i, l) in lines.iter().enumerate() {
                out.push(match (l, partner[i]) {
                    (DLine::Left(_), Some(j)) => {
                        let (a, b) = crate::compare::word_marks(&text_of(l), &text_of(&lines[j]));
                        let first = first_change(&a).min(first_change(&b));
                        changed_line(a, first, lc)
                    }
                    (DLine::Right(_), Some(j)) => {
                        let (a, b) = crate::compare::word_marks(&text_of(&lines[j]), &text_of(l));
                        let first = first_change(&a).min(first_change(&b));
                        changed_line(b, first, rc)
                    }
                    (DLine::Same(t), _) => Line::from(vec![Span::styled("  ", dim), Span::styled(cut(t, room), fg(SUBTEXT))]),
                    (DLine::Left(t), None) => Line::from(vec![change_bar(lc), Span::styled(cut(t, room), fg(TEXT))]).style(changed_ground(lc)),
                    (DLine::Right(t), None) => Line::from(vec![change_bar(rc), Span::styled(cut(t, room), fg(TEXT))]).style(changed_ground(rc)),
                    (DLine::Skipped(n), _) => cut_line(*n, width, None),
                });
            }
            let sides = lines.iter().map(|l| [!matches!(l, DLine::Right(_)), !matches!(l, DLine::Left(_))]).collect();
            DiffBody { lines: out, at, sides, total }
        }
        Diff::Binary { rows, left_len, right_len, .. } => {
            let mut out: Vec<Line> = Vec::new();
            let mut places: Vec<(u64, bool)> = Vec::new();
            let mut sides = Vec::new();
            // a hex dump, the two sides stacked: the address once, the left bytes and
            // their text, then under them the right ones; the bytes that differ bright.
            // 16 bytes a row when there's room, else 8
            let digits = format!("{:x}", (*left_len).max(*right_len).max(1)).len().max(4);
            let k = if width >= digits + 1 + 16 * 3 + 16 { 16 } else { 8 };
            let text_of = |x: u8| if x.is_ascii_graphic() || x == b' ' { x as char } else { '.' };
            // a gap in the addresses: an empty line
            let mut next: Option<u64> = None;
            for row in rows {
                for (part, (a, b)) in row.left.chunks(k).zip(row.right.chunks(k)).enumerate() {
                    if a == b {
                        continue;
                    }
                    let at = row.offset + (part * k) as u64;
                    if next.is_some_and(|n| n != at) {
                        out.push(Line::raw(""));
                        places.push((at, false));
                        sides.push([true, true]);
                    }
                    next = Some(at + k as u64);
                    for (first, side, other, c) in [(true, a, b, lc), (false, b, a, rc)] {
                        let lead = if first { format!("{:0digits$x} ", row.offset + (part * k) as u64) } else { " ".repeat(digits + 1) };
                        let mut spans = vec![Span::styled(lead, dim)];
                        let style = |i: usize, x: &u8| if other.get(i) != Some(x) { fg(c).bold() } else { fg(OVERLAY0) };
                        for (i, x) in side.iter().enumerate() {
                            spans.push(Span::styled(format!("{x:02x} "), style(i, x)));
                        }
                        spans.push(Span::raw(" ".repeat((k - side.len()) * 3)));
                        for (i, x) in side.iter().enumerate() {
                            spans.push(Span::styled(text_of(*x).to_string(), style(i, x)));
                        }
                        out.push(Line::from(spans));
                        places.push((at, true));
                        sides.push([first, !first]);
                    }
                }
            }
            DiffBody { lines: out, at: places, sides, total: (*left_len).max(*right_len) }
        }
    }
}

/// Two folders, short: as many last parts as tell them apart, one parent before those
/// (`…/` when more was cut). Each as (the parent part, the telling part).
pub(super) fn telling_apart(a: &Path, b: &Path) -> ((String, String), (String, String)) {
    let parts = |p: &Path| -> Vec<String> { tilde(p).split('/').filter(|s| !s.is_empty()).map(String::from).collect() };
    let (pa, pb) = (parts(a), parts(b));
    let max = pa.len().max(pb.len()).max(1);
    let k = (1..=max).find(|&k| pa[pa.len().saturating_sub(k)..] != pb[pb.len().saturating_sub(k)..]).unwrap_or(max);
    let side = |p: &[String]| -> (String, String) {
        let own_at = p.len().saturating_sub(k);
        let parent_at = own_at.saturating_sub(1);
        let mut parent = String::new();
        if parent_at > 0 {
            parent.push_str("…/");
        } else if p.first().is_some_and(|f| f != "~" && !f.ends_with(':')) {
            parent.push('/');
        }
        for x in &p[parent_at..own_at] {
            parent.push_str(x);
            parent.push('/');
        }
        (parent, p[own_at..].join("/"))
    };
    (side(&pa), side(&pb))
}

/// Bytes with a space between thousands: `1 834 567`.
pub fn grouped(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// A value that differs: the left one over the right one, from the first character that
/// changes to the end in bold (so the smaller units below the change stand out too).
pub(super) fn changed_pair(label: &str, l: &str, r: &str) -> Vec<Line<'static>> {
    let (lc, rc): (Vec<char>, Vec<char>) = (l.chars().collect(), r.chars().collect());
    let first = lc.iter().zip(&rc).take_while(|(a, b)| a == b).count();
    let line = |lead: &str, mine: &[char]| -> Line<'static> {
        let cut = first.min(mine.len());
        Line::from(vec![
            Span::styled(lead.to_string(), fg(OVERLAY0)),
            Span::styled(mine[..cut].iter().collect::<String>(), fg(TEXT)),
            Span::styled(mine[cut..].iter().collect::<String>(), fg(TEXT).bold()),
        ])
    };
    vec![line(label, &lc), line(&" ".repeat(label.chars().count()), &rc)]
}

/// How strong the line between the dots of the strip is, of the dots' own strength.
const TRACK: f32 = 0.2;

/// Where in a file the changes are: a dot for each spot that changed, the left side's
/// above, the right side's right below, in their colors, two columns a character. Between
/// them a faint line in each row, as below the calendar's dots: the two touch.
pub(super) fn spots_lines(spots: &crate::compare::Spots, width: usize, colors: [Color; 2]) -> [Line<'static>; 2] {
    let cols = width.max(1) * 2;
    // `dots`: the braille dots of the left and the right column
    let line = |spots: &[bool], dots: [u32; 2], gap: char, color: Color| -> Line<'static> {
        let n = spots.len().max(1);
        let changed = |c: usize| {
            let (a, b) = (c * n / cols, ((c + 1) * n / cols).max(c * n / cols + 1).min(n));
            spots[a..b].iter().any(|&s| s)
        };
        let glyph = |bits: u32| char::from_u32(0x2800 + bits).unwrap_or(' ');
        let color = strip_color(color);
        let track = blend(color, BASE, TRACK);
        let mut spans: Vec<Span<'static>> = Vec::new();
        for i in 0..width {
            let bits = (if changed(2 * i) { dots[0] } else { 0 }) | (if changed(2 * i + 1) { dots[1] } else { 0 });
            let (c, st) = if bits == 0 { (gap, fg(track)) } else { (glyph(bits), fg(color)) };
            match spans.last_mut() {
                Some(s) if s.style == st => s.content.to_mut().push(c),
                _ => spans.push(Span::styled(c.to_string(), st)),
            }
        }
        Line::from(spans)
    };
    // (the bottom dots, then the top ones: they touch)
    [line(&spots[0], [0x40, 0x80], '▁', colors[0]), line(&spots[1], [0x01, 0x08], '▔', colors[1])]
}

/// A side's color as the strip has it: quieter than the lines themselves.
fn strip_color(c: Color) -> Color {
    blend(c, BASE, if c == old_color() { 0.6 } else { 0.8 })
}

/// A cell of the strip on another ground: the faint line stays as faint on it.
pub(super) fn strip_ground(cell: &mut ratatui::buffer::Cell, bg: Color, dot: bool) {
    let old = if let Color::Rgb(..) = cell.bg { cell.bg } else { BASE };
    if !dot && let (Color::Rgb(r, g, b), Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) = (cell.fg, old, bg) {
        let on = |c: u8, from: u8, to: u8| (c as f32 + (to as f32 - from as f32) * (1.0 - TRACK)).round().clamp(0.0, 255.0) as u8;
        cell.fg = Color::Rgb(on(r, r1, r2), on(g, g1, g2), on(b, b1, b2));
    }
    cell.bg = bg;
}

/// The color of a compare state.
pub(super) fn state_color(s: crate::compare::State) -> Color {
    match s {
        crate::compare::State::Same => OVERLAY0,
        crate::compare::State::Left => GREEN,
        crate::compare::State::Right => BLUE,
        crate::compare::State::Differs => PEACH,
    }
}

/// `:compare` on two files: which they are, then what differs, over the whole width.
fn draw_two_files(f: &mut Frame, area: Rect, app: &mut App) {
    use crate::compare::State;
    let (wrap, beside) = (app.wrap, app.beside);
    let Mode::Compare(c) = &mut app.mode else { return };
    let dim = fg(OVERLAY0);
    let block = panel_block(LAVENDER).title(Line::from(vec![Span::raw(" "), Span::styled("Compare", fg(LAVENDER).bold()), Span::raw(" ")]));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    let width = inner.width as usize;
    let row = c.focused().cloned();
    let newer = row.as_ref().and_then(newer_side);
    let colors = side_colors(newer);
    let diff = row.as_ref().and_then(|r| c.diffs.get(&r.rel)).filter(|_| row.as_ref().is_some_and(|r| r.state != State::Same));
    // the lines only in this file, behind its name
    let count = |left: bool| -> String {
        let Some(crate::compare::Diff::Text { left_only, right_only, .. }) = diff else { return String::new() };
        if left_only + right_only == 0 {
            return String::new();
        }
        let n = if left { *left_only } else { *right_only };
        let s = if n == 1 { "" } else { "s" };
        match newer {
            Some(newer) => format!("  {n} {} line{s}", if newer == left { "new" } else { "old" }),
            None => format!("  {n} line{s} only here"),
        }
    };
    // each file: its side's color, as its lines have below (none before they differ); the
    // sizes and dates line up
    let side = |p: &Path, m: Option<&crate::compare::Meta>, left: bool| -> Line<'static> {
        let facts = m.map(|m| format!("  {:>8}  {}", human_size(m.size), m.modified.map(crate::dates::long).unwrap_or_default())).unwrap_or_default();
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut folder = p.parent().map(tilde).unwrap_or_default();
        if !folder.ends_with('/') {
            folder.push('/');
        }
        let col = if diff.is_some() { colors[usize::from(!left)] } else { SUBTEXT };
        let count = count(left);
        let room = width.saturating_sub(2 + facts.width() + count.width());
        let name = trunc_middle(&name, room);
        let folder = if folder.width() + name.width() <= room { folder } else { String::new() };
        let gap = room.saturating_sub(folder.width() + name.width());
        Line::from(vec![Span::styled("▌ ", fg(col)), Span::styled(folder, dim), Span::styled(name, fg(col).bold()), Span::styled(count, fg(col)), Span::raw(" ".repeat(gap)), Span::styled(facts, fg(SUBTEXT))])
    };
    // (the names in the order of the lines below)
    let ordered = diff.map(|d| in_order(d, newer, beside, width));
    let mut head = vec![side(&c.left, row.as_ref().and_then(|r| r.left.as_ref()), true), side(&c.right, row.as_ref().and_then(|r| r.right.as_ref()), false)];
    if ordered.as_ref().is_some_and(|(_, n)| *n != newer) {
        head.reverse();
    }
    // (what is said instead of the differences: a little apart)
    if diff.is_none() {
        head.push(Line::raw(""));
    }
    match &row {
        None if c.outcome.is_some() => head.push(Line::styled("Can't read both files", fg(RED))),
        None => head.push(Line::styled("reading both…", dim)),
        Some(r) if r.state == State::Same => head.push(Line::styled(if r.same_content { "The same contents, only the date differs" } else { "The same contents" }, fg(GREEN).bold())),
        Some(_) => match diff {
            None => head.push(Line::styled("reading both…", dim)),
            // (the counts are behind the names)
            Some(crate::compare::Diff::Text { left_only, right_only, .. }) if left_only + right_only > 0 => {}
            Some(d) => {
                let counts = diff_counts(d, newer);
                if !counts.is_empty() {
                    head.push(Line::from(counts));
                }
            }
        },
    }
    let h = (head.len() as u16).min(inner.height);
    f.render_widget(Paragraph::new(head), Rect { height: h, ..inner });
    app.hits.list = Rect::default();
    app.hits.preview = area;
    if let Some((d, newer)) = ordered {
        let at = Rect { y: inner.y + h, height: inner.height - h, ..inner };
        let look = DiffLook { colors: side_colors(newer), wrap, beside, keep: c.diff_keep.take() };
        let (offset, total, fits) = draw_diff(f, at, &d, look, c.diff_scroll, &mut app.hits.diff_strip);
        c.diff_scroll = offset;
        let below = 2.min(at.height);
        scrollbar(f, &mut app.hits.scrollbars, Rect { y: at.y + below, height: at.height - below, ..area }, crate::app::Scrolls::Differences, [total, fits, offset], LAVENDER);
    }
}

/// `:compare`: the list of pairs, the options and counts on top, the focused pair's
/// facts on the right (at the width of the two panels' preview; hidden when narrow).
pub(super) fn draw_compare(f: &mut Frame, area: Rect, app: &mut App) {
    use crate::compare::State;
    if matches!(&app.mode, Mode::Compare(c) if c.files) {
        return draw_two_files(f, area, app);
    }
    let dates_c = lit_style(app, Lit::CompareDates, SUBTEXT);
    let shown_c = lit_style(app, Lit::CompareShown, SUBTEXT);
    let (magnitude_sizes, underline, wrap, beside) = (app.cfg.magnitude_sizes(), app.cfg.size_underline, app.wrap, app.beside);
    let Mode::Compare(c) = &mut app.mode else { return };
    // the focused pair on the right: narrow, or (→, reading its differences) wide
    let facts_w = if c.reading { area.width * 60 / 100 } else if area.width >= 110 { (area.width as u32 * 30 / 100 * 7 / 10 + 6) as u16 } else { 0 };
    let list_area = Rect { width: area.width - facts_w, ..area };
    let facts_area = Rect { x: area.x + list_area.width, width: facts_w, ..area };
    // where the wheel scrolls the differences (none when the pane is hidden)
    app.hits.preview = facts_area;
    let border = LAVENDER;
    // the top rule: ⇄ in the middle, each folder against it (the left one ending there,
    // the right one starting there): one parent (dim) and the part that tells the two
    // apart (bright)
    let (mut lname, mut rname) = telling_apart(&c.left, &c.right);
    // a side narrowed to its selection: how many; on a read-only drive: that
    for (name, only, ro) in [(&mut lname, &c.only[0], c.read_only[0]), (&mut rname, &c.only[1], c.read_only[1])] {
        let mut notes = Vec::new();
        if let Some(v) = only {
            notes.push(format!("{} selected", v.len()));
        }
        if ro {
            notes.push("read-only".to_string());
        }
        if !notes.is_empty() {
            name.1.push_str(&format!(" ({})", notes.join(", ")));
        }
    }
    let named = |(parent, own): (String, String), col: Color| vec![Span::styled(parent, fg(blend(col, BASE, 0.55))), Span::styled(own, fg(col).bold())];
    let top_rule = {
        let w = list_area.width.saturating_sub(2) as usize;
        let mid = " ⇄ ";
        let room = w.saturating_sub(mid.width() + 2) / 2;
        let fit = |(parent, own): (String, String)| -> (String, String) {
            if parent.width() + own.width() <= room {
                (parent, own)
            } else {
                (String::new(), trunc_middle(&own, room))
            }
        };
        let (l, r) = (fit(lname), fit(rname));
        let lw = l.0.width() + l.1.width();
        let rw = r.0.width() + r.1.width();
        let line_c = fg(border);
        let left_fill = (w.saturating_sub(mid.width()) / 2).saturating_sub(lw + 1);
        let mut v = vec![Span::styled("─".repeat(left_fill), line_c), Span::raw(" ")];
        v.extend(named(l, GREEN));
        v.push(Span::styled(mid, fg(PEACH).bold()));
        v.extend(named(r, BLUE));
        v.push(Span::raw(" "));
        let used = left_fill + 1 + lw + mid.width() + rw + 1;
        v.push(Span::styled("─".repeat(w.saturating_sub(used)), line_c));
        Line::from(v)
    };
    let mut bottom: Vec<(String, Color)> = Vec::new();
    if let Some(o) = c.outcome.as_ref().or(c.found.as_ref()) {
        if !o.skipped.is_empty() {
            bottom.push((format!("skipped {}", o.skipped.len()), MAUVE));
        }
        if !o.unreadable.is_empty() {
            bottom.push((format!("{} unreadable", o.unreadable.len()), RED));
        }
        if c.outcome.is_none() {
            // still comparing: the list grows; how far it got
            bottom.push((progress_text(&app.sizes, c), PEACH));
        }
        let empty = if c.outcome.is_none() {
            "none yet"
        } else if empty_note(c).1.is_empty() {
            "no differences"
        } else {
            "none listed"
        };
        bottom.push((if c.view.is_empty() { empty.into() } else { format!("{}/{}", c.cursor + 1, c.view.len()) }, OVERLAY0));
    }
    let t = c.tally();
    let mut sync_sum: Option<(crate::app::SyncPlan, bool)> = None;
    if c.outcome.is_some() || c.found.is_some() {
        // the counts that belong to neither side
        if t.differ > t.newer_left + t.newer_right {
            bottom.insert(0, (format!("≠ {} differ, neither newer", t.differ - t.newer_left - t.newer_right), state_color(State::Differs)));
        }
        if t.moved > 0 {
            bottom.insert(0, (format!("↘ {} moved", t.moved), TEAL));
        }
        bottom.insert(0, (format!("= {} same", t.same), OVERLAY0));
        // what a sync would copy each way: the chosen rows (yellow), else all that could
        // go (dim)
        let chosen = c.plan(false);
        // moves: what's chosen, else what could be (as the copies)
        let moves_chosen = c.moves(false).len();
        let any = chosen[0].0 + chosen[1].0 + moves_chosen > 0;
        let moves_n = if any { moves_chosen } else { c.moves(true).len() };
        if moves_n > 0 {
            bottom.insert(0, (format!("{moves_n} to move"), if any { YELLOW } else { OVERLAY0 }));
        }
        sync_sum = Some((if any { chosen } else { c.plan(true) }, any));
    }
    // the options in the bottom rule, on the left
    let rule = fg(blend(border, BASE, 0.6));
    let options = Line::from(vec![
        Span::styled("─ ", fg(border)),
        Span::styled("by ", fg(OVERLAY0)),
        Span::styled(if c.opts.quick { "size and date" } else { "content" }, dates_c),
        Span::styled(" (b)", fg(OVERLAY0)),
        Span::styled(" · ", rule),
        Span::styled("showing ", fg(OVERLAY0)),
        Span::styled(c.show.label(), shown_c),
        Span::styled(" (f) ", fg(OVERLAY0)),
    ]);
    // one way only: said beside it
    let options = match c.one_way {
        Some(d) => {
            let mut v = options.spans;
            v.push(Span::styled("· ", rule));
            v.push(Span::styled(if d == crate::compare::Dir::ToRight { "only ▶" } else { "only ◀" }, fg(PEACH)));
            v.push(Span::styled(if d == crate::compare::Dir::ToRight { " (]) " } else { " ([) " }, fg(OVERLAY0)));
            Line::from(v)
        }
        None => options,
    };
    // in the middle of the bottom rule, under the arrows: what goes each way, mirrored
    // (the chosen rows, yellow; with none chosen, what could go, dim)
    let sync_line = sync_sum.filter(|([r, l], _)| r.0 + l.0 > 0).map(|([(rn, rb, _), (ln, lb, _)], any)| {
        let col = if any { YELLOW } else { OVERLAY0 };
        let left = if rn > 0 { format!(" {rn} · {} ▶ ", human_size(rb)) } else { " ".into() };
        let right = if ln > 0 { format!(" ◀ {ln} · {} ", human_size(lb)) } else { " ".into() };
        // the shorter half filled with rule, so the middle is the middle
        let w = left.width().max(right.width());
        let rule = |n: usize| Span::styled("─".repeat(n), fg(border));
        Line::from(vec![rule(w - left.width()), Span::styled(left, fg(col)), Span::styled("┊", fg(blend(border, BASE, 0.6))), Span::styled(right.clone(), fg(col)), rule(w - right.width())]).centered()
    });
    let mut block = panel_block(border).title(top_rule).title_bottom(options);
    if let Some(l) = sync_line {
        block = block.title_bottom(l);
    }
    let block = block.title_bottom(segs(&bottom, border));
    let inner = block.inner(list_area);
    f.render_widget(block, list_area);
    if inner.height < 2 {
        return;
    }
    // each folder over its half, with its counts at the half's end: only there, and newer
    // there (with the marks the rows use)
    {
        let half = (inner.width as usize).saturating_sub(5) / 2;
        // what would go across, mirrored: "3 new ▶  28 newer ≠▶" on the left (copied
        // over: missing there / replacing an older one), "◀≠ 0 newer  ◀ 55 new" on the right
        let counts = |only: usize, newer: usize, left: bool| -> Vec<Span<'static>> {
            if c.outcome.is_none() && c.found.is_none() {
                return Vec::new();
            }
            let col = if left { GREEN } else { BLUE };
            let n = |k: usize| fg(if k == 0 { OVERLAY0 } else { col });
            if left {
                vec![
                    Span::styled(format!("{only}"), n(only)),
                    Span::styled(" new ", fg(OVERLAY0)),
                    Span::styled("▶   ", n(only)),
                    Span::styled(format!("{newer}"), n(newer)),
                    Span::styled(" newer ", fg(OVERLAY0)),
                    Span::styled("≠▶", n(newer)),
                ]
            } else {
                vec![
                    Span::styled("◀≠ ", n(newer)),
                    Span::styled(format!("{newer}"), n(newer)),
                    Span::styled(" newer   ", fg(OVERLAY0)),
                    Span::styled("◀ ", n(only)),
                    Span::styled(format!("{only}"), n(only)),
                    Span::styled(" new", fg(OVERLAY0)),
                ]
            }
        };
        // both against the middle: the left ones end there, the right ones start there
        let mut line = vec![Span::raw(" ")];
        let left = counts(t.only_left, t.newer_left, true);
        let lw: usize = left.iter().map(|s| s.content.width()).sum();
        line.push(Span::raw(" ".repeat(half.saturating_sub(lw))));
        line.extend(left);
        line.push(Span::raw("    "));
        line.extend(counts(t.only_right, t.newer_right, false));
        f.render_widget(Paragraph::new(Line::from(line)), Rect { height: 1, ..inner });
    }
    let list = Rect { y: inner.y + 1, height: inner.height - 1, ..inner };
    app.hits.list = list;
    let Some(o) = c.outcome.as_ref().or(c.found.as_ref()) else {
        f.render_widget(Paragraph::new(Line::styled(format!(" {}", progress_text(&app.sizes, c)), fg(OVERLAY0))), list);
        return;
    };
    // scrolled so the cursor shows (unless the mouse scrolled away)
    let h = list.height as usize;
    if c.follow {
        if c.cursor < c.offset {
            c.offset = c.cursor;
        } else if c.cursor >= c.offset + h {
            c.offset = c.cursor + 1 - h;
        }
    }
    c.offset = c.offset.min(c.view.len().saturating_sub(h));
    // on the border beside the rows only, so the rounded corners stay
    scrollbar(f, &mut app.hits.scrollbars, Rect { y: list.y, height: list.height, ..list_area }, crate::app::Scrolls::Compare, [c.view.len(), h, c.offset], border);
    // two equal halves (name, size, date) and the state between them; the dates go
    // when a half gets narrow
    const MID: usize = CompareView::MIDDLE as usize;
    let w = list.width as usize;
    let half = w.saturating_sub(MID + 1) / 2;
    let dated = half >= 48;
    let now = SystemTime::now();
    // sizes as in the list; dates shaded by age as in the list, over both sides at once
    let metas = || o.rows.iter().flat_map(|r| [r.left.as_ref(), r.right.as_ref()]).flatten();
    let size_w = if magnitude_sizes { 8 } else { metas().map(|m| m.size).max().unwrap_or(0).to_string().len().max(4) + 1 };
    let ages = crate::dates::age_range(metas().filter_map(|m| m.modified), now);
    let fresh = |t: Option<SystemTime>| crate::dates::freshness(t, now, ages);
    let cols_w = if dated { size_w + 1 + 17 } else { size_w + 1 };
    let name_w = half.saturating_sub(cols_w + 1);
    // one half: the name (folder part dimmed), size, date. `ghost`: not there, but would
    // be copied there: the name very faint. `tone`: how strong (faded when the same).
    // `role`: 1 copied from here (chosen: selection yellow), 2 replaced by the copy
    // (crossed out), 0 neither
    let side = |rel: &str, dir: bool, m: Option<&crate::compare::Meta>, ghost: bool, tone: f32, accent: Color, role: u8| -> Vec<Span<'static>> {
        let name = if dir { format!("{rel}/") } else { rel.to_string() };
        let shown = trunc_middle(&name, name_w);
        // the folder part dim: up to the last / still shown (also when shortened)
        let cut = if shown == name { crate::compare::folder_of(rel).len() + usize::from(rel.contains('/')) } else { shown.trim_end_matches('/').rfind('/').map_or(0, |i| i + 1) };
        let (head, tail) = shown.split_at(cut);
        let pad = " ".repeat(name_w.saturating_sub(shown.width()) + 1);
        let Some(m) = m else {
            if !ghost {
                return vec![Span::raw(" ".repeat(half))];
            }
            let faint = fg(blend(TEXT, BASE, 0.12));
            return vec![Span::styled(format!("{head}{tail}"), faint), Span::raw(pad), Span::raw(" ".repeat(cols_w))];
        };
        let name_c = if role == 1 { YELLOW } else if dir { BLUE } else { accent };
        let mut v = shade_cut(vec![
            Span::styled(head.to_string(), fg(blend(OVERLAY0, BASE, tone))),
            Span::styled(tail.to_string(), { let st = fg(blend(name_c, BASE, tone)); if dir { st.bold() } else { st } }),
        ], BASE);
        v.push(Span::raw(pad));
        let shade = |c: Color| blend(c, BASE, tone);
        v.extend(if magnitude_sizes { size_magnitude(m.size, false, dir, size_w, 1.0, shade) } else { size_spans(m.size, false, size_w, if dir { 0.5 } else { 1.0 }, underline, shade) });
        v.push(Span::raw(" "));
        if dated {
            let date = if m.is_dir && m.files > 0 { format!("{} files", m.files) } else { m.modified.map(|t| crate::dates::list(t, now)).unwrap_or_default() };
            v.push(Span::styled(format!("{date:<16} "), fg(blend(TEXT, BASE, fresh(m.modified) * tone))));
        }
        if role == 2 {
            for s in v.iter_mut().filter(|s| !s.content.trim().is_empty()) {
                s.style = s.style.add_modifier(Modifier::CROSSED_OUT);
            }
        }
        v
    };
    let armed = c.asking.is_some();
    // where each row is, for the arrows of moved rows towards their other half
    let at: std::collections::HashMap<&str, usize> = if o.rows.iter().any(|r| r.moved.is_some()) { o.rows.iter().enumerate().map(|(i, r)| (r.rel.as_str(), i)).collect() } else { Default::default() };
    // the focused row moved: its other half (view position) and whether the focused one
    // is on the left. A line joins the two in the middle; the other half is tinted
    let link: Option<(usize, bool)> = c.other_half().map(|v| (v, c.focused().is_some_and(|r| r.left.is_some())));
    // the same for a moved row under the mouse, in its place meanwhile: from which row, to
    // which, and whether it starts on the left
    let under = app.mouse.filter(|&(x, y)| app.focused && list.contains((x, y).into())).map(|(_, y)| c.offset + (y - list.y) as usize);
    let joined: Option<(usize, usize, bool)> = under
        .and_then(|row| Some((row, c.other_half_of(row)?, c.moved_side(row) != Some(1))))
        .or_else(|| link.map(|(v, left)| (c.cursor, v, left)));
    let tint = blend(TEAL, BASE, 0.18);
    let mut lines = Vec::new();
    for (row, &i) in c.view.iter().enumerate().skip(c.offset).take(h) {
        let r = &o.rows[i];
        let cursor = row == c.cursor;
        let dir = r.is_dir();
        let both = r.left.is_some() && r.right.is_some();
        // the same: faded; differing: in full
        let tone = if r.state == State::Same { 0.45 } else { 1.0 };
        // which way it goes (as proposed, or set by hand: then peach)
        let go = c.dir(r);
        let by_hand = go != r.proposed();
        use crate::compare::Dir;
        // the name that goes across bright, the one it would replace clearly dimmer
        let older = blend(SUBTEXT, BASE, 0.55);
        let (lc, rc) = match go {
            Dir::ToRight => (TEXT, older),
            Dir::ToLeft => (older, TEXT),
            Dir::Skip => (TEXT, TEXT),
        };
        // state and direction in one: ≠▶ different, to the right; ▶ only left, to the
        // right; a row without a direction: ≠, or · when it's on one side only. Not
        // chosen: the direction small and dim
        let chosen = go != Dir::Skip && c.chosen.contains(&r.rel);
        let (to_r, to_l) = if chosen { ('▶', '◀') } else { ('▸', '◂') };
        let mid: String = match (go, r.state, both) {
            // renamed in place: ≈ between the two names, with the direction as for ≠
            (Dir::ToRight, ..) if r.renamed().is_some() => format!(" ≈{to_r}"),
            (Dir::ToLeft, ..) if r.renamed().is_some() => format!("{to_l}≈ "),
            (Dir::Skip, ..) if r.renamed().is_some() => " ≈ ".into(),
            (_, State::Same, _) => " = ".into(),
            (Dir::ToRight, _, true) => format!(" ≠{to_r}"),
            (Dir::ToLeft, _, true) => format!("{to_l}≠ "),
            (Dir::ToRight, _, false) => format!("  {to_r}"),
            (Dir::ToLeft, _, false) => format!("{to_l}  "),
            (Dir::Skip, _, true) => " ≠ ".into(),
            // moved: a diagonal arrow towards the other half (above or below it)
            (Dir::Skip, _, false) if r.moved.is_some() => {
                let below = r.moved.as_ref().and_then(|m| at.get(m.row.as_str())).is_some_and(|&j| j > i);
                match (r.left.is_some(), below) {
                    (true, true) => "  ↘".into(),
                    (true, false) => "  ↗".into(),
                    (false, true) => "↙  ".into(),
                    (false, false) => "↖  ".into(),
                }
            }
            (Dir::Skip, _, false) => " · ".into(),
        };
        // the arrow: hot (peach) while the sync is armed; else its side's color, mauve
        // when set by hand; dim when not chosen
        let arrow_c = match go {
            _ if chosen && armed => PEACH,
            _ if by_hand => MAUVE,
            Dir::ToLeft => state_color(State::Right),
            _ => state_color(State::Left),
        };
        let arrow_k = if chosen { tone } else { 0.45 };
        // chosen: the source in selection yellow, what it would replace crossed out
        let (lrole, rrole) = match go {
            // (copied beside the other folder: nothing is replaced)
            Dir::ToRight if chosen && r.copies_beside() => (1, 0),
            Dir::ToLeft if chosen && r.copies_beside() => (0, 1),
            Dir::ToRight if chosen => (1, 2),
            Dir::ToLeft if chosen => (2, 1),
            _ => (0, 0),
        };
        let mut spans = vec![Span::styled(if cursor { "▌" } else { " " }, fg(LAVENDER))];
        let mut lspans = side(&r.rel, dir, r.left.as_ref(), go == Dir::ToLeft && r.left.is_none(), tone, lc, lrole);
        let mut rspans = side(r.rels().1, dir, r.right.as_ref(), go == Dir::ToRight && r.right.is_none(), tone, rc, rrole);
        // the middle: three cells and the space before the right half
        let mut cells: Vec<char> = mid.chars().chain([' ']).collect();
        if let Some((from, vj, cur_left)) = joined
            && (from.min(vj)..=from.max(vj)).contains(&row)
        {
            if row == from || row == vj {
                // an end: the line leaves its half (left: towards the middle; right: from
                // it, into the right half's name with an arrow: → it became that row
                // (renamed, or moved whole), ⇥ it went inside it (into a folder there)
                let on_left = if row == from { cur_left } else { !cur_left };
                let top = row == from.min(vj);
                let left_row = c.view.get(if cur_left { from } else { vj }).map(|&k| &o.rows[k]);
                let inside = left_row.and_then(|r| r.moved.as_ref()).is_some_and(|m| !m.path.is_empty() && m.path != m.row);
                let head = if inside { '⇥' } else { '→' };
                cells = match (on_left, top) {
                    (true, true) => "─╮  ".chars().collect(),
                    (true, false) => "─╯  ".chars().collect(),
                    (false, true) => vec![' ', '╭', '─', head],
                    (false, false) => vec![' ', '╰', '─', head],
                };
            } else {
                // between: down the middle; at the list's edge, where it goes on
                let last = c.offset + h - 1;
                cells[1] = if row == last && vj.max(from) > last { '↓' } else if row == c.offset && vj.min(from) < c.offset { '↑' } else { '│' };
            }
            if row == vj {
                for s in if cur_left { &mut rspans } else { &mut lspans } {
                    s.style = s.style.bg(tint);
                }
            }
        }
        // the cursor on half of something moved: only that half is lit, the other is empty
        if cursor && let Some(side) = c.moved_side(row) {
            for s in if side == 0 { spans.iter_mut().chain(lspans.iter_mut()) } else { [].iter_mut().chain(rspans.iter_mut()) } {
                s.style = s.style.bg(s.style.bg.unwrap_or(SURFACE0));
            }
        }
        spans.extend(lspans);
        for ch in cells {
            let st = match ch {
                '≠' => fg(blend(PEACH, BASE, tone)),
                // (renamed, but not all of it is in both: fainter)
                '≈' => fg(blend(TEAL, BASE, if r.renamed_partly().is_some() { 0.6 } else { 1.0 })).bold(),
                '▶' | '◀' | '▸' | '◂' => fg(blend(arrow_c, BASE, arrow_k)).bold(),
                // moved, all of it and by content: full; else fainter
                '↗' | '↘' | '↖' | '↙' => fg(blend(TEAL, BASE, if r.moved.as_ref().is_some_and(|m| m.whole() && m.sure) { 1.0 } else { 0.6 })).bold(),
                '─' | '│' | '╮' | '╯' | '╭' | '╰' | '↑' | '↓' | '→' | '⇥' => fg(TEAL).bold(),
                _ => fg(blend(state_color(State::Same), BASE, tone)),
            };
            spans.push(Span::styled(ch.to_string(), st));
        }
        spans.extend(rspans);
        let mut line = Line::from(spans);
        if cursor && c.moved_side(row).is_none() {
            line = line.style(Style::default().bg(SURFACE0));
        }
        lines.push(line);
    }
    f.render_widget(Paragraph::new(lines), list);
    // done and nothing listed: why, and what the other views (f) hold
    if c.view.is_empty() && c.outcome.is_some() {
        let (none, others) = empty_note(c);
        let mut note = vec![Line::styled(format!(" {none}"), fg(SUBTEXT))];
        if c.one_way.is_some() {
            note.push(Line::styled(format!(" {others}"), fg(OVERLAY0)));
        } else if !others.is_empty() {
            note.push(Line::from(vec![Span::styled(" f", fg(LAVENDER).bold()), Span::styled(format!(" switches the view: {others}"), fg(OVERLAY0))]));
        }
        f.render_widget(Paragraph::new(note), list);
    }
    // a file on one side only (not moved): its preview, as in the list (nothing to compare)
    let alone = c.focused().is_some_and(|r| r.moved.is_none() && r.left.is_none() != r.right.is_none() && r.left.as_ref().or(r.right.as_ref()).is_some_and(|m| !m.is_dir));
    if facts_area.width > 0 && alone {
        return draw_preview(f, facts_area, app);
    }
    // the focused pair's facts
    if facts_area.width > 0 {
        let mut fl: Vec<Line> = Vec::new();
        if let Some(r) = c.focused() {
            let dim = fg(OVERLAY0);
            fl.push(Line::from(Span::styled(r.rel.rsplit('/').next().unwrap_or(&r.rel).to_string(), fg(LAVENDER).bold())));
            fl.push(Line::raw(""));
            // size and date: once when the same; else left over right, the characters
            // that change bright
            let exact = |m: &crate::compare::Meta| if m.is_dir && m.files > 0 { format!("{} files", m.files) } else { grouped(m.size) };
            let when = |m: &crate::compare::Meta| m.modified.map(crate::dates::long).unwrap_or_default();
            let short = |m: &crate::compare::Meta| human_size(m.size);
            match (&r.left, &r.right) {
                (Some(l), Some(rt)) => {
                    if l.size == rt.size {
                        fl.push(Line::from(vec![Span::styled("Size      ", dim), Span::styled(short(l), fg(TEXT)), Span::styled(format!("  ({})", exact(l)), dim)]));
                    } else {
                        // the short sizes padded alike, so the brackets line up
                        let w = short(l).len().max(short(rt).len());
                        let (el, er) = (exact(l), exact(rt));
                        let ew = el.len().max(er.len());
                        fl.extend(changed_pair("Size      ", &format!("{:<w$}  ({el:>ew$})", short(l)), &format!("{:<w$}  ({er:>ew$})", short(rt))));
                    }
                    let (wl, wr) = (when(l), when(rt));
                    if wl == wr {
                        fl.push(Line::from(vec![Span::styled("Modified  ", dim), Span::styled(wl, fg(TEXT))]));
                    } else {
                        fl.extend(changed_pair("Modified  ", &wl, &wr));
                    }
                }
                (Some(m), None) | (None, Some(m)) => {
                    let c = if r.left.is_some() { GREEN } else { BLUE };
                    fl.push(Line::from(vec![Span::styled("Size      ", dim), Span::styled(short(m), fg(c)), Span::styled(format!("  ({})", exact(m)), dim)]));
                    fl.push(Line::from(vec![Span::styled("Modified  ", dim), Span::styled(when(m), fg(c))]));
                }
                (None, None) => {}
            }
            fl.push(Line::raw(""));
            let verdict = match (r.state, &r.left, &r.right) {
                _ if r.renamed_partly().is_some() => "another name, and partly the same files".to_string(),
                _ if r.renamed().is_some() => "renamed".to_string(),
                (State::Same, ..) if r.same_content => "the same contents, only the date differs".to_string(),
                (State::Same, ..) => "the same".to_string(),
                (State::Left, Some(_), None) => "only on the left".into(),
                (State::Right, None, Some(_)) => "only on the right".into(),
                (s @ (State::Left | State::Right), Some(l), Some(rt)) => {
                    let gap = match (l.modified, rt.modified) {
                        (Some(a), Some(b)) => apart(a.duration_since(b).unwrap_or_else(|e| e.duration())),
                        _ => String::new(),
                    };
                    format!("{} is newer by {gap}", if s == State::Left { "left" } else { "right" })
                }
                _ => "they differ, neither is newer".into(),
            };
            // (new is green, as in the differences below)
            fl.push(Line::styled(verdict, fg(if r.renamed().is_some() { TEAL } else if newer_side(r).is_some() { GREEN } else { state_color(r.state) }).bold()));
            // moved: where it is on the other side, how much of it, and how sure
            if let Some(m) = &r.moved {
                let other = if r.left.is_some() { "right" } else { "left" };
                let place = if m.path.is_empty() { "the top".to_string() } else if r.is_dir() { format!("{}/", m.path) } else { m.path.clone() };
                let what = if let Some(new) = r.renamed() {
                    format!("on the {other}: {new}{}", if r.is_dir() { "/" } else { "" })
                } else if !r.is_dir() {
                    format!("moved: on the {other} as {place}")
                } else if m.whole() {
                    format!("moved: all {} files on the {other} in {place}", m.of)
                } else {
                    format!("partly moved: {} of {} files on the {other} in {place}", m.files, m.of)
                };
                fl.push(Line::styled(what, fg(TEAL).bold()));
                // what each direction would move (the one set bright)
                use crate::compare::Dir;
                let go = c.dir(r);
                for (d, key, side) in [(Dir::ToRight, ">", "right"), (Dir::ToLeft, "<", "left")] {
                    if let Some((from, to)) = r.move_for(d) {
                        let col = if go == d { YELLOW } else { OVERLAY0 };
                        fl.push(Line::from(vec![Span::styled(format!("{key} "), fg(col).bold()), Span::styled(format!("on the {side}: {from} → {to}"), fg(col))]));
                    }
                }
                if let Some((n, [l, rt])) = r.renamed_partly() {
                    fl.push(Line::styled(format!("{n} file{} in both, of {l} on the left and {rt} on the right", if n == 1 { "" } else { "s" }), fg(OVERLAY0)));
                }
                if r.copies_beside() {
                    fl.push(Line::styled("> or < copies one across, beside the other", fg(OVERLAY0)));
                }
                if let Some((vj, _)) = link {
                    let n = vj.abs_diff(c.cursor);
                    fl.push(Line::styled(format!("tab: the other half, {n} row{} {}", if n == 1 { "" } else { "s" }, if vj > c.cursor { "down" } else { "up" }), fg(OVERLAY0)));
                }
                fl.push(Line::styled(if m.sure && r.renamed_partly().is_some() { "those have the same contents" } else if m.sure { "the same contents" } else { "probably: the same name, size and date (not read)" }, fg(OVERLAY0)));
            }
            // the differences inside: below the facts; reading, in place of them
            let width = facts_w.saturating_sub(3) as usize;
            // (two files that differ, or a probable move: its two paths)
            if c.diff_paths(r).is_some() {
                let newer = newer_side(r);
                if c.reading {
                    // one line: the name, how much differs, which one is newer; it stays, as
                    // does the strip below it
                    let (name, verdict) = (fl[0].clone(), fl[fl.len() - 1].clone());
                    let at = Rect { x: facts_area.x + 2, width: facts_area.width.saturating_sub(3), y: facts_area.y + 1, height: facts_area.height.saturating_sub(1) };
                    let d = c.diffs.get(&r.rel).map(|d| in_order(d, newer, beside, at.width as usize));
                    let counts = Line::from(d.as_ref().map_or_else(|| vec![Span::styled("reading both…", dim)], |(d, newer)| diff_counts(d, *newer)));
                    let taken = draw_diff_head(f, at, name, counts, verdict);
                    if let Some((d, newer)) = d {
                        let below = Rect { y: at.y + taken, height: at.height - taken, ..at };
                        let look = DiffLook { colors: side_colors(newer), wrap, beside, keep: c.diff_keep.take() };
                        c.diff_scroll = draw_diff(f, below, &d, look, c.diff_scroll, &mut app.hits.diff_strip).0;
                    }
                    return;
                }
                let body = match c.diffs.get(&r.rel) {
                    Some(d) => {
                        let (d, newer) = in_order(d, newer, false, width);
                        diff_lines(&d, width, wrap, newer)
                    }
                    _ => vec![Line::styled("reading both…", dim)],
                };
                {
                    // the wheel scrolls it here too
                    let room = (facts_area.height as usize).saturating_sub(fl.len() + 2);
                    c.diff_scroll = c.diff_scroll.min(body.len().saturating_sub(room));
                    fl.push(Line::raw(""));
                    let h = facts_area.height as usize;
                    fl.extend(body.into_iter().skip(c.diff_scroll).take(h).flat_map(|l| if wrap { wrap_change(l, width) } else { vec![l] }).take(h));
                }
            }
        }
        // moved, the same bytes: the file's preview below the facts
        let rows_w = facts_area.width.saturating_sub(3).max(1) as usize;
        let used: u16 = fl.iter().map(|l| l.width().max(1).div_ceil(rows_w) as u16).sum();
        let below = c.focused().is_some_and(|r| r.moved.as_ref().is_some_and(|m| m.sure) && r.left.as_ref().or(r.right.as_ref()).is_some_and(|m| !m.is_dir));
        f.render_widget(Paragraph::new(fl).wrap(ratatui::widgets::Wrap { trim: false }), Rect { x: facts_area.x + 2, width: facts_area.width.saturating_sub(3), y: facts_area.y + 1, height: facts_area.height.saturating_sub(1) });
        if below && used + 4 < facts_area.height {
            draw_preview(f, Rect { y: facts_area.y + used + 1, height: facts_area.height - used - 1, ..facts_area }, app);
        }
    }
}

/// How far a running comparison got: the share of the two folders' bytes passed and the
/// time left at the rate so far (their sizes known), else the items and bytes passed. By
/// content and slow, the way to a quick one: `b`, by size and date.
pub(super) fn progress_text(sizes: &crate::sizes::Sizes, c: &crate::app::CompareView) -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let items = c.seen.items.load(Relaxed);
    if c.seen.matching.load(Relaxed) {
        let (done, total) = (c.seen.match_done.load(Relaxed), c.seen.match_total.load(Relaxed));
        let mut s = format!("comparing… moved files, {items} items");
        if total > 0 {
            s = format!("comparing… moved files {} %", (done as f64 * 100.0 / total as f64).min(99.0) as u64);
            let since = c.seen.match_started.lock().ok().and_then(|s| *s).map(|t| t.elapsed());
            if let Some(l) = since.and_then(|e| crate::ui::footer::time_left(done, total, e)) {
                s.push_str(&format!("  {l}"));
            }
        }
        return s;
    }
    let mut s = format!("comparing by {}…", if c.opts.quick { "size and date" } else { "content" });
    let done = c.seen.bytes.load(Relaxed);
    let size = |p: &std::path::Path| match sizes.get(p) {
        crate::sizes::Size::Exact(b) | crate::sizes::Size::Estimate(b) => Some(b),
        _ => None,
    };
    let total = size(&c.left).zip(size(&c.right)).map(|(l, r)| l + r).filter(|&t| t > 0);
    let elapsed = c.started.elapsed();
    match total {
        // (folders left out by search_skip are in the sizes: never quite all of it)
        Some(t) => s.push_str(&format!(" {} %", (done as f64 * 100.0 / t as f64).min(99.0) as u64)),
        None => s.push_str(&format!(" {items} items, {}", crate::listing::rough_size(done))),
    }
    if let Some(l) = total.and_then(|t| crate::ui::footer::time_left(done, t, elapsed)) {
        s.push_str(&format!("  {l}"));
    }
    // reading takes a while: the quick way, said where the wait is
    let slow = match total {
        Some(t) if done > 0 && done < t => elapsed.as_secs_f64() * (t - done) as f64 / done as f64 > 60.0,
        _ => elapsed.as_secs() >= 20,
    };
    if !c.opts.quick && slow {
        s.push_str("  b: by size and date, quicker");
    }
    s
}

/// An empty compare list: what the view (`f`) found none of, and what the others hold
/// (`2 new · 15 moved`; empty: nothing anywhere).
fn empty_note(c: &crate::app::CompareView) -> (&'static str, String) {
    use crate::app::Show;
    use crate::compare::Dir;
    // one way only: that is what hides the rest
    match c.one_way {
        Some(Dir::ToRight) => return ("Nothing goes to the right.", "] shows both ways".into()),
        Some(Dir::ToLeft) => return ("Nothing goes to the left.", "[ shows both ways".into()),
        _ => {}
    }
    let t = c.tally();
    let none = match c.show {
        Show::Changed => "No changed files.",
        Show::ChangedNew => "Nothing changed or new.",
        Show::Moved => "Nothing moved.",
        Show::All => "Nothing in either folder.",
    };
    let counts = [(t.differ, "changed"), (t.only_left + t.only_right, "new"), (t.moved, "moved"), (t.same, "same")];
    let others: Vec<String> = counts.iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}")).collect();
    (none, others.join(" · "))
}
