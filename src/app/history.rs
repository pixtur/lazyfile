//! The folder history (Alt+← / Alt+→) and the jump list (`` ` ``): where you are, the bookmarks, the drives, the history.
use super::*;

/// The most folders the jump list shows from the folder index.
const FOUND: usize = 10;

impl App {
    /// Alt+← / Alt+→: the folder before (or after) in the history.
    pub(super) fn step_history(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        // folders gone since are skipped
        while let Some(p) = from.pop() {
            if listable(&p) {
                to.push(self.cwd.clone());
                self.look_at(&p);
                return;
            }
        }
        self.info(if back { "Nothing before this in the history" } else { "Nothing after this in the history" });
    }

    /// Eject the drive at `path`, from the jump list (Ctrl+E on it, a click on its icon).
    pub(super) fn eject_from_list(&mut self, path: &Path) {
        // the list stays open; the list behind it steps off the drive (back where
        // the list was opened, or home if that's on the drive too)
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        if let Mode::History(h) = &mut self.mode
            && h.origin.starts_with(path)
        {
            h.origin = home.clone();
        }
        if self.cwd.starts_with(path) {
            let origin = match &self.mode {
                Mode::History(h) => h.origin.clone(),
                _ => home,
            };
            self.look_at(&origin);
        }
        self.eject_drive(path);
    }

    /// Show `dir` without it counting as a visit. Looked at from the jump list (not where
    /// it was opened): from its top row.
    pub(super) fn look_at(&mut self, dir: &Path) {
        // (a drive's last place: on the row you were on there)
        let resumed = self.jump_focused().is_some_and(|r| r.kind == JumpKind::Drive && r.go != r.path && r.go == dir);
        self.from_top = matches!(&self.mode, Mode::History(h) if h.origin != dir) && !resumed;
        self.stepping = true;
        self.go_to(dir);
        self.stepping = false;
    }

    /// The history, newest first, each folder once, not the shown one; folders made in
    /// this session lead.
    pub(super) fn history_items(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        // folders just made first (newest first, a few)
        for p in self.made.iter().rev().filter(|p| **p != self.cwd && p.is_dir()).take(3) {
            out.push(p.clone());
        }
        for p in self.back.iter().rev().chain(self.forward.iter().rev()) {
            if *p != self.cwd && !out.contains(p) && p.is_dir() {
                out.push(p.clone());
            }
        }
        out
    }

    /// The jump popup's rows with its filter: where it was opened, the bookmarks (your
    /// order), the drives, the history (each folder once). The filter matches the path
    /// (`~` for home) and the name shown. A typed path instead: where it leads first,
    /// then the folders it could go on to (what `Tab` completes).
    pub fn jump_rows(&self) -> Vec<JumpRow> {
        let Mode::History(h) = &self.mode else { return Vec::new() };
        // gone into a folder: it, then its subfolders (filtered by name)
        if let Some(d) = h.drill.last() {
            let mut rows = vec![JumpRow::plain(d.dir.clone(), JumpKind::Drilled)];
            let mut subs: Vec<PathBuf> = std::fs::read_dir(&d.dir)
                .map(|rd| rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect())
                .unwrap_or_default();
            subs.retain(|p| {
                let n = p.file_name().unwrap_or_default().to_string_lossy();
                (self.show_hidden || !n.starts_with('.')) && (h.filter.is_empty() || crate::filter::matches(&n, &h.filter).is_some())
            });
            subs.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
            rows.extend(subs.into_iter().map(|p| JumpRow::plain(p, JumpKind::Sub)));
            return rows;
        }
        if is_typed_path(&h.filter) {
            let dest = resolve_typed(&h.origin, &h.filter);
            let mut out = vec![dest.clone()];
            out.extend(self.typed_completions(&h.origin, &h.filter));
            out.dedup();
            return out.into_iter().map(|p| JumpRow::plain(p, JumpKind::Typed)).collect();
        }
        let mut rows = vec![JumpRow::plain(h.origin.clone(), JumpKind::Here)];
        for (i, b) in self.bookmarks.list.iter().enumerate() {
            rows.push(JumpRow { path: b.root.clone(), go: b.root.clone(), kind: JumpKind::Bookmark(i), key: b.key, label: b.name() });
        }
        // the collection, when it holds something: after the bookmarks (a place of its own, kept)
        if let Some(dir) = &self.collections_dir {
            let c = crate::collection::the(dir);
            let n = crate::collection::count(&c);
            if n > 0 {
                let s = if n == 1 { "" } else { "s" };
                rows.push(JumpRow { label: format!("Collection ({n} path{s})"), go: c.clone(), path: c, kind: JumpKind::Collection, key: None });
            }
        }
        let add_at = rows.len();
        for d in &self.drives {
            if !rows[1..].iter().any(|r| r.path == d.root) {
                // a drive is a place you work in: back where you last were on it (from on
                // it: its root)
                let go = if h.origin.starts_with(&d.root) { d.root.clone() } else { h.items.iter().find(|p| p.starts_with(&d.root) && p.is_dir()).cloned().unwrap_or_else(|| d.root.clone()) };
                rows.push(JumpRow { path: d.root.clone(), go, kind: JumpKind::Drive, key: None, label: d.label.clone() });
            }
        }
        for p in &h.items {
            if *p != h.origin && !rows.iter().any(|r| r.path == *p) {
                rows.push(JumpRow::plain(p.clone(), JumpKind::Recent));
            }
        }
        // the folder you're in, to add to the bookmarks (not while picking where to send)
        if h.can_add && h.filter.is_empty() && h.send.is_none() && self.bookmarks.index_of(&h.origin).is_none() {
            let name = match crate::ui::tilde(&h.origin) {
                t if t == "~" => t,
                _ => h.origin.file_name().map_or_else(|| h.origin.display().to_string(), |n| format!("{}/", n.to_string_lossy())),
            };
            rows.insert(add_at, JumpRow { path: h.origin.clone(), go: h.origin.clone(), kind: JumpKind::Add, key: None, label: format!("Add {name}") });
        }
        if !h.filter.is_empty() {
            rows.retain(|r| history_match(&r.path, &h.filter) || crate::filter::matches(&r.label, &h.filter).is_some());
        }
        // folders never visited: the folder index's best matches
        if !h.filter.is_empty() {
            for p in self.found(&h.filter) {
                if !rows.iter().any(|r| r.path == p) {
                    rows.push(JumpRow::plain(p, JumpKind::Found));
                }
            }
            // where you are, also a bookmark or a drive: once, there (that row says `here`)
            if rows.first().is_some_and(|r| r.kind == JumpKind::Here) && rows[1..].iter().any(|r| r.path == h.origin) {
                rows.remove(0);
            }
        }
        rows
    }

    /// The folder index's best matches for `filter` (ranked by `rank`: the name, near home
    /// or a bookmark, visited lately), [`FOUND`] at most; kept until the filter changes.
    pub fn found(&self, filter: &str) -> Vec<PathBuf> {
        if let Some((f, v)) = self.found_cache.borrow().as_ref()
            && f == filter
        {
            return v.clone();
        }
        let recent: Vec<PathBuf> = self.back.iter().rev().cloned().collect();
        let v: Vec<PathBuf> = self.folder_index.matching(filter, &self.folder_roots(), &recent, crate::command::now_secs(), FOUND).into_iter().map(|(p, _)| p).filter(|p| p.is_dir()).collect();
        *self.found_cache.borrow_mut() = Some((filter.to_string(), v.clone()));
        v
    }

    /// Where each row of the jump popup goes (see [`App::jump_rows`]).
    pub fn history_shown(&self) -> Vec<PathBuf> {
        self.jump_rows().into_iter().map(|r| r.go).collect()
    }

    /// The folders a typed path could go on to: in the folder it names when it ends in
    /// `/`, else beside its last part, starting like it (hidden ones when typed with `.`).
    pub(super) fn typed_completions(&self, origin: &Path, typed: &str) -> Vec<PathBuf> {
        let dest = resolve_typed(origin, typed);
        let last = typed.rsplit('/').next().unwrap_or("");
        let (dir, prefix) = if typed.ends_with('/') || last == ".." || last == "." || last == "~" { (dest.clone(), String::new()) } else { (dest.parent().map(Path::to_path_buf).unwrap_or_default(), last.to_lowercase()) };
        let Ok(rd) = std::fs::read_dir(&dir) else { return Vec::new() };
        let mut out: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_lowercase();
                n.starts_with(&prefix) && (!n.starts_with('.') || prefix.starts_with('.') || self.show_hidden)
            })
            .map(|e| e.path())
            .filter(|p| *p != dest)
            .collect();
        out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        out.truncate(200);
        out
    }

    /// Tab in the jump list on a typed path: the row under the cursor, or the one
    /// completion there is, or as much as all of them share.
    pub(super) fn complete_typed(&mut self) {
        let shown = self.history_shown();
        let Mode::History(h) = &mut self.mode else { return };
        if !is_typed_path(&h.filter) {
            return;
        }
        let names: Vec<String> = if h.cursor > 0 {
            shown.get(h.cursor).into_iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect()
        } else {
            shown.iter().skip(1).filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect()
        };
        let Some(first) = names.first() else { return };
        let keep = h.filter.rfind('/').map_or("", |i| &h.filter[..=i]).to_string();
        let keep = if keep.is_empty() && matches!(h.filter.as_str(), ".." | "~") { format!("{}/", h.filter) } else { keep };
        let text = if names.len() == 1 {
            format!("{keep}{first}/")
        } else {
            // the part all share (by characters, any case: as typed by the first)
            let mut n = first.chars().count();
            for other in &names[1..] {
                n = n.min(first.chars().zip(other.chars()).take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase())).count());
            }
            format!("{keep}{}", first.chars().take(n).collect::<String>())
        };
        if text.chars().count() >= h.filter.chars().count() {
            h.filter = text;
            h.cursor = 0;
        }
    }

    /// Where the row under the jump list's cursor goes.
    pub fn history_focused(&self) -> Option<PathBuf> {
        let Mode::History(h) = &self.mode else { return None };
        self.history_shown().get(h.cursor).cloned()
    }

    /// The row under the jump popup's cursor.
    pub fn jump_focused(&self) -> Option<JumpRow> {
        let Mode::History(h) = &self.mode else { return None };
        self.jump_rows().into_iter().nth(h.cursor)
    }

    /// `` ` ``: the jump popup. It starts on where you are; moving through it shows each
    /// folder in the list right away.
    pub(super) fn open_jump(&mut self) {
        let items = self.history_items();
        self.reading = false;
        self.mode = Mode::History(Box::new(History { cursor: 0, filter: String::new(), items, origin: self.cwd.clone(), send: None, drill: Vec::new(), can_add: self.archive.is_none() && self.cwd.is_dir() }));
    }

    /// In the jump list: `root` is no longer a bookmark; the cursor stays on its row, unless
    /// that is the one that goes.
    pub(super) fn unbookmark(&mut self, root: &Path) {
        let Some(i) = self.bookmarks.index_of(root) else { return };
        let on = self.jump_focused().map(|r| r.path);
        let name = self.bookmarks.list[i].name();
        self.bookmarks.remove(i);
        self.bookmarks_gone += 1;
        self.jump_cursor_to(on);
        self.info(format!("Removed the bookmark {name} (ctrl-z brings it back)"));
    }

    /// Bookmark `root`: as it was, if it was removed this session (then undo has one less to
    /// bring back), else a new one. Its index.
    pub(super) fn bookmark_again(&mut self, root: &Path) -> usize {
        if let Some(i) = self.bookmarks.restore(root) {
            self.bookmarks_gone = self.bookmarks_gone.saturating_sub(1);
            return i;
        }
        self.bookmarks.add_numbered(root)
    }

    /// The bookmark removed last, back at its place (said); its index.
    pub(super) fn bookmark_back(&mut self) -> Option<usize> {
        let i = self.bookmarks.undo_remove()?;
        self.bookmarks_gone = self.bookmarks_gone.saturating_sub(1);
        self.info(format!("The bookmark {} is back", self.bookmarks.list[i].name()));
        Some(i)
    }

    /// In the jump list: `root` is a bookmark now (removed before: as it was), the cursor
    /// stays on its row.
    pub(super) fn bookmark_from_list(&mut self, root: &Path) {
        let on = self.jump_focused().map(|r| r.path);
        let i = self.bookmark_again(root);
        self.jump_cursor_to(on);
        self.info(format!("{} (its star again removes it)", self.bookmarked(i)));
    }

    /// The cursor on `path`'s row, wherever that is now; without one, near where it was.
    fn jump_cursor_to(&mut self, path: Option<PathBuf>) {
        let at = path.and_then(|p| self.jump_rows().iter().position(|r| r.path == p));
        if let (Some(at), Mode::History(h)) = (at, &mut self.mode) {
            h.cursor = at;
        }
        self.history_clamp();
    }

    /// Put the jump popup's cursor on bookmark `i` (after it moved or came back).
    fn jump_cursor_to_bookmark(&mut self, i: usize) {
        let at = self.jump_rows().iter().position(|r| r.kind == JumpKind::Bookmark(i));
        if let (Some(at), Mode::History(h)) = (at, &mut self.mode) {
            h.cursor = at;
        }
    }

    /// Shift+digit in the list: go to bookmark `key`, back to where you were in it; already
    /// in it, to its own folder. A digit in the jump popup: to its own folder (picking a
    /// bookmark there picks the place).
    pub(super) fn jump_to_key(&mut self, key: u8) {
        if matches!(&self.mode, Mode::History(h) if h.send.is_some()) {
            return match self.bookmarks.by_key(key) {
                Some(i) => {
                    let dest = self.bookmarks.list[i].root.clone();
                    self.send_to(dest)
                }
                None => self.info(format!("No bookmark {key} (Alt+{key} on a row gives it that number)")),
            };
        }
        let Some(i) = self.bookmarks.by_key(key) else {
            // ` and a digit is one gesture: the list doesn't stay open (the next ` would close it)
            if let Mode::History(h) = std::mem::replace(&mut self.mode, Mode::Normal)
                && self.cwd != h.origin
            {
                self.look_at(&h.origin);
            }
            return self.info(format!("No bookmark {key} (Alt+{key} on a row in the jump list gives it that number)"));
        };
        let (origin, picked) = match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::History(h) => (h.origin, true),
            other => {
                self.mode = other;
                (self.cwd.clone(), false)
            }
        };
        if self.cwd != origin {
            self.look_at(&origin);
        }
        let b = &self.bookmarks.list[i];
        // a starting point: always its own folder (drives are where you come back to)
        let dest = b.root.clone();
        if !dest.is_dir() {
            return self.fail(format!("{} isn't there any more", crate::ui::tilde(&dest)));
        }
        if dest != self.cwd {
            // picked in the jump list: from the top (Shift+digit: where you were in it)
            self.from_top = picked;
            self.go_to(&dest);
        }
    }

    /// Alt+digit on a jump row: that row gets number `key` (a folder that isn't a
    /// bookmark yet becomes one).
    pub(super) fn jump_set_key(&mut self, key: u8) {
        let Some(row) = self.jump_focused() else { return };
        let i = match row.kind {
            JumpKind::Bookmark(i) => i,
            JumpKind::Typed => return,
            _ => self.bookmarks.add(&row.path),
        };
        // its number again: off (the bookmark stays)
        if self.bookmarks.list[i].key == Some(key) {
            self.bookmarks.set_key(i, None);
            let name = self.bookmarks.list[i].name();
            self.jump_cursor_to_bookmark(i);
            return self.info(format!("{name} has no number now (still a bookmark)"));
        }
        let took = self.bookmarks.set_key(i, Some(key)).map(|j| self.bookmarks.list[j].name());
        let name = self.bookmarks.list[i].name();
        self.jump_cursor_to_bookmark(i);
        match took {
            Some(other) => self.info(format!("{name} is bookmark {key} now ({other} has no number)")),
            None => self.info(format!("{name} is bookmark {key}")),
        }
    }

    /// The list shows the folder under the cursor (not a visit).
    pub(super) fn history_follow(&mut self) {
        if let Some(p) = self.history_focused().filter(|p| *p != self.cwd && (p.is_dir() || crate::collection::is_collection(p))) {
            self.look_at(&p);
        }
    }

    /// `:`: into the command line (shown from now on, until Esc hides it).
    pub fn open_command(&mut self) {
        // (opened anew: nothing parked from an earlier F1 comes back)
        self.mode_parked = None;
        self.mode_help = None;
        self.cmd_shown = true;
        self.mode = Mode::Command;
    }

    /// F1 in a mode (the jump list, search, rename, quick edit, compare, a prompt): the
    /// command panel with that mode's keys and help page first; Esc goes back to it.
    pub(super) fn open_mode_help(&mut self) {
        let (title, topic) = match &self.mode {
            Mode::History(h) if h.send.is_some() => ("move or copy to", Some("jump-list")),
            Mode::History(_) => ("jump list", Some("jump-list")),
            Mode::Search(_) => ("search", None),
            Mode::Input { kind: InputKind::Rename, .. } => ("rename", Some("renaming")),
            Mode::Input { .. } => ("prompt", None),
            Mode::MultiRename(_) => ("rename several", Some("renaming")),
            Mode::Edit(_) => ("quick edit", None),
            Mode::Table(_) => ("table", None),
            Mode::Tree(_) => ("JSON", None),
            Mode::Compare(_) => ("compare", Some("compare")),
            Mode::Conflict { .. } => ("names taken", None),
            Mode::Names { .. } => ("names the drive can't hold", None),
            Mode::KeepFolders { .. } => ("keep their folders?", None),
            Mode::KeepOrTrash { .. } => ("keep or trash?", Some("archives")),
            _ => return self.open_help(),
        };
        let keys = crate::ui::mode_hints(self);
        let shown = self.cmd_shown;
        let m = std::mem::replace(&mut self.mode, Mode::Normal);
        self.open_help();
        self.mode_parked = Some((Box::new(m), shown));
        self.mode_help = Some(ModeHelp { title, keys, topic });
    }

    /// Esc in the command panel: back to the mode F1 came from, else to the list.
    fn close_command(&mut self) {
        self.mode_help = None;
        match self.mode_parked.take() {
            Some((m, shown)) => {
                self.mode = *m;
                self.cmd_shown = shown;
            }
            None => self.mode = Mode::Normal,
        }
    }

    /// `?` and F1: the command panel, which is the help, choosing from it at once (also
    /// when the last shell command's output would show on an empty line).
    pub fn open_help(&mut self) {
        self.open_command();
        self.cmd.input.set("");
        self.cmd.back = None;
        self.cmd.listing = true;
        self.cmd.pick = 0;
    }

    pub(super) fn on_command_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let page = (self.hits.preview.height as usize).saturating_sub(2).max(1);
        // a help topic open: ↑↓ scroll it, ← (Esc, Backspace) goes back to the list; any
        // other key closes it and does what it does
        if self.cmd.topic.is_some() {
            let s = &mut self.cmd.topic_scroll;
            match k.code {
                KeyCode::Up => *s = s.saturating_sub(1),
                KeyCode::Down => *s += 1,
                KeyCode::PageUp => *s = s.saturating_sub(page),
                KeyCode::PageDown => *s += page,
                KeyCode::Home => *s = 0,
                KeyCode::Left | KeyCode::Esc | KeyCode::Backspace | KeyCode::Enter => self.cmd.topic = None,
                _ => {
                    self.cmd.topic = None;
                    return self.on_command_key(k);
                }
            }
            return;
        }
        // a help topic chosen: → (at the end of what's typed) or Enter opens it
        if matches!(k.code, KeyCode::Right | KeyCode::Enter)
            && self.cmd.input.cursor == self.cmd.input.chars.len()
            && let Some(CmdRow::Topic(t)) = self.cmd_chosen()
        {
            self.cmd.topic = Some(t.name);
            self.cmd.topic_scroll = 0;
            return;
        }
        match k.code {
            KeyCode::Esc => self.close_command(),
            KeyCode::Char('c') if ctrl => {
                if self.cmd.running() {
                    self.cmd.stop();
                } else if self.cmd.listing {
                    self.cmd.listing = false;
                } else if !self.cmd.input.chars.is_empty() {
                    self.cmd.input.set("");
                    self.cmd.back = None;
                } else {
                    self.close_command();
                }
            }
            KeyCode::Enter => {
                let text = self.cmd.input.text();
                let command = match crate::command::parse(&text) {
                    // choosing from the list (↓ on an empty line): that one
                    crate::command::Parsed::Empty => {
                        let Some(CmdRow::Cmd(a)) = self.cmd.listing.then(|| self.cmd_choices().get(self.cmd.pick).copied()).flatten() else { return };
                        self.cmd.listing = false;
                        self.cmd.pick = 0;
                        if crate::command::usage(a.name).is_some() {
                            self.cmd.input.set(&format!("{} ", a.name));
                            return;
                        }
                        self.cmd.input.set(a.name);
                        return self.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                    }
                    crate::command::Parsed::Named(name, args) => {
                        // the name typed, else the chosen match (while still typing the name)
                        let action = match crate::command::find(&name) {
                            Some(a) => a,
                            None => match self.cmd_matches().get(self.cmd.pick) {
                                Some(a) if args.is_empty() => a,
                                _ => return self.fail(format!("No command \"{name}\" (! runs a shell command)")),
                            },
                        };
                        // (a command runs on the list: a parked mode is left)
                        // (but `collect` from a search collects its hits, and the search comes back;
                        // `search_filters` goes to its filters, `invert_selection` inverts among its hits)
                        let mut back_to_search = None;
                        if matches!(action.name, "collect" | "collect_add" | "search_filters" | "invert_selection")
                            && let Some((m, shown)) = self.mode_parked.take()
                            && let Mode::Search(s) = *m
                        {
                            self.parked_search = Some(s);
                            back_to_search = Some(shown);
                        }
                        self.mode_parked = None;
                        self.mode_help = None;
                        self.mode = Mode::Normal;
                        match self.run_named(action, &args) {
                            Ok(()) => {
                                // (a question asked: it first; the search stays parked)
                                if let Some(shown) = back_to_search
                                    && matches!(self.mode, Mode::Normal)
                                    && let Some(s) = self.parked_search.take()
                                {
                                    self.mode = Mode::Search(s);
                                    self.cmd_shown = shown;
                                    self.cmd.used(action.name);
                                    self.cmd.input.set("");
                                    return;
                                }
                                self.cmd.used(action.name);
                                self.cmd.remember(text.trim());
                                self.cmd.input.set("");
                                self.cmd.pick = 0;
                                // as in vim: the row goes once a command ran (also when it
                                // opened a view of its own, like :compare)
                                if !self.cmd.running() && !matches!(self.mode, Mode::Command) {
                                    self.cmd_shown = false;
                                }
                            }
                            Err(e) => {
                                self.mode = Mode::Command;
                                self.fail(e);
                            }
                        }
                        return;
                    }
                    crate::command::Parsed::Shell(c) => c,
                };
                if command.is_empty() {
                    return;
                }
                // Alt+Enter: the program gets the terminal (vim, htop, a shell)
                let terminal = alt;
                if !terminal && self.cmd.running() {
                    return self.info("A command is still running (ctrl-c stops it)");
                }
                self.cmd.remember(text.trim());
                self.cmd.input.set("");
                if terminal {
                    self.shell = Some((command, self.cwd.clone()));
                } else {
                    let tx = std::sync::Mutex::new(self.tx.clone());
                    self.cmd.start(&command, &self.cwd, move |id, e| {
                        let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Cmd(id, e));
                    });
                }
            }
            KeyCode::Char('z') if alt => {
                self.cmd.wrap = !self.cmd.wrap;
                self.info(if self.cmd.wrap { "Output lines wrap" } else { "Output lines run on" });
            }
            // the list of matching commands, while typing a name; else the history
            // going through the history: on through it (what's recalled may match commands)
            KeyCode::Up | KeyCode::Down if self.cmd.back.is_some() => self.cmd.browse(k.code == KeyCode::Up),
            // an empty line: ↓ goes into the list of commands (the last used first), ↑
            // back out of it at the top, else into the history
            KeyCode::Down if self.cmd.input.chars.is_empty() && self.cmd.back.is_none() => {
                if self.cmd.listing {
                    self.cmd.pick = (self.cmd.pick + 1).min(self.cmd_choices().len().saturating_sub(1));
                } else {
                    self.cmd.listing = true;
                    self.cmd.pick = 0;
                }
            }
            // (at the top it stays: leaving the list there showed the last output, or nothing)
            KeyCode::Up if self.cmd.listing => self.cmd.pick = self.cmd.pick.saturating_sub(1),
            KeyCode::Up | KeyCode::Down | KeyCode::BackTab if crate::command::naming(&self.cmd.input.text()).is_some() && !self.cmd_choices().is_empty() => {
                let n = self.cmd_choices().len();
                self.cmd.pick = if k.code == KeyCode::Down { (self.cmd.pick + 1) % n } else { (self.cmd.pick + n - 1) % n };
            }
            KeyCode::Tab => {
                if let Some(a) = self.cmd_matches().get(self.cmd.pick) {
                    let space = if crate::command::usage(a.name).is_some() { " " } else { "" };
                    self.cmd.input.set(&format!("{}{space}", a.name));
                    self.cmd.pick = 0;
                }
            }
            // `?` on an empty line: the list of commands (the help)
            KeyCode::Char('?') if self.cmd.input.chars.is_empty() => {
                self.cmd.listing = true;
                self.cmd.pick = 0;
            }
            KeyCode::Up => self.cmd.browse(true),
            KeyCode::Down => self.cmd.browse(false),
            KeyCode::PageUp | KeyCode::PageDown => {
                let max = self.output_most();
                if let Some(r) = &mut self.cmd.run {
                    r.scroll = if k.code == KeyCode::PageUp { (r.scroll + page).min(max) } else { r.scroll.saturating_sub(page) };
                }
            }
            _ => {
                self.cmd.input.on_key(k);
                self.cmd.pick = 0;
                // edited: no longer going through the history or the list
                self.cmd.back = None;
                self.cmd.listing = false;
            }
        }
    }

    pub(super) fn on_history_key(&mut self, k: KeyEvent) {
        let n = self.history_shown().len();
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl_alt = k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let Mode::History(h) = &mut self.mode else { return };
        let before = h.cursor;
        let typed = is_typed_path(&h.filter);
        let sending = h.send.is_some();
        // digits jump to a bookmark, with Shift too (as in the list: it never changes one);
        // Alt+digit numbers the row (in a typed path they are part of the path; `/` `.` `~` start one, also where they are a shifted digit)
        // (inside a folder gone into digits filter: names like 2024 are common there)
        if let KeyCode::Char(c) = k.code
            && !k.modifiers.contains(KeyModifiers::CONTROL)
            && !typed
            && h.drill.is_empty()
            && !(h.filter.is_empty() && matches!(c, '/' | '.' | '~'))
        {
            // (true: the digit itself, or what Shift makes of it)
            if let Some(n) = self.space_digit(c, true) {
                let key = n as u8 + 1;
                return if k.modifiers.contains(KeyModifiers::ALT) { self.jump_set_key(key) } else { self.jump_to_key(key) };
            }
        }
        let jump = matches!(k.code, KeyCode::Char(c) if self.is_jump_key(c));
        let echo = jump && !typed && self.backtick_echo();
        // Ctrl+E on a drive: eject it (elsewhere: the end of the typed text)
        if k.code == KeyCode::Char('e') && k.modifiers.contains(KeyModifiers::CONTROL) && let Some(JumpRow { kind: JumpKind::Drive, path, .. }) = self.jump_focused() {
            self.eject_from_list(&path);
            return;
        }
        // Ctrl+X on a drive: an index for it
        if k.code == KeyCode::Char('x') && k.modifiers.contains(KeyModifiers::CONTROL) && let Some(JumpRow { kind: JumpKind::Drive, path, .. }) = self.jump_focused() {
            match self.index_note(&path) {
                Some((_, true)) => self.index_drive_at(&path),
                Some((note, _)) => self.info(format!("This drive is {}", note.trim_end_matches('…'))),
                None => self.info("No index for this drive from here (:index_drive on it makes one)"),
            }
            return;
        }
        let Mode::History(h) = &mut self.mode else { return };
        match k.code {
            KeyCode::Esc if !h.filter.is_empty() => {
                h.filter.clear();
                h.cursor = 0;
            }
            // a dead key's doubled backtick: the second is no press
            _ if jump && echo => return,
            // back where the list was opened
            c if c == KeyCode::Esc || (jump && !typed) => {
                return self.jump_leave();
            }
            // Shift+↑↓: move the bookmark up or down (its number goes along)
            KeyCode::Up | KeyCode::Down if shift => {
                let up = k.code == KeyCode::Up;
                match self.jump_focused().map(|r| r.kind) {
                    Some(JumpKind::Bookmark(_)) if !self.jump_filter_empty() => self.info("Clear the filter to reorder the bookmarks"),
                    Some(JumpKind::Bookmark(i)) => {
                        if let Some(to) = self.bookmarks.shift(i, if up { -1 } else { 1 }) {
                            self.jump_cursor_to_bookmark(to);
                        }
                    }
                    _ => self.info("Only bookmarks can be reordered"),
                }
                return;
            }
            KeyCode::Up => h.cursor = h.cursor.saturating_sub(1),
            KeyCode::Down => h.cursor = (h.cursor + 1).min(n.saturating_sub(1)),
            KeyCode::PageUp | KeyCode::Home => h.cursor = 0,
            KeyCode::PageDown | KeyCode::End => h.cursor = n.saturating_sub(1),
            KeyCode::Tab => {
                self.complete_typed();
                self.history_follow();
                return;
            }
            // Insert: bookmark the folder under the cursor (at the end, the next free number)
            KeyCode::Insert => return self.jump_add(),
            // F2: the bookmark's own name
            KeyCode::F(2) => {
                if let Some(JumpRow { kind: JumpKind::Bookmark(i), path, .. }) = self.jump_focused() {
                    let Mode::History(h) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
                    if self.cwd != h.origin {
                        self.look_at(&h.origin);
                    }
                    let input = TextInput::new(&self.bookmarks.list[i].name());
                    self.mode = Mode::Input { kind: InputKind::BookmarkName, input, target: Some(path) };
                } else {
                    self.info("Only bookmarks have names of their own");
                }
                return;
            }
            // Delete: remove the bookmark (Ctrl+Z brings it back); on a drive: eject it
            KeyCode::Delete => {
                match self.jump_focused() {
                    Some(JumpRow { kind: JumpKind::Bookmark(_), path, .. }) => self.unbookmark(&path),
                    // (a drive: Ctrl+E ejects it; Del, the key of deleting, never does)
                    Some(JumpRow { kind: JumpKind::Drive, .. }) => self.info("Ctrl+E ejects the drive"),
                    _ => {}
                }
                return;
            }
            KeyCode::Char('z') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                match self.bookmark_back() {
                    Some(i) => self.jump_cursor_to_bookmark(i),
                    None => self.info("No bookmark removed to bring back"),
                }
                return;
            }
            // Ctrl+→: there in the other list (opening two panels)
            KeyCode::Right if k.modifiers.contains(KeyModifiers::CONTROL) => {
                let Some(dest) = self.history_focused() else { return };
                return self.jump_to_other_list(dest);
            }
            // Ctrl+F: search in the folder the list beside shows
            KeyCode::Char('f') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                if sending {
                    return self.info("Pick where it goes first (Esc: not at all), then Ctrl+F searches");
                }
                self.jump_stay();
                return self.start_search();
            }
            // F7 / Ctrl+N: a new folder in the one under the cursor
            KeyCode::F(7) => return self.jump_new_folder(),
            KeyCode::Char('n') if k.modifiers.contains(KeyModifiers::CONTROL) => return self.jump_new_folder(),
            // ←: back out of the folder gone into
            KeyCode::Left if !h.drill.is_empty() && !typed => {
                let d = h.drill.pop().expect("one");
                h.filter = d.filter;
                h.cursor = d.cursor;
                // (the folder left: the cursor on it, when it is a row there)
                let rows = self.jump_rows();
                if let (Some(at), Mode::History(h)) = (rows.iter().position(|r| r.path == d.dir && r.kind == JumpKind::Sub), &mut self.mode) {
                    h.cursor = at;
                }
                self.history_clamp();
                return;
            }
            KeyCode::Enter | KeyCode::Right if typed => {
                let Some(dest) = self.history_focused() else { return };
                if k.code == KeyCode::Enter && sending {
                    return self.send_to(dest);
                }
                if k.code == KeyCode::Right && self.panel.is_some() {
                    return self.jump_to_other_list(dest);
                }
                return self.history_go_typed(dest);
            }
            // →: into the folder under the cursor (its subfolders, miller-style; the list
            // beside shows what's in the one under the cursor)
            KeyCode::Right => {
                let Some(r) = self.jump_focused() else { return };
                if matches!(r.kind, JumpKind::Drilled | JumpKind::Add) || !r.path.is_dir() {
                    return;
                }
                self.jump_drill(r.path);
                return;
            }
            // sending: there (a bookmark: its own folder, not where you were in it)
            KeyCode::Enter if sending => {
                let Some(r) = self.jump_focused() else { return };
                return self.send_to(r.path);
            }
            // stay here: that is a visit, and where the list was opened is before it
            // (on the row that adds the folder you're in: that)
            KeyCode::Enter => return if self.jump_focused().is_some_and(|r| r.kind == JumpKind::Add) { self.jump_add() } else { self.jump_stay() },
            KeyCode::Backspace => {
                h.filter.pop();
                h.cursor = 0;
            }
            // capitals: not for filtering (it ignores case); Q quits (in a typed path they
            // are part of it)
            KeyCode::Char('Q') if !ctrl_alt && !typed => return self.request_quit(),
            KeyCode::Char(c) if !ctrl_alt && !typed && c.is_uppercase() => {}
            // a space only in a path (a filter has none)
            KeyCode::Char(c) if !ctrl_alt && (c != ' ' || typed) => {
                h.filter.push(c);
                h.cursor = 0;
            }
            _ => {}
        }
        // (typed or cleared: the cursor back where it starts)
        if matches!(k.code, KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Esc) {
            let first = self.jump_first();
            if let Mode::History(h) = &mut self.mode
                && h.cursor == 0
            {
                h.cursor = first;
            }
        }
        let changed = matches!(&self.mode, Mode::History(h) if h.cursor != before) || matches!(k.code, KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Esc);
        if changed {
            self.history_follow();
        }
    }

    /// The folder under the jump list's cursor becomes a bookmark, the cursor on it.
    fn jump_add(&mut self) {
        match self.jump_focused() {
            Some(r) if matches!(r.kind, JumpKind::Bookmark(_)) => self.info(format!("{} is a bookmark already", r.label)),
            Some(r) if r.path.is_dir() => {
                let i = self.bookmarks.add_numbered(&r.path);
                self.jump_cursor_to_bookmark(i);
                self.info(format!("{} (Alt+1-9: another number, Del removes it)", self.bookmarked(i)));
            }
            _ => {}
        }
    }

    /// The × of the collection in the jump list: as `:drop_collection`, the question asked
    /// with the list open (it waits in `jump_parked`), as it was opened: the rows shift, and
    /// the collection may be what the list beside shows. Opened inside the collection: closed.
    pub(super) fn jump_drop_collection(&mut self) {
        let Mode::History(mut h) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        if self.cwd != h.origin {
            self.look_at(&h.origin);
        }
        let inside = self.collections_dir.as_ref().is_some_and(|d| crate::collection::the(d) == h.origin);
        self.drop_collection();
        if !inside {
            h.filter.clear();
            h.cursor = 0;
            if matches!(self.mode, Mode::Confirm { .. }) {
                self.jump_parked = Some(h);
            } else {
                self.mode = Mode::History(h);
            }
        }
    }

    /// Close the jump list, back where it was opened.
    pub(super) fn jump_leave(&mut self) {
        let Mode::History(h) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        if h.origin != self.cwd {
            self.look_at(&h.origin);
        }
    }

    /// Close the jump list where it has led: a visit, after the place it was opened. (Not
    /// while it asks where to move or copy to.)
    pub(super) fn jump_stay(&mut self) {
        if !matches!(&self.mode, Mode::History(h) if h.send.is_none()) {
            return;
        }
        let Mode::History(h) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        if self.cwd != h.origin {
            self.back.retain(|p| *p != h.origin);
            self.back.push(h.origin);
            self.forward.clear();
        }
    }

    /// Where the cursor starts: in a folder gone into, on its first subfolder (the folder
    /// is the heading above them; ↑ reaches it, to pick the folder itself); else the top.
    fn jump_first(&self) -> usize {
        match &self.mode {
            Mode::History(h) if !h.drill.is_empty() && self.jump_rows().len() > 1 => 1,
            _ => 0,
        }
    }

    fn jump_filter_empty(&self) -> bool {
        matches!(&self.mode, Mode::History(h) if h.filter.is_empty())
    }

    /// Keep the jump popup's cursor on a row (after one went away).
    fn history_clamp(&mut self) {
        let n = self.jump_rows().len();
        if let Mode::History(h) = &mut self.mode {
            h.cursor = h.cursor.min(n.saturating_sub(1));
        }
        self.history_follow();
    }

    /// → in the jump list: into `dir` (it and its subfolders shown; ← back).
    pub(super) fn jump_drill(&mut self, dir: PathBuf) {
        let Mode::History(h) = &mut self.mode else { return };
        let filter = std::mem::take(&mut h.filter);
        h.drill.push(Drill { dir, filter, cursor: h.cursor });
        h.cursor = 0;
        let first = self.jump_first();
        if let Mode::History(h) = &mut self.mode {
            h.cursor = first;
        }
        self.history_follow();
    }

    /// F7 / Ctrl+N in the jump list: the name of a new folder in the one under the cursor.
    fn jump_new_folder(&mut self) {
        let Some(r) = self.jump_focused().filter(|r| r.path.is_dir()) else { return };
        let Mode::History(h) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        self.jump_parked = Some(h);
        self.mode = Mode::Input { kind: InputKind::JumpFolder, input: TextInput::default(), target: Some(r.path) };
    }

    /// The new folder's name typed (or not: `name` empty): the jump list back, inside the
    /// new folder (made like every new folder: journaled, undone with `U`).
    pub(super) fn finish_jump_folder(&mut self, parent: Option<PathBuf>, name: &str) {
        let Some(h) = self.jump_parked.take() else { return };
        self.mode = Mode::History(h);
        let Some(parent) = parent.filter(|_| !name.is_empty()) else { return };
        // ("a/b": the folders missing on the way made too)
        let path = parent.join(name.replace('\\', "/").trim_matches('/'));
        if ops::exists(&path) {
            return self.fail(format!("{name} exists already"));
        }
        self.send(Request::Create { path: path.clone(), dir: true });
        let Mode::History(h) = &mut self.mode else { return };
        let filter = std::mem::take(&mut h.filter);
        h.drill.push(Drill { dir: path, filter, cursor: h.cursor });
        h.cursor = 0;
    }

    /// → in the jump popup: the list goes back where it was, `dest` opens beside it.
    fn jump_to_other_list(&mut self, dest: PathBuf) {
        let Mode::History(h) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        if self.cwd != h.origin {
            self.look_at(&h.origin);
        }
        if !dest.is_dir() {
            return self.fail(format!("No folder {}", crate::ui::tilde(&dest)));
        }
        self.open_panel(&dest);
    }

    /// Enter in the jump list opened by `M` / `C`: back where it was opened, and what was
    /// picked moved or copied to `dest` (journaled, conflicts asked, as every move).
    fn send_to(&mut self, dest: PathBuf) {
        let Mode::History(h) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        if self.cwd != h.origin {
            self.look_at(&h.origin);
        }
        let Some(send) = h.send else { return };
        if !dest.is_dir() && !crate::collection::is_collection(&dest) {
            return self.fail(format!("No folder {}", crate::ui::tilde(&dest)));
        }
        self.transfer_paths(send.sources, dest, send.moving);
    }

    /// Enter on a typed path in the jump popup: go there.
    pub(super) fn history_go_typed(&mut self, dest: PathBuf) {
        if !dest.is_dir() {
            return self.fail(format!("No folder {}", crate::ui::tilde(&dest)));
        }
        self.mode = Mode::Normal;
        self.from_top = true;
        self.go_to(&dest);
    }

    /// M / C: to the other list with two panels; here, when the selection is elsewhere;
    /// else (the selection here, or nothing selected: the focused item) the jump list opens
    /// to pick where (`agentic/plans/navigation.md`).
    pub(super) fn move_or_copy(&mut self, moving: bool) {
        let here = self.panel.is_none() && (self.selection.is_empty() || self.selection_here());
        if !here {
            return self.transfer(self.target_dir(), moving);
        }
        if self.unsettled_said() {
            return;
        }
        let sources = self.targets();
        if sources.is_empty() {
            return;
        }
        // a copy of one item: most often a new version beside it (Tab there: elsewhere). Not
        // from the collection or an archive, whose items are copied out
        if !moving && self.selection.is_empty() && self.collection.is_none() && self.archive.is_none() && self.focused().is_some() {
            return self.start_input(InputKind::Duplicate);
        }
        self.pick_place(moving, sources);
    }

    /// The jump list, to pick where `sources` go.
    pub(super) fn pick_place(&mut self, moving: bool, sources: Vec<PathBuf>) {
        self.open_jump();
        if let Mode::History(h) = &mut self.mode {
            h.send = Some(Send { moving, sources });
        }
    }
}

impl App {
    /// F2's name typed: the bookmark gets it, and the jump popup opens again on it.
    pub(super) fn finish_bookmark_name(&mut self, root: Option<PathBuf>, name: &str) {
        let Some(i) = root.and_then(|r| self.bookmarks.index_of(&r)) else { return };
        self.bookmarks.rename(i, Some(name));
        self.open_jump();
        self.jump_cursor_to_bookmark(i);
    }
}

/// Two backticks closer than this are one press: a dead key's echo (US-International
/// sends both when it is pressed twice), never a hand.
const BACKTICK_ECHO: std::time::Duration = std::time::Duration::from_millis(100);

impl App {
    /// A `` ` `` that opens or closes the jump list: true when it comes right after the
    /// last one (ignore it). Either way it is the last one now.
    pub(super) fn backtick_echo(&mut self) -> bool {
        let now = Instant::now();
        let echo = self.backtick_at.is_some_and(|t| now.duration_since(t) < BACKTICK_ECHO);
        if !echo {
            self.backtick_at = Some(now);
        }
        echo
    }
}

impl App {
    /// `-`: the folder you were in before, and again back (as `cd -`). A jump: the folder
    /// left is the one before then.
    pub(super) fn previous_place(&mut self) {
        match self.back.iter().rev().find(|p| **p != self.cwd && listable(p)).cloned() {
            Some(p) => self.go_to(&p),
            None => self.info("Nowhere before this yet"),
        }
    }
}
