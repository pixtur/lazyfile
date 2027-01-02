//! The preview.
use super::*;

/// The facts' second column starts here, and has at least this width.
const FACTS_AT: usize = 42;
const FACTS_WIDE: usize = 40;

pub(super) fn draw_preview(f: &mut Frame, area: Rect, app: &mut App) {
    app.hits.preview = Rect::default();
    app.hits.preview_facets.clear();
    let panel = area;
    // no frame: the room goes to the content; rows line up with the list's
    let inner = Rect { x: area.x + 2, y: area.y + 1, width: area.width.saturating_sub(4), height: area.height.saturating_sub(2) };
    let inner = strip_view::draw_strip(f, inner, app);
    if let Some(p) = &app.picker {
        let fs = p.font_size();
        app.preview_px = (inner.width as u32 * fs.width as u32, inner.height as u32 * fs.height as u32);
    }
    let (area, all) = (inner, inner);
    if app.cmd_output_shown() {
        return draw_command_output(f, area, app);
    }
    if matches!(app.mode, Mode::Edit(_)) {
        // editing: the panel gets the focus outline (the list's is dimmed while reading)
        f.render_widget(panel_block(LAVENDER), panel);
        draw_editor(f, area, app);
        return;
    }
    app.look_below();
    if matches!(app.mode, Mode::Table(_)) {
        sheet_view::draw_sheet(f, area, panel, app);
        return;
    }
    if matches!(app.mode, Mode::Tree(_)) {
        tree_view::draw_tree(f, area, panel, app);
        return;
    }
    let Some(e) = app.preview_entry() else { return };
    let width = area.width as usize;
    // the same content elsewhere (the duplicate index): a section of its own at the bottom,
    // the whole path a row each (it comes late: the rows above don't move for it)
    // (copies on an external drive left out, unless this file is on that drive too: a
    // backup stick says nothing about where things are here)
    let external = |p: &Path| app.drives.iter().find(|d| !d.internal && p.starts_with(&d.root)).map(|d| d.root.clone());
    let here = external(&e.path);
    // the folders of the paths shown can be clicked (not under a question or a dialog)
    let can_go = matches!(app.mode, Mode::Normal | Mode::Search(_)) || matches!(&app.mode, Mode::History(h) if h.send.is_none());
    let mut go: Vec<(Rect, crate::app::OnClick)> = Vec::new();
    let copies: Vec<std::path::PathBuf> = app.copies.as_ref().filter(|(p, _)| *p == e.path).map(|(_, c)| c.iter().filter(|c| external(c).is_none_or(|r| Some(r) == here)).cloned().collect()).unwrap_or_default();
    let area = match Some(&copies).filter(|c| !c.is_empty()) {
        Some(copies) if area.height > 8 => {
            let n = copies.len();
            // two lines each: its folder (whole, folded only when it must be), then its name
            let rows = n.min(5).min((area.height as usize - 6) / 4).max(1);
            let mut also = vec![section_title("Also in", area.width, Some(n))];
            let top = area.bottom() - (1 + 2 * rows + usize::from(n > rows)) as u16;
            for c in copies.iter().take(rows) {
                let name = c.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let folder = format!("{}/", crate::ui::tilde(c.parent().unwrap_or(c)).trim_end_matches('/'));
                let (spans, clicks) = path_row(&folder, &crate::ui::fold_path(&folder, width), c, TEAL);
                let y = top + also.len() as u16;
                go.extend(clicks.into_iter().map(|(x, w, p)| (Rect { x: area.x + x, y, width: w, height: 1 }, crate::app::OnClick::Go(p))));
                also.push(Line::from(spans));
                // the same name as this one: quieter (the folder is what differs)
                let same = c.file_name() == e.path.file_name();
                let name = trunc_middle(&name, width.saturating_sub(2));
                go.push((Rect { x: area.x + 2, y: y + 1, width: name.width() as u16, height: 1 }, crate::app::OnClick::Go(c.clone())));
                also.push(Line::from(vec![Span::raw("  "), Span::styled(name, fg(if same { OVERLAY0 } else { TEXT }))]));
            }
            if n > rows {
                also.push(Line::styled(format!("and {} more · :collect_copies lists them", n - rows), fg(OVERLAY0)));
            }
            let h = also.len() as u16;
            f.render_widget(Paragraph::new(also), Rect { y: area.y + area.height - h, height: h, ..area });
            Rect { height: area.height - h - 1, ..area }
        }
        _ => area,
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{} ", file_icon(&e.name, e.kind)), fg(crate::theme::file_color(&e.name, e.kind))),
        Span::styled(trunc(&e.name, width.saturating_sub(3)), fg(if app.reading { LAVENDER } else { TEXT }).bold()),
    ])];
    let kv = |k: &str, v: String| {
        Line::from(vec![Span::styled(format!("{k:<10}"), fg(OVERLAY0)), Span::styled(trunc(&v, width.saturating_sub(10)), fg(SUBTEXT))])
    };
    lines.push(Line::raw(""));
    // a search hit: its whole folder, wrapped (the list folds long paths in the middle)
    if matches!(app.mode, Mode::Search(_))
        && let Some(dir) = e.path.parent()
    {
        let text = format!("{}/", tilde(dir).trim_end_matches('/'));
        let room = width.saturating_sub(10).max(10);
        let mut from = 0;
        for (n, part) in wrap_path(&text, room).into_iter().enumerate() {
            let label = if n == 0 { "Folder" } else { "" };
            let to = from + part.chars().count();
            let (path, clicks) = path_row(&text, &(from..to).map(Some).collect::<Vec<_>>(), &e.path, SUBTEXT);
            from = to;
            let y = area.y + lines.len() as u16;
            go.extend(clicks.into_iter().map(|(x, w, p)| (Rect { x: area.x + 10 + x, y, width: w, height: 1 }, crate::app::OnClick::Go(p))));
            let mut spans = vec![Span::styled(format!("{label:<10}"), fg(OVERLAY0))];
            spans.extend(path);
            lines.push(Line::from(spans));
        }
    }
    let facts_from = lines.len();
    if !e.is_dir {
        // small files: just the bytes ("102 bytes", not "102 (102 bytes)")
        let short = human_size(e.size);
        if short == e.size.to_string() {
            lines.push(kv("Size", format!("{} {}", e.size, if e.size == 1 { "byte" } else { "bytes" })));
        } else {
            // the exact count shaded, like the age after the date
            let mut l = kv("Size", short);
            l.spans.push(Span::styled(format!(" ({} bytes)", group_digits(e.size)), fg(OVERLAY0)));
            lines.push(l);
        }
    } else {
        match app.sizes.get(&e.path) {
            crate::sizes::Size::Exact(b) | crate::sizes::Size::Estimate(b) => {
                match app.sizes.files(&e.path) {
                    // nothing below: no "0 in 0 files"
                    Some(0) => lines.push(kv("Total", "no files below".into())),
                    files => {
                        // "7.0G in 10561 files", the little words shaded
                        let mut spans = vec![Span::styled(format!("{:<10}", "Total"), fg(OVERLAY0)), Span::styled(crate::sizes::label(app.sizes.get(&e.path)), fg(SUBTEXT))];
                        if let Some(n) = files {
                            spans.push(Span::styled(" in ", fg(OVERLAY0)));
                            spans.push(Span::styled(n.to_string(), fg(SUBTEXT)));
                            spans.push(Span::styled(if n == 1 { " file" } else { " files" }, fg(OVERLAY0)));
                        } else {
                            // the part counted so far
                            spans.push(Span::styled(" so far, counting…", fg(OVERLAY0)));
                        }
                        // from the drive's index, not counted yet: how old that is
                        if let Some(t) = app.sizes.index_age(&e.path) {
                            spans.push(Span::styled(format!(" · index {}", dates::ago(t, std::time::SystemTime::now())), fg(OVERLAY0)));
                        }
                        lines.push(Line::from(spans));
                    }
                }
                let _ = b;
            }
            crate::sizes::Size::Scanning => lines.push(kv("Total", "counting…".into())),
            crate::sizes::Size::Unknown => {}
        }
        // on a drive with an index: how far it is
        if let Some((state, saved)) = app.sizes.index_state(&e.path) {
            use crate::sizes::IndexState;
            let ago = saved.map(|t| format!(" · saved {}", dates::ago(t, std::time::SystemTime::now()))).unwrap_or_default();
            lines.push(kv(
                "Index",
                match state {
                    IndexState::Complete => format!("complete{ago}"),
                    IndexState::Filling => "unfinished, filling in the gaps…".into(),
                    IndexState::Unfinished => "unfinished · :index_drive counts it".into(),
                },
            ));
        }
    }
    if let Some(t) = e.modified {
        let ago = dates::ago(t, std::time::SystemTime::now());
        let mut l = kv("Modified", dates::long(t));
        if width > 10 + 19 + ago.width() + 3 {
            l.spans.push(Span::styled(format!(" ({ago})"), fg(OVERLAY0)));
        }
        lines.push(l);
    }
    // permissions (Unix): the whole mode, and the owner when it isn't you
    if let Some(mode) = e.mode {
        let mut l = kv("Mode", crate::listing::mode_text(mode));
        if let Some(o) = crate::listing::other_owner(e.uid) {
            l.spans.push(Span::styled(format!(" · {o}"), fg(OVERLAY0)));
        }
        lines.push(l);
    }
    if e.is_symlink {
        let target = std::fs::read_link(&e.path).map(|t| t.display().to_string()).unwrap_or_default();
        let shown = crate::search::slashed(std::path::Path::new(&target));
        let (path, clicks) = path_row(&shown, &crate::ui::fold_path(&shown, width.saturating_sub(10)), std::path::Path::new(&target), SUBTEXT);
        if !e.broken && std::path::Path::new(&target).is_absolute() {
            let y = area.y + lines.len() as u16;
            go.extend(clicks.into_iter().map(|(x, w, p)| (Rect { x: area.x + 10 + x, y, width: w, height: 1 }, crate::app::OnClick::Go(p))));
        }
        let mut spans = vec![Span::styled(format!("{:<10}", if e.broken { "Broken" } else { "Link to" }), fg(OVERLAY0))];
        spans.extend(path);
        lines.push(Line::from(spans));
    }
    if can_go {
        app.hits.areas.extend(go.into_iter().map(|(r, c)| (r.intersection(all), c)).filter(|(r, _)| !r.is_empty()));
    }
    let preview = app.preview.clone().filter(|p| p.path == e.path);
    let mut film = None;
    // with the room for it, what the preview says about a file goes right of its size and
    // dates (not below), always at the same column unless those are longer
    let own = lines[facts_from..].iter().map(|l| l.width()).max().unwrap_or(0);
    let column = (!e.is_dir).then_some((own + 3).max(FACTS_AT)).filter(|c| c + FACTS_WIDE <= width);
    if let Some(p) = &preview {
        // beside the list (not reading): the length instead of the seek bar (scrubbing is
        // for the wide view); the same row several times once, counted (four audio tracks)
        let mut facts: Vec<(String, String, usize)> = Vec::new();
        for (k, v) in &p.facts {
            let (k, v) = match v.rsplit_once(" / ") {
                Some((_, d)) if k == "At" && !app.reading => ("Duration".to_string(), d.to_string()),
                _ => (k.clone(), v.clone()),
            };
            match facts.last_mut() {
                Some((lk, lv, n)) if *lk == k && *lv == v => *n += 1,
                _ => facts.push((k, v, 1)),
            }
        }
        // the film strip has the time: no seek bar
        let rows = (area.height as usize).saturating_sub(column.map_or(lines.len() + facts.len(), |_| lines.len().max(facts_from + facts.len()))) as u16;
        // (a PDF: more than one page)
        let reel = match (p.seconds, p.pages) {
            (Some(s), _) => Some(film_view::Reel::Video(s)),
            (None, Some(n)) if n > 1 && e.kind == crate::theme::Kind::Pdf => Some(film_view::Reel::Pages(n)),
            _ => None,
        };
        film = reel.filter(|_| matches!(p.body, crate::preview::Body::Image(_)) && film_view::has_film(app, area.width, rows));
        if film.is_some() {
            facts.retain(|(k, ..)| k != "At");
        }
        for (i, (k, v, n)) in facts.into_iter().enumerate() {
            let v = if n > 1 { format!("{n} × {v}") } else { v };
            let room = (width - column.unwrap_or(0)).saturating_sub(10);
            // where it was taken: the position shaded, left out when it doesn't fit
            let (v, gps) = match v.rfind(" (").filter(|_| k == "Location") {
                Some(at) => (v[..at].to_string(), (v.width() <= room).then(|| v[at..].to_string())),
                None => (v, None),
            };
            let mut spans = vec![Span::styled(format!("{k:<10}"), fg(OVERLAY0)), Span::styled(trunc(&v, room), fg(SUBTEXT))];
            spans.extend(gps.map(|g| Span::styled(g, fg(OVERLAY0))));
            match column {
                Some(c) => {
                    if lines.len() <= facts_from + i {
                        lines.push(Line::raw(""));
                    }
                    let l = &mut lines[facts_from + i];
                    let gap = c - l.width();
                    l.spans.push(Span::raw(" ".repeat(gap)));
                    l.spans.extend(spans);
                }
                None => lines.push(Line::from(spans)),
            }
        }
    }
    // the next picture still being made: the one before stays where it was (its fact
    // rows left empty, so it doesn't jump) until the new one is there
    let before = if preview.is_none() && !e.is_dir { app.picture_before() } else { None };
    if let Some((_, rows)) = &before {
        let rows = if column.is_some() { (facts_from + rows).saturating_sub(lines.len()) } else { *rows };
        lines.extend(std::iter::repeat_n(Line::raw(""), rows));
    }
    // a folder: what everything below it is made of (collected by the size scanner)
    if e.is_dir
        && let Some(st) = app.sizes.stats(&e.path)
        && st.sizes.iter().any(|&n| n > 0)
    {
        let exts = st.sorted_exts();
        let mut sizes = [0usize; crate::search::SIZE_BUCKETS];
        for (a, b) in sizes.iter_mut().zip(st.sizes) {
            *a = b as usize;
        }
        let fine: Vec<usize> = st.fine.iter().map(|&b| b as usize).collect();
        let view = StatsView { exts: &exts, sizes, fine: Some(&fine), ticked: None, cursor: None, at_most: &|_| false, all_exts: false, more: false, ext_offset: 0 };
        // the room it needs, leaving a few rows for the folder's contents
        let room = (area.height as usize).saturating_sub(lines.len() + 6);
        // when they were modified, above; it gives way first in a low window
        let (cal, mut clicks) = calendar::calendar(&st.days, width);
        let mut more = Vec::new();
        if !cal.is_empty() && room >= cal.len() + 1 + 12 {
            more.push(Line::raw(""));
            more.extend(cal);
            clicks.iter_mut().for_each(|c| c.0 += 1);
        } else {
            clicks.clear();
        }
        let below = more.len() as u16;
        let (stats, stats_clicks) = stats_lines(&view, width, room - more.len());
        more.extend(stats);
        clicks.extend(stats_clicks.into_iter().map(|(r, x, f)| (r + below, x, f)));
        // a click on a date, an extension or a size searches this folder for those files
        let top = lines.len() as u16;
        for (row, span, facet) in clicks {
            let (x, w) = span.map(|(x, w)| (area.x + x, w)).unwrap_or((area.x, area.width));
            app.hits.preview_facets.push((Rect { x, y: area.y + top + row, width: w, height: 1 }, facet));
        }
        lines.extend(more);
    }
    // an archive: what's inside, drawn like a folder's stats
    if let Some(p) = &preview
        && let Some((exts, sizes)) = &p.stats
    {
        let view = StatsView { exts, sizes: *sizes, fine: None, ticked: None, cursor: None, at_most: &|_| false, all_exts: false, more: false, ext_offset: 0 };
        let room = (area.height as usize).saturating_sub(lines.len() + 6);
        lines.extend(stats_lines(&view, width, room).0);
    }
    // a thin rule between the facts and the content; a picture stands out by itself
    let picture = match &preview {
        Some(p) => matches!(p.body, crate::preview::Body::Image(_)),
        None => !e.is_dir && crate::thumbs::has_picture(e.kind),
    };
    lines.push(if picture { Line::raw("") } else { Line::styled("─".repeat(width), fg(SURFACE1)) });
    let head = lines.len() as u16;
    f.render_widget(Paragraph::new(lines), area);
    let body = Rect { y: area.y + head, height: area.height.saturating_sub(head), ..area };
    if body.height == 0 {
        return;
    }
    let Some(p) = preview else {
        // the next one on its way: the strip stays with the picture until that's there
        app.film.active = app.preview_waiting && matches!(e.kind, crate::theme::Kind::Video | crate::theme::Kind::Pdf) && !app.film.places.is_empty();
        app.film_thumbs.ask(Vec::new(), |_, _| {});
        match before.and_then(|(path, _)| app.image_for(&path)) {
            Some(proto) => f.render_stateful_widget(ratatui_image::StatefulImage::default(), body, proto),
            None => f.render_widget(Paragraph::new(Line::styled("…", fg(OVERLAY0))), body),
        }
        return;
    };
    match &p.body {
        text @ (crate::preview::Body::Text(_) | crate::preview::Body::Table(_)) => {
            // a binary file: 16 bytes a row where they fit (else the 8 of the body)
            let wide;
            let t: &[Line<'static>] = match (text, &p.hex) {
                (_, Some(b)) if body.width as usize >= crate::preview::hexdump_width(16) => {
                    wide = crate::preview::hexdump(b, 16);
                    &wide
                }
                (crate::preview::Body::Text(t), _) => t,
                _ => &[],
            };
            // a table: its columns' names stay above the rows, which are made as they show
            // (and never wrap)
            let look = crate::table::Look { shapes: &[], stats: None, measure: app.measure };
            let table = match text {
                crate::preview::Body::Table(t) => Some((t, t.layout_from(0, body.width as usize, &look))),
                _ => None,
            };
            let (body, table_foot) = match &table {
                Some((t, layout)) if body.height > 3 => {
                    draw_table_ends(f, t.head(layout, body.width as usize, &look), body, t.len())
                }
                _ => (body, body.bottom()),
            };
            let wraps = app.wrap && table.is_none() && p.json.is_none();
            let total = table.as_ref().map_or(t.len(), |(t, _)| t.len());
            // (a tree: made for the width there is)
            let tree = p.json.as_ref().filter(|j| table.is_none() && j.first.len() == t.len());
            let body = if tree.is_some() { tree_view::beside_frame(body, panel) } else { body };
            let line = |n: usize| match (&table, tree) {
                (Some((t, layout)), _) => t.line(n, layout, &[]).spans.into_iter().flat_map(crate::table::in_colors).collect(),
                (_, Some(j)) => j.line(&j.first[n], body.width as usize),
                _ => t[n].clone(),
            };
            // `/` while reading: the text looked for, the match shown; its bar takes the
            // last row
            let find = app.read_find.as_ref().filter(|_| app.reading).map(|f| (f.input.text(), f.typing, f.current.as_ref().filter(|(q, _)| *q == e.path).map(|c| c.1)));
            let body = if find.is_some() { Rect { height: body.height.saturating_sub(1), ..body } } else { body };
            // the wheel over it scrolls
            let h = body.height as usize;
            // (wrapping: the rows are counted below, from the line on top)
            let at = app.preview_offset(&e.path).min(if wraps { total.saturating_sub(1) } else { total.saturating_sub(h) });
            app.hits.preview = body;
            app.hits.preview_lines = total;
            // a content search hit: its line marked (or the match found with /)
            let grep_mark = app.grep_line(&e.path).map(|l| p.shown_line(l.saturating_sub(1) as usize));
            let mark = match &find {
                Some((_, _, current)) => *current,
                None => grep_mark,
            };
            // ... and the searched text, wherever it shows, as in the paths
            let grep = match &find {
                Some((q, _, _)) => Some(q.clone()),
                None => app.search().filter(|_| grep_mark.is_some()).map(|s| s.grep.text().to_string()),
            }
            .filter(|g| !g.is_empty());
            // every line with it, for ticks in the scrollbar
            let ticks = grep.as_ref().map(|g| app.find_lines(&e.path, g)).unwrap_or_default();
            let re = grep.as_ref().and_then(|g| regex::RegexBuilder::new(&regex::escape(g)).case_insensitive(true).build().ok());
            // a line as shown: the marked line's background, the searched text
            let decorate = |n: usize| {
                let l = if Some(n) == mark { line(n).style(Style::default().bg(blend(PEACH, BASE, 0.18))) } else { line(n) };
                match &re {
                    Some(re) => mark_matches(l, re),
                    None => l,
                }
            };
            // (the line on top, and how many of its rows are above)
            let mut first_row = (at, 0);
            let shown: Vec<Line> = if wraps && !t.is_empty() {
                // long lines wrap, like in quick edit (Alt+Z switches both); Markdown items
                // hang under their text. The rows are made here, so scrolling goes by rows.
                let (w, md) = (body.width as usize, p.line_map.is_some());
                let wrap = |n: usize| crate::markdown::wrap_rows(decorate(n), w, md);
                let first = wrap(at);
                let (mut top, mut sub) = (at, app.preview_sub(&e.path).min(first.len().saturating_sub(1)));
                let mut rows: Vec<Line> = first.into_iter().skip(sub).collect();
                let mut n = at + 1;
                while rows.len() < h && n < total {
                    rows.extend(wrap(n));
                    n += 1;
                }
                // the end reached: the view filled from the end up (scrolled no further)
                while rows.len() < h && (sub > 0 || top > 0) {
                    if sub == 0 {
                        top -= 1;
                        sub = wrap(top).len();
                    }
                    sub -= 1;
                    rows.insert(0, wrap(top)[sub].clone());
                }
                app.hits.preview_end = n >= total && rows.len() <= h;
                rows.truncate(h);
                first_row = (top, sub);
                if app.preview_scroll.is_some() && (top, sub) != (app.preview_offset(&e.path), app.preview_sub(&e.path)) {
                    app.preview_scroll = Some((e.path.clone(), top, sub));
                }
                rows
            } else {
                app.hits.preview_end = false;
                // (the view got taller at the end: scrolled no further than shown)
                if let Some(s) = app.preview_scroll.as_mut().filter(|s| s.0 == e.path) {
                    s.1 = at;
                }
                (at..total.min(at + h)).map(decorate).collect()
            };
            let widths: Vec<usize> = shown.iter().map(|l| l.width()).collect();
            f.render_widget(Paragraph::new(shown), body);
            if let Some((_, layout)) = table.as_ref().filter(|_| can_go) {
                let at = first_row.0;
                table_clicks(&mut app.hits.areas, layout, &[], body, (total != 1).then_some(table_foot), |k| (at + k < total).then_some(at + k));
                if let (Some((t, _)), true) = (&table, body.y > area.y + head) {
                    app.hits.areas.extend(more_click(t, None, layout, Rect { y: body.y - 1, ..body }, &look));
                }
            }
            if let Some(j) = tree.filter(|_| can_go) {
                let rows = (at..total.min(at + h)).map(|n| &j.first[n]);
                app.hits.areas.extend(rows.enumerate().filter_map(|(k, r)| tree_view::more_click(j, r, Rect { y: body.y + k as u16, height: 1, ..body })));
            }
            // a folder's items: a click goes into a folder, onto a file
            let (mut n, mut above) = first_row;
            let mut y = 0;
            while can_go && y < h && n < p.items.len().min(total) {
                let rows = if wraps { crate::markdown::wrap_rows(line(n), body.width as usize, false).len().saturating_sub(above) } else { 1 }.min(h - y);
                let (dir, name) = &p.items[n];
                let to = e.path.join(name);
                let wide = widths[y..].iter().take(rows).max().map_or(0, |w| (*w).min(body.width as usize)) as u16;
                app.hits.areas.push((Rect { y: body.y + y as u16, height: rows as u16, width: wide, ..body }, if *dir { crate::app::OnClick::Into(to) } else { crate::app::OnClick::Go(to) }));
                y += rows;
                n += 1;
                above = 0;
            }
            // not wrapping: a faint › where a line goes on past the edge
            if !wraps && body.width > 0 {
                for (i, _) in widths.iter().enumerate().filter(|(i, w)| **w > body.width as usize && (*i as u16) < body.height) {
                    if let Some(c) = f.buffer_mut().cell_mut((body.x + body.width - 1, body.y + i as u16)) {
                        c.set_symbol("›").set_fg(OVERLAY0);
                    }
                }
            }
            let bar = Rect { y: body.y, height: body.height, ..panel };
            // (wrapped, the last lines take more rows: at the end, the bar is too)
            let at = if app.hits.preview_end { total.saturating_sub(h) } else { at };
            scrollbar(f, &mut app.hits.scrollbars, bar, crate::app::Scrolls::Preview, [total, h, at], SURFACE1);
            // where the matches are in the whole text: a tick each in the scrollbar
            if total > h && bar.width > 0 && bar.height > 0 {
                for &l in ticks.iter() {
                    let y = bar.y + (l * bar.height as usize / total) as u16;
                    if let Some(c) = f.buffer_mut().cell_mut((bar.x + bar.width - 1, y)) {
                        c.set_symbol("━").set_fg(if Some(l) == mark { PEACH } else { blend(PEACH, BASE, 0.6) });
                    }
                }
            }
            if let Some((q, typing, current)) = find {
                let row = Rect { y: body.y + body.height, height: 1, ..body };
                let mut spans = vec![Span::styled("/ ", fg(LAVENDER).bold())];
                match app.read_find.as_ref().filter(|_| typing) {
                    Some(rf) => spans.extend(input_line(&rf.input, (row.width as usize).saturating_sub(30)).spans),
                    None => spans.push(Span::styled(q.clone(), fg(TEXT))),
                }
                let n = current.and_then(|c| ticks.iter().position(|&l| l == c)).map_or(0, |i| i + 1);
                let count = if q.is_empty() { String::new() } else if ticks.is_empty() { "  not found".into() } else { format!("  {n}/{}", ticks.len()) };
                spans.push(Span::styled(count, fg(if ticks.is_empty() && !q.is_empty() { RED } else { SUBTEXT })));
                spans.push(Span::styled(if typing { "  ↓↑ next  enter done  esc close" } else { "  n N next  / again  esc close" }, fg(OVERLAY0)));
                f.render_widget(Paragraph::new(Line::from(spans)), row);
            }
        }
        crate::preview::Body::Image(img) => match app.image_mode {
            // a PDF: the wheel over it turns pages
            _ if p.pages.is_some_and(|n| n > 1) && {
                app.hits.preview = body;
                false
            } => {}
            ImageMode::Direct if p.encoded.is_some() => {
                let body = match film {
                    Some(reel) => film_view::draw_film(f, body, app, &e, reel, (img.width(), img.height())),
                    None => body,
                };
                app.image_slot = Some((e.path.clone(), body));
            }
            ImageMode::Protocol if app.images.iter().any(|(q, _)| *q == e.path) => {
                if let Some(proto) = app.image_for(&e.path) {
                    f.render_stateful_widget(ratatui_image::StatefulImage::default(), body, proto);
                }
            }
            _ => {
                f.render_widget(Paragraph::new(Line::styled(format!("[image {}×{}]", img.width(), img.height()), fg(OVERLAY0))), body);
            }
        },
        crate::preview::Body::None => {}
    }
}

/// Where the columns of a table are: (column, x, width).
pub(super) fn table_places(layout: &[(usize, usize)], shapes: &[crate::table::Shape], x: u16) -> Vec<(usize, u16, u16)> {
    let mut at = x;
    layout
        .iter()
        .map(|&(c, w)| {
            let place = (c, at, w as u16);
            at += w as u16 + crate::table::gap(c, shapes) as u16;
            place
        })
        .collect()
}

/// The first and the last line of a table with so many rows in `area`: the names of its columns,
/// and what its numbers come to, right after the rows, or at the bottom when they fill it.
/// Returns the room for the rows between and the place of the last line.
pub(super) fn draw_table_ends(f: &mut Frame, [names, sums]: [Line<'static>; 2], area: Rect, rows: usize) -> (Rect, u16) {
    let between = Rect { y: area.y + 1, height: area.height - 2, ..area };
    let foot = between.y + rows.min(between.height as usize) as u16;
    f.render_widget(Paragraph::new(names), Rect { height: 1, ..area });
    f.render_widget(Paragraph::new(sums), Rect { y: foot, height: 1, ..area });
    (between, foot)
}

/// A table whose rows are in `area`, the names above it and the sums, if any, in line `foot`: a click on a
/// name sorts by it, one on a cell goes there. `row`: the row of the table on a line.
pub(super) fn table_clicks(areas: &mut Vec<(Rect, crate::app::OnClick)>, layout: &[(usize, usize)], shapes: &[crate::table::Shape], area: Rect, foot: Option<u16>, row: impl Fn(usize) -> Option<usize>) {
    for (c, x, w) in table_places(layout, shapes, area.x) {
        let w = w.min(area.right().saturating_sub(x));
        areas.push((Rect { x, y: area.y.saturating_sub(1), width: w, height: 1 }, crate::app::OnClick::Cell(None, c)));
        areas.extend(foot.map(|y| (Rect { x, y, width: w, height: 1 }, crate::app::OnClick::Measure)));
        for k in 0..area.height {
            let Some(r) = row(k as usize) else { break };
            areas.push((Rect { x, y: area.y + k, width: w, height: 1 }, crate::app::OnClick::Cell(Some(r), c)));
        }
    }
}

/// A table in `area`, its names on top: a click on how many columns don't fit goes on to them.
pub(super) fn more_click(t: &crate::table::Table, node: Option<u32>, layout: &[(usize, usize)], area: Rect, look: &crate::table::Look) -> Option<(Rect, crate::app::OnClick)> {
    let width = area.width as usize;
    let (x, w, col) = t.more(layout, width, look.shapes)?;
    let r = Rect { x: area.x + x as u16, y: area.y, width: w as u16, height: 1 }.intersection(area);
    Some((r, crate::app::OnClick::More { node, col, left: t.page_from(col, width, look) }))
}

/// The parts of `line` that `re` matches in peach, underlined (across span borders).
pub(super) fn mark_matches(line: Line<'static>, re: &regex::Regex) -> Line<'static> {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let found: Vec<(usize, usize)> = re.find_iter(&text).map(|m| (m.start(), m.end())).filter(|(a, b)| a < b).collect();
    if found.is_empty() {
        return line;
    }
    let mut spans = Vec::new();
    let mut at = 0;
    for span in line.spans {
        let end = at + span.content.len();
        // cut the span where matches start and end
        let mut cuts = vec![at, end];
        for &(a, b) in &found {
            cuts.extend([a, b].into_iter().filter(|&c| c > at && c < end));
        }
        cuts.sort_unstable();
        cuts.dedup();
        for w in cuts.windows(2) {
            let piece = &span.content[w[0] - at..w[1] - at];
            let hit = found.iter().any(|&(a, b)| w[0] >= a && w[1] <= b);
            let style = if hit { span.style.fg(PEACH).underlined() } else { span.style };
            spans.push(Span::styled(piece.to_string(), style));
        }
        at = end;
    }
    Line { spans, ..line }
}

/// 1234567 → "1 234 567".
pub(crate) fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

// ----- footer, toast, help -----

/// A path as the preview shows it, its separators shaded, and what a click on each of its
/// folders goes to: (column, width, the item below that folder on the way to `item`, for the
/// cursor). `text` leads to `item`: its folder with a `/` after it, or all of it. `cells`: the
/// characters shown, by index into `text`; None is the `…` of a folded path (it belongs to the
/// folder it cuts, or the last one it hides).
fn path_row(text: &str, cells: &[Option<usize>], item: &std::path::Path, color: Color) -> (Vec<Span<'static>>, Vec<(u16, u16, std::path::PathBuf)>) {
    let chars: Vec<char> = text.chars().collect();
    let folders = chars.iter().filter(|c| **c == '/').count();
    let folder_of = |i: usize| chars[..i].iter().filter(|c| **c == '/').count();
    let mut spans: Vec<Span> = Vec::new();
    // (folder, column, width)
    let mut names: Vec<(usize, u16, u16)> = Vec::new();
    let mut x = 0;
    for (k, cell) in cells.iter().enumerate() {
        let c = cell.map_or('…', |i| chars[i]);
        let w = Span::raw(c.to_string()).width() as u16;
        spans.push(Span::styled(c.to_string(), fg(if c == '/' { blend(color, BASE, 0.5) } else { color })));
        if let Some(at) = cells[k..].iter().flatten().next() {
            let n = folder_of(*at);
            match names.last_mut() {
                // (the root has no name: its "/")
                _ if c == '/' && *at > 0 => {}
                Some(last) if last.0 == n => last.2 += w,
                _ => names.push((n, x, w)),
            }
        }
        x += w;
    }
    let below = |n: usize| if n >= folders { Some(item) } else { item.ancestors().nth(folders - 1 - n) };
    let clicks = names.into_iter().filter_map(|(n, x, w)| below(n).map(|p| (x, w, p.to_path_buf()))).collect();
    (list::shade_cut(spans, BASE), clicks)
}

#[cfg(test)]
mod path_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn each_folder_of_a_path_goes_there() {
        // (the text under each click, and the item below that folder)
        let clicks = |text: &str, cells: &[Option<usize>], item: &str| -> Vec<(String, String)> {
            let (spans, clicks) = path_row(text, cells, Path::new(item), TEAL);
            let shown: Vec<char> = spans.iter().flat_map(|s| s.content.chars().collect::<Vec<_>>()).collect();
            clicks.into_iter().map(|(x, w, p)| (shown[x as usize..(x + w) as usize].iter().collect(), p.to_string_lossy().into_owned())).collect()
        };
        let all = |t: &str| (0..t.chars().count()).map(Some).collect::<Vec<_>>();
        let own = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert_eq!(clicks("~/a/bc/", &all("~/a/bc/"), "/home/me/a/bc/x.jpg"), own(&[("~", "/home/me/a"), ("a", "/home/me/a/bc"), ("bc", "/home/me/a/bc/x.jpg")]));
        assert_eq!(clicks("/mnt/x/", &all("/mnt/x/"), "/mnt/x/y"), own(&[("/", "/mnt"), ("mnt", "/mnt/x"), ("x", "/mnt/x/y")]));
        assert_eq!(clicks("/", &all("/"), "/mnt"), own(&[("/", "/mnt")]));
        // all of it, the name too
        assert_eq!(clicks("/mnt/x", &all("/mnt/x"), "/mnt/x"), own(&[("/", "/mnt"), ("mnt", "/mnt/x"), ("x", "/mnt/x")]));
        // folded: the … is part of the folder it cuts, or the last one hidden
        let cut = [Some(0), Some(1), None, Some(5), Some(6), Some(7), Some(8)];
        assert_eq!(clicks("~/abcd/e/", &cut, "/h/abcd/e/f"), own(&[("~", "/h/abcd"), ("…d", "/h/abcd/e"), ("e", "/h/abcd/e/f")]));
        let gone = [Some(0), Some(1), None, Some(8), Some(9), Some(10)];
        assert_eq!(clicks("~/abcd/e/f/", &gone, "/h/abcd/e/f/g"), own(&[("~", "/h/abcd"), ("…", "/h/abcd/e/f"), ("f", "/h/abcd/e/f/g")]));
    }
}
