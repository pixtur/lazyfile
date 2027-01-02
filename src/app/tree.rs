//! Inside a JSON file (`→` while reading one): a cursor on its values, opening and closing
//! them, a filter, copying a value or the way to it; lists of similar objects as a table.
use super::*;
use crate::json::{Found, How, Json, Part, Row};

/// Up to this many values are searched, or made a table, at once; more in a worker.
const AT_ONCE: usize = 200_000;
/// Opening all below a value stops at so many lines.
const ALL_ROWS: usize = 200_000;
const NOT_ALL: &str = "Not all opened: too many lines";

#[derive(Clone)]
pub struct Tree {
    pub preview: Arc<crate::preview::Preview>,
    pub json: Arc<Json>,
    open: HashSet<u32>,
    /// How many rows of a table show, where more than at first.
    shown: HashMap<u32, usize>,
    /// While filtering: what was opened or closed by hand against what the filter does.
    flipped: HashSet<u32>,
    pub filter: TextInput,
    /// The vim keys: typing goes into the filter.
    pub typing: bool,
    pub found: Option<Arc<Found>>,
    pub rows: Arc<Vec<Row>>,
    /// The cursor, one of the rows, and the first one on screen.
    pub row: usize,
    pub top: usize,
    /// Keep the cursor on screen (not while the wheel scrolls).
    pub follow: bool,
    /// What was just opened, one of the rows: as much of it as fits is to come on screen.
    unfolded: Option<usize>,
    /// The cursor's line is to come to the middle.
    center: bool,
    /// Other lines than before: the next scrolling is none that can be followed.
    still: bool,
    /// On the way to `top`: from where, since when.
    glide: Option<(f32, Instant)>,
    fold: Option<Fold>,
    /// Enter was pressed while a worker still looks.
    go: bool,
    /// A worker is at it; only its last answer counts.
    pub working: bool,
    asked: u64,
    /// What was looked for last, for `n` and `N`.
    pub last: Option<Arc<Found>>,
    /// The table last opened from here, as it was left.
    pub kept: Option<Box<sheet::Sheet>>,
    /// The table of the whole file this was opened from.
    from: Option<Box<sheet::Sheet>>,
    /// The cursor's value is being edited.
    pub edit: Option<sheet::CellEdit>,
}

/// What opens or closes, line by line, below the line `after`.
#[derive(Clone)]
struct Fold {
    after: usize,
    /// Its lines, as many as may show, and how many of the tree's they are (closing: none).
    lines: Vec<Row>,
    there: usize,
    opening: bool,
    start: Instant,
}

/// No more lines than this are on a screen.
const SCREEN: usize = 300;

/// Fast at first, slow into place.
pub(super) fn ease(start: Instant, time: Duration) -> f32 {
    let x = (start.elapsed().as_secs_f32() / time.as_secs_f32().max(0.001)).min(1.0);
    1.0 - (1.0 - x).powi(3)
}

/// What a worker made for a tree.
pub enum Done {
    /// ... with the lines that are left.
    Found(u64, Arc<Found>, Vec<Row>),
    Table(u64, Box<crate::table::Table>),
}

/// The table in the value the cursor is on, shown below the tree or the table that is in.
pub struct Below {
    json: Arc<Json>,
    pub node: u32,
    /// None: still being made.
    pub table: Option<Arc<crate::preview::Preview>>,
    asked: u64,
    /// Gone into as soon as it is there.
    enter: bool,
    /// ... with the cursor in this column, from that one on.
    to: Option<(usize, usize)>,
}

impl Tree {
    fn new(preview: Arc<crate::preview::Preview>) -> Option<Tree> {
        let json = preview.json.clone()?;
        let open = json.first_open();
        let mut t = Tree { preview, json, open, shown: HashMap::new(), flipped: HashSet::new(), filter: TextInput::new(""), typing: false, found: None, rows: Arc::default(), row: 0, top: 0, follow: true, unfolded: None, center: false, still: true, glide: None, fold: None, go: false, working: false, asked: 0, last: None, kept: None, from: None, edit: None };
        t.lay();
        Some(t)
    }

    /// The value the cursor is on: in a table, that of its row.
    pub fn node(&self) -> Option<u32> {
        self.rows.get(self.row).map(|r| r.node)
    }

    fn words(&self) -> Vec<String> {
        sheet::words(&self.filter)
    }

    /// The rows anew, the cursor on the same value, or what that is in.
    fn lay(&mut self) {
        let on = self.node();
        let (open, flipped, found) = (&self.open, &self.flipped, self.found.as_deref());
        let how = |n: u32| match found.map_or_else(|| open.contains(&n), |f| f.path.contains(&n) != flipped.contains(&n)) {
            false => How::Closed,
            true => How::Open,
        };
        self.rows = Arc::new(self.json.rows_up_to(how, |n| self.shown.get(&n).copied().unwrap_or(crate::json::TABLE_ROWS), found));
        if let Some(on) = on {
            self.go_near(on);
        }
        self.row = self.row.min(self.rows.len().saturating_sub(1));
        self.off_names();
    }

    /// The file begins with the names of a table's columns: the cursor is on its first row.
    fn off_names(&mut self) {
        if self.row == 0 && self.rows.first().is_some_and(|r| r.part == Part::Names) {
            self.row = 1;
        }
    }

    /// Onto `node`, or what it is in that has a line.
    fn go_near(&mut self, node: u32) {
        if !self.go_to(node) && !self.json.parents(node).into_iter().rev().any(|p| self.go_to(p)) {
            self.row = 0;
            self.off_names();
        }
    }

    fn go_to(&mut self, node: u32) -> bool {
        // (the first line of a table, of those it has)
        let mut at = self.rows.partition_point(|r| r.node < node);
        // (one without a line of its own, in a row of another: its first row)
        at += usize::from(self.rows.get(at).is_some_and(|r| r.part == Part::Names));
        let there = self.rows.get(at).is_some_and(|r| r.node == node || r.table == node);
        if there {
            (self.row, self.follow) = (at, true);
        }
        there
    }

    /// Opens what `node` is in and goes there, without a filter: in a table, to its row.
    pub fn reveal(&mut self, node: u32) {
        self.filter.set("");
        self.typing = false;
        self.back_to(node);
    }

    fn set_open(&mut self, node: u32, open: bool) {
        if !open {
            let inside = node..node + self.json.inside(node) as u32;
            self.shown.retain(|n, _| !inside.contains(n));
        }
        let as_found = self.found.as_ref().map(|f| f.path.contains(&node));
        let (set, member) = match as_found {
            Some(shown) => (&mut self.flipped, shown != open),
            None => (&mut self.open, open),
        };
        if member { set.insert(node) } else { set.remove(&node) };
    }

    /// All below `node` (and itself) opened or closed. False: not all, too many lines.
    fn all_below(&mut self, node: u32, open: bool) -> bool {
        let mut left = ALL_ROWS;
        let mut next = vec![node];
        while let Some(n) = next.pop() {
            if !self.json.opens(n) {
                continue;
            }
            if open && self.json.count(n) > left {
                self.lay();
                return false;
            }
            left = left.saturating_sub(self.json.count(n));
            self.set_open(n, open);
            next.extend(self.json.children(n));
            if !open {
                left = usize::MAX;
            }
        }
        self.lay();
        true
    }

    fn step(&mut self, by: isize) {
        self.row = self.row.saturating_add_signed(by).min(self.rows.len().saturating_sub(1));
        // (past the names of a table's columns and the empty line at its end, but not out)
        let skips = |r: usize| self.rows.get(r).is_some_and(|r| matches!(r.part, Part::Names | Part::Pad));
        if skips(self.row) {
            self.row = if by > 0 && self.row + 1 < self.rows.len() || self.row == 0 { self.row + 1 } else { self.row - 1 };
        }
    }

    /// The last line of what is open in line `at`.
    fn end(&self, at: usize) -> usize {
        let Some(r) = self.rows.get(at) else { return 0 };
        let least = r.depth + u16::from(r.open);
        let inside = self.rows[at + 1..].iter().take_while(|r| r.depth >= least).count();
        at + inside
    }

    /// Before drawing `height` lines: what was just opened comes on screen, as much of it as fits
    /// with a few lines above it, and the cursor stays there.
    fn scroll(&mut self, height: usize) {
        const ABOVE: usize = 3;
        if std::mem::take(&mut self.center) {
            self.top = self.row.saturating_sub(height / 2);
        }
        if let Some(at) = self.unfolded.take() {
            // (and the line after it: so its end is seen)
            let down = (self.end(at) + 2).saturating_sub(height).min(at.saturating_sub(ABOVE));
            self.top = self.top.max(down);
        }
        if self.follow {
            self.top = self.top.clamp((self.row + 1).saturating_sub(height), self.row);
        }
        self.top = self.top.min(self.rows.len().saturating_sub(height));
    }

    /// The lines to draw in `height`, each with its place in `rows` (None: it is closing), and
    /// the first one's. Scrolling and what opens take `time` to get there.
    pub fn frame(&mut self, height: usize, time: Duration) -> Vec<(Row, Option<usize>)> {
        let was = self.top;
        let at = self.glide.map_or(was as f32, |(from, start)| from + (was as f32 - from) * ease(start, time));
        self.scroll(height);
        let still = std::mem::take(&mut self.still) || !self.follow || time.is_zero();
        if still {
            self.glide = None;
        } else if self.top != was && (self.glide.is_some() || self.top.abs_diff(was) > 1) {
            // (from far away: the last screen of it)
            let (to, screen) = (self.top as f32, height as f32);
            self.glide = Some((at.clamp(to - screen, to + screen), Instant::now()));
        }
        self.glide.take_if(|g| g.1.elapsed() >= time);
        self.fold.take_if(|f| f.start.elapsed() >= time);
        let top = self.glide.map_or(self.top as f32, |(from, start)| from + (self.top as f32 - from) * ease(start, time)).round() as usize;
        let Some(f) = &self.fold else {
            let top = top.min(self.rows.len().saturating_sub(height));
            return self.rows.iter().copied().enumerate().skip(top).take(height).map(|(i, r)| (r, Some(i))).collect();
        };
        let k = if f.opening { ease(f.start, time) } else { 1.0 - ease(f.start, time) };
        let open = (f.lines.len() as f32 * k).round() as usize;
        let rest = f.after + 1 + f.there;
        let len = self.rows.len() - f.there + open;
        let line = |v: usize| match v.checked_sub(f.after + 1) {
            None => (self.rows[v], Some(v)),
            Some(i) if i < open => (f.lines[i], f.opening.then_some(v)),
            Some(i) => (self.rows[rest + i - open], Some(rest + i - open)),
        };
        (top.min(len.saturating_sub(height))..len).take(height).map(line).collect()
    }

    /// Still on the way.
    pub fn moving(&self) -> bool {
        self.glide.is_some() || self.fold.is_some()
    }

    /// The rows were `old`, and more or fewer below the cursor since: they come, or go.
    fn folds(&mut self, old: &[Row]) {
        let (at, now) = (self.row, self.rows.len());
        let (of, count) = if now > old.len() { (&self.rows[..], now - old.len()) } else { (old, old.len() - now) };
        let lines: Vec<Row> = of.iter().skip(at + 1).take(count.min(SCREEN)).copied().collect();
        let opening = now > old.len();
        // (only so many of them move: the others are below the screen anyway)
        self.fold = (!lines.is_empty() && at + 1 + count <= of.len()).then(|| Fold { after: at, lines, there: if opening { count } else { 0 }, opening, start: Instant::now() });
    }

    fn is_match(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|r| r.part == Part::Value && self.found.as_ref().is_some_and(|f| f.hits.contains(&r.node)))
    }

    /// To the next match, or the one before; the lines that lead to it come on screen, too.
    fn step_match(&mut self, down: bool) {
        let to = if down { (self.row + 1..self.rows.len()).find(|&r| self.is_match(r)) } else { (0..self.row).rev().find(|&r| self.is_match(r)) };
        self.row = to.unwrap_or(self.row);
        if !down {
            let lead = (0..self.row).rev().find(|&r| self.is_match(r)).map_or(0, |r| r + 1);
            self.top = self.top.min(lead);
        }
    }

    /// All lines again, the cursor on `node`, in the middle: in a table on its row, with what it
    /// is in opened there.
    fn back_to(&mut self, node: u32) {
        let line = self.row.saturating_sub(self.top);
        self.found = None;
        self.flipped.clear();
        let mut path = self.json.parents(node);
        path.push(node);
        let mut in_table = false;
        for w in path.windows(2) {
            let (p, c) = (w[0], w[1]);
            // (the whole file only with tables in it)
            let table = (p != 0 || self.json.nests) && self.json.is_rows(p);
            if table {
                let at = self.json.children(p).position(|n| n == c).unwrap_or(0);
                let shown = self.shown.entry(p).or_insert(crate::json::TABLE_ROWS);
                // (with some of those after it)
                if at >= *shown {
                    *shown = at + 1 + crate::json::TABLE_ROWS;
                }
            }
            // (a row opens only for what its cells don't show)
            let inside = |n: u32| (n..n + self.json.inside(n) as u32).contains(&node);
            if !in_table || p != node && self.json.nested(p).into_iter().any(inside) {
                self.open.insert(p);
            }
            in_table = table;
        }
        self.lay();
        self.go_near(node);
        self.top = self.row.saturating_sub(line);
        (self.center, self.follow) = (true, true);
        (self.fold, self.glide) = (None, None);
    }

    /// What Tab adds to the word being typed.
    pub fn hint(&self) -> &str {
        let at_end = self.filter.cursor == self.filter.chars.len() && self.filter.chars.last().is_some_and(|c| !c.is_whitespace() && *c != '&');
        self.found.as_ref().filter(|_| at_end && !self.working).map_or("", |f| &f.more)
    }

    /// The table Enter goes into: the one open in this row, else the one the row is in.
    fn enters(&self) -> Option<u32> {
        let row = self.rows.get(self.row)?;
        if let (Part::Entry(_), true) = (row.part, row.open)
            && let [x] = self.json.nested(row.node)[..]
            && self.json.is_rows(x)
        {
            return Some(x);
        }
        self.table()
    }

    /// To the line this one is under.
    fn go_up(&mut self) {
        let Some(depth) = self.rows.get(self.row).map(|r| r.depth) else { return };
        if let Some(at) = self.rows[..self.row].iter().rposition(|r| r.depth < depth && matches!(r.part, Part::Value | Part::Entry(_))) {
            (self.row, self.follow) = (at, true);
        }
    }

    /// The lines at the cursor's level under the same one, from it on down or up, the nearest first.
    fn siblings(&self, down: bool) -> Vec<usize> {
        let Some(depth) = self.rows.get(self.row).map(|r| r.depth) else { return Vec::new() };
        let lines: Box<dyn Iterator<Item = usize>> = if down { Box::new(self.row + 1..self.rows.len()) } else { Box::new((0..self.row).rev()) };
        // (what only parts the lines says nothing about their levels)
        let lines = lines.filter(|&i| !matches!(self.rows[i].part, Part::Names | Part::Pad));
        lines.take_while(|&i| self.rows[i].depth >= depth).filter(|&i| self.rows[i].depth == depth).collect()
    }

    /// To the next or previous line at this level, or the last or first one.
    fn go_beside(&mut self, down: bool, last: bool) {
        let beside = self.siblings(down);
        self.row = if last { beside.last() } else { beside.first() }.copied().unwrap_or(self.row);
    }

    /// Whether the cursor's line is open, or where it can't be, any beside it.
    fn open_beside(&self) -> bool {
        if self.turns() {
            return self.rows[self.row].open;
        }
        [false, true].into_iter().flat_map(|down| self.siblings(down)).any(|at| self.rows[at].open)
    }

    /// The cursor's line and those beside it opened or closed. False: not all, too many lines.
    fn turn_beside(&mut self, open: bool) -> bool {
        let mut beside = self.siblings(false);
        beside.reverse();
        beside.push(self.row);
        beside.extend(self.siblings(true));
        let (line, mut left, mut all) = (self.row.saturating_sub(self.top), ALL_ROWS, true);
        for at in beside {
            let Some(r) = self.rows.get(at).copied().filter(|r| r.open != open && self.turns_at(r) && !matches!(r.part, Part::More(_))) else { continue };
            if open && self.json.count(r.node) > left {
                all = false;
                break;
            }
            left = left.saturating_sub(if open { self.json.count(r.node) } else { 0 });
            self.set_open(r.node, open);
        }
        self.lay();
        // (the cursor's line stays where it is)
        (self.top, self.still) = (self.row.saturating_sub(line), true);
        all
    }

    /// To the next place, or the one before, of what was looked for last, round at the ends: which
    /// of how many. None: there is no other.
    fn next_match(&mut self, down: bool) -> Option<(usize, usize)> {
        let here = self.node()?;
        let mut hits: Vec<u32> = self.last.as_ref()?.hits.iter().copied().collect();
        hits.sort_unstable();
        let n = hits.len();
        let from = if down { hits.partition_point(|&h| h <= here) } else { hits.partition_point(|&h| h < here) + n - 1 };
        // (several in one row of a table are one place)
        for k in 0..n {
            let at = if down { from + k } else { from - k } % n;
            self.back_to(hits[at]);
            if self.node() != Some(here) {
                return Some((at + 1, n));
            }
        }
        None
    }

    /// The table the cursor is on, or in.
    pub fn table(&self) -> Option<u32> {
        self.rows.get(self.row).map(|r| r.table).filter(|&n| self.json.is_rows(n))
    }

    /// Whether the cursor's line can be opened (or closed).
    fn turns(&self) -> bool {
        self.rows.get(self.row).is_some_and(|r| self.turns_at(r))
    }

    fn turns_at(&self, r: &Row) -> bool {
        match r.part {
            Part::Value => self.json.opens(r.node),
            Part::Entry(_) => !self.json.nested(r.node).is_empty(),
            Part::More(_) => true,
            Part::Names | Part::Pad => false,
        }
    }

    fn take(&mut self, asked: u64, found: Arc<Found>, rows: Vec<Row>) {
        if asked != self.asked {
            return;
        }
        self.working = false;
        self.still = true;
        (self.fold, self.glide) = (None, None);
        self.flipped.clear();
        let on = self.node().filter(|n| found.hits.contains(n));
        let first = on.or_else(|| rows.iter().map(|r| r.node).find(|n| found.hits.contains(n)));
        (self.found, self.rows, self.row) = (Some(found), Arc::new(rows), 0);
        if let Some(n) = first {
            self.go_to(n);
        }
    }

    /// The file was written again, with the same values but for what they are.
    pub(super) fn renew(&mut self, json: &Arc<Json>, modified: Option<std::time::SystemTime>) {
        let mut p = self.preview.with_table(json.table(0));
        (p.body, p.line_map) = (crate::preview::Body::Text(Vec::new()), self.preview.line_map.clone());
        (p.json, p.modified) = (Some(json.clone()), modified);
        (self.preview, self.json) = (Arc::new(p), json.clone());
        self.kept = None;
        if let Some(s) = &mut self.from {
            s.renew(json, modified);
        }
        self.lay();
    }

    /// Shown again after a table or another place in it: nothing moves.
    pub(super) fn arrive(&mut self) {
        (self.follow, self.still, self.go) = (true, true, false);
        (self.glide, self.fold, self.unfolded) = (None, None, None);
    }

    /// The cursor is on a single value in a line of its own.
    pub fn plain(&self) -> Option<u32> {
        let r = self.rows.get(self.row).filter(|r| r.part == Part::Value)?;
        (!matches!(self.json.kind(r.node), crate::json::Kind::Object | crate::json::Kind::List)).then_some(r.node)
    }

    /// The file with another value under the cursor, if that can be, and where it goes.
    pub(super) fn with_value(&self, new: &str, most: u64) -> Result<((std::path::PathBuf, crate::ops::Stamp, bool), String), String> {
        let at = sheet::on_disk(&self.preview, self.json.text(), most)?;
        Ok((at, self.json.with_value(self.plain().ok_or("Nothing there")?, new)?))
    }

    /// The line in the file the cursor is on.
    fn line(&self) -> usize {
        self.node().map_or(0, |n| self.json.line_of(n))
    }
}

impl App {
    /// The focused file's preview is a tree.
    pub(super) fn reading_tree(&self) -> bool {
        self.preview_entry().is_some_and(|e| self.preview.as_ref().is_some_and(|p| p.path == e.path && p.json.is_some() && matches!(p.body, crate::preview::Body::Text(_))))
    }

    /// Into the JSON being previewed: as it was left, if the file is the same.
    pub(super) fn open_tree(&mut self) {
        let Some(p) = self.preview.clone().filter(|_| self.reading_tree()) else { return };
        let hit = self.grep_line(&p.path).map(|l| l.saturating_sub(1) as usize);
        let offset = self.preview_offset(&p.path);
        let kept = self.tree_kept.take().filter(|t| t.preview.path == p.path && t.preview.modified == p.modified);
        let same = kept.is_some();
        let Some(mut t) = kept.or_else(|| Tree::new(p).map(Box::new)) else { return };
        if !same {
            self.places.clear();
        }
        match hit {
            Some(line) => t.reveal(t.json.at_line(line)),
            None if !same => (t.row, t.top) = (offset.min(t.rows.len().saturating_sub(1)), offset),
            None => {}
        }
        t.off_names();
        self.park_for_reading();
        self.mode = Mode::Tree(t);
    }

    /// Back to reading the file, or to the table of the whole file.
    pub(super) fn leave_tree(&mut self) {
        let Mode::Tree(mut t) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        if let Some(s) = t.from.take() {
            self.mode = Mode::Table(s);
            return;
        }
        let at = t.preview.shown_line(t.line());
        self.preview_scroll = Some((t.preview.path.clone(), at.saturating_sub(t.row.saturating_sub(t.top)), 0));
        self.tree_kept = Some(t);
        self.unpark_search();
        self.reading = true;
    }

    /// Out of the table and the tree, to the file. The line in it the cursor was on.
    pub(super) fn leave_inside(&mut self) -> Option<usize> {
        let line = match &self.mode {
            Mode::Table(s) => s.table_row().map(|r| s.table().line_of(r)),
            Mode::Tree(t) => Some(t.line()),
            _ => None,
        };
        loop {
            match &self.mode {
                Mode::Table(_) => self.leave_sheet(),
                Mode::Tree(_) => self.leave_tree(),
                _ => return line,
            }
        }
    }

    /// From a table made of JSON to the cursor's value in the tree.
    pub(super) fn show_in_tree(&mut self) {
        let Mode::Table(s) = &self.mode else { return };
        let Some(node) = s.at().or(s.entry()) else { return };
        self.mark_place();
        let Mode::Table(mut s) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        while let Some(o) = s.outer.take() {
            s = o;
        }
        let tree = match s.back.take() {
            Some(mut t) => {
                t.kept = Some(s);
                Some(t)
            }
            None => Tree::new(s.preview.clone()).map(|mut t| {
                t.from = Some(s);
                Box::new(t)
            }),
        };
        let Some(mut t) = tree else { return };
        t.reveal(node);
        self.mode = Mode::Tree(t);
    }

    /// Before drawing: the table in the cell the cursor is on is made, to show below. In the
    /// tree the tables show where they are.
    pub fn look_below(&mut self) {
        match &self.mode {
            Mode::Table(s) => {
                let at = s.at().map(|n| (s.preview.clone(), n));
                self.ask_below(at);
            }
            // (one about to be gone into)
            Mode::Tree(t) => {
                let nodes = [t.table(), t.enters()];
                self.below.take_if(|b| !b.enter || !nodes.contains(&Some(b.node)));
            }
            _ if !self.reading => self.below = None,
            _ => {}
        }
    }

    fn ask_below(&mut self, at: Option<(Arc<crate::preview::Preview>, u32)>) {
        let Some((preview, json, node)) = at.and_then(|(p, n)| p.json.clone().filter(|j| j.is_rows(n)).map(|j| (p, j, n))) else {
            self.below = None;
            return;
        };
        if self.below.as_ref().is_some_and(|b| b.node == node && Arc::ptr_eq(&b.json, &json)) {
            return;
        }
        let asked = sheet::next_ask();
        let mut below = Below { json: json.clone(), node, table: None, asked, enter: false, to: None };
        if json.inside(node) <= AT_ONCE {
            below.table = Some(Arc::new(preview.with_table(json.table(node))));
        } else {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Tree(Done::Table(asked, Box::new(json.table(node)))));
            });
        }
        self.below = Some(below);
    }

    /// Into the table shown below; as it was left, if it is the last one. False: there is none.
    pub(super) fn enter_below(&mut self) -> bool {
        self.enter_below_at(None)
    }

    fn enter_below_at(&mut self, to: Option<(usize, usize)>) -> bool {
        let (at, row) = match &self.mode {
            Mode::Tree(t) => {
                // (asked for before, and made now; a click on more columns is for those of this table)
                let made = self.below.as_ref().filter(|b| b.enter && b.table.is_some()).map(|b| b.node);
                let node = if to.is_some() { t.table() } else { made.or_else(|| t.enters()) };
                let row = t.rows.get(t.row).filter(|r| Some(r.table) == node).and_then(|r| match r.part {
                    Part::Entry(i) => Some(i as usize),
                    Part::More(i) => Some(i as usize),
                    _ => None,
                });
                (node.map(|n| (t.preview.clone(), n)), row)
            }
            Mode::Table(s) => (s.at().map(|n| (s.preview.clone(), n)), None),
            _ => return false,
        };
        self.ask_below(at);
        let Some(b) = &mut self.below else { return false };
        b.to = to.or(b.to);
        let Some(preview) = b.table.clone() else {
            b.enter = true;
            return true;
        };
        let (node, to) = (b.node, b.to.take());
        self.mark_place();
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Tree(mut t) => {
                let kept = t.kept.take_if(|s| s.node == node);
                self.mode = match kept.or_else(|| sheet::Sheet::inside(preview, node).map(Box::new)) {
                    Some(mut s) => {
                        s.back = Some(t);
                        Mode::Table(s)
                    }
                    None => Mode::Tree(t),
                };
            }
            Mode::Table(o) => {
                self.mode = match sheet::Sheet::inside(preview, node) {
                    Some(mut s) => {
                        s.outer = Some(o);
                        Mode::Table(Box::new(s))
                    }
                    None => Mode::Table(o),
                };
            }
            m => self.mode = m,
        }
        if let (Mode::Table(s), Some(row)) = (&mut self.mode, row) {
            s.onto(row);
        }
        if let (Mode::Table(s), Some((col, left))) = (&mut self.mode, to) {
            s.go_to_column(col, left);
        }
        true
    }

    /// A click on how many columns don't fit: into the table, on to them.
    pub(super) fn click_more(&mut self, node: Option<u32>, col: usize, left: usize) {
        if self.editing_cell() {
            return self.info("Enter saves the cell, Esc leaves it as it was");
        }
        let Some(node) = node else {
            if !matches!(self.mode, Mode::Table(_)) {
                self.open_sheet();
            }
            if let Mode::Table(s) = &mut self.mode {
                s.go_to_column(col, left);
            }
            return;
        };
        if matches!(self.mode, Mode::Normal | Mode::Search(_)) {
            self.open_tree();
        }
        if let Mode::Tree(t) = &mut self.mode {
            // (the tree as it was left may not show it)
            let Some(row) = t.rows.iter().position(|r| r.table == node && matches!(r.part, Part::Entry(_))) else { return };
            (t.row, t.follow) = (row, true);
        }
        self.enter_below_at(Some((col, left)));
    }

    /// A click in the table below goes into it, to that cell; one on a name sorts by it.
    pub(super) fn click_below(&mut self, row: Option<usize>, col: usize) {
        if self.enter_below() && matches!(self.mode, Mode::Table(_)) {
            self.click_sheet(row, col);
        }
    }

    pub(super) fn tree_done(&mut self, done: Done) {
        match done {
            Done::Found(asked, found, rows) => {
                if let Mode::Tree(t) = &mut self.mode {
                    t.take(asked, found, rows);
                    if !t.working && std::mem::take(&mut t.go) {
                        self.go_to_match();
                    }
                } else if let Some(t) = &mut self.tree_kept {
                    t.take(asked, found, rows);
                }
            }
            Done::Table(asked, table) => {
                let Some(b) = self.below.as_mut().filter(|b| b.asked == asked) else { return };
                let of = match &self.mode {
                    Mode::Tree(t) => &t.preview,
                    Mode::Table(s) => &s.preview,
                    _ => {
                        self.below = None;
                        return;
                    }
                };
                b.table = Some(Arc::new(of.with_table(*table)));
                if b.enter {
                    self.enter_below();
                }
            }
        }
    }

    pub(super) fn filter_tree(&mut self) {
        let Mode::Tree(t) = &mut self.mode else { return };
        t.asked = sheet::next_ask();
        let words = t.words();
        if words.is_empty() {
            t.working = false;
            // (what the cursor is on stays in sight)
            match t.node() {
                Some(n) if t.found.is_some() => t.back_to(n),
                _ => {
                    t.found = None;
                    t.still = true;
                    t.lay();
                }
            }
            return;
        }
        let (asked, json) = (t.asked, t.json.clone());
        let find = move || {
            let found = json.find(&words);
            let rows = json.rows(|n| if found.path.contains(&n) { How::Open } else { How::Closed }, Some(&found));
            (Arc::new(found), rows)
        };
        if t.json.len() <= AT_ONCE {
            let (found, rows) = find();
            return t.take(asked, found, rows);
        }
        t.working = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let (found, rows) = find();
            let _ = tx.send(Msg::Tree(Done::Found(asked, found, rows)));
        });
    }

    /// The search is done: all lines again, on the match the cursor is on.
    fn go_to_match(&mut self) {
        let Mode::Tree(t) = &mut self.mode else { return };
        if t.working {
            t.go = true;
        } else if t.rows.get(t.row).is_some() {
            self.mark_place();
            let Mode::Tree(t) = &mut self.mode else { return };
            t.typing = false;
            t.last = t.found.clone();
            t.filter.set("");
            self.filter_tree();
        }
    }

    /// A click on a line goes there; once there, it opens or closes it, or goes into the table.
    pub(super) fn click_tree(&mut self, row: usize) {
        if self.editing_cell() {
            return self.info("Enter saves the value, Esc leaves it as it was");
        }
        let Mode::Tree(t) = &mut self.mode else { return };
        if t.row == row {
            return if t.turns() || t.rows.get(row).is_some_and(|r| r.part == Part::Value) { self.turn_tree() } else { _ = self.enter_below() };
        }
        if t.rows.get(row).is_some_and(|r| !matches!(r.part, Part::Names | Part::Pad)) {
            (t.row, t.follow) = (row, true);
        }
    }

    /// A single value: its text is edited right there. Else opened or closed.
    fn edit_value(&mut self) {
        let most = self.cfg.edit_max_bytes;
        let Mode::Tree(t) = &mut self.mode else { return };
        let Some(n) = t.plain() else { return self.turn_tree() };
        let was = t.json.value(n);
        if was.contains(char::is_control) {
            return self.info("This value has several lines or tabs: F4 edits the file");
        }
        match sheet::on_disk(&t.preview, t.json.text(), most) {
            Ok(_) => t.edit = Some(sheet::CellEdit::new(was)),
            Err(why) => self.info(why),
        }
    }

    /// The cursor's value opened or closed; more rows of a table.
    fn turn_tree(&mut self) {
        let Mode::Tree(t) = &mut self.mode else { return };
        let Some(r) = t.rows.get(t.row).copied().filter(|_| t.turns()) else { return };
        if let Part::More(n) = r.part {
            t.shown.insert(r.table, n as usize + crate::json::MORE_ROWS);
        } else {
            t.set_open(r.node, !r.open);
        }
        let old = t.rows.clone();
        t.lay();
        t.folds(&old);
        // (more rows just go on where the line was: nothing moves for them)
        (t.follow, t.unfolded) = (true, (!r.open && !matches!(r.part, Part::More(_))).then_some(t.row));
    }

    /// Everything below the cursor opened or closed, and itself.
    fn turn_all_below(&mut self, open: bool) {
        let Mode::Tree(t) = &mut self.mode else { return };
        let Some(r) = t.rows.get(t.row).copied() else { return };
        let old = t.rows.clone();
        let all = t.all_below(r.node, open);
        t.unfolded = open.then_some(t.row);
        // (what was open in part already just gets longer)
        if !(r.open && open) {
            t.folds(&old);
        }
        if !all {
            self.info(NOT_ALL);
        }
    }

    /// In a tree or a table: Backspace with nothing typed is Esc.
    pub(super) fn back_key(&self, k: KeyEvent) -> KeyEvent {
        let typed = match &self.mode {
            Mode::Tree(t) => !t.filter.text().is_empty(),
            Mode::Table(s) => !s.filter.text().is_empty(),
            _ => true,
        };
        if k.code == KeyCode::Backspace && k.modifiers.is_empty() && !typed { KeyEvent::new(KeyCode::Esc, k.modifiers) } else { k }
    }

    /// The keys that go through a tree by its levels, in either scheme, while nothing is typed
    /// (the commander ones with letters only before a filter). False: none of them.
    fn on_level_key(&mut self, k: KeyEvent, vim: bool) -> bool {
        let half = (self.hits.preview.height as isize / 2).max(1);
        let Mode::Tree(t) = &mut self.mode else { return false };
        if let KeyCode::Char(c @ ('u' | 'd' | 'f' | 'b')) = k.code
            && vim
            && k.modifiers == KeyModifiers::CONTROL
        {
            t.step(match c {
                'u' => -half,
                'd' => half,
                'f' => 2 * half - 1,
                _ => 1 - 2 * half,
            });
            return true;
        }
        if k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
            return false;
        }
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let fresh = t.filter.text().is_empty();
        // (as the vim keys; `=`: all at this level, open or closed by turns)
        let code = match k.code {
            KeyCode::Up if shift => 'K',
            KeyCode::Down if shift => 'J',
            KeyCode::F(3) => if shift { 'N' } else { 'n' },
            KeyCode::Left if shift && vim => 'H',
            KeyCode::Right if shift && vim => 'L',
            KeyCode::Char(c) if vim && c != '=' => c,
            KeyCode::Home if shift && !vim => '0',
            KeyCode::End if shift && !vim => '$',
            KeyCode::Char(' ') if fresh => ' ',
            KeyCode::Char('L') if fresh && !vim => '=',
            _ => return false,
        };
        match code {
            'H' => t.go_up(),
            'L' => {
                let Some(r) = t.rows.get(t.row).copied().filter(|_| t.turns()) else { return true };
                let more = matches!(r.part, Part::More(_));
                if !r.open {
                    self.turn_tree();
                }
                // (more rows: the first of them is where the cursor is)
                if let Mode::Tree(t) = &mut self.mode
                    && !more
                {
                    t.step(1);
                }
            }
            'J' | 'K' => t.go_beside(code == 'J', false),
            '0' | '^' | '$' => t.go_beside(code == '$', true),
            'g' => t.step(isize::MIN),
            'c' | 'e' | '=' => {
                let open = if code == '=' { !t.open_beside() } else { code == 'e' };
                if !t.turn_beside(open) {
                    self.info(NOT_ALL);
                }
            }
            'C' | 'E' => self.turn_all_below(code == 'E'),
            ' ' => self.turn_tree(),
            'n' | 'N' if t.found.is_some() => t.step_match(code == 'n'),
            'n' | 'N' => {
                if t.last.is_none() {
                    self.info(if vim { "Nothing looked for yet: / finds keys and values" } else { "Nothing looked for yet: type to find keys and values" });
                } else if let Some((at, of)) = t.next_match(code == 'n') {
                    self.info(format!("Match {at} of {of}"));
                } else {
                    self.info("No other match");
                }
            }
            'y' => self.copy_from_tree(true),
            _ => return false,
        }
        true
    }

    pub(super) fn on_tree_key(&mut self, k: KeyEvent) {
        if self.editing_cell() {
            return self.on_cell_key(k);
        }
        let k = self.back_key(k);
        if self.on_place_key(k) {
            return;
        }
        let vim = self.cfg.vim_keys();
        let page = (self.hits.preview.height as isize - 1).max(1);
        let mac = self.mac_keys;
        let Mode::Tree(t) = &mut self.mode else { return };
        (t.follow, t.unfolded, t.go, t.fold) = (true, None, false, None);
        if !t.typing && self.on_level_key(k, vim) {
            return;
        }
        let Mode::Tree(t) = &mut self.mode else { return };
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let (code, all) = match k.code {
            KeyCode::Char(c) if vim && plain && !t.typing => match c {
                'h' => (KeyCode::Left, false),
                'j' => (KeyCode::Down, false),
                'k' => (KeyCode::Up, false),
                'l' => (KeyCode::Right, false),
                'G' => (KeyCode::End, false),
                '/' => return t.typing = true,
                'v' => (KeyCode::Char('V'), false),
                'f' => (KeyCode::Char('F'), false),
                'q' => (KeyCode::Char('Q'), false),
                'u' => (KeyCode::Char('U'), false),
                'V' | 'F' | 'Q' | 'U' | 'Y' => (k.code, false),
                _ => return,
            },
            c => (c, ctrl || mac && k.modifiers.contains(KeyModifiers::SHIFT)),
        };
        let typing = vim && t.typing;
        let on = t.rows.get(t.row).copied();
        match code {
            KeyCode::Up if t.found.is_some() => t.step_match(false),
            KeyCode::Down if t.found.is_some() => t.step_match(true),
            KeyCode::Up => t.step(-1),
            KeyCode::Down => t.step(1),
            KeyCode::PageUp => t.step(-page),
            KeyCode::PageDown => t.step(page),
            KeyCode::Home => t.step(isize::MIN),
            KeyCode::End => t.step(isize::MAX),
            KeyCode::Right | KeyCode::Left if all => self.turn_all_below(code == KeyCode::Right),
            KeyCode::Right => {
                let Some(r) = on.filter(|_| t.turns()) else { return };
                if r.open {
                    t.step(1);
                } else {
                    self.turn_tree();
                }
            }
            KeyCode::Left => {
                let Some(r) = on else { return };
                if r.open {
                    return self.turn_tree();
                }
                t.go_up();
            }
            KeyCode::Enter if t.found.is_some() || t.working => self.go_to_match(),
            KeyCode::Enter if t.typing => t.typing = false,
            KeyCode::Tab if !t.hint().is_empty() => {
                let more = t.hint().to_string();
                t.filter.insert_str(&more);
                self.filter_tree();
            }
            KeyCode::Enter => {
                if !self.enter_below() {
                    self.edit_value();
                }
            }
            KeyCode::Char('c') if ctrl => self.copy_from_tree(false),
            KeyCode::Char('C') if plain && !typing => self.copy_from_tree(true),
            KeyCode::Char('F') if plain && !typing => self.toggle_full(),
            KeyCode::Char('V') if plain && !typing => self.toggle_raw(),
            KeyCode::Char('U') if plain && !typing => self.undo_last(),
            KeyCode::Char('Y') if plain && !typing => self.redo_last(),
            KeyCode::F(10) => self.quit_from_inside(),
            KeyCode::Char('q') if ctrl => self.quit_from_inside(),
            KeyCode::Char('Q') if plain && !typing => self.quit_from_inside(),
            KeyCode::F(4) => {
                self.leave_inside();
                self.start_edit();
            }
            KeyCode::Esc if t.typing || !t.filter.text().is_empty() => {
                t.typing = false;
                t.filter.set("");
                self.filter_tree();
            }
            KeyCode::Esc => {
                if t.from.is_some() {
                    self.mark_place();
                }
                self.leave_tree();
            }
            KeyCode::Char(_) if !plain && !(ctrl && matches!(code, KeyCode::Char('u' | 'w'))) => {}
            KeyCode::Char(_) | KeyCode::Backspace => {
                let was = t.words();
                t.filter.on_key(k);
                if t.words() != was {
                    self.filter_tree();
                }
            }
            _ => {}
        }
    }

    /// Quits; while something is still being copied that asks first, over the file being read.
    pub(super) fn quit_from_inside(&mut self) {
        if self.pending > 0 {
            self.leave_inside();
        }
        self.request_quit();
    }

    pub(super) fn paste_in_tree(&mut self, s: &str) {
        if self.paste_in_cell(s) {
            return;
        }
        let Mode::Tree(t) = &mut self.mode else { return };
        t.filter.insert_str(&s.replace(char::is_control, " "));
        self.filter_tree();
    }

    /// The cursor's value onto the clipboard, or the way to it as jq writes it.
    fn copy_from_tree(&mut self, path: bool) {
        let Mode::Tree(t) = &self.mode else { return };
        let Some(n) = t.node() else { return };
        let (text, what) = match path {
            true => (t.json.path(n), if t.json.many { "The path (for jq -s)" } else { "The path" }),
            false => (t.json.value(n), "The value"),
        };
        self.copy_text(text, what.into());
    }
}
