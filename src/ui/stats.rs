//! What files are made of: the extension bar and list, the size histogram.
use super::*;
use crate::search::{Filters, Group, When};

/// Colors for the extension bar, in order (the rest is gray).
pub(super) const EXT_COLORS: [Color; crate::search::EXTS_SHOWN] = [BLUE, PEACH, GREEN, MAUVE, TEAL, PINK];

fn tick_box(ticked: bool) -> &'static str {
    if ticked { "■ " } else { "□ " }
}

/// A filter's row: tinted when ticked, more where the keys are.
fn on_row(line: Line<'static>, ticked: bool, cursor: bool) -> Line<'static> {
    match (cursor, ticked) {
        (true, _) => line.style(Style::default().bg(cursor_bg())),
        (_, true) => line.style(Style::default().bg(SURFACE0)),
        _ => line,
    }
}

/// A row's label, its `<` or `≥` very faint: the number is what counts.
fn faint_sign(label: String, style: Style) -> Vec<Span<'static>> {
    match label.find(['<', '≥']) {
        Some(at) => {
            let sign = label[at..].chars().next().map_or(0, char::len_utf8);
            let (before, rest) = label.split_at(at);
            let (sign, after) = rest.split_at(sign);
            vec![Span::styled(before.to_string(), style), Span::styled(sign.to_string(), fg(blend(TEXT, BASE, 0.3))), Span::styled(after.to_string(), style)]
        }
        None => vec![Span::styled(label, style)],
    }
}

/// A row's count; `≤` when files it has weren't read (see `Summary::at_most`).
fn count_text(n: usize, at_most: bool) -> String {
    format!("{}{n}", if at_most { "≤" } else { "" })
}

/// (row, columns or the whole row, what a click does)
pub(super) type Click = (u16, Option<(u16, u16)>, Facet);

/// What files are made of, to draw: extensions (most first) and size buckets.
pub(super) struct StatsView<'a> {
    pub(super) exts: &'a [(String, usize, u64)],
    pub(super) sizes: [usize; crate::search::SIZE_BUCKETS],
    /// Four steps per bucket, when known: four thin bars per row.
    pub(super) fine: Option<&'a [usize]>,
    /// While searching: what is ticked (rows get boxes; None: nothing to tick), and the row
    /// the keys are on.
    pub(super) ticked: Option<&'a Filters>,
    pub(super) cursor: Option<&'a Facet>,
    /// ... and which counts are limits.
    pub(super) at_most: &'a dyn Fn(&Facet) -> bool,
    /// List every extension, not only the most common.
    pub(super) all_exts: bool,
    /// Offer "show N more" / "show less".
    pub(super) more: bool,
    /// First row shown while all are listed.
    pub(super) ext_offset: usize,
}

/// The extension bar and list, and the size histogram, in at most `height` rows of
/// `width` columns; with the clickable rows.
pub(super) fn stats_lines(v: &StatsView, width: usize, height: usize) -> (Vec<Line<'static>>, Vec<Click>) {
    let ext_total: usize = v.exts.iter().map(|e| e.1).sum();
    let Some(total) = std::num::NonZeroUsize::new(ext_total) else { return (Vec::new(), Vec::new()) };
    let buckets = match (v.sizes.iter().position(|&n| n > 0), v.sizes.iter().rposition(|&n| n > 0)) {
        (Some(a), Some(b)) => b - a + 1,
        _ => 0,
    };
    // wide enough: extensions and sizes side by side
    let two = width >= 44;
    let (ew, sw) = if two { ((width - 2) / 2, width - 2 - (width - 2) / 2) } else { (width, width) };
    let ext_room = if two { height.saturating_sub(1).max(buckets + 1) } else { height.saturating_sub(1 + 2 + buckets) };
    let (elines, eclicks) = ext_lines(v, ew, ext_room, total);
    let (slines, sclicks) = size_lines(v, sw);
    let mut lines: Vec<Line<'static>> = vec![Line::raw("")];
    let mut clicks: Vec<Click> = Vec::new();
    if two {
        // whole-row clicks become column clicks; line styles (the active row) move to the spans
        let flat = |l: &Line<'static>, w: usize| -> Vec<Span<'static>> {
            let mut spans: Vec<Span<'static>> = l.spans.iter().map(|sp| Span::styled(sp.content.clone(), l.style.patch(sp.style))).collect();
            let used: usize = spans.iter().map(|sp| sp.width()).sum();
            spans.push(Span::styled(" ".repeat(w.saturating_sub(used)), l.style));
            spans
        };
        for i in 0..elines.len().max(slines.len()) {
            let mut spans = elines.get(i).map(|l| flat(l, ew)).unwrap_or_else(|| vec![Span::raw(" ".repeat(ew))]);
            spans.push(Span::raw("  "));
            if let Some(l) = slines.get(i) {
                spans.extend(flat(l, sw));
            }
            lines.push(Line::from(spans));
        }
        clicks.extend(eclicks.into_iter().map(|(r, x, f)| (r + 1, Some(x.unwrap_or((0, ew as u16))), f)));
        clicks.extend(sclicks.into_iter().map(|(r, x, f)| (r + 1, Some(x.map(|(a, w)| (a + ew as u16 + 2, w)).unwrap_or((ew as u16 + 2, sw as u16))), f)));
    } else {
        let top = lines.len() as u16;
        clicks.extend(eclicks.into_iter().map(|(r, x, f)| (r + top, x, f)));
        lines.extend(elines);
        lines.push(Line::raw(""));
        let top = lines.len() as u16;
        clicks.extend(sclicks.into_iter().map(|(r, x, f)| (r + top, x, f)));
        lines.extend(slines);
    }
    lines.truncate(height);
    clicks.retain(|c| (c.0 as usize) < lines.len());
    (lines, clicks)
}

/// The extension bar and list in `width` columns and at most `height` rows.
pub(super) fn ext_lines(v: &StatsView, width: usize, height: usize, total: std::num::NonZeroUsize) -> (Vec<Line<'static>>, Vec<Click>) {
    let dim = |a: f32| fg(blend(TEXT, BASE, a));
    let ext_total = total.get();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut clicks: Vec<Click> = Vec::new();
    let color_of = |k: usize| if k < EXT_COLORS.len() { blend(EXT_COLORS[k], BASE, 0.8) } else { blend(TEXT, BASE, 0.3) };
    let label = |e: &str| if e.is_empty() { "(none)".to_string() } else { format!(".{e}") };
    lines.push(section_title("Extensions", width as u16, None));
    // the bar: each extension's share of the files, like GitHub's language bar
    let colored = v.exts.len().min(EXT_COLORS.len());
    let mut cells: Vec<Span> = Vec::new();
    let (mut used, mut acc) = (0usize, 0usize);
    let bar_y = lines.len() as u16;
    for (k, e) in v.exts.iter().take(colored).enumerate() {
        acc += e.1;
        let end = (acc * width + ext_total / 2) / total;
        if end > used {
            cells.push(Span::styled("▆".repeat(end - used), fg(color_of(k))));
            clicks.push((bar_y, Some((used as u16, (end - used) as u16)), Facet::Ext(e.0.clone())));
            used = end;
        }
    }
    if used < width {
        cells.push(Span::styled("▆".repeat(width - used), dim(0.3)));
    }
    lines.push(Line::from(cells));
    // the rows: the most common, or all of them; the ticked ones always
    let room = height.saturating_sub(lines.len() + usize::from(v.more)).max(3);
    let limit = if v.all_exts { room } else { colored.min(room) };
    // all listed: scrolled by the wheel
    let from = if v.all_exts { v.ext_offset.min(v.exts.len().saturating_sub(limit)) } else { 0 };
    let rows: Vec<usize> = (0..v.exts.len()).filter(|k| (from..from + limit).contains(k) || (!v.all_exts && v.ticked.is_some_and(|t| t.exts.contains(&v.exts[*k].0)))).collect();
    let count_w = rows.iter().map(|&k| count_text(v.exts[k].1, (v.at_most)(&Facet::Ext(v.exts[k].0.clone()))).width()).max().unwrap_or(1);
    for k in rows.iter().copied() {
        let e = &v.exts[k];
        let facet = Facet::Ext(e.0.clone());
        let active = v.ticked.is_some_and(|t| t.has(&facet));
        let pct = format!("{:>3}%", (e.1 * 100 + ext_total / 2) / total);
        let count = format!("{:>count_w$}", count_text(e.1, (v.at_most)(&facet)));
        let room = width.saturating_sub(2 + pct.width() + 1 + count.width() + 1);
        let name = trunc(&label(&e.0), room);
        let pad = width.saturating_sub(2 + name.width() + pct.width() + 1 + count.width());
        let line = Line::from(vec![
            Span::styled(if v.ticked.is_some() { tick_box(active) } else { "● " }, fg(color_of(k))),
            Span::styled(name, if active { fg(TEXT).bold() } else { fg(SUBTEXT) }),
            Span::raw(" ".repeat(pad)),
            Span::styled(pct, dim(0.6)),
            Span::styled(format!(" {count}"), fg(TEXT)),
        ]);
        lines.push(on_row(line, active, v.cursor == Some(&facet)));
        clicks.push((lines.len() as u16 - 1, None, facet));
    }
    let hidden = v.exts.len().saturating_sub(rows.len());
    if v.more && (hidden > 0 || v.all_exts) {
        let text = if v.all_exts {
            if hidden > 0 { format!("  show less · {} of {} (scroll)", rows.len(), v.exts.len()) } else { "  show less".to_string() }
        } else {
            format!("  show {hidden} more")
        };
        clicks.push((lines.len() as u16, None, Facet::MoreExts));
        lines.push(on_row(Line::styled(text, Style::default()), false, v.cursor == Some(&Facet::MoreExts)).patch_style(fg(blend(PEACH, BASE, 0.8))));
    }
    (lines, clicks)
}

/// Up to four thin bars in one row of braille, one per dot row, top to bottom: two dots
/// per column across, scaled to `max`.
pub(super) fn fine_bar(steps: &[usize], max: usize, width: usize) -> String {
    // dot bits by row: left column 0x01 0x02 0x04 0x40, right column 0x08 0x10 0x20 0x80
    const LEFT: [u32; 4] = [0x01, 0x02, 0x04, 0x40];
    const RIGHT: [u32; 4] = [0x08, 0x10, 0x20, 0x80];
    let halves: Vec<usize> = steps.iter().map(|&n| (n * width * 2).div_ceil(max.max(1))).collect();
    let cols = halves.iter().copied().max().unwrap_or(0).div_ceil(2);
    (0..cols)
        .map(|c| {
            let mut bits = 0u32;
            for (row, &h) in halves.iter().enumerate().take(4) {
                if h > 2 * c {
                    bits |= LEFT[row];
                }
                if h > 2 * c + 1 {
                    bits |= RIGHT[row];
                }
            }
            char::from_u32(0x2800 + bits).unwrap_or(' ')
        })
        .collect()
}

/// The size histogram, a bar per factor of ten, in `width` columns.
pub(super) fn size_lines(v: &StatsView, width: usize) -> (Vec<Line<'static>>, Vec<Click>) {
    let dim = |a: f32| fg(blend(TEXT, BASE, a));
    let mut lines: Vec<Line<'static>> = vec![section_title("Sizes", width as u16, None)];
    let mut clicks: Vec<Click> = Vec::new();
    // (while searching: a box before each label)
    let lead = if v.ticked.is_some() { 8 } else { 6 };
    let max = v.sizes.iter().copied().max().unwrap_or(1).max(1);
    // four steps per row when they add up (else one bar per row)
    const N: usize = crate::search::FINE_STEPS;
    let fine = v.fine.filter(|f| f.len() == v.sizes.len() * N && (0..v.sizes.len()).all(|b| f[b * N..b * N + N].iter().sum::<usize>() == v.sizes[b]));
    let fine_max = fine.map_or(1, |f| f.iter().copied().max().unwrap_or(1).max(1));
    let count_w = v.sizes.iter().enumerate().map(|(b, &n)| count_text(n, (v.at_most)(&Facet::Size(b))).width()).max().unwrap_or(1);
    for b in crate::search::size_rows(&v.sizes, v.ticked) {
        let n = v.sizes[b];
        let facet = Facet::Size(b);
        let active = v.ticked.is_some_and(|t| t.has(&facet));
        let count = format!("{:>count_w$}", count_text(n, (v.at_most)(&facet)));
        let bar_w = width.saturating_sub(lead + 1 + count_w);
        // dotted (braille), two steps per column: lighter than solid blocks
        let bar = match fine {
            Some(f) => fine_bar(&f[b * N..b * N + N], fine_max, bar_w),
            None => {
                let halves = (n * bar_w * 2).div_ceil(max);
                format!("{}{}", "⣿".repeat(halves / 2), if halves % 2 == 1 { "⡇" } else { "" })
            }
        };
        let pad = width.saturating_sub(lead + bar.width() + count.width());
        let mark = if v.ticked.is_some() { tick_box(active) } else { "" };
        let mut spans = faint_sign(format!("{mark}{:>5} ", crate::search::size_label(b)), if active { fg(PEACH).bold() } else { dim(0.6) });
        spans.extend([
            Span::styled(bar, fg(blend(magnitude_color((b + 1) / 3), BASE, 0.7))),
            Span::raw(" ".repeat(pad)),
            Span::styled(count, fg(TEXT)),
        ]);
        lines.push(on_row(Line::from(spans), active, v.cursor == Some(&facet)));
        clicks.push((lines.len() as u16 - 1, None, facet));
    }
    (lines, clicks)
}

/// A group of the photos' and videos' filters; nothing without rows.
fn media_lines(sum: &crate::search::Summary, g: Group, ticked: &Filters, cursor: Option<&Facet>, width: usize) -> (Vec<Line<'static>>, Vec<Click>) {
    let rows = sum.media_rows(g, ticked);
    if rows.is_empty() {
        return Default::default();
    }
    let mut lines: Vec<Line<'static>> = vec![section_title(g.title(), width as u16, None)];
    let mut clicks: Vec<Click> = Vec::new();
    let most = rows.iter().flat_map(|r| sum.media_steps(g, r.0)).max().unwrap_or(1).max(1);
    let count_w = rows.iter().map(|r| r.1.to_string().width()).max().unwrap_or(1);
    // (as the sizes, where the labels are as short)
    let short = rows.iter().all(|r| g.label(r.0).width() <= 5);
    for &(row, n) in &rows {
        let facet = Facet::Media(g, row);
        let active = ticked.has(&facet);
        let text = g.label(row);
        let label = format!("{}{} ", tick_box(active), if short { format!("{text:>5}") } else { format!("{text:<9}") });
        let bar_w = width.saturating_sub(label.width() + 1 + count_w);
        let bar = fine_bar(&sum.media_steps(g, row), most, bar_w);
        let pad = width.saturating_sub(label.width() + bar.width() + count_w);
        let mut spans = faint_sign(label, if active { fg(PEACH).bold() } else { fg(blend(TEXT, BASE, 0.6)) });
        spans.extend([
            Span::styled(bar, fg(blend(PINK, BASE, 0.6))),
            Span::raw(" ".repeat(pad)),
            Span::styled(format!("{n:>count_w$}"), fg(TEXT)),
        ]);
        clicks.push((lines.len() as u16, None, facet.clone()));
        lines.push(on_row(Line::from(spans), active, cursor == Some(&facet)));
    }
    (lines, clicks)
}

/// The modification dates: four thin bars per year (its quarters) and per month of a year
/// that is open (about its weeks), the newest on top.
fn date_lines(sum: &crate::search::Summary, rows: &[(When, usize)], ticked: &Filters, cursor: Option<&Facet>, width: usize) -> (Vec<Line<'static>>, Vec<Click>) {
    let mut lines: Vec<Line<'static>> = vec![section_title("Modified", width as u16, None)];
    let mut clicks: Vec<Click> = Vec::new();
    // (years and months each at their own scale)
    let most = |month: bool| rows.iter().filter(|r| matches!(r.0, When::Month(_)) == month).flat_map(|r| sum.date_steps(r.0)).max().unwrap_or(1).max(1);
    let (years, months) = (most(false), most(true));
    let count_w = rows.iter().map(|r| count_text(r.1, sum.at_most(&Facet::Date(r.0))).width()).max().unwrap_or(1);
    for &(w, n) in rows {
        let facet = Facet::Date(w);
        let month = matches!(w, When::Month(_));
        let active = ticked.has(&facet);
        // (months inside their year)
        let label = format!("{}{} ", tick_box(active), w.label());
        let label = if month { format!("  {label}") } else { format!("{label:<7}") };
        let bar_w = width.saturating_sub(label.width() + 1 + count_w);
        let bar = fine_bar(&sum.date_steps(w), if month { months } else { years }, bar_w);
        let pad = width.saturating_sub(label.width() + bar.width() + count_w);
        let line = Line::from(vec![
            Span::styled(label, if active { fg(PEACH).bold() } else { fg(blend(TEXT, BASE, 0.6)) }),
            Span::styled(bar, fg(blend(TEAL, BASE, if month { 0.45 } else { 0.7 }))),
            Span::raw(" ".repeat(pad)),
            Span::styled(format!("{:>count_w$}", count_text(n, sum.at_most(&facet))), fg(TEXT)),
        ]);
        clicks.push((lines.len() as u16, None, facet.clone()));
        lines.push(on_row(line, active, cursor == Some(&facet)));
    }
    (lines, clicks)
}

pub(super) fn draw_search_summary(f: &mut Frame, area: Rect, app: &mut App) -> u16 {
    if area.height < 3 {
        return 0;
    }
    let height = area.height as usize;
    let Some(s) = app.search_mut() else { return 0 };
    // (opened before anything was listed: on the first row once there are some)
    if s.in_filters && s.filter_at.is_none() && s.done {
        s.move_filter(0);
    }
    let width = area.width as usize;
    let dim = |a: f32| fg(blend(TEXT, BASE, a));
    let dates = s.summary.date_rows(&s.ticked);
    let sizes = s.summary.size_rows(&s.ticked).len();
    let media: usize = Group::ALL.iter().map(|&g| s.summary.media_rows(g, &s.ticked).len()).filter(|&n| n > 0).map(|n| n + 2).sum();
    // every extension listed: a window of them, so that the sizes and dates stay in view;
    // the row the keys are on stays inside it
    let window = height.saturating_sub(3 + 1 + 2 + 1 + 2 + sizes + 2 + dates.len() + media).max(crate::search::EXTS_SHOWN);
    s.ext_offset = s.ext_offset.min(s.summary.exts.len().saturating_sub(window));
    if s.all_exts
        && s.in_filters
        && s.filter_follow
        && let Some(Facet::Ext(e)) = &s.filter_at
        && let Some(k) = s.summary.exts.iter().position(|x| x.0 == *e)
    {
        s.ext_offset = s.ext_offset.clamp((k + 1).saturating_sub(window), k);
    }
    let sum = &s.summary;
    let cursor = s.filter_at.as_ref().filter(|_| s.in_filters);
    let mut clicks: Vec<Click> = Vec::new();
    let mut lines = vec![section_title(if s.in_filters { "Filters" } else { "Matches" }, area.width, None)];
    lines.push(Line::from(vec![Span::styled(sum.files.to_string(), fg(TEXT).bold()), Span::styled(" files · ", dim(0.6)), Span::styled(human_size(sum.bytes), fg(TEXT).bold())]));
    if s.media_on && s.media_left > 0 {
        lines.push(Line::styled(format!("reading media details… {}", s.media_left), fg(blend(PEACH, BASE, 0.8))));
    } else if s.ticked.is_empty() {
        lines.push(Line::from(vec![Span::styled(sum.dirs.to_string(), fg(TEXT).bold()), Span::styled(" folders", dim(0.6))]));
    } else {
        lines.push(Line::styled("filtered: files only", fg(PEACH)));
    }
    let mut ext_rows = 0;
    if !sum.exts.is_empty() {
        let view = StatsView {
            exts: &sum.exts,
            sizes: sum.sizes,
            fine: Some(&sum.fine),
            ticked: Some(&s.ticked),
            cursor,
            at_most: &|f| sum.at_most(f),
            all_exts: s.all_exts,
            more: true,
            ext_offset: s.ext_offset,
        };
        let total = std::num::NonZeroUsize::new(sum.exts.iter().map(|e| e.1).sum()).unwrap_or(std::num::NonZeroUsize::MIN);
        let exts = ext_lines(&view, width, window + 3, total);
        ext_rows = exts.1.iter().filter(|c| c.1.is_none() && matches!(c.2, Facet::Ext(_))).count();
        let mut parts = vec![exts, size_lines(&view, width)];
        if !s.media_on && s.has_media() {
            parts.push((vec![Line::styled("read media details", fg(blend(PEACH, BASE, 0.8)))], vec![(0, None, Facet::ReadMedia)]));
        }
        parts.extend(Group::ALL.map(|g| media_lines(sum, g, &s.ticked, cursor, width)));
        parts.push(date_lines(sum, &dates, &s.ticked, cursor, width));
        for (part, part_clicks) in parts.into_iter().filter(|p| !p.0.is_empty()) {
            lines.push(Line::raw(""));
            let top = lines.len() as u16;
            clicks.extend(part_clicks.into_iter().map(|(r, x, f)| (r + top, x, f)));
            lines.extend(part);
        }
    }
    // more than fits: scrolled by the wheel, and by the keys to the row they are on
    let more = lines.len().saturating_sub(height);
    let at = clicks.iter().find(|c| c.1.is_none() && Some(&c.2) == cursor).map(|c| c.0 as usize);
    if let Some(at) = at.filter(|_| s.filter_follow) {
        // (the first row: the top with it)
        let first = clicks.iter().find(|c| c.1.is_none()).is_some_and(|c| c.0 as usize == at);
        s.side_offset = if first { 0 } else { s.side_offset.clamp((at + 1).saturating_sub(height), at) };
    }
    s.side_offset = s.side_offset.min(more);
    let from = s.side_offset;
    let total = lines.len();
    let lines: Vec<Line> = lines.into_iter().skip(from).take(height).collect();
    let h = lines.len() as u16;
    f.render_widget(Paragraph::new(lines), area);
    app.hits.ext_rows = ext_rows;
    app.hits.side_more = more;
    // its scrollbar is in the free column before the list's frame
    let bar = Rect { width: area.width + 1, ..area };
    list::scrollbar(f, bar, total, height, from, SURFACE1);
    list::grab_into(&mut app.hits.scrollbars, bar, crate::app::Scrolls::Filters, total, height);
    for (row, span, facet) in clicks {
        if let Some(row) = row.checked_sub(from as u16).filter(|r| *r < h) {
            let (x, w) = span.map(|(x, w)| (area.x + x, w)).unwrap_or((area.x, area.width));
            app.hits.facets.push((Rect { x, y: area.y + row, width: w, height: 1 }, facet));
        }
    }
    h
}
