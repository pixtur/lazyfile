//! CSV and TSV files as a table, for the preview.
//!
//! The file stays in memory as it is, with only the start of each row noted; cells are split
//! for the rows shown. So a big file costs little more than its size.
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::borrow::Cow;
use std::path::Path;
use std::sync::{Arc, Mutex};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::theme;

/// Rows that decide how wide the columns are: so many from the start, and as many spread
/// over the rest.
const SAMPLE: usize = 1000;
/// Between two columns.
pub const GAP: usize = 2;
/// A column isn't made narrower than this to fit all of them (unless its cells are).
const NARROW: usize = 10;
/// ... and when they don't fit even so, as wide as this.
const ROOMY: usize = 16;
/// The separators looked for, the likeliest first.
const SEPARATORS: [u8; 4] = *b",;\t|";

/// A file shown as a table, by its name.
pub fn is_table(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["csv", "tsv"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// How wide a column is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    /// Cut when there isn't room for all columns.
    Fitting,
    /// As wide as its cells.
    Full,
    /// Only a mark.
    Closed,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Type {
    Number,
    Date,
    Text,
    /// Nothing in any row.
    Empty,
}

impl Type {
    fn name(self) -> &'static str {
        match self {
            Type::Number => "num",
            Type::Date => "date",
            Type::Text => "text",
            Type::Empty => "empty",
        }
    }
}

#[derive(Debug)]
pub struct Column {
    pub name: String,
    pub kind: Type,
    pub empty: usize,
    /// As wide as its widest cell (of the sample), its name or its type.
    width: usize,
}

impl Column {
    /// Its type, and how many cells are empty.
    fn about(&self) -> String {
        match self.empty {
            0 => self.kind.name().into(),
            _ if self.kind == Type::Empty => self.kind.name().into(),
            n => format!("{}, {n} empty", self.kind.name()),
        }
    }
}

#[derive(Clone, Copy)]
struct Row {
    /// Where it starts in the text.
    start: u32,
    /// Its line in the file (a quoted cell may hold line breaks).
    line: u32,
}

/// What was looked for last, and the rows with it.
type Found = Option<(String, Arc<Vec<usize>>)>;

pub struct Table {
    text: String,
    sep: u8,
    rows: Vec<Row>,
    pub columns: Vec<Column>,
    /// The first row has the names of the columns.
    pub header: bool,
    /// Rows with more or fewer cells than the first, and the line of the first such one.
    uneven: Option<(usize, usize)>,
    encoding: Option<&'static str>,
    /// Asked for with every frame.
    found: Mutex<Found>,
}

impl Table {
    /// The file's bytes as a table. None: not text. Err: why it isn't a table.
    pub fn read(bytes: Vec<u8>, path: &Path) -> Option<Result<Table, String>> {
        let (text, encoding) = decode(bytes)?;
        Some(Table::parse(text, encoding, path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv"))))
    }

    fn parse(text: String, encoding: Option<&'static str>, tabs: bool) -> Result<Table, String> {
        // Excel's own hint, a first line that only says "sep=;"
        let first = text.lines().next().unwrap_or("");
        let hint = first.strip_prefix("sep=").filter(|s| s.len() == 1).map(|s| s.as_bytes()[0]);
        let sep = hint.unwrap_or_else(|| if tabs { b'\t' } else { separator(&text) });
        let mut rows = split(&text, sep).map_err(|line| format!("a quote opened in line {line} is never closed"))?;
        if hint.is_some() {
            rows.remove(0);
        }
        if rows.is_empty() {
            return Err("no rows".into());
        }
        let mut t = Table { text, sep, rows, columns: Vec::new(), header: true, uneven: None, encoding, found: Mutex::new(None) };
        t.look();
        Ok(t)
    }

    /// Goes through all rows once: the header, the columns' types, empty cells and widths.
    fn look(&mut self) {
        let first: Vec<String> = self.cells(0).iter().map(|c| c.trim().to_string()).collect();
        self.header = self.has_header(&first);
        let from = usize::from(self.header);
        let n = self.rows.len() - from;
        // (number, date: still possible; any cell filled)
        let mut seen: Vec<(bool, bool, usize)> = Vec::new();
        let mut widths: Vec<usize> = Vec::new();
        let (mut uneven, mut uneven_at) = (0, 0);
        let every = (n / SAMPLE).max(1);
        for i in 0..n {
            let sampled = i < SAMPLE || i.is_multiple_of(every);
            let mut count = 0;
            for (c, cell) in Cells::new(self.row_text(from + i), self.sep).enumerate() {
                count += 1;
                if c >= seen.len() {
                    seen.push((true, true, 0));
                    widths.push(0);
                }
                let s = cell.trim();
                if s.is_empty() {
                    continue;
                }
                seen[c].2 += 1;
                if (seen[c].0 || seen[c].1) && !is_missing(s) {
                    let date = is_date(s);
                    seen[c].0 &= !date && is_number(s);
                    seen[c].1 &= date;
                }
                if sampled {
                    widths[c] = widths[c].max(shown(s).width());
                }
            }
            if count != first.len() {
                uneven += 1;
                if uneven == 1 {
                    uneven_at = self.rows[from + i].line as usize + 1;
                }
            }
        }
        self.uneven = (uneven > 0).then_some((uneven, uneven_at));
        let cols = seen.len().max(first.len());
        self.columns = (0..cols)
            .map(|c| {
                let (number, date, filled) = seen.get(c).copied().unwrap_or((true, true, 0));
                let name = first.get(c).filter(|n| self.header && !n.is_empty()).map_or_else(|| (c + 1).to_string(), |n| shown(n).into_owned());
                let kind = match (filled, number, date) {
                    (0, ..) => Type::Empty,
                    (_, true, false) => Type::Number,
                    (_, false, true) => Type::Date,
                    _ => Type::Text,
                };
                Column { width: widths.get(c).copied().unwrap_or(0).max(name.width()).max(kind.name().len()), name, kind, empty: n - filled }
            })
            .collect();
    }

    /// The first row names the columns, unless a number or date in it stands above more of
    /// its kind. (Years above numbers, beside names, are names: a table by year.)
    fn has_header(&self, first: &[String]) -> bool {
        let below: Vec<Vec<Cow<str>>> = (1..self.rows.len().min(50)).map(|r| self.cells(r)).collect();
        let year = |s: &str| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) && (s.starts_with("19") || s.starts_with("20"));
        let kind = |s: &str| if is_date(s) { Type::Date } else if is_number(s) { Type::Number } else { Type::Text };
        let typed: Vec<(usize, &String)> = first.iter().enumerate().filter(|(_, s)| !s.is_empty() && kind(s) != Type::Text).collect();
        if typed.len() > 1 && typed.iter().all(|(_, s)| year(s)) && typed.windows(2).all(|w| w[0].1 != w[1].1) && typed.len() < first.len() {
            return true;
        }
        !typed.iter().any(|(c, s)| below.is_empty() || below.iter().any(|r| r.get(*c).is_some_and(|x| kind(x.trim()) == kind(s))))
    }

    /// How many rows there are, without the header.
    pub fn len(&self) -> usize {
        self.rows.len() - usize::from(self.header)
    }

    /// What it takes in memory.
    pub fn weight(&self) -> usize {
        self.text.len() + self.rows.len() * std::mem::size_of::<Row>()
    }

    fn row_text(&self, r: usize) -> &str {
        let end = self.rows.get(r + 1).map_or(self.text.len(), |n| n.start as usize);
        self.text[self.rows[r].start as usize..end].trim_end_matches(['\n', '\r'])
    }

    fn cells(&self, r: usize) -> Vec<Cow<'_, str>> {
        Cells::new(self.row_text(r), self.sep).collect()
    }

    /// The source line (0-based) row `n` starts at, and back.
    pub fn line_of(&self, n: usize) -> usize {
        self.rows.get(n + usize::from(self.header)).or(self.rows.last()).map_or(0, |r| r.line as usize)
    }

    pub fn row_at(&self, line: usize) -> usize {
        self.rows.partition_point(|r| r.line as usize <= line).saturating_sub(1 + usize::from(self.header))
    }

    /// The rows with `q` in them (any case).
    pub fn find(&self, q: &str) -> Arc<Vec<usize>> {
        let Ok(mut found) = self.found.lock() else { return Default::default() };
        if let Some((_, rows)) = found.as_ref().filter(|(last, _)| last == q) {
            return rows.clone();
        }
        let mut rows = Vec::new();
        if let Ok(re) = regex::RegexBuilder::new(&regex::escape(q)).case_insensitive(true).build() {
            let from = usize::from(self.header);
            let mut at = self.rows.get(from).map_or(self.text.len(), |r| r.start as usize);
            while let Some(m) = re.find_at(&self.text, at) {
                let r = self.rows.partition_point(|r| r.start as usize <= m.start()) - 1;
                rows.push(r - from);
                // (one is enough: on with the next row)
                let Some(next) = self.rows.get(r + 1) else { break };
                at = next.start as usize;
            }
        }
        let rows = Arc::new(rows);
        *found = Some((q.to_string(), rows.clone()));
        rows
    }

    pub fn facts(&self) -> Vec<(String, String)> {
        let many = |n: usize, one: &str| format!("{} {one}{}", crate::ui::group_digits(n as u64), if n == 1 { "" } else { "s" });
        let mut facts = vec![("Table".to_string(), format!("{} × {}", many(self.len(), "row"), many(self.columns.len(), "column")))];
        let sep = match self.sep {
            b',' => "comma",
            b';' => "semicolon",
            b'\t' => "tab",
            b'|' => "bar",
            _ => "its own",
        };
        facts.push(("Separator".into(), sep.into()));
        if !self.header {
            facts.push(("Header".into(), "none, columns numbered".into()));
        }
        if let Some(e) = self.encoding {
            facts.push(("Encoding".into(), e.into()));
        }
        if let Some((n, line)) = self.uneven {
            facts.push(("Uneven".into(), format!("{} too long or short, first in line {line}", many(n, "row"))));
        }
        facts
    }

    /// The columns that fit in `width`, each with its width: as wide as they need to be, the
    /// widest cut first; when they don't all fit even so, the first ones.
    pub fn layout(&self, width: usize) -> Vec<(usize, usize)> {
        self.layout_from(0, width, &[])
    }

    /// The same from column `left` on; `shapes`: what was made wider or closed by hand.
    pub fn layout_from(&self, left: usize, width: usize, shapes: &[Shape]) -> Vec<(usize, usize)> {
        let all = self.columns.len();
        let wide = |c: usize, cap: usize| match shapes.get(c) {
            Some(Shape::Closed) => 1,
            Some(Shape::Full) => self.columns[c].width,
            _ => self.columns[c].width.min(cap),
        };
        let needs = |cap: usize| (0..all).map(|c| wide(c, cap)).sum::<usize>() + GAP * all.saturating_sub(1);
        let (mut lo, mut hi) = (NARROW, self.columns.iter().map(|c| c.width).max().unwrap_or(0).max(NARROW));
        let fits = needs(NARROW) <= width;
        if fits {
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                if needs(mid) <= width { lo = mid } else { hi = mid - 1 }
            }
        } else {
            lo = ROOMY;
        }
        let mut out = Vec::new();
        let mut x = 0;
        for c in left..all {
            let w = wide(c, lo);
            // (room for how many are left out)
            let rest = all - c - 1;
            let more = if rest > 0 && !fits { GAP + more_label(rest).width() } else { 0 };
            if x + w + more > width && !out.is_empty() {
                break;
            }
            out.push((c, w.min(width.saturating_sub(more)).max(1)));
            x += w + GAP;
        }
        // room left over: for how many cells are empty
        if out.len() == all {
            let mut spare = (width + GAP).saturating_sub(x);
            for (c, w) in out.iter_mut().filter(|(c, _)| shapes.get(*c) != Some(&Shape::Closed)) {
                let more = self.columns[*c].about().width().saturating_sub(*w);
                if more <= spare {
                    *w += more;
                    spare -= more;
                }
            }
        }
        out
    }

    /// The first column to show so that `col` is on screen, moving as little as possible.
    pub fn left_for(&self, left: usize, col: usize, width: usize, shapes: &[Shape]) -> usize {
        // (all of them fit: from the first)
        if self.layout_from(0, width, shapes).len() == self.columns.len() {
            return 0;
        }
        (left.min(col)..=col).find(|&l| self.layout_from(l, width, shapes).last().is_some_and(|x| x.0 >= col)).unwrap_or(col)
    }

    /// One cell as it is in the file, without the spaces around it.
    pub fn cell(&self, n: usize, col: usize) -> String {
        Cells::new(self.row_text(n + usize::from(self.header)), self.sep).nth(col).map_or(String::new(), |c| c.trim().to_string())
    }

    /// All rows by a column: numbers and dates by value, text as names are sorted; empty
    /// cells last either way. None: as in the file.
    pub fn order(&self, by: Option<(usize, bool)>) -> Vec<u32> {
        let n = self.len() as u32;
        let Some((col, down)) = by else { return (0..n).collect() };
        let mut filled: Vec<(u32, String)> = (0..n).map(|r| (r, self.cell(r as usize, col))).collect();
        let empty: Vec<u32> = filled.extract_if(.., |(_, s)| s.is_empty()).map(|x| x.0).collect();
        let turned = |o: std::cmp::Ordering| if down { o.reverse() } else { o };
        let mut rows: Vec<u32> = match self.columns[col].kind {
            Type::Number => {
                let comma = self.decimal_comma(&filled);
                // (what stands for "no value" after the numbers)
                let mut v: Vec<(Option<f64>, u32)> = filled.iter().map(|(r, s)| (number(s, comma), *r)).collect();
                v.sort_by(|a, b| match (a.0, b.0) {
                    (Some(x), Some(y)) => turned(x.total_cmp(&y)),
                    (x, y) => y.is_some().cmp(&x.is_some()),
                });
                v.into_iter().map(|x| x.1).collect()
            }
            Type::Date => {
                let day_first = !filled.iter().any(|(_, s)| s.contains('/')) || filled.iter().any(|(_, s)| s.split('/').next().and_then(|d| d.parse::<u32>().ok()).is_some_and(|d| d > 12));
                let mut v: Vec<_> = filled.iter().map(|(r, s)| (date(s, day_first), *r)).collect();
                v.sort_by(|a, b| match (&a.0, &b.0) {
                    (Some(x), Some(y)) => turned(x.cmp(y)),
                    (x, y) => y.is_some().cmp(&x.is_some()),
                });
                v.into_iter().map(|x| x.1).collect()
            }
            _ => {
                filled.sort_by(|a, b| turned(crate::listing::natural_cmp(&a.1, &b.1)));
                filled.into_iter().map(|x| x.0).collect()
            }
        };
        rows.extend(empty);
        rows
    }

    /// Whether the numbers of a column have a decimal comma: one in a place where it can't
    /// group thousands; can't be told: as the separator says (`;` where the comma is taken).
    fn decimal_comma(&self, cells: &[(u32, String)]) -> bool {
        for (_, s) in cells {
            match (s.rfind('.'), s.rfind(',')) {
                (Some(p), Some(c)) => return c > p,
                (Some(p), None) if s.matches('.').count() > 1 => return p > 0,
                (None, Some(_)) if s.matches(',').count() > 1 => return false,
                (Some(p), None) if s[p + 1..].bytes().take_while(u8::is_ascii_digit).count() != 3 => return false,
                (None, Some(c)) if s[c + 1..].bytes().take_while(u8::is_ascii_digit).count() != 3 => return true,
                _ => {}
            }
        }
        self.sep == b';' && cells.iter().any(|(_, s)| s.contains(','))
    }

    /// Of `order`, the rows that have all `words` (any case).
    pub fn matching(&self, words: &[String], order: &[u32]) -> Vec<u32> {
        let mut hits = vec![0usize; self.len()];
        for w in words {
            self.find(w).iter().for_each(|&r| hits[r] += 1);
        }
        order.iter().copied().filter(|&r| hits[r as usize] == words.len()).collect()
    }

    /// The names of the columns, and below each its type and how many cells are empty.
    pub fn head(&self, layout: &[(usize, usize)], width: usize) -> [Line<'static>; 2] {
        let name = Style::default().fg(theme::LAVENDER).add_modifier(Modifier::BOLD);
        let faint = Style::default().fg(theme::OVERLAY0);
        let (mut names, mut kinds) = (Vec::new(), Vec::new());
        let mut x = 0;
        for &(c, w) in layout {
            let col = &self.columns[c];
            let right = col.kind == Type::Number;
            let kind = Some(col.about()).filter(|k| k.width() <= w).unwrap_or_else(|| col.kind.name().into());
            names.push(Span::styled(fit(&col.name, w, right), name));
            kinds.push(Span::styled(fit(&kind, w, right), faint));
            names.push(Span::raw(" ".repeat(GAP)));
            kinds.push(Span::raw(" ".repeat(GAP)));
            x += w + GAP;
        }
        let rest = self.columns.len() - layout.last().map_or(0, |l| l.0 + 1);
        if rest > 0 {
            let label = more_label(rest);
            names.push(Span::styled(format!("{}{label}", " ".repeat(width.saturating_sub(x + label.width()))), faint));
        }
        [Line::from(names), Line::from(kinds)]
    }

    /// Row `n` as shown.
    pub fn line(&self, n: usize, layout: &[(usize, usize)]) -> Line<'static> {
        let cells = self.cells(n + usize::from(self.header));
        let mut spans = Vec::with_capacity(layout.len() * 2);
        for &(c, w) in layout {
            let col = &self.columns[c];
            let s = cells.get(c).map_or("", |s| s.trim());
            let color = if col.kind == Type::Number { theme::TEXT } else { theme::SUBTEXT };
            spans.push(Span::styled(fit(&shown(s), w, col.kind == Type::Number), Style::default().fg(color)));
            spans.push(Span::raw(" ".repeat(GAP)));
        }
        spans.pop();
        Line::from(spans)
    }
}

/// So many columns don't fit.
fn more_label(n: usize) -> String {
    format!("+{n} ›")
}

/// A cell on one line: no line breaks, tabs or other control characters.
pub fn shown(s: &str) -> Cow<'_, str> {
    if s.chars().any(char::is_control) { Cow::Owned(s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()) } else { Cow::Borrowed(s) }
}

/// `s` cut with `…` or padded to `w` columns.
fn fit(s: &str, w: usize, right: bool) -> String {
    let have = s.width();
    if have <= w {
        let pad = " ".repeat(w - have);
        return if right { pad + s } else { s.to_string() + &pad };
    }
    let (mut out, mut x) = (String::new(), 0);
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if x + cw + 1 > w {
            break;
        }
        out.push(c);
        x += cw;
    }
    out.push('…');
    out + &" ".repeat(w.saturating_sub(x + 1))
}

/// The cells of one row, quotes removed.
struct Cells<'a> {
    rest: Option<&'a str>,
    sep: u8,
}

impl<'a> Cells<'a> {
    fn new(row: &'a str, sep: u8) -> Self {
        Cells { rest: Some(row), sep }
    }
}

impl<'a> Iterator for Cells<'a> {
    type Item = Cow<'a, str>;
    fn next(&mut self) -> Option<Self::Item> {
        let s = self.rest?;
        let b = s.as_bytes();
        // (the closing quote, when it starts with one)
        let close = if b.first() == Some(&b'"') { closing(b, 1) } else { None };
        let from = close.map_or(0, |c| c + 1);
        let end = b[from..].iter().position(|&x| x == self.sep).map(|i| from + i);
        self.rest = end.map(|e| &s[e + 1..]);
        let cell = &s[..end.unwrap_or(s.len())];
        Some(match close {
            None => Cow::Borrowed(cell),
            Some(c) => {
                let (inner, after) = (&cell[1..c], &cell[c + 1..]);
                if inner.contains("\"\"") || !after.is_empty() { Cow::Owned(inner.replace("\"\"", "\"") + after) } else { Cow::Borrowed(inner) }
            }
        })
    }
}

/// Where the quote closes that was opened before `at` (a doubled one is part of the text).
fn closing(b: &[u8], mut at: usize) -> Option<usize> {
    loop {
        at += b.get(at..)?.iter().position(|&x| x == b'"')?;
        if b.get(at + 1) != Some(&b'"') {
            return Some(at);
        }
        at += 2;
    }
}

/// Where the rows start; empty lines aren't rows. Err: the line (1-based) of a quote that is
/// never closed.
fn split(text: &str, sep: u8) -> Result<Vec<Row>, usize> {
    let b = text.as_bytes();
    let mut rows = Vec::new();
    let (mut at, mut line) = (0, 0);
    while at < b.len() {
        let (start, first) = (at, line);
        loop {
            if b.get(at) == Some(&b'"') {
                let end = closing(b, at + 1).ok_or(line + 1)?;
                line += b[at..end].iter().filter(|&&x| x == b'\n').count();
                at = end + 1;
            }
            match b[at..].iter().position(|&x| x == sep || x == b'\n') {
                Some(i) => at += i + 1,
                None => {
                    at = b.len();
                    break;
                }
            }
            if b[at - 1] == b'\n' {
                line += 1;
                break;
            }
        }
        if !text[start..at].trim_matches(['\r', '\n']).is_empty() {
            rows.push(Row { start: start as u32, line: first as u32 });
        }
    }
    Ok(rows)
}

/// The separator that cuts the first rows into the same number of cells most often (more
/// than one), and of those the one with the most cells.
fn separator(text: &str) -> u8 {
    let mut end = text.len().min(64 * 1024);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let sample = &text[..end];
    let mut best = (0.0, 0, b',');
    for sep in SEPARATORS {
        // (a quote cut off by the sample's end: the rows before it)
        let mut counts: Vec<usize> = Vec::new();
        let rows = split(sample, sep).unwrap_or_default();
        for (i, r) in rows.iter().enumerate().take(100) {
            let to = rows.get(i + 1).map_or(sample.len(), |n| n.start as usize);
            counts.push(Cells::new(&sample[r.start as usize..to], sep).count());
        }
        if rows.is_empty() {
            counts = sample.lines().take(100).map(|l| l.bytes().filter(|&b| b == sep).count() + 1).collect();
        }
        let usual = counts.iter().copied().max_by_key(|n| (counts.iter().filter(|m| *m == n).count(), *n)).unwrap_or(1);
        if usual < 2 {
            continue;
        }
        let share = counts.iter().filter(|n| **n == usual).count() as f64 / counts.len() as f64;
        if (share, usual) > (best.0, best.1) {
            best = (share, usual, sep);
        }
    }
    best.2
}

/// Text from bytes: UTF-8, UTF-16 with its mark (Excel's "Unicode text"), else Windows-1252
/// (Excel's plain CSV). None: not text.
fn decode(bytes: Vec<u8>) -> Option<(String, Option<&'static str>)> {
    let wide = |b: &[u8], of: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].as_chunks().0.iter().map(|p| of(*p)).collect::<Vec<u16>>());
    if bytes.starts_with(&[0xff, 0xfe]) {
        return Some((wide(&bytes, u16::from_le_bytes), Some("UTF-16")));
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        return Some((wide(&bytes, u16::from_be_bytes), Some("UTF-16")));
    }
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    match String::from_utf8(bytes) {
        Ok(mut s) => {
            if s.starts_with('\u{feff}') {
                s.drain(..3);
            }
            Some((s, None))
        }
        Err(e) => {
            // 0x80 to 0x9f, where it differs from Latin-1
            const HIGH: [char; 32] = [
                '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
            ];
            let s = e.as_bytes().iter().map(|&b| if (0x80..0xa0).contains(&b) { HIGH[b as usize - 0x80] } else { b as char }).collect();
            Some((s, Some("Windows-1252")))
        }
    }
}

/// Written for "no value": says nothing about a column's type.
fn is_missing(s: &str) -> bool {
    ["-", "na", "n/a", "nan", "null", "none"].iter().any(|m| s.eq_ignore_ascii_case(m))
}

/// 12, -1.5, 1,234.50, 1.234,50, 1 234, 2e-3, 12 %
fn is_number(s: &str) -> bool {
    let s = s.strip_suffix('%').map_or(s, str::trim_end);
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (s, exp) = s.split_once(['e', 'E']).map_or((s, None), |(a, b)| (a, Some(b)));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if exp.is_some_and(|e| !digits(e.strip_prefix(['+', '-']).unwrap_or(e))) {
        return false;
    }
    // the last point or comma may start the decimals, the others group thousands
    let plain = |s: &str| {
        let mut parts = s.split([',', '.', ' ', '\'', '\u{a0}', '\u{202f}']);
        let first = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        digits(first) && (rest.is_empty() || first.len() <= 3 && rest.iter().all(|p| p.len() == 3 && digits(p)))
    };
    match s.rfind(['.', ',']) {
        Some(i) => plain(s) || (!s[..i].contains(&s[i..=i]) && digits(&s[i + 1..]) && (i == 0 || plain(&s[..i]))),
        None => plain(s),
    }
}

/// What [`is_number`] takes, as a number.
fn number(s: &str, comma: bool) -> Option<f64> {
    if !is_number(s) {
        return None;
    }
    let point = if comma { ',' } else { '.' };
    s.chars().filter(|c| c.is_ascii_digit() || "+-eE".contains(*c) || *c == point).map(|c| if c == ',' { '.' } else { c }).collect::<String>().parse().ok()
}

/// What [`is_date`] takes, to compare: year, month, day, the time (9:05 as 09:05).
fn date(s: &str, day_first: bool) -> Option<(u32, u32, u32, String)> {
    if !is_date(s) {
        return None;
    }
    let (day, time) = s.split_once(['T', ' ']).unwrap_or((s, ""));
    let parts: Vec<u32> = day.split(['-', '.', '/']).filter_map(|p| p.parse().ok()).collect();
    let time = if time.find(':') == Some(1) { format!("0{time}") } else { time.to_string() };
    let [a, b, c] = parts[..] else { return None };
    let short = |y: u32| if y < 70 { 2000 + y } else if y < 100 { 1900 + y } else { y };
    Some(if a > 31 {
        (a, b, c, time)
    } else if day_first {
        (short(c), b, a, time)
    } else {
        (short(c), a, b, time)
    })
}

/// 2026-12-31, 31.12.2026, 12/31/2026, alone or followed by a time.
fn is_date(s: &str) -> bool {
    let day = s.split(['T', ' ']).next().unwrap_or("");
    let rest = &s[day.len()..];
    let Some(mark) = day.chars().find(|c| !c.is_ascii_digit()).filter(|c| "-./".contains(*c)) else { return false };
    let parts: Vec<&str> = day.split(mark).collect();
    let small = |p: &str| (1..=2).contains(&p.len()) && p.parse::<u32>().is_ok_and(|n| (1..=31).contains(&n));
    let year = |p: &str| p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit());
    let ok = parts.len() == 3 && small(parts[1]) && (year(parts[0]) && small(parts[2]) || small(parts[0]) && (year(parts[2]) || parts[2].len() == 2 && mark != '-' && parts[2].bytes().all(|b| b.is_ascii_digit())));
    ok && (rest.is_empty() || rest[1..].starts_with(|c: char| c.is_ascii_digit()) && rest.contains(':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(s: &str) -> Table {
        Table::parse(s.into(), None, false).unwrap()
    }

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().trim_end().to_string()
    }

    fn rows(t: &Table, width: usize) -> Vec<String> {
        let l = t.layout(width);
        t.head(&l, width).iter().map(text).chain((0..t.len()).map(|n| text(&t.line(n, &l)))).collect()
    }

    #[test]
    fn columns_line_up_and_numbers_stand_right() {
        let t = table("name,price,added\nlamp,12.5,2026-01-02\n\"chair, red\",,2026-01-03\n");
        assert_eq!(
            rows(&t, 60),
            [
                "name               price  added", //
                "text        num, 1 empty  date",
                "lamp                12.5  2026-01-02",
                "chair, red                2026-01-03",
            ]
        );
        // (no room for how many are empty: the type alone)
        assert_eq!(rows(&t, 30)[1], "text          num  date");
        assert_eq!(t.columns.iter().map(|c| (c.kind, c.empty)).collect::<Vec<_>>(), [(Type::Text, 0), (Type::Number, 1), (Type::Date, 0)]);
        assert_eq!(t.facts()[0].1, "2 rows × 3 columns");
    }

    #[test]
    fn quoted_cells_hold_separators_quotes_and_line_breaks() {
        let t = table("a,b\r\n\"x \"\"y\"\"\nz\",1\r\n\r\nlast,2\r\n");
        assert_eq!(t.cells(1), ["x \"y\"\nz", "1"]);
        assert_eq!((t.len(), t.cells(2)[0].as_ref()), (2, "last"));
        // (the lines in the file, for quick edit and search hits)
        assert_eq!([t.line_of(0), t.line_of(1)], [1, 4]);
        assert_eq!([t.row_at(1), t.row_at(2), t.row_at(4), t.row_at(0)], [0, 0, 1, 0]);
        assert_eq!(Table::parse("a,b\n1,\"open\n2,3\n".into(), None, false).err().unwrap(), "a quote opened in line 2 is never closed");
        assert!(Table::parse("".into(), None, false).is_err());
    }

    #[test]
    fn the_separator_is_found() {
        for (s, sep) in [("a,b\n1,2\n", b','), ("a;b\n1,5;2,5\n3,5;4\n", b';'), ("a\tb, c\n1\t2\n", b'\t'), ("a|b\n1|2\n", b'|'), ("only\none\n", b','), ("sep=;\na;b\n1;2\n", b';')] {
            assert_eq!(table(s).sep, sep, "{s:?}");
        }
        assert_eq!(table("sep=;\na;b\n1;2\n").columns[0].name, "a");
        assert_eq!(Table::parse("a, b\n1\t2\n".into(), None, true).unwrap().sep, b'\t');
    }

    #[test]
    fn a_first_row_of_data_is_no_header() {
        let t = table("lamp,1\nchair,2\n");
        assert_eq!((t.header, t.len(), t.columns[1].name.as_str()), (false, 2, "2"));
        assert!(table("item,2024,2025\nlamp,1,2\n").header, "a table by year");
        assert!(table("name,size\n").header);
        assert_eq!(table("name,size\n").len(), 0);
    }

    #[test]
    fn rows_of_other_lengths_are_shown_and_counted() {
        let t = table("a,b\n1,2\n1\n1,2,3\n");
        assert_eq!(t.columns.len(), 3);
        assert_eq!(t.uneven, Some((2, 3)));
        assert_eq!(rows(&t, 20).last().unwrap(), "  1    2    3");
    }

    #[test]
    fn what_doesnt_fit_is_cut_the_widest_first() {
        let t = table("id,note\n1,a long note about nothing in particular\n");
        let r = rows(&t, 20);
        assert_eq!(r[2], "  1  a long note ab…");
        assert!(r.iter().all(|l| l.width() <= 20));
        // too many columns: how many are left out
        let many = table(&format!("{}\n{}\n", ["column-name"; 9].join(","), ["some-long-text"; 9].join(",")));
        let r = rows(&many, 40);
        assert!(r[0].ends_with("+7 ›"), "{r:?}");
        assert!(r.iter().all(|l| l.width() <= 40), "{r:?}");
        // wide characters
        assert_eq!(fit("日本語", 5, false), "日本…");
        assert_eq!(fit("日本語", 4, false).width(), 4);
        for w in 0..30 {
            many.layout(w);
        }
    }

    #[test]
    fn numbers_and_dates() {
        for s in ["1", "-1.5", "1,234.50", "1.234,50", "1 234", "2e-3", "12 %", ".5", "1234567", "3,5", "1.234.567"] {
            assert!(is_number(s), "{s}");
        }
        for s in ["", "-", "a1", "1-2", "1.2.3", "e5", "1e", "12:30", "%", "1,2,3"] {
            assert!(!is_number(s), "{s}");
        }
        for s in ["2026-12-31", "31.12.2026", "12/31/2026", "1.2.26", "2026-12-31T10:00:00Z", "2026-12-31 10:00"] {
            assert!(is_date(s), "{s}");
        }
        for s in ["2026", "1.2", "2026-12", "99.99.2026", "2026-12-31 later", "1-2-3"] {
            assert!(!is_date(s), "{s}");
        }
    }

    #[test]
    fn rows_are_found_whatever_the_case() {
        let t = table("name,n\nLamp,1\nchair,2\nlamp lamp,3\n");
        assert_eq!(*t.find("lamp"), [0, 2]);
        assert_eq!(*t.find("name"), [0usize; 0], "the header isn't a row");
    }

    #[test]
    fn rows_are_sorted_by_value() {
        let by = |s: &str, down| {
            let t = table(s);
            t.order(Some((0, down))).into_iter().map(|r| t.cell(r as usize, 0)).collect::<Vec<_>>()
        };
        assert_eq!(by("n;x\n10,5;a\n9;b\n;c\n1.000,25;d\nn/a;e\n", false), ["9", "10,5", "1.000,25", "n/a", ""]);
        assert_eq!(by("n;x\n10,5;a\n9;b\n;c\n1.000,25;d\nn/a;e\n", true), ["1.000,25", "10,5", "9", "n/a", ""]);
        assert_eq!(by("n,x\n-2,a\n1e3,b\n0.5,c\n", false), ["-2", "0.5", "1e3"]);
        assert_eq!(by("d;x\n2.1.2026;a\n31.12.2025;b\n1.2.2026;c\n", false), ["31.12.2025", "2.1.2026", "1.2.2026"]);
        assert_eq!(by("d;x\n12/31/2025;a\n1/2/2026;b\n", false), ["12/31/2025", "1/2/2026"]);
        assert_eq!(by("name,x\nitem-10,a\nItem-2,b\n", false), ["Item-2", "item-10"]);
        let t = table("a,b\nx one,1\ny,2\none X,3\n");
        assert_eq!(t.matching(&["one".into(), "x".into()], &t.order(Some((1, true)))), [2, 0]);
    }

    #[test]
    fn a_column_is_closed_or_made_wide() {
        let t = table("id,note,more\n1,a long note about nothing in particular,another long one that is cut\n");
        let w = |shapes: &[Shape]| t.layout_from(0, 50, shapes).iter().map(|l| l.1).collect::<Vec<_>>();
        assert!(w(&[])[1] < 39);
        assert_eq!(w(&[Shape::Fitting, Shape::Fitting, Shape::Closed])[1..], [39, 1]);
        assert_eq!(w(&[Shape::Closed, Shape::Full, Shape::Closed]), [1, 39, 1]);
        // the column asked for is on screen
        let many = table(&format!("{}\n{}\n", ["column-name"; 9].join(","), ["some-long-text"; 9].join(",")));
        assert_eq!([many.left_for(0, 0, 40, &[]), many.left_for(0, 8, 40, &[]), many.left_for(7, 3, 40, &[]), many.left_for(3, 4, 40, &[])], [0, 7, 3, 3]);
    }

    #[test]
    fn what_excel_writes_is_read() {
        assert_eq!(decode(b"Gr\xf6\xdfe;\x80\n".to_vec()).unwrap(), ("Größe;€\n".into(), Some("Windows-1252")));
        assert_eq!(decode(vec![0xff, 0xfe, b'a', 0, b'\t', 0]).unwrap(), ("a\t".into(), Some("UTF-16")));
        assert_eq!(decode("\u{feff}a".into()).unwrap(), ("a".into(), None));
        assert!(decode(vec![b'a', 0, 1]).is_none());
    }

    /// `cargo test --profile fast how_long -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn how_long_50_mb_take() {
        let mut s = String::from("id,name,price,added,note\n");
        let mut i = 0;
        while s.len() < 50 * 1024 * 1024 {
            i += 1;
            s.push_str(&format!("{i},\"item, {i}\",{}.50,2026-01-02,some words about it\n", i % 977));
        }
        let at = std::time::Instant::now();
        let t = table(&s);
        println!("read: {:?}, {} rows, {} MB", at.elapsed(), t.len(), t.weight() >> 20);
        let at = std::time::Instant::now();
        println!("find: {} in {:?}", t.find("words ABOUT").len(), at.elapsed());
        for (c, what) in [(2, "numbers"), (3, "dates"), (1, "text")] {
            let at = std::time::Instant::now();
            println!("sort: {} {what} in {:?}", t.order(Some((c, false))).len(), at.elapsed());
        }
        let at = std::time::Instant::now();
        let l = t.layout(150);
        (0..60).for_each(|n| drop(t.line(t.len() / 2 + n, &l)));
        println!("a screen: {:?}", at.elapsed());
    }
}
