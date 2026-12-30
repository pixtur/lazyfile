//! Folder sizes, computed in the background and cached.
//!
//! - The shown folder's subfolders are scanned in list order. Navigating elsewhere
//!   replaces the queue and cancels the running scan; subtrees finished so far are kept.
//! - Every folder's total is stored. A total confirmed in this session (and whose folder
//!   mtime hasn't changed) is reused for a while instead of rescanned.
//! - Totals loaded from disk are estimates and shown with `~`: a folder's mtime doesn't
//!   change when a file deep inside grows, so only a rescan confirms them.
//! - Folders scanned as roots (shown in a list, or focused) also get [`Stats`]: their
//!   files by extension and by size, collected on the same walk.
//! - Never follows symlinks, stays on one file system, counts hard links once, and
//!   skips network and pseudo file systems unless asked.
use crate::pause::{Pause, dev_of};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// A confirmed total is reused (not rescanned) for this long, if the folder's mtime is unchanged.
const REUSE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug)]
pub struct Node {
    pub bytes: u64,
    pub files: u64,
    mtime: i64,
    /// When this session's scan confirmed it; None: loaded from disk (an estimate).
    confirmed: Option<Instant>,
    /// What the folder holds, for folders scanned as roots.
    stats: Option<Box<Stats>>,
}

/// The files below a folder by extension and by size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// extension ("" for none) → (files, bytes)
    pub exts: HashMap<String, (u64, u64)>,
    /// Files per size bucket (see `search::size_bucket`).
    pub sizes: [u64; crate::search::SIZE_BUCKETS],
    /// The same in four steps per bucket (see `search::size_fine`).
    pub fine: Vec<u64>,
    /// Files by the day they were modified on (`search::DAYS` a month, see
    /// `search::month_of`); those without a date aren't in it.
    pub days: BTreeMap<u32, u32>,
}

impl Stats {
    pub(crate) fn add(&mut self, name: &str, bytes: u64, modified: i64) {
        if let Some((m, d)) = crate::search::month_of(modified) {
            *self.days.entry((m * crate::search::DAYS + d) as u32).or_default() += 1;
        }
        let e = crate::search::extension(name);
        match self.exts.get_mut(e.as_ref()) {
            Some(c) => {
                c.0 += 1;
                c.1 += bytes;
            }
            None => {
                self.exts.insert(e.into_owned(), (1, bytes));
            }
        }
        self.sizes[crate::search::size_bucket(bytes)] += 1;
        self.fine.resize(crate::search::SIZE_FINE, 0);
        self.fine[crate::search::size_fine(bytes)] += 1;
    }

    fn merge(&mut self, o: &Stats) {
        for (k, (n, b)) in &o.exts {
            let c = self.exts.entry(k.clone()).or_default();
            c.0 += n;
            c.1 += b;
        }
        for (a, b) in self.sizes.iter_mut().zip(o.sizes) {
            *a += b;
        }
        self.fine.resize(crate::search::SIZE_FINE, 0);
        for (a, b) in self.fine.iter_mut().zip(&o.fine) {
            *a += b;
        }
        for (d, n) in &o.days {
            *self.days.entry(*d).or_default() += n;
        }
    }

    /// Extensions by number of files, most first: (extension, files, bytes).
    pub fn sorted_exts(&self) -> Vec<(String, usize, u64)> {
        let mut v: Vec<(String, usize, u64)> = self.exts.iter().map(|(k, (n, b))| (k.clone(), *n as usize, *b)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    Exact(u64),
    Estimate(u64),
    Scanning,
    Unknown,
}

#[derive(Default)]
struct State {
    nodes: HashMap<PathBuf, Node>,
    queue: Vec<PathBuf>,
    /// The root being scanned now.
    scanning: Option<PathBuf>,
    /// Its date as that count began (None: not read yet).
    scanning_mtime: Option<i64>,
    /// Folders asked for (shown in a list): these are saved.
    asked: HashSet<PathBuf>,
    /// What is known so far of folders waiting or being counted: at first the sum of
    /// their known subfolders, then the running total of the scan. Shown as an estimate.
    partial: HashMap<PathBuf, u64>,
    /// The indexes of drives that have one (config `index`).
    indexes: Vec<crate::index::Index>,
    /// Stats computed from an index, until the index changes.
    index_stats: HashMap<PathBuf, Stats>,
    /// Folders to count in full when nothing else waits (a drive being indexed); kept
    /// when navigating, resumed after being interrupted.
    background: Vec<PathBuf>,
    /// Folders asked to be counted in full, until done.
    background_wanted: HashSet<PathBuf>,
    /// Drives whose unfinished index is being filled in: folders it has, unchanged, are
    /// taken from it instead of read again (`:index_drive` counts afresh).
    resuming: HashSet<PathBuf>,
    /// Bytes counted so far of a folder counted in full (it only goes up: interrupted, it
    /// starts over, quickly past what it has).
    counted: Option<(PathBuf, Arc<AtomicU64>)>,
    /// All there is to count is on drives in use by an operation: it waits.
    waiting: bool,
}

/// How far a drive's index is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexState {
    Complete,
    /// Not complete; being counted now (or waiting its turn).
    Filling,
    Unfinished,
}

pub struct Sizes {
    state: Arc<(Mutex<State>, Condvar)>,
    generation: Arc<AtomicU64>,
    cache_file: Option<PathBuf>,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    path: PathBuf,
    bytes: u64,
    files: u64,
    mtime: i64,
}

fn dir_mtime(m: &std::fs::Metadata) -> i64 {
    millis(m.modified().ok())
}

/// A date as the totals keep it (0: none).
pub fn millis(t: Option<std::time::SystemTime>) -> i64 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A folder's mtime, as `fs::metadata` gives it. On Windows the metadata of a folder
/// listing (`DirEntry::metadata`) comes from the parent's index, whose copy of a
/// subfolder's date can lag behind (NTFS updates it lazily): read the folder itself, or
/// a total checked against the direct date would be rescanned for nothing.
fn folder_mtime(path: &Path, listed: &std::fs::Metadata) -> i64 {
    if cfg!(windows)
        && let Ok(m) = std::fs::symlink_metadata(path)
    {
        return dir_mtime(&m);
    }
    dir_mtime(listed)
}

impl Sizes {
    pub fn default_cache() -> Option<PathBuf> {
        dirs::cache_dir().map(|d| d.join("lazyfile").join("sizes.json"))
    }

    /// Start the scanner. `done` is called when a folder's total is known.
    pub fn start(enabled: bool, scan_network: bool, cache_file: Option<PathBuf>, pause: Arc<Pause>, done: impl Fn() + Send + 'static) -> Sizes {
        let mut st = State::default();
        if let Some(saved) = cache_file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice::<Vec<Saved>>(&b).ok()) {
            for s in saved {
                st.asked.insert(s.path.clone());
                st.nodes.insert(s.path, Node { bytes: s.bytes, files: s.files, mtime: s.mtime, confirmed: None, stats: None });
            }
        }
        let state = Arc::new((Mutex::new(st), Condvar::new()));
        let generation = Arc::new(AtomicU64::new(0));
        if enabled {
            let (s, g) = (state.clone(), generation.clone());
            std::thread::Builder::new()
                .name("sizes".into())
                .spawn(move || scanner(s, g, scan_network, pause, done))
                .expect("spawn size scanner");
        }
        Sizes { state, generation, cache_file, enabled }
    }

    /// Scan these folders next (replaces what was queued, cancels the running scan
    /// unless it is one of them).
    pub fn want(&self, dirs: Vec<PathBuf>) {
        let dirs = dirs
            .into_iter()
            .map(|p| {
                let mtime = std::fs::metadata(&p).ok().map(|m| dir_mtime(&m));
                (p, mtime)
            })
            .collect();
        self.want_listed(dirs);
    }

    /// [`want`](Self::want) for folders just listed, with their dates from the listing: a
    /// slow disk isn't asked again.
    pub fn want_listed(&self, dirs: Vec<(PathBuf, Option<i64>)>) {
        if !self.enabled {
            return;
        }
        let (m, cv) = &*self.state;
        let mut st = m.lock().unwrap();
        let fresh = |p: &PathBuf, mtime: Option<i64>, st: &State| st.nodes.get(p).is_some_and(|n| n.confirmed.is_some_and(|c| c.elapsed() < REUSE) && mtime == Some(n.mtime));
        // being counted as it is now: nothing to ask for. (Changed since that began: counted
        // again after it, or what came meanwhile would be missing)
        let current = dirs.iter().any(|(p, t)| t.is_some() && *t == st.scanning_mtime && st.scanning.as_ref() == Some(p));
        let queue: Vec<PathBuf> = dirs.into_iter().filter(|(p, t)| !fresh(p, *t, &st)).map(|(p, _)| p).collect();
        for p in &queue {
            st.asked.insert(p.clone());
        }
        let unknown: HashSet<&PathBuf> = queue.iter().filter(|p| !st.nodes.contains_key(*p)).collect();
        if !unknown.is_empty() {
            let mut sums: HashMap<PathBuf, u64> = HashMap::new();
            for (path, n) in &st.nodes {
                if let Some(parent) = path.parent().map(Path::to_path_buf)
                    && unknown.contains(&parent)
                {
                    *sums.entry(parent).or_default() += n.bytes;
                }
            }
            for (p, b) in sums {
                let v = st.partial.entry(p).or_default();
                *v = (*v).max(b);
            }
        }
        let keep_running = st.scanning.as_ref().is_some_and(|s| queue.contains(s));
        if !keep_running {
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
        st.queue = queue;
        if current && let Some(s) = st.scanning.clone() {
            st.queue.retain(|p| *p != s);
        }
        cv.notify_all();
    }

    /// Forget a folder's total (something changed inside): the next `want` rescans it.
    pub fn invalidate(&self, p: &Path) {
        let (m, _) = &*self.state;
        let mut st = m.lock().unwrap();
        for a in p.ancestors() {
            if let Some(n) = st.nodes.get_mut(a) {
                n.confirmed = None;
            }
        }
    }

    /// Items went (trashed, moved away, found missing): the drive's index no longer lists
    /// them, so neither does the next search.
    pub fn forget(&self, gone: &[PathBuf]) {
        let (m, _) = &*self.state;
        let mut st = m.lock().unwrap();
        let st = &mut *st;
        for p in gone {
            if let Some(ix) = st.indexes.iter_mut().find(|i| p.starts_with(&i.root))
                && let Some(rel) = ix.rel(p).map(Path::to_path_buf)
            {
                ix.forget(&rel);
                for a in p.ancestors() {
                    st.index_stats.remove(a);
                }
            }
        }
    }

    pub fn get(&self, p: &Path) -> Size {
        let (m, _) = &*self.state;
        let st = m.lock().unwrap();
        match st.nodes.get(p) {
            Some(n) if n.confirmed.is_some() => Size::Exact(n.bytes),
            _ if st.scanning.as_deref() == Some(p) || st.queue.iter().any(|q| q == p) => match st.nodes.get(p) {
                Some(n) => Size::Estimate(n.bytes),
                None => match st.partial.get(p) {
                    Some(&b) if b > 0 => Size::Estimate(b),
                    _ => Size::Scanning,
                },
            },
            Some(n) => Size::Estimate(n.bytes),
            None => Size::Unknown,
        }
    }

    /// What a folder holds, once a scan of it as a root collected it; on a drive with
    /// an index, from the index until then.
    pub fn stats(&self, p: &Path) -> Option<Stats> {
        let (m, _) = &*self.state;
        let mut st = m.lock().unwrap();
        if let Some(s) = st.nodes.get(p).and_then(|n| n.stats.as_deref()) {
            return Some(s.clone());
        }
        if let Some(s) = st.index_stats.get(p) {
            return Some(s.clone());
        }
        let ix = st.indexes.iter().find(|i| p.starts_with(&i.root))?;
        let s = ix.stats(ix.rel(p)?)?;
        st.index_stats.insert(p.to_path_buf(), s.clone());
        Some(s)
    }

    /// Use the index kept in `file` for the drive mounted at `root`: read in the
    /// background, its folder totals show at once as estimates; the scanner keeps it up
    /// to date from then on.
    pub fn attach_index(&self, root: PathBuf, file: PathBuf) {
        let state = self.state.clone();
        let enabled = self.enabled;
        std::thread::spawn(move || {
            let ix = crate::index::Index::load(&root, &file);
            let totals = ix.totals();
            let (m, _) = &*state;
            let mut st = m.lock().unwrap();
            if st.indexes.iter().any(|i| i.root == root) {
                return;
            }
            for (rel, (bytes, files)) in totals {
                let path = root.join(&rel);
                if st.nodes.get(&path).is_some_and(|n| n.confirmed.is_some()) {
                    continue;
                }
                let mtime = ix.dirs.get(&rel).map_or(0, |d| d.mtime);
                st.nodes.insert(path, Node { bytes, files, mtime, confirmed: None, stats: None });
            }
            // a count stopped before the end (lazyfile closed): carry on filling the gaps
            let unfinished = !ix.complete() && !ix.dirs.is_empty();
            st.indexes.push(ix);
            if unfinished && enabled {
                st.resuming.insert(root.clone());
                st.background_wanted.insert(root.clone());
                if !st.background.contains(&root) {
                    st.background.push(root);
                }
                state.1.notify_all();
            }
        });
    }

    /// How far the index of the drive holding `p` is (None: no index).
    pub fn index_state(&self, p: &Path) -> Option<(IndexState, Option<std::time::SystemTime>)> {
        let (m, _) = &*self.state;
        let st = m.lock().unwrap();
        let ix = st.indexes.iter().find(|i| p.starts_with(&i.root))?;
        let state = if ix.complete() {
            IndexState::Complete
        } else if st.background.contains(&ix.root) || st.scanning.as_deref() == Some(ix.root.as_path()) {
            IndexState::Filling
        } else {
            IndexState::Unfinished
        };
        Some((state, ix.saved))
    }

    /// The drive at `root` went away: save its index and let go of it.
    pub fn detach_index(&self, root: &Path) {
        let (m, _) = &*self.state;
        let mut st = m.lock().unwrap();
        let Some(i) = st.indexes.iter().position(|i| i.root == root) else { return };
        let mut ix = st.indexes.remove(i);
        st.index_stats.retain(|p, _| !p.starts_with(root));
        drop(st);
        std::thread::spawn(move || {
            let _ = ix.save();
        });
    }

    /// What was in `dir` when the drive's index last saw it (None: not in an index).
    pub fn index_listing(&self, dir: &Path) -> Option<Vec<crate::listing::Entry>> {
        let (m, _) = &*self.state;
        let st = m.lock().unwrap();
        let ix = st.indexes.iter().find(|i| dir.starts_with(&i.root))?;
        ix.listing(ix.rel(dir)?, dir)
    }

    /// Asks the drives' indexes for a folder with all below it (for another thread).
    pub fn below(&self) -> impl Fn(&Path) -> Option<crate::index::Below> + Send + 'static {
        let state = self.state.clone();
        move |dir| {
            let st = state.0.lock().ok()?;
            let ix = st.indexes.iter().find(|i| dir.starts_with(&i.root))?;
            ix.below(ix.rel(dir)?, dir)
        }
    }

    /// What the drive's index knows below `root`, as search items (empty: no index).
    pub fn index_items(&self, root: &Path, hidden: bool, max: usize) -> Vec<crate::search::Item> {
        let (m, _) = &*self.state;
        let st = m.lock().unwrap();
        st.indexes.iter().find(|i| root.starts_with(&i.root)).and_then(|i| Some(i.items(i.rel(root)?, hidden, max))).unwrap_or_default()
    }

    /// Count `root` in full in the background (after what's shown), resuming when
    /// navigating interrupts it: fills a drive's index.
    pub fn count_all(&self, root: &Path) {
        if !self.enabled {
            return;
        }
        let (m, cv) = &*self.state;
        let mut st = m.lock().unwrap();
        // asked for: counted afresh, nothing taken from the index
        st.resuming.remove(root);
        st.counted = None;
        st.background_wanted.insert(root.to_path_buf());
        if !st.background.iter().any(|b| b == root) {
            st.background.push(root.to_path_buf());
        }
        cv.notify_all();
    }

    /// When the index a folder's estimate comes from was saved (None: not from an index,
    /// or confirmed by now).
    pub fn index_age(&self, p: &Path) -> Option<std::time::SystemTime> {
        let (m, _) = &*self.state;
        let st = m.lock().unwrap();
        if st.nodes.get(p).is_some_and(|n| n.confirmed.is_some()) {
            return None;
        }
        st.indexes.iter().find(|i| p.starts_with(&i.root)).and_then(|i| i.saved)
    }

    /// Collect a folder's stats soon (the focused folder): scanned before the queue,
    /// without cancelling the running scan.
    pub fn want_stats(&self, p: &Path) {
        if !self.enabled {
            return;
        }
        let (m, cv) = &*self.state;
        let mut st = m.lock().unwrap();
        if st.nodes.get(p).is_some_and(|n| n.stats.is_some()) || st.scanning.as_deref() == Some(p) {
            return;
        }
        st.queue.retain(|q| q != p);
        st.queue.insert(0, p.to_path_buf());
        st.asked.insert(p.to_path_buf());
        cv.notify_all();
    }

    pub fn files(&self, p: &Path) -> Option<u64> {
        let (m, _) = &*self.state;
        m.lock().unwrap().nodes.get(p).map(|n| n.files)
    }

    pub fn busy(&self) -> bool {
        let (m, _) = &*self.state;
        let st = m.lock().unwrap();
        st.scanning.is_some() || !st.queue.is_empty() || !st.background.is_empty()
    }

    /// The drive being counted in full (or next to be), and how many bytes of it so far.
    pub fn indexing(&self) -> Option<(PathBuf, u64)> {
        let st = self.state.0.lock().unwrap();
        let root = st.scanning.as_ref().filter(|s| st.background_wanted.contains(*s)).or(st.background.first())?;
        let bytes = st.counted.as_ref().filter(|(r, _)| r == root).map_or(0, |(_, n)| n.load(Ordering::Relaxed));
        Some((root.clone(), bytes))
    }

    /// Counting waits for an operation on the drive.
    pub fn paused(&self) -> bool {
        self.state.0.lock().unwrap().waiting
    }

    /// Stops counting on the drive at a path, whose [`Pause`] is held, and waits (a few
    /// seconds at most) until it has no folder open there. For another thread.
    pub fn let_go(&self) -> impl Fn(&Path) + Send + 'static {
        let (state, generation) = (self.state.clone(), self.generation.clone());
        move |root| {
            let there = || state.0.lock().is_ok_and(|st| st.scanning.as_ref().is_some_and(|s| s.starts_with(root)));
            if there() {
                generation.fetch_add(1, Ordering::Relaxed);
            }
            let t = Instant::now();
            while there() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// Save the totals of folders that were shown (at most 20 000).
    pub fn save(&self) {
        {
            let (m, _) = &*self.state;
            for ix in &mut m.lock().unwrap().indexes {
                let _ = ix.save();
            }
        }
        let Some(f) = &self.cache_file else { return };
        let (m, _) = &*self.state;
        let st = m.lock().unwrap();
        let saved: Vec<Saved> = st
            .asked
            .iter()
            .filter_map(|p| st.nodes.get(p).map(|n| Saved { path: p.clone(), bytes: n.bytes, files: n.files, mtime: n.mtime }))
            .take(20_000)
            .collect();
        drop(st);
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(b) = serde_json::to_vec(&saved) {
            let tmp = f.with_extension("json.tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(tmp, f);
            }
        }
    }
}

/// How long a held drive is waited for before folders on others are counted first.
const GIVE_WAY: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 1000 });

fn scanner(state: Arc<(Mutex<State>, Condvar)>, generation: Arc<AtomicU64>, scan_network: bool, pause: Arc<Pause>, done: impl Fn()) {
    loop {
        let (root, my_gen) = {
            let (m, cv) = &*state;
            let mut st = m.lock().unwrap();
            st.scanning = None;
            st.scanning_mtime = None;
            while st.queue.is_empty() && st.background.is_empty() {
                st.waiting = false;
                st = cv.wait(st).unwrap();
            }
            // the first on a drive nothing holds (asked without the lock: it reads the disk)
            let all: Vec<PathBuf> = st.queue.iter().chain(&st.background).cloned().collect();
            drop(st);
            let free = all.into_iter().find(|p| is_free(&pause, p));
            st = m.lock().unwrap();
            st.waiting = free.is_none();
            let Some(root) = free else {
                drop(st);
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            // (navigated meanwhile: what's wanted now)
            if let Some(i) = st.queue.iter().position(|p| *p == root) {
                st.queue.remove(i);
            } else if let Some(i) = st.background.iter().position(|p| *p == root) {
                st.background.remove(i);
            } else {
                continue;
            }
            st.scanning = Some(root.clone());
            (root, generation.load(Ordering::Relaxed))
        };
        // read again for every folder: drives and phones come and go while lazyfile runs
        // (read once, a share mounted later passed for local, a phone for remote)
        if !scan_network && Mounts::read().is_remote(&root) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&root) else { continue };
        let mut seen = HashSet::new();
        let (index, resume) = {
            let mut st = state.0.lock().unwrap();
            st.scanning_mtime = Some(folder_mtime(&root, &meta));
            (st.indexes.iter().find(|i| root.starts_with(&i.root)).map(|i| i.attached), st.resuming.contains(&root))
        };
        let counted = {
            let mut st = state.0.lock().unwrap();
            st.background_wanted.contains(&root).then(|| {
                if st.counted.as_ref().is_none_or(|(r, _)| *r != root) {
                    st.counted = Some((root.clone(), Arc::default()));
                }
                st.counted.as_ref().map(|(_, n)| n.clone()).unwrap_or_default()
            })
        };
        let mut ctx = Scan { counted, so_far: 0, state: &state, generation: &generation, my_gen, pause: &pause, dev: dev_of(&meta), seen: &mut seen, index, resume, gave_way: false.into(), waited: false.into() };
        let mut stats = Stats::default();
        let finished = ctx.dir(&root, &meta, Some(&mut stats), true).is_some();
        let gave_way = ctx.gave_way.get();
        let mut st = state.0.lock().unwrap();
        st.waiting = false;
        if finished {
            st.background.retain(|b| *b != root);
            st.background_wanted.remove(&root);
            if st.counted.as_ref().is_some_and(|(r, _)| *r == root) {
                st.counted = None;
            }
            st.resuming.remove(&root);
            drop(st);
            done();
        } else if st.background_wanted.contains(&root) && !st.background.contains(&root) {
            // interrupted by navigating: later, from where it got (what's indexed is kept)
            st.background.push(root);
        } else if gave_way && generation.load(Ordering::Relaxed) == my_gen && !st.queue.contains(&root) {
            // still wanted: once its drive is free
            st.queue.insert(0, root);
        }
    }
}

struct Scan<'a> {
    /// Says how far it is ([`State::counted`]), counting a drive in full.
    counted: Option<Arc<AtomicU64>>,
    so_far: u64,
    state: &'a (Mutex<State>, Condvar),
    generation: &'a AtomicU64,
    my_gen: u64,
    /// Files on the drive go to the trash: waits (never with the state locked).
    pause: &'a Pause,
    dev: u64,
    seen: &'a mut HashSet<(u64, u64)>,
    /// The folders read go into a drive's index (attached then: totals confirmed before
    /// aren't reused, they never went into the index).
    index: Option<Instant>,
    /// Filling in an unfinished index: folders in it, unchanged, aren't read again.
    resume: bool,
    /// Stopped for folders on other drives, this one being held for long.
    gave_way: std::cell::Cell<bool>,
    waited: std::cell::Cell<bool>,
}

/// Nothing holds the drive `p` is on.
fn is_free(pause: &Pause, p: &Path) -> bool {
    std::fs::symlink_metadata(p).map_or(true, |m| !pause.is_held(dev_of(&m)))
}

impl Scan<'_> {
    fn cancelled(&self) -> bool {
        self.gave_way.get() || self.generation.load(Ordering::Relaxed) != self.my_gen
    }

    /// Wait while the drive is held; when that takes long and there is something to count on
    /// another drive, stop here for that.
    fn wait(&self) {
        while self.pause.is_held(self.dev) && !self.cancelled() {
            let t = Instant::now();
            self.pause.wait(self.dev, || self.cancelled() || t.elapsed() > GIVE_WAY);
            if t.elapsed() <= GIVE_WAY || !self.pause.is_held(self.dev) {
                continue;
            }
            let others: Vec<PathBuf> = {
                let mut st = self.state.0.lock().unwrap();
                st.waiting = true;
                self.waited.set(true);
                st.queue.iter().chain(&st.background).cloned().collect()
            };
            if others.iter().any(|p| is_free(self.pause, p)) {
                self.gave_way.set(true);
            }
        }
        // (the lock only if there is something to take back)
        if self.waited.replace(false) {
            self.state.0.lock().unwrap().waiting = false;
        }
    }

    /// Total of one folder (bytes, files); None when cancelled. With `stats`, its files
    /// are also counted by extension and size; `root` stores them with the folder.
    fn count(&mut self, bytes: u64) {
        self.so_far += bytes;
        if let Some(n) = &self.counted {
            n.fetch_max(self.so_far, Ordering::Relaxed);
        }
    }

    fn dir(&mut self, path: &Path, meta: &std::fs::Metadata, mut stats: Option<&mut Stats>, root: bool) -> Option<(u64, u64)> {
        self.wait();
        if self.cancelled() {
            return None;
        }
        let mtime = folder_mtime(path, meta);
        {
            let st = self.state.0.lock().unwrap();
            // a fresh total is reused; when stats are wanted, only if it has them
            if let Some(n) = st.nodes.get(path)
                && n.mtime == mtime
                && n.confirmed.is_some_and(|c| c.elapsed() < REUSE && self.index.is_none_or(|a| c > a))
                && (stats.is_none() || n.stats.is_some())
            {
                if let (Some(acc), Some(own)) = (stats.as_deref_mut(), n.stats.as_deref()) {
                    acc.merge(own);
                }
                let bytes = n.bytes;
                let r = Some((n.bytes, n.files));
                drop(st);
                self.count(bytes);
                return r;
            }
            // filling in an index: a folder it has (so all below it), unchanged, is taken
            // from it; only the gaps are read
            if self.resume
                && !root
                && let Some(n) = st.nodes.get(path).filter(|n| n.confirmed.is_none() && n.mtime == mtime)
                && let Some(ix) = st.indexes.iter().find(|i| path.starts_with(&i.root))
                && ix.rel(path).is_some_and(|r| ix.has(r, mtime))
            {
                if let Some(acc) = stats.as_deref_mut()
                    && let Some(own) = ix.rel(path).and_then(|r| ix.stats(r))
                {
                    acc.merge(&own);
                }
                let bytes = n.bytes;
                let r = Some((n.bytes, n.files));
                drop(st);
                self.count(bytes);
                return r;
            }
        }
        let (mut bytes, mut files) = (0u64, 0u64);
        let mut entry = crate::index::Dir { mtime, ..Default::default() };
        if let Ok(rd) = std::fs::read_dir(path) {
            for e in rd.flatten() {
                self.wait();
                let Ok(m) = e.metadata() else { continue }; // lstat: links aren't followed
                if m.file_type().is_symlink() {
                    continue;
                }
                if m.is_dir() {
                    if dev_of(&m) != self.dev {
                        continue; // another file system
                    }
                    let (b, f) = self.dir(&e.path(), &m, stats.as_deref_mut(), false)?;
                    bytes += b;
                    files += f;
                    if self.index.is_some() {
                        entry.subdirs.push(e.file_name().to_string_lossy().into_owned());
                    }
                    if root {
                        let mut st = self.state.0.lock().unwrap();
                        let v = st.partial.entry(path.to_path_buf()).or_default();
                        *v = (*v).max(bytes);
                    }
                } else {
                    if self.index.is_some() {
                        entry.files.push(crate::index::FileRec { name: e.file_name().to_string_lossy().into_owned(), size: m.len(), mtime: dir_mtime(&m) });
                    }
                    if let Some(key) = hard_link_key(&m)
                        && !self.seen.insert(key)
                    {
                        continue;
                    }
                    bytes += m.len();
                    self.count(m.len());
                    files += 1;
                    if let Some(s) = stats.as_deref_mut() {
                        s.add(&e.file_name().to_string_lossy(), m.len(), dir_mtime(&m));
                    }
                }
            }
        }
        let own = if root { stats.map(|s| Box::new(s.clone())) } else { None };
        let mut st = self.state.0.lock().unwrap();
        st.partial.remove(path);
        if self.index.is_some()
            && let Some(ix) = st.indexes.iter_mut().find(|i| path.starts_with(&i.root))
        {
            let rel = path.strip_prefix(&ix.root).unwrap_or(path).to_path_buf();
            ix.update(&rel, entry);
            st.index_stats.retain(|p, _| !path.starts_with(p));
        }
        st.nodes.insert(path.to_path_buf(), Node { bytes, files, mtime, confirmed: Some(Instant::now()), stats: own });
        Some((bytes, files))
    }
}

#[cfg(unix)]
fn hard_link_key(m: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    (m.nlink() > 1).then(|| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn hard_link_key(_m: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// On a network or FUSE mount (or a Windows share): not read in the background.
pub fn is_remote(p: &Path) -> bool {
    p.to_string_lossy().starts_with(r"\\") || Mounts::read().is_remote(p)
}

/// Mount points and their file system types (Linux: /proc/mounts).
struct Mounts(Vec<(PathBuf, String)>);

impl Mounts {
    fn read() -> Mounts {
        let text = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
        let mut v: Vec<(PathBuf, String)> = text
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let _dev = it.next()?;
                let mp = it.next()?.replace("\\040", " ");
                let ty = it.next()?.to_string();
                Some((PathBuf::from(mp), ty))
            })
            .collect();
        // longest mount point first
        v.sort_by_key(|(p, _)| std::cmp::Reverse(p.as_os_str().len()));
        Mounts(v)
    }

    fn is_remote(&self, p: &Path) -> bool {
        let Some((_, ty)) = self.0.iter().find(|(mp, _)| p.starts_with(mp)) else { return false };
        const SKIP: [&str; 14] = ["nfs", "nfs4", "cifs", "smb3", "smbfs", "sshfs", "fuse.sshfs", "fuse.rclone", "9p", "proc", "sysfs", "devtmpfs", "afs", "davfs"];
        // phones over USB (ifuse) are local, like a stick: counted
        SKIP.contains(&ty.as_str()) || ty.starts_with("fuse.") && ty != "fuse.portal" && ty != crate::phones::FS
    }
}

/// "~1.2G" / "1.2G" / "…" for the size column.
pub fn label(s: Size) -> String {
    match s {
        Size::Exact(b) => crate::listing::human_size(b),
        Size::Estimate(b) => format!("~{}", crate::listing::human_size(b)),
        Size::Scanning => "…".into(),
        Size::Unknown => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_are_counted_network_mounts_not() {
        let m = Mounts(vec![(PathBuf::from("/run/user/1000/lazyfile/phones/Phone"), "fuse.ifuse".to_string()), (PathBuf::from("/mnt/share"), "cifs".to_string()), (PathBuf::from("/mnt/cloud"), "fuse.rclone".to_string())]);
        assert!(!m.is_remote(Path::new("/run/user/1000/lazyfile/phones/Phone/DCIM")));
        assert!(m.is_remote(Path::new("/mnt/share/x")) && m.is_remote(Path::new("/mnt/cloud")));
    }

    fn wait(s: &Sizes, p: &Path) -> Size {
        let t = Instant::now();
        loop {
            let v = s.get(p);
            if matches!(v, Size::Exact(_)) || t.elapsed() > Duration::from_secs(5) {
                return v;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_drive_index_gives_sizes_and_stats_at_once_in_the_next_session() {
        let d = tempfile::tempdir().unwrap();
        let drive = d.path().join("drive");
        std::fs::create_dir_all(drive.join("photos/2026")).unwrap();
        std::fs::write(drive.join("photos/2026/a.jpg"), vec![0u8; 3000]).unwrap();
        std::fs::write(drive.join("photos/b.txt"), vec![0u8; 10]).unwrap();
        let file = d.path().join("index/some-uuid.gz");
        let until = |f: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !f() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        // first session: the scanner fills the index as it reads
        let s = Sizes::start(true, false, None, Default::default(), || {});
        s.attach_index(drive.clone(), file.clone());
        until(&|| s.state.0.lock().unwrap().indexes.len() == 1);
        s.want(vec![drive.join("photos")]);
        assert_eq!(wait(&s, &drive.join("photos")), Size::Exact(3010));
        s.detach_index(&drive);
        until(&|| file.exists());
        // next session, nothing scanned: the index's totals as estimates, its stats, its age
        let s2 = Sizes::start(false, false, None, Default::default(), || {});
        s2.attach_index(drive.clone(), file.clone());
        until(&|| s2.state.0.lock().unwrap().indexes.len() == 1);
        assert_eq!(s2.get(&drive.join("photos")), Size::Estimate(3010));
        assert_eq!(s2.get(&drive.join("photos/2026")), Size::Estimate(3000));
        assert_eq!(s2.files(&drive.join("photos")), Some(2));
        let st = s2.stats(&drive.join("photos")).expect("stats from the index");
        assert_eq!(st.sizes.iter().sum::<u64>(), 2);
        assert_eq!(st.days.values().sum::<u32>(), 2, "and when they were modified");
        assert!(s2.index_age(&drive.join("photos")).is_some());
        assert!(s2.index_age(&d.path().join("elsewhere")).is_none());
        // a third session, with a file gone: the scan corrects the index
        std::fs::remove_dir_all(drive.join("photos/2026")).unwrap();
        let s3 = Sizes::start(true, false, None, Default::default(), || {});
        s3.attach_index(drive.clone(), file.clone());
        until(&|| s3.state.0.lock().unwrap().indexes.len() == 1);
        s3.want(vec![drive.join("photos")]);
        assert_eq!(wait(&s3, &drive.join("photos")), Size::Exact(10));
        assert!(s3.index_age(&drive.join("photos")).is_none(), "confirmed: no longer from the index");
        let st = s3.state.0.lock().unwrap();
        assert!(!st.indexes[0].dirs.contains_key(Path::new("photos/2026")), "the gone folder left the index");
    }

    #[test]
    fn counting_a_drive_in_full_fills_its_index_even_with_folders_counted_before() {
        let d = tempfile::tempdir().unwrap();
        let drive = d.path().join("drive");
        std::fs::create_dir_all(drive.join("a/deep")).unwrap();
        std::fs::create_dir_all(drive.join("b")).unwrap();
        std::fs::write(drive.join("a/deep/x"), vec![0u8; 100]).unwrap();
        std::fs::write(drive.join("b/y"), vec![0u8; 10]).unwrap();
        let s = Sizes::start(true, false, None, Default::default(), || {});
        // counted before there was an index
        s.want(vec![drive.join("a")]);
        assert_eq!(wait(&s, &drive.join("a")), Size::Exact(100));
        s.attach_index(drive.clone(), d.path().join("ix.gz"));
        let t = Instant::now();
        while s.state.0.lock().unwrap().indexes.is_empty() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        s.count_all(&drive);
        assert_eq!(wait(&s, &drive), Size::Exact(110));
        let st = s.state.0.lock().unwrap();
        for rel in ["", "a", "a/deep", "b"] {
            assert!(st.indexes[0].dirs.contains_key(Path::new(rel)), "{rel:?} in the index");
        }
        assert!(st.background.is_empty() && st.background_wanted.is_empty());
    }

    #[test]
    fn an_unfinished_index_is_filled_in_without_reading_what_it_has() {
        let d = tempfile::tempdir().unwrap();
        let drive = d.path().join("drive");
        let file = d.path().join("ix.gz");
        std::fs::create_dir_all(drive.join("a/deep")).unwrap();
        std::fs::create_dir_all(drive.join("b")).unwrap();
        std::fs::write(drive.join("a/deep/x.jpg"), vec![0u8; 100]).unwrap();
        std::fs::write(drive.join("b/y.txt"), vec![0u8; 10]).unwrap();
        // the last session: a count stopped inside b (b and the top never went in)
        let mut ix = crate::index::Index::load(&drive, &file);
        for (rel, mtime) in [("a/deep", &drive.join("a/deep")), ("a", &drive.join("a"))] {
            let m = std::fs::metadata(mtime).unwrap();
            let mut dir = crate::index::Dir { mtime: dir_mtime(&m), ..Default::default() };
            if rel == "a/deep" {
                dir.files.push(crate::index::FileRec { name: "x.jpg".into(), size: 100, mtime: 0 });
            }
            ix.update(Path::new(rel), dir);
        }
        assert!(!ix.complete());
        ix.save().unwrap();
        // since then x grew, but its folder's date didn't change: the index's 100 stays
        std::fs::write(drive.join("a/deep/x.jpg"), vec![0u8; 200]).unwrap();
        let s = Sizes::start(true, false, None, Default::default(), || {});
        s.attach_index(drive.clone(), file.clone());
        let t = Instant::now();
        while s.state.0.lock().unwrap().indexes.is_empty() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        // charts for the unfinished top at once, from what the index has
        assert!(s.stats(&drive).is_some_and(|st| st.exts.contains_key("jpg")));
        // it carries on by itself: only b is read
        assert_eq!(wait(&s, &drive), Size::Exact(110), "a from the index, b read");
        assert_eq!(s.index_state(&drive).map(|x| x.0), Some(IndexState::Complete));
        {
            let st = s.state.0.lock().unwrap();
            assert!(st.indexes[0].dirs.contains_key(Path::new("b")) && st.resuming.is_empty());
        }
    }

    #[test]
    fn what_went_leaves_the_index_and_the_scan_waits_while_held() {
        let d = tempfile::tempdir().unwrap();
        let drive = d.path().join("drive");
        std::fs::create_dir_all(drive.join("a")).unwrap();
        std::fs::write(drive.join("a/x.jpg"), vec![0u8; 100]).unwrap();
        std::fs::write(drive.join("a/y.txt"), vec![0u8; 10]).unwrap();
        let pause = Arc::new(Pause::default());
        let s = Sizes::start(true, false, None, pause.clone(), || {});
        s.attach_index(drive.clone(), d.path().join("ix.gz"));
        let t = Instant::now();
        while s.state.0.lock().unwrap().indexes.is_empty() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        // files there go to the trash: nothing is counted until that's done
        let hold = pause.hold([&drive.join("a")].into_iter());
        s.count_all(&drive);
        std::thread::sleep(Duration::from_millis(150));
        assert!(!matches!(s.get(&drive), Size::Exact(_)), "waits");
        // the drive is let go of (to eject it): nothing open there; it goes on if it stays
        s.let_go()(&drive);
        assert!(s.state.0.lock().unwrap().scanning.is_none());
        drop(hold);
        assert_eq!(wait(&s, &drive), Size::Exact(110));
        let names = || s.index_items(&drive, true, 100).into_iter().map(|i| i.0).collect::<Vec<_>>();
        assert_eq!(names().len(), 3);
        s.forget(&[drive.join("a/x.jpg"), d.path().join("elsewhere")]);
        assert_eq!(names(), ["a", "a/y.txt"]);
    }

    #[test]
    fn a_waiting_parent_shows_the_sum_of_its_known_subfolders() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        // no scanner thread: the parent stays queued
        let mut s = Sizes::start(false, false, None, Default::default(), || {});
        s.enabled = true;
        {
            let (m, _) = &*s.state;
            let mut st = m.lock().unwrap();
            for (name, bytes) in [("a", 1000), ("b", 500)] {
                st.nodes.insert(root.join(name), Node { bytes, files: 1, mtime: 0, confirmed: Some(Instant::now()), stats: None });
            }
            st.nodes.insert(root.join("a/deep"), Node { bytes: 7, files: 1, mtime: 0, confirmed: None, stats: None });
        }
        assert_eq!(s.get(&root), Size::Unknown);
        s.want(vec![root.clone()]);
        assert_eq!(s.get(&root), Size::Estimate(1500), "direct subfolders only");
        assert_eq!(label(s.get(&root)), "~1.5k");
        // nothing known: the scanning mark
        s.want(vec![d.path().join("other")]);
        assert_eq!(s.get(&d.path().join("other")), Size::Scanning);
    }

    #[test]
    fn a_parent_reuses_the_totals_of_subfolders_scanned_before() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/one"), vec![0u8; 1000]).unwrap();
        let s = Sizes::start(true, false, None, Default::default(), || {});
        s.want(vec![root.join("a")]);
        assert_eq!(wait(&s, &root.join("a")), Size::Exact(1000));
        // a file deep inside: a/b's date changes, a's doesn't
        std::fs::write(root.join("a/b/two"), vec![0u8; 500]).unwrap();
        s.want(vec![root.clone()]);
        assert_eq!(wait(&s, &root), Size::Exact(1000), "a's total reused, not rescanned");
    }

    #[test]
    fn totals_and_cache() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/one"), vec![0u8; 1000]).unwrap();
        std::fs::write(root.join("a/b/two"), vec![0u8; 500]).unwrap();
        let cache = d.path().join("sizes.json");
        let s = Sizes::start(true, false, Some(cache.clone()), Default::default(), || {});
        s.want(vec![root.join("a")]);
        assert_eq!(wait(&s, &root.join("a")), Size::Exact(1500));
        // subfolders are known too
        assert_eq!(s.get(&root.join("a/b")), Size::Exact(500));
        assert_eq!(s.files(&root.join("a")), Some(2));
        // the root has stats; a folder whose total came along has none until asked
        let st = s.stats(&root.join("a")).expect("stats of a root");
        assert_eq!(st.exts.get("").copied(), Some((2, 1500)));
        assert_eq!(st.sizes[crate::search::size_bucket(1000)], 1);
        assert!(s.stats(&root.join("a/b")).is_none());
        s.want_stats(&root.join("a/b"));
        let t = Instant::now();
        while s.stats(&root.join("a/b")).is_none() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.stats(&root.join("a/b")).unwrap().sizes.iter().sum::<u64>(), 1);
        s.save();
        // a new session: an estimate until rescanned
        let s2 = Sizes::start(false, false, Some(cache), Default::default(), || {});
        assert_eq!(s2.get(&root.join("a")), Size::Estimate(1500));
        assert_eq!(label(s2.get(&root.join("a"))), "~1.5k");
    }

    #[cfg(unix)]
    #[test]
    fn links_not_followed_hardlinks_once() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("r");
        std::fs::create_dir_all(root.join("x")).unwrap();
        std::fs::write(root.join("x/f"), vec![0u8; 100]).unwrap();
        std::fs::hard_link(root.join("x/f"), root.join("x/g")).unwrap();
        std::fs::create_dir(d.path().join("big")).unwrap();
        std::fs::write(d.path().join("big/huge"), vec![0u8; 10_000]).unwrap();
        std::os::unix::fs::symlink(d.path().join("big"), root.join("x/link")).unwrap();
        let s = Sizes::start(true, false, None, Default::default(), || {});
        s.want(vec![root.join("x")]);
        assert_eq!(wait(&s, &root.join("x")), Size::Exact(100));
    }

    #[test]
    fn a_drive_counted_in_full_says_how_far_it_is() {
        let d = tempfile::tempdir().unwrap();
        let drive = d.path().join("drive");
        std::fs::create_dir_all(drive.join("a/deep")).unwrap();
        std::fs::write(drive.join("a/f"), "12345").unwrap();
        std::fs::write(drive.join("a/deep/g"), "123").unwrap();
        let pause = Arc::new(Pause::default());
        let s = Sizes::start(true, false, None, pause.clone(), || {});
        assert_eq!(s.indexing(), None);
        // (its drive held: it waits)
        let hold = pause.hold_folders([d.path()].into_iter());
        s.count_all(&drive);
        assert_eq!(s.indexing(), Some((drive.clone(), 0)));
        drop(hold);
        assert_eq!(wait(&s, &drive), Size::Exact(8));
        let t = Instant::now();
        while s.indexing().is_some() {
            assert!(t.elapsed() < Duration::from_secs(5), "done");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_folder_that_changed_while_it_is_counted_is_counted_again() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        std::fs::create_dir(&a).unwrap();
        std::fs::write(a.join("f"), "12345").unwrap();
        let s = Sizes::start(true, false, None, Default::default(), || {});
        // (its worker started and idle: starting, it would clear what is set below)
        s.want(vec![d.path().to_path_buf()]);
        let t = Instant::now();
        while s.busy() {
            assert!(t.elapsed() < Duration::from_secs(5), "idle");
            std::thread::sleep(Duration::from_millis(2));
        }
        s.state.0.lock().unwrap().nodes.clear();
        let now = dir_mtime(&std::fs::metadata(&a).unwrap());
        // as if its count were running, begun at that date
        let counting = |mtime: i64| {
            let mut st = s.state.0.lock().unwrap();
            st.scanning = Some(a.clone());
            st.scanning_mtime = Some(mtime);
        };
        counting(now);
        s.want(vec![a.clone()]);
        assert!(s.state.0.lock().unwrap().queue.is_empty(), "unchanged: that count will do");
        counting(now - 1000);
        s.want(vec![a.clone()]);
        assert_eq!(wait(&s, &a), Size::Exact(5));
    }

    #[test]
    fn invalidate_makes_estimate() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        std::fs::create_dir(&a).unwrap();
        std::fs::write(a.join("f"), "12345").unwrap();
        let s = Sizes::start(true, false, None, Default::default(), || {});
        s.want(vec![a.clone()]);
        assert_eq!(wait(&s, &a), Size::Exact(5));
        s.invalidate(&a.join("f"));
        assert_eq!(s.get(&a), Size::Estimate(5));
        s.want(vec![a.clone()]);
        assert_eq!(wait(&s, &a), Size::Exact(5));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_held_drive_does_not_keep_the_others_from_being_counted() {
        // two "drives": the temporary folder and the memory file system, if they differ
        let (a, Ok(b)) = (tempfile::tempdir().unwrap(), tempfile::tempdir_in("/dev/shm")) else { return };
        let dev = |p: &Path| dev_of(&std::fs::metadata(p).unwrap());
        let a = if dev(a.path()) == dev(b.path()) { tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR").to_string() + "/target").unwrap() } else { a };
        if dev(a.path()) == dev(b.path()) {
            return;
        }
        for (d, n) in [(&a, 10), (&b, 20)] {
            std::fs::create_dir(d.path().join("x")).unwrap();
            std::fs::write(d.path().join("x/f"), vec![0u8; n]).unwrap();
        }
        let pause = Arc::new(Pause::default());
        let s = Sizes::start(true, false, None, pause.clone(), || {});
        let hold = pause.hold_folders([a.path()].into_iter());
        s.want(vec![a.path().join("x"), b.path().join("x")]);
        assert_eq!(wait(&s, &b.path().join("x")), Size::Exact(20), "though the held one is first");
        assert!(!matches!(s.get(&a.path().join("x")), Size::Exact(_)));
        let t = Instant::now();
        while !s.paused() {
            assert!(t.elapsed() < Duration::from_secs(5), "says that it waits");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(hold);
        assert_eq!(wait(&s, &a.path().join("x")), Size::Exact(10));
        let t = Instant::now();
        while s.paused() || s.busy() {
            assert!(t.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
