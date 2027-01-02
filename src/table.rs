//! CSV and TSV files as a table, for the preview.
//!
//! The file stays in memory as it is, with only the start of each row noted; cells are split
//! for the rows shown. So a big file costs little more than its size.
use ratatui::style::Style;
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

/// The columns between `c` and the next one: none between two that are closed.
pub fn gap(c: usize, shapes: &[Shape]) -> usize {
    let closed = |c: usize| shapes.get(c) == Some(&Shape::Closed);
    if closed(c) && closed(c + 1) { 0 } else { GAP }
}
/// A column isn't made narrower than this to fit all of them (unless its cells are).
const NARROW: usize = 10;
/// ... and when they don't fit even so, as wide as this.
const ROOMY: usize = 16;
/// The separators looked for, the likeliest first.
/// Digits a rounded number has, the 0 before the point among them.
const DIGITS: i32 = 5;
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
    /// JSON: a list or a table in every cell with something in it.
    List,
    /// ... or an object.
    Object,
    /// Nothing in any row.
    Empty,
}

impl Type {
    fn name(self) -> &'static str {
        match self {
            Type::Number => "number",
            Type::Date => "date",
            Type::Text => "text",
            Type::List => "list",
            Type::Object => "object",
            Type::Empty => "empty",
        }
    }
}

#[derive(Debug)]
pub struct Column {
    pub name: String,
    pub kind: Type,
    /// As wide as its widest cell (of the sample) as shown, its name or what is below it.
    width: usize,
    /// ... with its numbers not rounded.
    full: usize,
    /// Numbers: a comma starts the decimals, not a point.
    comma: bool,
    /// Numbers: the decimals shown, so that the points stand below each other.
    places: usize,
    /// Numbers: some have more decimals than that.
    rounded: bool,
}

/// What stands at the end of number columns.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Measure {
    #[default]
    Average,
    Sum,
    Range,
}

impl Measure {
    pub fn next(self) -> Measure {
        match self {
            Measure::Average => Measure::Sum,
            Measure::Sum => Measure::Range,
            Measure::Range => Measure::Average,
        }
    }

    pub fn says(self) -> &'static str {
        match self {
            Measure::Average => "Ø: the average of each number column",
            Measure::Sum => "Σ: the sum of each number column",
            Measure::Range => "Smallest – largest of each number column",
        }
    }
}

/// The numbers of one column, over some rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stat {
    pub count: usize,
    /// Rows without anything in it.
    pub empty: usize,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
}

/// How a table is looked at.
pub struct Look<'a> {
    /// What was made wider or closed by hand.
    pub shapes: &'a [Shape],
    /// The rows shown, a [`Stat`] per column; None: all rows.
    pub stats: Option<&'a [Stat]>,
    pub measure: Measure,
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
    /// Over all rows, one per column.
    stats: Vec<Stat>,
    /// Columns there was no room for.
    pub left_out: usize,
    bare: bool,
    /// Asked for with every frame.
    found: Mutex<Found>,
}

impl Table {
    /// The file's bytes as a table. None: not text. Err: why it isn't a table.
    pub fn read(bytes: Vec<u8>, path: &Path) -> Option<Result<Table, String>> {
        let (text, encoding) = decode(bytes)?;
        Some(Table::parse(text, encoding, path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv"))))
    }

    /// Separates the cells of rows that don't come from a file ([`Table::from_rows`]).
    pub const UNIT: u8 = 0x1f;

    /// From rows made in the program (JSON): where each starts in `text` and its line in the
    /// file, the names of the columns first. `left_out`: columns there was no room for. `bare`:
    /// shown without what stands at their end, so that needs no room.
    pub fn from_rows(text: String, rows: impl Iterator<Item = (usize, usize)>, left_out: usize, bare: bool) -> Table {
        let rows = rows.map(|(start, line)| Row { start: start as u32, line: line as u32 }).collect();
        let mut t = Table { text, sep: Table::UNIT, rows, columns: Vec::new(), header: true, uneven: None, encoding: None, stats: Vec::new(), found: Mutex::new(None), left_out, bare };
        t.look(Some(true));
        t
    }

    fn parse(text: String, encoding: Option<&'static str>, tabs: bool) -> Result<Table, String> {
        // Excel's own hint, a first line that only says "sep=;"
        let first = text.lines().next().unwrap_or("");
        let hint = first.strip_prefix("sep=").filter(|s| s.len() == 1).map(|s| s.as_bytes()[0]);
        let sep = hint.unwrap_or_else(|| if tabs { b'\t' } else { separator(&text) });
        Table::made(text, encoding, sep, None)
    }

    /// The same file with other text in it: separator and header stay what they are.
    pub fn with_text(&self, text: String) -> Result<Table, String> {
        Table::made(text, self.encoding, self.sep, Some(self.header))
    }

    fn made(text: String, encoding: Option<&'static str>, sep: u8, header: Option<bool>) -> Result<Table, String> {
        let mut rows = split(&text, sep).map_err(|line| format!("a quote opened in line {line} is never closed"))?;
        if text.lines().next().is_some_and(|l| l.len() == 5 && l.starts_with("sep=")) {
            rows.remove(0);
        }
        if rows.is_empty() {
            return Err("no rows".into());
        }
        let mut t = Table { text, sep, rows, columns: Vec::new(), header: true, uneven: None, encoding, stats: Vec::new(), found: Mutex::new(None), left_out: 0, bare: false };
        t.look(header);
        Ok(t)
    }

    /// The whole file, as text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Not UTF-8: what it is.
    pub fn encoding(&self) -> Option<&'static str> {
        self.encoding
    }

    /// Where a cell is in the text, with its quotes, without the spaces around it. `row` counts
    /// the header, if there is one. None: the row is shorter.
    fn place(&self, row: usize, col: usize) -> Option<std::ops::Range<usize>> {
        let text = self.row_text(row);
        let mut cells = Cells::new(text, self.sep);
        for _ in 0..col {
            cells.next()?;
        }
        let from = text.len() - cells.rest?.len();
        cells.next()?;
        let to = cells.rest.map_or(text.len(), |r| text.len() - r.len() - 1);
        let cell = &text[from..to];
        let from = self.rows[row].start as usize + from + (cell.len() - cell.trim_start().len());
        Some(from..from + cell.trim().len())
    }

    /// A cell's text in the row `row`, which counts the header.
    pub fn cell_in(&self, row: usize, col: usize) -> Option<String> {
        self.place(row, col)?;
        Cells::new(self.row_text(row), self.sep).nth(col).map(|c| c.trim().to_string())
    }

    /// The whole text with `new` in this cell, and nothing else changed.
    pub fn with_cell(&self, row: usize, col: usize, new: &str) -> Result<String, String> {
        let at = self.place(row, col).ok_or("The row is too short for this column")?;
        let quoted = self.text[at.clone()].starts_with('"') || new.contains(['"', '\n', '\r', self.sep as char]) || new.trim() != new;
        let cell = if quoted { format!("\"{}\"", new.replace('"', "\"\"")) } else { new.to_string() };
        let text = [&self.text[..at.start], &cell, &self.text[at.end..]].concat();
        // (read again: the same rows and columns, and this in the cell)
        let t = self.with_text(text.clone())?;
        if (t.rows.len(), t.columns.len()) != (self.rows.len(), self.columns.len()) || t.cell_in(row, col).as_deref() != Some(new.trim()) {
            return Err("The table would be another one with this".into());
        }
        Ok(text)
    }

    /// Goes through all rows once: the header (unless that is known), the columns' types, empty
    /// cells and widths.
    fn look(&mut self, header: Option<bool>) {
        let first: Vec<String> = self.cells(0).iter().map(|c| c.trim().to_string()).collect();
        let made = self.sep == Table::UNIT;
        self.header = header.unwrap_or_else(|| self.has_header(&first));
        let from = usize::from(self.header);
        let n = self.rows.len() - from;
        // (number, date: still possible; any cell filled)
        let mut seen: Vec<(bool, bool, usize)> = Vec::new();
        let mut widths: Vec<usize> = Vec::new();
        // (JSON: what all cells hold so far; Text: not the same, or a plain value)
        let mut inside: Vec<Option<Type>> = Vec::new();
        // (a decimal comma: the first number that tells; any comma)
        let mut commas: Vec<(Option<bool>, bool)> = Vec::new();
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
                    inside.push(None);
                    commas.push((None, false));
                }
                let s = cell.trim();
                if s.is_empty() {
                    continue;
                }
                seen[c].2 += 1;
                if made && inside[c] != Some(Type::Text) && s != "null" {
                    let holds = holds_what(s);
                    inside[c] = Some(if inside[c].is_none_or(|i| i == holds) { holds } else { Type::Text });
                }
                if (seen[c].0 || seen[c].1) && !is_missing(s) {
                    let date = is_date(s);
                    seen[c].0 &= !date && is_number(s);
                    seen[c].1 &= date;
                    if seen[c].0 && commas[c].0.is_none() {
                        commas[c] = (decimal_comma(s), commas[c].1 || s.contains(','));
                    }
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
        // (rows made here leave out what is empty at the end)
        self.uneven = (uneven > 0 && !made).then_some((uneven, uneven_at));
        let cols = seen.len().max(first.len());
        self.columns = (0..cols)
            .map(|c| {
                let (number, date, filled) = seen.get(c).copied().unwrap_or((true, true, 0));
                let name = first.get(c).filter(|n| self.header && !n.is_empty()).map_or_else(|| (c + 1).to_string(), |n| shown(n).into_owned());
                let kind = match (filled, number, date) {
                    (0, ..) => Type::Empty,
                    (_, true, false) => Type::Number,
                    (_, false, true) => Type::Date,
                    _ => inside[c].unwrap_or(Type::Text),
                };
                let width = widths.get(c).copied().unwrap_or(0).max(name.width()).max(if self.bare || !self.summed() { 0 } else { kind.name().len() });
                // (can't be told: as the separator says, `;` where the comma is taken)
                let comma = commas.get(c).is_some_and(|(told, any)| told.unwrap_or(*any && self.sep == b';'));
                Column { width, full: width, name, kind, comma, places: 0, rounded: false }
            })
            .collect();
        self.look_at_numbers(every);
    }

    /// The number columns: how many of their decimals mean something, and the
    /// sums.
    fn look_at_numbers(&mut self, every: usize) {
        let numbers: Vec<usize> = (0..self.columns.len()).filter(|&c| self.columns[c].kind == Type::Number).collect();
        // (from the rows that decide the widths)
        let mut samples: Vec<(Vec<f64>, usize)> = vec![(Vec::new(), 0); self.columns.len()];
        let sample: Vec<usize> = (0..self.len()).filter(|i| *i < SAMPLE || i.is_multiple_of(every)).collect();
        for &i in &sample {
            for (c, cell) in Cells::new(self.row_text(i + usize::from(self.header)), self.sep).enumerate() {
                let comma = self.columns[c].comma;
                if self.columns[c].kind == Type::Number
                    && let Some(v) = number(cell.trim(), comma)
                {
                    samples[c].0.push(v.abs());
                    samples[c].1 = samples[c].1.max(Decimal::of(cell.trim(), comma).map_or(0, |d| d.part.len()));
                }
            }
        }
        for &c in &numbers {
            let (values, most) = &mut samples[c];
            values.retain(|v| *v > 0.0);
            values.sort_by(f64::total_cmp);
            // (what most of them are like: a few far bigger ones don't take the decimals)
            let usual = values.get(values.len() * 9 / 10).copied().unwrap_or(0.0);
            // (two are money, or as good as none: they stay)
            self.columns[c].places = (*most).min(meaning(usual).max(2));
            self.columns[c].rounded = *most > self.columns[c].places;
        }
        self.stats = self.stats_of(None);
        for &c in &numbers {
            let mut cells = 0;
            for &i in &sample {
                let cell = self.cell(i, c);
                let short = self.number_cell(c, &cell);
                cells = cells.max(short.width());
                self.columns[c].rounded |= cell.contains(['e', 'E']) && short != cell;
            }
            let below = self.measured(c, &self.stats[c], Measure::Average, false).width().max(self.measured(c, &self.stats[c], Measure::Sum, true).width());
            let below = if self.bare || !self.summed() { 0 } else { below };
            let col = &mut self.columns[c];
            col.width = cells.max(col.name.width()).max(below);
            col.full = col.full.max(col.width);
        }
    }

    /// The numbers of each column over `rows` (None: all).
    pub fn stats_of(&self, rows: Option<&[u32]>) -> Vec<Stat> {
        let none = Stat { count: 0, empty: 0, sum: 0.0, min: f64::INFINITY, max: f64::NEG_INFINITY };
        let mut stats = vec![none; self.columns.len()];
        let mut add = |r: usize| {
            let mut last = 0;
            for (c, cell) in Cells::new(self.row_text(r + usize::from(self.header)), self.sep).enumerate() {
                let (s, t) = (cell.trim(), &mut stats[c]);
                last = c + 1;
                if s.is_empty() {
                    t.empty += 1;
                } else if self.columns[c].kind == Type::Number
                    && let Some(v) = number(s, self.columns[c].comma)
                {
                    *t = Stat { count: t.count + 1, empty: t.empty, sum: t.sum + v, min: t.min.min(v), max: t.max.max(v) };
                }
            }
            stats[last..].iter_mut().for_each(|t| t.empty += 1);
        };
        match rows {
            Some(rows) => rows.iter().for_each(|&r| add(r as usize)),
            None => (0..self.len()).for_each(add),
        }
        stats
    }

    /// A line after the rows says what they come to: not of a single one, which says it itself.
    pub fn summed(&self) -> bool {
        self.len() != 1
    }

    /// Column `c`'s sum, average and range, whole.
    pub fn summary(&self, c: usize, s: &Stat) -> String {
        let of = |m| self.measured(c, s, m, false);
        match s.count {
            0 | 1 => String::new(),
            _ => format!("{} · {} · [{}]", of(Measure::Sum), of(Measure::Average), of(Measure::Range)),
        }
    }

    /// Column `c`'s average, sum or range as it stands at its end; `brief`: big numbers as 6.18M.
    fn measured(&self, c: usize, s: &Stat, m: Measure, brief: bool) -> String {
        if s.count == 0 {
            return String::new();
        }
        let col = &self.columns[c];
        let point = |s: String| if col.comma { s.replace('.', ",") } else { s };
        let text = |v: f64, more: bool| {
            // (next to nothing beside its numbers: what adding them up leaves of their last digits)
            let v = if v.abs() < 1e-9 * s.min.abs().max(s.max.abs()) { 0.0 } else { v };
            if v != 0.0 && v.abs() < 1e-6 && (more || v.abs() * 10f64.powi(col.places as i32) < 0.5) {
                return point(format!("{v:.3e}"));
            }
            let (v, unit) = match v.abs() {
                a if brief && a >= 1e12 => (v / 1e12, "T"),
                a if brief && a >= 1e9 => (v / 1e9, "G"),
                a if brief && a >= 1e6 => (v / 1e6, "M"),
                a if brief && a >= 1e4 => (v / 1e3, "k"),
                _ => (v, ""),
            };
            let places = match unit {
                // (an average has decimals of its own, a sum no more than its numbers)
                "" => if more { meaning(v.abs()).max(col.places.min(2)) } else { col.places },
                _ => 2usize.saturating_sub(v.abs().log10() as usize),
            };
            let mut s = format!("{v:.places$}");
            if s.contains('.') {
                s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
            }
            point(s) + unit
        };
        match m {
            Measure::Average => format!("Ø {}", text(s.sum / s.count as f64, true)),
            Measure::Sum => format!("Σ {}", text(s.sum, false)),
            Measure::Range => format!("{} – {}", text(s.min, false), text(s.max, false)),
        }
    }

    /// What stands below a column's name, as much as fits in `w`: what its numbers come to, or
    /// its type, and how many cells are empty.
    fn about(&self, c: usize, look: &Look, w: usize) -> String {
        let col = &self.columns[c];
        let s = look.stats.unwrap_or(&self.stats)[c];
        let (long, short) = match col.kind {
            Type::Number => (self.measured(c, &s, look.measure, false), self.measured(c, &s, look.measure, true)),
            k => (k.name().to_string(), k.name().to_string()),
        };
        let empty = if s.empty > 0 && col.kind != Type::Empty { format!("{}{} empty", if long.is_empty() { "" } else { ", " }, s.empty) } else { String::new() };
        // (a number cut off would be another one: rather none)
        [format!("{long}{empty}"), long, short].into_iter().find(|t| t.width() <= w).unwrap_or_default()
    }

    /// A cell of a number column: rounded to what means something there, the points below each
    /// other; 5.626125846305561E-17 as 5.626e-17. The rest (`n/a`, 2e-9) as it is.
    fn number_cell(&self, c: usize, s: &str) -> String {
        let col = &self.columns[c];
        if s.contains(['e', 'E'])
            && let Some(v) = number(s, col.comma).filter(|v| v.is_finite())
        {
            let percent = if s.ends_with('%') { " %" } else { "" };
            let short = format!("{v:.3e}").replace('.', if col.comma { "," } else { "." }) + percent;
            return if short.len() < s.len() { short } else { s.to_string() };
        }
        let Some(d) = Decimal::of(s, col.comma).filter(|_| col.places > 0 || col.rounded) else { return s.to_string() };
        let point = if col.comma { ',' } else { '.' };
        let (whole, part) = d.rounded(col.places);
        // (not nothing: as 1.2e-7)
        let nothing = |s: &str| !s.contains(|c: char| ('1'..='9').contains(&c));
        if d.part.len() > col.places
            && nothing(&whole)
            && nothing(&part)
            && let Some(v) = number(s, col.comma).filter(|v| *v != 0.0)
        {
            return format!("{v:.1e}").replace('.', &point.to_string());
        }
        let pad = if part.is_empty() { col.places + usize::from(col.places > 0) } else { col.places - part.len() };
        let point = if part.is_empty() { String::new() } else { point.to_string() };
        format!("{whole}{point}{part}{}{}", d.after, " ".repeat(pad))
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
        if self.sep != Table::UNIT {
            facts.push(("Separator".into(), sep.into()));
        }
        if self.left_out > 0 {
            facts.push(("Left out".into(), format!("{}, too many", many(self.left_out, "column"))));
        }
        let rounded = self.columns.iter().filter(|c| c.rounded).count();
        if rounded > 0 {
            facts.push(("Rounded".into(), format!("{}, in full inside the table", many(rounded, "column"))));
        }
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

    /// The columns from `left` on that fit in `width`, each with its width: as wide as they need
    /// to be, the widest cut first; when they don't all fit even so, the first ones.
    pub fn layout_from(&self, left: usize, width: usize, look: &Look) -> Vec<(usize, usize)> {
        let (all, shapes) = (self.columns.len(), look.shapes);
        let wide = |c: usize, cap: usize| match shapes.get(c) {
            Some(Shape::Closed) => 1,
            Some(Shape::Full) => self.columns[c].full,
            _ => self.columns[c].width.min(cap),
        };
        let needs = |cap: usize| (0..all).map(|c| wide(c, cap) + gap(c, shapes)).sum::<usize>().saturating_sub(GAP);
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
            x += w + gap(c, shapes);
        }
        // room left over: for how many cells are empty (of all rows: so the columns stay where
        // they are while the rows are filtered)
        if out.len() == all && !self.bare {
            let mut spare = (width + GAP).saturating_sub(x);
            for (c, w) in out.iter_mut().filter(|(c, _)| shapes.get(*c) != Some(&Shape::Closed)) {
                let more = self.about(*c, &Look { shapes, stats: None, measure: look.measure }, usize::MAX).width().saturating_sub(*w);
                if more <= spare {
                    *w += more;
                    spare -= more;
                }
            }
        }
        out
    }

    /// The first column to show so that `col` is on screen, moving as little as possible.
    pub fn left_for(&self, left: usize, col: usize, width: usize, look: &Look) -> usize {
        // (all of them fit: from the first)
        if self.layout_from(0, width, look).len() == self.columns.len() {
            return 0;
        }
        (left.min(col)..=col).find(|&l| self.layout_from(l, width, look).last().is_some_and(|x| x.0 >= col)).unwrap_or(col)
    }

    /// The columns that have the same in all of `rows`.
    pub fn alike(&self, rows: &[u32]) -> Vec<bool> {
        let cells = |r: u32| self.cells(r as usize + usize::from(self.header));
        let at = |v: &[Cow<str>], c: usize| v.get(c).map_or(String::new(), |s| s.trim().to_string());
        let Some((first, rest)) = rows.split_first() else { return vec![false; self.columns.len()] };
        let first = cells(*first);
        let mut same = vec![!rest.is_empty(); self.columns.len()];
        for &r in rest {
            let row = cells(r);
            same.iter_mut().enumerate().for_each(|(c, s)| *s &= at(&row, c) == at(&first, c));
        }
        same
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
                let comma = self.columns[col].comma;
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

    /// Of `order`, the rows that have all `words` (any case).
    pub fn matching(&self, words: &[String], order: &[u32]) -> Vec<u32> {
        let mut hits = vec![0usize; self.len()];
        for w in words {
            self.rows_with(w).iter().for_each(|&r| hits[r] += 1);
        }
        order.iter().copied().filter(|&r| hits[r as usize] == words.len()).collect()
    }

    /// The names of the columns, and for the last line what the numbers of each come to, or its
    /// type.
    pub fn head(&self, layout: &[(usize, usize)], width: usize, look: &Look) -> [Line<'static>; 2] {
        let faint = Style::default().fg(theme::OVERLAY0);
        let (mut names, mut kinds) = (Vec::new(), Vec::new());
        let mut x = 0;
        for &(c, w) in layout {
            let col = &self.columns[c];
            let right = col.kind == Type::Number;
            let kind = self.about(c, look, w);
            let closed = look.shapes.get(c) == Some(&Shape::Closed);
            names.push(Span::styled(if closed { fit("›", w, false) } else { fit(&col.name, w, right) }, faint));
            kinds.push(Span::styled(fit(&kind, w, right), faint));
            let gap = gap(c, look.shapes);
            names.push(Span::raw(" ".repeat(gap)));
            kinds.push(Span::raw(" ".repeat(gap)));
            x += w + gap;
        }
        if let Some((at, _, col)) = self.more(layout, width, look.shapes) {
            names.push(Span::styled(format!("{}{}", " ".repeat(at - x), more_label(self.columns.len() - col)), faint));
        }
        [Line::from(names), if self.summed() { Line::from(kinds) } else { Line::default() }]
    }

    /// Where the names' line says how many columns don't fit: from where, how wide, and the first
    /// of them.
    pub fn more(&self, layout: &[(usize, usize)], width: usize, shapes: &[Shape]) -> Option<(usize, usize, usize)> {
        let col = layout.last().map_or(0, |l| l.0 + 1);
        let rest = self.columns.len().checked_sub(col).filter(|&n| n > 0)?;
        let used: usize = layout.iter().map(|l| l.1 + gap(l.0, shapes)).sum();
        let w = more_label(rest).width();
        Some((used.max(width.saturating_sub(w)), w, col))
    }

    /// The first column to show so that `col` is the first one, or the last columns fill `width`.
    pub fn page_from(&self, col: usize, width: usize, look: &Look) -> usize {
        let ends = |l: usize| self.layout_from(l, width, look).last().is_some_and(|x| x.0 + 1 == self.columns.len());
        (0..=col).rev().take_while(|&l| l == col || ends(l)).last().filter(|_| ends(col)).unwrap_or(col)
    }

    /// The columns with this (lower case) in their name.
    fn named(&self, name: &str) -> Vec<usize> {
        (0..self.columns.len()).filter(|&c| self.columns[c].name.to_lowercase().contains(name)).collect()
    }

    /// The rows with a word (lower case) in them, or as `name:value` with the value in a column
    /// whose name has the other part.
    pub fn rows_with(&self, word: &str) -> Arc<Vec<usize>> {
        let as_is = self.find(word);
        let Some((name, value)) = attribute(word) else { return as_is };
        let cols = self.named(name);
        if cols.is_empty() {
            return as_is;
        }
        let under = |r: usize| {
            let cells = self.cells(r + usize::from(self.header));
            cols.iter().any(|&c| cells.get(c).is_some_and(|s| holds(s, value)))
        };
        let mut rows: Vec<usize> = match value {
            "" => (0..self.len()).filter(|&r| under(r)).collect(),
            _ => self.find(value).iter().copied().filter(|&r| under(r)).collect(),
        };
        rows.extend(as_is.iter());
        rows.sort_unstable();
        rows.dedup();
        Arc::new(rows)
    }

    /// The columns with any of `words` (lower case) in their cell of row `n`; None: in their name.
    pub fn columns_with(&self, n: Option<usize>, words: &[String]) -> Vec<usize> {
        let has = |s: &str| {
            let s = s.to_lowercase();
            words.iter().any(|w| s.contains(w.as_str()))
        };
        let attributes: Vec<(&str, Vec<usize>)> = words.iter().filter_map(|w| attribute(w)).map(|(name, value)| (value, self.named(name))).collect();
        let under = |c: usize, s: &str| attributes.iter().any(|(value, cols)| cols.contains(&c) && holds(s, value));
        match n {
            Some(n) => self.cells(n + usize::from(self.header)).iter().take(self.columns.len()).enumerate().filter(|(c, s)| has(s) || under(*c, s)).map(|x| x.0).collect(),
            None => self.columns.iter().enumerate().filter(|(_, c)| has(&c.name)).map(|x| x.0).collect(),
        }
    }

    /// Those of `cols` with any of `words` in their name or in one of these rows.
    pub fn columns_in(&self, rows: &[u32], words: &[String], cols: Vec<usize>) -> Vec<usize> {
        let (mut left, mut out) = (cols, Vec::new());
        // (nothing is in the cells that only names have: no row need be read)
        let words: Vec<String> = {
            let (cells, _): (Vec<String>, Vec<String>) = words.iter().cloned().partition(|w| !self.rows_with(w).is_empty());
            let named = self.columns_with(None, words);
            left.retain(|c| {
                let hit = named.contains(c);
                out.extend(hit.then_some(*c));
                !hit
            });
            cells
        };
        for &r in rows {
            if left.is_empty() || words.is_empty() {
                break;
            }
            let hits = self.columns_with(Some(r as usize), &words);
            left.retain(|c| {
                let hit = hits.contains(c);
                out.extend(hit.then_some(*c));
                !hit
            });
        }
        out.sort_unstable();
        out
    }

    /// Row `n` as shown.
    pub fn line(&self, n: usize, layout: &[(usize, usize)], shapes: &[Shape]) -> Line<'static> {
        let cells = self.cells(n + usize::from(self.header));
        let mut spans = Vec::with_capacity(layout.len() * 2);
        for &(c, w) in layout {
            let col = &self.columns[c];
            let s = cells.get(c).map_or("", |s| s.trim());
            let color = self.color(c, s);
            // (closed: its name's line has the mark)
            let text = if shapes.get(c) == Some(&Shape::Closed) { " ".repeat(w) } else if col.kind == Type::Number && shapes.get(c) != Some(&Shape::Full) { fit(&self.number_cell(c, s), w, true) } else { fit(&shown(s), w, col.kind == Type::Number) };
            spans.push(Span::styled(text, Style::default().fg(color)));
            spans.push(Span::raw(" ".repeat(gap(c, shapes))));
        }
        spans.pop();
        Line::from(spans)
    }

    /// The color of a cell in column `c`: by what is in it.
    pub fn color(&self, c: usize, s: &str) -> ratatui::style::Color {
        match self.columns[c].kind {
            Type::Number | Type::Date if self.sep == Table::UNIT && list_parts(s).is_some() => LIST,
            Type::Number => theme::NUMBER,
            Type::Date => theme::SAPPHIRE,
            _ if matches!(s, "true" | "false" | "null") => theme::MAUVE,
            // (JSON: what is in a list or a table of its own)
            _ if self.sep == Table::UNIT && s.starts_with("▸ ") => theme::TEAL,
            _ if self.sep == Table::UNIT && list_parts(s).is_some() => LIST,
            _ => theme::GREEN,
        }
    }
}

/// What a cell of a JSON table holds: `[1, 2]`, `▸ 4× [id, name]`, `▸ {a, b}`, or a plain value.
fn holds_what(s: &str) -> Type {
    let inside = s.strip_prefix("▸ ").map(|s| s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '×' || c.is_whitespace()));
    match inside.unwrap_or(s).chars().next() {
        Some('[') => Type::List,
        Some('{') => Type::Object,
        _ => Type::Text,
    }
}

/// The color of a JSON list in a cell, without the values in it.
const LIST: ratatui::style::Color = theme::OVERLAY0;

/// A word as `name:value`: what is looked for in the columns or keys with that name only.
pub fn attribute(word: &str) -> Option<(&str, &str)> {
    word.split_once(':').filter(|(name, _)| !name.is_empty())
}

/// This value (lower case) is in the text; none: anything is.
fn holds(s: &str, value: &str) -> bool {
    if value.is_empty() { !s.trim().is_empty() } else { s.to_lowercase().contains(value) }
}

/// A cell of [`Table::line`] in its colors: of a list only the values have one.
pub fn in_colors(s: Span<'static>) -> Vec<Span<'static>> {
    match list_parts(&s.content).filter(|_| s.style.fg == Some(LIST)) {
        Some(parts) => parts.into_iter().map(|(text, c)| Span::styled(text.to_string(), s.style.fg(c))).collect(),
        None => vec![s],
    }
}

/// A list (or an object) as JSON writes it, perhaps cut with `…`, in parts with their colors.
/// None: it is something else.
fn list_parts(s: &str) -> Option<Vec<(&str, ratatui::style::Color)>> {
    if !s.trim_start().starts_with(['[', '{']) {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            let mut escaped = false;
            let end = rest.char_indices().skip(1).find(|&(_, c)| {
                let ends = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                ends
            });
            let inner = end.map_or(rest.len(), |e| e.0);
            let after = &rest[(inner + 1).min(rest.len())..];
            let key = after.trim_start().starts_with(':');
            out.extend([(&rest[..1], LIST), (&rest[1..inner], if key { theme::BLUE } else { theme::GREEN })]);
            out.extend(end.map(|_| (&rest[inner..=inner], LIST)));
            rest = after;
            continue;
        }
        let sign = |c: char| matches!(c, '[' | ']' | '{' | '}' | ',' | ':' | '…') || c.is_whitespace();
        let end = rest.find(|x| x == '"' || sign(x) != sign(c)).unwrap_or(rest.len());
        let (part, after) = rest.split_at(end);
        let cut = after.starts_with('…');
        out.push((part, match part {
            _ if sign(c) => LIST,
            // (a key without quotes)
            _ if after.trim_start().starts_with(':') => theme::BLUE,
            _ if ["true", "false", "null"].iter().any(|w| *w == part || cut && w.starts_with(part)) => theme::MAUVE,
            _ if part.parse::<f64>().is_ok() && !c.is_alphabetic() || cut && (c == '-' || c.is_ascii_digit()) => theme::NUMBER,
            _ => return None,
        }));
        rest = after;
    }
    Some(out)
}

/// A cell of a CSV file: in quotes where it has to be.
pub fn csv_cell(s: &str) -> Cow<'_, str> {
    if s.contains([',', '"', '\n', '\r']) { Cow::Owned(format!("\"{}\"", s.replace('"', "\"\""))) } else { Cow::Borrowed(s) }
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

/// So many decimals of a number of this size mean something: 0.9999, 12.345, 123456.
fn meaning(v: f64) -> usize {
    if v <= 0.0 || !v.is_finite() {
        return 0;
    }
    let size = v.log10().floor() as i32;
    if size < 0 { (DIGITS - 2 - size) as usize } else { (DIGITS - 1 - size).max(0) as usize }
}

/// Whether this number has a decimal comma (or a point), where it can be told: the mark is in a
/// place where it can't group thousands, or the other one does that.
fn decimal_comma(s: &str) -> Option<bool> {
    let after = |at: usize| s[at + 1..].bytes().take_while(u8::is_ascii_digit).count();
    match (s.rfind('.'), s.rfind(',')) {
        (Some(p), Some(c)) => Some(c > p),
        (Some(p), None) if s.find('.') != Some(p) => Some(true),
        (None, Some(c)) if s.find(',') != Some(c) => Some(false),
        (Some(p), None) if after(p) != 3 => Some(false),
        (None, Some(c)) if after(c) != 3 => Some(true),
        _ => None,
    }
}

/// A number as it is written: what is before the point, after it, and a `%`.
struct Decimal<'a> {
    whole: &'a str,
    part: &'a str,
    after: &'a str,
}

impl<'a> Decimal<'a> {
    /// None: not written so (1e-5), or no number.
    fn of(s: &'a str, comma: bool) -> Option<Self> {
        if !is_number(s) || s.contains(['e', 'E']) {
            return None;
        }
        let body = s.trim_end_matches('%').trim_end();
        let (whole, part) = body.split_once(if comma { ',' } else { '.' }).unwrap_or((body, ""));
        Some(Decimal { whole, part, after: &s[body.len()..] })
    }

    /// With at most `places` decimals. (Digit by digit: as it is written, signs and all.)
    fn rounded(&self, places: usize) -> (String, String) {
        if self.part.len() <= places {
            return (self.whole.into(), self.part.into());
        }
        let mut digits: Vec<u8> = self.whole.bytes().chain(self.part.bytes().take(places)).collect();
        let mut carry = self.part.as_bytes()[places] >= b'5';
        for d in digits.iter_mut().rev().filter(|d| d.is_ascii_digit()) {
            if !carry {
                break;
            }
            carry = *d == b'9';
            *d = if carry { b'0' } else { *d + 1 };
        }
        if carry {
            let at = digits.iter().position(u8::is_ascii_digit).unwrap_or(digits.len());
            digits.insert(at, b'1');
        }
        let text = String::from_utf8_lossy(&digits).into_owned();
        let (whole, part) = text.split_at(text.len() - places);
        (whole.into(), part.into())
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

    const LOOK: Look = Look { shapes: &[], stats: None, measure: Measure::Average };

    fn table(s: &str) -> Table {
        Table::parse(s.into(), None, false).unwrap()
    }

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().trim_end().to_string()
    }

    fn rows(t: &Table, width: usize) -> Vec<String> {
        let l = t.layout_from(0, width, &LOOK);
        t.head(&l, width, &LOOK).iter().map(text).chain((0..t.len()).map(|n| text(&t.line(n, &l, &[])))).collect()
    }

    #[test]
    fn columns_line_up_and_numbers_stand_right() {
        let t = table("name,price,added\nlamp,12.5,2026-01-02\n\"chair, red\",,2026-01-03\n");
        assert_eq!(
            rows(&t, 60),
            [
                "name                  price  added", //
                "text        Ø 12.5, 1 empty  date",
                "lamp                   12.5  2026-01-02",
                "chair, red                   2026-01-03",
            ]
        );
        // (no room for how many are empty: the type alone)
        assert_eq!(rows(&t, 32)[1], "text        Ø 12.5  date");
        assert_eq!(t.columns.iter().zip(&t.stats).map(|(c, s)| (c.kind, s.empty)).collect::<Vec<_>>(), [(Type::Text, 0), (Type::Number, 1), (Type::Date, 0)]);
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
        assert_eq!(r[2], " 1  a long note abo…");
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
            many.layout_from(0, w, &LOOK);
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
    fn only_the_values_of_a_list_have_a_color() {
        let parts = |s: &str| list_parts(s).map(|p| p.into_iter().filter(|x| x.1 != LIST).map(|x| (x.0.to_string(), x.1)).collect::<Vec<_>>());
        let of = |l: &[(&str, ratatui::style::Color)]| Some(l.iter().map(|x| (x.0.to_string(), x.1)).collect::<Vec<_>>());
        assert_eq!(parts(r#"["copy:aac", 1.5, null]  "#), of(&[("copy:aac", theme::GREEN), ("1.5", theme::NUMBER), ("null", theme::MAUVE)]));
        assert_eq!(parts(r#"[{"a": "say \"hi\""}]"#), of(&[("a", theme::BLUE), (r#"say \"hi\""#, theme::GREEN)]));
        assert_eq!(parts("[]"), of(&[]));
        // cut anywhere
        assert_eq!(parts(r#"["copy:a…"#), of(&[("copy:a…", theme::GREEN)]));
        assert_eq!(parts("[12, tr…"), of(&[("12", theme::NUMBER), ("tr", theme::MAUVE)]));
        // texts that only begin like one
        assert!(list_parts("[draft] a name").is_none() && list_parts("name").is_none());
        // nothing is lost
        let s = r#"  [ "a", {"b": [1, "ü"]} ] "#;
        assert_eq!(list_parts(s).unwrap().iter().map(|p| p.0).collect::<String>(), s);
    }

    #[test]
    fn the_columns_that_dont_fit_are_gone_to() {
        let t = table(&format!("{}\n{}\n", (0..12).map(|i| format!("name{i}")).collect::<Vec<_>>().join(","), ["some words"; 12].join(",")));
        let l = t.layout_from(0, 50, &LOOK);
        let (x, w, col) = t.more(&l, 50, &[]).unwrap();
        assert_eq!((x + w, col), (50, l.len()));
        assert_eq!(t.page_from(col, 50, &LOOK), col);
        // the last ones: as many as fit
        let left = t.page_from(11, 50, &LOOK);
        let last = t.layout_from(left, 50, &LOOK);
        assert!(left < 11 && last.last().unwrap().0 == 11 && t.more(&last, 50, &[]).is_none());
    }

    #[test]
    fn a_value_is_found_by_the_name_of_its_column() {
        let t = table("price,amount,at\n123,5,18:12\n5,123,9:00\n1234,,18:30\n");
        for (word, rows) in [("price:123", vec![0, 2]), ("pri:12", vec![0, 2]), ("amount:123", vec![1]), ("amount:", vec![0, 1]), ("a:5", vec![0]), ("price:9", vec![]), ("none:5", vec![]), ("18:12", vec![0]), ("at:18:3", vec![2])] {
            assert_eq!(*t.rows_with(word), rows, "{word}");
        }
        assert_eq!(t.columns_with(Some(1), &["price:5".into()]), [0]);
        assert_eq!(t.matching(&["pri:123".into(), "18:30".into()], &[0, 1, 2]), [2]);
    }

    #[test]
    fn one_cell_is_changed_and_nothing_else() {
        let text = "a;b;c\r\n1; two ;\"th\"\"ree\"\r\n4;;6\r\n7\r\n";
        let t = table(text);
        let with = |row, col, new: &str| t.with_cell(row, col, new);
        assert_eq!(with(1, 1, "2").unwrap(), text.replace(" two ", " 2 "));
        assert_eq!(with(1, 2, "3").unwrap(), text.replace("\"th\"\"ree\"", "\"3\""), "stays in quotes");
        assert_eq!(with(2, 1, "x;y \"z\"").unwrap(), text.replace("4;;6", "4;\"x;y \"\"z\"\"\";6"));
        assert_eq!(with(2, 2, "").unwrap(), text.replace("4;;6", "4;;"));
        assert_eq!(with(0, 0, "name").unwrap(), text.replace("a;b", "name;b"));
        assert!(with(3, 1, "x").is_err(), "no such cell");
        // (a row that would be gone)
        assert!(table("a\n1\n2\n").with_cell(1, 0, "").is_err());
    }

    #[test]
    fn numbers_are_rounded_to_what_means_something() {
        let column = |cells: &[&str]| {
            let t = table(&format!("n;x\n{};a\n", cells.join(";a\n")));
            cells.iter().map(|c| t.number_cell(0, c)).collect::<Vec<_>>()
        };
        assert_eq!(column(&["0.123456789", "0.99996", "1", "0.5"]), ["0.1235", "1.0000", "1     ", "0.5   "]);
        assert_eq!(column(&["123.456789", "7.0001", "-99.99999"]), ["123.46", "7.00", "-100.00"]);
        // money stays, and whole numbers
        assert_eq!(column(&["123456.78", "0.99"]), ["123456.78", "0.99"]);
        assert_eq!(column(&["1234567", "1"]), ["1234567", "1"]);
        // small ones keep their digits, and one far smaller isn't nothing
        assert_eq!(column(&["0.00123456", "0.00234567"]), ["0.001235", "0.002346"]);
        assert_eq!(column(&["0.51234", "0.00000012", "0.0"]), ["0.5123", "1.2e-7", "0.0   "]);
        // as they are written: commas, groups, percent, others
        assert_eq!(column(&["1.234,5678", "12,3 %", "n/a", "1e-9"]), ["1.234,57", "12,3 % ", "n/a", "1e-9"]);
        // tiny ones with an exponent, too
        assert_eq!(column(&["0.0", "-2.1011181652234954E-16", "-5.626125846305561E-17", "2e-9"]), ["0.0", "-2.101e-16", "-5.626e-17", "2e-9"]);
        let t = table("n;x\n0.0;a\n-2.1011181652234954E-16;a\n-5.626125846305561E-17;a\n");
        assert!(t.columns[0].rounded && t.columns[0].width <= 12, "{}", t.columns[0].width);
        assert_eq!(t.about(0, &LOOK, 40), "Ø -8.879e-17");
        // (what adding up leaves of others is nothing)
        assert_eq!(table("n;x\n0.1;a\n0.2;a\n-0.3;a\n").about(0, &LOOK, 40), "Ø 0");
        // (a few big ones don't take the decimals of the rest)
        let mut many = vec!["0.123456"; 30];
        many.push("5000000.123456");
        assert_eq!(column(&many)[0], "0.1235");
    }

    #[test]
    fn below_the_names_is_what_the_numbers_come_to() {
        let t = table("n,t\n1,a\n2,b\n,c\n4,d\n");
        let below = |rows: Option<&[u32]>, measure, w| {
            let stats = rows.map(|r| t.stats_of(Some(r)));
            t.about(0, &Look { shapes: &[], stats: stats.as_deref(), measure }, w)
        };
        assert_eq!(below(None, Measure::Average, 40), "Ø 2.3333, 1 empty");
        assert_eq!(below(None, Measure::Average, 10), "Ø 2.3333");
        assert_eq!(below(None, Measure::Average, 5), "", "no number cut in the middle");
        assert_eq!(below(None, Measure::Sum, 40), "Σ 7, 1 empty");
        assert_eq!(below(None, Measure::Range, 8), "1 – 4");
        assert_eq!(below(Some(&[1, 3]), Measure::Sum, 40), "Σ 6");
        assert_eq!(below(Some(&[2]), Measure::Sum, 40), "1 empty");
        // big ones short where there isn't room
        let big = table("n;t\n4000000,25;a\n2180000,5;b\n");
        let sum = |w| big.about(0, &Look { measure: Measure::Sum, ..LOOK }, w);
        assert_eq!((sum(20), sum(10)), ("Σ 6180000,75".into(), "Σ 6,18M".into()));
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
        let w = |shapes: &[Shape]| t.layout_from(0, 50, &Look { shapes, ..LOOK }).iter().map(|l| l.1).collect::<Vec<_>>();
        assert!(w(&[])[1] < 39);
        assert_eq!(w(&[Shape::Fitting, Shape::Fitting, Shape::Closed])[1..], [39, 1]);
        assert_eq!(w(&[Shape::Closed, Shape::Full, Shape::Closed]), [1, 39, 1]);
        // the column asked for is on screen
        let many = table(&format!("{}\n{}\n", ["column-name"; 9].join(","), ["some-long-text"; 9].join(",")));
        assert_eq!([many.left_for(0, 0, 40, &LOOK), many.left_for(0, 8, 40, &LOOK), many.left_for(7, 3, 40, &LOOK), many.left_for(3, 4, 40, &LOOK)], [0, 7, 3, 3]);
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
        let at2 = std::time::Instant::now();
        t.stats_of(None);
        println!("sums: {:?}", at2.elapsed());
        let l = t.layout_from(0, 150, &LOOK);
        (0..60).for_each(|n| drop(t.line(t.len() / 2 + n, &l, &[])));
        println!("a screen: {:?}", at.elapsed());
    }
}
