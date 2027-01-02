//! JSON as a tree, for the preview.
//!
//! The file stays in memory as text, with 16 bytes noted for each value in it: where it and
//! its key start, where the values inside it end. All else is read from the text when it
//! shows. Comments, commas too many and keys without quotes (`.jsonc`, many configs) are let pass.
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::table::Table;
use crate::theme;

/// More values than this (160 MB of notes) aren't shown as a tree.
const MOST: usize = 10_000_000;
/// No key (a list's entries).
const NONE: u32 = u32::MAX;
/// So many rows are open to begin with, where there is as much.
const OPEN_ROWS: usize = 60;
/// ... and so many lines when the whole file is a table with others in it.
const NESTED_ROWS: usize = 40;
/// Entries looked at to tell whether a list is a table.
const SAMPLE: usize = 200;
/// Columns a table made from a list has at most.
const COLUMNS: usize = 200;
/// An only object in a list is a table of one row up to so many columns.
const ONE_ROW: usize = 16;
/// Lines are indented up to here.
const DEEPEST: u16 = 40;
/// So many rows of a table stand in the tree.
pub const TABLE_ROWS: usize = 10;
/// ... and so many more at a time.
pub const MORE_ROWS: usize = 200;
/// The bar at the start of a line: how much is in a value. What follows stands right beside it.
const BAR: usize = 2;
/// A list of plain values up to this long stands in a table's cell as it is.
const PLAIN_CELL: usize = 60;

/// A file shown as a tree, by its name.
pub fn is_json(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["json", "jsonl", "ndjson", "jsonc", "geojson"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Object,
    List,
    Text,
    Number,
    Word,
}

#[derive(Clone, Copy)]
struct Node {
    key: u32,
    start: u32,
    /// The first value after this one and all inside it.
    next: u32,
    /// Entries.
    count: u32,
}

pub struct Json {
    text: String,
    nodes: Vec<Node>,
    /// Several values one after the other (`.jsonl`): the first node is a list around them.
    pub many: bool,
    /// The whole file is a list whose rows have tables in them: it stands in the tree, as such a
    /// table anywhere else, for these to open in it.
    pub nests: bool,
    /// The lines it opens with.
    pub first: Vec<Row>,
    /// The first rows of the tables that stood in the tree so far.
    samples: Mutex<HashMap<u32, Arc<Table>>>,
}

/// How tables show in the tree.
const PLAIN_LOOK: crate::table::Look = crate::table::Look { shapes: &[], stats: None, measure: crate::table::Measure::Average };

/// How a value shows in the tree.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum How {
    Closed,
    /// With its entries; a table as its first rows.
    Open,
}

/// One line of the tree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    /// The value; in a table that of the row (of the first one that doesn't show yet).
    pub node: u32,
    /// The table this is a line of.
    pub table: u32,
    pub depth: u16,
    /// The depths at which a table, or what is open in a row of one, begins that this is in, a bit each: the ground gets brighter.
    grounds: u64,
    /// The innermost of them begins with this line.
    starts: bool,
    /// Those of them that end with this line.
    ends: u64,
    /// Of the names of a table: the columns in which something is open, a bit each.
    opened: u64,
    /// How many tables are in each other, at most, in the outermost one this is in.
    levels: u32,
    /// In a list: how wide the last number is.
    pad: u8,
    pub open: bool,
    /// Which entry of its parent.
    at: u32,
    pub part: Part,
}

impl Row {
    /// How many tables this is in.
    pub fn level(&self) -> u32 {
        self.grounds.count_ones()
    }

    /// The ground of this row where it is in so many tables.
    pub fn ground(&self, level: u32) -> Color {
        ground(level, self.levels)
    }

    pub fn is_ground(&self, c: Color) -> bool {
        (1..=self.levels).any(|l| self.ground(l) == c)
    }

    /// The color of its cells with more in them.
    pub fn nested_color(&self) -> Color {
        self.bright(theme::TEAL, 0.7)
    }

    /// The color of something in it: muted, but whole in what was opened inside a table, so that
    /// this stands out.
    fn bright(&self, c: Color, muted: f32) -> Color {
        match self.level() {
            0 => theme::blend(c, theme::BASE, muted),
            1 => theme::blend(c, self.ground(1), muted),
            _ => c,
        }
    }
}

/// What a line is of its value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// The key and the value.
    Value,
    /// A table in the tree: the names of its columns, a row, how many more there are.
    Names,
    Entry(u32),
    /// After so many.
    More(u32),
    /// An empty line after a table in another one, where all of its rows show: part of the other.
    Pad,
}

/// How much brighter than the outermost table the innermost one is.
const BRIGHTEST: f32 = 0.1;

/// The ground of a table in the tree with `levels` tables in each other: dark for the outermost
/// one, and up to the innermost one in even steps.
pub fn ground(level: u32, levels: u32) -> Color {
    let step = BRIGHTEST / levels.saturating_sub(1).max(1) as f32;
    theme::blend(Color::Rgb(255, 255, 255), theme::MANTLE, (step * level.saturating_sub(1) as f32).min(BRIGHTEST))
}

/// What is open, names and cells: bold, so the levels are seen at a glance.
pub const OPEN_COLOR: Color = theme::LAVENDER;

/// What a filter leaves: the values with the words, and what they are in.
#[derive(Default)]
pub struct Found {
    pub hits: HashSet<u32>,
    pub path: HashSet<u32>,
    /// What makes the last of the words a longer one that is in them, most often this one.
    pub more: String,
}

impl Json {
    /// Err: the line and why it isn't JSON.
    pub fn parse(text: String, many: bool) -> Result<Json, String> {
        let text = match text.strip_prefix('\u{feff}') {
            Some(t) => t.to_string(),
            None => text,
        };
        let read = |many: bool| {
            let mut p = Parser { b: text.as_bytes(), at: 0, nodes: Vec::new() };
            p.read(many).map_err(|why| format!("line {}: {why}", p.line())).map(|()| p.nodes)
        };
        // (several values in a .json, too; the error is that of the file as its name says)
        let (nodes, many) = match read(many) {
            Ok(n) => (n, many),
            Err(why) if !many && why.ends_with(AFTER) => (read(true).map_err(|_| why)?, true),
            Err(why) => return Err(why),
        };
        let mut j = Json { text, nodes, many, nests: false, first: Vec::new(), samples: Default::default() };
        j.nests = j.rows_have_tables();
        Ok(j)
    }

    /// The whole file.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether `o` has as many values, each in the same place: only what they are may differ.
    pub fn same_shape(&self, o: &Json) -> bool {
        self.nodes.len() == o.nodes.len() && self.nodes.iter().zip(&o.nodes).all(|(a, b)| (a.next, a.count, a.key == NONE) == (b.next, b.count, b.key == NONE))
    }

    /// The whole text with `new` as the value `n` (none that holds others), and nothing else
    /// changed. A text stays one; a number, `true` or `null` has to be written as JSON has them.
    pub fn with_value(&self, n: u32, new: &str) -> Result<String, String> {
        let plain = |s: &str| matches!(s, "true" | "false" | "null") || serde_json::from_str::<serde_json::Number>(s).is_ok();
        let old = self.raw(n);
        let typed = new.trim();
        let text = || serde_json::to_string(new).map_err(|e| e.to_string());
        let value = match self.kind(n) {
            Kind::Object | Kind::List => return Err("Not a single value".into()),
            Kind::Text => text()?,
            _ if plain(typed) => typed.to_string(),
            // (what could be anything)
            _ if old == "null" => text()?,
            Kind::Number => return Err(format!("{new} is no number as JSON has them (12.5, null)")),
            Kind::Word => return Err(format!("{new} is neither true, false nor null")),
        };
        let from = self.nodes[n as usize].start as usize;
        let all = [&self.text[..from], &value, &self.text[from + old.len()..]].concat();
        let j = Json::parse(all.clone(), self.many)?;
        if !self.same_shape(&j) || j.raw(n) != value {
            return Err("The file would be another one with this".into());
        }
        Ok(all)
    }

    /// Bytes in memory.
    pub fn weight(&self) -> usize {
        self.text.len() + self.nodes.len() * size_of::<Node>()
    }

    /// How many values there are.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn count(&self, n: u32) -> usize {
        self.nodes[n as usize].count as usize
    }

    pub fn kind(&self, n: u32) -> Kind {
        if n == 0 && self.many {
            return Kind::List;
        }
        match self.text.as_bytes()[self.nodes[n as usize].start as usize] {
            b'{' => Kind::Object,
            b'[' => Kind::List,
            b'"' => Kind::Text,
            b'-' | b'0'..=b'9' => Kind::Number,
            _ => Kind::Word,
        }
    }

    /// How many values a line stands for that no other line shows: none for a plain value or
    /// one that is open, as what is in it follows.
    fn behind(&self, r: &Row) -> usize {
        match r.part {
            Part::Value if r.open || !self.opens(r.node) => 0,
            Part::Value => self.inside(r.node),
            Part::Names | Part::Pad => 0,
            Part::Entry(_) if r.open => 0,
            Part::Entry(_) => self.inside(r.node),
            // (from the first that doesn't show to the end of the table)
            Part::More(_) => (self.nodes[r.table as usize].next - r.node) as usize,
        }
    }

    /// How many values are in `n`, at any depth.
    pub fn inside(&self, n: u32) -> usize {
        (self.nodes[n as usize].next - n) as usize
    }

    /// An object or a list with something in it.
    pub fn opens(&self, n: u32) -> bool {
        self.count(n) > 0
    }

    pub fn children(&self, n: u32) -> impl Iterator<Item = u32> + '_ {
        let end = self.nodes[n as usize].next;
        let mut at = n + 1;
        std::iter::from_fn(move || {
            (at < end).then(|| {
                let c = at;
                at = self.nodes[c as usize].next;
                c
            })
        })
    }

    /// What `n` is in, the outermost first, without `n`.
    pub fn parents(&self, n: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut at = 0;
        while at != n {
            out.push(at);
            let Some(c) = self.children(at).find(|&c| n < self.nodes[c as usize].next) else { break };
            at = c;
        }
        out
    }

    /// The key as it is meant, escapes resolved. Empty: an entry of a list.
    pub fn key(&self, n: u32) -> Cow<'_, str> {
        match self.nodes[n as usize].key {
            NONE => Cow::Borrowed(""),
            at => unquoted(self.token(at as usize)),
        }
    }

    /// A value as it is in the file.
    pub fn raw(&self, n: u32) -> &str {
        if n == 0 && self.many {
            return &self.text;
        }
        let from = self.nodes[n as usize].start as usize;
        if !matches!(self.kind(n), Kind::Object | Kind::List) {
            return self.token(from);
        }
        let mut p = Parser { b: self.text.as_bytes(), at: from, nodes: Vec::new() };
        let mut depth = 0;
        loop {
            p.skip();
            match p.b.get(p.at) {
                Some(b'{' | b'[') => depth += 1,
                Some(b'}' | b']') => depth -= 1,
                Some(b'"') => {
                    p.at = string_end(p.b, p.at).unwrap_or(p.b.len());
                    continue;
                }
                Some(_) => {}
                None => return &self.text[from..],
            }
            p.at += 1;
            if depth == 0 {
                return &self.text[from..p.at];
            }
        }
    }

    /// The color of a plain value: by its kind.
    pub fn color(&self, n: u32) -> Color {
        match self.kind(n) {
            Kind::Text => theme::GREEN,
            Kind::Number => theme::NUMBER,
            Kind::Word => theme::MAUVE,
            _ => theme::OVERLAY0,
        }
    }

    /// A value to copy: text without its quotes, all else as it is in the file.
    pub fn value(&self, n: u32) -> String {
        match self.kind(n) {
            Kind::Text => unquoted(self.raw(n)).into_owned(),
            _ => self.raw(n).trim_end().to_string(),
        }
    }

    /// The text, number or word that starts at `from`.
    fn token(&self, from: usize) -> &str {
        let b = self.text.as_bytes();
        let end = match b[from] {
            b'"' => string_end(b, from).unwrap_or(b.len()),
            _ => word_end(b, from),
        };
        &self.text[from..end]
    }

    /// The line in the file (from 0).
    pub fn line_of(&self, n: u32) -> usize {
        let node = self.nodes[n as usize];
        let at = if node.key == NONE { node.start } else { node.key };
        newlines(&self.text.as_bytes()[..at as usize])
    }

    /// The lines of several rows, which come in the order of the file.
    pub fn lines_of(&self, rows: &[Row]) -> Vec<usize> {
        let (mut line, mut from) = (0, 0);
        rows.iter()
            .map(|r| {
                let node = self.nodes[r.node as usize];
                let at = if node.key == NONE { node.start } else { node.key } as usize;
                line += newlines(&self.text.as_bytes()[from..at]);
                from = at;
                line
            })
            .collect()
    }

    /// The value whose line is the last one up to `line`.
    pub fn at_line(&self, line: usize) -> u32 {
        let start = match line {
            0 => 0,
            _ => self.text.bytes().enumerate().filter(|(_, b)| *b == b'\n').nth(line - 1).map_or(self.text.len(), |(i, _)| i + 1),
        };
        let end = self.text[start..].find('\n').map_or(self.text.len(), |i| start + i);
        // (the first one that starts in the line, else the one before)
        let place = |n: &Node| if n.key == NONE { n.start } else { n.key } as usize;
        let first = self.nodes.partition_point(|n| place(n) < start);
        let in_it = self.nodes.get(first).is_some_and(|n| place(n) < end);
        (if in_it { first } else { first.saturating_sub(1) }) as u32
    }

    /// The way to a value as jq writes it: `.items[3].name`.
    pub fn path(&self, n: u32) -> String {
        let way = self.parents(n);
        let mut out = String::new();
        for (i, &p) in way.iter().enumerate() {
            let c = way.get(i + 1).copied().unwrap_or(n);
            if self.kind(p) == Kind::List {
                let at = self.children(p).position(|x| x == c).unwrap_or(0);
                out += &format!("{}[{at}]", if i == 0 { "." } else { "" });
                continue;
            }
            let key = self.key(c);
            let plain = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if plain {
                out += &format!(".{key}");
            } else {
                out += &format!("{}[{}]", if i == 0 { "." } else { "" }, serde_json::to_string(&key).unwrap_or_default());
            }
        }
        if out.is_empty() { ".".into() } else { out }
    }

    /// A list of similar objects, one of lists of the same length, or an object of similar
    /// objects (by an id, say): better looked at as a table.
    pub fn is_rows(&self, n: u32) -> bool {
        let count = self.count(n);
        // an only object: as the lists beside it with more (a whole file stays a tree)
        if count == 1 && n != 0 && self.kind(n) == Kind::List {
            return self.children(n).all(|c| self.kind(c) == Kind::Object && self.opens(c) && self.columns_up_to(c, ONE_ROW + 1) <= ONE_ROW);
        }
        // (without what stands for nothing: an empty row)
        let nothing = |c: u32| !self.opens(c) && (self.kind(c) == Kind::Object || self.raw(c) == "null");
        let sample: Vec<u32> = match self.kind(n) {
            Kind::Object | Kind::List if count >= 2 => self.children(n).take(SAMPLE).filter(|&c| !nothing(c)).collect(),
            _ => return false,
        };
        let all = |k: Kind| sample.iter().all(|&c| self.kind(c) == k && self.opens(c));
        // how much of a full table the objects fill
        let filled = || {
            let mut names: HashSet<&str> = HashSet::new();
            let mut keys = 0;
            for c in sample.iter().flat_map(|&c| self.children(c)) {
                names.insert(self.token(self.nodes[c as usize].key as usize).trim_matches('"'));
                keys += 1;
            }
            keys as f32 / (names.len() * sample.len()).max(1) as f32
        };
        match self.kind(n) {
            Kind::List if sample.len() >= 2 && all(Kind::Object) => filled() >= 0.5,
            Kind::List if sample.len() >= 2 && all(Kind::List) => {
                let wide = self.count(sample[0]);
                let plain = |c: u32| self.children(c).all(|x| !matches!(self.kind(x), Kind::Object | Kind::List));
                (2..=COLUMNS).contains(&wide) && sample.iter().all(|&c| self.count(c) == wide && plain(c))
            }
            Kind::Object if sample.len() >= 3 && all(Kind::Object) => filled() >= 0.6,
            _ => false,
        }
    }

    /// The entries of `n` as rows, objects inside them as columns (`size.w`).
    pub fn table(&self, n: u32) -> Table {
        self.table_of(n, usize::MAX)
    }

    /// How many columns an object takes with those inside it, counted up to `most`.
    fn columns_up_to(&self, n: u32, most: usize) -> usize {
        let mut sum = 0;
        for c in self.children(n) {
            if sum >= most {
                break;
            }
            sum += if self.kind(c) == Kind::Object && self.opens(c) { self.columns_up_to(c, most - sum) } else { 1 };
        }
        sum
    }

    /// Most rows of the file as a table have one in a cell (a log stays the table it is).
    fn rows_have_tables(&self) -> bool {
        if self.many || !self.opens(0) || !self.is_rows(0) {
            return false;
        }
        let rows: Vec<u32> = self.children(0).take(SAMPLE).filter(|&c| self.opens(c)).collect();
        2 * rows.iter().filter(|&&c| self.nested(c).into_iter().any(|n| self.is_rows(n))).count() >= rows.len()
    }

    /// The first rows of a table, at least so many, to stand in the tree.
    fn sample(&self, n: u32, rows: usize) -> Option<Arc<Table>> {
        let mut made = self.samples.lock().ok()?;
        if made.get(&n).is_none_or(|t| t.len() < rows.min(self.count(n))) {
            made.insert(n, Arc::new(self.table_of(n, rows.max(TABLE_ROWS))));
        }
        made.get(&n).cloned()
    }

    fn table_of(&self, n: u32, most: usize) -> Table {
        let keyed = self.kind(n) == Kind::Object;
        let mut made = Made { json: self, names: Vec::new(), known: HashMap::new(), left_out: HashSet::new(), cells: Vec::new() };
        if keyed {
            made.names.push("key".into());
        }
        let mut body = String::new();
        let mut rows = Vec::with_capacity(self.count(n).min(most) + 1);
        let (mut line, mut counted) = (0, 0);
        for c in self.children(n).take(most) {
            let node = self.nodes[c as usize];
            let at = if node.key == NONE { node.start } else { node.key } as usize;
            line += newlines(&self.text.as_bytes()[counted..at]);
            counted = at;
            rows.push((body.len(), line));
            made.cells.clear();
            made.cells.resize(made.names.len(), Cow::Borrowed(""));
            if keyed {
                made.cells[0] = self.key(c);
            }
            made.add(c, 0, 0);
            for (i, cell) in made.cells.iter().enumerate() {
                if i > 0 {
                    body.push(Table::UNIT as char);
                }
                push_cell(&mut body, cell);
            }
            body.push('\n');
        }
        let mut text = String::with_capacity(body.len() + 256);
        for (i, name) in made.names.iter().enumerate() {
            if i > 0 {
                text.push(Table::UNIT as char);
            }
            push_cell(&mut text, name);
        }
        text.push('\n');
        let head = text.len();
        text += &body;
        Table::from_rows(text, std::iter::once((0, 0)).chain(rows.into_iter().map(|(at, line)| (at + head, line))), made.left_out.len(), most < usize::MAX)
    }

    /// The value behind a cell of [`Json::table`]: the entry its row is, and the column's name.
    pub fn cell(&self, entry: u32, column: &str) -> Option<u32> {
        if self.kind(entry) == Kind::List {
            return self.children(entry).nth(column.parse().ok()?);
        }
        // (a key may have a point in it)
        fn down(j: &Json, n: u32, name: &str) -> Option<u32> {
            j.children(n).find_map(|c| {
                let key = j.key(c);
                let rest = name.strip_prefix(&*crate::table::shown(&key))?;
                if rest.is_empty() { Some(c) } else { down(j, c, rest.strip_prefix('.')?) }
            })
        }
        down(self, entry, column)
    }

    /// What is open to begin with: the outer levels, as far as they fit a screen. Lists of
    /// plain values stay closed: their line says what is in them.
    pub fn first_open(&self) -> HashSet<u32> {
        let mut open = HashSet::from([0]);
        if self.nests {
            // (all of its rows, if what is in them fits on a screen)
            let lines = |n: u32| match self.nested(n)[..] {
                [x] if self.is_rows(x) => self.count(x).min(TABLE_ROWS) + 3,
                ref l => l.len() + 1,
            };
            let rows = self.count(0);
            if rows <= TABLE_ROWS && rows + self.children(0).map(lines).sum::<usize>() <= NESTED_ROWS {
                open.extend(self.children(0));
            }
            return open;
        }
        let mut rows = self.count(0);
        let mut level: Vec<u32> = self.children(0).take(OPEN_ROWS).collect();
        while !level.is_empty() && rows < OPEN_ROWS {
            let mut next = Vec::new();
            for n in level {
                let table = self.is_rows(n);
                let takes = if table { self.count(n).min(TABLE_ROWS) + 2 } else { self.count(n) };
                let plain = || self.kind(n) == Kind::List && self.children(n).all(|c| !self.opens(c));
                if !self.opens(n) || rows + takes > OPEN_ROWS || plain() {
                    continue;
                }
                open.insert(n);
                rows += takes;
                if !table {
                    next.extend(self.children(n));
                }
            }
            level = next;
        }
        open
    }

    /// The lines of the tree. Of what is in `found.path` only what was found shows.
    pub fn rows(&self, open: impl Fn(u32) -> How, found: Option<&Found>) -> Vec<Row> {
        self.rows_up_to(open, |_| TABLE_ROWS, found)
    }

    /// ... with so many rows of each table.
    pub fn rows_up_to(&self, open: impl Fn(u32) -> How, shown: impl Fn(u32) -> usize, found: Option<&Found>) -> Vec<Row> {
        /// Values that are to get their lines.
        enum What {
            /// Those next to each other up to this one.
            Until(u32),
            /// Those in a row of a table.
            Some(std::vec::IntoIter<u32>),
            /// The rows of a table: itself and how many.
            Table(u32, usize),
        }
        struct Level {
            what: What,
            next: u32,
            at: u32,
            pad: u8,
            only_found: bool,
            depth: u16,
            grounds: u64,
        }
        let in_path = |n: u32| found.is_some_and(|f| f.path.contains(&n));
        let level = |n: u32, depth: u16, grounds: u64| {
            let pad = if self.kind(n) == Kind::List { self.count(n).saturating_sub(1).to_string().len() } else { 0 };
            Level { what: What::Until(self.nodes[n as usize].next), next: n + 1, at: 0, pad: pad as u8, only_found: in_path(n), depth, grounds }
        };
        let table = |n: u32, depth: u16, grounds: u64, out: &mut Vec<Row>| {
            let grounds = grounds | 1 << depth.min(DEEPEST);
            let rows = shown(n);
            if rows > TABLE_ROWS {
                _ = self.sample(n, rows);
            }
            out.push(Row { node: n, table: n, depth, grounds, starts: false, ends: 0, opened: 0, levels: 0, pad: 0, open: false, at: 0, part: Part::Names });
            Level { what: What::Table(n, rows), next: n + 1, at: 0, pad: 0, only_found: false, depth, grounds }
        };
        // an empty line after what began at `from`, on the ground of the table around it; those
        // that end together have one for all, around the outermost of them
        let pad_after = |out: &mut Vec<Row>, depth: u16, grounds: u64, from: u16| {
            let around = grounds & !(1 << from.min(DEEPEST));
            let Some(last) = out.last().copied().filter(|_| around != 0) else { return };
            if last.part == Part::Pad {
                out.pop();
            }
            out.push(Row { node: last.node, table: last.table, depth, grounds: around, starts: false, ends: 0, opened: 0, levels: 0, pad: 0, open: false, at: 0, part: Part::Pad });
        };
        let mut out = Vec::new();
        if found.is_some_and(|f| f.hits.is_empty()) {
            return out;
        }
        let mut stack = vec![if self.nests && !in_path(0) { table(0, 0, 0, &mut out) } else { level(0, 0, 0) }];
        while let Some(top) = stack.last_mut() {
            let (n, at, depth, grounds) = (top.next, top.at, top.depth, top.grounds);
            top.at += 1;
            let n = match &mut top.what {
                What::Until(end) if n < *end => n,
                What::Some(nodes) => match nodes.next() {
                    Some(n) => n,
                    None => {
                        pad_after(&mut out, depth, grounds, depth - 1);
                        stack.pop();
                        continue;
                    }
                },
                What::Table(t, rows) if (at as usize) < self.count(*t) => {
                    let row = Row { node: n, table: *t, depth, grounds, starts: false, ends: 0, opened: 0, levels: 0, pad: 0, open: false, at, part: Part::More(at) };
                    if at as usize >= *rows {
                        out.push(row);
                        stack.pop();
                        continue;
                    }
                    top.next = self.nodes[n as usize].next;
                    let nested = if self.opens(n) && open(n) != How::Closed { self.nested(n) } else { Vec::new() };
                    // (an only table: its column says what it is)
                    out.push(Row { open: !nested.is_empty(), part: Part::Entry(at), ..row });
                    match nested[..] {
                        [] => {}
                        [x] if self.is_rows(x) => stack.push(table(x, depth + 1, grounds, &mut out)),
                        // (one further in: on a ground of their own, with an edge)
                        _ => stack.push(Level { what: What::Some(nested.into_iter()), next: 0, at: 0, pad: 0, only_found: false, depth: depth + 2, grounds: grounds | 1 << (depth + 1).min(DEEPEST) }),
                    }
                    continue;
                }
                What::Table(..) => {
                    pad_after(&mut out, depth, grounds, depth);
                    stack.pop();
                    continue;
                }
                _ => {
                    stack.pop();
                    continue;
                }
            };
            top.next = self.nodes[n as usize].next;
            if top.only_found && found.is_some_and(|f| !f.hits.contains(&n) && !f.path.contains(&n)) {
                continue;
            }
            let how = if self.opens(n) { open(n) } else { How::Closed };
            out.push(Row { node: n, table: n, depth, grounds, starts: false, ends: 0, opened: 0, levels: 0, pad: top.pad, open: how != How::Closed, at, part: Part::Value });
            // a table: its first rows, unless only what was found in it is to show
            if how == How::Open && self.is_rows(n) && !in_path(n) {
                stack.push(table(n, depth + 1, grounds, &mut out));
            } else if how == How::Open {
                stack.push(level(n, depth + 1, grounds));
            }
        }
        let mut outermost = 0;
        for i in 0..out.len() {
            let goes_on = out.get(i + 1).map_or(0, |r| r.grounds);
            out[i].ends = out[i].grounds & !goes_on;
            out[i].starts = out[i].grounds & !i.checked_sub(1).map_or(0, |i| out[i].grounds) != 0;
            // (known at the end of the outermost table: how many are in each other)
            if out[i].starts && out[i].level() == 1 {
                outermost = i;
            }
            if out[i].grounds != 0 && goes_on == 0 {
                let levels = out[outermost..=i].iter().map(|r| r.level()).max().unwrap_or(1);
                out[outermost..=i].iter_mut().for_each(|r| r.levels = levels);
            }
            let row = out[i];
            if let (Part::Entry(at), true) = (row.part, row.open)
                && let Some(names) = out[..i].iter().rposition(|r| r.part == Part::Names && r.table == row.table)
                && let Some(t) = self.sample(row.table, at as usize + 1)
            {
                let open = (0..t.columns.len().min(64)).filter(|&c| t.cell(at as usize, c).starts_with("▸ "));
                out[names].opened |= open.fold(0, |bits, c| bits | 1 << c);
            }
        }
        out
    }

    /// What is in the row `n` of a table and its cells don't show whole.
    pub fn nested(&self, n: u32) -> Vec<u32> {
        let mut out = Vec::new();
        self.add_nested(n, 0, &mut out);
        out
    }

    fn add_nested(&self, n: u32, depth: usize, out: &mut Vec<u32>) {
        for c in self.children(n).filter(|&c| self.opens(c)) {
            if self.is_flat(c, depth) {
                self.add_nested(c, depth + 1, out);
            } else if self.whole_cell(c).is_none() {
                out.push(c);
            }
        }
    }

    /// An object in a row, `depth` deep in it, whose keys are columns of the table.
    fn is_flat(&self, n: u32, depth: usize) -> bool {
        self.kind(n) == Kind::Object && (1..=12).contains(&self.count(n)) && depth < 3
    }

    /// A short list of plain values, as a cell shows it.
    fn whole_cell(&self, n: u32) -> Option<String> {
        let raw = self.raw(n);
        let plain = raw.len() <= PLAIN_CELL * 4 && self.children(n).all(|c| !self.opens(c));
        plain.then(|| compact(raw)).filter(|s| s.len() <= PLAIN_CELL)
    }

    /// The values with all of `words` (lower case) in them and the keys they are in: at least
    /// one of them in its own key or value.
    pub fn find(&self, words: &[String]) -> Found {
        let mut found = Found::default();
        let all = words.len().min(64);
        let all_bits = if all == 64 { u64::MAX } else { (1 << all) - 1 };
        let bits = |s: &str| {
            let s = if s.contains('\\') { unquoted(s) } else { Cow::Borrowed(s) };
            words.iter().take(64).enumerate().filter(|(_, w)| has(&s, w)).fold(0u64, |b, (i, _)| b | 1 << i)
        };
        // (`name:value`: in the value of such a key, also in a list there)
        let attributes: Vec<(u64, &str, &str)> = words.iter().take(64).enumerate().filter_map(|(i, w)| crate::table::attribute(w).map(|(name, value)| (1 << i, name, value))).collect();
        // (what the values around have: where they end, which words, which value)
        let mut stack: Vec<(u32, u64, u32)> = Vec::new();
        for n in 1..self.nodes.len() as u32 {
            while stack.last().is_some_and(|s| n >= s.0) {
                stack.pop();
            }
            let node = self.nodes[n as usize];
            let mut own = if node.key == NONE { 0 } else { bits(self.token(node.key as usize).trim_matches('"')) };
            if node.next == n + 1 && !matches!(self.kind(n), Kind::Object | Kind::List) {
                own |= bits(self.token(node.start as usize).trim_matches('"'));
            }
            if !attributes.is_empty()
                && let Some(named) = std::iter::once(n).chain(stack.iter().rev().map(|s| s.2)).find(|&x| self.nodes[x as usize].key != NONE)
                && (named == n || self.kind(named) == Kind::List)
            {
                let (key, plain) = (self.key(named), !matches!(self.kind(n), Kind::Object | Kind::List));
                let value = if plain { unquoted(self.token(node.start as usize)) } else { Cow::Borrowed("") };
                for (bit, name, text) in &attributes {
                    if has(&key, name) && if text.is_empty() { named == n } else { plain && has(&value, text) } {
                        own |= bit;
                    }
                }
            }
            let with = own | stack.last().map_or(0, |s| s.1);
            if own != 0 && with == all_bits {
                found.hits.insert(n);
                found.path.insert(0);
                // (from the inside out: the rest is in already)
                for s in stack.iter().rev() {
                    if !found.path.insert(s.2) {
                        break;
                    }
                }
            }
            if node.next > n + 1 {
                stack.push((node.next, with, n));
            }
        }
        found.more = words.last().map_or(String::new(), |w| match crate::table::attribute(w) {
            Some((_, "")) => String::new(),
            Some((_, value)) => self.longer(&found.hits, value),
            None => self.longer(&found.hits, w),
        });
        found
    }

    /// `word` (lower case) begins a longer word in these keys and values: the rest of the one
    /// that is there most often (of the first thousands). Words begin after other characters,
    /// and with a capital (`lastName`).
    fn longer(&self, hits: &HashSet<u32>, word: &str) -> String {
        const LOOKED_AT: usize = 5000;
        let mut nodes: Vec<u32> = hits.iter().copied().collect();
        nodes.sort_unstable();
        nodes.truncate(LOOKED_AT);
        let part = |c: char| c.is_alphanumeric() || c == '_';
        // (how often, and in which order they came)
        let mut ends: HashMap<String, (usize, usize)> = HashMap::new();
        for n in nodes {
            let value = if self.opens(n) { "" } else { self.raw(n) };
            for text in [&*self.key(n), value] {
                let chars: Vec<char> = text.chars().take(300).collect();
                for i in 0..chars.len() {
                    let begins = i == 0 || !part(chars[i - 1]) || chars[i].is_uppercase() && !chars[i - 1].is_uppercase();
                    let mut rest = chars[i..].iter();
                    if !begins || !word.chars().all(|w| rest.next().is_some_and(|c| c.to_lowercase().eq(std::iter::once(w)))) {
                        continue;
                    }
                    let end: String = rest.take_while(|c| part(**c)).collect();
                    if !end.is_empty() {
                        let order = ends.len();
                        ends.entry(end).or_insert((0, order)).0 += 1;
                    }
                }
            }
        }
        ends.into_iter().max_by_key(|(_, (count, order))| (*count, std::cmp::Reverse(*order))).map_or(String::new(), |e| e.0)
    }

    /// A line of the tree, cut at `width`: how much is in it, its key and its value, or what is
    /// in a closed one; or a part of a table.
    pub fn line(&self, r: &Row, width: usize) -> Line<'static> {
        if r.grounds == 0 {
            return self.line_plain(r, width);
        }
        // each column by itself (the second one of a wide letter empty), with the grounds of the
        // tables it is in, each from where that begins to the right edge
        let line = self.line_plain(r, width.saturating_sub(usize::from(r.part == Part::Value)));
        let mut cells: Vec<(String, Style)> = Vec::with_capacity(width);
        for s in &line.spans {
            for c in s.content.chars() {
                match c.width().unwrap_or(0) {
                    0 => if let Some(last) = cells.last_mut() { last.0.push(c) },
                    w => {
                        cells.push((c.into(), s.style));
                        cells.extend((1..w).map(|_| (String::new(), s.style)));
                    }
                }
            }
        }
        cells.resize(width, (" ".into(), Style::default()));
        let first = BAR;
        let level_at = |x: usize| (r.grounds & (u64::MAX >> (63 - ((x - first) / 2).min(63)))).count_ones();
        let on = |level: u32| if level > 0 { Style::default().bg(r.ground(level)) } else { Style::default() };
        for (x, c) in cells.iter_mut().enumerate().skip(first) {
            if c.1.bg.is_none() {
                c.1 = c.1.patch(on(level_at(x)));
            }
        }
        if let Some([top_left, top_right, low_left, low_right]) = theme::corners() {
            let level = r.level();
            let mut corner = |x: usize, sign: &str, level: u32, around: u32| {
                if let Some(c) = cells.get_mut(x) {
                    *c = (sign.into(), on(around).fg(r.ground(level)));
                }
            };
            if r.starts {
                let from = first + 2 * r.grounds.ilog2() as usize;
                corner(from, top_left, level, level - 1);
                corner(width - 1, top_right, level, level - 1);
            }
            if r.ends != 0 {
                for bit in (0..64).filter(|b| r.ends >> b & 1 == 1) {
                    let x = first + 2 * bit;
                    let level = level_at(x);
                    corner(x, low_left, level, level - 1);
                }
                corner(width - 1, low_right, level, level - r.ends.count_ones());
            }
            if r.open && r.part != Part::Value {
                // each open cell, as a tab on what is below
                let tab = r.ground(level + 1);
                let is_tab: Vec<bool> = cells.iter().map(|c| c.1.bg == Some(tab)).collect();
                for x in 1..width {
                    let sign = match (is_tab[x - 1], is_tab[x]) {
                        (false, true) => Some((x - 1, top_left)),
                        (true, false) => Some((x, top_right)),
                        _ => None,
                    };
                    if let Some((x, sign)) = sign {
                        cells[x] = (sign.into(), on(level).fg(tab));
                    }
                }
            }
        }
        let mut spans: Vec<Span> = Vec::new();
        for (text, style) in cells {
            match spans.last_mut() {
                Some(s) if s.style == style => s.content.to_mut().push_str(&text),
                _ => spans.push(Span::styled(text, style)),
            }
        }
        Line::from(spans)
    }

    fn line_plain(&self, r: &Row, width: usize) -> Line<'static> {
        let shade = |c: Color, k: f32| Style::default().fg(theme::blend(c, theme::BASE, k));
        let faint = Style::default().fg(theme::OVERLAY0);
        let n = r.node;
        let inside = self.opens(n);
        // (every line has one; the root of the share, so that a twentieth is still to be seen)
        let share = (self.behind(r) as f64 / self.inside(0) as f64).sqrt();
        let bar = crate::ui::size_bar((share * 1000.0) as u64, 1000, BAR);
        let bar = if bar.trim().is_empty() { format!("{:<BAR$}", '▏') } else { bar };
        let mut spans = vec![Span::styled(bar, shade(theme::SAPPHIRE, 0.3))];
        // (one each: the ground may change at any)
        spans.extend((0..r.depth.min(DEEPEST)).map(|_| Span::raw("  ")));
        if r.part != Part::Value {
            let used: usize = spans.iter().map(|s| s.width()).sum();
            spans.extend(self.table_line(r, width.saturating_sub(used)));
            return Line::from(spans);
        }
        let mark = if !inside { "  " } else if r.open { "▾ " } else { "▸ " };
        spans.push(Span::styled(mark, faint));
        if self.nodes[n as usize].key == NONE {
            spans.push(Span::styled(format!("{:>1$}", r.at, r.pad as usize), faint));
        } else {
            let key = crate::table::shown(&self.key(n)).into_owned();
            let style = Style::default().fg(if inside { OPEN_COLOR } else { theme::BLUE });
            spans.push(Span::styled(key, if r.open { style.add_modifier(Modifier::BOLD) } else { style }));
        }
        let used: usize = spans.iter().map(|s| s.width()).sum();
        if inside {
            if !r.open {
                // (the space, and the ends of the capsule)
                let (mut count, mut what) = self.brief_parts(n, width.saturating_sub(used + 3));
                // (a single one is seen without its count)
                if self.count(n) == 1 && !count.is_empty() {
                    what = self.brief_parts(n, (width + count.width()).saturating_sub(used + 1)).1;
                    count.clear();
                }
                spans.push(Span::raw(" "));
                if !count.is_empty() {
                    let white = |k: f32| theme::blend(Color::Rgb(255, 255, 255), theme::BASE, k);
                    let ground = white(0.3);
                    let [left, right] = theme::icons().caps;
                    let end = Style::default().fg(ground);
                    spans.extend([Span::styled(left, end), Span::styled(count.trim_end().to_string(), Style::default().fg(white(0.9)).bg(ground).add_modifier(Modifier::BOLD)), Span::styled(right, end), Span::raw(" ")]);
                }
                let closed = if r.level() > 1 { 0.7 } else { 0.5 };
                spans.extend(what.into_iter().map(|(text, kind)| {
                    let style = match kind {
                        Some(Kind::Text) => shade(theme::GREEN, closed),
                        Some(Kind::Number) => shade(theme::NUMBER, closed),
                        Some(Kind::Word) => shade(theme::MAUVE, closed),
                        _ => faint,
                    };
                    Span::styled(text, style)
                }));
            }
            return Line::from(spans);
        }
        let color = match self.kind(n) {
            Kind::Text => theme::GREEN,
            Kind::Number => theme::NUMBER,
            Kind::Word => theme::MAUVE,
            // (an empty one, as the others that could hold something)
            k => {
                spans.push(Span::raw(" "));
                spans.push(Span::styled(if k == Kind::Object { "{}" } else { "[]" }, faint));
                return Line::from(spans);
            }
        };
        spans.push(Span::raw(" "));
        let room = width.saturating_sub(used + 1);
        // (the color tells a text from a number; an empty one shows its quotes)
        let raw = self.raw(n);
        let text = match self.kind(n) {
            Kind::Text if raw.len() > 1 << 16 => Cow::Borrowed(&raw[1..]),
            Kind::Text if raw.len() > 2 => unquoted(raw),
            _ => Cow::Borrowed(raw),
        };
        // (only as much of a long text as may show)
        let end = text.char_indices().nth(room + 1).map_or(text.len(), |x| x.0);
        spans.push(Span::styled(cut(&crate::table::shown(&text[..end]), room), Style::default().fg(r.bright(color, 0.7))));
        Line::from(spans)
    }

    /// Where the value starts in the line of a single one.
    pub fn value_at(&self, r: &Row) -> usize {
        let name = if self.nodes[r.node as usize].key == NONE { r.at.to_string().len().max(r.pad as usize) } else { crate::table::shown(&self.key(r.node)).width() };
        BAR + 2 * usize::from(r.depth.min(DEEPEST)) + 2 + name + 1
    }

    /// A line of a table that stands in the tree.
    fn table_line(&self, r: &Row, width: usize) -> Vec<Span<'static>> {
        if r.part == Part::Pad {
            return Vec::new();
        }
        let least = if let Part::Entry(i) = r.part { i as usize + 1 } else { 1 };
        let Some(t) = self.sample(r.table, least) else { return Vec::new() };
        let look = PLAIN_LOOK;
        let room = width.saturating_sub(2);
        let layout = t.layout_from(0, room, &look);
        let (line, strength) = match r.part {
            Part::Names => (t.head(&layout, room, &look)[0].clone(), 0.5),
            Part::Entry(i) => (t.line(i as usize, &layout, &[]), 0.7),
            _ => {
                let left = self.count(r.table).saturating_sub(r.at as usize);
                let n = |n: usize| crate::ui::group_digits(n as u64);
                let text = if left > MORE_ROWS { format!("▸ show {} of {} more…", n(MORE_ROWS), n(left)) } else { format!("▸ show {} more…", n(left)) };
                (Line::styled(text, Style::default().fg(theme::SUBTEXT)), 0.7)
            }
        };
        let mut spans = vec![Span::raw(" ")];
        for (k, mut s) in line.spans.into_iter().enumerate() {
            s.style = line.style.patch(s.style);
            // (a list: each of its values in its color, the rest faint)
            if matches!(r.part, Part::Entry(_)) && k % 2 == 0 {
                let parts = crate::table::in_colors(s.clone());
                if parts.len() > 1 || s.style.fg == Some(theme::OVERLAY0) {
                    spans.extend(parts.into_iter().map(|mut p| {
                        p.style.fg = p.style.fg.map(|c| if c == theme::OVERLAY0 { c } else { r.bright(c, strength) });
                        p
                    }));
                    continue;
                }
            }
            s.style.fg = s.style.fg.map(|c| if matches!(r.part, Part::Entry(_)) { r.bright(c, strength) } else if r.part == Part::Names && k % 2 == 0 && k / 2 < layout.len() { theme::blend(theme::LAVENDER, r.ground(r.level()), strength) } else { theme::blend(c, r.ground(r.level()), strength) });
            // (a column and the gap after it by turns)
            if k % 2 == 0 && layout.get(k / 2).is_some_and(|l| l.0 < 64 && r.opened >> l.0 & 1 == 1) {
                s.style = s.style.fg(OPEN_COLOR).add_modifier(Modifier::BOLD);
            }
            if let Some(rest) = s.content.strip_prefix("▸ ").filter(|_| r.open) {
                let text = format!("▾ {rest}");
                let used = text.trim_end().len();
                s.style = s.style.fg(OPEN_COLOR).add_modifier(Modifier::BOLD);
                spans.push(Span::styled(text[..used].to_string(), s.style.bg(r.ground(r.level() + 1))));
                s.style = Style::default();
                s.content = text[used..].to_string().into();
            }
            spans.push(s);
        }
        spans
    }

    /// The names of a table's columns, in a line `width` wide: where it says how many don't fit,
    /// how wide that is, and the first of them (see [`Table::more`]), with the one to show first.
    pub fn more_columns(&self, r: &Row, width: usize) -> Option<(usize, usize, usize, usize)> {
        let t = self.sample(r.table, 1).filter(|_| r.part == Part::Names)?;
        // (the bar, the indent and a space before)
        let before = BAR + 2 * usize::from(r.depth.min(DEEPEST)) + 1;
        let room = width.saturating_sub(before + 1);
        let (x, w, col) = t.more(&t.layout_from(0, room, &PLAIN_LOOK), room, &[])?;
        Some((before + x, w, col, t.page_from(col, room, &PLAIN_LOOK)))
    }

    /// What is in a value, in `room` columns: how many entries (`74× `; of an object only when
    /// they are alike), and `[their keys, …3 more]`, `{its keys}` or `[its values]`.
    pub fn brief(&self, n: u32, room: usize) -> (String, String) {
        let (count, what) = self.brief_parts(n, room);
        (count, what.into_iter().map(|p| p.0).collect())
    }

    /// ... in parts, each plain value with its kind.
    fn brief_parts(&self, n: u32, room: usize) -> (String, Vec<(String, Option<Kind>)>) {
        let rows = self.is_rows(n);
        let object = self.kind(n) == Kind::Object;
        let count = if rows || !object { format!("{}× ", crate::ui::group_digits(self.count(n) as u64)) } else { String::new() };
        // (the columns of a table: the keys of its first entry; so in a list of only one)
        let alone = !object && self.count(n) == 1;
        let first = self.children(n).find(|&c| (rows || alone) && self.opens(c)).filter(|&c| self.kind(c) == Kind::Object);
        let (of, keys) = (first.unwrap_or(n), object || first.is_some());
        let all = self.count(of);
        let room = room.saturating_sub(count.width() + 2);
        let more = |left: usize| format!("…{} more", crate::ui::group_digits(left as u64));
        // (a long text is cut, so that it doesn't take the place of the others)
        let each = (room / all.clamp(1, 4)).max(20);
        let (open, close) = if object { ("{", "}") } else { ("[", "]") };
        let mut out = vec![(open.to_string(), None)];
        let mut used = 0;
        for (i, c) in self.children(of).enumerate() {
            let kind = self.kind(c);
            let (item, kind) = match kind {
                // (how much is in its lists and objects; the rows of a table differ in that)
                _ if keys => {
                    let key = crate::table::shown(&self.key(c)).into_owned();
                    let n = crate::ui::group_digits(self.count(c) as u64);
                    let inside = match kind {
                        Kind::List if first.is_none() => format!("[{n}]"),
                        Kind::Object if first.is_none() => format!("{{{n}}}"),
                        _ => String::new(),
                    };
                    (key + &inside, None)
                }
                Kind::Object => (if self.opens(c) { "{…}" } else { "{}" }.to_string(), None),
                Kind::List => (if self.opens(c) { "[…]" } else { "[]" }.to_string(), None),
                // (their color tells texts; an empty one shows its quotes)
                Kind::Text if self.raw(c).len() > 2 => {
                    let text: String = unquoted(self.raw(c)).chars().take(room + 1).collect();
                    (cut(&crate::table::shown(&text), each), Some(kind))
                }
                _ => (self.raw(c).chars().take(room + 1).collect(), Some(kind)),
            };
            let sep = if i > 0 { 2 } else { 0 };
            if i > 0 {
                out.push((", ".into(), None));
            }
            // (room for how many are left, unless this is the last)
            let rest = if i + 1 < all { 2 + more(all - i - 1).width() } else { 0 };
            if used + sep + item.width() + rest > room {
                out.push((more(all - i), None));
                break;
            }
            used += sep + item.width();
            out.push((item, kind));
        }
        out.push((close.to_string(), None));
        (count, out)
    }

    /// A value on one line, as much of it as may show.
    pub fn peek(&self, n: u32) -> String {
        let raw = self.raw(n);
        let end = raw.char_indices().nth(2000).map_or(raw.len(), |x| x.0);
        if self.kind(n) == Kind::Text { self.value(n) } else { compact(&raw[..end]) }
    }

    /// What the preview says about it.
    pub fn facts(&self) -> Vec<(String, String)> {
        let count = crate::ui::group_digits(self.count(0) as u64);
        let s = if self.count(0) == 1 { "y" } else { "ies" };
        let all = crate::ui::group_digits(self.nodes.len() as u64 - 1);
        let what = match self.kind(0) {
            _ if self.many => format!("{count} entr{s}, one after the other"),
            Kind::Object => format!("object, {count} key{}", if self.count(0) == 1 { "" } else { "s" }),
            _ => format!("list, {count} entr{s}"),
        };
        vec![("JSON".into(), format!("{what} · {all} values"))]
    }
}

/// Collects the cells of a table, row by row, and the columns as they come up.
struct Made<'a> {
    json: &'a Json,
    names: Vec<String>,
    /// By the key (as it is in the file) and where it is in: its column, or the number of the
    /// object it is for what is inside it.
    known: HashMap<(usize, &'a str), (Option<usize>, usize)>,
    left_out: HashSet<(usize, &'a str)>,
    cells: Vec<Cow<'a, str>>,
}

impl<'a> Made<'a> {
    /// The values inside `n`, which is `depth` deep in the row; `within` stands for the keys
    /// before.
    fn add(&mut self, n: u32, within: usize, depth: usize) {
        let j = self.json;
        if j.kind(n) != Kind::Object {
            // (a row that is a list: columns by number)
            for (i, c) in j.children(n).enumerate().take(COLUMNS) {
                if i >= self.names.len() {
                    self.names.push(i.to_string());
                    self.cells.push(Cow::Borrowed(""));
                }
                self.cells[i] = self.text(c);
            }
            return;
        }
        for c in j.children(n) {
            let id = (within, j.token(j.nodes[c as usize].key as usize).trim_matches('"'));
            let (column, inside) = self.known.get(&id).copied().unwrap_or((None, 0));
            if j.is_flat(c, depth) {
                let inside = if inside > 0 { inside } else { self.known.len() + 1 };
                self.known.insert(id, (column, inside));
                let before = self.names.len();
                self.add(c, inside, depth + 1);
                // (new ones came without what they are in)
                let key = crate::table::shown(&j.key(c)).into_owned();
                for name in &mut self.names[before..] {
                    *name = format!("{key}.{name}");
                }
                continue;
            }
            // (nothing where others have an object)
            if column.is_none() && inside > 0 && j.raw(c) == "null" {
                continue;
            }
            let column = match column {
                Some(c) => c,
                None if self.names.len() >= COLUMNS => {
                    self.left_out.insert(id);
                    continue;
                }
                None => {
                    self.names.push(crate::table::shown(&j.key(c)).into_owned());
                    self.cells.push(Cow::Borrowed(""));
                    self.known.insert(id, (Some(self.names.len() - 1), inside));
                    self.names.len() - 1
                }
            };
            self.cells[column] = self.text(c);
        }
    }

    fn text(&self, n: u32) -> Cow<'a, str> {
        let raw = self.json.raw(n);
        match self.json.kind(n) {
            Kind::Text => unquoted(raw),
            Kind::Object | Kind::List => {
                // (long ones, and tables: what is in them; copying takes the whole)
                let j = self.json;
                Cow::Owned(j.whole_cell(n).unwrap_or_else(|| {
                    let (count, what) = j.brief(n, PLAIN_CELL);
                    // (as in the tree: there is more to see)
                    format!("▸ {count}{what}")
                }))
            }
            _ => Cow::Borrowed(raw),
        }
    }
}

/// A cell as in a CSV file: in quotes where it has to be.
fn push_cell(out: &mut String, s: &str) {
    if s.bytes().any(|b| matches!(b, b'"' | b'\n' | b'\r' | Table::UNIT)) {
        out.push('"');
        out.push_str(&s.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(s);
    }
}

/// JSON on one line, without the spaces between.
fn compact(raw: &str) -> String {
    let mut p = Parser { b: raw.as_bytes(), at: 0, nodes: Vec::new() };
    let mut out = String::new();
    loop {
        p.skip();
        let from = p.at;
        match p.b.get(from) {
            None => return out,
            Some(b'"') => p.at = string_end(p.b, from).unwrap_or(raw.len()),
            Some(b'{' | b'}' | b'[' | b']' | b',' | b':') => p.at += 1,
            Some(_) => p.at = word_end(p.b, from).max(from + 1),
        }
        let Some(s) = raw.get(from..p.at) else { return out };
        out.push_str(s);
        if matches!(s, "," | ":") {
            out.push(' ');
        }
    }
}

fn unquoted(raw: &str) -> Cow<'_, str> {
    let inner = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(raw);
    if !inner.contains('\\') {
        return Cow::Borrowed(inner);
    }
    serde_json::from_str::<String>(&format!("\"{inner}\"")).map_or(Cow::Borrowed(inner), Cow::Owned)
}

/// `word` (lower case) is in `s`, in any case.
fn has(s: &str, word: &str) -> bool {
    if s.is_ascii() {
        let (s, w) = (s.as_bytes(), word.as_bytes());
        let Some(&first) = w.first() else { return true };
        return s.len() >= w.len() && (0..=s.len() - w.len()).any(|i| s[i].to_ascii_lowercase() == first && s[i..i + w.len()].eq_ignore_ascii_case(w));
    }
    s.to_lowercase().contains(word)
}

fn newlines(b: &[u8]) -> usize {
    b.iter().filter(|&&x| x == b'\n').count()
}

/// `s` in `w` columns, cut with `…`.
fn cut(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
    }
    let (mut out, mut x) = (String::new(), 0);
    for c in s.chars() {
        x += c.width().unwrap_or(0);
        if x + 1 > w {
            break;
        }
        out.push(c);
    }
    if w > 0 {
        out.push('…');
    }
    out
}

/// After the closing quote of the text that starts at `from`. None: never closed, or a line
/// break in it.
fn string_end(b: &[u8], from: usize) -> Option<usize> {
    let mut at = from + 1;
    loop {
        match b.get(at)? {
            b'"' => return Some(at + 1),
            b'\\' => at += 2,
            b'\n' => return None,
            _ => at += 1,
        }
    }
}

/// The end of a number, a word or a key without quotes (also in other letters than these).
fn word_end(b: &[u8], from: usize) -> usize {
    from + b[from..].iter().take_while(|c| c.is_ascii_alphanumeric() || !c.is_ascii() || matches!(c, b'+' | b'-' | b'.' | b'_' | b'$')).count()
}

const AFTER: &str = "something after the end";

struct Parser<'a> {
    b: &'a [u8],
    at: usize,
    nodes: Vec<Node>,
}

impl Parser<'_> {
    fn line(&self) -> usize {
        newlines(&self.b[..self.at.min(self.b.len())]) + 1
    }

    /// Spaces, line breaks, comments.
    fn skip(&mut self) {
        loop {
            match self.b.get(self.at) {
                Some(b' ' | b'\n' | b'\r' | b'\t') => self.at += 1,
                Some(b'/') if self.b.get(self.at + 1) == Some(&b'/') => self.at += self.b[self.at..].iter().take_while(|c| **c != b'\n').count(),
                Some(b'/') if self.b.get(self.at + 1) == Some(&b'*') => {
                    self.at = self.b[self.at + 2..].windows(2).position(|w| w == b"*/").map_or(self.b.len(), |i| self.at + i + 4);
                }
                _ => return,
            }
        }
    }

    fn string(&mut self) -> Result<u32, String> {
        let from = self.at;
        self.at = string_end(self.b, from).ok_or("a text without its closing quote")?;
        Ok(from as u32)
    }

    fn read(&mut self, many: bool) -> Result<(), String> {
        // what is open: which value, an object or not
        let mut open: Vec<(usize, bool)> = Vec::new();
        if many {
            self.nodes.push(Node { key: NONE, start: 0, next: 0, count: 0 });
            open.push((0, false));
        }
        // (before an entry: may what it is in end here, was there one before)
        loop {
            self.skip();
            let c = self.b.get(self.at).copied();
            // the end of what is open, also after a comma too many
            if let Some(&(n, object)) = open.last() {
                let outer = many && n == 0;
                if c == Some(if object { b'}' } else { b']' }) && !outer || outer && c.is_none() {
                    self.nodes[n].next = self.nodes.len() as u32;
                    open.pop();
                    self.at += 1;
                    if open.is_empty() {
                        break;
                    }
                    self.comma(&open, many)?;
                    continue;
                }
            }
            let Some(mut c) = c else { return Err(if open.is_empty() { "empty".into() } else { "ends before all is closed".into() }) };
            let mut key = NONE;
            if open.last().is_some_and(|o| o.1) {
                // (without quotes, as JavaScript has them: a word)
                key = match word_end(self.b, self.at) {
                    _ if c == b'"' => self.string()?,
                    end if end > self.at => std::mem::replace(&mut self.at, end) as u32,
                    _ => return Err("a key expected".into()),
                };
                self.skip();
                if self.b.get(self.at) != Some(&b':') {
                    return Err("a colon expected after the key".into());
                }
                self.at += 1;
                self.skip();
                c = *self.b.get(self.at).ok_or("ends before all is closed")?;
            }
            if let Some(&(n, _)) = open.last() {
                self.nodes[n].count += 1;
            }
            if self.nodes.len() >= MOST {
                return Err("too many values".into());
            }
            let n = self.nodes.len();
            self.nodes.push(Node { key, start: self.at as u32, next: n as u32 + 1, count: 0 });
            match c {
                b'{' | b'[' => {
                    open.push((n, c == b'{'));
                    self.at += 1;
                    continue;
                }
                b'"' => {
                    self.string()?;
                }
                _ => {
                    let end = word_end(self.b, self.at);
                    let word = str::from_utf8(&self.b[self.at..end]).unwrap_or("");
                    let number = word.starts_with(|c: char| c == '-' || c.is_ascii_digit()) && word.parse::<f64>().is_ok();
                    // (the last three: Python writes them)
                    if !number && !matches!(word, "true" | "false" | "null" | "NaN" | "Infinity" | "-Infinity") {
                        return Err(if word.is_empty() { "a value expected".into() } else { format!("\"{}\" is no value", word.chars().take(20).collect::<String>()) });
                    }
                    self.at = end;
                }
            }
            if open.is_empty() {
                break;
            }
            self.comma(&open, many)?;
        }
        self.skip();
        if self.at < self.b.len() { Err(AFTER.into()) } else { Ok(()) }
    }

    /// After a value: a comma, or the end of what it is in (which stays to be read).
    fn comma(&mut self, open: &[(usize, bool)], many: bool) -> Result<(), String> {
        self.skip();
        match self.b.get(self.at) {
            Some(b',') => self.at += 1,
            Some(b'}' | b']') | None => {}
            Some(_) if many && open.len() == 1 => {}
            Some(_) => return Err("a comma expected".into()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(s: &str) -> Json {
        Json::parse(s.into(), false).unwrap()
    }

    fn screen(j: &Json, open: &HashSet<u32>, found: Option<&Found>) -> Vec<String> {
        j.rows(|n| if open.contains(&n) || found.is_some_and(|f| f.path.contains(&n)) { How::Open } else { How::Closed }, found).iter().map(|r| j.line(r, 60).spans.iter().map(|s| s.content.as_ref()).collect::<String>().chars().map(|c| if ('\u{1fb41}'..='\u{1fb5e}').contains(&c) { ' ' } else { c }).skip(BAR).collect::<String>().trim_end().to_string()).collect()
    }

    const CONFIG: &str = r#"{
  // which one
  "version": 3,
  "settings": { "theme": "dark", "scale": 1.25, "tags": ["a", "b"], },
  "items": [
    {"id": 1, "name": "lamp", "size": {"w": 3, "h": 4}},
    {"id": 2, "name": "chair \"red\"", "size": null, "tags": ["x",
      "y"]}
  ],
  "nothing": {}, "odd key": [[1, 2], [3, 4]]
}"#;

    #[test]
    fn a_tree_shows_what_is_in_it() {
        let j = json(CONFIG);
        assert_eq!(
            screen(&j, &j.first_open(), None),
            [
                "  version 3",
                "▾ settings",
                "    theme dark",
                "    scale 1.25",
                "  ▸ tags \u{e0b6}2×\u{e0b4} [a, b]",
                "▾ items",
                "   id  name         size.w  size.h  tags",
                "    1  lamp              3       4",
                "    2  chair \"red\"                  [\"x\", \"y\"]",
                "  nothing {}",
                "▾ odd key",
                "   0  1",
                "   1  2",
                "   3  4",
            ]
        );
        let last = j.nodes.len() as u32 - 1;
        assert_eq!((j.path(last), j.value(last)), (".[\"odd key\"][1][1]".into(), "4".into()));
        let entry = j.children(j.at_line(4)).nth(1).unwrap();
        let name = j.cell(entry, "name").unwrap();
        assert_eq!((j.path(name), j.value(name), j.line_of(name)), (".items[1].name".into(), "chair \"red\"".into(), 6));
        assert_eq!(j.raw(j.at_line(3)), "{ \"theme\": \"dark\", \"scale\": 1.25, \"tags\": [\"a\", \"b\"], }");
    }

    #[test]
    fn keys_without_quotes_are_read_as_those_with() {
        let j = json("{\n  Styles : [\n    { Name: \"Light\", back_color : -5, $x: [1], größe: {w: 1} },\n    { \"Name\": \"Dark\", back_color: 7, $x: [], größe: {w: 2}, },\n  ],\n  a-b: true, 12: null\n}");
        let styles = j.children(0).next().unwrap();
        let t = j.table(styles);
        assert_eq!(t.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Name", "back_color", "$x", "größe.w"], "with and without are one");
        assert_eq!((t.cell(1, 0), t.cell(0, 1)), ("Dark".into(), "-5".into()));
        let name = j.cell(styles + 1, "back_color").unwrap();
        assert_eq!(j.path(name), ".Styles[0].back_color");
        assert_eq!(j.find(&["back:7".into()]).hits.len(), 1);
        // a value changed: the rest as it was
        let new = j.with_value(name, "8").unwrap();
        assert_eq!(new, j.text().replace("-5", "8"));
        // what is no JSON still isn't
        for s in ["{a b: 1}", "{: 1}", "{a: b}", "{a}", "{(a): 1}"] {
            assert!(Json::parse(s.into(), false).is_err(), "{s}");
        }
    }

    #[test]
    fn a_list_of_objects_is_a_table() {
        let j = json(CONFIG);
        let items = j.at_line(4);
        let t = j.table(items);
        assert_eq!(t.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "name", "size.w", "size.h", "tags"]);
        assert_eq!((0..5).map(|c| t.cell(1, c)).collect::<Vec<_>>(), ["2", "chair \"red\"", "", "", "[\"x\", \"y\"]"]);
        assert_eq!((t.len(), t.line_of(0), t.line_of(1)), (2, 5, 6));
        assert_eq!(j.path(j.cell(items + 1, "size.h").unwrap()), ".items[0].size.h");
        // objects by id, and lists of lists
        let j = json(r#"{"a": {"x": 1}, "b": {"x": 2.5}, "c": {"x": 3, "y": "1\n2"}}"#);
        assert!(j.is_rows(0));
        let t = j.table(0);
        assert_eq!((t.cell(1, 0), t.cell(1, 1), t.cell(2, 2)), ("b".into(), "2.5".into(), "1\n2".into()));
        let j = json("[[1, 2], [3, 4]]");
        assert!(j.is_rows(0) && j.table(0).cell(1, 1) == "4");
        // some of them nothing
        let j = json(r#"[null, {"path": ["a"], "scope": {}}, {"path": ["b"], "scope": {}}, {}]"#);
        assert!(j.is_rows(0));
        let t = j.table(0);
        assert_eq!((t.len(), t.cell(0, 0), t.cell(1, 0), t.cell(2, 1)), (4, "".into(), "[\"a\"]".into(), "{}".into()));
        // an only object in a list, unless it is the file or very wide
        let keys = |n: usize| (0..n).map(|i| format!("\"k{i}\": {i}")).collect::<Vec<_>>().join(", ");
        let j = json(&format!(r#"{{"one": [{{"moved": {{"from": "a", "to": "b"}}}}], "wide": [{{"in": {{{}}}}}], "empty": [{{}}], "plain": [1]}}"#, keys(17)));
        assert_eq!(j.children(0).map(|n| j.is_rows(n)).collect::<Vec<_>>(), [true, false, false, false]);
        assert!(!json(r#"[{"a": 1}]"#).is_rows(0));
        // not those: different things, one alone, plain values
        for s in [r#"[{"a": 1}, {"b": 2}, {"c": 3}]"#, r#"[{"a": 1}]"#, "[1, 2, 3]", "[[1, 2], [3]]", r#"{"a": {"x": 1}, "b": {"y": 1}, "c": {"z": 1}}"#, "[{}, {}]", r#"[null, {"a": 1}]"#, "[null, null]"] {
            assert!(!json(s).is_rows(0), "{s}");
        }
    }

    #[test]
    fn words_are_found_in_keys_and_values_with_what_they_are_in() {
        let j = json(CONFIG);
        let find = |w: &[&str]| screen(&j, &HashSet::new(), Some(&j.find(&w.iter().map(|s| s.to_string()).collect::<Vec<_>>())));
        assert_eq!(find(&["lamp"]), ["▾ items", "  ▾ 0", "      name lamp"]);
        assert_eq!(find(&["settings", "a"]), ["▾ settings", "    theme dark", "    scale 1.25", "  ▾ tags", "      0 a"]);
        assert!(find(&["nowhere"]).is_empty());
        let j = json(r#"["\u00c4pfel", "x"]"#);
        assert_eq!(j.find(&["äpf".into()]).hits.len(), 1);
    }

    #[test]
    fn closed_values_say_what_is_in_them() {
        let j = json(r#"{"a": {"one": 1, "two": 2, "three": 3}, "b": [1, 2, 3, 4, 5, 6], "c": [], "x": {"p": {"v": 1}, "q": {"v": 2}, "r": {"v": 3}}}"#);
        let brief = |key: &str, room| {
            let (count, what) = j.brief(j.cell(0, key).unwrap(), room);
            count + &what
        };
        assert_eq!(brief("a", 40), "{one, two, three}");
        assert_eq!(brief("a", 15), "{one, …2 more}");
        assert_eq!(brief("a", 3), "{…3 more}");
        // the bars: what is behind a line, each value once
        let rows = (0..14).map(|i| format!("{{\"id\": {i}, \"in\": [{}]}}", vec!["{\"a\": 1, \"b\": 2}"; i % 3].join(", "))).collect::<Vec<_>>().join(", ");
        let bars = json(&format!(r#"{{"one": 1, "rows": [{rows}], "shut": {{"x": [1, 2]}}}}"#));
        let n = bars.children(0).nth(1).unwrap();
        let behind: Vec<usize> = bars.rows(|c| if c == n { How::Open } else { How::Closed }, None).iter().map(|r| bars.behind(r)).collect();
        assert_eq!(behind, [0, 0, 0, 3, 6, 9, 3, 6, 9, 3, 6, 9, 3, 24, 4]);
        let inner = json(r#"{"o": {"a": 1, "list": [1, 2, 3], "object": {"x": 1}, "none": []}}"#);
        assert_eq!(inner.brief(1, 60).1, "{a, list[3], object{1}, none[0]}");
        assert_eq!(brief("b", 40), "6× [1, 2, 3, 4, 5, 6]");
        assert_eq!(brief("b", 18), "6× [1, 2, …4 more]");
        assert_eq!(brief("x", 40), "3× {v}");
        let long = json(r#"[null, "0123456789012345678901234567890", 1, 2]"#);
        assert_eq!(long.brief(0, 60).1, "[null, 0123456789012345678…, 1, 2]");
        let one = json(r#"[{"a": 1, "b": 2}]"#);
        assert_eq!(one.brief(0, 40), ("1× ".into(), "[a, b]".into()));
        // in a table: short lists as they are, long ones and tables by what is in them
        let long = (0..40).map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
        let t = json(&format!(r#"[{{"l": ["a"], "k": [{{"t": 1}}, {{"t": 2}}]}}, {{"l": [{long}], "k": []}}]"#)).table(0);
        assert_eq!((t.cell(0, 0), t.cell(0, 1), t.cell(1, 1)), ("[\"a\"]".into(), "▸ 2× [t]".into(), "[]".into()));
        assert!(t.cell(1, 0).starts_with("▸ 40× [0, 1, ") && t.cell(1, 0).ends_with(" more]"));
    }

    #[test]
    fn broken_files_say_where() {
        let why = |s: &str| Json::parse(s.into(), false).err().unwrap();
        assert_eq!(why("{\n\"a\": 1\n\"b\": 2}"), "line 3: a comma expected");
        assert_eq!(why("{\"a\": tru}"), "line 1: \"tru\" is no value");
        assert_eq!(why("{\"a\": [1, 2"), "line 1: ends before all is closed");
        assert_eq!(why("{\"a\": \"b\n}"), "line 1: a text without its closing quote");
        assert_eq!(why("{: 1}"), "line 1: a key expected");
        assert_eq!(why("[1, 2}"), "line 1: a value expected");
        assert_eq!(why(" "), "line 1: empty");
        assert!(Json::parse("\"abc\\".into(), false).is_err());
        // several values: one after the other, also in a .json
        let j = json("{\"a\": 1}\n{\"a\": 2}\n");
        assert!(j.many && j.count(0) == 2 && j.is_rows(0));
        assert_eq!(j.path(j.children(0).nth(1).and_then(|e| j.cell(e, "a")).unwrap()), ".[1].a");
        // deep ones, too
        let deep = "[".repeat(100_000) + &"]".repeat(100_000);
        assert_eq!(json(&deep).len(), 100_000);
    }

    #[test]
    #[ignore = "a measurement"]
    fn how_long_50_mb_take() {
        let one = |i: usize| format!("{{\"id\": {i}, \"name\": \"lamp number {i}\", \"price\": {}.25, \"size\": {{\"w\": {}, \"h\": 4}}, \"tags\": [\"a\", \"b\"]}}", i % 900, i % 70);
        let text = format!("{{\"items\": [{}]}}", (0..520_000).map(one).collect::<Vec<_>>().join(",\n"));
        let mb = text.len() >> 20;
        let t = std::time::Instant::now();
        let j = Json::parse(text, false).unwrap();
        println!("parse: {:?}, {mb} MB, {} values, {} MB kept", t.elapsed(), j.len(), j.weight() >> 20);
        let t = std::time::Instant::now();
        let f = j.find(&["number 77".into()]);
        println!("find: {:?}, {} hits", t.elapsed(), f.hits.len());
        let t = std::time::Instant::now();
        let n = j.rows(|n| if f.path.contains(&n) { How::Open } else { How::Closed }, Some(&f)).len();
        println!("rows: {:?}, {n}", t.elapsed());
        let t = std::time::Instant::now();
        let f = j.find(&["a".into()]);
        println!("find a letter: {:?}, {} hits", t.elapsed(), f.hits.len());
        let t = std::time::Instant::now();
        let n = j.rows(|n| if f.path.contains(&n) { How::Open } else { How::Closed }, Some(&f)).len();
        println!("its rows: {:?}, {n}", t.elapsed());
        let t = std::time::Instant::now();
        let table = j.table(1);
        println!("table: {:?}, {} rows, {} MB", t.elapsed(), table.len(), table.weight() >> 20);
        let t = std::time::Instant::now();
        j.path(j.len() as u32 - 1);
        println!("path: {:?}", t.elapsed());
    }
}
