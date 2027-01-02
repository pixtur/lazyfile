//! Inside a table (`→` while reading a CSV file): a cell cursor, a filter, sorting, columns
//! made narrower or wider, copying.
use super::*;
use crate::table::{Look, Measure, Shape, Stat, Table};

/// Up to this many rows are sorted and filtered at once; more in a worker, the rows before
/// staying until it is done.
const AT_ONCE: usize = 20_000;
const BOM: &[u8] = b"\xef\xbb\xbf";

#[derive(Clone)]
pub struct Sheet {
    /// The file's preview, which holds the table.
    pub preview: Arc<crate::preview::Preview>,
    /// The rows shown have all of its words.
    pub filter: TextInput,
    /// The vim keys: typing goes into the filter.
    pub typing: bool,
    /// By this column, `true`: downwards. None: as in the file.
    pub sort: Option<(usize, bool)>,
    pub shapes: Vec<Shape>,
    /// All rows, sorted, and those shown.
    order: Arc<Vec<u32>>,
    pub view: Arc<Vec<u32>>,
    /// What the numbers of those come to (None: all rows are shown).
    pub stats: Option<Arc<Vec<Stat>>>,
    /// The selected rows, in the order of the table: those out of sight stay at the edge they
    /// left by, those the filter hides on top.
    pub picked: Vec<u32>,
    pub picked_stats: Vec<Stat>,
    /// Where each of them is among the rows shown; None: the filter hides it.
    picked_at: Vec<Option<usize>>,
    /// The cursor: which of the rows shown, which column.
    pub row: usize,
    pub col: usize,
    /// The cursor is on the name of the column, above the rows.
    pub head: bool,
    /// The selected columns, from left to right.
    pub cols: Vec<usize>,
    /// The first row and column on screen.
    pub top: usize,
    pub left: usize,
    /// Keep the cursor on screen (not while the wheel scrolls).
    pub follow: bool,
    /// A worker is at it; only its last answer counts.
    pub working: bool,
    asked: u64,
    g_pending: bool,
    /// JSON: the value whose entries these rows are, and the tree it was opened from.
    pub node: u32,
    pub back: Option<Box<tree::Tree>>,
    /// ... or the table one of whose cells these rows are in.
    pub outer: Option<Box<Sheet>>,
    /// JSON: the value each row is.
    entries: Arc<Vec<u32>>,
    /// The columns as last drawn, each with its width, and on the way to others: from which, since
    /// when.
    drawn: Vec<(usize, usize)>,
    slide: Option<(Vec<(usize, usize)>, Instant)>,
    /// The words looked for that are in cells, and the columns whose names have the others: those
    /// hide no rows.
    in_cells: Vec<String>,
    pub named: Vec<usize>,
    /// Closed columns that are open while something in them is looked for.
    lifted: Vec<usize>,
    /// The column the cursor was in before the filter took it to others.
    sought_from: Option<usize>,
    /// The cursor's cell is being edited.
    pub edit: Option<CellEdit>,
}

/// A file to be edited, as it is on the disk: where it really is, its stamp, and whether it starts
/// with a byte order mark. An error if it is too big or no longer what is shown.
pub(super) fn on_disk(preview: &crate::preview::Preview, shown: &str, most: u64) -> Result<(PathBuf, ops::Stamp, bool), String> {
    let path = ops::real_path(&preview.path).map_err(|e| format!("Can't edit this: {e}"))?;
    let size = std::fs::metadata(&path).map_err(|e| format!("Can't edit this: {e}"))?.len();
    if size > most {
        return Err(format!("Too big to edit here ({}, at most {}: edit_max_bytes)", listing::human_size(size), listing::human_size(most)));
    }
    let stamp = ops::Stamp::of(&path).ok_or("Can't read the file")?;
    let bytes = std::fs::read(&path).map_err(|e| format!("Can't read the file: {e}"))?;
    let bom = bytes.starts_with(BOM);
    if &bytes[if bom { BOM.len() } else { 0 }..] != shown.as_bytes() {
        return Err("The file changed on disk: Esc, then → again shows it as it is now".into());
    }
    Ok((path, stamp, bom))
}

#[derive(Clone)]
pub struct CellEdit {
    pub input: TextInput,
    pub(super) was: String,
    /// Enter was pressed, and the file isn't written yet.
    pub saving: bool,
}

impl CellEdit {
    /// All of it selected: typing replaces it, an arrow goes into it.
    pub(super) fn new(was: String) -> CellEdit {
        CellEdit { input: TextInput::with_selected(&was, 0, usize::MAX), was, saving: false }
    }
}

/// A number for the next question to a worker.
pub(super) fn next_ask() -> u64 {
    static ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// What is looked for: words, with a space or (as Space selects in a table) a `&` between
/// them, in lower case. A space after `name:` is none between words: `price: 12` is `price:12`.
pub fn words(filter: &TextInput) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for part in filter.text().split('&') {
        let mut named = false;
        for w in part.split_whitespace().map(str::to_lowercase) {
            let name = !named && w.len() > 1 && w.ends_with(':');
            match words.last_mut().filter(|_| named) {
                Some(last) => last.push_str(&w),
                None => words.push(w),
            }
            named = name;
        }
    }
    words
}

/// The selected rows out of sight, in the order of the table, and how many lines they get: fewer
/// than rows, and one of the lines says how many more there are.
pub struct Stuck {
    pub above: Vec<u32>,
    pub below: Vec<u32>,
    pub lines_above: usize,
    pub lines_below: usize,
}

/// The rows a worker sorted and filtered: for which question, all sorted, those shown.
pub struct Rows {
    asked: u64,
    order: Arc<Vec<u32>>,
    view: Arc<Vec<u32>>,
    stats: Option<Arc<Vec<Stat>>>,
    in_cells: Vec<String>,
    named: Vec<usize>,
    /// The closed columns with something that is looked for.
    lift: Vec<usize>,
    /// ... open from now on.
    lifts: bool,
    /// The filter changed: the cursor goes to what it found.
    seek: bool,
}

impl Sheet {
    fn new(preview: Arc<crate::preview::Preview>) -> Option<Sheet> {
        let crate::preview::Body::Table(t) = &preview.body else { return None };
        let order = Arc::new((0..t.len() as u32).collect::<Vec<_>>());
        let shapes = vec![Shape::Fitting; t.columns.len()];
        let entries = preview.json.as_ref().map_or(Arc::default(), |j| Arc::new(j.children(0).collect()));
        Some(Sheet { view: order.clone(), order, shapes, preview, filter: TextInput::new(""), typing: false, sort: None, stats: None, picked: Vec::new(), picked_stats: Vec::new(), picked_at: Vec::new(), row: 0, col: 0, head: false, cols: Vec::new(), top: 0, left: 0, follow: true, working: false, asked: 0, g_pending: false, node: 0, back: None, outer: None, entries, drawn: Vec::new(), slide: None, in_cells: Vec::new(), named: Vec::new(), lifted: Vec::new(), sought_from: None, edit: None })
    }

    /// The entries of a value in a JSON file.
    pub(super) fn inside(preview: Arc<crate::preview::Preview>, node: u32) -> Option<Sheet> {
        let entries = Arc::new(preview.json.as_ref()?.children(node).collect());
        Some(Sheet { node, entries, ..Sheet::new(preview)? })
    }

    /// On to this column, with `left` as the first one shown.
    pub(super) fn go_to_column(&mut self, col: usize, left: usize) {
        self.col = col.min(self.table().columns.len().saturating_sub(1));
        self.left = left.min(self.col);
    }

    /// JSON: the value behind a cell. None: nothing there, or the row's own key.
    fn value(&self, row: usize, col: usize) -> Option<u32> {
        let json = self.preview.json.as_ref()?;
        if col == 0 && self.keyed() {
            return None;
        }
        json.cell(*self.entries.get(row)?, &self.table().columns[col].name)
    }

    /// The first column has the keys of an object.
    fn keyed(&self) -> bool {
        self.preview.json.as_ref().is_some_and(|j| j.kind(self.node) == crate::json::Kind::Object)
    }

    /// JSON: the value the cursor is on.
    pub fn at(&self) -> Option<u32> {
        if self.head {
            return None;
        }
        self.value(self.table_row()?, self.col)
    }

    /// JSON: the entry the cursor's row is.
    pub fn entry(&self) -> Option<u32> {
        self.entries.get(self.table_row()?).copied()
    }

    /// The cursor's row in the file's table, which counts the line of the names.
    fn line_in_table(&self) -> Option<usize> {
        let t = self.table();
        if self.head { t.header.then_some(0) } else { self.table_row().map(|r| r + usize::from(t.header)) }
    }

    /// What the cursor's cell has to be edited, or why it can't be.
    fn to_edit(&self) -> Result<String, String> {
        const FILE: &str = "F4 edits the file";
        let text = match &self.preview.json {
            Some(_) if self.head => return Err(format!("The names are keys in every row: {FILE}")),
            Some(j) => match self.at() {
                Some(n) => j.value(n),
                None if self.col == 0 && self.keyed() => return Err(format!("This is the key of the row: {FILE}")),
                None => return Err(format!("This row has nothing there: {FILE}")),
            },
            None => {
                if let Some(e) = self.table().encoding() {
                    return Err(format!("Only UTF-8 files can be edited, this one is {e}"));
                }
                let Some(row) = self.line_in_table() else { return Err(if self.head { "The file has no names for its columns".into() } else { "No rows".into() }) };
                self.table().cell_in(row, self.col).ok_or(format!("The row is too short for this column: {FILE}"))?
            }
        };
        if text.contains(char::is_control) { Err(format!("This cell has several lines or tabs: {FILE}")) } else { Ok(text) }
    }

    /// The file, if it is still as shown here: where it is, its stamp, and whether it starts
    /// with a byte order mark.
    fn on_disk(&self, most: u64) -> Result<(PathBuf, ops::Stamp, bool), String> {
        on_disk(&self.preview, self.preview.json.as_ref().map_or_else(|| self.table().text(), |j| j.text()), most)
    }

    /// The file's text with `new` in the cursor's cell.
    fn with_cell(&self, new: &str) -> Result<String, String> {
        match &self.preview.json {
            Some(j) => j.with_value(self.at().ok_or("Nothing there")?, new),
            None => self.table().with_cell(self.line_in_table().ok_or("No rows")?, self.col, new),
        }
    }

    /// The file was written again, with the same values but for what they are: here, and in what
    /// this was opened from.
    pub(super) fn renew(&mut self, json: &Arc<crate::json::Json>, modified: Option<std::time::SystemTime>) {
        let mut p = self.preview.with_table(json.table(self.node));
        (p.json, p.modified) = (Some(json.clone()), modified);
        self.entries = Arc::new(json.children(self.node).collect());
        self.show_again(p);
        if let Some(t) = &mut self.back {
            t.renew(json, modified);
        }
        if let Some(o) = &mut self.outer {
            o.renew(json, modified);
        }
    }

    /// Another table of as many rows: they stay where they are, sorted and filtered as before.
    fn show_again(&mut self, p: crate::preview::Preview) {
        self.preview = Arc::new(p);
        let columns = self.table().columns.len();
        self.shapes.resize(columns, Shape::Fitting);
        self.cols.retain(|&c| c < columns);
        self.col = self.col.min(columns.saturating_sub(1));
        self.stats = self.stats.is_some().then(|| Arc::new(self.table().stats_of(Some(&self.view))));
        self.picked_again();
    }

    /// The whole text of a cell, also where the table only says what is in it.
    fn whole(&self, row: usize, col: usize) -> String {
        match (self.value(row, col), &self.preview.json) {
            (Some(n), Some(j)) => j.value(n),
            _ => self.table().cell(row, col),
        }
    }

    pub fn table(&self) -> &Table {
        match &self.preview.body {
            crate::preview::Body::Table(t) => t,
            _ => unreachable!("made from a table"),
        }
    }

    /// The row of the table the cursor is on.
    pub fn table_row(&self) -> Option<usize> {
        self.view.get(self.row).map(|&r| r as usize)
    }

    pub fn look(&self, measure: Measure) -> Look<'_> {
        let stats = if self.picked.is_empty() { self.stats.as_ref().map(|s| s.as_slice()) } else { Some(self.picked_stats.as_slice()) };
        Look { shapes: &self.shapes, stats, measure }
    }

    pub fn words(&self) -> Vec<String> {
        words(&self.filter)
    }

    /// The cursor's row selected, or no longer; on to the next.
    fn pick(&mut self) {
        let Some(r) = self.table_row().map(|r| r as u32) else { return };
        match self.picked.iter().position(|&p| p == r) {
            Some(at) => {
                self.picked.remove(at);
            }
            None => self.picked.push(r),
        }
        self.picked_again();
        self.step(1);
    }

    /// The cursor's column selected, or no longer; on to the next.
    fn pick_column(&mut self) {
        match self.cols.binary_search(&self.col) {
            Ok(at) => {
                self.cols.remove(at);
            }
            Err(at) => self.cols.insert(at, self.col),
        }
        self.col = (self.col + 1).min(self.table().columns.len().saturating_sub(1));
    }

    /// From the names of the columns, the selected ones, else the cursor's; from a cell, its own.
    fn shape(&mut self, wider: bool) {
        let cols = if self.head && !self.cols.is_empty() { self.cols.clone() } else { vec![self.col] };
        self.slide = Some((self.drawn.clone(), Instant::now()));
        // (from now on as it is made here)
        self.lifted.retain(|c| !cols.contains(c));
        // (the usual width lies between closed and full; several get there together first)
        let (from, to) = if wider { (Shape::Closed, Shape::Full) } else { (Shape::Full, Shape::Closed) };
        let some = cols.iter().any(|&c| self.shapes[c] == from);
        for c in cols {
            if !some {
                self.shapes[c] = to;
            } else if self.shapes[c] == from {
                self.shapes[c] = Shape::Fitting;
            }
        }
    }

    /// The columns to draw in `width` where `to` is how they end up, and their shapes meanwhile:
    /// those made wider or closed take `time` to get there, the others make room.
    pub fn columns_now(&mut self, to: Vec<(usize, usize)>, width: usize, time: Duration) -> (Vec<(usize, usize)>, Vec<Shape>) {
        let mut shapes = self.shapes.clone();
        self.slide.take_if(|s| s.1.elapsed() >= time || s.0.is_empty());
        let Some((from, start)) = &self.slide else {
            self.drawn = to.clone();
            return (to, shapes);
        };
        let done = tree::ease(*start, time);
        let of = |l: &[(usize, usize)], c: usize| l.iter().find(|x| x.0 == c).map(|x| x.1);
        let first = to.first().map_or(0, |x| x.0);
        let last = to.iter().chain(from).map(|x| x.0).max().unwrap_or(0);
        let mut now = Vec::new();
        for (c, shape) in shapes.iter_mut().enumerate().take(last + 1).skip(first) {
            // (one that comes or goes at the edge: as wide as it is there)
            let Some((a, b)) = of(from, c).or(of(&to, c)).zip(of(&to, c).or(of(from, c))) else { continue };
            let w = (a as f32 + (b as f32 - a as f32) * done).round().max(1.0) as usize;
            // (still closing: what is in it shows)
            if w > 1 && *shape == Shape::Closed {
                *shape = Shape::Fitting;
            }
            now.push((c, w));
        }
        // as many as have room
        let mut x = 0;
        now.retain_mut(|(c, w)| {
            let room = width.saturating_sub(x);
            *w = (*w).min(room);
            x += *w + crate::table::gap(*c, &shapes);
            room > 0
        });
        self.drawn = now.clone();
        (now, shapes)
    }

    /// Columns are on the way to another width.
    pub fn moving(&self) -> bool {
        self.slide.is_some()
    }

    /// The selected rows in the order of the table, and what their numbers come to.
    fn picked_again(&mut self) {
        if self.picked.len() > 1 {
            let set: HashSet<u32> = self.picked.iter().copied().collect();
            self.picked = self.order.iter().copied().filter(|r| set.contains(r)).collect();
        }
        self.picked_stats = self.table().stats_of(Some(&self.picked));
        let at: HashMap<u32, usize> = match self.picked.is_empty() {
            true => HashMap::new(),
            false => {
                let set: HashSet<u32> = self.picked.iter().copied().collect();
                self.view.iter().enumerate().filter(|(_, r)| set.contains(r)).map(|(i, r)| (*r, i)).collect()
            }
        };
        self.picked_at = self.picked.iter().map(|r| at.get(r).copied()).collect();
    }

    /// With `top` as the first row that scrolls, on `height` lines: the selected rows that are
    /// out of sight above and below, and the lines those get (at most half of all).
    pub fn stuck(&self, top: usize, height: usize) -> Stuck {
        let most = height / 2;
        let above: Vec<u32> = self.picked.iter().zip(&self.picked_at).filter(|(_, at)| at.is_none_or(|at| at < top)).map(|(r, _)| *r).collect();
        let (mut lines_above, mut lines_below) = (above.len().min(most), 0);
        // (lines for those below hide more rows, maybe selected ones)
        loop {
            let end = top + height - lines_above - lines_below;
            let below: Vec<u32> = self.picked.iter().zip(&self.picked_at).filter(|(_, at)| at.is_some_and(|at| at >= end)).map(|(r, _)| *r).collect();
            let a = above.len().min(most - below.len().min(most / 2));
            let b = below.len().min(most - a);
            if (a, b) == (lines_above, lines_below) {
                return Stuck { above, below, lines_above, lines_below };
            }
            (lines_above, lines_below) = (a, b);
        }
    }

    /// The first row that scrolls, so that the cursor is on screen and no room is left at the
    /// end.
    pub fn place(&mut self, height: usize) {
        let end = |s: &Sheet, top: usize| {
            let k = s.stuck(top, height);
            top + height - k.lines_above - k.lines_below
        };
        let len = self.view.len();
        self.top = self.top.min(len.saturating_sub(1));
        if self.follow && !self.head {
            self.top = self.top.clamp((self.row + 1).saturating_sub(height), self.row);
            while self.top < self.row && self.row >= end(self, self.top) {
                self.top += 1;
            }
        }
        while self.top > 0 && end(self, self.top - 1) >= len {
            self.top -= 1;
        }
        // (from the names, down is onto the first row on screen)
        if self.head {
            self.row = self.top;
        }
    }

    /// Onto row `r`, also when a filter hides it.
    pub(super) fn onto(&mut self, r: usize) {
        if !self.go_to_row(r) {
            self.show_all();
            self.go_to_row(r);
        }
    }

    /// Onto row `r` of the table, if it is shown.
    fn go_to_row(&mut self, r: usize) -> bool {
        let at = self.view.iter().position(|&v| v as usize == r);
        if let Some(at) = at {
            self.row = at;
            (self.follow, self.head) = (true, false);
        }
        at.is_some()
    }

    /// No filter.
    fn show_all(&mut self) {
        self.filter.set("");
        (self.view, self.stats) = (self.order.clone(), None);
        self.picked_again();
    }

    fn take(&mut self, rows: Rows) {
        if rows.asked != self.asked {
            return;
        }
        let on = self.table_row();
        (self.order, self.view, self.stats, self.working) = (rows.order, rows.view, rows.stats, false);
        self.picked_again();
        // (the same row under the cursor, if it is still there)
        if self.head || !on.is_some_and(|r| self.go_to_row(r)) {
            (self.row, self.top) = (0, 0);
        }
        (self.in_cells, self.named) = (rows.in_cells, rows.named);
        if rows.lifts || !self.filtered() {
            self.lift(rows.lift);
        }
        if rows.seek {
            self.seek();
        }
    }

    /// Shown again after another table or the tree: nothing moves.
    pub(super) fn arrive(&mut self) {
        (self.follow, self.slide, self.g_pending) = (true, None, false);
    }

    fn filtered(&self) -> bool {
        !self.words().is_empty()
    }

    /// All columns closed, or all open again: the selected ones stay open.
    fn turn_all(&mut self) {
        let others: Vec<usize> = (0..self.shapes.len()).filter(|c| !self.cols.contains(c)).collect();
        let to = if self.all_closed() { Shape::Fitting } else { Shape::Closed };
        self.slide = Some((self.drawn.clone(), Instant::now()));
        self.lifted.clear();
        for c in others {
            self.shapes[c] = to;
        }
        for &c in &self.cols {
            if self.shapes[c] == Shape::Closed {
                self.shapes[c] = Shape::Fitting;
            }
        }
    }

    /// All but the selected columns are closed (or open only for what is looked for).
    pub fn all_closed(&self) -> bool {
        (0..self.shapes.len()).filter(|c| !self.cols.contains(c)).all(|c| self.shapes[c] == Shape::Closed || self.lifted.contains(&c))
    }

    /// These closed columns open for as long as something in them is looked for; those opened for
    /// what was looked for before close again.
    fn lift(&mut self, cols: Vec<usize>) {
        if cols == self.lifted {
            return;
        }
        self.slide = Some((self.drawn.clone(), Instant::now()));
        for &c in &self.lifted {
            self.shapes[c] = Shape::Closed;
        }
        for &c in &cols {
            self.shapes[c] = Shape::Fitting;
        }
        self.lifted = cols;
    }

    /// The cursor goes to the column of what the filter found: one with such a name, else of a cell
    /// in its row if none of those is in view (the cursor's column may be there to be summed up);
    /// the next one from where it was, an open one if there is.
    fn seek(&mut self) {
        let by_name: Vec<String> = self.in_cells.iter().filter(|w| crate::table::attribute(w).is_some()).cloned().collect();
        let hits = match self.table_row().or_else(|| self.view.first().map(|&r| r as usize)) {
            _ if !self.named.is_empty() => self.named.clone(),
            // (by the name of its column: there)
            Some(r) if !by_name.is_empty() => self.table().columns_with(Some(r), &by_name),
            Some(r) if !self.in_cells.is_empty() => {
                // (those with the most of the words)
                let each: Vec<Vec<usize>> = self.in_cells.iter().map(|w| self.table().columns_with(Some(r), std::slice::from_ref(w))).collect();
                let count = |c: usize| each.iter().filter(|l| l.contains(&c)).count();
                let most = each.iter().flatten().map(|&c| count(c)).max().unwrap_or(0);
                (0..self.shapes.len()).filter(|&c| most > 0 && count(c) == most).collect()
            }
            _ => Vec::new(),
        };
        let from = *self.sought_from.get_or_insert(self.col);
        let open = |c: &usize| self.shapes[*c] != Shape::Closed;
        let on = |c: &usize| *c >= from;
        // (in view, and not gone away from by what was typed before)
        if self.named.is_empty() && by_name.is_empty() && self.col == from && (self.drawn.is_empty() || hits.iter().any(|c| open(c) && self.drawn.iter().any(|d| d.0 == *c))) {
            return;
        }
        let to = hits.iter().find(|c| on(c) && open(c)).or(hits.iter().find(|c| open(c))).or(hits.iter().find(|c| on(c))).or(hits.first());
        (self.col, self.follow) = (to.copied().unwrap_or(from), true);
    }

    /// On to the next cell or name with what is looked for (or back), around at the end.
    fn step_match(&mut self, down: bool) {
        let next = |hits: &[usize], from: Option<usize>| match (down, from) {
            (true, from) => hits.iter().find(|&&c| from.is_none_or(|f| c > f)).copied(),
            (false, from) => hits.iter().rev().find(|&&c| from.is_none_or(|f| c < f)).copied(),
        };
        // (only names have it: from column to column)
        if self.in_cells.is_empty() {
            self.col = next(&self.named, Some(self.col)).or(next(&self.named, None)).unwrap_or(self.col);
            return;
        }
        // (none to go to: the names alone would leave the cursor there)
        if self.view.is_empty() {
            return;
        }
        // the lines: the names, then the rows
        let words = self.words();
        let lines = self.view.len() + 1;
        let mut line = if self.head { 0 } else { self.row + 1 };
        let mut from = Some(self.col);
        // (each row shown has one; only a text over several cells isn't in any)
        for _ in 0..=lines.min(10_000) {
            let hits = match line {
                0 => self.table().columns_with(None, &words),
                n => self.table().columns_with(Some(self.view[n - 1] as usize), &self.in_cells),
            };
            if let Some(c) = next(&hits, from) {
                (self.col, self.head) = (c, line == 0);
                self.row = if line > 0 { line - 1 } else { 0 };
                return;
            }
            line = (line + if down { 1 } else { lines - 1 }) % lines;
            from = None;
        }
    }

    fn step(&mut self, by: isize) {
        self.row = self.row.saturating_add_signed(by).min(self.view.len().saturating_sub(1));
    }
}

impl App {
    /// The focused file's preview is a table.
    pub(super) fn reading_table(&self) -> bool {
        self.preview_entry().is_some_and(|e| self.preview.as_ref().is_some_and(|p| p.path == e.path && matches!(p.body, crate::preview::Body::Table(_))))
    }

    /// Into the table being previewed: as it was left, if the file is the same, else onto
    /// the row found or the first one shown.
    pub(super) fn open_sheet(&mut self) {
        let Some(p) = self.preview.clone().filter(|_| self.reading_table()) else { return };
        let found = self.read_find.take().and_then(|f| f.current).filter(|(path, _)| *path == p.path).map(|c| c.1);
        let hit = self.grep_line(&p.path).map(|l| p.shown_line(l.saturating_sub(1) as usize));
        let offset = self.preview_offset(&p.path);
        let kept = self.sheet_kept.take().filter(|s| s.preview.path == p.path && s.preview.modified == p.modified);
        let same = kept.is_some();
        let Some(mut s) = kept.or_else(|| Sheet::new(p).map(Box::new)) else { return };
        if !same {
            self.places.clear();
        }
        if !same || found.is_some() {
            let row = found.or(hit).unwrap_or(offset);
            if !s.go_to_row(row) {
                s.show_all();
                s.go_to_row(row);
            }
            s.top = s.row.min(offset);
        }
        self.park_for_reading();
        self.mode = Mode::Table(s);
    }

    /// Going into a file: a search waits behind it, as behind quick edit.
    pub(super) fn park_for_reading(&mut self) {
        if matches!(self.mode, Mode::Search(_)) {
            let Mode::Search(search) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
            self.parked_search = Some(search);
        }
        self.reading = true;
    }

    /// Back to reading the file, near the row the cursor was on; to the tree it was opened from.
    pub(super) fn leave_sheet(&mut self) {
        let Mode::Table(mut s) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        if let Some(mut t) = s.back.take() {
            t.kept = Some(s);
            self.mode = Mode::Tree(t);
            return;
        }
        if let Some(o) = s.outer.take() {
            self.mode = Mode::Table(o);
            return;
        }
        let top = s.table_row().map_or(0, |r| r.saturating_sub(s.row.saturating_sub(s.top)));
        self.preview_scroll = Some((s.preview.path.clone(), top, 0));
        self.sheet_kept = Some(s);
        self.unpark_search();
        self.reading = true;
    }

    /// A click on a column's name sorts by it, one on a cell goes there; from the preview
    /// into the table first.
    pub(super) fn click_sheet(&mut self, row: Option<usize>, col: usize) {
        if !matches!(self.mode, Mode::Table(_)) {
            self.open_sheet();
        }
        if self.editing_cell() {
            return self.info("Enter saves the cell, Esc leaves it as it was");
        }
        let Mode::Table(s) = &mut self.mode else { return };
        s.col = col;
        match row {
            Some(r) => {
                if !s.go_to_row(r) {
                    s.show_all();
                    s.go_to_row(r);
                }
            }
            None => self.sort_sheet(),
        }
    }

    /// The mark after a column's name: closed, or open again.
    pub(super) fn fold_column(&mut self, col: usize) {
        if self.editing_cell() {
            return;
        }
        let Mode::Table(s) = &mut self.mode else { return };
        s.col = col;
        s.lifted.retain(|&c| c != col);
        s.slide = Some((s.drawn.clone(), Instant::now()));
        s.shapes[col] = if s.shapes[col] == Shape::Closed { Shape::Fitting } else { Shape::Closed };
    }

    /// By the cursor's column: up, down, as in the file.
    fn sort_sheet(&mut self) {
        let Mode::Table(s) = &mut self.mode else { return };
        s.sort = match s.sort {
            Some((c, false)) if c == s.col => Some((c, true)),
            Some((c, true)) if c == s.col => None,
            _ => Some((s.col, false)),
        };
        self.sheet_rows(true);
    }

    /// The rows sorted (`sort`: anew) and filtered.
    pub(super) fn sheet_rows(&mut self, sort: bool) {
        let by_key = sort && !matches!(&self.mode, Mode::Table(s) if s.working);
        self.ask_rows(sort, !by_key, !by_key);
    }

    /// ... `lifts`: closed columns open for what is looked for; `seek`: the cursor goes there.
    fn ask_rows(&mut self, sort: bool, lifts: bool, seek: bool) {
        let Mode::Table(s) = &mut self.mode else { return };
        // (a worker still sorting: its order isn't here yet)
        let sort = sort || s.working;
        s.asked = next_ask();
        let closed: Vec<usize> = (0..s.shapes.len()).filter(|c| s.shapes[*c] == Shape::Closed || s.lifted.contains(c)).collect();
        let (asked, by, words, preview, order) = (s.asked, s.sort, s.words(), s.preview.clone(), s.order.clone());
        let make = move || {
            let crate::preview::Body::Table(t) = &preview.body else { return None };
            let order = if sort { Arc::new(t.order(by)) } else { order };
            // (a word that is only in names of columns: to those, all rows stay)
            let (named, in_cells): (Vec<String>, Vec<String>) = words.iter().cloned().partition(|w| !t.columns_with(None, std::slice::from_ref(w)).is_empty() && t.rows_with(w).is_empty());
            let named = if named.is_empty() { Vec::new() } else { t.columns_with(None, &named) };
            let view = if in_cells.is_empty() { order.clone() } else { Arc::new(t.matching(&in_cells, &order)) };
            let stats = (!in_cells.is_empty()).then(|| Arc::new(t.stats_of(Some(&view))));
            let lift = if words.is_empty() { Vec::new() } else { t.columns_in(&view, &words, closed) };
            Some(Rows { asked, order, view, stats, in_cells, named, lift, lifts, seek: seek && !words.is_empty() })
        };
        if s.table().len() <= AT_ONCE {
            if let Some(rows) = make() {
                s.take(rows);
            }
            return;
        }
        s.working = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Some(rows) = make() {
                let _ = tx.send(Msg::Sheet(rows));
            }
        });
    }

    pub(super) fn sheet_done(&mut self, rows: Rows) {
        if let Mode::Table(s) = &mut self.mode {
            s.take(rows);
        } else {
            // (left meanwhile: where it is kept)
            let kept = match &mut self.mode {
                Mode::Tree(t) => t.kept.as_mut(),
                _ => None,
            };
            if let Some(s) = kept.or(self.sheet_kept.as_mut()) {
                s.take(rows);
            }
        }
    }

    pub(super) fn editing_cell(&self) -> bool {
        matches!(&self.mode, Mode::Table(s) if s.edit.is_some()) || matches!(&self.mode, Mode::Tree(t) if t.edit.is_some())
    }

    /// The text being edited, of a cell or of a value in the tree.
    fn cell_edit(&mut self) -> Option<&mut Option<CellEdit>> {
        match &mut self.mode {
            Mode::Table(s) => Some(&mut s.edit),
            Mode::Tree(t) => Some(&mut t.edit),
            _ => None,
        }
    }

    /// Enter on a cell: into the table in it, else its text is edited right there.
    fn enter_cell(&mut self) {
        if self.enter_below() {
            return;
        }
        let most = self.cfg.edit_max_bytes;
        let Mode::Table(s) = &mut self.mode else { return };
        if let (Some(n), Some(j)) = (s.at(), &s.preview.json)
            && matches!(j.kind(n), crate::json::Kind::Object | crate::json::Kind::List)
        {
            return self.info(format!("Several values in this cell: {} shows the row in the tree, F4 edits the file", if self.cfg.vim_keys() { "t" } else { "T" }));
        }
        if s.working {
            return self.info("Still sorting or filtering");
        }
        match s.to_edit().and_then(|text| s.on_disk(most).map(|_| text)) {
            // (all of it selected: typing replaces it, an arrow goes into it)
            Ok(was) => s.edit = Some(CellEdit::new(was)),
            Err(why) => self.info(why),
        }
    }

    pub(super) fn on_cell_key(&mut self, k: KeyEvent) {
        let Some(edit) = self.cell_edit() else { return };
        let Some(e) = edit else { return };
        match k.code {
            _ if e.saving => {}
            KeyCode::Esc => *edit = None,
            KeyCode::Enter => self.save_cell(),
            _ => _ = e.input.on_key(k),
        }
    }

    /// The edited cell into the file, as quick edit saves: journaled, the old file kept for undo.
    fn save_cell(&mut self) {
        let most = self.cfg.edit_max_bytes;
        let Some(edit) = self.cell_edit() else { return };
        let Some(e) = edit else { return };
        let new = e.input.text();
        if new == e.was {
            *edit = None;
            return self.info("Nothing changed");
        }
        let made = match &self.mode {
            Mode::Table(s) => s.on_disk(most).and_then(|d| Ok((d, s.with_cell(&new)?))),
            Mode::Tree(t) => t.with_value(&new, most),
            _ => return,
        };
        let ((path, expect, bom), text) = match made {
            Ok(m) => m,
            Err(why) => return self.fail(why),
        };
        let content = [if bom { BOM } else { &[] }, text.as_bytes()].concat();
        let pending = self.pending;
        self.send(Request::Write { path, content, expect });
        // (not even tried, on a read-only drive: said so)
        let sent = self.pending > pending;
        if let Some(Some(e)) = self.cell_edit() {
            e.saving = sent;
        }
    }

    /// Operations ended: `written` are the files that have other content now. A table or tree of
    /// one of them shows it; where too much is another for that, it is left.
    pub(super) fn inside_written(&mut self, written: &[PathBuf], saved: bool) {
        if let Some(Some(e)) = self.cell_edit() {
            e.saving = false;
        }
        let shown = match &self.mode {
            Mode::Table(s) => s.preview.clone(),
            Mode::Tree(t) => t.preview.clone(),
            _ => return,
        };
        let Some(path) = ops::real_path(&shown.path).ok().filter(|p| written.contains(p)) else { return };
        if let Some(edit) = self.cell_edit().filter(|_| saved) {
            *edit = None;
        }
        self.below = None;
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let text = std::fs::read(&path).ok().and_then(|b| String::from_utf8(b).ok()).map(|t| t.strip_prefix('\u{feff}').map_or(t.clone(), str::to_string));
        let renewed = match (text, &shown.json) {
            (Some(text), Some(old)) => match crate::json::Json::parse(text, old.many) {
                Ok(new) if old.same_shape(&new) => {
                    let new = Arc::new(new);
                    match &mut self.mode {
                        Mode::Table(s) => s.renew(&new, modified),
                        Mode::Tree(t) => t.renew(&new, modified),
                        _ => {}
                    }
                    true
                }
                _ => false,
            },
            (Some(text), None) => match &mut self.mode {
                Mode::Table(s) => match s.table().with_text(text) {
                    Ok(t) if (t.len(), t.columns.len()) == (s.table().len(), s.table().columns.len()) => {
                        let mut p = s.preview.with_table(t);
                        p.modified = modified;
                        s.show_again(p);
                        true
                    }
                    _ => false,
                },
                _ => false,
            },
            _ => false,
        };
        if !renewed {
            self.leave_inside();
        }
    }

    pub(super) fn on_sheet_key(&mut self, k: KeyEvent) {
        if self.on_place_key(k) {
            return;
        }
        if self.editing_cell() {
            return self.on_cell_key(k);
        }
        let k = self.back_key(k);
        let vim = self.cfg.vim_keys();
        let page = (self.hits.preview.height as isize - 1).max(1);
        let Mode::Table(s) = &mut self.mode else { return };
        s.follow = true;
        // (macOS keeps Ctrl with the arrows for its desktops; some terminals Shift for theirs)
        let mac = self.mac_keys;
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let g = std::mem::take(&mut s.g_pending);
        // the vim keys, while nothing is typed: as the others
        let (code, size) = match k.code {
            KeyCode::Char(c) if vim && plain && !s.typing => match c {
                'h' => (KeyCode::Left, false),
                'j' => (KeyCode::Down, false),
                'k' => (KeyCode::Up, false),
                'l' => (KeyCode::Right, false),
                'H' => (KeyCode::Left, true),
                'L' => (KeyCode::Right, true),
                'G' => (KeyCode::End, false),
                'g' if g => (KeyCode::Home, false),
                'g' => return s.g_pending = true,
                '/' => return s.typing = true,
                ' ' => (k.code, false),
                's' => (KeyCode::Char('S'), true),
                'c' => (KeyCode::Char('C'), true),
                'a' => (KeyCode::Char('A'), true),
                'v' => (KeyCode::Char('V'), true),
                'f' => (KeyCode::Char('F'), true),
                'q' => (KeyCode::Char('Q'), false),
                'n' | 'N' => (KeyCode::Tab, false),
                'u' => (KeyCode::Char('U'), false),
                'R' if s.head => (k.code, true),
                'e' | 'E' if s.head => (KeyCode::Char('E'), true),
                't' => (KeyCode::Char('T'), false),
                'S' | 'C' | 'A' | 'V' | 'F' | 'Q' | 'U' | 'Y' | 'T' => (k.code, true),
                _ => return,
            },
            c => (c, ctrl || mac && k.modifiers.contains(KeyModifiers::SHIFT)),
        };
        if !matches!(code, KeyCode::Char(_) | KeyCode::Backspace) {
            s.sought_from = None;
        }
        let back = k.modifiers.contains(KeyModifiers::SHIFT) || matches!(k.code, KeyCode::Char('N') | KeyCode::BackTab);
        let last = s.table().columns.len().saturating_sub(1);
        let typing = vim && s.typing;
        match code {
            // above the first row: the names of the columns
            KeyCode::Up if s.row == 0 || s.head => s.head = true,
            KeyCode::Down if s.head => s.head = s.view.is_empty(),
            KeyCode::PageUp if s.head => {}
            KeyCode::Up => s.step(-1),
            KeyCode::Down => s.step(1),
            KeyCode::PageUp => s.step(-page),
            KeyCode::PageDown => {
                s.head = false;
                s.step(page);
            }
            KeyCode::Home if ctrl => s.col = 0,
            KeyCode::End if ctrl => s.col = last,
            KeyCode::Home | KeyCode::End => {
                s.head = false;
                s.step(if code == KeyCode::Home { isize::MIN } else { isize::MAX });
            }
            // as wide as its cells, as fits, closed
            KeyCode::Left | KeyCode::Right if size => s.shape(code == KeyCode::Right),
            KeyCode::Left => s.col = s.col.saturating_sub(1),
            KeyCode::Right => s.col = (s.col + 1).min(last),
            KeyCode::Char('c') if ctrl => self.copy_from_sheet(false),
            KeyCode::Char('C') if plain && !typing => self.copy_from_sheet(true),
            KeyCode::Char('S') if plain && !typing => self.sort_sheet(),
            KeyCode::Char('A') if plain && !typing => self.next_measure(),
            KeyCode::Char('F') if plain && !typing => self.toggle_full(),
            KeyCode::Char('V') if plain && !typing => self.toggle_raw(),
            KeyCode::Char('U') if plain && !typing => self.undo_last(),
            KeyCode::Char('Y') if plain && !typing => self.redo_last(),
            KeyCode::Char('T') if plain && !typing && s.preview.json.is_some() => if !s.head { self.show_in_tree() },
            KeyCode::Tab | KeyCode::BackTab if s.words().is_empty() => self.info(if vim { "Nothing is looked for: / does" } else { "Nothing is looked for: type it" }),
            KeyCode::Tab | KeyCode::BackTab => s.step_match(!back),
            KeyCode::F(10) => self.quit_from_inside(),
            KeyCode::Char('q') if ctrl => self.quit_from_inside(),
            KeyCode::Char('Q') if plain && !typing => self.quit_from_inside(),
            KeyCode::F(4) => {
                self.leave_inside();
                self.start_edit();
            }
            KeyCode::Enter if s.typing => s.typing = false,
            // on a name: this column closed or opened, on to the next
            KeyCode::Enter if s.head => {
                let col = s.col;
                self.fold_column(col);
                if let Mode::Table(s) = &mut self.mode {
                    s.col = (col + 1).min(last);
                }
            }
            KeyCode::Enter => self.enter_cell(),
            KeyCode::Char('E') if plain && !typing && s.head => {
                s.turn_all();
                if s.filtered() {
                    self.ask_rows(false, true, false);
                }
            }
            KeyCode::Char('R') if plain && !typing && s.head => self.enter_cell(),
            KeyCode::Esc if s.typing || !s.filter.text().is_empty() => {
                s.typing = false;
                s.filter.set("");
                self.sheet_rows(false);
            }
            KeyCode::Esc if !s.picked.is_empty() || !s.cols.is_empty() => {
                s.picked.clear();
                s.cols.clear();
                s.picked_again();
                self.info("Nothing selected");
            }
            KeyCode::Esc => {
                // (out to another table or the tree, not to the file)
                if s.back.is_some() || s.outer.is_some() {
                    self.mark_place();
                }
                self.leave_sheet();
            }
            // (after `price:` the value follows, with a space or without)
            KeyCode::Char(' ') if plain && !vim && s.filter.text().trim_end().ends_with(':') => _ = s.filter.on_key(k),
            KeyCode::Char(' ') | KeyCode::Insert if plain && !typing && s.head => s.pick_column(),
            KeyCode::Char(' ') | KeyCode::Insert if plain && !typing => s.pick(),
            KeyCode::Char(_) if !plain && !(ctrl && matches!(code, KeyCode::Char('u' | 'w'))) => {}
            KeyCode::Char(_) | KeyCode::Backspace => {
                let was = s.words();
                s.filter.on_key(k);
                if s.words() != was {
                    self.sheet_rows(false);
                }
            }
            _ => {}
        }
    }

    /// At the end of number columns: the average, the sum, the range.
    pub(super) fn next_measure(&mut self) {
        self.measure = self.measure.next();
        self.info(self.measure.says());
    }

    /// The file read over the whole width, without the list; from the list, the focused file.
    pub(super) fn toggle_full(&mut self) {
        if !self.reading {
            if !self.focused().is_some_and(|e| !e.is_dir) {
                return self.info("Full width is for reading a file");
            }
            self.reading = true;
        }
        self.full = !self.full;
    }

    /// A CSV file as a table or as it is written, JSON as a tree, Markdown and HTML as a page or as written;
    /// it stays so for the files after it. The same place stays on top.
    pub(super) fn toggle_raw(&mut self) {
        let inside = self.leave_inside();
        let Some(e) = self.preview_entry().filter(|e| !e.is_dir && crate::preview::has_raw(&e.path)) else {
            return self.info("Only CSV, JSON, Markdown and HTML files have a raw view");
        };
        let top = inside.unwrap_or_else(|| self.source_line(&e.path, self.preview_offset(&e.path)));
        self.raw = !self.raw;
        self.read_find = None;
        self.raw_top = Some((e.path, top));
        self.ask_preview();
        self.info(if self.raw { "Raw: files as they are written" } else { "CSV files as tables, JSON as a tree, Markdown and HTML as pages" });
    }

    /// Pasted text goes into the cell or value being edited. False: there is none.
    pub(super) fn paste_in_cell(&mut self, t: &str) -> bool {
        let Some(Some(e)) = self.cell_edit() else { return false };
        if !e.saving {
            e.input.insert_str(&t.trim_end_matches(['\r', '\n']).replace("\r\n", " ").replace(char::is_control, " "));
        }
        true
    }

    /// Pasted text is looked for, or goes into the cell being edited.
    pub(super) fn paste_in_sheet(&mut self, t: &str) {
        if self.paste_in_cell(t) {
            return;
        }
        let Mode::Table(s) = &mut self.mode else { return };
        s.filter.insert_str(&t.replace(char::is_control, " "));
        self.sheet_rows(false);
    }

    /// The cell under the cursor onto the clipboard, or its column: the selected rows, else
    /// those shown, a line each. Selected columns: as CSV, with their names.
    fn copy_from_sheet(&mut self, column: bool) {
        let Mode::Table(s) = &self.mode else { return };
        let (t, col) = (s.table(), s.col);
        let rows = if s.picked.is_empty() { &s.view[..] } else { &s.picked[..] };
        let n = rows.len();
        let (text, what) = if !s.cols.is_empty() && (column || s.head) {
            let line = |cells: Vec<String>| cells.iter().map(|c| crate::table::csv_cell(c)).collect::<Vec<_>>().join(",") + "\n";
            // (made-up numbers aren't names)
            let mut text = if t.header { line(s.cols.iter().map(|&c| t.columns[c].name.clone()).collect()) } else { String::new() };
            rows.iter().for_each(|&r| text += &line(s.cols.iter().map(|&c| s.whole(r as usize, c)).collect()));
            let many = |n: usize, what: &str| format!("{} {what}{}", crate::ui::group_digits(n as u64), if n == 1 { "" } else { "s" });
            (text, format!("{} of {} as CSV", many(s.cols.len(), "column"), many(n, "row")))
        } else if s.head && !column {
            (t.columns[col].name.clone(), "The name of the column".to_string())
        } else if column {
            let cells: Vec<String> = rows.iter().map(|&r| s.whole(r as usize, col).replace("\r\n", " ").replace(['\n', '\r'], " ")).collect();
            (cells.join("\n"), format!("{} cell{} of {}", crate::ui::group_digits(n as u64), if n == 1 { "" } else { "s" }, t.columns[col].name))
        } else {
            let Some(r) = s.table_row() else { return };
            (s.whole(r, col), "The cell".to_string())
        };
        self.copy_text(text, what);
    }

    pub(super) fn copy_text(&mut self, text: String, what: String) {
        if text.is_empty() {
            return self.info("Nothing to copy: empty");
        }
        self.edit_clip = text.clone();
        if !cfg!(test) {
            let Some(c) = self.clipboard() else { return };
            if let Err(e) = c.set_text(text) {
                return self.fail(format!("Can't copy: {e}"));
            }
        }
        self.info(format!("{what} on the clipboard"));
    }
}
