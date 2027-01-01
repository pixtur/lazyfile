//! Inside a JSON file (`→` while reading one): a cursor on its values, opening and closing
//! them, a filter, copying a value or the way to it; lists of similar objects as a table.
use super::*;
use crate::json::{Found, How, Json, Part, Row};

/// Up to this many values are searched, or made a table, at once; more in a worker.
const AT_ONCE: usize = 200_000;
/// Opening all below a value stops at so many lines.
const ALL_ROWS: usize = 200_000;

pub struct Tree {
    pub preview: Arc<crate::preview::Preview>,
    pub json: Arc<Json>,
    open: HashSet<u32>,
    /// Tables that show as the entries they are, as something in them was gone to.
    entries: HashSet<u32>,
    /// How many rows of a table show, where more than at first.
    shown: HashMap<u32, usize>,
    /// While filtering: what was opened or closed by hand against what the filter does.
    flipped: HashSet<u32>,
    pub filter: TextInput,
    /// The vim keys: typing goes into the filter.
    pub typing: bool,
    pub found: Option<Arc<Found>>,
    pub rows: Vec<Row>,
    /// The cursor, one of the rows, and the first one on screen.
    pub row: usize,
    pub top: usize,
    /// Keep the cursor on screen (not while the wheel scrolls).
    pub follow: bool,
    /// Something was just opened: as much of it as fits is to come on screen.
    pub unfolded: bool,
    /// A worker is at it; only its last answer counts.
    pub working: bool,
    asked: u64,
    g_pending: bool,
    /// The table last opened from here, as it was left.
    pub kept: Option<Box<sheet::Sheet>>,
    /// The table of the whole file this was opened from.
    from: Option<Box<sheet::Sheet>>,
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
}

impl Tree {
    fn new(preview: Arc<crate::preview::Preview>) -> Option<Tree> {
        let json = preview.json.clone()?;
        let open = json.first_open();
        let mut t = Tree { preview, json, open, entries: HashSet::new(), shown: HashMap::new(), flipped: HashSet::new(), filter: TextInput::new(""), typing: false, found: None, rows: Vec::new(), row: 0, top: 0, follow: true, unfolded: false, working: false, asked: 0, g_pending: false, kept: None, from: None };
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
        let (open, entries, flipped, found) = (&self.open, &self.entries, &self.flipped, self.found.as_deref());
        let how = |n: u32| match found.map_or_else(|| open.contains(&n), |f| f.path.contains(&n) != flipped.contains(&n)) {
            false => How::Closed,
            true if entries.contains(&n) => How::Entries,
            true => How::Open,
        };
        self.rows = self.json.rows_up_to(how, |n| self.shown.get(&n).copied().unwrap_or(crate::json::TABLE_ROWS), found);
        if let Some(on) = on
            && !self.go_to(on)
        {
            let up = self.json.parents(on);
            if !up.iter().rev().any(|&p| self.go_to(p)) {
                self.row = 0;
            }
        }
        self.row = self.row.min(self.rows.len().saturating_sub(1));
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

    /// Opens what `node` is in and goes there, without a filter.
    pub fn reveal(&mut self, node: u32) {
        self.filter.set("");
        (self.found, self.typing) = (None, false);
        self.flipped.clear();
        let parents = self.json.parents(node);
        self.entries.extend(parents.iter().copied().filter(|&p| self.json.is_rows(p)));
        self.open.extend(parents);
        self.lay();
        self.go_to(node);
    }

    fn set_open(&mut self, node: u32, open: bool) {
        // (a table opened again: its first rows)
        self.entries.remove(&node);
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
            self.row = if by > 0 && self.row + 1 < self.rows.len() { self.row + 1 } else { self.row - 1 };
        }
    }

    /// The last line of what is open at the cursor; of a table's rows from it on, the last one.
    fn end(&self) -> usize {
        let Some(r) = self.rows.get(self.row) else { return 0 };
        let least = r.depth + u16::from(r.open);
        let inside = self.rows[self.row + 1..].iter().take_while(|r| r.depth >= least).count();
        self.row + inside
    }

    /// Before drawing `height` lines: what was just opened comes on screen, as much of it as fits
    /// with a few lines above it, and the cursor stays there.
    pub fn scroll(&mut self, height: usize) {
        const ABOVE: usize = 3;
        if std::mem::take(&mut self.unfolded) {
            let down = (self.end() + 1).saturating_sub(height).min(self.row.saturating_sub(ABOVE));
            self.top = self.top.max(down);
        }
        if self.follow {
            self.top = self.top.clamp((self.row + 1).saturating_sub(height), self.row);
        }
        self.top = self.top.min(self.rows.len().saturating_sub(height));
    }

    /// To the line this one is under.
    fn go_up(&mut self) {
        let Some(depth) = self.rows.get(self.row).map(|r| r.depth) else { return };
        if let Some(at) = self.rows[..self.row].iter().rposition(|r| r.depth < depth && matches!(r.part, Part::Value | Part::Entry(_))) {
            (self.row, self.follow) = (at, true);
        }
    }

    /// The table the cursor is on, or in.
    pub fn table(&self) -> Option<u32> {
        self.rows.get(self.row).map(|r| r.table).filter(|&n| self.json.is_rows(n))
    }

    /// Whether the cursor's line can be opened (or closed).
    fn turns(&self) -> bool {
        self.rows.get(self.row).is_some_and(|r| match r.part {
            Part::Value => self.json.opens(r.node),
            Part::Entry(_) => !self.json.nested(r.node).is_empty(),
            Part::More(_) => true,
            Part::Names | Part::Pad => false,
        })
    }

    fn take(&mut self, asked: u64, found: Arc<Found>, rows: Vec<Row>) {
        if asked != self.asked {
            return;
        }
        self.working = false;
        self.flipped.clear();
        let on = self.node().filter(|n| found.hits.contains(n));
        let first = on.or_else(|| rows.iter().map(|r| r.node).find(|n| found.hits.contains(n)));
        (self.found, self.rows, self.row) = (Some(found), rows, 0);
        if let Some(n) = first {
            self.go_to(n);
        }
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
        match hit {
            Some(line) => t.reveal(t.json.at_line(line)),
            None if !same => (t.row, t.top) = (offset.min(t.rows.len().saturating_sub(1)), offset),
            None => {}
        }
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
        t.top = t.row.saturating_sub(5);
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
                let node = t.table();
                self.below.take_if(|b| !b.enter || Some(b.node) != node);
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
        let mut below = Below { json: json.clone(), node, table: None, asked, enter: false };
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
        let (at, row) = match &self.mode {
            Mode::Tree(t) => {
                let row = t.rows.get(t.row).and_then(|r| match r.part {
                    Part::Entry(i) => Some(i as usize),
                    Part::More(i) => Some(i as usize),
                    _ => None,
                });
                (t.table().map(|n| (t.preview.clone(), n)), row)
            }
            Mode::Table(s) => (s.at().map(|n| (s.preview.clone(), n)), None),
            _ => return false,
        };
        self.ask_below(at);
        let Some(b) = &mut self.below else { return false };
        let Some(preview) = b.table.clone() else {
            b.enter = true;
            return true;
        };
        let node = b.node;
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
        true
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

    fn filter_tree(&mut self) {
        let Mode::Tree(t) = &mut self.mode else { return };
        t.asked = sheet::next_ask();
        let words = t.words();
        if words.is_empty() {
            t.working = false;
            // (what the cursor is on stays in sight)
            match t.rows.get(t.row).map(|r| if r.part == Part::Value { r.node } else { r.table }) {
                Some(n) if t.found.is_some() => {
                    let (text, typing) = (t.filter.text(), t.typing);
                    t.reveal(n);
                    t.filter.set(&text);
                    t.typing = typing;
                }
                _ => {
                    t.found = None;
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

    /// A click on a line goes there; once there, it opens or closes it, or goes into the table.
    pub(super) fn click_tree(&mut self, row: usize) {
        let Mode::Tree(t) = &mut self.mode else { return };
        if t.row == row {
            return if t.turns() || t.rows.get(row).is_some_and(|r| r.part == Part::Value) { self.turn_tree() } else { _ = self.enter_below() };
        }
        if t.rows.get(row).is_some_and(|r| !matches!(r.part, Part::Names | Part::Pad)) {
            (t.row, t.follow) = (row, true);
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
        t.lay();
        (t.follow, t.unfolded) = (true, !r.open);
    }

    pub(super) fn on_tree_key(&mut self, k: KeyEvent) {
        let vim = self.cfg.vim_keys();
        let page = (self.hits.preview.height as isize - 1).max(1);
        let mac = self.mac_keys;
        let Mode::Tree(t) = &mut self.mode else { return };
        (t.follow, t.unfolded) = (true, false);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let g = std::mem::take(&mut t.g_pending);
        let (code, all) = match k.code {
            KeyCode::Char(c) if vim && plain && !t.typing => match c {
                'h' => (KeyCode::Left, false),
                'j' => (KeyCode::Down, false),
                'k' => (KeyCode::Up, false),
                'l' => (KeyCode::Right, false),
                'H' => (KeyCode::Left, true),
                'L' => (KeyCode::Right, true),
                'G' => (KeyCode::End, false),
                'g' if g => (KeyCode::Home, false),
                'g' => return t.g_pending = true,
                '/' => return t.typing = true,
                'c' => (KeyCode::Char('C'), false),
                'v' => (KeyCode::Char('V'), false),
                'f' => (KeyCode::Char('F'), false),
                'q' => (KeyCode::Char('Q'), false),
                'C' | 'V' | 'F' | 'Q' => (k.code, false),
                _ => return,
            },
            c => (c, ctrl || mac && k.modifiers.contains(KeyModifiers::SHIFT)),
        };
        let typing = vim && t.typing;
        let on = t.rows.get(t.row).copied();
        match code {
            KeyCode::Up => t.step(-1),
            KeyCode::Down => t.step(1),
            KeyCode::PageUp => t.step(-page),
            KeyCode::PageDown => t.step(page),
            KeyCode::Home => t.step(isize::MIN),
            KeyCode::End => t.step(isize::MAX),
            KeyCode::Right | KeyCode::Left if all => {
                let Some(r) = on else { return };
                t.unfolded = code == KeyCode::Right;
                if !t.all_below(r.node, code == KeyCode::Right) {
                    self.info("Not all opened: too many lines");
                }
            }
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
            KeyCode::Enter if t.typing => t.typing = false,
            KeyCode::Enter => {
                if !self.enter_below() {
                    self.turn_tree();
                }
            }
            KeyCode::Char('c') if ctrl => self.copy_from_tree(false),
            KeyCode::Char('C') if plain && !typing => self.copy_from_tree(true),
            KeyCode::Char('F') if plain && !typing => self.toggle_full(),
            KeyCode::Char('V') if plain && !typing => self.toggle_raw(),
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
            KeyCode::Esc => self.leave_tree(),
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
