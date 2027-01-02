//! Clicks, the wheel and drags.
use super::*;

impl App {
    /// The wheel over the list of commands: scrolled by `by` lines; the chosen row moves
    /// along when it would leave the rows shown (or the scroll margin).
    fn scroll_commands(&mut self, by: isize) {
        let (total, h) = self.hits.cmd_view;
        let lines = &self.hits.cmd_lines;
        if lines.is_empty() || h == 0 {
            return;
        }
        if !self.cmd.listing && crate::command::naming(&self.cmd.input.text()).is_none() {
            if !self.cmd.input.chars.is_empty() {
                return;
            }
            self.cmd.listing = true;
            self.cmd.pick = 0;
        }
        let s = (self.cmd.list_scroll as isize + by).clamp(0, total.saturating_sub(h) as isize) as usize;
        self.cmd.list_scroll = s;
        let margin = crate::ui::SCROLL_MARGIN.min(h.saturating_sub(1) / 2);
        let (lo, hi) = (if s == 0 { 0 } else { s + margin }, if s + h >= total { total } else { (s + h).saturating_sub(margin + 1) });
        let at = lines.get(self.cmd.pick).copied().unwrap_or(0);
        if at < lo {
            self.cmd.pick = lines.iter().position(|&l| l >= lo).unwrap_or(0);
        } else if at > hi {
            self.cmd.pick = lines.iter().rposition(|&l| l <= hi).unwrap_or(0);
        }
    }

    /// A click on the strip of changes: the differences scroll there.
    fn go_to_strip(&mut self, x: u16) {
        if let (Mode::Compare(c), Some(s)) = (&mut self.mode, &self.hits.diff_strip) {
            c.diff_scroll = s.line_at(x);
        }
    }

    /// What a click at (x, y) would act on, to light it up: where it is, and whether it
    /// removes or stops something. None where a click does nothing.
    pub(crate) fn clickable(&self, x: u16, y: u16) -> Option<(Rect, bool)> {
        let at = |r: &Rect| r.contains((x, y).into());
        if let Some((r, c)) = self.hits.areas.iter().rev().find(|(r, _)| at(r)) {
            return Some((*r, matches!(c, OnClick::Key(_, true) | OnClick::Eject(_) | OnClick::Unbookmark(_) | OnClick::DropCollection)));
        }
        let h = &self.hits;
        if at(&h.undo) {
            return None;
        }
        if self.can_stop() && at(&h.stop) {
            return Some((h.stop, true));
        }
        // a row of a list showing `rows` rows from `offset` on
        let row = |list: Rect, offset: usize, rows: usize| (at(&list) && offset + ((y - list.y) as usize) < rows).then_some(Rect { y, height: 1, ..list });
        let calm = |r: Option<Rect>| r.map(|r| (r, false));
        match &self.mode {
            // (the strip: the spot a click goes to)
            Mode::Compare(c) => calm(h.diff_strip.as_ref().filter(|s| at(&s.area)).map(|s| Rect { x, width: 1, ..s.area }).or_else(|| {
                // (half of something moved: only that half, the other is empty)
                row(h.list, c.offset, c.view.len()).map(|r| c.moved_side(c.offset + (y - h.list.y) as usize).map_or(r, |side| crate::app::CompareView::halves(r)[side]))
            })),
            Mode::History(_) => match h.jump_eject.iter().find(|(r, _)| at(r)) {
                Some((r, _)) => Some((*r, true)),
                None => calm(h.jump_rows.iter().map(|(r, _)| *r).find(|r| at(r)).or_else(|| if self.list_beside_jump() { row(h.list, h.list_offset, self.view.len()) } else { None })),
            },
            Mode::Command if self.cmd_list_shown() => calm(h.topics.iter().chain(&h.commands).map(|(r, _)| *r).find(|r| at(r))),
            Mode::Search(s) => calm(
                (h.hidden_chips.iter().map(|(r, _)| *r).chain(h.hidden_count).chain(h.facets.iter().map(|(r, _)| *r)).find(|r| at(r))).or_else(|| row(h.list, s.offset, s.hits.len())),
            ),
            Mode::MultiRename(d) => calm(h.rename_fields.iter().filter(|(_, n)| *n >= 10).map(|(r, _)| *r).find(|r| at(r)).or_else(|| row(h.rename_preview, d.scroll, d.items.len()))),
            Mode::Normal => {
                calm((h.preview_facets.iter().map(|(r, _)| *r).chain(h.folders.iter().map(|(r, _)| *r)).find(|r| at(r))).or_else(|| row(h.list, h.list_offset, self.view.len())))
            }
            _ => None,
        }
    }

    /// A click here does something else than one on the rest of its row in the jump list,
    /// where that would be a surprise: a drive's index, a bookmark made.
    pub(crate) fn click_of_its_own(&self, x: u16, y: u16) -> bool {
        self.hits.areas.iter().rev().find(|(r, _)| r.contains((x, y).into())).is_some_and(|(_, c)| matches!(c, OnClick::Index(_) | OnClick::Bookmark(_)))
    }

    /// The jump list is open to go somewhere (not to move or copy there): what is beside it
    /// takes clicks.
    fn list_beside_jump(&self) -> bool {
        matches!(&self.mode, Mode::History(h) if h.send.is_none())
    }

    /// A click on one of [`Hits::areas`]; false: there is none.
    fn click_area(&mut self, x: u16, y: u16) -> bool {
        let Some((_, click)) = self.hits.areas.iter().rev().find(|(r, _)| r.contains((x, y).into())).cloned() else { return false };
        let into = matches!(click, OnClick::Into(_));
        match click {
            OnClick::Key(k, _) => self.on_key(k),
            OnClick::Up(p) => {
                self.jump_stay();
                self.go_to_item(&p);
            }
            OnClick::Go(p) | OnClick::Into(p) => {
                if let Mode::Search(s) = &mut self.mode {
                    s.cancel();
                }
                self.jump_stay();
                self.mode = Mode::Normal;
                self.reading = false;
                if into { self.go_to(&p) } else { self.go_to_item(&p) }
            }
            OnClick::Jump => self.open_jump(),
            OnClick::Cell(row, col) => self.click_sheet(row, col),
            OnClick::Fold(col) => self.fold_column(col),
            OnClick::More { node, col, left } => self.click_more(node, col, left),
            OnClick::Below(row, col) => self.click_below(row, col),
            OnClick::Node(row) => self.click_tree(row),
            OnClick::Measure => self.next_measure(),
            OnClick::Undo => self.undo_last(),
            OnClick::Redo => self.redo_last(),
            OnClick::UndoList => self.toggle_undo_list(),
            OnClick::UndoEarlier => self.undo_now(),
            OnClick::Eject(root) => self.eject_drive(&root),
            OnClick::Index(root) => self.index_drive_at(&root),
            OnClick::Unbookmark(root) => self.unbookmark(&root),
            OnClick::CloseJump => self.jump_leave(),
            OnClick::DropCollection => self.jump_drop_collection(),
            OnClick::Bookmark(root) => self.bookmark_from_list(&root),
        }
        true
    }

    pub fn on_mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        // (while something is dragged nothing lights up)
        self.mouse = (!matches!(m.kind, MouseEventKind::Drag(_))).then_some((x, y));
        if m.kind == MouseEventKind::Moved {
            return;
        }
        // the undo popup lies over the rest; a click beside it closes it
        if matches!(m.kind, MouseEventKind::Down(_)) && self.undo_view.is_some() {
            if self.hits.undo.contains((x, y).into()) {
                self.click_area(x, y);
                return;
            }
            if !self.hits.areas.iter().any(|(r, c)| r.contains((x, y).into()) && *c == OnClick::UndoList) {
                self.undo_view = None;
            }
        }
        // a scrollbar: pressed, it jumps there; dragged, it follows; let go, done
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(b) = self.bar_at(x, y) {
                    self.dragging = Some(b);
                    return self.drag_bar(b, y);
                }
                self.dragging_strip = self.hits.diff_strip.as_ref().is_some_and(|s| s.area.contains((x, y).into()));
                if self.dragging_strip {
                    return self.go_to_strip(x);
                }
            }
            // the strip of changes: the same
            MouseEventKind::Drag(MouseButton::Left) if self.dragging_strip => return self.go_to_strip(x),
            MouseEventKind::Up(_) if std::mem::take(&mut self.dragging_strip) => return,
            MouseEventKind::Drag(MouseButton::Left) if let Some(b) = self.dragging => return self.drag_bar(b, y),
            MouseEventKind::Up(_) if self.dragging.take().is_some() => return,
            _ => {}
        }
        if m.kind == MouseEventKind::Down(MouseButton::Left) && self.can_stop() && self.hits.stop.contains((x, y).into()) {
            return self.stop_running();
        }
        if m.kind == MouseEventKind::Down(MouseButton::Left) && self.click_area(x, y) {
            // (still there: a key was pressed only so to say)
            self.mouse = Some((x, y));
            return;
        }
        // compare: the wheel scrolls the pairs, or over the differences scrolls them;
        // a click focuses a pair
        if matches!(self.mode, Mode::Compare(_)) {
            // a file on one side only, previewed: the wheel scrolls it
            let p = self.hits.preview;
            let over = x >= p.x && x < p.x + p.width && y >= p.y && y < p.y + p.height;
            match m.kind {
                MouseEventKind::ScrollDown if over && self.preview_entry().is_some() => return self.scroll_preview_by(3),
                MouseEventKind::ScrollUp if over && self.preview_entry().is_some() => return self.scroll_preview_by(-3),
                _ => {}
            }
        }
        if let Mode::Compare(c) = &mut self.mode {
            let inside = |r: Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
            let (list, facts) = (self.hits.list, self.hits.preview);
            let n = c.view.len();
            match m.kind {
                MouseEventKind::ScrollDown if inside(facts) => c.diff_scroll += 3,
                MouseEventKind::ScrollUp if inside(facts) => c.diff_scroll = c.diff_scroll.saturating_sub(3),
                // (the cursor stays where it is, as in the other lists)
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if inside(list) => {
                    c.follow = false;
                    c.offset = if m.kind == MouseEventKind::ScrollDown { (c.offset + 3).min(n.saturating_sub(list.height as usize)) } else { c.offset.saturating_sub(3) };
                }
                MouseEventKind::Down(MouseButton::Left) if inside(list) => {
                    let row = c.offset + (y - list.y) as usize;
                    if row < n {
                        c.cursor = row;
                    }
                }
                _ => return,
            }
            self.ask_diff();
            self.ask_preview();
            return;
        }
        // a drive's eject icon in the jump list: the list stays open, its cursor where it is
        if matches!(self.mode, Mode::History(_))
            && matches!(m.kind, MouseEventKind::Down(MouseButton::Left))
            && let Some((_, root)) = self.hits.jump_eject.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y == r.y).cloned()
        {
            self.eject_from_list(&root);
            return;
        }
        // a row of the jump list: go there (as Enter on it)
        if matches!(self.mode, Mode::History(_))
            && matches!(m.kind, MouseEventKind::Down(MouseButton::Left))
            && let Some(&(_, i)) = self.hits.jump_rows.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y == r.y)
        {
            if let Mode::History(h) = &mut self.mode {
                h.cursor = i;
            }
            self.history_follow();
            self.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            return;
        }
        // a help topic in the list: open it
        if matches!(self.mode, Mode::Command)
            && self.cmd_list_shown()
            && matches!(m.kind, MouseEventKind::Down(MouseButton::Left))
            && let Some(&(_, name)) = self.hits.topics.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y == r.y)
        {
            self.cmd.topic = Some(name);
            self.cmd.topic_scroll = 0;
            return;
        }
        // a command in the list: run it (one taking arguments: typed, to add them)
        if matches!(self.mode, Mode::Command)
            && self.cmd_list_shown()
            && matches!(m.kind, MouseEventKind::Down(MouseButton::Left))
            && let Some(&(_, name)) = self.hits.commands.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y == r.y)
        {
            if crate::command::usage(name).is_some() {
                self.cmd.input.set(&format!("{name} "));
            } else {
                self.cmd.input.set(name);
                self.cmd.pick = 0;
                self.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            return;
        }
        // a table: the wheel scrolls it (a click: see click_area)
        if let Mode::Table(s) = &mut self.mode {
            if self.hits.preview.contains((x, y).into()) {
                match m.kind {
                    MouseEventKind::ScrollDown => (s.top, s.follow) = (s.top + 3, false),
                    MouseEventKind::ScrollUp => (s.top, s.follow) = (s.top.saturating_sub(3), false),
                    _ => {}
                }
            }
            return;
        }
        if let Mode::Tree(t) = &mut self.mode {
            if self.hits.preview.contains((x, y).into()) {
                match m.kind {
                    MouseEventKind::ScrollDown => (t.top, t.follow) = (t.top + 3, false),
                    MouseEventKind::ScrollUp => (t.top, t.follow) = (t.top.saturating_sub(3), false),
                    _ => {}
                }
            }
            return;
        }
        // quick edit: click, drag, double-click, wheel in the text
        if let Mode::Edit(ed) = &mut self.mode {
            let r = self.hits.preview;
            let inside = x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
            match m.kind {
                MouseEventKind::Down(MouseButton::Left) if inside => ed.click(x, y, m.modifiers.contains(KeyModifiers::SHIFT)),
                MouseEventKind::Drag(MouseButton::Left) => ed.drag(x, y),
                MouseEventKind::ScrollDown if inside => ed.scroll(3),
                MouseEventKind::ScrollUp if inside => ed.scroll(-3),
                _ => {}
            }
            return;
        }
        if let Mode::Search(s) = &mut self.mode {
            // a row of what's hidden: show that again
            if matches!(m.kind, MouseEventKind::Down(MouseButton::Left))
                && let Some(&(_, k)) = self.hits.hidden_chips.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y == r.y)
            {
                s.unhide(k);
                return;
            }
            // "n hidden" in the bottom border: open or close that list
            if matches!(m.kind, MouseEventKind::Down(MouseButton::Left))
                && let Some(r) = self.hits.hidden_count
                && x >= r.x
                && x < r.x + r.width
                && y == r.y
            {
                s.hidden_open = !s.hidden_open;
                self.search_hidden_open = s.hidden_open;
                return;
            }
            match m.kind {
                // the wheel scrolls; the focused hit stays
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if {
                    let r = self.hits.preview;
                    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
                } =>
                {
                    self.scroll_preview(x, y, if m.kind == MouseEventKind::ScrollDown { 3 } else { -3 });
                }
                // over the sidebar summary: every extension listed scrolls, else all of it
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
                    if (s.all_exts || self.hits.side_more > 0) && { let r = self.hits.summary; x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height } =>
                {
                    let down = m.kind == MouseEventKind::ScrollDown;
                    s.filter_follow = false;
                    // (the extensions first; at their end the rest)
                    let ext_most = if s.all_exts { s.summary.exts.len().saturating_sub(self.hits.ext_rows) } else { 0 };
                    if if down { s.ext_offset >= ext_most } else { s.side_offset > 0 } {
                        s.side_offset = if down { (s.side_offset + 3).min(self.hits.side_more) } else { s.side_offset.saturating_sub(3) };
                        return;
                    }
                    s.ext_offset = if m.kind == MouseEventKind::ScrollDown { (s.ext_offset + 3).min(s.summary.exts.len().saturating_sub(self.hits.ext_rows)) } else { s.ext_offset.saturating_sub(3) };
                }
                MouseEventKind::ScrollDown => {
                    s.follow = false;
                    let h = self.hits.list.height as usize;
                    s.offset = (s.offset + 3).min(s.hits.len().saturating_sub(h));
                }
                MouseEventKind::ScrollUp => {
                    s.follow = false;
                    s.offset = s.offset.saturating_sub(3);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    let l = self.hits.list;
                    if let Some((_, facet)) = self.hits.facets.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y == r.y) {
                        s.tick(facet);
                        if s.in_filters {
                            s.filter_at = Some(facet.clone());
                        }
                        s.follow = true;
                    } else if x >= l.x && x < l.x + l.width && y >= l.y && y < l.y + l.height {
                        s.cursor = (s.offset + (y - l.y) as usize).min(s.hits.len().saturating_sub(1));
                        s.in_filters = false;
                        s.follow = true;
                    }
                }
                _ => {}
            }
            return;
        }
        if let Mode::MultiRename(d) = &mut self.mode {
            // a click on a field focuses it, on a switch flips it
            if matches!(m.kind, MouseEventKind::Down(MouseButton::Left))
                && let Some(&(rect, n)) = self.hits.rename_fields.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height)
            {
                match n {
                    0..=4 => {
                        d.field = n;
                        // on the input line: the cursor goes where clicked
                        if y == rect.y + 1 {
                            let inp = d.input();
                            inp.cursor = (x.saturating_sub(rect.x + 1) as usize).min(inp.chars.len());
                        }
                    }
                    10 => d.keep_ext = !d.keep_ext,
                    11 => d.regex = !d.regex,
                    12 => d.plain = !d.plain,
                    _ => d.ignore_case = !d.ignore_case,
                }
                return;
            }
            let r = self.hits.rename_preview;
            if x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height {
                match m.kind {
                    MouseEventKind::ScrollDown => d.scroll += 3,
                    MouseEventKind::ScrollUp => d.scroll = d.scroll.saturating_sub(3),
                    // a click on a row: left out, or back in
                    MouseEventKind::Down(MouseButton::Left) => {
                        let i = d.scroll + (y - r.y) as usize;
                        d.toggle_skip(i);
                        d.row = i.min(d.items.len().saturating_sub(1));
                    }
                    _ => {}
                }
            }
            return;
        }
        // the command line: the wheel over the output scrolls it; anything else goes back
        // to the list and is handled there
        if matches!(self.mode, Mode::Command) {
            let r = self.hits.preview;
            let over = x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
            match m.kind {
                // a help page open: the wheel scrolls it
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if over && self.cmd.topic.is_some() => {
                    let s = &mut self.cmd.topic_scroll;
                    *s = if m.kind == MouseEventKind::ScrollUp { s.saturating_sub(3) } else { *s + 3 };
                    return;
                }
                // the list of commands: the wheel scrolls it, the chosen row kept in view
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if over && self.cmd_list_shown() => {
                    self.scroll_commands(if m.kind == MouseEventKind::ScrollUp { -3 } else { 3 });
                    return;
                }
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if over => {
                    let max = self.output_most();
                    if let Some(run) = &mut self.cmd.run {
                        run.scroll = if m.kind == MouseEventKind::ScrollUp { (run.scroll + 3).min(max) } else { run.scroll.saturating_sub(3) };
                    }
                    return;
                }
                MouseEventKind::Moved | MouseEventKind::Drag(_) | MouseEventKind::Up(_) => return,
                _ => self.mode = Mode::Normal,
            }
        }
        let inside = |r: Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        // the lists and the preview beside the jump list: the wheel scrolls them, a click
        // on something there closes it and is handled as always
        let mut beside = false;
        if self.list_beside_jump() {
            let row = inside(self.hits.list) && self.hits.list_offset + ((y - self.hits.list.y) as usize) < self.view.len();
            let other = self.panel.is_some() && inside(self.hits.panel);
            match m.kind {
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => beside = other || inside(self.hits.list) || inside(self.hits.preview),
                MouseEventKind::Down(MouseButton::Left) if row || other || self.hits.preview_facets.iter().any(|(r, _)| inside(*r)) => self.jump_stay(),
                _ => {}
            }
        }
        if !matches!(self.mode, Mode::Normal) && !beside {
            return;
        }
        let click = matches!(m.kind, MouseEventKind::Down(MouseButton::Left));
        if click && self.panel.is_some() && inside(self.hits.panel_close) {
            self.close_panel();
            return;
        }
        // the target panel: a click swaps, the wheel scrolls it
        if self.panel.is_some() && inside(self.hits.panel) {
            let h = self.hits.panel.height as usize;
            match m.kind {
                MouseEventKind::Down(MouseButton::Left) => self.swap_panel(),
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                    // (the frame's two lines aren't rows)
                    let rows = self.panel.as_ref().map_or(0, |p| self.other_rows(p).len());
                    let at = self.hits.panel_offset;
                    if let Some(p) = self.panel.as_mut() {
                        let max = rows.saturating_sub(h.saturating_sub(2));
                        p.offset = if m.kind == MouseEventKind::ScrollDown { (at + 3).min(max) } else { at.saturating_sub(3) };
                        p.scrolled = true;
                        self.hits.panel_offset = p.offset;
                    }
                }
                _ => {}
            }
            return;
        }
        match m.kind {
            // over the preview text: scroll that
            MouseEventKind::ScrollDown if self.scroll_preview(x, y, 3) => {}
            MouseEventKind::ScrollUp if self.scroll_preview(x, y, -3) => {}
            // the wheel scrolls; the focused file stays
            MouseEventKind::ScrollDown => {
                self.follow = false;
                let h = self.hits.list.height as usize;
                self.offset = (self.offset + 3).min(self.view.len().saturating_sub(h));
            }
            MouseEventKind::ScrollUp => {
                self.follow = false;
                self.offset = self.offset.saturating_sub(3);
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, facet)) = self.hits.preview_facets.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y == r.y).cloned() {
                    self.search_folder_for(facet);
                    return;
                }
                if inside(self.hits.list) {
                    let r = self.hits.list_offset + (y - self.hits.list.y) as usize;
                    if r >= self.view.len() {
                        return;
                    }
                    if m.modifiers.contains(KeyModifiers::CONTROL) {
                        self.toggle_select(r);
                        self.cursor = r;
                        return;
                    }
                    if m.modifiers.contains(KeyModifiers::SHIFT) {
                        let a = self.cursor;
                        self.select_range(a, r, true);
                        self.cursor = r;
                        return;
                    }
                    let double = self.last_click.is_some_and(|(t, row)| row == r && t.elapsed() < Duration::from_millis(400));
                    self.cursor = r;
                    // (a folder line: its arrow opens and collapses at once)
                    if self.group_at(r).is_some() && x < self.hits.list.x + 3 {
                        self.last_click = None;
                        self.toggle_fold();
                    } else if double {
                        self.last_click = None;
                        self.open_focused();
                    } else {
                        self.last_click = Some((Instant::now(), r));
                    }
                    return;
                }
                if let Some((_, p)) = self.hits.folders.iter().find(|(r, _)| inside(*r)) {
                    // an item of the selection box: its folder, on it; a folder row: there
                    let p = p.clone();
                    if self.selection.contains(&p) {
                        self.go_to_item(&p);
                    } else {
                        self.go_to(&p);
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right)
                if inside(self.hits.list) => {
                    let r = self.hits.list_offset + (y - self.hits.list.y) as usize;
                    if r < self.view.len() {
                        self.toggle_select(r);
                        self.cursor = r;
                    }
                }
            _ => {}
        }
    }

    /// The scrollbar at (x, y), the one drawn last. While something is asked in a box over the
    /// lists, those stay as they are.
    fn bar_at(&self, x: u16, y: u16) -> Option<crate::app::ScrollBar> {
        use crate::app::Scrolls;
        let b = *self.hits.scrollbars.iter().rev().find(|b| b.at.contains((x, y).into()))?;
        match &self.mode {
            Mode::Normal | Mode::Input { .. } | Mode::Edit(_) | Mode::Table(_) | Mode::Tree(_) | Mode::Command | Mode::Compare(_) | Mode::Search(_) => Some(b),
            Mode::MultiRename(_) => (b.scrolls == Scrolls::RenameNames).then_some(b),
            _ => None,
        }
    }

    /// How far a command's output can be scrolled up (0: all of it shows).
    pub(super) fn output_most(&self) -> usize {
        self.hits.scrollbars.iter().find(|b| b.scrolls == crate::app::Scrolls::Output).map_or(0, |b| b.total - b.view)
    }

    /// A scrollbar held at row `y`: what it scrolls shows the part there (the top of the
    /// bar: the start; its bottom: the end). The cursor stays where it is.
    fn drag_bar(&mut self, b: crate::app::ScrollBar, y: u16) {
        let span = b.at.height.saturating_sub(1).max(1) as f32;
        let k = (y.saturating_sub(b.at.y) as f32 / span).clamp(0.0, 1.0);
        let offset = (k * b.total.saturating_sub(b.view) as f32).round() as usize;
        match b.scrolls {
            crate::app::Scrolls::List => {
                self.follow = false;
                self.offset = offset;
            }
            crate::app::Scrolls::RenameNames => {
                if let Mode::MultiRename(d) = &mut self.mode {
                    d.scroll = offset;
                }
            }
            crate::app::Scrolls::Search => {
                if let Some(s) = self.search_mut() {
                    s.follow = false;
                    s.offset = offset;
                }
            }
            crate::app::Scrolls::Filters => {
                if let Some(s) = self.search_mut() {
                    s.filter_follow = false;
                    s.side_offset = offset;
                }
            }
            crate::app::Scrolls::Compare => {
                if let Mode::Compare(c) = &mut self.mode {
                    c.follow = false;
                    c.offset = offset;
                }
            }
            crate::app::Scrolls::Differences => {
                if let Mode::Compare(c) = &mut self.mode {
                    c.diff_scroll = offset;
                }
            }
            crate::app::Scrolls::Preview => {
                if let Some(e) = self.preview_entry() {
                    // (wrapped, the last lines take more rows than counted: from the very last
                    // one the drawing fills the view)
                    let line = if self.wrap && k >= 1.0 { b.total - 1 } else { offset };
                    self.preview_scroll = Some((e.path, line, 0));
                }
            }
            crate::app::Scrolls::Sheet => {
                if let Mode::Table(s) = &mut self.mode {
                    (s.top, s.follow) = (offset, false);
                }
            }
            crate::app::Scrolls::Tree => {
                if let Mode::Tree(t) = &mut self.mode {
                    (t.top, t.follow) = (offset, false);
                }
            }
            crate::app::Scrolls::Panel => {
                if let Some(p) = self.panel.as_mut() {
                    p.offset = offset;
                    p.scrolled = true;
                }
            }
            crate::app::Scrolls::Commands => self.scroll_commands(offset as isize - self.cmd.list_scroll as isize),
            crate::app::Scrolls::Output => {
                if let Some(r) = &mut self.cmd.run {
                    r.scroll = b.total.saturating_sub(b.view + offset);
                }
            }
        }
    }

    pub fn on_paste(&mut self, t: &str) {
        if let Mode::Edit(ed) = &mut self.mode {
            ed.paste(t);
            return;
        }
        if matches!(self.mode, Mode::Tree(_)) {
            return self.paste_in_tree(t);
        }
        if matches!(self.mode, Mode::Table(_)) {
            return self.paste_in_sheet(t);
        }
        if let Mode::Input { input, .. } = &mut self.mode {
            input.insert_str(t);
            return;
        }
        if let Mode::Command = self.mode {
            self.cmd.input.insert_str(t);
            return;
        }
        if let Mode::MultiRename(d) = &mut self.mode {
            d.input().insert_str(t);
            d.want_dates();
            return;
        }
        if let Mode::Search(s) = &mut self.mode {
            s.typing().insert_str(t);
            s.refresh();
            return;
        }
        let t = t.trim();
        // a pasted path: go there
        let p = PathBuf::from(t);
        if p.is_absolute() && p.exists() {
            self.go_to(&p);
        } else {
            let f = format!("{}{}", self.filter, t);
            self.set_filter(f);
        }
    }
}
