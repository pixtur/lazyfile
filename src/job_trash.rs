//! The trash on exFAT and FAT drives, for big jobs. Adding an entry to a folder gets slow
//! there as the folder fills up, and the standard trash keeps everything ever trashed in
//! one folder (two: a note for each item in another). So beyond the first few items, a job
//! gets a folder of its own in the trash, with a few hundred items in each folder inside:
//!
//! ```text
//! .Trash-1000/files/lazyfile-20260102-150405/items.jsonl    where each came from
//! .Trash-1000/files/lazyfile-20260102-150405/0/photo-001.jpg
//! .Trash-1000/info/lazyfile-20260102-150405.trashinfo       the job is one item
//! ```
//!
//! For other file managers a job is one item: they show it, empty it with the trash, and
//! restore it as a folder. lazyfile's undo puts each file back.
use anyhow::{Context, Result, anyhow, bail};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// Items of a batch that go to the standard trash first (a few are quick anyway, and other
/// file managers can restore them).
const FEW: usize = 10;
/// Items in one folder.
const EACH: usize = 500;
const PREFIX: &str = "lazyfile-";
const LIST: &str = "items.jsonl";

/// Whether adding to a big folder is slow on this file system.
fn legacy(fs: &str) -> bool {
    matches!(fs, "exfat" | "vfat" | "msdos")
}

/// The running batch, per drive (device number).
#[derive(Default)]
pub struct Jobs {
    seen: HashMap<u64, usize>,
    /// None: the standard trash serves this drive.
    open: HashMap<u64, Option<Job>>,
    /// What the job folders of a trash hold, by where it came from (read once a batch).
    listed: HashMap<PathBuf, HashMap<PathBuf, Vec<Kept>>>,
}

/// An item in a job's folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub at: PathBuf,
    /// Unix seconds.
    pub time: i64,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Line {
    path: PathBuf,
    at: PathBuf,
    time: i64,
}

impl Jobs {
    /// Put `p` into the job's folder; false: it is one for the standard trash.
    pub fn trash(&mut self, p: &Path) -> Result<bool> {
        let Some(parent) = p.parent() else { return Ok(false) };
        let dev = std::fs::metadata(parent)?.dev();
        let seen = self.seen.entry(dev).or_default();
        *seen += 1;
        // (an odd name can't be noted)
        if *seen <= FEW || p.to_str().is_none() || !p.is_absolute() {
            return Ok(false);
        }
        let job = self.open.entry(dev).or_insert_with(|| {
            let slow = crate::drives::fs_type(parent).is_some_and(|fs| legacy(&fs));
            // (can't be made: the standard trash)
            slow.then(|| Job::new(&trash_of(p)?).ok()).flatten()
        });
        let Some(job) = job else { return Ok(false) };
        self.listed.clear();
        job.put(p)?;
        Ok(true)
    }

    /// The latest of what came from `original`, if a job took it.
    pub fn find(&mut self, original: &Path) -> Option<Kept> {
        let trash = trash_of(original)?;
        let listed = self.listed.entry(trash.clone()).or_insert_with(|| list(&trash));
        listed.get(original)?.iter().filter(|k| crate::ops::exists(&k.at)).max_by_key(|k| k.time).cloned()
    }

    /// Put it back; a job's folder left empty goes.
    pub fn restore(&mut self, kept: &Kept, original: &Path) -> Result<()> {
        if crate::ops::exists(original) {
            bail!("{} exists again: not restoring over it", original.display());
        }
        if let Some(d) = original.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::rename(&kept.at, original).with_context(|| format!("restore {}", original.display()))?;
        // (the running job may be the one that goes: it would begin another)
        self.open.clear();
        if let Some(part) = kept.at.parent()
            && std::fs::remove_dir(part).is_ok()
            && let Some(job) = part.parent()
        {
            remove_if_empty(job);
        }
        Ok(())
    }
}

/// The trash folder of the drive `p` is (or was) on.
fn trash_of(p: &Path) -> Option<PathBuf> {
    let near = p.ancestors().skip(1).find_map(|a| std::fs::canonicalize(a).ok())?;
    let dev = std::fs::metadata(&near).ok()?.dev();
    let top = near.ancestors().take_while(|a| std::fs::metadata(a).is_ok_and(|m| m.dev() == dev)).last()?;
    #[cfg(test)]
    let top = TEST_TOP.with(|t| t.borrow().clone()).unwrap_or(top.to_path_buf());
    // SAFETY: always succeeds
    Some(top.join(format!(".Trash-{}", unsafe { libc::getuid() })))
}

#[cfg(test)]
thread_local! {
    /// Tests: the top folder of the "drive" every path is on.
    static TEST_TOP: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

struct Job {
    dir: PathBuf,
    list: std::fs::File,
    count: usize,
}

impl Job {
    fn new(trash: &Path) -> Result<Job> {
        let (files, info) = (trash.join("files"), trash.join("info"));
        // (the standard trash made them, with the first items; never through a link)
        for d in [trash, &files, &info] {
            if !std::fs::symlink_metadata(d)?.is_dir() {
                bail!("{} isn't a folder", d.display());
            }
        }
        let now = chrono::Local::now();
        let base = format!("{PREFIX}{}", now.format("%Y%m%d-%H%M%S"));
        for n in 1..100 {
            let name = if n == 1 { base.clone() } else { format!("{base}-{n}") };
            let note = info.join(format!("{name}.trashinfo"));
            let mut f = match std::fs::File::create_new(&note) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                f => f?,
            };
            let dir = files.join(&name);
            let made = write!(f, "[Trash Info]\nPath={name}\nDeletionDate={}\n", now.format("%Y-%m-%dT%H:%M:%S")).and_then(|_| std::fs::create_dir(&dir)).and_then(|_| std::fs::File::create_new(dir.join(LIST)));
            return match made {
                Ok(list) => Ok(Job { dir, list, count: 0 }),
                Err(e) => {
                    let _ = std::fs::remove_file(&note);
                    let _ = std::fs::remove_dir(&dir);
                    Err(e.into())
                }
            };
        }
        bail!("no name left for a job in the trash")
    }

    fn put(&mut self, p: &Path) -> Result<()> {
        let part = PathBuf::from((self.count / EACH).to_string());
        if self.count.is_multiple_of(EACH) {
            std::fs::create_dir(self.dir.join(&part))?;
        }
        self.count += 1;
        let name = p.file_name().ok_or_else(|| anyhow!("{} has no name", p.display()))?.to_string_lossy();
        // (from several folders: the same name again)
        let at = (1..).map(|n| part.join(if n == 1 { name.to_string() } else { format!("{n}.{name}") })).find(|a| !crate::ops::exists(&self.dir.join(a))).expect("endless");
        // noted before it moves: nothing is in the trash without its origin
        let mut line = serde_json::to_vec(&Line { path: p.to_path_buf(), at: at.clone(), time: chrono::Utc::now().timestamp() })?;
        line.push(b'\n');
        self.list.write_all(&line).context("can't note it in the trash")?;
        std::fs::rename(p, self.dir.join(at)).context("can't move it to the trash")
    }
}

/// What the jobs' folders of this trash hold.
fn list(trash: &Path) -> HashMap<PathBuf, Vec<Kept>> {
    let mut out: HashMap<PathBuf, Vec<Kept>> = HashMap::new();
    let Ok(rd) = std::fs::read_dir(trash.join("files")) else { return out };
    for job in rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(PREFIX)).map(|e| e.path()) {
        let Ok(text) = std::fs::read_to_string(job.join(LIST)) else { continue };
        // (a line cut off, or leading out of the folder: not one of ours)
        for l in text.lines().filter_map(|l| serde_json::from_str::<Line>(l).ok()) {
            if l.at.components().all(|c| matches!(c, Component::Normal(_))) {
                out.entry(l.path).or_default().push(Kept { at: job.join(l.at), time: l.time });
            }
        }
    }
    out
}

/// A job's folder with nothing but its list: gone, with its note.
fn remove_if_empty(job: &Path) {
    let only_list = std::fs::read_dir(job).is_ok_and(|mut rd| rd.all(|e| e.is_ok_and(|e| e.file_name() == LIST)));
    if only_list
        && let (Some(name), Some(trash)) = (job.file_name(), job.parent().and_then(Path::parent))
    {
        let _ = std::fs::remove_file(job.join(LIST));
        if std::fs::remove_dir(job).is_ok() {
            let _ = std::fs::remove_file(trash.join("info").join(format!("{}.trashinfo", name.to_string_lossy())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A "drive" of that type with its trash, and `n` files in `a/`.
    fn drive(fs: &str, n: usize) -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
        let d = tempfile::tempdir().unwrap();
        let top = d.path().canonicalize().unwrap();
        crate::drives::TEST_FS.with(|t| *t.borrow_mut() = Some(fs.into()));
        TEST_TOP.with(|t| *t.borrow_mut() = Some(top.clone()));
        let trash = trash_of(&top.join("x")).unwrap();
        assert!(trash.starts_with(&top));
        std::fs::create_dir_all(trash.join("files")).unwrap();
        std::fs::create_dir_all(trash.join("info")).unwrap();
        std::fs::create_dir(top.join("a")).unwrap();
        let files: Vec<PathBuf> = (0..n).map(|i| top.join(format!("a/{i}.jpg"))).collect();
        for (i, f) in files.iter().enumerate() {
            std::fs::write(f, i.to_string()).unwrap();
        }
        (d, trash, files)
    }

    fn count(d: PathBuf) -> usize {
        std::fs::read_dir(d).unwrap().count()
    }

    #[test]
    fn a_big_job_gets_folders_of_its_own_and_every_file_comes_back() {
        let (_d, trash, files) = drive("exfat", FEW + EACH + 3);
        let mut jobs = Jobs::default();
        let taken: Vec<bool> = files.iter().map(|f| jobs.trash(f).unwrap()).collect();
        assert!(taken[..FEW].iter().all(|t| !t) && taken[FEW..].iter().all(|t| *t), "the first few are for the standard trash");
        assert_eq!((count(trash.join("files")), count(trash.join("info"))), (1, 1), "one item for others");
        let job = std::fs::read_dir(trash.join("files")).unwrap().next().unwrap().unwrap().path();
        assert_eq!((count(job.join("0")), count(job.join("1"))), (EACH, 3));
        // a new session: only what's on the drive is known
        let mut jobs = Jobs::default();
        for (i, f) in files.iter().enumerate().skip(FEW) {
            assert!(!f.exists());
            let k = jobs.find(f).unwrap();
            jobs.restore(&k, f).unwrap();
            assert_eq!(std::fs::read_to_string(f).unwrap(), i.to_string());
        }
        assert_eq!((count(trash.join("files")), count(trash.join("info"))), (0, 0), "nothing left over");
    }

    #[test]
    fn nothing_on_the_drive_stays_open_after_an_operation() {
        use crate::ops::{Request, SystemTrash};
        let (d, _trash, files) = drive("exfat", FEW + 3);
        let root = std::fs::canonicalize(d.path()).unwrap();
        let bin = SystemTrash::default();
        for f in &files {
            bin.jobs.lock().unwrap().trash(f).unwrap();
        }
        assert!(crate::drives::own_open(&root).is_some_and(|p| p.ends_with(LIST)), "the job's list, while it runs");
        crate::ops::TrashBin::end(&bin);
        assert_eq!(crate::drives::own_open(&root), None);
        // every operation ends so
        struct Ends(std::sync::atomic::AtomicUsize);
        impl crate::ops::TrashBin for Ends {
            fn end(&self) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            fn trash(&self, _: &Path) -> Result<()> {
                bail!("no")
            }
            fn restore(&self, _: &Path) -> Result<()> {
                bail!("no")
            }
        }
        let ends = Ends(0.into());
        let (journal, cancel) = (crate::ops::Journal::at(Some(root.join("journal.jsonl"))), std::sync::atomic::AtomicBool::new(false));
        let mut progress = |_: &crate::ops::Progress| {};
        let mut ctx = crate::ops::Ctx { trash: &ends, journal: &journal, cancel: &cancel, progress: &mut progress };
        for req in [Request::Create { path: root.join("new"), dir: true }, Request::Trash { paths: vec![root.join("new")] }] {
            crate::ops::run(req, &mut ctx);
        }
        assert_eq!(ends.0.load(std::sync::atomic::Ordering::Relaxed), 2, "a failed one too");
    }

    #[test]
    fn other_drives_keep_the_standard_trash() {
        let (_d, trash, files) = drive("ext4", FEW + 5);
        let mut jobs = Jobs::default();
        assert!(files.iter().all(|f| !jobs.trash(f).unwrap()));
        assert_eq!(count(trash.join("files")), 0);
    }

    #[test]
    fn the_same_name_from_two_folders_and_the_same_path_twice() {
        let (d, _trash, files) = drive("vfat", 1);
        let mut jobs = Jobs { seen: HashMap::from([(std::fs::metadata(d.path()).unwrap().dev(), FEW)]), ..Default::default() };
        let other = files[0].parent().unwrap().with_file_name("b").join("0.jpg");
        std::fs::create_dir(other.parent().unwrap()).unwrap();
        std::fs::write(&other, "other").unwrap();
        assert!(jobs.trash(&files[0]).unwrap() && jobs.trash(&other).unwrap());
        let (a, b) = (jobs.find(&files[0]).unwrap(), jobs.find(&other).unwrap());
        assert_eq!((std::fs::read_to_string(&a.at).unwrap(), std::fs::read_to_string(&b.at).unwrap()), ("0".into(), "other".into()));
        // never over something there again
        std::fs::write(&other, "new").unwrap();
        assert!(jobs.restore(&b, &other).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "new");
        assert!(b.at.exists());
    }

    #[test]
    fn a_list_leading_out_of_the_trash_is_not_followed() {
        let (d, trash, files) = drive("exfat", 1);
        let job = trash.join("files").join("lazyfile-1");
        std::fs::create_dir(&job).unwrap();
        let line = |at: &str| serde_json::to_string(&Line { path: d.path().canonicalize().unwrap().join("x"), at: at.into(), time: 1 }).unwrap();
        std::fs::write(job.join(LIST), format!("{}\n{}\n{{\"path\":\"/cut", line("../../../a/0.jpg"), line(files[0].to_str().unwrap()))).unwrap();
        assert!(list(&trash).is_empty());
    }

    /// On a real drive: `LAZYFILE_EXFAT=<mount point of a test drive> cargo test … -- --ignored`.
    #[test]
    #[ignore = "needs a mounted exFAT test drive"]
    fn trashing_with_a_full_trash_is_timed() {
        use crate::ops::{SystemTrash, TrashBin};
        let top = PathBuf::from(std::env::var("LAZYFILE_EXFAT").unwrap());
        assert!(crate::drives::fs_type(&top).is_some_and(|fs| legacy(&fs)));
        let make = |dir: &str, n: usize| -> Vec<PathBuf> {
            std::fs::create_dir(top.join(dir)).unwrap();
            let v: Vec<PathBuf> = (0..n).map(|i| top.join(format!("{dir}/{dir}-{i:05}.jpg"))).collect();
            v.iter().for_each(|f| std::fs::write(f, "").unwrap());
            v
        };
        let bin = SystemTrash::default();
        let time = |what: &str, files: &[PathBuf], f: &dyn Fn(&Path)| {
            let t = std::time::Instant::now();
            files.iter().for_each(|p| f(p));
            println!("{what}: {:.1} ms each ({} items)", t.elapsed().as_secs_f64() * 1000.0 / files.len() as f64, files.len());
        };
        let standard = |p: &Path| trash::delete(p).unwrap();
        for k in 0..3 {
            time(&format!("standard, {} in the trash", k * 1000), &make(&format!("fill{k}"), 1000), &standard);
        }
        let (a, b) = (make("one", 300), make("two", 1200));
        time("standard, full trash", &a, &standard);
        bin.start();
        time("job folder, full trash", &b, &|p| bin.trash(p).unwrap());
        bin.start();
        time("undo from the job folder", &b[FEW..], &|p| bin.restore(p).unwrap());
        assert!(b[FEW..].iter().all(|p| p.exists()));
    }
}
