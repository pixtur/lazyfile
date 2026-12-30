//! The collection's rows by folder: a line per folder that holds some of them, its files
//! below it. A folder line is no item: nothing is focused on it ([`App::focused`]), so no
//! command can take the folder on disk for it. What acts on "the focused item" acts on its
//! files instead ([`App::targets`]).
use super::*;

/// In [`App::view`]: this row is a group (the other bits: which), not an entry.
pub(super) const GROUP: usize = 1 << (usize::BITS - 1);

/// A folder with collected files directly in it.
#[derive(Debug, Clone)]
pub struct Group {
    pub dir: PathBuf,
    /// Below the folder all rows share (that folder itself: `.`, or its name as the only one).
    pub name: String,
    /// Its rows, as indexes into the entries.
    pub rows: Vec<usize>,
    pub bytes: u64,
    /// None of its files is on the disk (any more).
    pub gone: bool,
}

impl Group {
    /// Its folder line's id among the rows ([`App::focus_id`]).
    pub fn id(&self) -> String {
        format!("{}\0", self.dir.to_string_lossy())
    }
}

/// The entries `rows` by the folder they are in, in the order of their first ones; `root`:
/// the folder they all share.
pub fn group(entries: &[Entry], rows: impl Iterator<Item = usize>, root: Option<&Path>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut at: HashMap<PathBuf, usize> = HashMap::new();
    for i in rows {
        let e = &entries[i];
        let dir = e.path.parent().unwrap_or(Path::new(""));
        let k = at.get(dir).copied().unwrap_or_else(|| {
            let name = match root.and_then(|r| dir.strip_prefix(r).ok()) {
                Some(rel) if rel.as_os_str().is_empty() => ".".into(),
                Some(rel) => rel.to_string_lossy().into_owned(),
                None => crate::ui::tilde(dir),
            };
            at.insert(dir.to_path_buf(), groups.len());
            groups.push(Group { dir: dir.to_path_buf(), name, rows: Vec::new(), bytes: 0, gone: true });
            groups.len() - 1
        });
        let g = &mut groups[k];
        g.rows.push(i);
        g.bytes += e.size;
        g.gone &= e.broken;
    }
    if let [only] = &mut groups[..] && let Some(n) = only.dir.file_name() {
        only.name = n.to_string_lossy().into_owned();
    }
    groups
}

/// A collection's file, by its name (asked for every frame: not from the disk).
pub fn named_collection(p: &Path) -> bool {
    p.extension().is_some_and(|x| x == crate::collection::EXT)
}

/// A row of the other list.
pub enum PanelRow<'a> {
    Folder(Group),
    /// An item; true: below a folder line.
    Item(&'a Entry, bool),
}

impl App {
    /// The rows of the other list: its filter's matches, a collection by folder as in the
    /// active list.
    pub fn other_rows<'a>(&'a self, p: &'a Panel) -> Vec<PanelRow<'a>> {
        let shown = p.entries.iter().enumerate().filter(|(_, e)| (self.show_hidden || !e.hidden) && !self.leaving.contains(&e.path));
        let hit = |e: &Entry| filter::matches(&e.name, &p.filter).is_some();
        if !named_collection(&p.dir) || self.sort.key != listing::SortKey::Name {
            return shown.filter(|(_, e)| hit(e)).map(|(_, e)| PanelRow::Item(e, false)).collect();
        }
        let root = crate::collection::common_folder(&p.entries);
        let mut rows = Vec::new();
        for mut g in group(&p.entries, shown.map(|(i, _)| i), root.as_deref()) {
            if filter::matches(&g.name, &p.filter).is_none() {
                g.rows.retain(|&i| hit(&p.entries[i]));
            }
            if g.rows.is_empty() {
                continue;
            }
            let files = if self.collapsed.contains(&g.dir) { Vec::new() } else { g.rows.clone() };
            rows.push(PanelRow::Folder(g));
            rows.extend(files.into_iter().map(|i| PanelRow::Item(&p.entries[i], true)));
        }
        rows
    }

    /// What finds the cursor's row again: its name; in a collection its path, or that it is
    /// a folder line.
    pub(super) fn focus_id(&self) -> Option<String> {
        self.view.get(self.cursor).map(|&i| self.row_id(i))
    }

    /// Grouped now: a collection by path (another order would contradict the groups).
    pub fn grouped(&self) -> bool {
        self.collection.is_some() && self.sort.key == listing::SortKey::Name
    }

    /// The view's entries sorted into groups, in the order of their first rows; the files of
    /// collapsed ones left out.
    pub(super) fn group_rows(&mut self) {
        self.groups.clear();
        if !self.grouped() {
            return;
        }
        let rows = std::mem::take(&mut self.view);
        self.groups = group(&self.entries, rows.into_iter(), self.collection_root.as_deref());
        for (k, g) in self.groups.iter().enumerate() {
            self.view.push(GROUP | k);
            if !self.collapsed.contains(&g.dir) {
                self.view.extend(&g.rows);
            }
        }
    }

    /// The group whose folder line row `r` is.
    pub fn group_at(&self, r: usize) -> Option<&Group> {
        self.view.get(r).filter(|&&i| i & GROUP != 0).and_then(|&i| self.groups.get(i & !GROUP))
    }

    pub fn is_collapsed(&self, g: &Group) -> bool {
        self.collapsed.contains(&g.dir)
    }

    /// What tells a row of the view from the others (names may repeat in a collection).
    pub(super) fn row_id(&self, i: usize) -> String {
        if i & GROUP != 0 {
            return self.groups.get(i & !GROUP).map(|g| g.id()).unwrap_or_default();
        }
        let e = &self.entries[i];
        if self.collection.is_some() { e.path.to_string_lossy().into_owned() } else { e.name.clone() }
    }

    /// Whether the filter matches a file of a group: its name, or its folder's.
    fn matches_in(&self, g: &Group, i: usize) -> bool {
        self.filter.is_empty() || self.entries.get(i).is_some_and(|e| filter::matches(&e.name, &self.filter).is_some()) || filter::matches(&g.name, &self.filter).is_some()
    }

    /// What the filter underlines in each row; None: it doesn't match. A folder matching
    /// takes its files along; a collapsed one matches when a file in it does.
    pub(super) fn refilter(&mut self) {
        let of = |i: usize| filter::matches(&self.entries[i].name, &self.filter);
        self.matches = if self.groups.is_empty() || self.filter.is_empty() {
            self.view.iter().map(|&i| if i & GROUP != 0 { Some(Vec::new()) } else { of(i) }).collect()
        } else {
            let mut folder = false;
            self.view
                .iter()
                .map(|&i| {
                    if i & GROUP == 0 {
                        return of(i).or_else(|| folder.then(Vec::new));
                    }
                    let g = &self.groups[i & !GROUP];
                    folder = filter::matches(&g.name, &self.filter).is_some();
                    (folder || self.is_collapsed(g) && g.rows.iter().any(|&i| of(i).is_some())).then(Vec::new)
                })
                .collect()
        };
    }

    /// The files of a group (the filter's matches, if one is typed).
    pub fn files_of(&self, g: &Group) -> Vec<PathBuf> {
        g.rows.iter().filter(|&&i| self.matches_in(g, i)).filter_map(|&i| self.entries.get(i)).map(|e| e.path.clone()).collect()
    }

    /// The items listed (the filter's matches, if one is typed), those in collapsed groups
    /// included.
    pub fn listed_items(&self) -> Vec<PathBuf> {
        if !self.groups.is_empty() {
            return self.groups.iter().flat_map(|g| self.files_of(g)).collect();
        }
        (0..self.view.len()).filter(|&r| self.filter.is_empty() || self.is_match(r)).filter_map(|r| self.row(r).map(|e| e.path.clone())).collect()
    }

    /// A row selected: the item, or all files of a folder line.
    pub fn row_selected(&self, r: usize) -> bool {
        match self.group_at(r) {
            Some(g) => g.rows.iter().all(|&i| self.selection.contains(&self.entries[i].path)),
            None => self.row(r).is_some_and(|e| self.selection.contains(&e.path)),
        }
    }

    /// Space on a folder line: all its files selected, or (they all are) none.
    pub(super) fn toggle_group(&mut self, r: usize) {
        let Some(files) = self.group_at(r).map(|g| self.files_of(g)) else { return };
        if files.iter().all(|p| self.selection.contains(p)) {
            files.iter().for_each(|p| {
                self.selection.remove(p);
            });
        } else {
            self.selection.extend(files);
        }
    }

    /// On to the next folder line (after Space on one).
    pub(super) fn focus_next_group(&mut self) {
        if let Some(r) = (self.cursor + 1..self.view.len()).find(|&r| self.group_at(r).is_some() && (self.filter.is_empty() || self.is_match(r))) {
            self.cursor = r;
        }
    }

    fn all_selected(&self) -> bool {
        !self.groups.is_empty() && self.filter.is_empty() && !self.selection.is_empty() && self.listed_items().iter().all(|p| self.selection.contains(p))
    }

    /// ← in a grouped list: with everything selected all groups collapse; on a file to its
    /// folder line; on an open folder line it collapses. Never out of the collection: that
    /// happened by accident while collapsing. False: not in a collection.
    pub(super) fn fold(&mut self) -> bool {
        if self.collection.is_none() {
            return false;
        }
        if self.groups.is_empty() {
            self.info("Esc leaves the collection");
            return true;
        }
        if self.all_selected() {
            if self.groups.iter().all(|g| self.is_collapsed(g)) {
                self.info("Esc clears the selection, then leaves the collection");
            } else {
                self.collapsed.extend(self.groups.iter().map(|g| g.dir.clone()));
                self.rebuild(None);
            }
            return true;
        }
        match self.group_at(self.cursor).map(|g| (g.dir.clone(), self.is_collapsed(g))) {
            Some((_, true)) => {
                self.info("Esc leaves the collection");
                true
            }
            Some((dir, false)) => {
                self.collapsed.insert(dir);
                self.rebuild(None);
                true
            }
            None => {
                if let Some(r) = (0..self.cursor).rev().find(|&r| self.group_at(r).is_some()) {
                    self.cursor = r;
                }
                true
            }
        }
    }

    /// → in a grouped list: with everything selected all groups open; a collapsed folder
    /// line opens; on an open one to its first file. False: not on a folder line.
    pub(super) fn unfold(&mut self) -> bool {
        if self.all_selected() && self.groups.iter().any(|g| self.is_collapsed(g)) {
            self.collapsed.clear();
            self.rebuild(None);
            return true;
        }
        match self.group_at(self.cursor).map(|g| (g.dir.clone(), self.is_collapsed(g))) {
            Some((dir, true)) => {
                self.collapsed.remove(&dir);
                self.rebuild(None);
            }
            Some(_) => self.move_cursor(1),
            None => return false,
        }
        true
    }

    /// Enter or a double click on a folder line: open or collapsed. False: not on one.
    pub(super) fn toggle_fold(&mut self) -> bool {
        let Some((dir, collapsed)) = self.group_at(self.cursor).map(|g| (g.dir.clone(), self.is_collapsed(g))) else { return false };
        if collapsed {
            self.collapsed.remove(&dir);
        } else {
            self.collapsed.insert(dir);
        }
        self.rebuild(None);
        true
    }

    /// While a file is read the cursor passes over folder lines (nothing to read there);
    /// `was`: where it stays when there is no file further on.
    pub(super) fn pass_groups(&mut self, was: usize, up: bool) {
        if !self.reading || self.group_at(self.cursor).is_none() {
            return;
        }
        let ok = |r: &usize| self.row(*r).is_some() && (self.filter.is_empty() || self.is_match(*r));
        self.cursor = if up { (0..self.cursor).rev().find(ok) } else { (self.cursor..self.view.len()).find(ok) }.unwrap_or(was);
    }

    /// A folder line's preview: the folder (none when it isn't there). Not asked from the
    /// disk: this runs for every frame.
    pub(super) fn group_entry(&self) -> Option<Entry> {
        let g = self.group_at(self.cursor).filter(|g| !g.gone && g.rows.iter().any(|&i| self.entries[i].inside.is_none()))?;
        let name = g.dir.file_name()?.to_string_lossy().into_owned();
        let kind = crate::theme::kind_of(&name, true);
        Some(Entry { name, path: g.dir.clone(), is_dir: true, is_symlink: false, broken: false, inside: None, size: 0, modified: None, hidden: false, kind, empty: false, perm: Default::default(), mode: None, uid: 0 })
    }
}
