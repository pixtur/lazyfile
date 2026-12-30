//! `:select_missing` and `:select_doubles`: the files of one side whose content is nowhere
//! (or somewhere) on the other, whatever their name or folder there. Either side may be a snapshot (or a folder in
//! one): its sizes, dates and checksums stand for the files.
use crate::dupes::HashIndex;
use crate::work::Work;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{SystemTime, UNIX_EPOCH};

/// The most files looked at on a side (said when there are more).
const MOST: usize = 5_000_000;
/// The most lines the result lists.
const LINES: usize = 5_000;

/// Which files are asked for.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    #[default]
    Missing,
    /// Those that are on the other side too. They may get deleted next: always by content,
    /// never by size and date.
    Doubles,
}

/// A folder, real or in a snapshot.
pub struct Side {
    pub root: PathBuf,
    /// Only these items of it (a selection).
    pub only: Option<Vec<String>>,
}

struct File {
    path: PathBuf,
    size: u64,
    /// Nanoseconds since 1970 (0: none known).
    date: u128,
    /// In a snapshot: its checksum, if it has one.
    snapshot: Option<Option<u64>>,
}

#[derive(Debug, Default)]
pub struct Found {
    pub want: Want,
    pub checked: usize,
    /// Counted as there by size and date, not read.
    pub probable: usize,
    /// The files asked for, and their bytes.
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    /// The same size is there, but the contents can't be told apart (unreadable, or a
    /// snapshot without checksums).
    pub unsure: Vec<PathBuf>,
    /// Folders left out, by name.
    pub skipped: BTreeSet<String>,
    /// How many selected items each side was limited to.
    pub only: [Option<usize>; 2],
    /// More files than [`MOST`]: the rest wasn't looked at.
    pub cut: bool,
    /// The source, or the other side, is in a snapshot: not files of today.
    pub from_snapshot: bool,
    pub to_snapshot: bool,
    /// Those files as text, below the source; folders that are it whole are one line.
    pub lines: Vec<String>,
}

fn nanos(t: Option<SystemTime>) -> u128 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos())
}

/// The files of a side (not empty ones, and none through a link).
fn files(side: &Side, skip: &[String], leave_out: Option<&Path>, work: &Work, found: &mut Found) -> Result<Vec<File>, String> {
    let wanted = |name: &str| side.only.as_ref().is_none_or(|o| o.iter().any(|n| n == name));
    let mut out = Vec::new();
    if let Some((archive, inner)) = crate::archive::split(&side.root) {
        let ix = crate::archive::index(&archive)?;
        if ix.about.is_none() {
            return Err(format!("{} is an archive: select_missing works with folders and snapshots", archive.file_name().unwrap_or_default().to_string_lossy()));
        }
        found.cut |= ix.truncated;
        for e in ix.entries.iter().filter(|e| !e.is_dir && e.size > 0) {
            let rel = if inner.is_empty() { Some(e.path.as_str()) } else { e.path.strip_prefix(inner.as_str()).and_then(|r| r.strip_prefix('/')) };
            let Some(rel) = rel else { continue };
            if !wanted(rel.split('/').next().unwrap_or_default()) {
                continue;
            }
            let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
            if let Some(s) = dir.split('/').find(|d| crate::compare::skipped(skip, d)) {
                found.skipped.insert(s.to_string());
                continue;
            }
            work.files.fetch_add(1, Relaxed);
            out.push(File { path: archive.join(&e.path), size: e.size, date: nanos(e.modified), snapshot: Some(e.hash) });
        }
        return Ok(out);
    }
    let mut stack = vec![side.root.clone()];
    while let Some(dir) = stack.pop() {
        if work.stopped() {
            break;
        }
        let top = dir == side.root;
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            // (the folder itself: nothing can be said)
            Err(e) if top => return Err(format!("Can't read {}: {e}", crate::ui::tilde(&dir))),
            Err(_) => continue,
        };
        for e in rd.flatten().take_while(|_| !work.stopped()) {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(t) = e.file_type() else { continue };
            if top && !wanted(&name) {
                continue;
            }
            let path = e.path();
            if t.is_dir() {
                if crate::compare::skipped(skip, &name) {
                    found.skipped.insert(name);
                } else {
                    stack.push(path);
                }
            } else if t.is_file() && Some(path.as_path()) != leave_out {
                let Ok(m) = std::fs::symlink_metadata(&path) else { continue };
                if m.len() == 0 {
                    continue;
                }
                if out.len() >= MOST {
                    found.cut = true;
                    return Ok(out);
                }
                work.files.fetch_add(1, Relaxed);
                out.push(File { path, size: m.len(), date: nanos(m.modified().ok()), snapshot: None });
            }
        }
    }
    Ok(out)
}

/// Whether both are one file, reached by two paths (a link to its folder, a bind mount, a
/// hard link): no second copy.
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
    }
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The files of `from` that are nowhere in `to` (or, for [`Want::Doubles`], are): a size nothing there has is missing
/// without reading; the same size and date (two seconds apart at most: FAT keeps no finer)
/// counts as there, not read either (renaming and copying keep the date), except for
/// doubles; otherwise the contents decide.
pub fn find(ix: &mut HashIndex, from: &Side, to: &Side, skip: &[String], want: Want, work: &Work) -> Result<Found, String> {
    let mut found = Found { want, only: [from, to].map(|s| s.only.as_ref().map(Vec::len)), ..Default::default() };
    let snapshot = |s: &Side| crate::archive::split(&s.root).map(|(a, _)| a);
    let (a, b) = (snapshot(from), snapshot(to));
    (found.from_snapshot, found.to_snapshot) = (a.is_some(), b.is_some());
    // (a snapshot lying in the folder it's compared with is not one of its files)
    let source = files(from, skip, b.as_deref(), work, &mut found)?;
    let target = files(to, skip, a.as_deref(), work, &mut found)?;
    let mut by_size: HashMap<u64, Vec<&File>> = HashMap::new();
    for f in &target {
        by_size.entry(f.size).or_default().push(f);
    }
    found.checked = source.len();
    work.total.store(source.iter().map(|f| f.size).sum(), Relaxed);
    // (what is read for one file isn't counted: the bar only goes forward)
    let quiet = work.quiet();
    let mut sums: HashMap<PathBuf, Option<u64>> = HashMap::new();
    let mut sum = |f: &File| match f.snapshot {
        Some(s) => s,
        None => *sums.entry(f.path.clone()).or_insert_with(|| crate::snapshot::checksum_for(&f.path, &quiet)),
    };
    let mut picked: Vec<bool> = Vec::with_capacity(source.len());
    for f in &source {
        if work.stopped() {
            return Ok(found);
        }
        let candidates = by_size.get(&f.size).map(Vec::as_slice).unwrap_or_default();
        let near = |c: &&File| f.date > 0 && c.date > 0 && c.date.abs_diff(f.date) <= 2_000_000_000;
        let mut unsure = false;
        let there = if want == Want::Missing && candidates.iter().any(near) {
            found.probable += 1;
            true
        } else {
            candidates.iter().any(|c| {
                // (thousands may have the same size)
                if work.stopped() {
                    return false;
                }
                if f.snapshot.is_none() && c.snapshot.is_none() {
                    if want == Want::Doubles && same_file(&f.path, &c.path) {
                        return false;
                    }
                    // (both real: the quick hash first, and kept for the next time)
                    return ix.same(&f.path, &c.path, &quiet).unwrap_or_else(|| {
                        unsure = true;
                        false
                    });
                }
                match (sum(f), sum(c)) {
                    (Some(x), Some(y)) => x == y,
                    _ => {
                        unsure = true;
                        false
                    }
                }
            })
        };
        let sure = there || !unsure;
        let pick = sure && there == (want == Want::Doubles);
        picked.push(pick);
        if !sure {
            found.unsure.push(f.path.clone());
        } else if pick {
            found.files.push(f.path.clone());
            found.bytes += f.size;
        }
        work.add(f.size);
    }
    found.files.sort();
    found.unsure.sort();
    found.lines = lines(&from.root, &source, &picked);
    Ok(found)
}

/// The files `picked`, sorted, relative to `root`; a folder with all of its files is one
/// line, with how much was in it.
fn lines(root: &Path, source: &[File], picked: &[bool]) -> Vec<String> {
    // each folder: its files, those picked, its bytes
    let mut dirs: HashMap<&Path, (usize, usize, u64)> = HashMap::new();
    let above = |p: &'_ Path| -> usize { p.strip_prefix(root).map_or(0, |r| r.components().count().saturating_sub(1)) };
    for (f, picked) in source.iter().zip(picked) {
        for d in f.path.ancestors().skip(1).take(above(&f.path)) {
            let e = dirs.entry(d).or_default();
            *e = (e.0 + 1, e.1 + usize::from(*picked), e.2 + f.size);
        }
    }
    let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).to_string_lossy().into_owned();
    let mut out: BTreeSet<String> = BTreeSet::new();
    for (f, _) in source.iter().zip(picked).filter(|(_, g)| **g) {
        let whole = f.path.ancestors().skip(1).take(above(&f.path)).filter(|d| dirs.get(d).is_some_and(|(all, picked, _)| all == picked && *all > 1)).last();
        out.insert(match whole {
            Some(d) => {
                let (n, _, bytes) = dirs[d];
                format!("{}/  (all {n} files, {})", rel(d), crate::listing::human_size(bytes))
            }
            None => rel(&f.path),
        });
    }
    let more = out.len().saturating_sub(LINES);
    let mut v: Vec<String> = out.into_iter().take(LINES).map(|l| format!("  {l}")).collect();
    if more > 0 {
        v.push(format!("  … and {more} more"));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(p: &Path, text: &str, date: u64) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        std::fs::File::options().write(true).open(p).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_secs(date)).unwrap();
    }

    fn side(root: &Path) -> Side {
        Side { root: root.into(), only: None }
    }

    fn names(v: &[PathBuf]) -> Vec<String> {
        v.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    const T: u64 = 1_700_000_000;

    /// `phone` and `target`, sorted and renamed there; and a snapshot of each.
    fn setup() -> (tempfile::TempDir, [PathBuf; 4]) {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("phone"), d.path().join("target"));
        put(&a.join("IMG_0001.jpg"), "a size of its own", T); // new
        put(&a.join("IMG_0002.jpg"), "photo two bytes", T); // renamed: same size and date
        put(&b.join("2024/beach.jpg"), "photo two bytes", T + 1);
        put(&a.join("sub/IMG_0003.jpg"), "photo three byte", T + 100); // another date: read
        put(&b.join("2024/dog.jpg"), "photo three byte", T + 9999);
        put(&a.join("sub/IMG_0004.jpg"), "photo four bytes", T + 200); // same size, other content
        put(&a.join("IMG_0005.jpg"), "only in the trash there", T);
        put(&b.join(".Trash-1000/files/IMG_0005.jpg"), "only in the trash there", T);
        let (sa, sb) = (a.join("phone.ncdu.json"), b.join("target.ncdu.json"));
        crate::snapshot::write(&a, &sa, &mut |_| {}).unwrap();
        crate::snapshot::write(&b, &sb, &mut |_| {}).unwrap();
        (d, [a, b, sa, sb])
    }

    #[test]
    fn missing_by_size_then_date_then_content_with_snapshots_on_either_side() {
        let (_d, [a, b, sa, sb]) = setup();
        let skip = crate::compare::SKIP.map(String::from);
        for (from, to) in [(&a, &b), (&sa, &b), (&a, &sb), (&sa, &sb)] {
            let f = find(&mut HashIndex::default(), &side(from), &side(to), &skip, Want::Missing, &Work::default()).unwrap();
            let mut missing = names(&f.files);
            // (each folder holds its own snapshot file: left out only where it is the side)
            missing.retain(|n| !n.ends_with(".json"));
            assert_eq!(missing, ["IMG_0001.jpg", "IMG_0005.jpg", "IMG_0004.jpg"], "{} in {}", from.display(), to.display());
            assert_eq!((f.probable, f.unsure.len(), f.from_snapshot), (1, 0, from == &sa));
            assert_eq!(f.skipped.iter().collect::<Vec<_>>(), [".Trash-1000"]);
        }
    }

    #[test]
    fn doubles_are_compared_by_content_never_by_date() {
        let (_d, [a, b, sa, sb]) = setup();
        // the same size and date, another content
        put(&a.join("IMG_0006.jpg"), "looks the same: a", T);
        put(&b.join("2024/other.jpg"), "looks the same: b", T);
        let skip = crate::compare::SKIP.map(String::from);
        for (from, to) in [(&a, &b), (&sa, &b), (&a, &sb), (&sa, &sb)] {
            let f = find(&mut HashIndex::default(), &side(from), &side(to), &skip, Want::Doubles, &Work::default()).unwrap();
            assert_eq!(names(&f.files), ["IMG_0002.jpg", "IMG_0003.jpg"], "{} in {}", from.display(), to.display());
            assert_eq!((f.probable, f.to_snapshot), (0, to == &sb));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_file_is_not_its_own_double() {
        let (d, [a, ..]) = setup();
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&a, &link).unwrap();
        let f = find(&mut HashIndex::default(), &side(&a), &side(&link), &[], Want::Doubles, &Work::default()).unwrap();
        assert!(f.files.is_empty(), "{:?}", f.files);
        // a hard link neither
        let hard = d.path().join("hard");
        std::fs::create_dir(&hard).unwrap();
        std::fs::hard_link(a.join("IMG_0001.jpg"), hard.join("x.jpg")).unwrap();
        let f = find(&mut HashIndex::default(), &side(&a), &side(&hard), &[], Want::Doubles, &Work::default()).unwrap();
        assert!(f.files.is_empty(), "{:?}", f.files);
    }

    #[test]
    fn a_selection_is_only_that_and_a_folder_gone_whole_is_one_line() {
        let (_d, [a, b, sa, _]) = setup();
        let only = Side { root: sa.clone(), only: Some(vec!["sub".into()]) };
        let f = find(&mut HashIndex::default(), &only, &side(&b), &[], Want::Missing, &Work::default()).unwrap();
        assert_eq!((f.checked, names(&f.files)), (2, vec!["IMG_0004.jpg".to_string()]));
        assert_eq!(f.lines, ["  sub/IMG_0004.jpg"]);
        // nowhere in an empty folder: all of it
        let empty = b.join("inbox");
        std::fs::create_dir(&empty).unwrap();
        let f = find(&mut HashIndex::default(), &only, &side(&empty), &[], Want::Missing, &Work::default()).unwrap();
        assert_eq!(f.lines, ["  sub/  (all 2 files, 32)"]);
        // limited on the other side: what is elsewhere there doesn't count
        let there = Side { root: b.clone(), only: Some(vec!["inbox".into()]) };
        let f = find(&mut HashIndex::default(), &side(&a.join("sub")), &there, &[], Want::Missing, &Work::default()).unwrap();
        assert_eq!((f.files.len(), f.only), (2, [None, Some(1)]));
        // a folder in the snapshot
        let f = find(&mut HashIndex::default(), &side(&sa.join("sub")), &side(&b), &[], Want::Missing, &Work::default()).unwrap();
        assert_eq!(f.lines, ["  IMG_0004.jpg"]);
        // a folder that isn't there says so (not: all missing)
        assert!(find(&mut HashIndex::default(), &side(&a), &side(&b.join("gone")), &[], Want::Missing, &Work::default()).is_err());
    }

    #[test]
    fn without_checksums_the_same_size_is_not_called_missing() {
        let (d, [_, b, ..]) = setup();
        // as ncdu writes it: names and sizes only
        let s = d.path().join("ncdu.json");
        std::fs::write(&s, r#"[1,2,{"progname":"ncdu","progver":"1","timestamp":1},[{"name":"/x"},{"name":"a.jpg","asize":16},{"name":"b.jpg","asize":999}]]"#).unwrap();
        let f = find(&mut HashIndex::default(), &side(&s), &side(&b), &[], Want::Missing, &Work::default()).unwrap();
        assert_eq!((names(&f.files), names(&f.unsure)), (vec!["b.jpg".to_string()], vec!["a.jpg".to_string()]));
    }

    #[test]
    fn stops_soon_among_many_files_of_the_same_size() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..1500u64 {
            put(&d.path().join(format!("a/{i}")), &format!("a{i:09}"), T);
            put(&d.path().join(format!("b/{i}")), &format!("b{i:09}"), T + 1000);
        }
        let work = Work::default();
        let ended = std::thread::scope(|s| {
            let t = s.spawn(|| {
                find(&mut HashIndex::default(), &side(&d.path().join("a")), &side(&d.path().join("b")), &[], Want::Missing, &work).unwrap();
                std::time::Instant::now()
            });
            // (once it compares contents: millions of pairs)
            while work.total.load(Relaxed) == 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            let stopped = std::time::Instant::now();
            work.stop();
            t.join().unwrap().saturating_duration_since(stopped)
        });
        println!("stopped after {} ms, {} of {} bytes", ended.as_millis(), work.done.load(Relaxed), work.total.load(Relaxed));
        assert!(ended < std::time::Duration::from_secs(1), "{ended:?}");
    }
}
