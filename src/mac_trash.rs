//! The trash on macOS. The system moves an item there and says where it is now; that is
//! noted here, so undo finds it again, also after a restart (the Trash itself doesn't say
//! where its items came from, and may not be listed).
#[cfg(target_os = "macos")]
use anyhow::Context;
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::ops::{Stamp, exists};

/// The notes are cut to their newer half beyond this.
const MOST: u64 = 8 << 20;

/// An item in the trash.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Line {
    path: PathBuf,
    at: PathBuf,
    /// A file as it was (a folder's date changes when the Finder shows it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    was: Option<Stamp>,
}

impl Line {
    /// Still the one that was trashed (a name there may be used again). Where macOS
    /// doesn't let lazyfile look: taken for it.
    fn there(&self) -> bool {
        match std::fs::symlink_metadata(&self.at) {
            Ok(_) => self.was.as_ref().is_none_or(|w| Stamp::of(&self.at).as_ref() == Some(w)),
            Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
        }
    }
}

/// What lazyfile trashed, one line each, the latest last.
pub struct Log {
    /// (None: only as long as lazyfile runs)
    file: Option<PathBuf>,
    /// By where it came from; read when first needed in an operation.
    lines: Option<HashMap<PathBuf, Vec<Line>>>,
    /// Found ahead of restoring them.
    kept: HashMap<PathBuf, Line>,
}

impl Default for Log {
    fn default() -> Log {
        // (tests never write to the user's)
        let dir = if cfg!(test) { None } else { dirs::state_dir().or_else(dirs::data_local_dir) };
        Log::at(dir.map(|d| d.join("lazyfile").join("trashed.jsonl")))
    }
}

impl Log {
    pub fn at(file: Option<PathBuf>) -> Log {
        Log { file, lines: None, kept: HashMap::new() }
    }

    /// An operation starts: another lazyfile may have trashed something since.
    pub fn start(&mut self) {
        self.kept.clear();
        if self.file.is_some() {
            self.lines = None;
        }
    }

    fn lines(&mut self) -> &mut HashMap<PathBuf, Vec<Line>> {
        let file = &self.file;
        self.lines.get_or_insert_with(|| {
            let mut by_path: HashMap<PathBuf, Vec<Line>> = HashMap::new();
            let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
            for l in text.lines().filter_map(|l| serde_json::from_str::<Line>(l).ok()) {
                by_path.entry(l.path.clone()).or_default().push(l);
            }
            by_path
        })
    }

    /// `path` was moved to `at` in the trash.
    pub fn add(&mut self, path: &Path, at: PathBuf) -> Result<()> {
        let was = std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_file()).then(|| Stamp::of(&at)).flatten();
        let line = Line { path: path.to_path_buf(), at, was };
        let text = serde_json::to_string(&line);
        self.lines().entry(line.path.clone()).or_default().push(line);
        let Some(f) = &self.file else { return Ok(()) };
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d)?;
        }
        if std::fs::metadata(f).is_ok_and(|m| m.len() > MOST) {
            shorten(f)?;
        }
        let mut out = std::fs::File::options().create(true).append(true).open(f)?;
        Ok(out.write_all(format!("{}\n", text?).as_bytes())?)
    }

    /// The latest still there that came from `path`, taken off the list.
    fn find(&mut self, path: &Path) -> Option<Line> {
        let of = self.lines().get_mut(path)?;
        let i = of.iter().rposition(Line::there)?;
        Some(of.remove(i))
    }

    pub fn remember(&mut self, paths: &[&Path]) {
        for p in paths {
            if !self.kept.contains_key(*p)
                && let Some(l) = self.find(p)
            {
                self.kept.insert(p.to_path_buf(), l);
            }
        }
    }

    /// Back to where it was, with `put` moving it.
    pub fn restore(&mut self, path: &Path, put: impl Fn(&Path, &Path) -> Result<()>) -> Result<()> {
        if exists(path) {
            bail!("{} exists again: not restoring over it", path.display());
        }
        let line = self.kept.remove(path).or_else(|| self.find(path));
        let Some(line) = line else {
            bail!("lazyfile doesn't find {} in the Trash: if it is there, put it back in the Finder", path.display());
        };
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        if let Err(e) = put(&line.at, path) {
            // (still there, for another try)
            self.lines().entry(line.path.clone()).or_default().push(line);
            return Err(e);
        }
        Ok(())
    }
}

/// Only the newer half of the notes.
fn shorten(f: &Path) -> Result<()> {
    let text = std::fs::read_to_string(f)?;
    let half = text[text.ceil_char_boundary(text.len() / 2)..].split_once('\n').map_or("", |(_, rest)| rest);
    let tmp = f.with_extension("jsonl.tmp");
    std::fs::write(&tmp, half)?;
    Ok(std::fs::rename(tmp, f)?)
}

/// `p` to the trash; where it is there.
#[cfg(target_os = "macos")]
pub fn to_trash(p: &Path) -> Result<Option<PathBuf>> {
    use objc2_foundation::{NSFileManager, NSURL};
    /// `NSFeatureUnsupportedError`: the drive has no trash.
    const NO_TRASH: isize = 3328;
    let plain = |p: PathBuf| p.components().collect::<PathBuf>();
    objc2::rc::autoreleasepool(|_| {
        // (a link to a folder is no folder: the link goes, not what it points to)
        let folder = std::fs::symlink_metadata(p)?.is_dir();
        let url = if folder { NSURL::from_directory_path(p) } else { NSURL::from_file_path(p) };
        // (a name the system would take for another one)
        let Some(url) = url.filter(|u| u.to_file_path().map(plain).as_deref() == Some(p)) else {
            bail!("can't move it to the trash: macOS can't take this name");
        };
        let mut at = None;
        if let Err(e) = NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, Some(&mut at)) {
            let more = if e.code() == NO_TRASH { " (Shift+Del deletes for good)" } else { "" };
            bail!("can't move it to the trash: {}{more}", e.localizedDescription());
        }
        Ok(at.and_then(|u| u.to_file_path()).map(plain))
    })
}

/// From `at` in the trash back to `to`. macOS may keep programs out of the Trash: then the
/// Finder moves it.
#[cfg(target_os = "macos")]
pub fn put_back(at: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(at, to) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => by_finder(at, to),
        r => r.with_context(|| format!("restore {}", to.display())),
    }
}

/// The Finder moves it out, under the name it has in the trash (it may have got another one
/// there), then it gets its own again.
#[cfg(target_os = "macos")]
fn by_finder(at: &Path, to: &Path) -> Result<()> {
    let (Some(dir), Some(name)) = (to.parent(), at.file_name()) else { bail!("can't restore {}", to.display()) };
    let landed = dir.join(name);
    if exists(&landed) {
        bail!("can't restore {}: {} is in the way", to.display(), landed.display());
    }
    // (the paths as arguments: nothing in a name is read as script)
    let out = std::process::Command::new("osascript")
        .args(["-e", "on run argv", "-e", "set {a, b} to {POSIX file (item 1 of argv), POSIX file (item 2 of argv)}"])
        // (named before: inside, the Finder looks for an item of its own called that)
        .args(["-e", "tell application \"Finder\" to move a to b", "-e", "end run"])
        .args([at, dir])
        .output()?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        // (-1743: not allowed to control it)
        if said.contains("-1743") {
            bail!("macOS keeps lazyfile out of the Trash. Allow it to control the Finder (System Settings → Privacy & Security → Automation), then undo again");
        }
        bail!("the Finder can't restore {}: {}", to.display(), said.trim());
    }
    if landed != to {
        std::fs::rename(&landed, to).with_context(|| format!("it is back as {}", landed.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn put(at: &Path, to: &Path) -> Result<()> {
        Ok(fs::rename(at, to)?)
    }

    #[test]
    fn what_was_trashed_is_found_again_after_a_restart() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        let notes = Some(p("state/trashed.jsonl"));
        fs::create_dir(p("trash")).unwrap();
        let trash = |log: &mut Log, text: &str, at: &str| {
            fs::write(p("a.txt"), text).unwrap();
            fs::rename(p("a.txt"), p(at)).unwrap();
            log.add(&p("a.txt"), p(at)).unwrap();
        };
        let mut log = Log::at(notes.clone());
        trash(&mut log, "first", "trash/a.txt");
        trash(&mut log, "the second", "trash/a 2.txt");
        // the latest first
        let mut log = Log::at(notes.clone());
        log.restore(&p("a.txt"), put).unwrap();
        assert_eq!(fs::read_to_string(p("a.txt")).unwrap(), "the second");
        // never over something
        assert!(log.restore(&p("a.txt"), put).unwrap_err().to_string().contains("exists again"));
        assert_eq!(fs::read_to_string(p("a.txt")).unwrap(), "the second");
        fs::remove_file(p("a.txt")).unwrap();
        // one that failed can be tried again
        assert!(log.restore(&p("a.txt"), |_, _| bail!("no")).is_err());
        log.restore(&p("a.txt"), put).unwrap();
        assert_eq!(fs::read_to_string(p("a.txt")).unwrap(), "first");
        // another file under its name in the trash is not it
        trash(&mut log, "mine", "trash/a.txt");
        fs::write(p("trash/a.txt"), "someone else's").unwrap();
        log.start();
        assert!(log.restore(&p("a.txt"), put).unwrap_err().to_string().contains("put it back in the Finder"));
        assert!(!p("a.txt").exists() && p("trash/a.txt").exists());
    }

    #[test]
    fn remembered_before_another_of_its_name_is_trashed() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        let mut log = Log::at(None);
        fs::write(p("old"), "old").unwrap();
        log.add(&p("a.txt"), p("old")).unwrap();
        log.start();
        log.remember(&[&p("a.txt")]);
        fs::write(p("new"), "new").unwrap();
        log.add(&p("a.txt"), p("new")).unwrap();
        log.restore(&p("a.txt"), put).unwrap();
        assert_eq!(fs::read_to_string(p("a.txt")).unwrap(), "old");
    }

    #[test]
    fn the_notes_keep_their_newer_half() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("trashed.jsonl");
        fs::write(&f, "one é\ntwo é\nthree é\nfour é\n").unwrap();
        shorten(&f).unwrap();
        let left = fs::read_to_string(&f).unwrap();
        assert!(left.ends_with("four é\n") && !left.contains("one") && left.lines().all(|l| l.ends_with('é')), "{left}");
    }

    /// Uses the real Trash (and empties nothing: all it puts there comes back out), so only
    /// where asked for: `cargo test the_real_trash -- --ignored`, in CI.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "uses the real Trash"]
    fn the_real_trash_gives_everything_back() {
        use crate::ops::{SystemTrash, TrashBin};
        // (in the home folder: its trash is the user's)
        let d = tempfile::Builder::new().prefix("lazyfile-test-").tempdir_in(dirs::home_dir().unwrap()).unwrap();
        let p = |n: &str| d.path().join(n);
        fs::write(p("it's \"ü\".txt"), "file").unwrap();
        fs::create_dir_all(p("folder/sub")).unwrap();
        fs::write(p("folder/sub/photo-001.jpg"), "inside").unwrap();
        std::os::unix::fs::symlink(p("folder"), p("link")).unwrap();
        let all = ["it's \"ü\".txt", "link", "folder"].map(p);
        let bin = SystemTrash::default();
        bin.start();
        for x in &all {
            bin.trash(x).unwrap();
            assert!(!exists(x));
            // only the link goes
            assert!(!x.ends_with("link") || p("folder/sub/photo-001.jpg").exists());
        }
        bin.start();
        bin.remember(&all.each_ref().map(|x| x.as_path()));
        for x in &all {
            bin.restore(x).unwrap();
        }
        assert_eq!(fs::read_to_string(&all[0]).unwrap(), "file");
        assert_eq!(fs::read_to_string(p("link/sub/photo-001.jpg")).unwrap(), "inside");
        assert!(fs::symlink_metadata(p("link")).unwrap().is_symlink());
        // as where macOS keeps programs out: through the Finder, also under another name
        for x in [&all[0], &all[2]] {
            let at = to_trash(x).unwrap().expect("where it is");
            by_finder(&at, x).unwrap();
            assert!(exists(x) && !exists(&at));
        }
        let at = to_trash(&all[0]).unwrap().unwrap();
        by_finder(&at, &p("renamed.txt")).unwrap();
        assert_eq!(fs::read_to_string(p("renamed.txt")).unwrap(), "file");
    }
}
