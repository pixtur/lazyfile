//! The footer (the keys), input lines.
use super::*;

pub(super) fn draw_footer(f: &mut Frame, area: Rect, app: &mut App) {
    f.render_widget(Block::default().style(Style::default().bg(MANTLE)), area);
    // the compare view asking about a sync
    if let Mode::Compare(c) = &app.mode
        && let Some(q) = &c.asking
    {
        let q = Span::styled(format!(" {} {q} ", icons().warn), fg(BASE).bg(PEACH).bold());
        draw_question(f, area, app, q, &[("y/enter", "yes", Some(false)), ("any other key", "cancel", Some(false))]);
        return;
    }
    let confirm = match &app.mode {
        Mode::Confirm { question, request, dont_ask } => {
            Some((question, matches!(request, crate::ops::Request::Delete { .. }), matches!(request, crate::ops::Request::Trash { .. }), *dont_ask))
        }
        _ => None,
    };
    if let Some((question, for_good, trash, dont_ask)) = confirm {
        let q = Span::styled(format!(" {} {question} ", icons().warn), fg(BASE).bg(if for_good { RED } else { PEACH }).bold());
        // (gone for good: only with the key, a click slips too easily)
        let mut answers = vec![("y/enter", "yes", (!for_good).then_some(trash))];
        if dont_ask {
            answers.push(("a", "yes, don't ask again for folders", Some(trash)));
        }
        answers.push(("any other key", "cancel", Some(false)));
        draw_question(f, area, app, q, &answers);
        return;
    }
    let mut stop_at: Option<u16> = None;
    let speed = app.progress.as_ref().filter(|p| p.bytes && p.total > 0).map(|p| p.done).map(|done| app.speed.now(done, std::time::Instant::now()));
    let right: Line = if let Some(p) = &app.progress {
        // label, a bar of braille dots, percent, the item now; how to stop it
        // (no total to show a bar for: the lists' spinner instead)
        let mut spans = if p.total == 0 { vec![super::list::busy_mark(true, MANTLE), Span::raw(" ")] } else { vec![] };
        spans.extend([Span::styled(format!("{}{} ", app.job_of().map(|(n, all)| format!("Job {n}/{all}: ")).unwrap_or_default(), doing(&p.label)), fg(YELLOW))]);
        if p.total > 0 {
            spans.extend(progress_spans(p, MANTLE));
        }
        // (no total known: how many went so far)
        if p.total == 0 && p.done > 0 {
            spans.push(Span::styled(format!("{} deleted", super::grouped(p.done)), fg(YELLOW)));
        }
        // the time left, once there's a rate to go by; until then the item now
        let since = app.progress_clock.as_ref().filter(|((l, t), _)| *l == p.label && *t == p.total).map(|(_, at)| at.elapsed());
        let left = since.and_then(|s| time_left(p.done, p.total, s));
        if p.total > 0 {
            // each in room of its own, kept from the start: the bar left of it stays put
            if let Some(v) = speed.filter(|_| area.width >= 100) {
                let v = v.map(speed_text).unwrap_or_default();
                spans.push(Span::styled(format!(" {} {v:>9}", if v.is_empty() { ' ' } else { '·' }), fg(SUBTEXT)));
            }
            let (text, c) = match left {
                Some(l) => (l, SUBTEXT),
                None => (trunc(&p.current, LEFT_W), OVERLAY0),
            };
            let pad = " ".repeat(LEFT_W.saturating_sub(text.width()));
            spans.push(Span::styled(format!(" {} {text}{pad}", if text.is_empty() { ' ' } else { '·' }), fg(c)));
        } else if !p.current.is_empty() {
            spans.push(Span::styled(format!(" · {}", trunc(&p.current, 24)), fg(OVERLAY0)));
        }
        stop_at = Some(spans.iter().map(|s| s.width() as u16).sum::<u16>() + 2);
        spans.push(Span::raw("  "));
        spans.push(Span::styled(if app.ctrl_c_stops() { "ctrl-c" } else { "" }, fg(LAVENDER).bold()));
        spans.push(Span::styled(" stop ", fg(OVERLAY0)));
        Line::from(spans)
    } else if let Some((spans, stop)) = work_spans(app, area.width) {
        stop_at = stop.then(|| spans.iter().map(|s| s.width() as u16).sum::<u16>() + 2);
        let mut spans = spans;
        if stop {
            spans.extend([Span::raw("  "), Span::styled(if app.ctrl_c_stops() { "ctrl-c" } else { "" }, fg(LAVENDER).bold()), Span::styled(" stop ", fg(OVERLAY0))]);
        } else {
            spans.push(Span::raw(" "));
        }
        Line::from(spans)
    } else if !app.undo.is_empty() {
        // how many steps back there are; just after an operation it lights up, fading
        let key = if app.cfg.vim_keys() { "u" } else { "U" };
        // (those of this session: earlier ones are asked about first)
        let n = app.undo.iter().filter(|b| !b.earlier).count();
        let count = if n > 1 { format!(" ({n})") } else { String::new() };
        let text = match app.undo.last() {
            Some(b) if !b.earlier => format!(" {key} undo{count}: {} ", trunc(&b.label, 30)),
            _ => format!(" {key} undo: earlier session "),
        };
        Line::from(Span::styled(text, lit_style(app, Lit::Undo, OVERLAY0)))
    } else {
        Line::raw("")
    };
    let undo_shown = app.progress.is_none() && !app.undo.is_empty() && work_now(app).is_none();
    let hints = mode_hints(app);
    let mut hints: Vec<(String, String)> = hints.iter().map(|(k, d)| (k.to_string(), d.to_string())).collect();
    // a prompt: its keys are in its own frame; here only those that didn't fit there
    if let Mode::Input { kind, .. } = &app.mode {
        hints = fit_prompt_keys(*kind, prompt_room(app)).1.into_iter().map(|(k, d)| (k.to_string(), d.to_string())).collect();
    }
    // (the jump list's key differs by keyboard)
    for (k, _) in hints.iter_mut().filter(|(k, _)| k == "`") {
        *k = app.jump_key.to_string();
    }
    // a table: what Enter does with this cell
    if let Mode::Table(s) = &app.mode
        && !s.typing
        && s.edit.is_none()
    {
        let holds = s.at().zip(s.preview.json.as_ref()).is_some_and(|(n, j)| matches!(j.kind(n), crate::json::Kind::Object | crate::json::Kind::List));
        let table = app.below.is_some() && !s.head;
        // (T: after Enter, where that does something)
        if s.preview.json.is_some() && !s.head {
            hints.insert(1, (if app.cfg.vim_keys() { "t" } else { "T" }.into(), "in the tree".into()));
        }
        if s.head {
            // (the names of JSON's columns are keys: not to be edited here)
            if s.preview.json.is_none() && s.table().header {
                hints.insert(1, ("R".into(), "rename".into()));
            }
            hints.insert(0, (if app.cfg.vim_keys() { "e" } else { "E" }.into(), if s.all_closed() { "open all" } else { "close all" }.into()));
            let closed = s.shapes.get(s.col) == Some(&crate::table::Shape::Closed);
            hints.insert(0, ("enter".into(), if closed { "open" } else { "close" }.into()));
        } else if table || !holds {
            hints.insert(1, ("enter".into(), if table { "into the table" } else { "edit" }.into()));
        }
    }
    // inside a file, once the way led somewhere: back and forward
    let editing = matches!(&app.mode, Mode::Table(s) if s.edit.is_some()) || matches!(&app.mode, Mode::Tree(t) if t.edit.is_some());
    if let (true, false) | (false, true) | (true, true) = app.places.there()
        && matches!(app.mode, Mode::Table(_) | Mode::Tree(_))
        && !editing
    {
        let arrows = match app.places.there() {
            (true, true) => "alt-←→",
            (true, false) => "alt-←",
            _ => "alt-→",
        };
        let at = hints.iter().position(|(k, _)| k == "esc").unwrap_or(hints.len());
        hints.insert(at, (arrows.into(), "history".into()));
    }
    // a table: on from match to match
    if let Mode::Table(s) = &app.mode
        && s.edit.is_none()
        && !s.words().is_empty()
    {
        hints.insert(1, (if app.cfg.vim_keys() && !s.typing { "n N" } else { "tab" }.into(), "next match".into()));
    }
    // a tree: a single value
    if let Mode::Tree(t) = &app.mode
        && t.edit.is_none()
        && t.found.is_none()
        && !t.typing
        && t.plain().is_some()
    {
        hints.insert(1, ("enter".into(), "edit".into()));
    }
    // a tree: on from the match that was gone to
    if let Mode::Tree(t) = &app.mode
        && t.edit.is_none()
        && t.last.is_some()
        && t.found.is_none()
        && !t.typing
    {
        hints.insert(1, (if app.cfg.vim_keys() { "n N" } else { "f3" }.into(), "next match".into()));
    }
    // the jump list: what the focused row has of its own (a bookmark goes, a drive ejects)
    if matches!(app.mode, Mode::History(_)) {
        let own = match app.jump_focused().map(|r| r.kind) {
            Some(crate::app::JumpKind::Bookmark(_)) => Some(("del", "unbookmark")),
            Some(crate::app::JumpKind::Add) => Some(("enter", "bookmark it")),
            Some(crate::app::JumpKind::Drive) if app.drives.iter().any(|d| !d.internal && app.jump_focused().is_some_and(|r| r.path == d.root)) => Some(("ctrl-e", "eject")),
            _ => None,
        };
        if let Some((k, d)) = own {
            let at = hints.iter().position(|(k, _)| k == "esc").unwrap_or(hints.len());
            hints.insert(at, (k.into(), d.into()));
        }
        if let Some(r) = app.jump_focused().filter(|r| r.kind == crate::app::JumpKind::Drive)
            && let Some((note, true)) = app.index_note(&r.path)
        {
            let at = hints.iter().position(|(k, _)| k == "esc").unwrap_or(hints.len());
            hints.insert(at, ("ctrl-x".into(), note.into()));
        }
    }
    // keys = "vim": / filters, h and l move, commands without Shift
    if app.cfg.vim_keys() && matches!(app.mode, Mode::Normal) && !app.filtering {
        for (k, _) in hints.iter_mut() {
            *k = match k.as_str() {
                "←" => "h ←".into(),
                "→" => "l →".into(),
                "↑↓" => "jk".into(),
                _ => vim_label(k, app.cfg.direct_keys()),
            };
        }
    }
    // two panels: M and C go to the other list, Tab switches
    if app.panel.is_some() && matches!(app.mode, Mode::Normal) && app.filter.is_empty() && !app.reading {
        // (a selection made elsewhere comes here)
        // (a long name shortened in the middle: the hint names where, the panel shows it whole)
        let to = if app.selection_elsewhere() { "here".to_string() } else { format!("{} {}", arrows("→", icon_style()), trunc_middle(&app.panel_name(), 16)) };
        let (m, c) = if app.cfg.direct_keys() { ("m", "c") } else { ("M", "C") };
        hints.retain(|(k, _)| !k.eq_ignore_ascii_case("M") && !k.eq_ignore_ascii_case("C") && k != "tab");
        // (the other hints of the moment after these, as room allows)
        hints.retain(|(k, _)| k != "type" && !k.starts_with('→') && !k.starts_with("l "));
        if !app.selection_elsewhere() && app.panel.as_ref().is_some_and(|p| crate::app::groups::named_collection(&p.dir)) {
            // (nothing is copied or moved there)
            hints.splice(0..0, [(c.into(), "add to the collection".into()), ("tab".into(), "switch".into())]);
        } else {
            hints.splice(0..0, [(m.into(), format!("move {to}")), (c.into(), format!("copy {to}")), ("tab".into(), "switch".into())]);
        }
    }
    let room = (area.width as usize).saturating_sub(right.width() + 1);
    // the list, nothing selected: where not all fit, these go first (the way to the
    // commands stays)
    if matches!(app.mode, Mode::Normal) && !app.reading && app.selection.is_empty() && app.collection.is_none() {
        let wide = |hints: &[(String, String)]| 1 + hints.iter().map(|(k, d)| arrows(k, icon_style()).width() + d.width() + 3).sum::<usize>();
        for least in ["new folder", "trash", "rename", "move to…", "select"] {
            if wide(&hints) <= room {
                break;
            }
            hints.retain(|(_, d)| d != least);
        }
    }
    // inside a table or a tree likewise (the way out stays)
    if matches!(app.mode, Mode::Table(_) | Mode::Tree(_)) {
        let wide = |hints: &[(String, String)]| 1 + hints.iter().map(|(k, d)| arrows(k, icon_style()).width() + d.width() + 3).sum::<usize>();
        for least in ["f4", "V", "v", "F", "f", "A", "a", "L", "e c", "shift-↑↓", "J K", "C", "c", "y"] {
            if wide(&hints) <= room {
                break;
            }
            hints.retain(|(k, _)| k != least);
        }
    }
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1;
    for (k, d) in &hints {
        let (key, desc) = (Span::styled(arrows(k, icon_style()), fg(LAVENDER).bold()), Span::styled(format!(" {d}  "), fg(OVERLAY0)));
        let wid = key.width() + desc.width();
        if used + wid > room {
            break;
        }
        if let Some(key) = hint_key(k) {
            app.hits.areas.push((Rect { x: area.x + used as u16, width: (wid - 2) as u16, ..area }, OnClick::Key(key, removes(d))));
        }
        used += wid;
        spans.push(key);
        spans.push(desc);
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
    let w = right.width() as u16;
    app.hits.stop = Rect::default();
    if w > 0 && w < area.width {
        let r = Rect { x: area.x + area.width - w, width: w, ..area };
        // the undo hint: a look at the queue
        if undo_shown && matches!(app.mode, Mode::Normal | Mode::Search(_)) {
            app.hits.areas.push((Rect { x: r.x + 1, width: w.saturating_sub(2), ..r }, OnClick::UndoList));
        }
        if let Some(at) = stop_at {
            // "ctrl-c stop" is clickable
            app.hits.stop = Rect { x: r.x + at, width: w.saturating_sub(at), ..r };
        }
        f.render_widget(Paragraph::new(right).style(Style::default().bg(MANTLE)), r);
    }
}

/// What the footer says of longer work besides the file operations: that of a command, or
/// a drive being indexed.
struct Now {
    label: String,
    done: u64,
    total: u64,
    about: bool,
    files: u64,
    /// How long it has run, for the time left (None: its pace says nothing).
    since: Option<std::time::Duration>,
    can_stop: bool,
    /// How many more there are.
    more: usize,
}

fn work_now(app: &App) -> Option<Now> {
    use std::sync::atomic::Ordering::Relaxed;
    // just after an operation the undo hint, lit, comes first
    if app.lit(Lit::Undo).is_some() && !app.undo.is_empty() {
        return None;
    }
    if let Some(w) = app.work_shown() {
        let more = app.works.iter().filter(|w| !w.over()).count() - 1;
        let label = if w.stopped() { format!("Stopping: {}", w.label) } else { w.label.clone() };
        return Some(Now { label, done: w.done.load(Relaxed), total: w.total.load(Relaxed), about: w.about, files: w.files.load(Relaxed), since: w.steady.then(|| w.started.elapsed()), can_stop: w.can_stop && !w.stopped(), more });
    }
    let (label, done, total) = app.indexing()?;
    Some(Now { label: format!("Indexing {label}"), done, total, about: true, files: 0, since: None, can_stop: false, more: 0 })
}

/// It as in a copy: the name, the bar and percent (no total known: a spinner and how many
/// files so far), the speed and the time left. And whether Ctrl+C stops it.
fn work_spans(app: &mut App, width: u16) -> Option<(Vec<Span<'static>>, bool)> {
    let w = work_now(app)?;
    let mut spans = Vec::new();
    if w.total == 0 {
        spans.extend([super::list::busy_mark(true, MANTLE), Span::raw(" ")]);
    }
    spans.push(Span::styled(format!("{} ", trunc(&w.label, 40)), fg(YELLOW)));
    if w.total == 0 {
        if w.files > 0 {
            spans.push(Span::styled(format!("· {} files", super::grouped(w.files)), fg(SUBTEXT)));
        }
    } else {
        // (never quite there: the last of it, or more than was thought)
        let share = (w.done as f64 / w.total as f64).min(0.99);
        spans.extend(progress_bar(share, None, 10, blink(), MANTLE));
        spans.push(Span::styled(format!(" {:>4}", format!("{}{}%", if w.about { "~" } else { "" }, (share * 100.0) as u64)), fg(YELLOW)));
    }
    if let Some(since) = w.since {
        let now = std::time::Instant::now();
        app.work_speed.add_work(&w.label, w.done, now);
        if let Some(v) = app.work_speed.now(w.done, now).filter(|_| width >= 100) {
            spans.push(Span::styled(format!(" · {:>9}", speed_text(v)), fg(SUBTEXT)));
        }
        if w.total > 0 {
            // (in room of its own: what is left of it stays put)
            let text = time_left(w.done, w.total, since).unwrap_or_default();
            let pad = " ".repeat(LEFT_W.saturating_sub(text.width()));
            spans.push(Span::styled(format!(" {} {text}{pad}", if text.is_empty() { ' ' } else { '·' }), fg(SUBTEXT)));
        }
    }
    if w.more > 0 {
        spans.push(Span::styled(format!(" · {} more", w.more), fg(OVERLAY0)));
    }
    Some((spans, w.can_stop))
}

/// A question in the footer and its answers: key, label, and whether a click counts (and
/// if it removes something).
fn draw_question(f: &mut Frame, area: Rect, app: &mut App, question: Span<'static>, answers: &[(&'static str, &'static str, Option<bool>)]) {
    let mut x = question.width() + 2;
    let mut spans = vec![question, Span::raw("  ")];
    for (k, d, click) in answers {
        let w = k.width() + 1 + d.width();
        let key = if *k == "any other key" { hint_key("esc") } else { hint_key(k) };
        if let (Some(key), Some(red)) = (key, click) {
            app.hits.areas.push((Rect { x: area.x + x as u16, width: w as u16, ..area }.intersection(area), OnClick::Key(key, *red)));
        }
        x += w + 3;
        spans.extend([Span::styled(*k, fg(LAVENDER).bold()), Span::styled(format!(" {d}   "), fg(OVERLAY0))]);
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// The arrows of a key label, as Nerd Font icons where there are icons: many fonts draw
/// their own ones tiny. Apart from each other, as some fonts have icons wider than a cell.
fn arrows(label: &str, style: IconStyle) -> String {
    if style != IconStyle::Nerd {
        return label.into();
    }
    let mut out = String::new();
    let mut after_arrow = false;
    for c in label.chars() {
        let icon = match c {
            '←' => Some('\u{f004d}'),
            '↑' => Some('\u{f005d}'),
            '→' => Some('\u{f0054}'),
            '↓' => Some('\u{f0045}'),
            _ => None,
        };
        if after_arrow && icon.is_some() {
            out.push(' ');
        }
        out.push(icon.unwrap_or(c));
        after_arrow = icon.is_some();
    }
    out
}

/// The key a hint stands for, to press it with a click: of several that do the same
/// (`o/enter`, `← esc`) the first. None where it names several things (`↑↓`, `1-9`, `type`).
fn hint_key(label: &str) -> Option<ratatui::crossterm::event::KeyEvent> {
    let label = label.strip_suffix("/enter").unwrap_or(label);
    let first = match label.split_once(' ') {
        None => label,
        // (`h ←` in the vim keys, `→ E`)
        Some((a, "esc" | "enter" | "a" | "E")) => a,
        Some((a @ ("h" | "l"), "←" | "→")) => a,
        Some(("enter", "→")) => "enter",
        Some(_) => return None,
    };
    let (ctrl, key) = first.strip_prefix("ctrl-").map_or(("", first), |k| ("ctrl-", k));
    let key = match key {
        "←" => "left",
        "→" => "right",
        "↑" => "up",
        "↓" => "down",
        "spc" => "space",
        k => k,
    };
    crate::keymap::parse(&format!("{ctrl}{key}")).ok()
}

/// Whether what a hint names removes, cuts off or stops something: red under the mouse.
fn removes(label: &str) -> bool {
    matches!(label.split(' ').next(), Some("trash" | "delete" | "eject" | "stop" | "discard"))
}

/// An operation's name while it runs: "Delete 3 items" is "Deleting 3 items".
fn doing(label: &str) -> String {
    let (verb, rest) = label.split_once(' ').unwrap_or((label, ""));
    let ing = match verb {
        "Copy" => "Copying",
        "Move" => "Moving",
        "Trash" => "Trashing",
        "Delete" => "Deleting",
        _ => return label.to_string(),
    };
    format!("{ing} {rest}")
}

/// The room for the time left (`a few s left`, `~59min left`).
const LEFT_W: usize = 12;

/// `~3.2MB/s`: at most 9 wide up to 99 GB/s.
fn speed_text(bytes: u64) -> String {
    let (v, unit) = match bytes {
        0..1_000_000 => (bytes as f64 / 1e3, "kB/s"),
        1_000_000..1_000_000_000 => (bytes as f64 / 1e6, "MB/s"),
        _ => (bytes as f64 / 1e9, "GB/s"),
    };
    // (whole from 100 on, and for kB)
    if unit == "kB/s" || v >= 99.95 { format!("~{}{unit}", (v.round() as u64).min(999)) } else { format!("~{v:.1}{unit}") }
}

/// How long a running operation still takes, at its rate so far: `~20min`; None
/// in its first seconds (no rate yet) or without a total.
pub fn time_left(done: u64, total: u64, elapsed: std::time::Duration) -> Option<String> {
    if done == 0 || total <= done || elapsed < std::time::Duration::from_secs(3) {
        return None;
    }
    Some(left_text((elapsed.as_secs_f64() * (total - done) as f64 / done as f64) as u64))
}

/// Seconds to go, as roughly as they are known.
pub fn left_text(secs: u64) -> String {
    match secs {
        0..10 => "a few s left".to_string(),
        // (rounded up, and never "60s" or "60min")
        s @ 10..=55 => format!("~{}s left", s.div_ceil(5) * 5),
        s @ 56..=3540 => format!("~{}min left", s.div_ceil(60)),
        s => match s.div_ceil(360) {
            t if t % 10 == 0 => format!("~{}h left", t / 10),
            t => format!("~{}.{}h left", t / 10, t % 10),
        },
    }
}

/// The bar and percent of an operation: [`progress_bar`] with the large file it is at.
pub(super) fn progress_spans(p: &crate::ops::Progress, bg: Color) -> Vec<Span<'static>> {
    let (done, size) = p.file;
    // (the only file: the bar says it already)
    let file = (size > 0 && size < p.total / 20 * 19).then_some(done as f64 / size as f64);
    let mut v = progress_bar(p.done as f64 / p.total as f64, file, 10, blink(), bg);
    v.push(Span::styled(format!(" {:>4}", format!("{}{}%", if p.about { "~" } else { "" }, (p.done * 100 / p.total).min(100))), fg(YELLOW)));
    v
}

/// A progress bar of braille dots, filling dot by dot: each column from the bottom up, the
/// left one first. With a large file on the way (`file`: its share), the bottom row of dots
/// is that file's, over the whole width, and the rows above are the operation's. The dot
/// being worked on blinks (`on`: lit now); cells not reached are a faint track.
fn progress_bar(share: f64, file: Option<f64>, cells: usize, on: bool, bg: Color) -> Vec<Span<'static>> {
    const ALL: [u32; 8] = [0x40, 0x04, 0x02, 0x01, 0x80, 0x20, 0x10, 0x08];
    const ABOVE: [u32; 6] = [0x04, 0x02, 0x01, 0x20, 0x10, 0x08];
    const BOTTOM: [u32; 2] = [0x40, 0x80];
    // the dots a row (or all) lights in each cell, and where its next one is
    let fill = |order: &[u32], share: f64, blinks: bool| -> Vec<(u32, bool)> {
        let dots = (share.clamp(0.0, 1.0) * (cells * order.len()) as f64) as usize;
        (0..cells)
            .map(|i| {
                let n = dots.saturating_sub(i * order.len()).min(order.len());
                let next = blinks && i == dots / order.len();
                (order[..n + usize::from(next && on)].iter().sum(), next)
            })
            .collect()
    };
    let rows = match file {
        None => vec![fill(&ALL, share, true)],
        Some(f) => vec![fill(&ABOVE, share, false), fill(&BOTTOM, f, true)],
    };
    (0..cells)
        .map(|i| {
            let (dots, next) = rows.iter().fold((0, false), |(d, n), r| (d | r[i].0, n | r[i].1));
            match dots {
                0 if !next => Span::styled("⣀", fg(blend(YELLOW, bg, 0.35))),
                d => Span::styled(char::from_u32(0x2800 + d).unwrap_or(' ').to_string(), fg(YELLOW)),
            }
        })
        .collect()
}

/// Whether what blinks (twice a second) is lit now.
fn blink() -> bool {
    cfg!(test) || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).is_ok_and(|d| d.as_millis() / 250 % 2 == 0)
}

/// A key as the help and the footer show it with keys = "vim": the Shift commands
/// without Shift (`.` for hidden files, `G` is the last row there), but those that change
/// files with it (D M C R N T; `direct`, keys = "vim-direct": without), / filters.
pub fn vim_label(k: &str, direct: bool) -> String {
    let shifted = |t: &str| !direct && crate::keymap::ACTIONS.iter().any(|a| a.key == t && crate::keymap::direct_key(a.name).is_some());
    match k {
        "type" => return "/".into(),
        "/  ctrl-f" => return "ctrl-f".into(),
        "← →" => return "h l  ← →".into(),
        "↑↓ PgUp PgDn" => return "j k ↑↓  ctrl-d u".into(),
        "Home End" => return "gg G  Home End".into(),
        "shift-↑↓" => return "J K  shift-↑↓".into(),
        "alt-← →" => return "H L  alt-h l".into(),
        "-  (vim)" => return "-".into(),
        _ => {}
    }
    let parts: Vec<String> = k
        .split("  ")
        .map(|part| {
            part.split(' ')
                .filter_map(|t| match t {
                    "G" => None,
                    "H" => Some(".".to_string()),
                    "J" | "K" => Some(t.to_string()),
                    t if shifted(t) => Some(t.to_string()),
                    t if t.len() == 1 && t.as_bytes()[0].is_ascii_uppercase() => Some(t.to_ascii_lowercase()),
                    t => Some(t.to_string()),
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|p| !p.is_empty())
        .collect();
    parts.join("  ")
}

/// The style of the character the cursor stands before: a mark for [`place_cursor`] (nothing
/// here blinks otherwise).
pub(super) fn at_cursor(style: Style) -> Style {
    style.add_modifier(Modifier::SLOW_BLINK)
}

/// The terminal's own cursor (a bar) goes where a text field marked it; the mark goes. With
/// several fields on screen, the last one: it lies on top. Text selected in it: no cursor
/// (nor one in a field behind).
pub(super) fn place_cursor(f: &mut Frame) {
    let mut at = None;
    let buf = f.buffer_mut();
    for i in 0..buf.content.len() {
        if buf.content[i].modifier.contains(Modifier::SLOW_BLINK) {
            buf.content[i].modifier.remove(Modifier::SLOW_BLINK);
            at = Some(buf.pos_of(i));
        }
        if buf.content[i].modifier.contains(Modifier::RAPID_BLINK) {
            buf.content[i].modifier.remove(Modifier::RAPID_BLINK);
            at = None;
        }
    }
    if let Some(at) = at {
        f.set_cursor_position(at);
    }
}

/// Text with the cursor.
pub(super) fn input_line(inp: &crate::input::TextInput, width: usize) -> Line<'static> {
    let text: Vec<char> = inp.chars.clone();
    // scroll so the cursor stays visible
    let start = inp.cursor.saturating_sub(width.saturating_sub(2));
    // a selection: on a lighter ground (typing replaces it); it is the cursor, no bar beside it
    if let Some((a, b)) = inp.selected {
        let part = |r: std::ops::Range<usize>| -> String { text.get(r.start.max(start)..r.end.max(start)).map(|c| c.iter().collect()).unwrap_or_default() };
        return Line::from(vec![
            Span::styled(part(0..a), fg(TEXT)),
            Span::styled(part(a..b), Style::default().fg(TEXT).bg(blend(LAVENDER, BASE, 0.35)).add_modifier(Modifier::RAPID_BLINK)),
            Span::styled(part(b..text.len()), fg(TEXT)),
        ]);
    }
    let mut spans = Vec::new();
    let before: String = text[start..inp.cursor].iter().collect();
    spans.push(Span::styled(before, fg(TEXT)));
    let at = text.get(inp.cursor).map(|c| c.to_string()).unwrap_or_else(|| " ".into());
    spans.push(Span::styled(at, at_cursor(fg(TEXT))));
    let after: String = text.get(inp.cursor + 1..).map(|r| r.iter().collect()).unwrap_or_default();
    spans.push(Span::styled(after, fg(TEXT)));
    Line::from(spans)
}

/// The focused row of the list while it is in view (renaming in a search's results: none).
fn rename_row(app: &App) -> Option<Rect> {
    let l = app.hits.list;
    if app.parked_search.is_some() || app.search().is_some() || app.cursor < app.hits.list_offset {
        return None;
    }
    let dy = (app.cursor - app.hits.list_offset) as u16;
    (dy < l.height && l.width > 8).then(|| Rect { y: l.y + dy, height: 1, ..l })
}

/// Rename in the row: the mark and the icon as in the list, then the name being edited on
/// a lighter ground to the row's end.
fn draw_rename_in_row(f: &mut Frame, row: Rect, input: &crate::input::TextInput, app: &App) {
    let icon = app.focused().map(|e| crate::theme::file_icon(&e.name, e.kind)).unwrap_or("");
    let lead = 1 + icon.width() as u16 + 1;
    f.render_widget(Clear, row);
    let ground = Style::default().bg(SURFACE0);
    f.render_widget(Paragraph::new(Line::from(vec![Span::styled("▌", fg(LAVENDER)), Span::styled(format!("{icon} "), fg(LAVENDER))])), row);
    let edit = Rect { x: row.x + lead.min(row.width), width: row.width.saturating_sub(lead + 1), ..row };
    f.render_widget(Paragraph::new(input_line(input, edit.width.saturating_sub(1) as usize)).style(ground), edit);
}

/// A prompt's keys: the key, its label, a shorter one, and how much it matters (3: it
/// decides what happens, always shown; less: dropped first when there's no room).
fn prompt_keys(kind: InputKind) -> &'static [(&'static str, &'static str, &'static str, u8)] {
    match kind {
        InputKind::Zip => &[("enter", "keep originals", "keep", 3), ("ctrl-t", "trash originals", "trash", 3), ("→", "edit path", "edit", 1), ("tab", "complete", "complete", 0), ("esc", "cancel", "cancel", 3)],
        InputKind::Duplicate => &[("enter", "copy here", "here", 3), ("tab", "copy elsewhere", "elsewhere", 3), ("esc", "cancel", "cancel", 3), ("ctrl-u", "clear", "clear", 0)],
        InputKind::Rename => &[("enter", "rename", "rename", 3), ("esc", "cancel", "cancel", 3), ("↑↓", "rename, then the next", "and next", 2), ("ctrl-u", "clear", "clear", 0)],
        _ => &[("enter", "ok", "ok", 3), ("esc", "cancel", "cancel", 3), ("tab", "complete", "complete", 1), ("ctrl-u", "clear", "clear", 0)],
    }
}

/// The room for keys in the frame of the prompt now open: it spans the list (renaming in
/// its row: no frame, none).
fn prompt_room(app: &App) -> usize {
    match &app.mode {
        Mode::Input { kind: InputKind::Rename, .. } if rename_row(app).is_some() => 0,
        _ => (app.hits.list.width as usize + 2).saturating_sub(6),
    }
}

/// A prompt's keys in `room` columns: the least important dropped first, then the
/// labels shortened; those that decide what happens always stay. (Those shown, as
/// `key label`; those left out, with their full labels, for the footer.)
/// Key hints: the key and its label.
type Hints = Vec<(&'static str, &'static str)>;

fn fit_prompt_keys(kind: InputKind, room: usize) -> (Hints, Hints) {
    let keys = prompt_keys(kind);
    let width = |v: &[(&str, &str)]| v.iter().map(|(k, d)| k.width() + 1 + d.width()).sum::<usize>() + 3 * v.len().saturating_sub(1);
    let mut on: Vec<bool> = vec![true; keys.len()];
    let mut short = false;
    loop {
        let shown: Vec<(&str, &str)> = keys.iter().zip(&on).filter(|(_, o)| **o).map(|(k, _)| (k.0, if short { k.2 } else { k.1 })).collect();
        if width(&shown) <= room || (short && !keys.iter().zip(&on).any(|(k, o)| *o && k.3 < 3)) {
            if room == 0 {
                break;
            }
            let rest = keys.iter().zip(&on).filter(|(_, o)| !**o).map(|(k, _)| (k.0, k.1)).collect();
            return (shown, rest);
        }
        // the least important left (the last of them), unless only the decisive are left:
        // then shorter labels; then (short) the rest too
        match keys.iter().zip(&on).enumerate().filter(|(_, (k, o))| **o && k.3 < 2).min_by_key(|(i, (k, _))| (k.3, usize::MAX - i)) {
            Some((i, _)) => on[i] = false,
            None if !short => short = true,
            None => match keys.iter().zip(&on).enumerate().filter(|(_, (k, o))| **o && k.3 < 3).min_by_key(|(i, (k, _))| (k.3, usize::MAX - i)) {
                Some((i, _)) => on[i] = false,
                None => unreachable!(),
            },
        }
    }
    (Vec::new(), keys.iter().map(|k| (k.0, k.1)).collect())
}

pub(super) fn draw_input(f: &mut Frame, area: Rect, app: &App) {
    let Mode::Input { kind, input, target } = &app.mode else { return };
    let title = match kind {
        InputKind::NewFolder => "New folder (a/b makes nested folders)".to_string(),
        InputKind::GroupFolder => {
            let items = app.count_selection();
            // (the list is narrow while reading)
            let hint = if app.reading { "" } else { ", moved into it (no selection: an empty one)" };
            format!("New folder for the {items} selected{hint}")
        }
        InputKind::JumpFolder => format!("New folder in {}", target.as_ref().map(|p| crate::ui::tilde(p)).unwrap_or_default()),
        InputKind::NewFile => "New file".to_string(),
        InputKind::Rename => format!("Rename {}", target.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        InputKind::GoTo => "Go to (tab completes)".to_string(),
        InputKind::Duplicate => format!("Copy {} as", target.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        InputKind::Zip => format!("Zip {} into one new zip", match app.targets().as_slice() { [p] => p.file_name().unwrap_or_default().to_string_lossy().into_owned(), v => app.count_of(v) }),
        InputKind::BookmarkName => format!("Name the bookmark {} (empty: the folder's name)", target.as_ref().map(|p| crate::ui::tilde(p)).unwrap_or_default()),
    };
    // rename: in the focused row itself, where the name is (the list around it stays)
    if *kind == InputKind::Rename
        && let Some(row) = rename_row(app)
    {
        return draw_rename_in_row(f, row, input, app);
    }
    // others (and rename out of view): docked across the list, at its top or its bottom,
    // whichever is away from the cursor (the focused row stays in view)
    let h = 3.min(area.height);
    let cursor_y = app.hits.list.y + app.cursor.saturating_sub(app.hits.list_offset) as u16;
    let at_bottom = cursor_y < area.y + area.height / 2;
    let r = if at_bottom { Rect { y: area.bottom() - h, height: h, ..area } } else { Rect { height: h, ..area } };
    f.render_widget(Clear, r);
    let mut head = vec![Span::styled(format!(" {title} "), fg(BLUE).bold())];
    // a zip: where it would go, checked as you type (Enter refuses what's said in red or peach)
    if *kind == InputKind::Zip {
        let (note, c) = match app.zip_path(&input.text()) {
            Err(e) => (e, RED),
            Ok(to) => {
                let dir = to.parent().map(Path::to_path_buf).unwrap_or_default();
                if crate::drives::read_only(&dir) {
                    ("read-only: Enter can't write here".to_string(), PEACH)
                } else if let Some(t) = target.as_ref().filter(|t| **t != dir && crate::drives::read_only(t)) {
                    (format!("{} is read-only: here instead", t.file_name().unwrap_or_default().to_string_lossy()), OVERLAY0)
                } else if crate::ops::exists(&to) {
                    (format!("{} exists already", to.file_name().unwrap_or_default().to_string_lossy()), PEACH)
                } else {
                    (String::new(), OVERLAY0)
                }
            }
        };
        if !note.is_empty() {
            head.push(Span::styled(format!("{note} "), fg(c)));
        }
    }
    if *kind == InputKind::Duplicate && target.as_ref().is_some_and(|t| crate::ops::exists(&t.with_file_name(input.text().trim()))) {
        head.push(Span::styled("exists already ", fg(PEACH)));
    }
    let mut block = panel_block(LAVENDER).style(Style::default().bg(MANTLE)).title(Line::from(head));
    // its keys in the lower frame, as many as fit (the rest are in the footer)
    let (keys, _) = fit_prompt_keys(*kind, prompt_room(app));
    if !keys.is_empty() {
        let mut spans = vec![Span::raw(" ")];
        for (i, (k, d)) in keys.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", fg(OVERLAY0)));
            }
            spans.push(Span::styled(k.to_string(), fg(LAVENDER).bold()));
            spans.push(Span::styled(format!(" {d}"), fg(SUBTEXT)));
        }
        spans.push(Span::raw(" "));
        block = block.title_bottom(Line::from(spans).left_aligned());
    }
    let inner = block.inner(r);
    f.render_widget(block, r);
    f.render_widget(Paragraph::new(input_line(input, inner.width as usize)), Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner });
}

/// The colors of the rename dialog: the same in the inputs, the legend and the preview.
pub(super) fn seg_color(seg: crate::rename::Seg) -> Color {
    use crate::rename::Seg;
    match seg {
        Seg::Kept => TEXT,
        Seg::Name => GREEN,
        Seg::Number => SAPPHIRE,
        Seg::Literal => YELLOW,
        Seg::Group => MAUVE,
        Seg::Ext => blend(TEXT, BASE, 0.8),
        Seg::Time => PEACH,
        Seg::Place => TEAL,
    }
}

/// Matched text in the old names (and the Match input).
pub(super) const MATCH_COLOR: Color = PEACH;

/// An input with a color per character, the cursor shown when `cursor` is set.
pub(super) fn colored_input(chars: &[char], styles: &[Style], cursor: Option<usize>, width: usize) -> Line<'static> {
    let at = cursor.unwrap_or(0);
    let start = at.saturating_sub(width.saturating_sub(2));
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (i, c) in chars.iter().enumerate().skip(start) {
        let style = styles.get(i).copied().unwrap_or(fg(TEXT));
        let style = if Some(i) == cursor { at_cursor(style) } else { style };
        spans.push(Span::styled(c.to_string(), style));
    }
    if cursor.is_some_and(|c| c >= chars.len()) {
        spans.push(Span::styled(" ", at_cursor(fg(TEXT))));
    }
    Line::from(spans)
}

/// Pieces of text in `width` columns, cut with "…".
pub(super) fn fit_parts(parts: Vec<(String, Style)>, width: usize) -> Vec<Span<'static>> {
    let total: usize = parts.iter().map(|p| p.0.width()).sum();
    let mut out = Vec::new();
    if total <= width {
        return parts.into_iter().map(|(t, st)| Span::styled(t, st)).collect();
    }
    let mut room = width.saturating_sub(1);
    for (t, st) in parts {
        if room == 0 {
            break;
        }
        let mut piece = String::new();
        for c in t.chars() {
            let w = c.to_string().width();
            if w > room {
                room = 0;
                break;
            }
            room -= w;
            piece.push(c);
        }
        out.push(Span::styled(piece, st));
    }
    out.push(Span::styled("…", fg(OVERLAY0)));
    out
}

/// The footer's keys for what is open now (a mode, a dialog, the list); the command
/// panel shows them first when F1 opens it from a mode.
pub(crate) fn mode_hints(app: &App) -> &'static [(&'static str, &'static str)] {
    let sending = matches!(&app.mode, Mode::History(h) if h.send.as_ref().is_some_and(|s| s.moving)) as u8 + matches!(&app.mode, Mode::History(h) if h.send.is_some()) as u8;
    // (inside a folder gone into digits filter)
    let drilled = matches!(&app.mode, Mode::History(h) if !h.drill.is_empty());
    let jump = if let Mode::History(h) = &app.mode { Some(crate::app::is_typed_path(&h.filter)) } else { None };
    if jump == Some(true) {
        &[(".. ~/ /", "a path"), ("tab", "complete"), ("↑↓", "look"), ("enter", "go"), ("ctrl-→", "other list"), ("esc", "clear")]
    } else if sending == 2 && drilled {
        &[("type", "filter"), ("↑↓", "look"), ("→ ←", "into / out"), ("f7", "new folder"), ("enter", "move here"), ("esc", "cancel")]
    } else if sending == 1 && drilled {
        &[("type", "filter"), ("↑↓", "look"), ("→ ←", "into / out"), ("f7", "new folder"), ("enter", "copy here"), ("esc", "cancel")]
    } else if drilled {
        &[("type", "filter"), ("↑↓", "look"), ("enter", "stay"), ("→ ←", "into / out"), ("ctrl-→", "other list"), ("f7", "new folder"), ("esc", "back")]
    } else if sending == 2 {
        &[("type", "filter"), ("1-9", "move there"), ("↑↓", "look"), ("→ ←", "into / out"), ("f7", "new folder"), ("enter", "move here"), ("esc", "cancel")]
    } else if sending == 1 {
        &[("type", "filter"), ("1-9", "copy there"), ("↑↓", "look"), ("→ ←", "into / out"), ("f7", "new folder"), ("enter", "copy here"), ("esc", "cancel")]
    } else if jump.is_some() {
        &[("type", "filter"), ("1-9", "go"), ("↑↓", "look"), ("enter", "stay"), ("→ ←", "into / out"), ("ctrl-→", "other list"), ("f7", "new folder"), ("ins", "bookmark"), ("alt-1-9", "number"), ("shift-↑↓", "reorder"), ("esc", "back")]
    } else if app.reading && matches!(app.mode, Mode::Normal | Mode::Search(_)) {
        // what Shift+↑↓ do depends on what's shown: scroll text, turn pages, seek in a video
        match app.preview.as_ref().and_then(|p| p.pages.map(|_| crate::theme::kind_of(&p.path.to_string_lossy(), false))) {
            Some(crate::theme::Kind::Video) => &[("↑↓", "other file"), ("shift-↑↓", "seek"), ("enter", "open"), ("F", "full width")],
            Some(_) => &[("↑↓", "other file"), ("shift-↑↓", "turn pages"), ("enter", "open"), ("F", "full width")],
            None if matches!(app.preview.as_ref().map(|p| &p.body), Some(crate::preview::Body::Table(_))) => &[("↑↓", "other file"), ("shift-↑↓", "scroll"), ("→", "into the table"), ("/", "find"), ("F", "full width"), ("V", "raw"), ("enter", "open"), ("f4", "edit"), ("E", "$EDITOR")],
            None if app.preview.as_ref().is_some_and(|p| p.json.is_some()) => &[("↑↓", "other file"), ("shift-↑↓", "scroll"), ("→", "into the tree"), ("/", "find"), ("F", "full width"), ("V", "raw"), ("enter", "open"), ("f4", "edit"), ("E", "$EDITOR")],
            None if app.cfg.external_editor() => &[("↑↓", "other file"), ("shift-↑↓", "scroll"), ("→ E", "$EDITOR"), ("enter", "open"), ("F", "full width"), ("alt-z", "wrap")],
            None => &[("↑↓", "other file"), ("shift-↑↓", "scroll"), ("→", "edit"), ("enter", "open"), ("F", "full width"), ("E", "$EDITOR"), ("alt-z", "wrap")],
        }
    } else if let Mode::Compare(_) = app.mode {
        match &app.mode {
            Mode::Compare(c) if c.files => &[("↑↓ pgup pgdn", "scroll"), ("s", "side by side"), ("w", "wrap"), ("ctrl-x", "swap"), ("F5", "again"), ("esc", "back")],
            Mode::Compare(c) if c.reading => &[("↑↓", "other pair"), ("space", "choose"), ("< >", "direction"), ("shift-↑↓ pgup pgdn", "scroll"), ("s", "side by side"), ("w", "wrap"), ("← esc", "back to the list")],
            Mode::Compare(c) if c.other_half().is_some() => &[("↑↓", "move"), ("tab", "other half"), ("→", "differences"), ("space a", "choose"), ("< >", "direction"), ("c", "sync"), ("f", "filter"), ("[ ]", "one way"), ("b", "content / quick"), ("F5", "again"), ("ctrl-x", "swap"), ("esc", "back")],
            _ => &[("↑↓", "move"), ("→", "differences"), ("space a", "choose"), ("< >", "direction"), ("c", "sync"), ("f", "filter"), ("[ ]", "one way"), ("b", "content / quick"), ("F5", "again"), ("w", "wrap"), ("ctrl-x", "swap"), ("esc", "back")],
        }
    } else if let Mode::Table(s) = &app.mode {
        if s.edit.is_some() {
            &[("enter", "save"), ("esc", "cancel"), ("ctrl-u", "clear")]
        } else if app.cfg.vim_keys() && s.typing {
            &[("type", "filter"), ("enter", "done"), ("esc", "clear")]
        } else if s.head {
            // (on the names: what is done with columns)
            match (app.cfg.vim_keys(), app.mac_keys, s.cols.is_empty()) {
                (true, _, true) => &[("space", "select"), ("H L", "width"), ("s", "sort"), ("c", "copy column"), ("ctrl-c", "copy name"), ("j", "rows"), ("esc", "back")],
                (true, _, false) => &[("space", "select"), ("H L", "width"), ("s", "sort"), ("c", "copy as CSV"), ("j", "rows"), ("esc", "none selected")],
                (_, true, true) => &[("space", "select"), ("shift-←→", "width"), ("S", "sort"), ("C", "copy column"), ("ctrl-c", "copy name"), ("↓", "rows"), ("esc", "back")],
                (_, true, false) => &[("space", "select"), ("shift-←→", "width"), ("S", "sort"), ("C", "copy as CSV"), ("↓", "rows"), ("esc", "none selected")],
                (_, _, true) => &[("space", "select"), ("ctrl-←→", "width"), ("S", "sort"), ("C", "copy column"), ("ctrl-c", "copy name"), ("↓", "rows"), ("esc", "back")],
                (_, _, false) => &[("space", "select"), ("ctrl-←→", "width"), ("S", "sort"), ("C", "copy as CSV"), ("↓", "rows"), ("esc", "none selected")],
            }
        } else if app.cfg.vim_keys() {
            &[("/", "filter"), ("space", "select"), ("s", "sort"), ("a", "avg/sum"), ("H L", "width"), ("f", "full"), ("v", "raw"), ("ctrl-c", "copy"), ("c", "column"), ("esc", "back")]
        } else if app.mac_keys {
            &[("type", "filter"), ("space", "select"), ("S", "sort"), ("A", "avg/sum"), ("shift-←→", "width"), ("F", "full"), ("V", "raw"), ("ctrl-c", "copy"), ("C", "column"), ("esc", "back")]
        } else {
            &[("type", "filter"), ("space", "select"), ("S", "sort"), ("A", "avg/sum"), ("ctrl-←→", "width"), ("F", "full"), ("V", "raw"), ("ctrl-c", "copy"), ("C", "column"), ("esc", "back")]
        }
    } else if matches!(&app.mode, Mode::Tree(t) if t.edit.is_some()) {
        &[("enter", "save"), ("esc", "cancel"), ("ctrl-u", "clear")]
    } else if let Mode::Tree(t) = &app.mode {
        let rows = t.table().is_some();
        match (app.cfg.vim_keys(), rows) {
            _ if !t.hint().is_empty() => &[("↑↓", "matches"), ("enter", "go there"), ("tab", "complete"), ("esc", "all lines")],
            _ if t.found.is_some() => &[("↑↓", "matches"), ("enter", "go there"), ("→ ←", "open / close"), ("esc", "all lines")],
            (true, _) if t.typing => &[("type", "find"), ("enter", "done"), ("esc", "clear")],
            (true, true) => &[("/", "find"), ("enter", "into the table"), ("l h", "open / close"), ("J K", "same level"), ("e c", "all beside"), ("E C", "all below"), ("f", "full"), ("v", "raw"), ("ctrl-c", "copy"), ("y", "copy path"), ("f4", "edit"), ("esc", "back")],
            (true, false) => &[("/", "find"), ("l h", "open / close"), ("J K", "same level"), ("e c", "all beside"), ("E C", "all below"), ("f", "full"), ("v", "raw"), ("ctrl-c", "copy"), ("y", "copy path"), ("f4", "edit"), ("esc", "back")],
            (false, true) => &[("type", "find"), ("enter", "into the table"), ("→ ←", "open / close"), ("shift-↑↓", "same level"), ("L", "whole level"), ("F", "full"), ("V", "raw"), ("ctrl-c", "copy"), ("C", "copy path"), ("f4", "edit"), ("esc", "back")],
            _ if app.mac_keys => &[("type", "find"), ("→ ←", "open / close"), ("shift-→←", "all below"), ("shift-↑↓", "same level"), ("L", "whole level"), ("F", "full"), ("V", "raw"), ("ctrl-c", "copy"), ("C", "copy path"), ("f4", "edit"), ("esc", "back")],
            _ => &[("type", "find"), ("→ ←", "open / close"), ("ctrl-→←", "all below"), ("shift-↑↓", "same level"), ("L", "whole level"), ("F", "full"), ("V", "raw"), ("ctrl-c", "copy"), ("C", "copy path"), ("f4", "edit"), ("esc", "back")],
        }
    } else if let Mode::Edit(_) = app.mode {
        &[("ctrl-s", "save"), ("esc", "done"), ("shift-↑↓ alt-shift-←→ ctrl-l", "select"), ("ctrl-c/x/v", "copy"), ("ctrl-z/y", "undo/redo"), ("ctrl-f", "find"), ("alt-↑↓", "move line"), ("alt-z", "wrap")]
    } else if app.search().is_some_and(|s| s.in_filters) && matches!(app.mode, Mode::Search(_)) {
        &[("↑↓", "move"), ("spc", "tick"), ("bksp", "clear all"), ("tab esc", "back to the name"), (":", "commands")]
    } else if let Mode::Search(_) = app.mode {
        &[("type", "search"), ("tab", "inside files, filters"), ("ctrl-f", "fuzzy"), ("ctrl-r", "regex"), ("ctrl-s", "subfolders"), ("↑↓", "move"), ("enter", "open"), ("spc", "select"), ("esc", "go there"), (":", "commands"), ("bksp", "back")]
    } else if let Mode::MultiRename(_) = app.mode {
        &[("enter", "rename"), ("tab ↑↓", "field"), ("ctrl-↑↓", "earlier"), ("spc", "leave out (in the names)"), ("pgup pgdn", "scroll"), ("alt-i", "case"), ("alt-r", "regex"), ("ctrl-e", "$EDITOR"), ("esc", "cancel")]
    } else if let Mode::Command = app.mode {
        if app.cmd.running() {
            &[("ctrl-c", "stop"), ("pgup pgdn", "scroll"), ("alt-z", "wrap"), ("alt-enter", "in the terminal"), ("esc", "back to the list")]
        } else if matches!(&app.mode_parked, Some((m, _)) if matches!(**m, Mode::Search(_))) {
            // opened from the search: Esc goes back to it
            &[("enter", "run"), ("tab", "complete"), ("↑↓", "choose"), ("esc", "back to the search")]
        } else if app.cmd_list_shown() && (app.cmd.listing || !app.cmd_matches().is_empty()) {
            &[("enter", "run"), ("tab", "complete"), ("↑↓", "choose"), ("!", "shell command"), ("esc", "back to the list")]
        } else if app.cmd_list_shown() {
            &[("enter", "run"), ("↑↓", "history"), ("!", "shell command"), ("esc", "back to the list")]
        } else {
            &[("enter", "run here"), ("alt-enter", "in the terminal"), ("↑↓", "history"), ("pgup pgdn", "scroll"), ("alt-z", "wrap"), ("esc", "back to the list")]
        }
    } else if let Mode::Input { kind: InputKind::Rename, .. } = app.mode {
        &[("enter", "rename"), ("↑↓", "rename, then the next"), ("esc", "cancel"), ("ctrl-u", "clear")]
    } else if let Mode::Input { kind: InputKind::Duplicate, .. } = app.mode {
        &[("enter", "copy here"), ("tab", "copy elsewhere"), ("esc", "cancel"), ("ctrl-u", "clear")]
    } else if let Mode::Input { kind: InputKind::Zip, .. } = app.mode {
        &[("enter", "keep originals"), ("ctrl-t", "trash originals"), ("→", "edit path"), ("tab", "complete"), ("esc", "cancel")]
    } else if let Mode::Input { .. } = app.mode {
        &[("enter", "ok"), ("esc", "cancel"), ("tab", "complete"), ("ctrl-u", "clear")]
    } else if let Mode::Icons = app.mode {
        &[("y/enter", "they show"), ("e", "emoji"), ("p", "plain"), ("s", "set up"), ("esc", "leave it")]
    } else if let Mode::Setup(s) = &app.mode {
        if s.font_page {
            &[("enter", "do the icons show?"), ("←", "back"), ("esc", "close")]
        } else if s.command().is_some() {
            &[("enter", "install"), ("f", "set the font"), ("esc", "close")]
        } else {
            &[("enter", "set the font"), ("esc", "close")]
        }
    } else if let Mode::KeepOrTrash { .. } = app.mode {
        &[("enter", "keep"), ("t", "trash"), ("esc", "cancel")]
    } else if let Mode::KeepFolders { .. } = app.mode {
        &[("f", "keep their folders"), ("enter", "all into one folder"), ("esc", "cancel")]
    } else if let Mode::Names { request, .. } = &app.mode {
        if matches!(request, crate::ops::Request::Move { .. }) { &[("l", "collect"), ("esc", "cancel")] } else { &[("s", "skip"), ("r", "replace with _"), ("l", "collect"), ("esc", "cancel")] }
    } else if let Mode::Conflict { request, .. } = &app.mode {
        if crate::app::clash_sides(request).is_some() { &[("o/enter", "overwrite"), ("k", "keep both"), ("s", "sync"), ("esc", "cancel")] } else { &[("o/enter", "overwrite"), ("k", "keep both"), ("esc", "cancel")] }
    } else if app.filtering {
        &[("type", "filter"), ("↑↓", "matches"), ("enter →", "open"), ("esc", "clear"), ("bksp", "delete")]
    } else if !app.filter.is_empty() {
        &[("type", "filter"), ("↑↓", "matches"), ("enter", "open"), ("spc", "select"), ("esc", "clear filter")]
    // the list: a few hints for the moment, the rest is in the command panel (`:`)
    } else if app.collection.is_some() && app.selection_here() {
        // in the collection, its rows selected: out of it, or to the trash
        &[("X", "uncollect"), ("tab", "two panels"), ("D", "trash"), ("esc", "clear selection"), (":", "commands")]
    } else if app.selection_here() {
        // everything selected is here: two panels to move it elsewhere
        &[("tab", "two panels"), ("D", "trash"), ("alt-c", "collect"), ("esc", "clear selection"), (":", "commands")]
    } else if app.collection.is_some() && !app.selection.is_empty() {
        // (into a collection nothing moves: the paths are added)
        &[("C", "add here"), ("esc", "clear selection"), (":", "commands")]
    } else if !app.selection.is_empty() {
        &[("M", "move here"), ("C", "copy here"), ("esc", "clear selection"), (":", "commands")]
    } else if app.collection.is_some() {
        match app.group_at(app.cursor) {
            Some(g) if app.is_collapsed(g) => &[("spc", "select its files"), ("→", "open"), ("X", "uncollect"), ("esc", "leave"), (":", "commands")],
            Some(_) => &[("spc", "select its files"), ("←", "collapse"), ("X", "uncollect"), ("esc", "leave"), (":", "commands")],
            None => &[("type", "filter"), ("X", "uncollect"), ("esc", "leave"), ("`", "go to"), ("tab", "two panels"), (":", "commands")],
        }
    } else {
        &[("type", "filter"), ("→", "enter/read"), ("`", "go to"), ("space", "select"), ("C", "copy as…"), ("M", "move to…"), ("R", "rename"), ("D", "trash"), ("N", "new folder"), ("tab", "two panels"), (":", "commands")]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_progress_bar_fills_dot_by_dot_and_the_next_one_blinks() {
        let bar = |share: f64, on: bool| progress_bar(share, None, 2, on, BASE).iter().map(|s| s.content.to_string()).collect::<String>();
        assert_eq!((bar(0.0, true), bar(0.0, false)), ("⡀⣀".into(), "\u{2800}⣀".into()));
        // 16 dots: up the left column, then up the right one
        assert_eq!([1, 3, 4, 7, 8, 15].map(|n| bar(n as f64 / 16.0, false)), ["⡀⣀", "⡆⣀", "⡇⣀", "⣷⣀", "⣿\u{2800}", "⣿⣷"]);
        assert_eq!(bar(3.0 / 16.0, true), "⡇⣀");
        assert_eq!((bar(1.0, true), bar(1.0, false)), ("⣿⣿".into(), "⣿⣿".into()), "done: nothing blinks");
        assert_eq!(bar(2.0, true), "⣿⣿");
        // a large file: the bottom row is its own, the three above are the whole
        let two = |share: f64, file: f64, on: bool| progress_bar(share, Some(file), 4, on, BASE).iter().map(|s| s.content.to_string()).collect::<String>();
        assert_eq!(two(0.75, 0.25, false), "⣿⠿⠿⣀");
        assert_eq!(two(0.75, 0.25, true), "⣿⡿⠿⣀", "the file's next dot blinks");
        assert_eq!(two(0.25, 1.0, true), "⣿⣀⣀⣀", "(lit, further than the whole)");
    }

    #[test]
    fn arrows_are_icons_where_there_are_icons() {
        assert_eq!(arrows("shift-↑↓ pgup", IconStyle::Nerd), "shift-\u{f005d} \u{f0045} pgup");
        assert_eq!(arrows("→ ←", IconStyle::Nerd), "\u{f0054} \u{f004d}");
        assert_eq!(arrows("↑↓", IconStyle::Ascii), "↑↓");
    }

    #[test]
    fn hints_that_name_one_key_can_be_clicked() {
        use ratatui::crossterm::event::{KeyCode::*, KeyModifiers as M};
        let key = |l: &str| hint_key(l).map(|k| (k.code, k.modifiers));
        for (l, k) in [("o/enter", Char('o')), ("y/enter", Char('y')), ("← esc", Left), ("tab esc", Tab), ("space a", Char(' ')), ("spc", Char(' ')), ("bksp", Backspace), ("h ←", Char('h')), ("→ E", Right), (":", Char(':')), ("F5", F(5)), ("enter →", Enter)] {
            assert_eq!(key(l), Some((k, M::NONE)), "{l}");
        }
        assert_eq!(key("D"), Some((Char('D'), M::SHIFT)));
        assert_eq!(key("ctrl-→"), Some((Right, M::CONTROL)));
        assert_eq!(key("alt-z"), Some((Char('z'), M::ALT)));
        for l in ["type", "↑↓", "→ ←", "1-9", "alt-1-9", "shift-↑↓", "< >", "[ ]", "jk", "pgup pgdn", "ctrl-c/x/v", "tab ↑↓", ".. ~/ /", "alt-↑↓", "shift-↑↓ pgup pgdn"] {
            assert_eq!(key(l), None, "{l}: several things");
        }
    }

    #[test]
    fn speeds_are_short() {
        let v = [0, 840_000, 999_999, 3_240_000, 99_940_000, 99_960_000, 117_400_000, 999_999_999, 1_200_000_000].map(speed_text);
        assert_eq!(v, ["~0kB/s", "~840kB/s", "~999kB/s", "~3.2MB/s", "~99.9MB/s", "~100MB/s", "~117MB/s", "~999MB/s", "~1.2GB/s"]);
        assert!(v.iter().all(|s| s.width() <= 9));
    }
}
