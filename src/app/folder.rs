//! Folder contents (listing, reloading, watching) and moving between folders.
use super::*;

/// Hand a file or an address to the system, which knows the program for it.
fn open_by_system(what: &std::ffi::OsStr) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(windows)]
    // (explorer, not `cmd /C start`: cmd reads & | ^ in a file name as commands)
    let program = "explorer";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    let child = std::process::Command::new(program)
        .arg(what)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    reap(child);
    Ok(())
}

impl App {
    // ----- folder contents -----

    /// Drives that get an index (config `index`): plugged in, their index is used; gone,
    /// it is saved.
    pub(super) fn attach_indexes(&mut self) {
        let Some(dir) = self.index_dir.clone() else { return };
        let known: Vec<(&crate::drives::Drive, String)> = self.drives.iter().filter_map(|d| Some((d, crate::drives::fs_uuid(&d.dev)?))).collect();
        self.indexable = known.iter().map(|(d, _)| d.root.clone()).collect();
        let now: Vec<(PathBuf, String)> = known
            .into_iter()
            // in the config, or indexed before (:index_drive): its index file is there
            .filter(|(d, uuid)| crate::index::wanted(&self.cfg.index, &d.root, &d.label) || dir.join(format!("{uuid}.gz")).exists() || self.indexed.contains(&d.root))
            .map(|(d, uuid)| (d.root.clone(), uuid))
            .collect();
        for gone in self.indexed.iter().filter(|r| !now.iter().any(|(n, _)| n == *r)) {
            self.sizes.detach_index(gone);
        }
        for (root, uuid) in &now {
            if !self.indexed.contains(root) {
                self.sizes.attach_index(root.clone(), dir.join(format!("{uuid}.gz")));
            }
        }
        self.indexed = now.into_iter().map(|(r, _)| r).collect();
    }

    /// What the jump list says about a drive's index, and whether picking that starts
    /// counting it.
    pub fn index_note(&self, root: &Path) -> Option<(&'static str, bool)> {
        use crate::sizes::IndexState;
        if self.sizes.indexing().is_some_and(|(r, _)| r == root) {
            return Some(("indexing…", false));
        }
        match self.sizes.index_state(root) {
            Some((IndexState::Complete, _)) => Some(("indexed", false)),
            Some((IndexState::Filling, _)) => Some(("indexing…", false)),
            Some((IndexState::Unfinished, _)) => Some(("finish index", true)),
            // (an external one: the others are quick to count; being read: said in a moment)
            None => (self.sizes.enabled && !self.indexed.iter().any(|r| r == root) && self.indexable.iter().any(|r| r == root) && self.drives.iter().any(|d| d.root == root && !d.internal)).then_some(("add index", true)),
        }
    }

    /// Show `dir`, with the cursor on `focus` (a name) if given.
    pub fn load_dir(&mut self, dir: &Path, focus: Option<&str>) {
        // a link Windows won't list (C:\Programme, C:\Dokumente und Einstellungen: the
        // compatibility links to C:\Program Files, C:\Users): where it leads, instead of
        // "Access is denied" (before anything else, so history and back never hold it)
        let followed = denied_link_target(dir).map(|t| (dir.to_path_buf(), t));
        let dir = followed.as_ref().map_or(dir, |(_, t)| t.as_path());
        if let Some(name) = self.focus_id() {
            // (a cursor per folder visited: a long session's worth, then started over)
            if self.remembered.len() > 20_000 {
                self.remembered.clear();
            }
            self.remembered.insert(self.cwd.clone(), name);
        }
        let changed = dir != self.cwd;
        if changed {
            self.entered = (dir.parent() == Some(self.cwd.as_path()) && self.focused().is_some_and(|e| e.path == dir)).then(|| {
                let next = self.row(self.cursor + 1).or_else(|| self.row(self.cursor.checked_sub(1)?));
                (dir.to_path_buf(), next.map(|e| e.name.clone()))
            });
            self.reading = false;
            // history: where we were (not on the first listing, nor when stepping in
            // it); passing through on the way (←→ steps, quick) is left out
            let dwelt = self.jumping || self.arrived.elapsed() >= DWELL;
            self.arrived = Instant::now();
            if (self.listed.is_some() || self.loading.is_some()) && !self.stepping && dwelt {
                self.back.retain(|p| p != &self.cwd);
                self.back.push(self.cwd.clone());
                if self.back.len() > HISTORY {
                    self.back.remove(0);
                }
                self.forward.clear();
            }
        }
        // into a folder (from the right) or out of it (from the left): the transition
        // (it starts when the listing is there: a slow one would leave nothing to slide)
        if changed && self.cfg.transitions && !self.list_shot.is_empty() && matches!(self.mode, Mode::Normal) {
            self.turn_from = Some((!self.cwd.starts_with(dir), self.cwd.clone(), std::mem::take(&mut self.list_shot)));
        }
        // a collection opened from a folder: ← goes back there (not to where it is kept)
        if changed && self.collection.is_none() && !dir.is_dir() && crate::collection::is_collection(dir) {
            self.collection_from = Some(self.cwd.clone());
        }
        self.cwd = dir.to_path_buf();
        self.archive = if dir.is_dir() { None } else { crate::archive::split(dir).map(|(a, _)| a) };
        self.collection = (self.archive.is_none() && !dir.is_dir() && crate::collection::is_collection(dir)).then(|| dir.to_path_buf());
        if changed {
            self.follow = true;
            self.filter.clear();
            self.filtering = false;
            self.offset = 0;
            self.cursor = 0;
            self.going_up = false;
            self.anchor = None;
        }
        let from_top = std::mem::take(&mut self.from_top);
        let focus = focus.map(|s| s.to_string()).or_else(|| if from_top { None } else { self.remembered.get(dir).cloned() });
        if self.archive.is_some() || self.collection.is_some() {
            // nothing to watch inside an archive (a collection is reloaded after each change)
            self.watcher = None;
        } else if changed || self.watcher.is_none() {
            self.watch_dir();
        }
        // (covers whatever changed until now)
        self.reload_due = None;
        self.read_began = Some(Instant::now());
        // read in a worker; a quick answer is used at once, a slow one arrives later
        let first = self.listed.as_deref() != Some(dir);
        let placed = if changed { None } else { self.focused().map(|e| e.name.clone()) };
        self.loading = Some(Loading::start(dir, focus, first, placed, self.tx.clone(), self.pause.clone()));
        // (no wait, as in tests: not even one that is there already, by chance)
        if !self.list_wait.is_zero() {
            self.take_parts(self.list_wait);
        }
        if self.cwd != dir {
            // (it is gone: that led elsewhere)
            return;
        }
        if self.loading.is_some() && changed {
            // not the old folder's items under the new folder's name
            self.entries.clear();
            self.view.clear();
            self.matches.clear();
            self.last_view.clear();
            self.listed = None;
            self.error = None;
            self.last_read = None;
        }
        if self.loading.is_some() && first {
            // (begun again: what is shown is to be found again)
            self.unchecked = self.entries.iter().map(|e| e.path.clone()).collect();
            if self.entries.is_empty() && self.archive.is_none() && self.collection.is_none() {
                self.show_remembered();
            }
        }
        if let Some((link, _)) = &followed {
            self.info(format!("{} is a link Windows doesn't list: this is where it leads", link.file_name().unwrap_or_default().to_string_lossy()));
        }
    }

    /// More of a slow listing arrived: show it if that folder is still the one wanted.
    pub(super) fn finish_loading(&mut self, dir: &Path) {
        if self.cwd == dir && self.loading.as_ref().is_some_and(|l| l.dir == dir) {
            self.take_parts(Duration::ZERO);
        }
    }

    /// Take what the reading of the folder has so far (waits up to `wait` for its end).
    fn take_parts(&mut self, wait: Duration) {
        let end = Instant::now() + wait;
        let Some(l) = self.loading.as_mut() else { return };
        let had = l.got.len();
        let r = loop {
            match l.rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(Part::Some(items)) => l.got.extend(items),
                Ok(Part::Done(r)) => break r,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if l.got.len() > had && wait.is_zero() {
                        self.show_part();
                    }
                    return;
                }
                // (the worker crashed: said, not waited for)
                Err(_) => break Err(std::io::Error::other("reading it failed")),
            }
        };
        let moved = self.moved_since();
        let Some(mut l) = self.loading.take() else { return };
        self.unchecked.clear();
        // entered from a row that was out of date: back, and said
        if r.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            && let Some((_, next)) = self.entered.take_if(|(d, _)| *d == l.dir)
            && let Some((up, child)) = super::panels::nearest_existing(&l.dir)
        {
            return self.back_from_gone(&l.dir.clone(), &up, next.filter(|_| l.dir.parent() == Some(up.as_path())).or(child));
        }
        self.last_read = Some((Instant::now(), l.began.elapsed()));
        let focus = if moved.is_some() { moved } else { l.focus.take() };
        let anchor = self.anchor_name();
        let dir = l.dir.clone();
        self.listed_now(&dir, r, focus.as_deref());
        self.anchor_at(anchor);
    }

    /// The item the cursor was moved to by hand while the folder is read, if it was.
    fn moved_since(&self) -> Option<String> {
        let l = self.loading.as_ref()?;
        let here = self.focused().map(|e| e.name.clone())?;
        (l.placed.is_some() && l.placed.as_ref() != Some(&here)).then_some(here)
    }

    /// The items here are only those read so far.
    pub fn partly_listed(&self) -> bool {
        self.loading.as_ref().is_some_and(|l| l.first) && !self.entries.is_empty()
    }

    /// The cursor is only where it happens to be: items still sort in around it. What's
    /// under it isn't what a command is meant for.
    pub(super) fn cursor_unsettled(&self) -> bool {
        let wanted = self.loading.as_ref().and_then(|l| l.focus.as_ref());
        self.partly_listed() && self.moved_since().is_none() && self.focused().map(|e| &e.name) != wanted
    }

    /// The item a range selected with Shift began at (kept as a row number: another item
    /// may be there once more are listed).
    fn anchor_name(&self) -> Option<(String, bool)> {
        self.anchor.and_then(|(r, on)| Some((self.row(r)?.name.clone(), on)))
    }

    fn anchor_at(&mut self, a: Option<(String, bool)>) {
        self.anchor = a.and_then(|(n, on)| Some(((0..self.view.len()).position(|r| self.row(r).is_some_and(|e| e.name == n))?, on)));
    }

    /// Show what was read so far of a folder not listed before. The cursor stays on its
    /// item once moved; until then it's on the one wanted, or at the top.
    fn show_part(&mut self) {
        let here = self.moved_since();
        let Some(l) = self.loading.as_ref().filter(|l| l.first) else { return };
        let anchor = self.anchor_name();
        // those read, and the rows not found yet: whether they are still there is known at
        // the end
        let read: HashSet<&str> = l.got.iter().map(|e| e.name.as_str()).collect();
        let mut entries = l.got.clone();
        entries.extend(self.entries.iter().filter(|e| !read.contains(e.name.as_str())).cloned());
        self.unchecked.retain(|p| p.file_name().is_some_and(|n| !read.contains(&*n.to_string_lossy())));
        self.show_rows(entries, here, anchor);
    }

    /// The folder as the drive's index remembers it, until it is read.
    pub(super) fn show_remembered(&mut self) {
        let Some(rows) = self.sizes.index_listing(&self.cwd).filter(|r| !r.is_empty()) else { return };
        self.unchecked = rows.iter().map(|e| e.path.clone()).collect();
        self.show_rows(rows, None, None);
    }

    /// The rows are drawn as not certain: not for a moment only, that would flicker.
    pub fn dims_unchecked(&self) -> bool {
        !self.unchecked.is_empty() && self.loading.as_ref().is_some_and(|l| l.began.elapsed() > Duration::from_millis(200))
    }

    /// The folder `dir`, just entered, isn't there any more: `up` again, its row gone.
    fn back_from_gone(&mut self, dir: &Path, up: &Path, focus: Option<String>) {
        self.sizes.forget(&[dir.to_path_buf()]);
        self.load_dir(up, focus.as_deref());
        self.back.retain(|p| p != dir && p != up);
        self.entries.retain(|e| e.path != dir);
        self.view.clear();
        self.rebuild(focus.as_deref());
        self.info(format!("\"{}\" is no longer there", dir.file_name().unwrap_or_default().to_string_lossy()));
    }

    /// Show these rows while the folder is read; `here`: the item the cursor was moved to.
    fn show_rows(&mut self, entries: Vec<Entry>, here: Option<String>, anchor: Option<(String, bool)>) {
        let wanted = self.loading.as_ref().and_then(|l| l.focus.clone());
        let moved = here.is_some();
        let focus = here.or_else(|| wanted.filter(|f| entries.iter().any(|e| e.name == *f)));
        self.entries = entries;
        self.view.clear();
        self.last_view.clear();
        if focus.is_none() {
            self.cursor = 0;
        }
        self.rebuild(focus.as_deref());
        self.anchor_at(anchor);
        // (moved once: stays so, no item has an empty name)
        let placed = if moved { Some(String::new()) } else { self.focused().map(|e| e.name.clone()) };
        if let Some(l) = self.loading.as_mut() {
            l.placed = placed;
        }
        self.start_turn();
    }

    fn start_turn(&mut self) {
        if let Some((deeper, from, old)) = self.turn_from.take() {
            self.turn = Some(Turn { start: Instant::now(), deeper, from, old });
        }
    }

    /// Show the listing of `dir` (the shown folder).
    pub(super) fn listed_now(&mut self, dir: &Path, listing: std::io::Result<Vec<Entry>>, focus: Option<&str>) {
        match listing {
            Ok(mut entries) => {
                // empty folders: known ones at once, the check in a worker (it can take
                // most of a second per big folder on exFAT)
                if self.listed.as_deref() == Some(dir) {
                    let was: HashSet<&Path> = self.entries.iter().filter(|e| e.empty).map(|e| e.path.as_path()).collect();
                    for e in &mut entries {
                        e.empty = was.contains(e.path.as_path());
                    }
                }
                // folders known not to be empty aren't asked: the one just left (it was
                // listed) and those the size scanner found files in
                let left = self.listed.clone().filter(|_| !self.entries.is_empty());
                let check: Vec<listing::Entry> = entries
                    .iter()
                    .filter(|e| self.archive.is_none() && e.is_dir && Some(&e.path) != left.as_ref() && self.sizes.files(&e.path).is_none_or(|n| n == 0))
                    .cloned()
                    .collect();
                // (each listing a number: the checks below stop once the list moved on)
                let generation = self.listing_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                let current = |g: &Arc<std::sync::atomic::AtomicU64>| {
                    let g = g.clone();
                    move || g.load(std::sync::atomic::Ordering::Relaxed) == generation
                };
                let (tx, folder, wanted) = (self.tx.clone(), dir.to_path_buf(), current(&self.listing_gen));
                std::thread::spawn(move || {
                    let _ = tx.send(Msg::Empty(folder, listing::empty_folders(&check, wanted)));
                });
                // which files open as folders (archives, snapshots): read from their
                // first bytes, in a worker; drawn with a `/`
                if self.archive.is_none() {
                    let maybe: Vec<Entry> = entries.iter().filter(|e| !e.is_dir && might_open(e)).cloned().collect();
                    let (tx, folder, wanted) = (self.tx.clone(), dir.to_path_buf(), current(&self.listing_gen));
                    if !maybe.is_empty() {
                        std::thread::spawn(move || {
                            let found = maybe
                                .iter()
                                .take_while(|_| wanted())
                                .filter_map(|e| if crate::collection::is_collection(&e.path) { Some((e.path.clone(), Some("collection"))) } else { is_archive(e).then(|| (e.path.clone(), opens_as(e))) })
                                .collect();
                            let _ = tx.send(Msg::Enterable(folder, found));
                        });
                    }
                }
                // new or changed entries flash; not on the first look at a folder
                if self.listed.as_deref() == Some(dir) {
                    let old: HashMap<&Path, Option<std::time::SystemTime>> = self.entries.iter().map(|e| (e.path.as_path(), e.modified)).collect();
                    let now = Instant::now();
                    for e in &entries {
                        if old.get(e.path.as_path()).is_none_or(|m| *m != e.modified) {
                            self.flash.insert(e.path.clone(), now);
                        }
                    }
                }
                if self.listed.as_deref() != Some(dir) {
                    self.enterable.clear();
                }
                // the folder index learns what's here (its subfolders, not followed links)
                if self.cfg.folder_index && self.folders_path.is_some() && self.archive.is_none() && self.collection.is_none() {
                    let subs: Vec<(PathBuf, u64)> = entries.iter().filter(|e| e.is_dir && !e.is_symlink).map(|e| (e.path.clone(), e.modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()))).collect();
                    let roots = self.folder_roots();
                    let skip = self.cfg.folder_index_skip.clone();
                    self.folder_index.correct(dir, &subs, &roots, &skip);
                }
                self.entries = entries;
                self.listed = Some(dir.to_path_buf());
                self.view.clear();
                self.error = None;
            }
            Err(e) => {
                self.listed = None;
                self.entries.clear();
                self.view.clear();
                self.error = Some(e.to_string());
            }
        }
        self.rebuild(focus);
        self.ask_git();
        if let Some(p) = self.edit_when_listed.take()
            && self.focused().is_some_and(|e| e.path == p)
        {
            self.start_edit();
        }
        self.start_turn();
    }

    /// How long a transition takes.
    pub fn turn_len(&self) -> Duration {
        Duration::from_millis(self.cfg.transition_ms.max(1))
    }

    /// The shown folder's git status, in a worker (one at a time: asked while one runs,
    /// it runs again after).
    pub(super) fn ask_git(&mut self) {
        let root = if self.cfg.git && self.archive.is_none() { crate::git::repo_root(&self.cwd) } else { None };
        let Some(root) = root else {
            self.git = None;
            return;
        };
        if self.git.as_ref().is_some_and(|g| g.root != root) {
            self.git = None;
        }
        if self.git_busy {
            self.git_again = true;
            return;
        }
        self.git_busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let s = crate::git::status(&root);
            let _ = tx.send(Msg::Git(root, s));
        });
    }

    pub(super) fn watch_dir(&mut self) {
        self.watcher = self.watch_folder(&self.cwd);
    }

    /// Tell of changes in `dir` ([`Msg::FsChanged`]); None if it can't be watched.
    pub(super) fn watch_folder(&self, dir: &Path) -> Option<notify::RecommendedWatcher> {
        if !self.watch {
            return None;
        }
        use notify::Watcher;
        let tx = self.tx.clone();
        let folder = dir.to_path_buf();
        let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res
                && !matches!(ev.kind, notify::EventKind::Access(_))
            {
                let _ = tx.send(Msg::FsChanged(folder.clone(), Instant::now()));
            }
        })
        .ok()?;
        w.watch(dir, notify::RecursiveMode::NonRecursive).ok()?;
        Some(w)
    }

    /// Re-read the current folder, keeping the focused entry, and the other list's.
    pub fn reload(&mut self) {
        self.reload_list();
        self.refresh_panel();
    }

    /// Re-read the current folder only.
    pub(super) fn reload_list(&mut self) {
        // the folder shown is gone: up to the nearest one still there, said
        if self.archive.is_none()
            && self.collection.is_none()
            && !super::listable(&self.cwd)
            && let Some((up, child)) = super::panels::nearest_existing(&self.cwd)
        {
            let gone = self.cwd.clone();
            self.load_dir(&up, child.as_deref());
            self.info(format!("{} is gone: up to {}", crate::ui::tilde(&gone), crate::ui::tilde(&up)));
            return;
        }
        let focus = self.focused().map(|e| e.name.clone());
        let cwd = self.cwd.clone();
        self.load_dir(&cwd, focus.as_deref());
    }

    /// What the list is sorted by, in words (a collection's names: with their folders).
    pub fn sort_label(&self) -> &'static str {
        if self.collection.is_some() && self.sort.key == listing::SortKey::Name { "path" } else { self.sort.key.label() }
    }

    /// Sort, apply hidden-file setting and filter; put the cursor on `focus` if given.
    pub fn rebuild(&mut self, focus: Option<&str>) {
        // what was focused, by the list as last built (the entries may have changed since)
        // (in a collection by their paths: many may have the same name)
        let paths = self.collection.is_some();
        let id = |e: &Entry| if paths { e.path.to_string_lossy().into_owned() } else { e.name.clone() };
        let last = self.last_view.get(self.cursor).cloned();
        let focus = match focus {
            // (its id already, not only a name)
            Some(n) if paths && Path::new(n).is_absolute() => Some(n.to_string()),
            Some(n) if paths => last.filter(|l| Path::new(l).file_name().is_some_and(|f| f.to_string_lossy() == n)).or_else(|| self.entries.iter().find(|e| e.name == n).map(id)),
            Some(n) => Some(n.to_string()),
            None => last.or_else(|| self.focused().map(id)),
        };
        let sizes = &self.sizes;
        let in_archive = self.archive.is_some();
        listing::sort_entries(&mut self.entries, self.sort, &|e: &Entry| {
            if !e.is_dir {
                return None;
            }
            // inside an archive: the sizes come from its index
            if in_archive {
                return Some(e.size);
            }
            match sizes.get(&e.path) {
                crate::sizes::Size::Exact(b) | crate::sizes::Size::Estimate(b) => Some(b),
                _ => None,
            }
        });
        self.view = (0..self.entries.len()).filter(|&i| (self.show_hidden || !self.entries[i].hidden) && !self.leaving.contains(&self.entries[i].path)).collect();
        let dirs: Vec<(PathBuf, Option<i64>)> =
            self.view.iter().map(|&i| &self.entries[i]).filter(|e| e.is_dir && !e.is_symlink).map(|e| (e.path.clone(), Some(crate::sizes::millis(e.modified)))).collect();
        // (not while it's being read: that would hold up the reading)
        if self.archive.is_none() && self.loading.is_none() {
            self.sizes.want_listed(dirs);
        }
        self.collection_root = if paths { crate::collection::common_folder(&self.entries) } else { None };
        self.group_rows();
        self.refilter();
        let ids: Vec<String> = self.view.iter().map(|&i| self.row_id(i)).collect();
        // the focused item gone (trashed, moved away): always on to the next one, whichever
        // way you were going (at the end: the one before)
        let found = focus.as_ref().and_then(|n| ids.iter().position(|i| i == n)).or_else(|| {
            // (its group was collapsed: on the folder line)
            let dir = Path::new(focus.as_ref()?).parent().filter(|d| self.collapsed.contains(*d))?;
            (0..self.view.len()).find(|&r| self.group_at(r).is_some_and(|g| g.dir == dir))
        });
        let old_at = focus.as_ref().and_then(|n| self.last_view.iter().position(|o| o == n));
        self.cursor = match (found, old_at) {
            (Some(r), _) => r,
            // gone: the next item that's still there, so
            // items moved away above it don't push the cursor further down
            (None, Some(k)) => {
                let rows: HashMap<&str, usize> = ids.iter().enumerate().map(|(r, i)| (i.as_str(), r)).collect();
                // (with a filter: one that matches, if any does)
                let near = |ok: &dyn Fn(usize) -> bool| {
                    let row = |n: &String| rows.get(n.as_str()).copied().filter(|&r| ok(r));
                    let after = self.last_view[k + 1..].iter().find_map(row);
                    after.or_else(|| self.last_view[..k].iter().rev().find_map(row))
                };
                let matching = if self.filter.is_empty() { None } else { near(&|r| self.is_match(r)) };
                matching.or_else(|| near(&|_| true)).unwrap_or(self.cursor)
            }
            (None, None) => self.cursor,
        };
        self.clamp_cursor();
        self.last_view = ids;
    }

    pub fn focused(&self) -> Option<&Entry> {
        self.row(self.cursor)
    }

    /// The item in row `r` (None on a folder line of a grouped collection).
    pub fn row(&self, r: usize) -> Option<&Entry> {
        self.view.get(r).filter(|&&i| i & super::groups::GROUP == 0).map(|&i| &self.entries[i])
    }

    pub fn is_match(&self, r: usize) -> bool {
        self.matches.get(r).is_some_and(|m| m.is_some())
    }

    pub fn match_count(&self) -> usize {
        self.matches.iter().filter(|m| m.is_some()).count()
    }

    pub(super) fn clamp_cursor(&mut self) {
        if self.view.is_empty() {
            self.cursor = 0;
        } else if self.cursor >= self.view.len() {
            self.cursor = self.view.len() - 1;
        }
    }

    // ----- navigation -----

    pub fn go_up(&mut self) {
        // out of a collection: back to the folder it was opened from, on the row
        // focused if it is there
        if self.collection.is_some()
            && let Some(from) = self.collection_from.clone().filter(|p| *p != self.cwd && listable(p))
        {
            let here = self.focused().filter(|e| e.path.parent() == Some(from.as_path())).map(|e| e.name.clone());
            return self.load_dir(&from, here.as_deref());
        }
        if let Some(parent) = self.cwd.parent().map(|p| p.to_path_buf()) {
            let name = self.cwd.file_name().map(|n| n.to_string_lossy().into_owned());
            self.load_dir(&parent, name.as_deref());
        }
    }

    /// The preview shows what's packed in it (a zip under any name, such as a design
    /// program's file), not a picture, a page or what a previewer makes of it.
    fn shows_packed(&self, e: &Entry) -> bool {
        use crate::theme::Kind;
        if matches!(e.kind, Kind::Image | Kind::Video | Kind::Audio | Kind::Pdf) || crate::docs::reads(&e.path) || crate::archive::detect(&e.path).is_none() {
            return false;
        }
        let mut head = Vec::new();
        if !self.previewers.is_empty()
            && let Ok(f) = std::fs::File::open(&e.path)
        {
            use std::io::Read;
            let _ = f.take(4096).read_to_end(&mut head);
        }
        !self.previewers.iter().any(|p| p.matches(&e.path, &head))
    }

    /// Right: into the focused folder or what shows as an archive, or read the focused file
    /// in a wide preview (never opens a file).
    pub fn go_right(&mut self) {
        if self.unfold() {
            return;
        }
        match self.focused() {
            Some(e) if e.is_dir || is_archive(e) || crate::collection::is_collection(&e.path) => self.open_focused(),
            // (Enter opens these with their app)
            Some(e) if self.shows_packed(e) => {
                let p = e.path.clone();
                self.load_dir(&p, None);
            }
            Some(_) => self.reading = true,
            None => {}
        }
    }

    /// Enter: into a folder or an archive; a file opens with its app (one inside an
    /// archive unpacked to a temporary file first).
    pub fn open_focused(&mut self) {
        if self.toggle_fold() {
            return;
        }
        let Some(e) = self.focused().cloned() else { return };
        if e.is_dir || is_archive(&e) || crate::collection::is_collection(&e.path) {
            self.load_dir(&e.path, None);
        } else if let Some((archive, inner)) = self.archive.as_ref().and_then(|_| crate::archive::split(&e.path)) {
            match crate::archive::extract_temp(&archive, &inner, OPEN_UNPACK_MAX) {
                Ok(tmp) => self.open_external(&tmp),
                Err(err) => self.fail(format!("Can't open {}: {err}", e.name)),
            }
        } else {
            self.open_external(&e.path);
        }
    }

    /// Show the folder holding `p`, with `p` focused (also when `p` is a folder).
    pub fn go_to_item(&mut self, p: &Path) {
        match p.parent() {
            Some(parent) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
                self.jumping = true;
                self.load_dir(parent, name.as_deref());
                self.jumping = false;
            }
            None => self.go_to(p),
        }
    }

    /// Jump to `dir` (a space, a path, …): the folder left counts as a visit.
    pub fn go_to(&mut self, dir: &Path) {
        let dir = dir.to_path_buf();
        self.jumping = true;
        if listable(&dir) {
            self.load_dir(&dir, None);
        } else if let Some(parent) = dir.parent() {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
            self.load_dir(parent, name.as_deref());
        }
        self.jumping = false;
    }

    /// Open a file with the system's default application.
    pub fn open_external(&mut self, path: &Path) {
        if cfg!(test) {
            self.info(format!("Opened {}", path.display()));
            return;
        }
        match open_by_system(path.as_os_str()) {
            Ok(()) => self.info(format!("Opened {}", path.file_name().unwrap_or_default().to_string_lossy())),
            Err(e) => self.fail(format!("Can't open: {e}")),
        }
    }

    /// The tutorial video, in the browser; its address is said too (over ssh there is none).
    pub(super) fn open_tutorial(&mut self) {
        let url = crate::help::TUTORIAL;
        match if cfg!(test) { Ok(()) } else { open_by_system(url.as_ref()) } {
            Ok(()) => self.info(format!("The tutorial video opens in the browser: {url}")),
            Err(_) => self.info(format!("The tutorial video: {url}")),
        }
    }

    /// Move the cursor by `delta` rows; with a filter, only between matches.
    pub fn move_cursor(&mut self, delta: isize) {
        if self.view.is_empty() {
            return;
        }
        let n = self.view.len() as isize;
        if self.filter.is_empty() || self.match_count() == 0 {
            let was = self.cursor as isize;
            self.cursor = (was + delta).clamp(0, n - 1) as usize;
            self.pass_groups(was as usize, delta < 0);
            self.going_up = delta < 0;
            return;
        }
        let step = delta.signum();
        let mut left = delta.abs();
        let mut r = self.cursor as isize;
        let mut last_match = self.cursor as isize;
        while left > 0 {
            r += step;
            if r < 0 || r >= n {
                break;
            }
            if self.is_match(r as usize) {
                last_match = r;
                left -= 1;
            }
        }
        let was = self.cursor;
        self.cursor = last_match as usize;
        self.pass_groups(was, delta < 0);
        self.going_up = delta < 0;
    }

    pub(super) fn cursor_to_end(&mut self, end: bool) {
        let rows: Vec<usize> = (0..self.view.len()).filter(|&r| self.filter.is_empty() || self.is_match(r)).collect();
        if let Some(&r) = if end { rows.last() } else { rows.first() } {
            self.going_up = end;
            let was = std::mem::replace(&mut self.cursor, r);
            self.pass_groups(was, end);
        }
    }
}

/// Where a link leads, when Windows denies listing the link itself (as for its
/// compatibility links); None for anything else, and anywhere but on Windows.
fn denied_link_target(dir: &Path) -> Option<PathBuf> {
    if !cfg!(windows) || !std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    if !std::fs::read_dir(dir).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied) {
        return None;
    }
    crate::ops::real_path(dir).ok().filter(|t| t != dir && t.is_dir())
}

/// What the reading of a folder sends.
pub(super) enum Part {
    /// More items (only for a folder not listed before).
    Some(Vec<Entry>),
    /// The end: all of them.
    Done(std::io::Result<Vec<Entry>>),
}

impl Loading {
    fn start(dir: &Path, focus: Option<String>, first: bool, placed: Option<String>, tx: Sender<Msg>, pause: Arc<crate::pause::Pause>) -> Loading {
        let (ptx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (folder, stopped) = (dir.to_path_buf(), stop.clone());
        std::thread::spawn(move || {
            let hold = pause.hold_folders(std::iter::once(folder.as_path()));
            // (each part is sorted in: less and less often, so that a huge folder doesn't
            // keep the UI busy)
            let (mut sent, mut last, mut gap) = (0, Instant::now(), PART);
            let r = listing::read_dir_while(&folder, |so_far| {
                if first && last.elapsed() >= gap && so_far.len() > sent {
                    if ptx.send(Part::Some(so_far[sent..].to_vec())).is_ok() {
                        let _ = tx.send(Msg::Listed(folder.clone()));
                    }
                    (sent, last, gap) = (so_far.len(), Instant::now(), (gap * 3 / 2).min(PART * 10));
                }
                !stopped.load(std::sync::atomic::Ordering::Relaxed)
            });
            drop(hold);
            if ptx.send(Part::Done(r)).is_ok() {
                let _ = tx.send(Msg::Listed(folder));
            }
        });
        Loading { dir: dir.to_path_buf(), focus, rx, stop, began: Instant::now(), first, got: Vec::new(), placed }
    }
}

/// The items of a slow folder show this long after its reading began, then more and more.
const PART: Duration = Duration::from_millis(100);
