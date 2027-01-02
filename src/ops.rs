//! File operations, the journal, and undo.
//!
//! Every operation becomes a [`Batch`] of [`Step`]s that record what was done. Undoing a
//! batch runs the inverse of each step in reverse order and returns the inverse batch,
//! which is what redo undoes again. Each step checks that the world still looks the way
//! the step left it (a copied file unchanged, a moved file still there, the old place
//! still free) and refuses otherwise. Deleting always goes to the trash.
//!
//! Every step is written to the journal *before* it runs, and again with its result.
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What a file looked like after a step: to see whether it changed since.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    pub mtime_ms: i64,
}

impl Stamp {
    pub fn of(p: &Path) -> Option<Stamp> {
        let m = std::fs::symlink_metadata(p).ok()?;
        if m.is_dir() {
            // folders: only that it is still a folder (contents may change, trash keeps them)
            return Some(Stamp { size: u64::MAX, mtime_ms: 0 });
        }
        let mtime_ms = m.modified().ok()?.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        Some(Stamp { size: m.len(), mtime_ms })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Step {
    /// Renamed or moved.
    Moved { from: PathBuf, to: PathBuf },
    /// Copied; `stamp` is the copy right after copying.
    Copied { from: PathBuf, to: PathBuf, stamp: Stamp },
    /// Put into the trash.
    Trashed { path: PathBuf },
    /// Taken back out of the trash.
    Restored { path: PathBuf },
    /// A new, empty folder or file.
    Created { path: PathBuf, dir: bool },
    /// An empty folder or file removed again (undo of Created).
    Removed { path: PathBuf, dir: bool },
    /// A copied file removed again because the original is still there, unchanged
    /// (undo of Copied). Redo copies it again.
    Uncopied { from: PathBuf, to: PathBuf },
    /// Deleted for good: cannot be undone.
    Deleted { path: PathBuf },
    /// A file's content replaced (a quick edit saved); the old content is in `backup`,
    /// `stamp` is the file right after writing, `before` with the old content.
    Rewrote {
        path: PathBuf,
        backup: PathBuf,
        stamp: Stamp,
        #[serde(default)]
        before: Option<Stamp>,
    },
    /// A folder packed into a zip (written, read back and checked); `stamp` is the zip
    /// right after. The folder goes to the trash in the next step.
    Packed { from: PathBuf, to: PathBuf, stamp: Stamp },
    /// Files and folders packed into a new zip (`:pack`; written, read back and checked);
    /// they stay where they are. `stamp` is the zip right after.
    Archived { from: Vec<PathBuf>, to: PathBuf, stamp: Stamp },
    /// Permissions changed (`chmod`): the bits before and after.
    Chmoded { path: PathBuf, from: u32, to: u32 },
}

impl Step {
    /// Every path this step changed something at.
    pub fn paths(&self) -> Vec<&Path> {
        match self {
            Step::Moved { from, to } | Step::Copied { from, to, .. } | Step::Uncopied { from, to } | Step::Packed { from, to, .. } => vec![from, to],
            Step::Archived { to, .. } => vec![to],
            Step::Trashed { path } | Step::Restored { path } | Step::Created { path, .. } | Step::Removed { path, .. } | Step::Deleted { path } | Step::Rewrote { path, .. } | Step::Chmoded { path, .. } => vec![path],
        }
    }

    /// Where these steps took what they moved: from where it was before the first of them to
    /// where it is after the last (a name may go through others on the way).
    pub fn moves(steps: &[Step]) -> Vec<(PathBuf, PathBuf)> {
        let mut out: Vec<(PathBuf, PathBuf)> = Vec::new();
        // (where it is now → which of `out`)
        let mut at: std::collections::HashMap<PathBuf, usize> = std::collections::HashMap::new();
        for s in steps {
            let Step::Moved { from, to } = s else { continue };
            let i = at.remove(from).unwrap_or_else(|| {
                out.push((from.clone(), to.clone()));
                out.len() - 1
            });
            out[i].1 = to.clone();
            at.insert(to.clone(), i);
        }
        out.retain(|(a, b)| a != b);
        out
    }

    /// The path this step leaves behind (to focus or flash it), if any.
    pub fn result(&self) -> Option<&Path> {
        match self {
            Step::Moved { to, .. } | Step::Copied { to, .. } | Step::Packed { to, .. } | Step::Archived { to, .. } => Some(to),
            Step::Restored { path } | Step::Created { path, .. } | Step::Rewrote { path, .. } | Step::Chmoded { path, .. } => Some(path),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Batch {
    pub label: String,
    pub steps: Vec<Step>,
    /// Unix seconds.
    pub time: i64,
    /// Something to say with the result (what an unpacking left out).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Moved out of this collection (with M while it was shown): its rows leave with the
    /// files, and come back on undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<PathBuf>,
    /// To be trashed, but no longer there: skipped.
    #[serde(skip)]
    pub missing: Vec<PathBuf>,
    /// Done in an earlier session: its undo asks first.
    #[serde(skip)]
    pub earlier: bool,
}

impl Batch {
    pub fn new(label: impl Into<String>) -> Batch {
        Batch { label: label.into(), steps: Vec::new(), time: now_secs(), note: None, collection: None, missing: Vec::new(), earlier: false }
    }
    pub fn undoable(&self) -> bool {
        !self.steps.is_empty() && !self.steps.iter().any(|s| matches!(s, Step::Deleted { .. }))
    }
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// One item of a sync: copied from one side to its place on the other, both as they
/// were when compared (`to_was` None: nothing there).
#[derive(Clone, Debug)]
pub struct SyncCopy {
    pub from: PathBuf,
    pub to: PathBuf,
    pub from_was: Stamp,
    pub to_was: Option<Stamp>,
}

/// One move of a sync: an item that moved, moved on one side to where the other side has
/// it (folders made as needed). `from_was`: as compared, when known.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncMove {
    pub from: PathBuf,
    pub to: PathBuf,
    pub from_was: Option<Stamp>,
}

/// What to do when a target name exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    /// Left out, whole (nothing was there when it was asked for).
    Skip,
    /// Folders are merged, what is the same stays; a file that differs is replaced, the
    /// old one goes to the trash.
    Overwrite,
    /// Folders are merged, what is the same stays; a file that differs goes beside the one
    /// there: "name (2).ext".
    KeepBoth,
}

/// What a copy does with names the target's file system can't hold (FAT, exFAT: no
/// `: ? * " < > | \`, no control characters, no trailing dot or space).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Names {
    /// Nothing is copied; the names are reported ([`Event::Done`]'s `names`) to ask.
    #[default]
    Refuse,
    /// Those items are left out (a copy only: a move would trash them uncopied).
    Skip,
    /// Copied with each character it can't hold as `_` (a copy only: a move checks that
    /// the copy matches before the original goes, and undo would bring the new names back).
    Replace,
}

#[derive(Clone, Debug)]
pub enum Request {
    /// `under`: the items keep their folders from there on (`under/a/b/x.txt` goes to
    /// `dest/a/b/x.txt`, the folders made as needed); None: all straight into `dest`.
    Copy { sources: Vec<PathBuf>, dest: PathBuf, conflict: Conflict, names: Names, under: Option<PathBuf> },
    Move { sources: Vec<PathBuf>, dest: PathBuf, conflict: Conflict, names: Names, under: Option<PathBuf> },
    Trash { paths: Vec<PathBuf> },
    /// `files`: how many are in them, as far as known (0: not), for the progress.
    Delete { paths: Vec<PathBuf>, files: u64 },
    Rename { pairs: Vec<(PathBuf, PathBuf)> },
    Create { path: PathBuf, dir: bool },
    /// A new folder (an existing one: as it is), the items moved into it: one batch, one
    /// undo.
    Group { dir: PathBuf, sources: Vec<PathBuf> },
    /// A copy of one item under another name (beside it, or anywhere).
    Duplicate { source: PathBuf, target: PathBuf },
    /// Replace a file's content (a quick edit saved). `expect`: the file as it was when
    /// loaded; anything else on disk now and nothing is written.
    Write { path: PathBuf, content: Vec<u8>, expect: Stamp },
    /// Each folder into a zip beside it, checked; then, unless `keep`, the folder to the
    /// trash (`:zip_each`).
    Zip { folders: Vec<PathBuf>, keep: bool },
    /// Files and folders into one new zip `to`, checked; then, unless `keep`, they go to
    /// the trash (`:zip`).
    Pack { sources: Vec<PathBuf>, to: PathBuf, keep: bool },
    /// Unpack each archive beside it (one item at its top as it is, several into a
    /// folder named after it); then trash the archive unless `keep` (`:extract`; else
    /// `:unzip`).
    Unzip { archives: Vec<PathBuf>, keep: bool },
    /// Two folders synchronized: each item copied to its place on the other side, what's
    /// there first to the trash. Each as compared: anything changed since, and it stops.
    Sync { copies: Vec<SyncCopy>, moves: Vec<SyncMove> },
    /// Permissions changed as `chmod` takes them (`644`, `+x`, `g-w`), on each item, and
    /// with `recursive` on everything inside folders. Links are left alone.
    Chmod { paths: Vec<PathBuf>, spec: String, recursive: bool },
    Undo(Batch),
    Redo(Batch),
}

impl Request {
    /// The paths this request reads or changes, for telling whether two requests can
    /// run side by side: sources, and what they become (`dest/<name>`, not all of
    /// `dest`). `None`: anything (undo and redo).
    pub fn touches(&self) -> Option<Vec<PathBuf>> {
        let into = |sources: &[PathBuf], dest: &Path, under: Option<&Path>| {
            let mut v = sources.to_vec();
            v.extend(sources.iter().filter_map(|s| Some(folder_for(s, dest, under).join(s.file_name()?))));
            v
        };
        Some(match self {
            Request::Copy { sources, dest, under, .. } | Request::Move { sources, dest, under, .. } => into(sources, dest, under.as_deref()),
            Request::Trash { paths } | Request::Delete { paths, .. } | Request::Chmod { paths, .. } => paths.clone(),
            Request::Rename { pairs } => pairs.iter().flat_map(|(a, b)| [a.clone(), b.clone()]).collect(),
            Request::Create { path, .. } | Request::Write { path, .. } => vec![path.clone()],
            Request::Group { dir, sources } => [dir.clone()].into_iter().chain(into(sources, dir, None)).collect(),
            Request::Duplicate { source, target } => vec![source.clone(), target.clone()],
            Request::Sync { copies, moves } => copies.iter().map(|c| (&c.from, &c.to)).chain(moves.iter().map(|m| (&m.from, &m.to))).flat_map(|(a, b)| [a.clone(), b.clone()]).collect(),
            Request::Pack { sources, to, .. } => sources.iter().cloned().chain([to.clone()]).collect(),
            Request::Zip { folders, .. } => folders.iter().flat_map(|f| [f.clone(), f.with_file_name(format!("{}.zip", f.file_name().unwrap_or_default().to_string_lossy()))]).collect(),
            Request::Unzip { archives, .. } => archives.iter().flat_map(|a| [a.clone(), a.with_file_name(crate::archive::unpacked_name(a))]).collect(),
            Request::Undo(_) | Request::Redo(_) => return None,
        })
    }

    /// What only goes to the trash or comes back from it (undo and redo of that too):
    /// background reading of those drives waits meanwhile.
    fn trashes(&self) -> Vec<&PathBuf> {
        match self {
            Request::Trash { paths } => paths.iter().collect(),
            Request::Undo(b) | Request::Redo(b) => {
                let all: Option<Vec<&PathBuf>> = b.steps.iter().map(|s| if let Step::Trashed { path } | Step::Restored { path } = s { Some(path) } else { None }).collect();
                all.unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    /// Done in an instant whatever the size: making something, renaming, moving on the
    /// same file system (a rename too). A move to another drive is a copy: not quick.
    pub fn quick(&self) -> bool {
        match self {
            Request::Create { .. } | Request::Rename { .. } => true,
            Request::Chmod { recursive, .. } => !recursive,
            // (merged into folders there: file by file)
            Request::Move { sources, dest, conflict, .. } => *conflict == Conflict::Skip && sources.iter().all(|s| same_device(s, dest)),
            // (the folder is new: beside them, on their drive if they're on the one shown)
            Request::Group { dir, sources } => dir.parent().is_some_and(|p| sources.iter().all(|s| same_device(s, p))),
            _ => false,
        }
    }

    /// The items that must be there for it (trashing skips those that aren't).
    fn sources(&self) -> Vec<&PathBuf> {
        match self {
            Request::Copy { sources, .. } | Request::Move { sources, .. } | Request::Group { sources, .. } => sources.iter().collect(),
            Request::Delete { paths, .. } | Request::Chmod { paths, .. } => paths.iter().collect(),
            Request::Rename { pairs } => pairs.iter().map(|(a, _)| a).collect(),
            _ => vec![],
        }
    }

    /// The items it is about, for the word that names them.
    pub fn items(&self) -> Vec<PathBuf> {
        match self {
            Request::Trash { paths } => paths.clone(),
            Request::Pack { sources, .. } => sources.clone(),
            Request::Duplicate { source, .. } => vec![source.clone()],
            _ => self.sources().into_iter().cloned().collect(),
        }
    }

    /// What its items are, from the disk (a worker asks; what is gone doesn't count).
    fn kinds(&self) -> Kinds {
        Kinds::of(self.items().iter().filter_map(|p| match std::fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() => Some(Some(true)),
            Ok(m) if m.is_file() => Some(Some(false)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !in_archive(p) => None,
            _ => Some(None),
        }))
    }

    pub fn label(&self) -> String {
        self.label_as(Kinds::Mixed)
    }

    /// Its name, with what its items are: "Copy 3 folders".
    pub fn label_as(&self, kinds: Kinds) -> String {
        let n = |v: usize| kinds.count(v);
        match self {
            Request::Copy { sources, .. } => format!("Copy {}", n(sources.len())),
            Request::Duplicate { .. } => format!("Duplicate {}", n(1)),
            Request::Move { sources, .. } => format!("Move {}", n(sources.len())),
            Request::Trash { paths } => format!("Trash {}", n(paths.len())),
            Request::Delete { paths, .. } => format!("Delete {}", n(paths.len())),
            Request::Rename { pairs } => format!("Rename {}", n(pairs.len())),
            Request::Create { path, dir } => {
                format!("New {} {}", if *dir { "folder" } else { "file" }, path.file_name().unwrap_or_default().to_string_lossy())
            }
            Request::Write { path, .. } if path.extension().is_some_and(|x| x == crate::collection::EXT) => "Change the collection".into(),
            Request::Write { path, .. } => format!("Save {}", path.file_name().unwrap_or_default().to_string_lossy()),
            Request::Group { dir, sources } => format!("Group {} into {}", n(sources.len()), dir.file_name().unwrap_or_default().to_string_lossy()),
            Request::Pack { sources, to, .. } => format!("Zip {} into {}", if sources.len() == 1 { sources[0].file_name().unwrap_or_default().to_string_lossy().into_owned() } else { n(sources.len()) }, to.file_name().unwrap_or_default().to_string_lossy()),
            Request::Zip { folders, .. } if folders.len() == 1 => format!("Zip {}", folders[0].file_name().unwrap_or_default().to_string_lossy()),
            Request::Zip { folders, .. } => format!("Zip each of {}", Kinds::Folders.count(folders.len())),
            Request::Unzip { archives, keep } => {
                let verb = if *keep { "Extract" } else { "Unzip" };
                match archives.as_slice() {
                    [one] => format!("{verb} {}", one.file_name().unwrap_or_default().to_string_lossy()),
                    many => format!("{verb} {} archives", many.len()),
                }
            }
            Request::Sync { copies, moves } => format!("Sync {}", n(copies.len() + moves.len())),
            Request::Chmod { paths, spec, recursive } => format!("chmod {}{spec}: {}", if *recursive { "-R " } else { "" }, n(paths.len())),
            Request::Undo(b) => format!("Undo: {}", b.label),
            Request::Redo(b) => format!("Redo: {}", b.label),
        }
    }
}

/// What a number of items are, for the words that name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kinds {
    Files,
    Folders,
    /// Both, or links, or not known.
    Mixed,
}

impl Kinds {
    /// Of items that are folders (true), files (false), or something else (None).
    pub fn of(items: impl IntoIterator<Item = Option<bool>>) -> Kinds {
        let mut items = items.into_iter();
        let Some(Some(first)) = items.next() else { return Kinds::Mixed };
        match items.all(|i| i == Some(first)) {
            true if first => Kinds::Folders,
            true => Kinds::Files,
            false => Kinds::Mixed,
        }
    }

    /// "1 file", "3 folders", "3 items".
    pub fn count(self, n: usize) -> String {
        let word = match self {
            Kinds::Files => "file",
            Kinds::Folders => "folder",
            Kinds::Mixed => "item",
        };
        format!("{n} {word}{}", if n == 1 { "" } else { "s" })
    }
}

/// Whether two labels name the same operation (the word for its items may differ: it is
/// looked up as the operation starts).
pub fn same_op(a: &str, b: &str) -> bool {
    a.split(' ').take(2).eq(b.split(' ').take(2))
}

/// The trash, behind a trait so tests never touch the user's real trash.
pub trait TrashBin: Send + Sync {
    /// A batch starts: what was read of the trash before may be out of date.
    fn start(&self) {}
    /// It is over: nothing stays open in the trash (its drive couldn't be ejected).
    fn end(&self) {}
    fn trash(&self, p: &Path) -> Result<()>;
    /// These are restored later on: found now, before something else that was at the same
    /// place goes to the trash too (it would be the latest).
    fn remember(&self, _originals: &[&Path]) {}
    /// Take the item that came from `original` back out: the one remembered, else the most
    /// recently trashed.
    fn restore(&self, original: &Path) -> Result<()>;
}

#[derive(Default)]
pub struct SystemTrash {
    /// The trash as listed for the running batch, by where the items came from. Listing
    /// reads a file for every item in every trash: once for a batch, not once for each
    /// item restored. Listed again after something was trashed.
    #[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
    listed: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, Vec<trash::TrashItem>>>>,
    /// What [`TrashBin::remember`] found.
    #[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
    kept: std::sync::Mutex<std::collections::HashMap<PathBuf, InTrash>>,
    /// Folders of their own for big jobs on exFAT and FAT drives.
    #[cfg(target_os = "linux")]
    pub(crate) jobs: std::sync::Mutex<crate::job_trash::Jobs>,
    /// Where the items are that went to the trash.
    #[cfg(target_os = "macos")]
    log: std::sync::Mutex<crate::mac_trash::Log>,
}

/// Where an item is in the system trash.
#[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
enum InTrash {
    Standard(trash::TrashItem),
    #[cfg(target_os = "linux")]
    Job(crate::job_trash::Kept),
}

#[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
impl SystemTrash {
    /// The latest that came from `original`.
    fn find(&self, original: &Path) -> Result<Option<InTrash>> {
        let mut listed = self.listed.lock().unwrap();
        if listed.is_none() {
            let mut by_path: std::collections::HashMap<PathBuf, Vec<trash::TrashItem>> = Default::default();
            for i in trash::os_limited::list().map_err(|e| anyhow!("trash: {e}"))? {
                by_path.entry(i.original_path()).or_default().push(i);
            }
            *listed = Some(by_path);
        }
        let items = listed.as_mut().and_then(|l| l.get_mut(original));
        // in a big job's folder: that one, unless a later one went to the standard trash
        #[cfg(target_os = "linux")]
        {
            let later = items.as_ref().and_then(|v| v.iter().map(|i| i.time_deleted).max());
            if let Some(kept) = self.jobs.lock().unwrap().find(original).filter(|k| later.is_none_or(|t| k.time >= t)) {
                return Ok(Some(InTrash::Job(kept)));
            }
        }
        // (taken off the list: it is about to be restored)
        Ok(items.and_then(|v| {
            let latest = (0..v.len()).max_by_key(|&i| v[i].time_deleted)?;
            Some(InTrash::Standard(v.remove(latest)))
        }))
    }
}

#[cfg(target_os = "macos")]
impl TrashBin for SystemTrash {
    fn start(&self) {
        self.log.lock().unwrap().start();
    }

    fn trash(&self, p: &Path) -> Result<()> {
        if let Some(at) = crate::mac_trash::to_trash(p)? {
            // (it is in the trash, noted in the file or not: undo works until lazyfile quits)
            let _ = self.log.lock().unwrap().add(p, at);
        }
        Ok(())
    }

    fn remember(&self, originals: &[&Path]) {
        self.log.lock().unwrap().remember(originals);
    }

    fn restore(&self, original: &Path) -> Result<()> {
        self.log.lock().unwrap().restore(original, crate::mac_trash::put_back)
    }
}

#[cfg(not(target_os = "macos"))]
impl TrashBin for SystemTrash {
    #[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
    fn start(&self) {
        *self.listed.lock().unwrap() = None;
        self.kept.lock().unwrap().clear();
        #[cfg(target_os = "linux")]
        {
            *self.jobs.lock().unwrap() = Default::default();
        }
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
    fn end(&self) {
        self.start();
    }

    fn trash(&self, p: &Path) -> Result<()> {
        #[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
        {
            *self.listed.lock().unwrap() = None;
        }
        #[cfg(target_os = "linux")]
        if self.jobs.lock().unwrap().trash(p)? {
            return Ok(());
        }
        trash::delete(p).map_err(|e| match &e {
            // the OS's words, not the debug form
            #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
            trash::Error::FileSystem { source, .. } => anyhow!("can't move it to the trash: {source}"),
            #[cfg(windows)]
            trash::Error::Os { description, .. } if crate::drives::may_lack_trash(p) => {
                anyhow!("can't move it to the Recycle Bin: {description} (sticks often have none; Shift+Del deletes for good)")
            }
            trash::Error::Os { description, .. } | trash::Error::Unknown { description } => {
                anyhow!("can't move it to the trash: {description}")
            }
            _ => anyhow!("trash: {e}"),
        })
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
    fn remember(&self, originals: &[&Path]) {
        let mut kept = self.kept.lock().unwrap();
        for p in originals {
            // (not found: said when it is to be restored)
            if !kept.contains_key(*p)
                && let Ok(Some(found)) = self.find(p)
            {
                kept.insert(p.to_path_buf(), found);
            }
        }
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
    fn restore(&self, original: &Path) -> Result<()> {
        let kept = self.kept.lock().unwrap().remove(original);
        let found = match kept {
            Some(k) => Some(k),
            None => self.find(original)?,
        };
        match found.ok_or_else(|| anyhow!("{} is no longer in the trash", original.display()))? {
            #[cfg(target_os = "linux")]
            InTrash::Job(kept) => self.jobs.lock().unwrap().restore(&kept, original),
            InTrash::Standard(item) => trash::os_limited::restore_all([item]).map_err(|e| anyhow!("restore: {e}")),
        }
    }

    #[cfg(not(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))))]
    fn restore(&self, original: &Path) -> Result<()> {
        bail!("restoring from the trash isn't supported here: put back {} by hand", original.display())
    }
}

/// A trash in a plain folder (tests).
#[cfg_attr(not(test), allow(dead_code))]
pub struct FolderTrash {
    pub dir: PathBuf,
    items: std::sync::Mutex<Vec<(PathBuf, PathBuf)>>,
    kept: std::sync::Mutex<Vec<(PathBuf, PathBuf)>>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl FolderTrash {
    pub fn new(dir: PathBuf) -> FolderTrash {
        std::fs::create_dir_all(&dir).ok();
        FolderTrash { dir, items: Default::default(), kept: Default::default() }
    }
}

/// A rename, or for a file on another disk a copy with its date and the original removed.
#[cfg_attr(not(test), allow(dead_code))]
fn move_across(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices && from.is_file() => {
            let date = std::fs::metadata(from)?.modified()?;
            std::fs::copy(from, to)?;
            std::fs::File::options().write(true).open(to)?.set_modified(date)?;
            Ok(std::fs::remove_file(from)?)
        }
        r => Ok(r?),
    }
}

impl TrashBin for FolderTrash {
    fn start(&self) {
        self.kept.lock().unwrap().clear();
    }
    fn remember(&self, originals: &[&Path]) {
        let items = self.items.lock().unwrap();
        *self.kept.lock().unwrap() = originals.iter().filter_map(|p| items.iter().rfind(|(o, _)| o == p).cloned()).collect();
    }
    fn trash(&self, p: &Path) -> Result<()> {
        let mut items = self.items.lock().unwrap();
        // (a number never used: restored items leave gaps)
        let slot = (items.len()..).map(|n| self.dir.join(n.to_string())).find(|s| !exists(s)).expect("endless");
        move_across(p, &slot)?;
        items.push((p.to_path_buf(), slot));
        Ok(())
    }
    fn restore(&self, original: &Path) -> Result<()> {
        let mut items = self.items.lock().unwrap();
        let mut kept = self.kept.lock().unwrap();
        let known = kept.iter().position(|(o, _)| o == original).map(|i| kept.remove(i));
        let i = items.iter().rposition(|i| known.as_ref().map_or(i.0 == original, |k| i == k)).ok_or_else(|| anyhow!("not in trash"))?;
        let (o, slot) = items.remove(i);
        move_across(&slot, &o)?;
        Ok(())
    }
}

/// Progress of a running operation.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub label: String,
    pub done: u64,
    pub total: u64,
    pub current: String,
    /// Inside `current` (a folder), the file being copied now, from there on (empty:
    /// none yet, or not a folder). A folder's items are copied by name, depth first, so
    /// what sorts before it is done (`Path`'s order) and what sorts after waits.
    pub within: PathBuf,
    /// `done` and `total` are bytes (else items).
    pub bytes: bool,
    /// `total` is an estimate (from a drive's index) until all of it has been read.
    pub about: bool,
    /// The large file being copied now: bytes done, its size (0: none, or a small one).
    pub file: (u64, u64),
    /// Where the items go (copies and moves): they show up there one by one.
    pub dest: Option<PathBuf>,
}

/// The journal: one JSON line per event, appended.
pub struct Journal {
    path: Option<PathBuf>,
}

impl Journal {
    pub fn at(path: Option<PathBuf>) -> Journal {
        if let Some(d) = path.as_ref().and_then(|p| p.parent()) {
            let _ = std::fs::create_dir_all(d);
        }
        Journal { path }
    }

    pub fn default_path() -> Option<PathBuf> {
        dirs::state_dir().or_else(dirs::data_local_dir).map(|d| d.join("lazyfile").join("journal.jsonl"))
    }

    /// A new file for saved content (old content kept for undo, new content staged),
    /// beside the journal.
    pub fn backup_path(&self, of: &Path, what: &str) -> PathBuf {
        let dir = self.path.as_ref().and_then(|p| p.parent()).map(|d| d.join("saved")).unwrap_or_else(|| std::env::temp_dir().join("lazyfile-saved"));
        let _ = std::fs::create_dir_all(&dir);
        let name = of.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        dir.join(format!("{nanos}-{what}-{name}"))
    }

    /// Remove saved contents older than `days` (undoing a save that old then fails).
    pub fn prune_saved(&self, days: u64) {
        let Some(dir) = self.path.as_ref().and_then(|p| p.parent()).map(|d| d.join("saved")) else { return };
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let max = Duration::from_secs(days * 24 * 3600);
        for e in rd.flatten() {
            if e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age > max) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    fn write(&self, event: &str, label: &str, detail: &serde_json::Value) {
        let Some(p) = &self.path else { return };
        let line = serde_json::json!({ "t": now_secs(), "event": event, "op": label, "detail": detail });
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub struct Ctx<'a> {
    pub trash: &'a dyn TrashBin,
    pub journal: &'a Journal,
    pub cancel: &'a AtomicBool,
    pub progress: &'a mut dyn FnMut(&Progress),
}

/// Run a request. Returns the batch of what was done, and the first error (the batch
/// then holds the steps done before it: they can still be undone).
pub fn run(req: Request, ctx: &mut Ctx) -> (Batch, Option<String>) {
    let mut batch = Batch::new(req.label());
    // the lists may show what isn't there any more (from a drive's index): found out before
    // anything is journaled or done
    batch.missing = req.sources().into_iter().filter(|p| !in_archive(p) && is_gone(p)).cloned().collect();
    match batch.missing.as_slice() {
        [] => {}
        [one] => return (batch.clone(), Some(format!("{} is no longer there: nothing was done", one.display()))),
        all => return (batch.clone(), Some(format!("{} items are no longer there: nothing was done", all.len()))),
    }
    let label = req.label_as(req.kinds());
    batch.label = label.clone();
    ctx.trash.start();
    ctx.journal.write("start", &label, &serde_json::Value::Null);
    SKIPPED.with(|n| n.set(0));
    SAME.with(|n| n.set(0));
    BAD_NAMES.with(|b| b.borrow_mut().clear());
    GUESS.with(|g| *g.borrow_mut() = None);
    let names = match &req {
        Request::Copy { names, .. } | Request::Move { names, .. } => *names,
        _ => Names::Refuse,
    };
    NAMES.with(|n| n.set((names, 0)));
    let moving = matches!(req, Request::Move { .. });
    let res = match req {
        Request::Copy { sources, dest, conflict, under, .. } => transfer(&sources, &dest, conflict, false, under.as_deref(), &mut batch, ctx),
        Request::Duplicate { source, target } => duplicate(&source, &target, &mut batch, ctx),
        Request::Move { sources, dest, conflict, under, .. } => transfer(&sources, &dest, conflict, true, under.as_deref(), &mut batch, ctx),
        // (an item inside another of them went with it)
        Request::Trash { paths } => trash_all(&paths, &mut batch, ctx),
        Request::Delete { paths, files } => delete_all(&paths, files, &mut batch, ctx),
        Request::Rename { pairs } => rename_all(&pairs, &mut batch, ctx),
        // a folder: the missing folders on the way made too, the outermost first (one batch:
        // undone together, the innermost first)
        Request::Create { path, dir: true } => {
            let mut missing: Vec<PathBuf> = path.ancestors().take_while(|p| !exists(p)).map(Path::to_path_buf).collect();
            missing.reverse();
            if missing.is_empty() {
                Err(anyhow!("{} exists", path.display()))
            } else {
                missing.into_iter().try_for_each(|p| do_step(Planned::Create(p, true), &mut batch, ctx))
            }
        }
        Request::Create { path, dir } => do_step(Planned::Create(path, dir), &mut batch, ctx),
        // the folder (and those missing on the way), then the moves into it
        Request::Group { dir, sources } => {
            let mut missing: Vec<PathBuf> = dir.ancestors().take_while(|p| !exists(p)).map(Path::to_path_buf).collect();
            missing.reverse();
            missing
                .into_iter()
                .try_for_each(|p| do_step(Planned::Create(p, true), &mut batch, ctx))
                .and_then(|()| transfer(&sources, &dir, Conflict::Skip, true, None, &mut batch, ctx))
        }
        Request::Write { path, content, expect } => {
            // the new content goes to a file first: the journal and the step name files only
            let staged = ctx.journal.backup_path(&path, "new");
            let res = match std::fs::write(&staged, &content) {
                Ok(()) => do_step(Planned::Rewrite { path, source: staged.clone(), expect }, &mut batch, ctx),
                Err(e) => Err(anyhow!("can't stage the new content: {e}")),
            };
            // written (or not): the staged copy isn't needed; undo keeps the old content
            let _ = std::fs::remove_file(&staged);
            res
        }
        Request::Zip { folders, keep } => zip_all(&folders, keep, &mut batch, ctx),
        Request::Pack { sources, to, keep } => pack_all(&sources, &to, keep, &mut batch, ctx),
        Request::Unzip { archives, keep } => unzip_all(&archives, keep, &mut batch, ctx),
        Request::Sync { copies, moves } => sync_all(&copies, &moves, &mut batch, ctx),
        Request::Chmod { paths, spec, recursive } => match crate::modes::parse(&spec) {
            Ok(spec) => paths.iter().try_for_each(|p| chmod_tree(p, &spec, recursive, &mut batch, ctx)),
            Err(e) => Err(anyhow!(e)),
        },
        Request::Undo(b) | Request::Redo(b) => {
            batch.label = b.label.clone();
            batch.collection = b.collection.clone();
            invert(&b, &mut batch, ctx)
        }
    };
    ctx.trash.end();
    let written = crate::settle::finish();
    let res = res.and_then(|()| written.map_err(|e| anyhow!("not everything could be written to the drive ({e}): check what was copied{}", if moving { "; the originals are in the trash" } else { "" })));
    let skipped = SKIPPED.with(|n| n.get());
    if skipped > 0 {
        let s = if skipped == 1 { "" } else { "s" };
        batch.note = Some(format!("{skipped} link{s} or special file{s} inside not unpacked"));
    }
    let (rule, changed) = NAMES.with(|n| n.replace((Names::Refuse, 0)));
    if changed > 0 {
        let s = if changed == 1 { "" } else { "s" };
        batch.note = Some(match rule {
            Names::Skip => format!("{changed} item{s} the drive can't name left out"),
            _ => format!("{changed} name{s} the drive can't hold copied with _"),
        });
    }
    let same = SAME.with(|n| n.get());
    if same > 0 && batch.note.is_none() {
        batch.note = Some(format!("{same} {} there already{}", if same == 1 { "was" } else { "were" }, if moving { ", the originals are in the trash" } else { "" }));
    }
    let err = res.err().map(|e| format!("{e:#}"));
    ctx.journal.write(if err.is_some() { "failed" } else { "done" }, &label, &serde_json::json!({ "error": err }));
    (batch, err)
}

/// One planned change, before it runs.
#[derive(Debug, Clone, Serialize)]
enum Planned {
    Copy(PathBuf, PathBuf),
    Move(PathBuf, PathBuf),
    Trash(PathBuf),
    Delete(PathBuf),
    Restore(PathBuf),
    Create(PathBuf, bool),
    Remove(PathBuf, bool),
    Uncopy(PathBuf, PathBuf),
    /// Put `source`'s content into `path`, which must still be as `expect` says.
    Rewrite { path: PathBuf, source: PathBuf, expect: Stamp },
    /// Pack a folder into a zip.
    Pack(PathBuf, PathBuf),
    /// Pack files and folders into a new zip (they stay).
    PackAll(Vec<PathBuf>, PathBuf),
    /// Unpack an item of an archive (a path through it, or the archive itself: all of
    /// it) to a new path.
    Extract(PathBuf, PathBuf),
    /// Permissions `from` → `to`; the item must still have `from`.
    Chmod { path: PathBuf, from: u32, to: u32 },
}

thread_local! {
    /// Files an undo or redo gave back content they had: their stamp with it then, and since.
    static AGAIN: std::cell::RefCell<Vec<(PathBuf, Stamp, Stamp)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The stamp of a file with the content it had at `then`, if undoing brought that back since.
fn stamp_since(path: &Path, then: Stamp) -> Stamp {
    AGAIN.with(|a| (a.borrow().iter()).filter(|x| x.0 == path).fold(then, |s, (_, was, new)| if *was == s { *new } else { s }))
}

fn do_step(p: Planned, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    if ctx.cancel.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    let detail = serde_json::to_value(&p).unwrap_or_default();
    ctx.journal.write("step", &batch.label, &detail);
    crate::settle::step(match &p {
        Planned::Copy(_, to) | Planned::Move(_, to) | Planned::Extract(_, to) => Some(to),
        _ => None,
    });
    let step = match p {
        Planned::Copy(from, to) => {
            // (where in it the copy is, for the marks: relative to this item)
            COPYING.with(|c| *c.borrow_mut() = MERGING.with(|m| m.borrow().clone()).unwrap_or_else(|| from.clone()));
            if let Err(e) = copy_any(&from, &to, ctx) {
                // a folder stopped (or failed) part way: what's copied whole stays (hours
                // of copying aren't thrown away; the file being written went), as a step
                // of its own, so undo removes it; and the message says how much it is
                let folder = std::fs::symlink_metadata(&to).is_ok_and(|m| m.is_dir());
                if let Some(stamp) = Stamp::of(&to).filter(|_| folder) {
                    let mut got = Vec::new();
                    walk_items(&to, &mut got, &mut |_| true);
                    let files = got.iter().filter(|i| !i.2).count();
                    let bytes: u64 = got.iter().map(|i| i.1).sum();
                    let step = Step::Copied { from: from.clone(), to: to.clone(), stamp };
                    ctx.journal.write("ok", &batch.label, &serde_json::to_value(&step).unwrap_or_default());
                    batch.steps.push(step);
                    let why = if ctx.cancel.load(Ordering::Relaxed) { "Stopped".to_string() } else { format!("{e:#}") };
                    let s = if files == 1 { "" } else { "s" };
                    bail!("{why}: {files} file{s} ({}) copied so far are in {}{PARTIAL}", crate::listing::human_size(bytes), crate::ui::tilde(&to));
                }
                // (a file: nothing half-written stays)
                return Err(e);
            }
            let stamp = Stamp::of(&to).ok_or_else(|| anyhow!("copy of {} vanished", from.display()))?;
            Step::Copied { from, to, stamp }
        }
        Planned::Move(from, to) => {
            move_any(&from, &to, ctx)?;
            Step::Moved { from, to }
        }
        Planned::Trash(path) => {
            ctx.trash.trash(&path).with_context(|| path.display().to_string())?;
            Step::Trashed { path }
        }
        Planned::Delete(path) => {
            let before = PROGRESS.with(|p| p.borrow().done);
            if let Err(e) = crate::remove::remove(&path, &mut |_| gone_one(ctx)) {
                let files = PROGRESS.with(|p| p.borrow().done) - before;
                if files > 0 {
                    ctx.journal.write("partly", &batch.label, &serde_json::json!({ "path": path, "files_gone": files }));
                }
                return Err(e.context(path.display().to_string()));
            }
            Step::Deleted { path }
        }
        Planned::Restore(path) => {
            if exists(&path) {
                bail!("{} exists again: not restoring over it", path.display());
            }
            ctx.trash.restore(&path)?;
            Step::Restored { path }
        }
        Planned::Create(path, dir) => {
            if exists(&path) {
                bail!("{} exists", path.display());
            }
            if dir {
                std::fs::create_dir(&path)?;
            } else {
                std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
            }
            Step::Created { path, dir }
        }
        Planned::Uncopy(from, to) => {
            std::fs::remove_file(&to)?;
            Step::Uncopied { from, to }
        }
        Planned::Rewrite { path, source, expect } => {
            if Stamp::of(&path) != Some(expect) {
                bail!("{} changed on disk since it was opened: not saving over it", path.display());
            }
            // the old content first, then the new one written beside it and renamed over
            let backup = ctx.journal.backup_path(&path, "old");
            std::fs::copy(&path, &backup).with_context(|| format!("backup of {}", path.display()))?;
            replace_content(&path, &source)?;
            let stamp = Stamp::of(&path).ok_or_else(|| anyhow!("{} vanished", path.display()))?;
            Step::Rewrote { path, backup, stamp, before: Some(expect) }
        }
        Planned::Pack(from, to) => {
            if exists(&to) {
                bail!("{} exists", to.display());
            }
            let part = to.with_file_name(format!("{}.part", to.file_name().unwrap_or_default().to_string_lossy()));
            if exists(&part) {
                bail!("{} is there (left from an earlier try?): remove it first", part.display());
            }
            let cancel: &AtomicBool = ctx.cancel;
            let packed = crate::pack::zip_items(std::slice::from_ref(&from), &part, cancel, &mut |n| report(ctx, n, false), &mut |p| packing(std::slice::from_ref(&from), p))?;
            if let Err(e) = crate::pack::check(&part, &packed, cancel, &mut |n| report(ctx, n, false)) {
                let _ = std::fs::remove_file(&part);
                return Err(e.context(format!("checking the zip of {}: the folder stays", from.display())));
            }
            if exists(&to) {
                let _ = std::fs::remove_file(&part);
                bail!("{} appeared meanwhile", to.display());
            }
            std::fs::rename(&part, &to)?;
            let stamp = Stamp::of(&to).ok_or_else(|| anyhow!("{} vanished", to.display()))?;
            Step::Packed { from, to, stamp }
        }
        Planned::PackAll(from, to) => {
            let part = to.with_file_name(format!("{}.part", to.file_name().unwrap_or_default().to_string_lossy()));
            if exists(&to) {
                bail!("{} exists", to.display());
            }
            if exists(&part) {
                bail!("{} is there (left from an earlier try?): remove it first", part.display());
            }
            let cancel: &AtomicBool = ctx.cancel;
            let packed = crate::pack::zip_items(&from, &part, cancel, &mut |n| report(ctx, n, false), &mut |p| packing(&from, p))?;
            if let Err(e) = crate::pack::check(&part, &packed, cancel, &mut |n| report(ctx, n, false)) {
                let _ = std::fs::remove_file(&part);
                return Err(e.context(format!("checking {}", to.display())));
            }
            if exists(&to) {
                let _ = std::fs::remove_file(&part);
                bail!("{} appeared meanwhile", to.display());
            }
            std::fs::rename(&part, &to)?;
            let stamp = Stamp::of(&to).ok_or_else(|| anyhow!("{} vanished", to.display()))?;
            Step::Archived { from, to, stamp }
        }
        Planned::Extract(from, to) => {
            let (archive, inner) = crate::archive::split(&from).ok_or_else(|| anyhow!("{} isn't in an archive", from.display()))?;
            let cancel: &AtomicBool = ctx.cancel;
            let left = crate::archive::extract(&archive, &inner, &to, cancel, &mut |n| report(ctx, n, false)).map_err(|e| anyhow!("{}: {e}", from.display()))?;
            SKIPPED.with(|n| n.set(n.get() + left.skipped));
            let stamp = Stamp::of(&to).ok_or_else(|| anyhow!("{} vanished", to.display()))?;
            // undone like a copy whose original isn't there: to the trash, if unchanged
            Step::Copied { from, to, stamp }
        }
        Planned::Remove(path, dir) => {
            if dir { std::fs::remove_dir(&path)? } else { std::fs::remove_file(&path)? }
            Step::Removed { path, dir }
        }
        Planned::Chmod { path, from, to } => {
            let m = std::fs::symlink_metadata(&path).with_context(|| path.display().to_string())?;
            if m.file_type().is_symlink() {
                bail!("{} is a link: its permissions are its target's", path.display());
            }
            if crate::modes::of(&m) != from {
                bail!("{}: permissions changed meanwhile ({:o}, not {from:o}): not changing them", path.display(), crate::modes::of(&m));
            }
            crate::modes::set(&path, to).with_context(|| path.display().to_string())?;
            Step::Chmoded { path, from, to }
        }
    };
    ctx.journal.write("ok", &batch.label, &serde_json::to_value(&step).unwrap_or_default());
    batch.steps.push(step);
    Ok(())
}

pub fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// The path with links and `..` resolved, like `canonicalize`; but on Windows without the
/// `\\?\` it puts in front (`\\?\C:\x` → `C:\x`, `\\?\UNC\host\share` → `\\host\share`),
/// which would show in titles, copied paths and snapshots. Kept where only that form
/// leads to the file (a name ending in a dot or a space).
pub fn real_path(p: &Path) -> std::io::Result<PathBuf> {
    let real = std::fs::canonicalize(p)?;
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut parts = real.components();
        let plain = match parts.next() {
            Some(Component::Prefix(pre)) => match pre.kind() {
                Prefix::VerbatimDisk(d) => Some(PathBuf::from(format!("{}:", d as char))),
                Prefix::VerbatimUNC(host, share) => Some(PathBuf::from(format!(r"\\{}\{}", host.to_string_lossy(), share.to_string_lossy()))),
                _ => None,
            },
            _ => None,
        };
        if let Some(mut plain) = plain {
            plain.extend(parts);
            if std::fs::canonicalize(&plain).is_ok_and(|c| c == real) {
                return Ok(plain);
            }
        }
    }
    Ok(real)
}

/// Where `src` would land in `dest` and whether that name is taken.
pub fn clashes(sources: &[PathBuf], dest: &Path, under: Option<&Path>) -> Vec<PathBuf> {
    sources
        .iter()
        .filter_map(|s| {
            let t = folder_for(s, dest, under).join(s.file_name()?);
            (t != *s && exists(&t)).then_some(t)
        })
        .collect()
}

/// The end of the message of a copy stopped part way (what's copied stays, a step).
const PARTIAL: &str = " (kept until you say otherwise)";

/// A copy stopped part way: the folder holding what it copied (asked about: keep it, or
/// to the trash).
pub fn partial_copy(batch: &Batch, error: Option<&str>) -> Option<PathBuf> {
    if !error?.ends_with(PARTIAL) {
        return None;
    }
    match batch.steps.last()? {
        Step::Copied { to, .. } => Some(to.clone()),
        _ => None,
    }
}

/// Each item to the trash. One that's no longer there is skipped and counted (a search can
/// still show what has gone since); all of them gone is an error, as is anything else.
fn trash_all(paths: &[PathBuf], batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    // (a folder goes as one item, however much is in it)
    PROGRESS.with(|p| *p.borrow_mut() = Progress { label: batch.label.clone(), total: outermost(paths).count() as u64, ..Default::default() });
    let res = outermost(paths).try_for_each(|p| {
        PROGRESS.with(|q| q.borrow_mut().current = p.file_name().unwrap_or_default().to_string_lossy().into_owned());
        report(ctx, 0, false);
        if !ctx.cancel.load(Ordering::Relaxed) && is_gone(p) {
            ctx.journal.write("skipped", &batch.label, &serde_json::json!({ "gone": p }));
            batch.missing.push(p.clone());
            return Ok(());
        }
        do_step(Planned::Trash(p.clone()), batch, ctx)?;
        report(ctx, 1, false);
        Ok(())
    });
    match batch.missing.as_slice() {
        [] => {}
        [one] if res.is_ok() && batch.steps.is_empty() => bail!("{} is no longer there", one.display()),
        all if res.is_ok() && batch.steps.is_empty() => bail!("none of the {} items is there any more", all.len()),
        some => batch.note = Some(format!("{} no longer there, skipped", some.len())),
    }
    res
}

/// Delete these for good, file by file: it can be stopped anywhere, and says how far it got.
fn delete_all(paths: &[PathBuf], files: u64, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    PROGRESS.with(|p| *p.borrow_mut() = Progress { label: batch.label.clone(), total: files, ..Default::default() });
    let res = outermost(paths).try_for_each(|p| {
        PROGRESS.with(|q| q.borrow_mut().current = p.file_name().unwrap_or_default().to_string_lossy().into_owned());
        report(ctx, 0, false);
        do_step(Planned::Delete(p.clone()), batch, ctx)
    });
    let gone = PROGRESS.with(|p| p.borrow().done);
    let stopped = ctx.cancel.load(Ordering::Relaxed);
    res.map_err(|e| match (gone, stopped) {
        (0, _) => e,
        (n, true) => anyhow!("Stopped: {n} file{} already gone for good, the rest is still there", if n == 1 { " is" } else { "s are" }),
        (n, false) => anyhow!("{e:#} ({n} file{} already gone for good, the rest is still there)", if n == 1 { " is" } else { "s are" }),
    })
}

/// One more file is deleted; an error once it should stop.
fn gone_one(ctx: &mut Ctx) -> Result<()> {
    report(ctx, 1, false);
    if ctx.cancel.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    Ok(())
}

/// Not there, for certain (one that can't be read isn't gone).
fn is_gone(p: &Path) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    std::fs::symlink_metadata(p).is_err_and(|e| matches!(e.kind(), NotFound | NotADirectory))
}

/// `paths` without those inside another of them.
fn outermost(paths: &[PathBuf]) -> impl Iterator<Item = &PathBuf> {
    let all: std::collections::HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
    paths.iter().filter(move |p| !p.ancestors().skip(1).any(|a| all.contains(a)))
}

/// The folder an item goes into: `dest`, or with its folders kept from `under` on
/// (`under/a/b/x.txt`: `dest/a/b`).
pub fn folder_for(src: &Path, dest: &Path, under: Option<&Path>) -> PathBuf {
    match (under, src.parent()) {
        (Some(u), Some(parent)) => parent.strip_prefix(u).map_or_else(|_| dest.to_path_buf(), |rel| dest.join(rel)),
        _ => dest.to_path_buf(),
    }
}

/// Where the items of a selection from several folders start to differ, for keeping
/// their folders: the folder holding the deepest folder they share, so that one is
/// made too (`…/Reviews/a/x.txt` and `…/Reviews/b/y.txt`: from `…` on, `Reviews/a/x.txt`).
/// None: one folder holds them all (nothing to keep).
pub fn keep_from(sources: &[PathBuf]) -> Option<PathBuf> {
    let first = sources.first()?.parent()?;
    if sources.iter().all(|s| s.parent() == Some(first)) {
        return None;
    }
    let mut shared = first.to_path_buf();
    for s in sources {
        while !s.starts_with(&shared) {
            shared = shared.parent()?.to_path_buf();
        }
    }
    Some(shared.parent().map_or(shared.clone(), Path::to_path_buf))
}

#[allow(clippy::too_many_arguments)]
fn transfer(sources: &[PathBuf], dest: &Path, conflict: Conflict, moving: bool, under: Option<&Path>, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    if !dest.is_dir() {
        bail!("{} is not a folder", dest.display());
    }
    // nothing to write there: said at once, before the sources are walked (that takes
    // minutes for a big tree on a slow drive)
    if let Some(why) = crate::drives::cant_write(dest) {
        bail!("{why}");
    }
    // what leaves this disk (a copy, or a move to another one) must fit there
    let crossing: Vec<&PathBuf> = sources.iter().filter(|s| !moving || !crate::drives::same_fs(s, dest)).collect();
    if moving && let Some(s) = sources.iter().find(|s| in_archive(s)) {
        bail!("{} is inside an archive: moving out comes later, copy it out instead", s.display());
    }
    // counted first (the free space, the time left): on a slow drive a big tree takes a
    // while, so it says how far it is, and Ctrl+C stops it
    let mut items = Vec::new();
    let label = batch.label.clone();
    let cancel = ctx.cancel;
    let mut counted = 0usize;
    let merging = matches!(conflict, Conflict::Overwrite | Conflict::KeepBoth);
    // on a drive with an index: what that remembers, and the copy starts at once; each
    // folder is checked as the copy gets to it (see [`entered`]). Not for a move: failing
    // part way it undoes the folder it is at, so what can go wrong is found out before
    let mut guess = Guess::default();
    let mut remembered_bad = Vec::new();
    // (the bytes with such names: left out below, but taken off as the copy gets there)
    let mut bad_bytes = 0;
    for s in &crossing {
        // merged into what is there: only what's missing or differs counts (for the space,
        // the time left)
        let there = (merging && !in_archive(s)).then(|| target_of(s, dest, under)).filter(|t| exists(t));
        if !moving
            && there.is_none()
            && !in_archive(s)
            && std::fs::symlink_metadata(s).is_ok_and(|m| m.is_dir())
            && let Some(b) = BELOW.with(|f| f.borrow().as_ref().and_then(|f| f(s)))
        {
            bad_bytes += b.items.iter().filter(|i| !crate::drives::fat_name_ok(&i.0)).map(|i| i.1).sum::<u64>();
            items.extend(b.items);
            guess.dirs.extend(b.dirs);
            guess.roots.push(s.to_path_buf());
            remembered_bad.extend(b.bad_names.into_iter().filter(|p| exists(p)));
            continue;
        }
        let mut tick = |v: &[Item]| {
            if v.len() >= counted + 500 {
                counted = v.len();
                let bytes: u64 = v.iter().map(|i| i.1).sum();
                let p = Progress { label: format!("{label} · counting… {}, {}", Kinds::Files.count(v.iter().filter(|i| !i.2).count()), crate::listing::human_size(bytes)), ..Default::default() };
                PROGRESS.with(|q| *q.borrow_mut() = p);
                report(ctx, 0, false);
            }
            !cancel.load(Ordering::Relaxed)
        };
        let walked = match &there {
            Some(t) => walk_missing(s, t, &mut items, &mut tick),
            None => items_of(s, &mut items, &mut tick),
        };
        if !walked {
            bail!("cancelled");
        }
    }
    // names the target can't hold: none copied, the paths reported to ask what to do;
    // asked already: left out or with _, and the rest must fit
    let fs = crate::drives::fs_type(dest).unwrap_or_default();
    if crate::drives::fat_names(&fs) && !crossing.is_empty() {
        match NAMES.with(|n| n.get().0) {
            Names::Refuse => {
                let mut bad = remembered_bad;
                for s in &crossing {
                    // the folders kept on the way count too
                    if let (Some(u), Some(parent)) = (under, s.parent()) {
                        for a in parent.ancestors().take_while(|a| a.starts_with(u) && *a != u) {
                            if a.file_name().is_some_and(|n| !crate::drives::fat_name_ok(&n.to_string_lossy())) && !bad.contains(&a.to_path_buf()) {
                                bad.push(a.to_path_buf());
                            }
                        }
                    }
                    if !guess.roots.contains(s) {
                        bad_names_below(s, &mut bad);
                    } else if s.file_name().is_some_and(|n| !crate::drives::fat_name_ok(&n.to_string_lossy())) {
                        bad.push(s.to_path_buf());
                    }
                }
                if !bad.is_empty() {
                    let n = bad.len();
                    let first = bad.iter().take(2).map(|p| shown_path(p, dest)).collect::<Vec<_>>().join(", ");
                    BAD_NAMES.with(|b| *b.borrow_mut() = bad);
                    bail!("{} ({fs}) can't hold {n} name{}: {first}{}", dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), if n == 1 { "" } else { "s" }, if n > 2 { ", …" } else { "" });
                }
            }
            Names::Skip if moving => bail!("a move can't leave names out: copy instead"),
            Names::Replace if moving => bail!("a move can't change names: copy instead"),
            Names::Skip => items.retain(|i| crate::drives::fat_name_ok(&i.0)),
            Names::Replace => items.iter_mut().for_each(|i| i.0 = crate::drives::fat_name(&i.0)),
        }
    }
    if !crossing.is_empty()
        && let Some(problem) = crate::drives::check_fit(
            &items,
            &crate::drives::fs_type(dest).unwrap_or_default(),
            crate::drives::space(dest).map(|(free, _)| free),
            &dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dest.display().to_string()),
        )
    {
        bail!("{problem}");
    }
    // (what crosses to another disk is copied: its bytes, a move's too, so the time left shows;
    // a rename on the same disk is instant and counts nothing)
    let mut total: u64 = items.iter().filter(|i| !i.2).map(|i| i.1).sum();
    if crate::drives::fat_names(&fs) && NAMES.with(|n| n.get().0) == Names::Skip {
        total += bad_bytes;
    }
    // (folders kept: the items land below dest, not in it; shown when all is done)
    let prog = Progress { label: batch.label.clone(), done: 0, total, current: String::new(), within: PathBuf::new(), bytes: true, about: !guess.roots.is_empty(), file: (0, 0), dest: under.is_none().then(|| dest.to_path_buf()) };
    PROGRESS.with(|p| *p.borrow_mut() = prog.clone());
    if !guess.roots.is_empty() {
        guess.dest = dest.to_path_buf();
        guess.fs = fs;
        GUESS.with(|g| *g.borrow_mut() = Some(guess));
    }
    let top = dest;
    for src in sources {
        let Some(name) = src.file_name() else { continue };
        // its folders kept: made as needed, the outermost first (each a step: undone too);
        // their names under the copy's rule, like the items'
        let kept;
        let dest = match under {
            None => top,
            Some(u) => {
                let rel = src.parent().and_then(|p| p.strip_prefix(u).ok()).unwrap_or(Path::new(""));
                let mut d = top.to_path_buf();
                let mut from = u.to_path_buf();
                let mut left_out = false;
                for c in rel.iter() {
                    let Some(n) = target_name(&c.to_string_lossy(), &d, &from) else {
                        left_out = true;
                        break;
                    };
                    from.push(c);
                    d.push(n);
                    if !exists(&d) {
                        do_step(Planned::Create(d.clone(), true), batch, ctx)?;
                    } else if !d.is_dir() {
                        bail!("{} is in the way of a folder", d.display());
                    }
                }
                if left_out {
                    continue;
                }
                kept = d;
                kept.as_path()
            }
        };
        // a name the target can't hold, asked about: left out, or with _
        let fixed;
        let name = match target_name(&name.to_string_lossy(), dest, src.parent().unwrap_or(Path::new(""))) {
            Some(n) if n == name.to_string_lossy() => name,
            Some(n) => {
                fixed = std::ffi::OsString::from(n);
                fixed.as_os_str()
            }
            None => continue,
        };
        // (also through a link: dest may be a link to a folder inside src)
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let src_is_dir = std::fs::symlink_metadata(src).is_ok_and(|m| m.is_dir());
        if dest.starts_with(src) || (src_is_dir && real(dest).starts_with(real(src))) {
            bail!("can't put {} into itself", src.display());
        }
        let mut target = dest.join(name);
        if target == *src {
            if moving {
                continue; // already here
            }
            // copy into its own folder: a duplicate
            target = crate::listing::free_name(dest, &name.to_string_lossy());
        } else if exists(&target) {
            match conflict {
                Conflict::Skip => continue,
                Conflict::Overwrite | Conflict::KeepBoth => {
                    start_item(ctx, &name.to_string_lossy());
                    // (where in it the copy is counts from here, for the marks in the lists)
                    MERGING.with(|m| *m.borrow_mut() = Some(src.clone()));
                    let res = merge(src, &target, conflict == Conflict::KeepBoth, moving, batch, ctx);
                    MERGING.with(|m| *m.borrow_mut() = None);
                    res?;
                    continue;
                }
            }
        }
        start_item(ctx, &name.to_string_lossy());
        if moving {
            do_step(Planned::Move(src.clone(), target), batch, ctx)?;
        } else if in_archive(src) {
            do_step(Planned::Extract(src.clone(), target), batch, ctx)?;
        } else {
            do_step(Planned::Copy(src.clone(), target), batch, ctx)?;
        }
    }
    Ok(())
}

/// Where `src` lands in `dest` (its folders from `under` on kept, as named).
fn target_of(src: &Path, dest: &Path, under: Option<&Path>) -> PathBuf {
    let name = src.file_name().unwrap_or_default();
    match under.and_then(|u| src.parent()?.strip_prefix(u).ok()) {
        Some(rel) => dest.join(rel).join(name),
        None => dest.join(name),
    }
}

/// Copied already: the same kind, and for a file the same size and date (to 2 s: FAT
/// keeps no finer).
fn copied_already(src: &std::fs::Metadata, there: &std::fs::Metadata) -> bool {
    if src.is_dir() || there.is_dir() || src.file_type().is_symlink() || there.file_type().is_symlink() {
        return src.file_type() == there.file_type();
    }
    let near = match (src.modified(), there.modified()) {
        (Ok(a), Ok(b)) => a.duration_since(b).or_else(|_| b.duration_since(a)).is_ok_and(|d| d <= Duration::from_secs(2)),
        _ => false,
    };
    src.len() == there.len() && near
}

/// [`walk_items`], only what a copy of `src` merged into `there` has to copy.
fn walk_missing(src: &Path, there: &Path, out: &mut Vec<Item>, tick: &mut dyn FnMut(&[Item]) -> bool) -> bool {
    let (Ok(m), Ok(t)) = (std::fs::symlink_metadata(src), std::fs::symlink_metadata(there)) else {
        return walk_items(src, out, tick);
    };
    if !(m.is_dir() && t.is_dir()) {
        return if copied_already(&m, &t) { true } else { walk_items(src, out, tick) };
    }
    if !tick(out) {
        return false;
    }
    let Ok(rd) = std::fs::read_dir(src) else { return true };
    for e in rd.flatten() {
        if !walk_missing(&e.path(), &there.join(e.file_name()), out, tick) {
            return false;
        }
    }
    true
}

/// What an item is, to tell whether another is the same.
struct Facts {
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
    link: Option<PathBuf>,
}

impl Facts {
    /// Of an item on the disk or inside an archive.
    fn of(p: &Path) -> Result<Facts> {
        if in_archive(p)
            && let Some((archive, inner)) = crate::archive::split(p)
        {
            let l = crate::archive::index(&archive).map_err(|e| anyhow!("{}: {e}", archive.display()))?;
            let (up, name) = inner.rsplit_once('/').unwrap_or(("", &inner));
            let (_, dir, size, modified) = l.items(up).and_then(|v| v.iter().find(|c| c.0 == name)).ok_or_else(|| anyhow!("{} isn't in the archive", p.display()))?;
            return Ok(Facts { dir: *dir, size: *size, modified: *modified, link: None });
        }
        let m = std::fs::symlink_metadata(p).with_context(|| p.display().to_string())?;
        Ok(Facts { dir: m.is_dir(), size: m.len(), modified: m.modified().ok(), link: std::fs::read_link(p).ok() })
    }

    /// The same file: size and date (to 2 s: FAT keeps no finer); a link: where it leads.
    fn same(&self, other: &Facts) -> bool {
        let near = |a: SystemTime, b: SystemTime| a.duration_since(b).or_else(|_| b.duration_since(a)).is_ok_and(|d| d <= Duration::from_secs(2));
        match (&self.link, &other.link) {
            (None, None) => !self.dir && !other.dir && self.size == other.size && self.modified.zip(other.modified).is_some_and(|(a, b)| near(a, b)),
            (a, b) => a == b,
        }
    }
}

/// `src` copied (or moved) to `there`, which may exist: folders on both sides are gone
/// through (what is only there stays), what's missing is copied (a folder as one step),
/// what's the same stays (moving: the original goes to the trash), and a file that differs
/// replaces the one there (that goes to the trash) or, with `both`, gets a name beside it.
/// A file where a folder goes (or the other way): refused when overwriting.
fn merge(src: &Path, there: &Path, both: bool, moving: bool, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    if ctx.cancel.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    let put = |to: &Path, batch: &mut Batch, ctx: &mut Ctx| {
        let (from, to) = (src.to_path_buf(), to.to_path_buf());
        do_step(if in_archive(src) { Planned::Extract(from, to) } else if moving { Planned::Move(from, to) } else { Planned::Copy(from, to) }, batch, ctx)
    };
    if !exists(there) {
        return put(there, batch, ctx);
    }
    // (the very same item, reached another way, through a link: nothing to do, and nothing
    // of it may go to the trash)
    if same_file(src, there) {
        return Ok(());
    }
    let (s, t) = (Facts::of(src)?, Facts::of(there)?);
    if s.dir && t.dir {
        let mut names: Vec<std::ffi::OsString> = match crate::archive::split(src).filter(|_| in_archive(src)) {
            Some((archive, inner)) => {
                let l = crate::archive::index(&archive).map_err(|e| anyhow!("{}: {e}", archive.display()))?;
                l.items(&inner).map(|v| v.iter().map(|c| c.0.clone().into()).collect()).unwrap_or_default()
            }
            None => std::fs::read_dir(src).with_context(|| src.display().to_string())?.map(|e| e.map(|e| e.file_name())).collect::<std::io::Result<_>>()?,
        };
        names.sort();
        for n in names {
            let name = n.to_string_lossy();
            // (a name changed by the copy stopped before: there already)
            if NAMES.with(|r| r.get().0) == Names::Replace && !crate::drives::fat_name_ok(&name) {
                let fixed = crate::drives::fat_name(&name);
                let before = there.join(&fixed);
                if !exists(&src.join(&fixed)) && exists(&before) && Facts::of(&src.join(&n))?.same(&Facts::of(&before)?) {
                    SAME.with(|n| n.set(n.get() + 1));
                    continue;
                }
            }
            // (as asked: left out, or with _)
            let Some(to) = target_name(&name, there, src) else { continue };
            let to = if to == name { n.clone() } else { to.into() };
            merge(&src.join(&n), &there.join(to), both, moving, batch, ctx)?;
        }
        // all of it moved: the empty folder goes too
        if moving && std::fs::read_dir(src).is_ok_and(|mut rd| rd.next().is_none()) {
            do_step(Planned::Remove(src.to_path_buf(), true), batch, ctx)?;
        }
        return Ok(());
    }
    let stays = |batch: &mut Batch, ctx: &mut Ctx| {
        SAME.with(|n| n.set(n.get() + 1));
        if moving { do_step(Planned::Trash(src.to_path_buf()), batch, ctx) } else { Ok(()) }
    };
    if s.same(&t) {
        return stays(batch, ctx);
    }
    if both {
        // the first number free, unless one of those there is it already (copied before)
        let (dir, name) = (there.parent().unwrap_or(there), there.file_name().unwrap_or_default().to_string_lossy());
        let free = crate::listing::free_name(dir, &name);
        for n in 2.. {
            let p = crate::listing::numbered_name(dir, &name, n);
            if p == free {
                break;
            }
            if !same_file(src, &p) && s.same(&Facts::of(&p)?) {
                return stays(batch, ctx);
            }
        }
        return put(&free, batch, ctx);
    }
    if s.dir != t.dir {
        let what = |dir: bool| if dir { "folder" } else { "file" };
        bail!("{} is in the way: a {} where a {} goes", there.display(), what(t.dir), what(s.dir));
    }
    // (an archive can hold a file of its own name)
    if crate::archive::split(src).is_some_and(|(archive, _)| in_archive(src) && same_file(&archive, there)) {
        bail!("{} is the archive this comes from: not replacing it", there.display());
    }
    do_step(Planned::Trash(there.to_path_buf()), batch, ctx)?;
    put(there, batch, ctx)
}

/// The name an item of folder `from` gets in `dest` under the running copy's rule
/// ([`Names`]): its own; with `_` for what the target can't hold; None: left out. Only
/// names the target can't hold are touched, and only when the copy was asked to. A
/// changed name is free in `dest` and in `from` (`Icon\r` beside `Icon_` becomes
/// `Icon_ (2)`, whichever is copied first).
fn target_name(name: &str, dest: &Path, from: &Path) -> Option<String> {
    let (rule, _) = NAMES.with(|n| n.get());
    if rule == Names::Refuse || crate::drives::fat_name_ok(name) {
        return Some(name.to_string());
    }
    NAMES.with(|n| n.set((rule, n.get().1 + 1)));
    match rule {
        Names::Skip => None,
        _ => {
            let fixed = crate::drives::fat_name(name);
            let free = |n: &str| !exists(&dest.join(n)) && !exists(&from.join(n));
            if free(&fixed) {
                return Some(fixed);
            }
            let (stem, ext) = match fixed.rsplit_once('.') {
                Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
                _ => (fixed.clone(), String::new()),
            };
            (2..).map(|i| format!("{stem} ({i}){ext}")).find(|n| free(n))
        }
    }
}

/// The items at and below `p` whose names FAT and exFAT can't hold (links not followed).
fn bad_names_below(p: &Path, out: &mut Vec<PathBuf>) {
    if p.file_name().is_some_and(|n| !crate::drives::fat_name_ok(&n.to_string_lossy())) {
        out.push(p.to_path_buf());
    }
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
        && let Ok(rd) = std::fs::read_dir(p)
    {
        for e in rd.flatten() {
            bad_names_below(&e.path(), out);
        }
    }
}

/// A path for a message: from the copied item's folder on, what can't be seen made
/// visible (`Movies/Icon\r`).
pub fn shown_path(p: &Path, _dest: &Path) -> String {
    let parts: Vec<String> = p.iter().rev().take(3).map(|c| crate::drives::visible_name(&c.to_string_lossy())).collect();
    let mut parts: Vec<String> = parts.into_iter().rev().collect();
    if p.iter().count() > 3 {
        parts.insert(0, "…".into());
    }
    parts.join("/")
}

/// The names the request just run found the target can't hold (taken: cleared).
pub fn take_bad_names() -> Vec<PathBuf> {
    BAD_NAMES.with(|b| std::mem::take(&mut *b.borrow_mut()))
}

/// A path through an archive file (`pack.zip/docs`), not a real item.
pub fn in_archive(p: &Path) -> bool {
    !exists(p) && crate::archive::split(p).is_some()
}

/// [`walk_items`], also for items inside an archive (from its index).
/// Every item below `p` (and it). `tick` hears how far it got; false: stop (then false).
fn items_of(p: &Path, out: &mut Vec<Item>, tick: &mut dyn FnMut(&[Item]) -> bool) -> bool {
    if in_archive(p) {
        out.extend(crate::archive::items_below(p).unwrap_or_default());
        true
    } else {
        walk_items(p, out, tick)
    }
}

/// Unpack each archive beside it, then trash it unless `keep`: one item at its top comes
/// out as it is (`photos.zip` holding `photos/`), several go into a new folder named
/// after the archive. An existing name is refused. Stops at the first error.
fn unzip_all(archives: &[PathBuf], keep: bool, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    let mut plan = Vec::new();
    let mut items = Vec::new();
    for a in archives {
        let format = crate::archive::detect(a).ok_or_else(|| anyhow!("{} isn't an archive (zip, tar, tar.gz)", a.display()))?;
        if format == crate::archive::Format::Snapshot {
            bail!("{} is a snapshot: names, sizes and dates, no files to unpack", a.display());
        }
        let l = crate::archive::index(a).map_err(|e| anyhow!("{}: {e}", a.display()))?;
        let dir = a.parent().context("no folder to unpack into")?;
        let top = l.items("").cloned().unwrap_or_default();
        let (from, to) = match top.as_slice() {
            [] => bail!("{} is empty", a.display()),
            [(name, ..)] => (a.join(name), dir.join(name)),
            _ => (a.clone(), dir.join(crate::archive::unpacked_name(a))),
        };
        if exists(&to) {
            bail!("{} exists beside {}: nothing unpacked", to.file_name().unwrap_or_default().to_string_lossy(), a.file_name().unwrap_or_default().to_string_lossy());
        }
        if plan.iter().any(|(_, t, _): &(PathBuf, PathBuf, &PathBuf)| *t == to) {
            bail!("two archives would unpack to {}", to.display());
        }
        items.extend(crate::archive::items_below(&from).unwrap_or_default());
        plan.push((from, to, a));
    }
    if let Some(dir) = archives.first().and_then(|a| a.parent())
        && let Some(problem) = crate::drives::check_fit(&items, &crate::drives::fs_type(dir).unwrap_or_default(), crate::drives::space(dir).map(|(free, _)| free), &dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string()))
    {
        bail!("{problem}");
    }
    let total: u64 = items.iter().filter(|i| !i.2).map(|i| i.1).sum();
    PROGRESS.with(|p| *p.borrow_mut() = Progress { label: batch.label.clone(), done: 0, total, current: String::new(), within: PathBuf::new(), bytes: true, about: false, file: (0, 0), dest: None });
    for (from, to, a) in plan {
        start_item(ctx, &a.file_name().unwrap_or_default().to_string_lossy());
        do_step(Planned::Extract(from, to), batch, ctx)?;
        if !keep {
            do_step(Planned::Trash(a.clone()), batch, ctx)?;
        }
    }
    Ok(())
}

/// One item copied under another name; nothing is ever overwritten.
fn duplicate(source: &Path, target: &Path, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    if exists(target) {
        bail!("{} exists already", target.file_name().unwrap_or_default().to_string_lossy());
    }
    if target.starts_with(source) {
        bail!("can't put {} into itself", source.display());
    }
    let dest = target.parent().context("no folder to put it in")?;
    let mut items = Vec::new();
    walk_items(source, &mut items, &mut |_| true);
    if let Some(problem) = crate::drives::check_fit(&items, &crate::drives::fs_type(dest).unwrap_or_default(), crate::drives::space(dest).map(|(free, _)| free), &dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()) {
        bail!("{problem}");
    }
    let total: u64 = items.iter().filter(|i| !i.2).map(|i| i.1).sum();
    PROGRESS.with(|p| *p.borrow_mut() = Progress { label: batch.label.clone(), done: 0, total, current: String::new(), within: PathBuf::new(), bytes: true, about: false, file: (0, 0), dest: Some(dest.to_path_buf()) });
    start_item(ctx, &target.file_name().unwrap_or_default().to_string_lossy());
    do_step(Planned::Copy(source.to_path_buf(), target.to_path_buf()), batch, ctx)
}

/// An item to copy, as `walk_items` lists it: name, size, folder.
type Item = (String, u64, bool);

/// A sync: first the moves (each on its side, the folders it goes into made), then the
/// copies: each item checked to be as compared, what's in its place to the trash, then
/// copied there (the date kept). The copies must fit on each side first. Stops at the
/// first error.
fn sync_all(copies: &[SyncCopy], moves: &[SyncMove], batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    // what goes to each folder must fit there
    let mut by_dest: Vec<(PathBuf, Vec<Item>)> = Vec::new();
    for c in copies {
        let dest = c.to.parent().context("no folder to put it in")?.to_path_buf();
        let at = match by_dest.iter().position(|(d, _)| crate::drives::same_fs(d, &dest)) {
            Some(i) => i,
            None => {
                by_dest.push((dest, Vec::new()));
                by_dest.len() - 1
            }
        };
        walk_items(&c.from, &mut by_dest[at].1, &mut |_| true);
    }
    for (dest, items) in &by_dest {
        if let Some(problem) = crate::drives::check_fit(items, &crate::drives::fs_type(dest).unwrap_or_default(), crate::drives::space(dest).map(|(free, _)| free), &dest.display().to_string()) {
            bail!("{problem}");
        }
    }
    let total: u64 = by_dest.iter().flat_map(|(_, i)| i).filter(|i| !i.2).map(|i| i.1).sum();
    PROGRESS.with(|p| *p.borrow_mut() = Progress { label: batch.label.clone(), done: 0, total, current: String::new(), within: PathBuf::new(), bytes: true, about: false, file: (0, 0), dest: None });
    for m in moves {
        if !exists(&m.from) || m.from_was.is_some_and(|was| Stamp::of(&m.from) != Some(was)) {
            bail!("{} changed since it was compared: compare again", m.from.display());
        }
        if exists(&m.to) {
            bail!("{} is there now: compare again", m.to.display());
        }
        if m.to.starts_with(&m.from) {
            bail!("can't put {} into itself", m.from.display());
        }
        // the folders it goes into, from the outermost one missing
        let mut missing: Vec<&Path> = m.to.ancestors().skip(1).take_while(|a| !exists(a)).collect();
        missing.reverse();
        for dir in missing {
            do_step(Planned::Create(dir.to_path_buf(), true), batch, ctx)?;
        }
        start_item(ctx, &m.from.file_name().unwrap_or_default().to_string_lossy());
        do_step(Planned::Move(m.from.clone(), m.to.clone()), batch, ctx)?;
    }
    for c in copies {
        if Stamp::of(&c.from) != Some(c.from_was) {
            bail!("{} changed since it was compared: compare again", c.from.display());
        }
        if Stamp::of(&c.to) != c.to_was {
            bail!("{} changed since it was compared: compare again", c.to.display());
        }
        if !c.to.parent().is_some_and(Path::is_dir) {
            bail!("{} is gone", c.to.parent().unwrap_or(&c.to).display());
        }
        if c.to_was.is_some() {
            do_step(Planned::Trash(c.to.clone()), batch, ctx)?;
        }
        start_item(ctx, &c.from.file_name().unwrap_or_default().to_string_lossy());
        do_step(Planned::Copy(c.from.clone(), c.to.clone()), batch, ctx)?;
    }
    Ok(())
}

/// Zip each folder beside itself (checked), then trash it. Stops at the first error.
fn zip_all(folders: &[PathBuf], keep: bool, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    if let Some(why) = folders.iter().filter_map(|f| f.parent()).find_map(crate::drives::cant_write) {
        bail!("{why}");
    }
    let mut items = Vec::new();
    for f in folders {
        let m = std::fs::symlink_metadata(f).with_context(|| f.display().to_string())?;
        if !m.is_dir() {
            bail!("{} isn't a folder: only folders are zipped", f.display());
        }
        walk_items(f, &mut items, &mut |_| true);
    }
    let bytes: u64 = items.iter().filter(|i| !i.2).map(|i| i.1).sum();
    // the zip is written beside the folder before the folder goes: room for it all
    if let Some(parent) = folders.first().and_then(|f| f.parent())
        && let Some((free, _)) = crate::drives::space(parent)
        && free < bytes
    {
        bail!("not enough room for the zip beside the folder ({} free, up to {} needed)", crate::listing::human_size(free), crate::listing::human_size(bytes));
    }
    // read twice: packing, then checking
    let prog = Progress { label: batch.label.clone(), done: 0, total: bytes * 2, current: String::new(), within: PathBuf::new(), bytes: true, about: false, file: (0, 0), dest: None };
    PROGRESS.with(|p| *p.borrow_mut() = prog.clone());
    for f in folders {
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let to = f.with_file_name(format!("{name}.zip"));
        if exists(&to) {
            bail!("{} exists", to.display());
        }
        start_item(ctx, &name);
        do_step(Planned::Pack(f.clone(), to), batch, ctx)?;
        // (the zip checked first: only then may the folder go)
        if !keep {
            do_step(Planned::Trash(f.clone()), batch, ctx)?;
        }
    }
    Ok(())
}

/// Pack files and folders into one new zip `to` (checked); then, unless `keep`, they go
/// to the trash.
fn pack_all(sources: &[PathBuf], to: &Path, keep: bool, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    if exists(to) {
        bail!("{} exists", to.display());
    }
    if let Some(why) = to.parent().and_then(crate::drives::cant_write) {
        bail!("{why}");
    }
    let mut items = Vec::new();
    for s in sources {
        std::fs::symlink_metadata(s).with_context(|| s.display().to_string())?;
        walk_items(s, &mut items, &mut |_| true);
    }
    let bytes: u64 = items.iter().filter(|i| !i.2).map(|i| i.1).sum();
    if let Some(parent) = to.parent()
        && let Some((free, _)) = crate::drives::space(parent)
        && free < bytes
    {
        bail!("not enough room for the zip ({} free, up to {} needed)", crate::listing::human_size(free), crate::listing::human_size(bytes));
    }
    // read twice: packing, then checking
    let prog = Progress { label: batch.label.clone(), done: 0, total: bytes * 2, current: String::new(), within: PathBuf::new(), bytes: true, about: false, file: (0, 0), dest: None };
    PROGRESS.with(|p| *p.borrow_mut() = prog.clone());
    start_item(ctx, &to.file_name().unwrap_or_default().to_string_lossy());
    do_step(Planned::PackAll(sources.to_vec(), to.to_path_buf()), batch, ctx)?;
    // (the zip checked first: only then may they go)
    if !keep {
        sources.iter().try_for_each(|s| do_step(Planned::Trash(s.clone()), batch, ctx))?;
    }
    Ok(())
}

/// Renames in two phases when names swap (a→b, b→a): through temporary names.
fn rename_all(pairs: &[(PathBuf, PathBuf)], batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    let pairs: Vec<&(PathBuf, PathBuf)> = pairs.iter().filter(|(a, b)| a != b).collect();
    let sources: std::collections::HashSet<&PathBuf> = pairs.iter().map(|(a, _)| a).collect();
    let mut targets = std::collections::HashSet::new();
    for (a, b) in &pairs {
        if !targets.insert(b) {
            bail!("two items would be named {}", b.display());
        }
        // a target that exists and isn't itself being renamed away
        // (a case-only rename on a case-insensitive file system is fine)
        if exists(b) && !sources.contains(b) && !same_file(a, b) {
            bail!("{} exists", b.display());
        }
    }
    let chained = pairs.iter().any(|(_, b)| sources.contains(b));
    if !chained {
        for (a, b) in &pairs {
            do_step(Planned::Move(a.clone(), b.clone()), batch, ctx)?;
        }
        return Ok(());
    }
    let mut temps = Vec::new();
    for (i, (a, b)) in pairs.iter().enumerate() {
        let tmp = a.with_file_name(format!(".lazyfile-rename-{}-{i}", std::process::id()));
        do_step(Planned::Move(a.clone(), tmp.clone()), batch, ctx)?;
        temps.push((tmp, b.clone()));
    }
    for (tmp, b) in temps {
        do_step(Planned::Move(tmp, b), batch, ctx)?;
    }
    Ok(())
}

/// The inverse of every step of `b`, last first.
fn invert(b: &Batch, out: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    let trashed: Vec<&Path> = b.steps.iter().filter_map(|s| if let Step::Trashed { path } = s { Some(path.as_path()) } else { None }).collect();
    if !trashed.is_empty() {
        ctx.trash.remember(&trashed);
    }
    for s in b.steps.iter().rev() {
        let planned = match s {
            Step::Moved { from, to } => {
                if !exists(to) {
                    bail!("{} is gone", to.display());
                }
                if exists(from) {
                    bail!("{} exists again", from.display());
                }
                Planned::Move(to.clone(), from.clone())
            }
            Step::Copied { to, stamp, .. } => {
                match Stamp::of(to) {
                    None => bail!("{} is gone", to.display()),
                    Some(now) if now != *stamp => bail!("{} changed since it was copied: not removing it", to.display()),
                    _ => {}
                }
                // a file whose original is still there, unchanged (copies keep the
                // mtime): nothing is lost by removing it. Otherwise: the trash.
                let is_file = stamp.size != u64::MAX;
                match s {
                    Step::Copied { from, .. } if is_file && Stamp::of(from) == Some(*stamp) => Planned::Uncopy(from.clone(), to.clone()),
                    _ => Planned::Trash(to.clone()),
                }
            }
            Step::Uncopied { from, to } => Planned::Copy(from.clone(), to.clone()),
            Step::Trashed { path } => Planned::Restore(path.clone()),
            Step::Restored { path } => Planned::Trash(path.clone()),
            Step::Created { path, dir } => {
                let empty = if *dir {
                    std::fs::read_dir(path).map(|mut d| d.next().is_none()).unwrap_or(false)
                } else {
                    std::fs::metadata(path).map(|m| m.len() == 0).unwrap_or(false)
                };
                // something was put into it since: the trash keeps it
                if empty { Planned::Remove(path.clone(), *dir) } else { Planned::Trash(path.clone()) }
            }
            Step::Removed { path, dir } => Planned::Create(path.clone(), *dir),
            // the zip goes (to the trash), if unchanged; the folder comes back in the
            // step before (undone after this one)
            Step::Packed { to, stamp, .. } | Step::Archived { to, stamp, .. } => {
                if Stamp::of(to) != Some(*stamp) {
                    bail!("{} changed since it was made: not removing it", to.display());
                }
                Planned::Trash(to.clone())
            }
            Step::Deleted { path } => bail!("{} was deleted for good", path.display()),
            // back to the old bits, if nobody changed them since
            Step::Chmoded { path, from, to } => Planned::Chmod { path: path.clone(), from: *to, to: *from },
            // back to the old content, if nobody changed the file since
            Step::Rewrote { path, backup, stamp, before } => {
                let now = stamp_since(path, *stamp);
                if Stamp::of(path) != Some(now) {
                    bail!("{} changed since it was saved: not undoing over it", path.display());
                }
                do_step(Planned::Rewrite { path: path.clone(), source: backup.clone(), expect: now }, out, ctx)?;
                // (the content is that of then, the date is new: the step before this one is still
                // the last that changed it)
                if let (Some(then), Some(new)) = (before, Stamp::of(path)) {
                    AGAIN.with(|a| a.borrow_mut().push((path.clone(), *then, new)));
                }
                continue;
            }
        };
        do_step(planned, out, ctx)?;
    }
    Ok(())
}

/// `chmod` one item, and with `recursive` everything inside a folder (links are left
/// alone, never followed). A folder you'd still enter afterwards changes first (so its
/// contents can be reached), one you wouldn't after its contents.
fn chmod_tree(path: &Path, spec: &crate::modes::Spec, recursive: bool, batch: &mut Batch, ctx: &mut Ctx) -> Result<()> {
    let m = std::fs::symlink_metadata(path).with_context(|| path.display().to_string())?;
    if m.file_type().is_symlink() {
        return Ok(());
    }
    let from = crate::modes::of(&m);
    // (Windows: only read-only, only files)
    let to = crate::modes::effective(from, spec.apply(from, m.is_dir()), m.is_dir());
    let change = |batch: &mut Batch, ctx: &mut Ctx| match to {
        Some(to) => do_step(Planned::Chmod { path: path.to_path_buf(), from, to }, batch, ctx),
        None => Ok(()),
    };
    if !(recursive && m.is_dir()) {
        return change(batch, ctx);
    }
    let enterable = cfg!(not(unix)) || to.unwrap_or(from) & 0o500 == 0o500;
    if enterable {
        change(batch, ctx)?;
    }
    let mut children: Vec<PathBuf> = std::fs::read_dir(path).with_context(|| path.display().to_string())?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    children.sort();
    for c in &children {
        chmod_tree(c, spec, true, batch, ctx)?;
    }
    if !enterable {
        change(batch, ctx)?;
    }
    Ok(())
}

/// Write `source`'s bytes into `path` without a moment of a half-written file: into a
/// temporary file beside it (same permissions), then renamed over it.
fn replace_content(path: &Path, source: &Path) -> Result<()> {
    let dir = path.parent().ok_or_else(|| anyhow!("{} has no folder", path.display()))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.lazyfile-saving"));
    std::fs::copy(source, &tmp).with_context(|| format!("writing {}", tmp.display()))?;
    if let Ok(m) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        bail!("saving {}: {e}", path.display());
    }
    Ok(())
}

/// Two items hold the same: the same names and sizes all the way down (a copy checked
/// against its original).
fn same_tree(a: &Path, b: &Path) -> bool {
    let (mut x, mut y) = (Vec::new(), Vec::new());
    walk_items(a, &mut x, &mut |_| true);
    walk_items(b, &mut y, &mut |_| true);
    // (the top's own name may differ: a copy under another name)
    for v in [&mut x, &mut y] {
        if let Some(top) = v.first_mut() {
            top.0.clear();
        }
    }
    x.sort();
    y.sort();
    x == y
}

/// Every item below `p` (and `p`): name, size, is folder; symlinks not followed.
fn walk_items(p: &Path, out: &mut Vec<(String, u64, bool)>, tick: &mut dyn FnMut(&[Item]) -> bool) -> bool {
    let Ok(m) = std::fs::symlink_metadata(p) else { return true };
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    out.push((name, if m.is_dir() { 0 } else { m.len() }, m.is_dir()));
    if !tick(out) {
        return false;
    }
    if m.is_dir()
        && let Ok(rd) = std::fs::read_dir(p)
    {
        for e in rd.flatten() {
            if !walk_items(&e.path(), out, tick) {
                return false;
            }
        }
    }
    true
}

/// Files from this size on show their own progress.
const BIG_FILE: u64 = if cfg!(test) { 3 << 20 } else { 16 << 20 };

/// A running copy that started from what an index remembers.
#[derive(Default)]
struct Guess {
    /// The copied folders it is about (others were counted).
    roots: Vec<PathBuf>,
    /// Folders not reached yet: the bytes of their files, their folders' names.
    dirs: std::collections::HashMap<PathBuf, (u64, Vec<String>)>,
    dest: PathBuf,
    /// The target's file system.
    fs: String,
}

impl Guess {
    /// Forget a folder that isn't there (or isn't copied): the bytes remembered below it.
    fn drop_below(&mut self, dir: PathBuf) -> u64 {
        let (mut bytes, mut stack) = (0, vec![dir]);
        while let Some(d) = stack.pop() {
            if let Some((own, subs)) = self.dirs.remove(&d) {
                bytes += own;
                stack.extend(subs.iter().map(|s| d.join(s)));
            }
        }
        bytes
    }
}

/// The copy got to folder `from`, which holds `entries`: the total corrected by what is
/// really there, and what the target can't take is said before any of it is copied.
fn entered(from: &Path, entries: &[std::fs::DirEntry]) -> Result<()> {
    GUESS.with(|g| {
        let mut g = g.borrow_mut();
        let Some(g) = g.as_mut().filter(|g| g.roots.iter().any(|r| from.starts_with(r))) else { return Ok(()) };
        let (rule, fat) = (NAMES.with(|n| n.get().0), crate::drives::fat_names(&g.fs));
        let mut items: Vec<Item> = Vec::with_capacity(entries.len());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let name = match rule {
                Names::Refuse => name,
                _ if !fat || crate::drives::fat_name_ok(&name) => name,
                Names::Skip => continue,
                Names::Replace => crate::drives::fat_name(&name),
            };
            let Ok(m) = e.metadata() else { continue };
            items.push((name, if m.is_file() { m.len() } else { 0 }, m.is_dir()));
        }
        let here: u64 = items.iter().map(|i| i.1).sum();
        let (mut remembered, subs) = g.dirs.remove(from).unwrap_or_default();
        let dirs: std::collections::HashSet<&str> = items.iter().filter(|i| i.2).map(|i| i.0.as_str()).collect();
        for s in subs.iter().filter(|s| !dirs.contains(s.as_str())) {
            // (one copied under another name is still to come)
            if rule != Names::Replace || !dirs.contains(crate::drives::fat_name(s).as_str()) {
                remembered += g.drop_below(from.join(s));
            }
        }
        let left = PROGRESS.with(|p| {
            let mut p = p.borrow_mut();
            p.total = (p.total + here).saturating_sub(remembered);
            p.about = !g.dirs.is_empty();
            p.total.saturating_sub(p.done)
        });
        let target = g.dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| g.dest.display().to_string());
        if let Some(problem) = crate::drives::check_fit(&items, &g.fs, None, &target) {
            bail!("{problem}");
        }
        if here > remembered
            && let Some((free, _)) = crate::drives::space(&g.dest)
            && left > free
        {
            let human = crate::listing::human_size;
            bail!("Not enough room on {target}: {} still to copy, {} free", human(left), human(free));
        }
        Ok(())
    })
}

type Lookup = Box<dyn Fn(&Path) -> Option<crate::index::Below>>;

thread_local! {
    /// What the drives' indexes remember of a folder (set by the worker).
    static BELOW: std::cell::RefCell<Option<Lookup>> = const { std::cell::RefCell::new(None) };
    static GUESS: std::cell::RefCell<Option<Guess>> = const { std::cell::RefCell::new(None) };
    static PROGRESS: std::cell::RefCell<Progress> = Default::default();
    /// The item [`copy_whole`] copies now (for [`Progress::within`]).
    static COPYING: std::cell::RefCell<PathBuf> = Default::default();
    /// The item being merged into a folder there: its parts are copied one by one.
    static MERGING: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    /// Files a merge found there already, the same.
    static SAME: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LAST_REPORT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    /// Links and special files an unpacking left out, in the running request.
    static SKIPPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// What the running copy does with names the target can't hold, and how many it
    /// left out or changed.
    static NAMES: std::cell::Cell<(Names, usize)> = const { std::cell::Cell::new((Names::Refuse, 0)) };
    /// The items whose names the target can't hold, found by the running request.
    static BAD_NAMES: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A zip being written got to file `p` of one of `items`: that item is the one worked on,
/// `p` where in it (sent with the next report), as a copy says it.
fn packing(items: &[PathBuf], p: &Path) {
    let Some(top) = items.iter().find(|t| p.starts_with(t)) else { return };
    let name = top.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    PROGRESS.with(|g| {
        let mut g = g.borrow_mut();
        g.current = name;
        g.within = p.strip_prefix(top).map(Path::to_path_buf).unwrap_or_default();
    });
}

/// The next item of a batch starts: one progress (bytes done and the item's name), sent now.
fn start_item(ctx: &mut Ctx, name: &str) {
    let p = PROGRESS.with(|p| {
        let mut p = p.borrow_mut();
        p.current = name.to_string();
        p.within = PathBuf::new();
        p.clone()
    });
    LAST_REPORT.with(|l| l.set(Some(Instant::now())));
    (ctx.progress)(&p);
}

fn report(ctx: &mut Ctx, bytes: u64, force: bool) {
    // (on the stick first, then counted as done)
    crate::settle::wrote(bytes);
    let p = PROGRESS.with(|p| {
        let mut p = p.borrow_mut();
        p.done += bytes;
        p.clone()
    });
    // tests see every report
    let every = if cfg!(test) { Duration::ZERO } else { Duration::from_millis(100) };
    let due = LAST_REPORT.with(|l| l.get().is_none_or(|t| t.elapsed() >= every));
    if due || force {
        LAST_REPORT.with(|l| l.set(Some(Instant::now())));
        (ctx.progress)(&p);
    }
}

/// Copy a file, folder (recursively) or symlink (as a link, never followed).
/// [`copy_any`], all or nothing: stopped or failed part way, what it made of `to` goes
/// again (all of it new: `to` didn't exist, and the original is untouched), so nothing
/// half-copied is left behind outside the journal. Links inside are removed, never followed.
fn copy_whole(from: &Path, to: &Path, ctx: &mut Ctx) -> Result<()> {
    if exists(to) {
        bail!("{} exists", to.display());
    }
    COPYING.with(|c| *c.borrow_mut() = MERGING.with(|m| m.borrow().clone()).unwrap_or_else(|| from.to_path_buf()));
    let res = copy_any(from, to, ctx);
    if res.is_err() && exists(to) {
        let _ = match std::fs::symlink_metadata(to) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(to),
            _ => std::fs::remove_file(to),
        };
    }
    res
}

fn copy_any(from: &Path, to: &Path, ctx: &mut Ctx) -> Result<()> {
    if exists(to) {
        bail!("{} exists", to.display());
    }
    let m = std::fs::symlink_metadata(from).with_context(|| from.display().to_string())?;
    if m.file_type().is_symlink() {
        let target = std::fs::read_link(from)?;
        make_symlink(&target, to)?;
    } else if m.is_dir() {
        std::fs::create_dir(to).with_context(|| to.display().to_string())?;
        // by name: the order the list can tell done from waiting by ([`Progress::within`])
        let mut entries = std::fs::read_dir(from)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        entered(from, &entries)?;
        for e in entries {
            if ctx.cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let Some(name) = target_name(&e.file_name().to_string_lossy(), to, from) else { continue };
            let name = if name == e.file_name().to_string_lossy() { e.file_name() } else { std::ffi::OsString::from(name) };
            copy_any(&e.path(), &to.join(name), ctx)?;
        }
        let _ = std::fs::set_permissions(to, m.permissions());
    } else {
        copy_file(from, to, &m, ctx).with_context(|| from.display().to_string())?;
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path, meta: &std::fs::Metadata, ctx: &mut Ctx) -> Result<()> {
    // where in the item it is (sent with the next report)
    let within = COPYING.with(|c| from.strip_prefix(&*c.borrow()).map(Path::to_path_buf).unwrap_or_default());
    PROGRESS.with(|p| p.borrow_mut().within = within);
    let mut src = std::fs::File::open(from)?;
    let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    crate::settle::file(&dst);
    let mut buf = vec![0u8; 1 << 20];
    let mut copied = 0u64;
    // (a small one is over before its progress says anything)
    let big = meta.len() >= BIG_FILE;
    let res = (|| -> Result<()> {
        loop {
            if ctx.cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])?;
            copied += n as u64;
            if big {
                PROGRESS.with(|p| p.borrow_mut().file = (copied, meta.len()));
            }
            report(ctx, n as u64, false);
        }
        dst.flush()?;
        // a source that ends early without an error (phones, network drives) is no copy
        if copied < meta.len() {
            bail!("only {copied} of {} bytes could be read: not copied", meta.len());
        }
        Ok(())
    })();
    PROGRESS.with(|p| p.borrow_mut().file = (0, 0));
    crate::settle::file_over(res.is_ok());
    if let Err(e) = res {
        drop(dst);
        // a half-written copy is ours to remove
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    let _ = dst.set_permissions(meta.permissions());
    if let Ok(t) = meta.modified() {
        let _ = dst.set_modified(t);
    }
    Ok(())
}

#[cfg(unix)]
fn make_symlink(target: &Path, at: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, at)?;
    Ok(())
}

#[cfg(windows)]
fn make_symlink(target: &Path, at: &Path) -> Result<()> {
    let r = if target.is_dir() { std::os::windows::fs::symlink_dir(target, at) } else { std::os::windows::fs::symlink_file(target, at) };
    r.map_err(|e| anyhow!("symlink: {e}"))
}

/// Rename; across file systems: copy, then trash the source.
fn move_any(from: &Path, to: &Path, ctx: &mut Ctx) -> Result<()> {
    if exists(to) && !same_file(from, to) {
        bail!("{} exists", to.display());
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_whole(from, to, ctx)?;
            // the copy checked before the original goes
            if !same_tree(from, to) {
                bail!("the copy of {} doesn't match it: the original stays where it is", from.display());
            }
            ctx.trash.trash(from).with_context(|| format!("copied, but can't trash the original {}", from.display()))
        }
        Err(e) => Err(anyhow!("{}: {e}", from.display())),
    }
}

#[cfg(unix)]
fn same_device(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &Path| std::fs::symlink_metadata(p).ok().map(|m| m.dev());
    // a source that can't be read: not quick (the move reports the error in turn)
    matches!((dev(a), dev(b)), (Some(x), Some(y)) if x == y)
}

/// Windows: the same drive letter (or share); a volume mounted in a folder counts as
/// the same, and its move just isn't quick.
#[cfg(windows)]
fn same_device(a: &Path, b: &Path) -> bool {
    let drive = |p: &Path| {
        std::fs::symlink_metadata(p).ok()?;
        let p = std::path::absolute(p).ok()?;
        match p.components().next() {
            Some(std::path::Component::Prefix(x)) => Some(x.as_os_str().to_string_lossy().to_lowercase()),
            _ => None,
        }
    };
    matches!((drive(a), drive(b)), (Some(x), Some(y)) if x == y)
}

#[cfg(not(any(unix, windows)))]
fn same_device(_a: &Path, _b: &Path) -> bool {
    false
}

/// Two sets of paths share something: one path is the other or inside it.
pub fn overlap(a: &Option<Vec<PathBuf>>, b: &Option<Vec<PathBuf>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.iter().any(|x| b.iter().any(|y| x.starts_with(y) || y.starts_with(x))),
        _ => true,
    }
}

/// `a` and `b` are the same file: `b` is `a` in other letter case on a file system that
/// ignores case (Windows, macOS), so renaming `a` to `b` overwrites nothing. On Linux
/// `x.png` and `X.png` are two files.
pub fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
    }
    #[cfg(not(unix))]
    {
        // the parents resolved (the names themselves may be links), then the names
        let resolve = |p: &Path| p.parent().and_then(|d| std::fs::canonicalize(d).ok()).zip(p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        a.file_name().map(|n| n.to_string_lossy().to_lowercase()) == b.file_name().map(|n| n.to_string_lossy().to_lowercase())
            && resolve(a).is_some_and(|x| Some(x) == resolve(b))
            && exists(a)
    }
}

/// The worker thread: runs requests strictly in order.
pub struct Worker {
    pub tx: std::sync::mpsc::Sender<Request>,
    pub cancel: Arc<AtomicBool>,
}

// (one `Done` per operation: its size doesn't matter)
#[allow(clippy::large_enum_variant)]
pub enum Event {
    Progress(Progress),
    /// `names`: a copy or move refused for names the target can't hold: the request, to
    /// send again with a rule ([`Names`]), and those items.
    Done { batch: Batch, error: Option<String>, kind: DoneKind, names: Option<(Request, Vec<PathBuf>)> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoneKind {
    Do,
    Undo,
    Redo,
}

impl Worker {
    pub fn spawn(trash: Arc<dyn TrashBin>, journal: Journal, pause: Arc<crate::pause::Pause>, below: impl Fn(&Path) -> Option<crate::index::Below> + Send + 'static, out: impl Fn(Event) + Send + 'static) -> Worker {
        let (tx, rx) = std::sync::mpsc::channel::<Request>();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::Builder::new()
            .name("ops".into())
            .spawn(move || {
                BELOW.with(|b| *b.borrow_mut() = Some(Box::new(below)));
                for req in rx {
                    c.store(false, Ordering::Relaxed);
                    let kind = match req {
                        Request::Undo(_) => DoneKind::Undo,
                        Request::Redo(_) => DoneKind::Redo,
                        _ => DoneKind::Do,
                    };
                    let mut progress = |p: &Progress| out(Event::Progress(p.clone()));
                    let mut ctx = Ctx { trash: trash.as_ref(), journal: &journal, cancel: &c, progress: &mut progress };
                    let again = matches!(req, Request::Copy { .. } | Request::Move { .. }).then(|| req.clone());
                    let hold = pause.hold(req.trashes().into_iter());
                    let slow = (!req.quick()).then(|| pause.hold_slow(&req.touches().unwrap_or_default()));
                    let (batch, error) = run(req, &mut ctx);
                    drop((hold, slow));
                    let bad = take_bad_names();
                    let names = again.filter(|_| !bad.is_empty()).map(|r| (r, bad));
                    out(Event::Done { batch, error, kind, names });
                }
            })
            .expect("spawn ops worker");
        Worker { tx, cancel }
    }
}

/// The undo stack on disk, so undo survives a restart.
pub fn undo_path() -> Option<PathBuf> {
    dirs::state_dir().or_else(dirs::data_local_dir).map(|d| d.join("lazyfile").join("undo.json"))
}

pub fn load_undo(path: Option<&Path>) -> Vec<Batch> {
    let mut stack: Vec<Batch> = path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    stack.iter_mut().for_each(|b| b.earlier = true);
    stack
}

pub fn save_undo(path: Option<&Path>, stack: &[Batch]) {
    let Some(p) = path else { return };
    let keep = &stack[stack.len().saturating_sub(100)..];
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(s) = serde_json::to_string(keep) {
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn real_paths_resolve_dots_without_windows_long_form() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("a/b")).unwrap();
        let r = real_path(&d.path().join("a/b/..")).unwrap();
        assert!(r.ends_with("a") && r.is_absolute() && r.is_dir(), "{}", r.display());
        assert_eq!(fs::canonicalize(&r).unwrap(), fs::canonicalize(d.path().join("a")).unwrap(), "the same place");
        // (Windows) no \\?\ in front, as the title and copied paths would show it
        assert!(!r.to_string_lossy().starts_with(r"\\?\"), "{}", r.display());
        assert!(real_path(&d.path().join("missing")).is_err());
    }

    struct T {
        _d: tempfile::TempDir,
        root: PathBuf,
        trash: FolderTrash,
        journal: Journal,
    }

    #[test]
    fn a_copy_stopped_part_way_keeps_what_it_copied_and_says_how_much() {
        let t = setup();
        for i in 1..=5 {
            t.write(&format!("videos/clip-00{i}.mp4"), &"x".repeat(1000));
        }
        fs::create_dir(t.p("stick")).unwrap();
        // stopped once the second file is under way
        let cancel = AtomicBool::new(false);
        let mut p = |x: &Progress| {
            if x.done >= 1500 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let mut ctx = Ctx { trash: &t.trash, journal: &t.journal, cancel: &cancel, progress: &mut p };
        let (b, e) = run(Request::Copy { sources: vec![t.p("videos")], dest: t.p("stick"), conflict: Conflict::Skip, names: Names::Refuse, under: None }, &mut ctx);
        let e = e.expect("stopped");
        // the files copied whole stay; the one being written went
        let kept: Vec<_> = fs::read_dir(t.p("stick/videos")).unwrap().flatten().map(|e| fs::metadata(e.path()).unwrap().len()).collect();
        assert!(!kept.is_empty() && kept.len() < 5 && kept.iter().all(|&n| n == 1000), "{kept:?}");
        let n = kept.len();
        assert!(e.starts_with("Stopped: ") && e.contains(&format!("{n} file")) && partial_copy(&b, Some(&e)) == Some(t.p("stick/videos")), "{e}");
        assert_eq!(fs::read_dir(t.p("videos")).unwrap().count(), 5, "the original untouched");
        // a step of its own: undo removes what was copied
        assert_eq!(b.steps.len(), 1);
        let cancel = AtomicBool::new(false);
        let mut p = |_: &Progress| {};
        let mut ctx = Ctx { trash: &t.trash, journal: &t.journal, cancel: &cancel, progress: &mut p };
        let (_, e) = run(Request::Undo(b), &mut ctx);
        assert!(e.is_none(), "{e:?}");
        assert!(!t.p("stick/videos").exists());
    }

    fn setup() -> T {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        fs::create_dir(&root).unwrap();
        let trash = FolderTrash::new(d.path().join("trash"));
        let journal = Journal::at(Some(d.path().join("journal.jsonl")));
        T { root, trash, journal, _d: d }
    }

    impl T {
        fn run(&self, req: Request) -> (Batch, Option<String>) {
            let cancel = AtomicBool::new(false);
            let mut p = |_: &Progress| {};
            let mut ctx = Ctx { trash: &self.trash, journal: &self.journal, cancel: &cancel, progress: &mut p };
            run(req, &mut ctx)
        }
        fn run_reporting(&self, req: Request) -> Vec<Progress> {
            let cancel = AtomicBool::new(false);
            let mut seen = Vec::new();
            let mut p = |x: &Progress| seen.push(x.clone());
            let mut ctx = Ctx { trash: &self.trash, journal: &self.journal, cancel: &cancel, progress: &mut p };
            let (_, e) = run(req, &mut ctx);
            assert!(e.is_none(), "{e:?}");
            seen
        }
        fn ok(&self, req: Request) -> Batch {
            let (b, e) = self.run(req);
            assert!(e.is_none(), "{e:?}");
            b
        }
        fn p(&self, rel: &str) -> PathBuf {
            self.root.join(rel)
        }
        fn write(&self, rel: &str, text: &str) {
            let p = self.p(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
        fn read(&self, rel: &str) -> String {
            fs::read_to_string(self.p(rel)).unwrap()
        }
    }

    #[test]
    fn a_resumed_copy_adds_only_whats_missing_and_undoes() {
        let t = setup();
        for i in 1..=4 {
            t.write(&format!("videos/clip-00{i}.mp4"), &format!("clip {i} ").repeat(100));
        }
        t.write("videos/2024/a.mov", "a");
        // an earlier copy stopped: clip-001 copied whole (its date kept), clip-002 an older
        // copy of another size, the rest (and the folder 2024) missing
        let same = t.p("stick/videos/clip-001.mp4");
        fs::create_dir_all(same.parent().unwrap()).unwrap();
        fs::copy(t.p("videos/clip-001.mp4"), &same).unwrap();
        let when = fs::metadata(t.p("videos/clip-001.mp4")).unwrap().modified().unwrap();
        fs::File::options().write(true).open(&same).unwrap().set_modified(when).unwrap();
        t.write("stick/videos/clip-002.mp4", "half");
        let copy = Request::Copy { sources: vec![t.p("videos")], dest: t.p("stick"), conflict: Conflict::Overwrite, names: Names::Refuse, under: None };
        // only what's missing counts: clips 2-4 and a.mov
        let seen = t.run_reporting(copy.clone());
        assert_eq!(seen.last().unwrap().total, 3 * 700 + 1, "{:?}", seen.last());
        for i in 1..=4 {
            assert_eq!(t.read(&format!("stick/videos/clip-00{i}.mp4")), t.read(&format!("videos/clip-00{i}.mp4")));
        }
        assert_eq!(t.read("stick/videos/2024/a.mov"), "a");
        // again, the same way, to see its steps (all there now: nothing to do)
        let b = t.ok(copy);
        assert!(b.steps.is_empty(), "{:?}", b.steps);
        // undone: back to what the earlier copy left (the older clip-002 from the trash)
        fs::remove_dir_all(t.p("stick")).unwrap();
        fs::create_dir_all(same.parent().unwrap()).unwrap();
        fs::copy(t.p("videos/clip-001.mp4"), &same).unwrap();
        fs::File::options().write(true).open(&same).unwrap().set_modified(when).unwrap();
        t.write("stick/videos/clip-002.mp4", "half");
        let b = t.ok(Request::Copy { sources: vec![t.p("videos")], dest: t.p("stick"), conflict: Conflict::Overwrite, names: Names::Refuse, under: None });
        assert!(!b.steps.iter().any(|s| matches!(s, Step::Copied { to, .. } if *to == same)), "clip-001 stayed");
        assert_eq!(b.steps.iter().filter(|s| matches!(s, Step::Trashed { .. })).count(), 1);
        let (_, e) = t.run(Request::Undo(b));
        assert!(e.is_none(), "{e:?}");
        let mut left: Vec<_> = fs::read_dir(t.p("stick/videos")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["clip-001.mp4", "clip-002.mp4"]);
        assert_eq!(t.read("stick/videos/clip-002.mp4"), "half");
    }

    #[test]
    fn copy_and_undo() {
        let t = setup();
        t.write("a/one.txt", "1");
        t.write("a/sub/two.txt", "2");
        fs::create_dir(t.p("b")).unwrap();
        let b = t.ok(Request::Copy { sources: vec![t.p("a")], dest: t.p("b"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert_eq!(t.read("b/a/sub/two.txt"), "2");
        assert_eq!(t.read("a/one.txt"), "1");
        let inv = t.ok(Request::Undo(b));
        assert!(!t.p("b/a").exists());
        assert!(t.p("a/one.txt").exists());
        // redo: undo the inverse
        t.ok(Request::Redo(inv));
        assert_eq!(t.read("b/a/one.txt"), "1");
    }

    #[test]
    fn sync_copies_both_ways_and_undoes_as_one() {
        let t = setup();
        t.write("l/new.txt", "new");
        t.write("l/doc.txt", "newer");
        t.write("r/doc.txt", "old");
        t.write("r/sub/only.txt", "o");
        fs::create_dir_all(t.p("l/sub")).unwrap();
        let s = |rel: &str| Stamp::of(&t.p(rel)).unwrap();
        let copies = vec![
            SyncCopy { from: t.p("l/new.txt"), to: t.p("r/new.txt"), from_was: s("l/new.txt"), to_was: None },
            SyncCopy { from: t.p("l/doc.txt"), to: t.p("r/doc.txt"), from_was: s("l/doc.txt"), to_was: Some(s("r/doc.txt")) },
            SyncCopy { from: t.p("r/sub/only.txt"), to: t.p("l/sub/only.txt"), from_was: s("r/sub/only.txt"), to_was: None },
        ];
        let b = t.ok(Request::Sync { copies: copies.clone(), moves: Vec::new() });
        assert_eq!((t.read("r/new.txt"), t.read("r/doc.txt"), t.read("l/sub/only.txt")), ("new".into(), "newer".into(), "o".into()));
        // one undo: the copies gone, the overwritten one back
        t.ok(Request::Undo(b));
        assert!(!t.p("r/new.txt").exists() && !t.p("l/sub/only.txt").exists());
        assert_eq!(t.read("r/doc.txt"), "old");
        // changed since compared: nothing is overwritten
        t.write("r/doc.txt", "edited meanwhile");
        let (_, e) = t.run(Request::Sync { copies: vec![copies[1].clone()], moves: Vec::new() });
        assert!(e.is_some_and(|e| e.contains("changed since")));
        assert_eq!(t.read("r/doc.txt"), "edited meanwhile");
    }

    #[test]
    fn sync_moves_on_one_side_and_undoes_as_one() {
        let t = setup();
        t.write("r/docs/report.txt", "report");
        t.write("r/photos/a.jpg", "a");
        t.write("l/new.txt", "new");
        fs::create_dir_all(t.p("l")).unwrap();
        let moves = vec![
            // a file into a folder that isn't there yet (made, then removed on undo)
            SyncMove { from: t.p("r/docs/report.txt"), to: t.p("r/2026/q4/report.txt"), from_was: Stamp::of(&t.p("r/docs/report.txt")) },
            // a folder as a whole
            SyncMove { from: t.p("r/photos"), to: t.p("r/archive-photos"), from_was: None },
        ];
        let copies = vec![SyncCopy { from: t.p("l/new.txt"), to: t.p("r/new.txt"), from_was: Stamp::of(&t.p("l/new.txt")).unwrap(), to_was: None }];
        let b = t.ok(Request::Sync { copies, moves: moves.clone() });
        assert_eq!((t.read("r/2026/q4/report.txt"), t.read("r/archive-photos/a.jpg"), t.read("r/new.txt")), ("report".into(), "a".into(), "new".into()));
        assert!(!t.p("r/docs/report.txt").exists() && !t.p("r/photos").exists());
        // one undo: back where they were, the folders made for them gone, the copy gone
        t.ok(Request::Undo(b));
        assert_eq!((t.read("r/docs/report.txt"), t.read("r/photos/a.jpg")), ("report".into(), "a".into()));
        assert!(!t.p("r/2026").exists() && !t.p("r/archive-photos").exists() && !t.p("r/new.txt").exists());
        // the target there meanwhile: stops, nothing moved over it
        t.write("r/archive-photos", "in the way");
        let (_, e) = t.run(Request::Sync { copies: Vec::new(), moves: vec![moves[1].clone()] });
        assert!(e.is_some_and(|e| e.contains("is there now")));
        assert!(t.p("r/photos/a.jpg").exists());
        // changed since compared: stops
        // (another length: within the same millisecond the date alone doesn't tell)
        t.write("r/docs/report.txt", "edited since");
        let (_, e) = t.run(Request::Sync { copies: Vec::new(), moves: vec![moves[0].clone()] });
        assert!(e.is_some_and(|e| e.contains("changed since")));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_copy_to_a_stick_is_over_when_it_is_written() {
        let t = setup();
        fs::create_dir(t.p("stick")).unwrap();
        // (large enough that macOS waits for the file itself)
        fs::write(t.p("photo-001.jpg"), vec![7u8; 2 << 20]).unwrap();
        let times = || crate::settle::TIMES.with(|n| n.replace(0));
        let copy = |to: &str| {
            let (_, e) = t.run(copy_of(&t, "photo-001.jpg", to, Conflict::Skip, Names::Refuse));
            assert!(e.is_none(), "{e:?}");
        };
        crate::drives::TEST_FS.with(|f| *f.borrow_mut() = Some("exfat".into()));
        times();
        copy("stick");
        assert_eq!(times(), 1);
        // nothing copied: nothing to wait for
        let (_, e) = t.run(Request::Trash { paths: vec![t.p("stick/photo-001.jpg")] });
        assert!(e.is_none() && times() == 0, "{e:?}");
    }

    #[test]
    fn copy_keeps_mtime() {
        let t = setup();
        t.write("f.txt", "x");
        let old = SystemTime::now() - Duration::from_secs(3600 * 24 * 30);
        fs::File::options().write(true).open(t.p("f.txt")).unwrap().set_modified(old).unwrap();
        fs::create_dir(t.p("d")).unwrap();
        t.ok(Request::Copy { sources: vec![t.p("f.txt")], dest: t.p("d"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        let m = fs::metadata(t.p("d/f.txt")).unwrap().modified().unwrap();
        assert!(m.duration_since(old).unwrap_or_default() < Duration::from_secs(2));
    }

    #[test]
    fn copy_into_same_folder_duplicates() {
        let t = setup();
        t.write("f.txt", "x");
        t.ok(Request::Copy { sources: vec![t.p("f.txt")], dest: t.root.clone(), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert_eq!(t.read("f (2).txt"), "x");
    }

    #[test]
    fn undo_refuses_changed_copy() {
        let t = setup();
        t.write("f.txt", "x");
        fs::create_dir(t.p("d")).unwrap();
        let b = t.ok(Request::Copy { sources: vec![t.p("f.txt")], dest: t.p("d"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        t.write("d/f.txt", "changed!");
        let (_, e) = t.run(Request::Undo(b));
        assert!(e.unwrap().contains("changed"));
        assert_eq!(t.read("d/f.txt"), "changed!");
    }

    #[test]
    fn move_and_undo() {
        let t = setup();
        t.write("f.txt", "x");
        fs::create_dir(t.p("d")).unwrap();
        let b = t.ok(Request::Move { sources: vec![t.p("f.txt")], dest: t.p("d"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert!(!t.p("f.txt").exists());
        assert_eq!(t.read("d/f.txt"), "x");
        t.ok(Request::Undo(b));
        assert_eq!(t.read("f.txt"), "x");
        assert!(!t.p("d/f.txt").exists());
    }

    #[test]
    fn move_undo_refuses_when_place_taken() {
        let t = setup();
        t.write("f.txt", "x");
        fs::create_dir(t.p("d")).unwrap();
        let b = t.ok(Request::Move { sources: vec![t.p("f.txt")], dest: t.p("d"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        t.write("f.txt", "new");
        let (_, e) = t.run(Request::Undo(b));
        assert!(e.is_some());
        assert_eq!(t.read("f.txt"), "new");
        assert_eq!(t.read("d/f.txt"), "x");
    }

    #[test]
    fn move_into_itself_refused() {
        let t = setup();
        fs::create_dir_all(t.p("a/b")).unwrap();
        let (_, e) = t.run(Request::Move { sources: vec![t.p("a")], dest: t.p("a/b"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert!(e.unwrap().contains("itself"));
        assert!(t.p("a/b").exists());
    }

    #[test]
    fn a_copy_is_checked_against_its_original() {
        let t = setup();
        t.write("a/sub/f.txt", "abc");
        t.write("a/g.txt", "x");
        fs::create_dir(t.p("d")).unwrap();
        t.ok(Request::Copy { sources: vec![t.p("a")], dest: t.p("d"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert!(same_tree(&t.p("a"), &t.p("d/a")));
        // one byte short, one file missing: not the same
        fs::write(t.p("d/a/sub/f.txt"), "ab").unwrap();
        assert!(!same_tree(&t.p("a"), &t.p("d/a")));
        fs::write(t.p("d/a/sub/f.txt"), "abc").unwrap();
        fs::remove_file(t.p("d/a/g.txt")).unwrap();
        assert!(!same_tree(&t.p("a"), &t.p("d/a")));
    }

    #[test]
    fn a_source_that_ends_early_is_no_copy() {
        let t = setup();
        t.write("short.jpg", "abc");
        t.write("full.jpg", "abcdef");
        let full = fs::metadata(t.p("full.jpg")).unwrap();
        let cancel = AtomicBool::new(false);
        let mut p = |_: &Progress| {};
        let mut ctx = Ctx { trash: &t.trash, journal: &t.journal, cancel: &cancel, progress: &mut p };
        let e = copy_file(&t.p("short.jpg"), &t.p("copy.jpg"), &full, &mut ctx).unwrap_err();
        assert!(e.to_string().contains("only 3 of 6 bytes"), "{e}");
        assert!(!t.p("copy.jpg").exists());
    }

    #[test]
    #[cfg(unix)]
    fn copy_into_a_link_to_inside_itself_refused() {
        let t = setup();
        t.write("a/sub/f.txt", "x");
        std::os::unix::fs::symlink(t.p("a/sub"), t.p("into")).unwrap();
        let (_, err) = t.run(Request::Copy { sources: vec![t.p("a")], dest: t.p("into"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert!(err.is_some_and(|e| e.contains("into itself")));
        assert!(!t.p("a/sub/a").exists(), "nothing copied");
    }

    #[test]
    fn conflicts() {
        let t = setup();
        t.write("f.txt", "new");
        t.write("d/f.txt", "older");
        let src = vec![t.p("f.txt")];
        assert_eq!(clashes(&src, &t.p("d"), None), vec![t.p("d/f.txt")]);
        t.ok(Request::Copy { sources: src.clone(), dest: t.p("d"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert_eq!(t.read("d/f.txt"), "older");
        t.ok(Request::Copy { sources: src.clone(), dest: t.p("d"), conflict: Conflict::KeepBoth, names: Names::Refuse, under: None });
        assert_eq!(t.read("d/f (2).txt"), "new");
        let b = t.ok(Request::Copy { sources: src.clone(), dest: t.p("d"), conflict: Conflict::Overwrite, names: Names::Refuse, under: None });
        assert_eq!(t.read("d/f.txt"), "new");
        // undo: the copy goes, the old file comes back from the trash
        t.ok(Request::Undo(b));
        assert_eq!(t.read("d/f.txt"), "older");
    }

    #[test]
    fn outermost_leaves_out_what_is_inside_another() {
        let p: Vec<PathBuf> = ["a/b/c.txt", "a/b", "a/bc", "d/e.txt", "a/b/x/y"].iter().map(PathBuf::from).collect();
        let left: Vec<&PathBuf> = outermost(&p).collect();
        assert_eq!(left, [Path::new("a/b"), Path::new("a/bc"), Path::new("d/e.txt")]);
    }

    #[test]
    fn trashing_skips_what_is_gone_and_stops_at_other_errors() {
        let t = setup();
        t.write("a.txt", "a");
        t.write("b.txt", "b");
        let paths = vec![t.p("a.txt"), t.p("gone.txt"), t.p("no/such/folder.txt"), t.p("a.txt/below"), t.p("b.txt")];
        let b = t.ok(Request::Trash { paths });
        assert_eq!(b.steps.len(), 2);
        assert_eq!(b.missing, [t.p("gone.txt"), t.p("no/such/folder.txt")], "(below a.txt: goes with it)");
        assert_eq!(b.note.as_deref(), Some("2 no longer there, skipped"));
        assert!(!t.p("a.txt").exists() && !t.p("b.txt").exists());
        let journal = fs::read_to_string(t._d.path().join("journal.jsonl")).unwrap();
        assert_eq!(journal.matches("\"skipped\"").count(), 2);
        t.ok(Request::Undo(b));
        assert_eq!((t.read("a.txt"), t.read("b.txt")), ("a".into(), "b".into()));
        // nothing there at all: said as an error
        let (b, e) = t.run(Request::Trash { paths: vec![t.p("x"), t.p("y")] });
        assert!(b.steps.is_empty() && b.missing.len() == 2);
        assert!(e.unwrap().contains("none of the 2"));
    }

    #[cfg(unix)]
    #[test]
    fn trashing_a_dangling_link_trashes_the_link() {
        let t = setup();
        std::os::unix::fs::symlink(t.p("nowhere"), t.p("link")).unwrap();
        let b = t.ok(Request::Trash { paths: vec![t.p("link")] });
        assert!(b.missing.is_empty() && !exists(&t.p("link")));
    }

    #[test]
    fn trash_and_restore() {
        let t = setup();
        t.write("f.txt", "x");
        let b = t.ok(Request::Trash { paths: vec![t.p("f.txt")] });
        assert!(!t.p("f.txt").exists());
        t.ok(Request::Undo(b));
        assert_eq!(t.read("f.txt"), "x");
    }

    #[test]
    fn zip_checks_then_trashes_and_undo_brings_the_folder_back() {
        let t = setup();
        t.write("photos/2026/a.jpg", "jpeg bytes");
        t.write("photos/notes.txt", "notes notes notes");
        let b = t.ok(Request::Zip { folders: vec![t.p("photos")], keep: false });
        assert!(!t.p("photos").exists(), "the folder went to the trash");
        assert!(t.p("photos.zip").exists() && !t.p("photos.zip.part").exists());
        let mut z = zip::ZipArchive::new(fs::File::open(t.p("photos.zip")).unwrap()).unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut z.by_name("photos/notes.txt").unwrap(), &mut s).unwrap();
        assert_eq!(s, "notes notes notes");
        drop(z);
        // undo: the folder back, the zip in the trash; redo: the other way again
        let u = t.ok(Request::Undo(b.clone()));
        assert_eq!(t.read("photos/2026/a.jpg"), "jpeg bytes");
        assert!(!t.p("photos.zip").exists());
        t.ok(Request::Redo(u));
        assert!(!t.p("photos").exists() && t.p("photos.zip").exists());
    }

    #[test]
    fn zip_refuses_files_a_taken_name_and_undo_over_a_changed_zip() {
        let t = setup();
        t.write("f.txt", "x");
        assert!(t.run(Request::Zip { folders: vec![t.p("f.txt")], keep: false }).1.is_some(), "only folders");
        t.write("p/a", "1");
        t.write("p.zip", "mine");
        assert!(t.run(Request::Zip { folders: vec![t.p("p")], keep: false }).1.is_some());
        assert_eq!(t.read("p.zip"), "mine", "not overwritten");
        assert!(t.p("p/a").exists(), "the folder stays");
        fs::remove_file(t.p("p.zip")).unwrap();
        let b = t.ok(Request::Zip { folders: vec![t.p("p")], keep: false });
        // the zip changed since: undo brings the folder back, then refuses to remove the
        // zip (nothing is lost)
        fs::write(t.p("p.zip"), "changed").unwrap();
        assert!(t.run(Request::Undo(b)).1.is_some());
        assert_eq!(t.read("p.zip"), "changed");
        assert_eq!(t.read("p/a"), "1");
    }

    #[test]
    fn deleting_a_folder_reports_each_file_and_stops_inside_it() {
        let t = setup();
        std::fs::create_dir_all(t.p("big/in")).unwrap();
        for i in 0..10 {
            std::fs::write(t.p(&format!("big/in/{i}")), "x").unwrap();
        }
        // stopped after the fourth file
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let mut p = |x: &Progress| {
            seen.push((x.done, x.total));
            if x.done == 4 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let mut ctx = Ctx { trash: &t.trash, journal: &t.journal, cancel: &cancel, progress: &mut p };
        let (b, e) = run(Request::Delete { paths: vec![t.p("big")], files: 10 }, &mut ctx);
        assert!(b.steps.is_empty(), "it isn't gone");
        assert!(e.unwrap().starts_with("Stopped: 4 files are already gone for good"));
        assert_eq!(seen.last(), Some(&(4, 10)));
        assert_eq!(std::fs::read_dir(t.p("big/in")).unwrap().count(), 6);
        let log = std::fs::read_to_string(t.journal.path.as_ref().unwrap()).unwrap();
        assert!(log.contains("\"partly\"") && log.contains("\"files_gone\":4"), "{log}");
        // then all of it
        let seen = t.run_reporting(Request::Delete { paths: vec![t.p("big")], files: 6 });
        assert_eq!(seen.last().map(|p| p.done), Some(6));
        assert!(!t.p("big").exists());
    }

    #[test]
    fn trashing_reports_the_items() {
        let t = setup();
        for n in ["one", "two", "three"] {
            std::fs::write(t.p(n), "x").unwrap();
        }
        let seen = t.run_reporting(Request::Trash { paths: ["one", "two", "three"].map(|n| t.p(n)).to_vec() });
        assert_eq!(seen.last().map(|p| (p.done, p.total)), Some((3, 3)));
    }

    #[test]
    fn delete_is_not_undoable() {
        let t = setup();
        t.write("f.txt", "x");
        let b = t.ok(Request::Delete { paths: vec![t.p("f.txt")], files: 0 });
        assert!(!b.undoable());
        assert!(!t.p("f.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn chmod_undo_redo_and_never_through_links() {
        use std::os::unix::fs::PermissionsExt;
        let t = setup();
        let mode = |rel: &str| fs::symlink_metadata(t.p(rel)).unwrap().permissions().mode() & 0o7777;
        let set = |rel: &str, m: u32| fs::set_permissions(t.p(rel), fs::Permissions::from_mode(m)).unwrap();
        t.write("run.sh", "#!/bin/sh");
        t.write("notes.txt", "n");
        set("run.sh", 0o644);
        set("notes.txt", 0o644);
        std::os::unix::fs::symlink(t.p("notes.txt"), t.p("link")).unwrap();
        let req = |paths: &[&str], spec: &str, recursive| Request::Chmod { paths: paths.iter().map(|p| t.p(p)).collect(), spec: spec.into(), recursive };
        let b = t.ok(req(&["run.sh", "link"], "u+x", false));
        assert_eq!(mode("run.sh"), 0o744);
        assert_eq!(mode("notes.txt"), 0o644, "a link is left alone, its target too");
        assert!(matches!(&b.steps[..], [Step::Chmoded { from: 0o644, to: 0o744, .. }]));
        let u = t.ok(Request::Undo(b.clone()));
        assert_eq!(mode("run.sh"), 0o644);
        t.ok(Request::Redo(u));
        assert_eq!(mode("run.sh"), 0o744);
        // changed by someone else since: undo refuses
        set("run.sh", 0o700);
        let (_, e) = t.run(Request::Undo(b));
        assert!(e.unwrap().contains("changed meanwhile"));
        assert_eq!(mode("run.sh"), 0o700);
        // nothing to change: no step
        assert!(t.ok(req(&["notes.txt"], "644", false)).steps.is_empty());
        // a mistake: nothing happens
        assert!(t.run(req(&["notes.txt"], "u+q", false)).1.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn chmod_r_with_x_and_a_folder_closed_last() {
        use std::os::unix::fs::PermissionsExt;
        let t = setup();
        let mode = |rel: &str| fs::symlink_metadata(t.p(rel)).unwrap().permissions().mode() & 0o7777;
        t.write("tree/a.txt", "a");
        t.write("tree/sub/b.sh", "b");
        fs::set_permissions(t.p("tree/a.txt"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(t.p("tree/sub/b.sh"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(t.p("tree/sub"), fs::Permissions::from_mode(0o700)).unwrap();
        let b = t.ok(Request::Chmod { paths: vec![t.p("tree")], spec: "go+rX".into(), recursive: true });
        assert_eq!(mode("tree/a.txt") & 0o077, 0o044, "a file nobody runs: readable, not executable");
        assert_eq!(mode("tree/sub/b.sh") & 0o077, 0o055, "a script: runnable by all");
        assert_eq!(mode("tree/sub") & 0o077, 0o055, "folders: enterable");
        t.ok(Request::Undo(b));
        assert_eq!(mode("tree/sub"), 0o700);
        assert_eq!(mode("tree/a.txt"), 0o600);
        // taking your own way in away: the contents first, then the folder
        let b = t.ok(Request::Chmod { paths: vec![t.p("tree/sub")], spec: "u-x".into(), recursive: true });
        assert!(matches!(b.steps.last(), Some(Step::Chmoded { path, .. }) if path.ends_with("sub")), "the folder last");
        t.ok(Request::Undo(b));
        assert_eq!(mode("tree/sub"), 0o700);
        assert_eq!(mode("tree/sub/b.sh"), 0o700);
    }

    #[test]
    fn create_and_undo() {
        let t = setup();
        let b = t.ok(Request::Create { path: t.p("new"), dir: true });
        assert!(t.p("new").is_dir());
        t.ok(Request::Undo(b.clone()));
        assert!(!t.p("new").exists());
        // with content put into it since: goes to the trash, not lost
        let b = t.ok(Request::Create { path: t.p("new"), dir: true });
        t.write("new/inside.txt", "keep");
        t.ok(Request::Undo(b));
        assert!(!t.p("new").exists());
        assert!(fs::read_dir(&t.trash.dir).unwrap().count() == 1);
    }

    #[test]
    fn rename_swap() {
        let t = setup();
        t.write("a", "A");
        t.write("b", "B");
        let b = t.ok(Request::Rename { pairs: vec![(t.p("a"), t.p("b")), (t.p("b"), t.p("a"))] });
        assert_eq!(t.read("a"), "B");
        assert_eq!(t.read("b"), "A");
        t.ok(Request::Undo(b));
        assert_eq!(t.read("a"), "A");
    }

    #[test]
    fn rename_refuses_existing_and_duplicates() {
        let t = setup();
        t.write("a", "A");
        t.write("b", "B");
        t.write("c", "C");
        let (_, e) = t.run(Request::Rename { pairs: vec![(t.p("a"), t.p("c"))] });
        assert!(e.unwrap().contains("exists"));
        let (_, e) = t.run(Request::Rename { pairs: vec![(t.p("a"), t.p("x")), (t.p("b"), t.p("x"))] });
        assert!(e.unwrap().contains("two items"));
        assert_eq!(t.read("a"), "A");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_copied_as_links() {
        let t = setup();
        t.write("target/big.txt", "data");
        fs::create_dir(t.p("d")).unwrap();
        std::os::unix::fs::symlink(t.p("target"), t.p("link")).unwrap();
        t.ok(Request::Copy { sources: vec![t.p("link")], dest: t.p("d"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert!(fs::symlink_metadata(t.p("d/link")).unwrap().file_type().is_symlink());
    }

    #[test]
    fn journal_written() {
        let t = setup();
        t.write("f.txt", "x");
        t.ok(Request::Trash { paths: vec![t.p("f.txt")] });
        let j = fs::read_to_string(t.journal.path.as_ref().unwrap()).unwrap();
        let events: Vec<&str> = j.lines().map(|l| if l.contains("\"step\"") { "step" } else if l.contains("\"ok\"") { "ok" } else { "other" }).collect();
        // the step is journaled before its result
        let s = events.iter().position(|e| *e == "step").unwrap();
        let o = events.iter().position(|e| *e == "ok").unwrap();
        assert!(s < o);
    }

    #[test]
    fn save_is_checked_journaled_and_undoable() {
        let t = setup();
        let f = t.p("notes.md");
        // different lengths: the stamps differ even within one millisecond
        fs::write(&f, "old text\n").unwrap();
        let expect = Stamp::of(&f).unwrap();
        let b = t.ok(Request::Write { path: f.clone(), content: b"new\n".to_vec(), expect });
        assert_eq!(fs::read_to_string(&f).unwrap(), "new\n");
        assert!(matches!(&b.steps[..], [Step::Rewrote { .. }]));
        // undo: the old content back
        let u = t.ok(Request::Undo(b.clone()));
        assert_eq!(fs::read_to_string(&f).unwrap(), "old text\n");
        // redo
        t.ok(Request::Redo(u));
        assert_eq!(fs::read_to_string(&f).unwrap(), "new\n");
        // changed on disk since loading: refused, nothing written
        let (_, e) = t.run(Request::Write { path: f.clone(), content: b"other".to_vec(), expect });
        assert!(e.is_some_and(|e| e.contains("changed on disk")));
        assert_eq!(fs::read_to_string(&f).unwrap(), "new\n");
        // no temporary file left beside it
        assert_eq!(fs::read_dir(&t.root).unwrap().count(), 1);
    }

    #[test]
    fn several_saves_of_a_file_are_undone_one_by_one() {
        let t = setup();
        let f = t.p("a.txt");
        let wait = || std::thread::sleep(Duration::from_millis(5));
        let text = || fs::read_to_string(&f).unwrap();
        // (all as long: only the date tells them apart)
        fs::write(&f, "one").unwrap();
        let save = |s: &str| {
            wait();
            t.ok(Request::Write { path: f.clone(), content: s.as_bytes().to_vec(), expect: Stamp::of(&f).unwrap() })
        };
        let (two, six, ten) = (save("two"), save("six"), save("ten"));
        let undo = |b: &Batch| {
            wait();
            t.ok(Request::Undo(b.clone()))
        };
        let (a, b) = (undo(&ten), undo(&six));
        assert_eq!(text(), "two");
        // on and back again
        let (six, ten) = (undo(&b), undo(&a));
        assert_eq!(text(), "ten");
        undo(&ten);
        undo(&six);
        undo(&two);
        assert_eq!(text(), "one");
        // but not over what something else wrote in between
        let (two, six) = (save("two"), save("six"));
        undo(&six);
        wait();
        fs::write(&f, "new").unwrap();
        assert!(t.run(Request::Undo(two)).1.is_some_and(|e| e.contains("changed since it was saved")));
        assert_eq!(text(), "new");
    }

    #[test]
    fn undoing_a_save_refuses_when_changed_since() {
        let t = setup();
        let f = t.p("a.txt");
        fs::write(&f, "one").unwrap();
        let b = t.ok(Request::Write { path: f.clone(), content: b"two".to_vec(), expect: Stamp::of(&f).unwrap() });
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&f, "three!").unwrap();
        let (_, e) = t.run(Request::Undo(b));
        assert!(e.is_some_and(|e| e.contains("changed since it was saved")));
        assert_eq!(fs::read_to_string(&f).unwrap(), "three!");
    }

    #[test]
    fn undo_stack_persists() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("undo.json");
        let mut b = Batch::new("Move 1 item");
        b.steps.push(Step::Moved { from: "/a".into(), to: "/b".into() });
        save_undo(Some(&p), &[b]);
        let back = load_undo(Some(&p));
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].steps[0], Step::Moved { from: "/a".into(), to: "/b".into() });
    }

    #[test]
    fn progress_names_the_item_and_never_goes_back() {
        let t = setup();
        let big = "x".repeat(300_000);
        for i in 0..3 {
            for j in 0..40 {
                t.write(&format!("src/item{i}/f{j}.bin"), &big);
            }
        }
        fs::create_dir(t.p("out")).unwrap();
        let sources = (0..3).map(|i| t.p(&format!("src/item{i}"))).collect();
        let seen = t.run_reporting(Request::Copy { sources, dest: t.p("out"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        let mut last_done = 0;
        let mut started = false;
        for p in &seen {
            started |= !p.current.is_empty();
            assert!(!started || !p.current.is_empty(), "a report without the item's name");
            assert!(p.done >= last_done, "bytes done went back: {} after {}", p.done, last_done);
            last_done = p.done;
        }
        let names: Vec<&str> = seen.iter().map(|p| p.current.as_str()).collect();
        assert!(names.contains(&"item0") && names.contains(&"item2"));
    }

    #[test]
    fn what_requests_touch_and_which_are_quick() {
        let t = setup();
        t.write("a/x.txt", "x");
        fs::create_dir(t.p("b")).unwrap();
        let copy = Request::Copy { sources: vec![t.p("a/x.txt")], dest: t.p("b"), conflict: Conflict::Skip, names: Names::Refuse, under: None };
        assert_eq!(copy.touches(), Some(vec![t.p("a/x.txt"), t.p("b/x.txt")]));
        let in_b = Some(vec![t.p("b/other.txt")]);
        assert!(!overlap(&copy.touches(), &in_b), "another name in the same folder is free");
        assert!(overlap(&copy.touches(), &Some(vec![t.p("a")])), "the folder holding a source isn't");
        assert!(overlap(&copy.touches(), &Request::Undo(Batch::new("x")).touches()), "undo touches anything");
        assert!(Request::Move { sources: vec![t.p("a/x.txt")], dest: t.p("b"), conflict: Conflict::Skip, names: Names::Refuse, under: None }.quick());
        assert!(!copy.quick());
        assert!(!Request::Move { sources: vec![t.p("gone")], dest: t.p("b"), conflict: Conflict::Skip, names: Names::Refuse, under: None }.quick());
    }

    #[cfg(unix)]
    #[test]
    fn names_a_fat_drive_cant_hold_are_asked_about() {
        let t = setup();
        // a Mac folder's custom icon file ends in a carriage return; ':' FAT has no room for
        t.write("src/Icon\r", "icon");
        t.write("src/ok.txt", "fine");
        t.write("src/deep/a:b.txt", "colon");
        t.write("stick/.keep", "");
        crate::drives::TEST_FS.with(|f| *f.borrow_mut() = Some("exfat".into()));
        let copy = |names| Request::Copy { sources: vec![t.p("src")], dest: t.p("stick"), conflict: Conflict::Skip, names, under: None };
        // refused: nothing copied, the paths told (what can't be seen made visible)
        let (_, e) = t.run(copy(Names::Refuse));
        let bad = take_bad_names();
        assert!(e.as_ref().is_some_and(|e| e.contains("can't hold 2 names") && e.contains("Icon\\r")), "{e:?}");
        assert_eq!(bad.len(), 2);
        assert!(!t.p("stick/src").exists(), "nothing copied");
        // skipped: the rest copied, said in the note
        let b = t.ok(copy(Names::Skip));
        assert!(t.p("stick/src/ok.txt").exists() && !t.p("stick/src/Icon\r").exists() && !t.p("stick/src/deep/a:b.txt").exists());
        assert!(b.note.as_ref().is_some_and(|n| n.contains("2 items")), "{:?}", b.note);
        std::fs::remove_dir_all(t.p("stick/src")).unwrap();
        // replaced: with _, and a free name when that is taken
        t.write("src/Icon_", "taken");
        let b = t.ok(copy(Names::Replace));
        assert_eq!(std::fs::read_to_string(t.p("stick/src/Icon_")).unwrap(), "taken");
        assert_eq!(std::fs::read_to_string(t.p("stick/src/Icon_ (2)")).unwrap(), "icon");
        assert!(t.p("stick/src/deep/a_b.txt").exists());
        assert!(b.note.as_ref().is_some_and(|n| n.contains("with _")), "{:?}", b.note);
        // undone like any copy
        t.ok(Request::Undo(b));
        assert!(!t.p("stick/src").exists());
        // (a move to another drive refuses both: its copy is checked against the original
        // before that goes; one drive here, so a move is a rename and nothing to check)
        crate::drives::TEST_FS.with(|f| *f.borrow_mut() = None);
    }

    #[test]
    fn a_folder_is_copied_by_name_and_says_where_it_is() {
        let t = setup();
        for f in ["v/b/2.txt", "v/a/1.txt", "v/c.txt", "v/b/1.txt"] {
            t.write(f, "x");
        }
        fs::create_dir(t.p("out")).unwrap();
        let seen = t.run_reporting(Request::Copy { sources: vec![t.p("v")], dest: t.p("out"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        let mut within: Vec<PathBuf> = seen.iter().map(|p| p.within.clone()).filter(|w| !w.as_os_str().is_empty()).collect();
        within.dedup();
        // depth first, by name: what sorts before the file being copied is done
        assert_eq!(within, ["a/1.txt", "b/1.txt", "b/2.txt", "c.txt"].map(PathBuf::from));
    }

    #[test]
    fn a_big_copy_says_how_far_its_counting_got() {
        let t = setup();
        for i in 0..1200 {
            t.write(&format!("big/f{i:04}.txt"), "x");
        }
        fs::create_dir(t.p("out")).unwrap();
        let seen = t.run_reporting(Request::Copy { sources: vec![t.p("big")], dest: t.p("out"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert!(seen.iter().any(|p| p.label.contains("Copy 1 folder · counting… 999 files")), "{:?}", seen.iter().map(|p| &p.label).take(3).collect::<Vec<_>>());
        assert!(t.p("out/big/f1199.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_be_written_is_refused_before_anything_is_counted() {
        use std::os::unix::fs::PermissionsExt;
        let t = setup();
        t.write("src/a.txt", "x");
        fs::create_dir(t.p("locked")).unwrap();
        fs::set_permissions(t.p("locked"), fs::Permissions::from_mode(0o555)).unwrap();
        // (root may write anywhere: nothing to see then)
        if crate::drives::cant_write(&t.p("locked")).is_some() {
            let (_, err) = t.run(Request::Copy { sources: vec![t.p("src")], dest: t.p("locked"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
            assert!(err.as_deref().is_some_and(|e| e.contains("no permission to write")), "{err:?}");
        }
        fs::set_permissions(t.p("locked"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(crate::drives::cant_write(&t.p("locked")).is_none());
    }

    #[test]
    fn items_from_several_folders_keep_their_folders() {
        let t = setup();
        for f in ["reviews/a 2001/rating.txt", "reviews/b 2002/rating.txt", "reviews/c/deep/rating.txt", "reviews/c/deep/other.txt"] {
            t.write(f, f);
        }
        let src: Vec<PathBuf> = ["reviews/a 2001/rating.txt", "reviews/b 2002/rating.txt", "reviews/c/deep/rating.txt"].map(|f| t.p(f)).to_vec();
        // from the folder holding the one they share: that one is made too
        assert_eq!(keep_from(&src), Some(t.root.clone()));
        assert_eq!(keep_from(&src[..1]), None, "one folder: nothing to keep");
        // a folder there already is used (and stays when undone)
        t.write("out/reviews/b 2002/notes.txt", "mine");
        let under = keep_from(&src);
        assert_eq!(clashes(&src, &t.p("out"), under.as_deref()), Vec::<PathBuf>::new());
        let b = t.ok(Request::Copy { sources: src.clone(), dest: t.p("out"), conflict: Conflict::Skip, names: Names::Refuse, under: under.clone() });
        for f in ["a 2001/rating.txt", "b 2002/rating.txt", "c/deep/rating.txt"] {
            assert_eq!(fs::read_to_string(t.p(&format!("out/reviews/{f}"))).unwrap(), format!("reviews/{f}"));
        }
        assert!(!t.p("out/reviews/c/deep/other.txt").exists(), "only what was selected");
        // copied again: clashes found where they go
        assert_eq!(clashes(&src, &t.p("out"), under.as_deref()).len(), 3);
        // undone: the copies and the folders made for them; what was there stays
        t.ok(Request::Undo(b));
        assert!(!t.p("out/reviews/a 2001").exists() && !t.p("out/reviews/c").exists());
        assert!(t.p("out/reviews/b 2002/notes.txt").exists());
        assert!(!t.p("out/reviews/b 2002/rating.txt").exists());
        // a move: the same places, the originals gone
        t.ok(Request::Move { sources: src.clone(), dest: t.p("out"), conflict: Conflict::Skip, names: Names::Refuse, under });
        assert!(t.p("out/reviews/c/deep/rating.txt").exists() && !t.p("reviews/c/deep/rating.txt").exists());
        assert!(t.p("reviews/c/deep/other.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_kept_folder_a_fat_drive_cant_name_is_asked_about() {
        let t = setup();
        t.write("r/what?/x.txt", "x");
        t.write("r/fine/y.txt", "y");
        t.write("stick/.keep", "");
        crate::drives::TEST_FS.with(|f| *f.borrow_mut() = Some("exfat".into()));
        let src = vec![t.p("r/what?/x.txt"), t.p("r/fine/y.txt")];
        let copy = |names| Request::Copy { sources: src.clone(), dest: t.p("stick"), conflict: Conflict::Skip, names, under: keep_from(&src) };
        let (_, e) = t.run(copy(Names::Refuse));
        assert_eq!(take_bad_names(), [t.p("r/what?")]);
        assert!(e.is_some() && !t.p("stick/r").exists());
        t.ok(copy(Names::Replace));
        assert!(t.p("stick/r/what_/x.txt").exists() && t.p("stick/r/fine/y.txt").exists());
        crate::drives::TEST_FS.with(|f| *f.borrow_mut() = None);
    }

    #[test]
    fn packing_says_which_item_and_where_in_it() {
        let t = setup();
        for f in ["a/z.txt", "a/b/1.txt", "c/2.txt"] {
            t.write(f, f);
        }
        let seen = t.run_reporting(Request::Pack { sources: vec![t.p("a"), t.p("c")], to: t.p("out.zip"), keep: true });
        let mut at: Vec<(String, PathBuf)> = seen.iter().filter(|p| !p.within.as_os_str().is_empty()).map(|p| (p.current.clone(), p.within.clone())).collect();
        at.dedup();
        // each item named as it's packed; inside, by name and depth first
        assert_eq!(at, [("a".into(), "b/1.txt".into()), ("a".into(), "z.txt".into()), ("c".into(), "2.txt".into())]);
        // zipping a folder too
        let seen = t.run_reporting(Request::Zip { folders: vec![t.p("c")], keep: true });
        assert!(seen.iter().any(|p| p.current == "c" && p.within == Path::new("2.txt")));
    }

    /// The running thread's index remembers `files` (path below the root, size) and the
    /// folders they are in.
    fn remember(t: &T, files: &[(&str, u64)]) {
        let mut ix = crate::index::Index::load(&t.root, &t.p("none.gz"));
        let mut dirs: std::collections::BTreeMap<PathBuf, crate::index::Dir> = Default::default();
        for (f, size) in files {
            let f = Path::new(f);
            let rec = crate::index::FileRec { name: f.file_name().unwrap().to_string_lossy().into_owned(), size: *size, mtime: 1 };
            dirs.entry(f.parent().unwrap().into()).or_default().files.push(rec);
            for d in f.ancestors().skip(1).take_while(|d| d.parent().is_some_and(|p| p != Path::new(""))) {
                let name = d.file_name().unwrap().to_string_lossy().into_owned();
                let up = dirs.entry(d.parent().unwrap().into()).or_default();
                if !up.subdirs.contains(&name) {
                    up.subdirs.push(name);
                }
            }
        }
        // (the deepest first, as the scanner does)
        for (rel, d) in dirs.into_iter().rev() {
            ix.update(&rel, d);
        }
        BELOW.with(|b| *b.borrow_mut() = Some(Box::new(move |p: &Path| ix.below(ix.rel(p)?, p))));
    }

    fn copy_of(t: &T, from: &str, to: &str, conflict: Conflict, names: Names) -> Request {
        Request::Copy { sources: vec![t.p(from)], dest: t.p(to), conflict, names, under: None }
    }

    #[test]
    fn a_copy_starts_from_the_index_and_corrects_its_total() {
        let t = setup();
        fs::create_dir(t.p("out")).unwrap();
        // changed since the index was made: grown, new, a folder gone, a new one
        for (f, n) in [("big/a/1.jpg", 100), ("big/a/new.jpg", 50), ("big/b/2.jpg", 10), ("big/z/3.jpg", 7)] {
            t.write(f, &"x".repeat(n));
        }
        remember(&t, &[("big/a/1.jpg", 40), ("big/b/2.jpg", 10), ("big/gone/deep/x.jpg", 1000), ("big/gone/y.jpg", 5)]);
        let seen = t.run_reporting(copy_of(&t, "big", "out", Conflict::Skip, Names::Refuse));
        assert!(!seen.iter().any(|p| p.label.contains("counting")));
        assert!(seen[0].about && seen[0].total == 1055, "{:?}", seen[0]);
        let last = seen.last().unwrap();
        assert_eq!((last.done, last.total, last.about), (167, 167, false), "all read: exact");
        assert!(seen.iter().all(|p| p.done <= p.total));
        assert!(t.p("out/big/z/3.jpg").exists() && t.p("out/big/a/new.jpg").exists());
    }

    #[test]
    fn a_folder_not_all_in_the_index_is_counted() {
        let t = setup();
        fs::create_dir(t.p("out")).unwrap();
        t.write("big/a/1.jpg", "123");
        t.write("small/2.jpg", "12");
        let mut ix = crate::index::Index::load(&t.root, &t.p("none.gz"));
        ix.update(Path::new("big"), crate::index::Dir { mtime: 1, files: vec![], subdirs: vec!["a".into()] });
        BELOW.with(|b| *b.borrow_mut() = Some(Box::new(move |p: &Path| ix.below(ix.rel(p)?, p))));
        let seen = t.run_reporting(copy_of(&t, "big", "out", Conflict::Skip, Names::Refuse));
        assert!(seen.iter().all(|p| !p.about && p.total == 3));
        // a move counts too: it can't be stopped by what an index didn't know
        remember(&t, &[("small/2.jpg", 99)]);
        let (_, e) = t.run(Request::Move { sources: vec![t.p("small")], dest: t.p("out"), conflict: Conflict::Skip, names: Names::Refuse, under: None });
        assert!(e.is_none() && GUESS.with(|g| g.borrow().is_none()));
    }

    #[test]
    #[cfg(unix)]
    fn a_name_the_index_did_not_know_stops_the_copy_and_it_can_go_on() {
        let t = setup();
        fs::create_dir(t.p("stick")).unwrap();
        t.write("r/a/1.jpg", "1");
        t.write("r/b/what?.jpg", "22");
        t.write("r/b/z.jpg", "333");
        crate::drives::TEST_FS.with(|f| *f.borrow_mut() = Some("exfat".into()));
        // known: asked before anything is copied (one that has a good name by now isn't)
        remember(&t, &[("r/a/1.jpg", 1), ("r/a/old?.jpg", 1), ("r/b/what?.jpg", 2)]);
        let (b, e) = t.run(copy_of(&t, "r", "stick", Conflict::Skip, Names::Refuse));
        assert!(e.is_some() && b.steps.is_empty() && !t.p("stick/r").exists());
        assert_eq!(take_bad_names(), [t.p("r/b/what?.jpg")]);
        // not known: said when the copy gets there, before that folder; the rest stays
        remember(&t, &[("r/a/1.jpg", 1), ("r/b/z.jpg", 3)]);
        let (b, e) = t.run(copy_of(&t, "r", "stick", Conflict::Skip, Names::Refuse));
        let e = e.unwrap();
        assert!(e.contains("what?.jpg") && partial_copy(&b, Some(&e)) == Some(t.p("stick/r")), "{e}");
        assert!(t.p("stick/r/a/1.jpg").exists() && !t.p("stick/r/b/z.jpg").exists());
        // copied again, going on: the names are asked about, then left out or changed
        let (_, e) = t.run(copy_of(&t, "r", "stick", Conflict::Overwrite, Names::Refuse));
        assert!(e.is_some() && take_bad_names() == [t.p("r/b/what?.jpg")]);
        t.ok(copy_of(&t, "r", "stick", Conflict::Overwrite, Names::Skip));
        assert!(t.p("stick/r/b/z.jpg").exists() && fs::read_dir(t.p("stick/r/b")).unwrap().count() == 1);
        t.ok(copy_of(&t, "r", "stick", Conflict::Overwrite, Names::Replace));
        t.ok(copy_of(&t, "r", "stick", Conflict::Overwrite, Names::Replace));
        let mut names: Vec<_> = fs::read_dir(t.p("stick/r/b")).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["what_.jpg", "z.jpg"], "once, not again with a number");
        // left out from the start: the total doesn't wait for it
        remember(&t, &[("r/a/1.jpg", 1), ("r/b/what?.jpg", 2), ("r/b/z.jpg", 3)]);
        fs::create_dir(t.p("other")).unwrap();
        let seen = t.run_reporting(copy_of(&t, "r", "other", Conflict::Skip, Names::Skip));
        let last = seen.last().unwrap();
        assert_eq!((last.done, last.total, last.about), (4, 4, false));
        crate::drives::TEST_FS.with(|f| *f.borrow_mut() = None);
    }

    #[test]
    fn a_large_file_says_how_far_it_is() {
        let t = setup();
        fs::create_dir(t.p("out")).unwrap();
        t.write("v/a.mp4", &"x".repeat(4 << 20));
        t.write("v/b.txt", "x");
        let seen = t.run_reporting(copy_of(&t, "v", "out", Conflict::Skip, Names::Refuse));
        let of: Vec<u64> = seen.iter().filter(|p| p.file.1 == 4 << 20).map(|p| p.file.0 >> 20).collect();
        assert_eq!(of, [1, 2, 3, 4]);
        assert_eq!(seen.last().unwrap().file, (0, 0), "a small one doesn't");
    }

    /// `x/` and `there/x/`: one file the same, one that differs, one only on each side.
    fn two_sides(t: &T) {
        for (f, text) in [("x/same.txt", "same"), ("x/sub/differs.txt", "new one"), ("x/sub/new.txt", "n"), ("there/x/sub/differs.txt", "old"), ("there/x/only.txt", "theirs")] {
            t.write(f, text);
        }
        fs::copy(t.p("x/same.txt"), t.p("there/x/same.txt")).unwrap();
        let when = fs::metadata(t.p("x/same.txt")).unwrap().modified().unwrap();
        fs::File::options().write(true).open(t.p("there/x/same.txt")).unwrap().set_modified(when).unwrap();
    }

    /// Every file below, with its text.
    fn tree(p: &Path) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut stack = vec![p.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                if e.path().is_dir() { stack.push(e.path()) } else { out.push((e.path().strip_prefix(p).unwrap().to_string_lossy().replace('\\', "/"), fs::read_to_string(e.path()).unwrap())) }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn folders_are_merged_and_undone_whichever_way() {
        for (moving, both) in [(false, false), (false, true), (true, false), (true, true)] {
            let t = setup();
            two_sides(&t);
            let before = tree(&t.root);
            let conflict = if both { Conflict::KeepBoth } else { Conflict::Overwrite };
            let (sources, dest, names) = (vec![t.p("x")], t.p("there"), Names::Refuse);
            let req = if moving { Request::Move { sources, dest, conflict, names, under: None } } else { Request::Copy { sources, dest, conflict, names, under: None } };
            let b = t.ok(req.clone());
            let what = format!("moving {moving}, both {both}");
            let there = |f: &str| fs::read_to_string(t.p("there/x").join(f)).ok();
            assert_eq!(there("only.txt").as_deref(), Some("theirs"), "{what}");
            assert_eq!(there("sub/new.txt").as_deref(), Some("n"), "{what}");
            assert_eq!(there("sub/differs.txt").as_deref(), Some(if both { "old" } else { "new one" }), "{what}");
            assert_eq!(there("sub/differs (2).txt").as_deref(), both.then_some("new one"), "{what}");
            assert_eq!((there("same.txt").as_deref(), there("same (2).txt")), (Some("same"), None), "{what}");
            assert_eq!(t.p("x").exists(), !moving, "{what}: all of it went, the empty folders too");
            assert!(b.note.as_ref().is_some_and(|n| n.starts_with("1 was there already")), "{what}: {:?}", b.note);
            if !moving {
                // once more: all there, also what got a number
                assert!(t.ok(req).steps.is_empty(), "{what}");
            }
            t.ok(Request::Undo(b));
            assert_eq!(tree(&t.root), before, "{what}: undone");
        }
    }

    #[test]
    fn a_file_where_a_folder_goes_is_not_replaced() {
        let t = setup();
        t.write("x/a.txt", "a");
        t.write("there/x", "a file");
        let req = |conflict| Request::Copy { sources: vec![t.p("x")], dest: t.p("there"), conflict, names: Names::Refuse, under: None };
        let (_, e) = t.run(req(Conflict::Overwrite));
        assert!(e.unwrap().contains("in the way") && t.read("there/x") == "a file");
        t.ok(req(Conflict::KeepBoth));
        assert_eq!((t.read("there/x"), t.read("there/x (2)/a.txt")), ("a file".into(), "a".into()));
    }

    #[test]
    #[cfg(unix)]
    fn nothing_is_lost_merging_into_the_same_folder_through_a_link() {
        let t = setup();
        t.write("real/x/a.txt", "a");
        std::os::unix::fs::symlink(t.p("real"), t.p("link")).unwrap();
        for conflict in [Conflict::Overwrite, Conflict::KeepBoth] {
            for source in ["real/x", "real/x/a.txt"] {
                let dest = if source == "real/x" { t.p("link") } else { t.p("link/x") };
                let b = t.ok(Request::Move { sources: vec![t.p(source)], dest: dest.clone(), conflict, names: Names::Refuse, under: None });
                assert!(b.steps.is_empty(), "{:?}", b.steps);
                assert!(t.ok(Request::Copy { sources: vec![t.p(source)], dest, conflict, names: Names::Refuse, under: None }).steps.is_empty());
                assert_eq!(tree(&t.p("real")), [("x/a.txt".to_string(), "a".to_string())]);
            }
        }
        // a link in the target where a folder goes: not gone through
        t.write("x/a.txt", "other text");
        fs::create_dir(t.p("out")).unwrap();
        std::os::unix::fs::symlink(t.p("real/x"), t.p("out/x")).unwrap();
        let (_, e) = t.run(Request::Copy { sources: vec![t.p("x")], dest: t.p("out"), conflict: Conflict::Overwrite, names: Names::Refuse, under: None });
        assert!(e.unwrap().contains("in the way") && t.read("real/x/a.txt") == "a");
        // two links: the same only if they lead to the same place
        std::os::unix::fs::symlink("one", t.p("l")).unwrap();
        std::os::unix::fs::symlink("two", t.p("out/l")).unwrap();
        t.ok(Request::Copy { sources: vec![t.p("l")], dest: t.p("out"), conflict: Conflict::Overwrite, names: Names::Refuse, under: None });
        assert_eq!(fs::read_link(t.p("out/l")).unwrap(), Path::new("one"));
    }

    #[test]
    fn copied_out_of_an_archive_folders_are_merged_too() {
        let t = setup();
        t.write("x/a.txt", "from the zip");
        t.write("x/sub/b.txt", "b");
        t.ok(Request::Pack { sources: vec![t.p("x")], to: t.p("x.zip"), keep: true });
        t.write("there/x/a.txt", "old");
        t.write("there/x/only.txt", "theirs");
        // (undoing puts the copy in the trash, too: the older one comes back, both ways)
        let b = t.ok(Request::Copy { sources: vec![t.p("x.zip/x")], dest: t.p("there"), conflict: Conflict::Overwrite, names: Names::Refuse, under: None });
        let after = tree(&t.p("there/x"));
        assert_eq!(after.iter().map(|(f, s)| (f.as_str(), s.as_str())).collect::<Vec<_>>(), [("a.txt", "from the zip"), ("only.txt", "theirs"), ("sub/b.txt", "b")]);
        // again: what came out of it before is known by its date (a zip's is local time)
        for conflict in [Conflict::Overwrite, Conflict::KeepBoth] {
            let again = t.ok(Request::Copy { sources: vec![t.p("x.zip/x")], dest: t.p("there"), conflict, names: Names::Refuse, under: None });
            assert!(again.steps.is_empty(), "{:?}", again.steps);
        }
        let undone = t.ok(Request::Undo(b));
        assert_eq!(t.read("there/x/a.txt"), "old");
        let again = t.ok(Request::Redo(undone));
        assert_eq!((t.read("there/x/a.txt"), t.read("there/x/sub/b.txt")), ("from the zip".into(), "b".into()));
        t.ok(Request::Undo(again));
        assert_eq!(t.read("there/x/a.txt"), "old");
        assert!(!t.p("there/x/sub").exists() && t.p("there/x/only.txt").exists());
    }
}
