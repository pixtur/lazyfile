//! Thumbnails for the picture strip: made by a few workers, nearest to the focus first,
//! kept in memory and (for files on this computer's own disks) in the cache folder.
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Instant, SystemTime};

use crate::preview::{Encode, Part};
use crate::theme::Kind;

/// Long side in pixels of what the cache keeps: any window's strip is made from that.
const SIDE: u32 = 480;
/// Decoding a photo takes up to 100 MB: only so many at a time.
const WORKERS: usize = 4;
/// Kept in memory at most.
const MAX: usize = 300;
/// The cache folder may grow to this size; then the oldest go until it's at three quarters.
const CACHE_MAX: u64 = 200 * 1024 * 1024;

/// A file as it was when its thumbnail was made, the thumbnail's longest side, and which
/// part of the file it shows, if only one.
pub type Key = (PathBuf, Option<SystemTime>, u32, Option<(u32, (u32, u32))>);

pub struct Thumb {
    /// Its number, never used twice: what the terminal knows it by.
    pub n: u32,
    /// Encoded for the terminal.
    pub data: Vec<u8>,
    /// Its size in pixels.
    pub px: (u32, u32),
}

impl Thumb {
    pub fn new(data: Vec<u8>, px: (u32, u32)) -> Thumb {
        static N: AtomicU32 = AtomicU32::new(0);
        Thumb { n: N.fetch_add(1, Ordering::Relaxed), data, px }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub size: u64,
    pub kind: Kind,
    pub encode: Encode,
    /// Its longest side in pixels.
    pub side: u32,
    /// May be kept in the cache folder (not what is on a stick or a phone).
    pub keep: bool,
    /// Of this position in a video, not of the file as such (never kept in the cache).
    pub part: Option<Part>,
}

impl Want {
    pub fn key(&self) -> Key {
        (self.path.clone(), self.modified, self.side, self.part.map(|p| (p.step, p.fit)))
    }
}

/// Whether files of this kind have a picture to show in the strip.
pub fn has_picture(kind: Kind) -> bool {
    matches!(kind, Kind::Image | Kind::Video | Kind::Pdf)
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Want>,
    working: HashSet<Key>,
}

pub struct Thumbs {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    /// What was made, and when it came (None: no picture in it).
    done: HashMap<Key, (Option<Arc<Thumb>>, Instant)>,
    asked: Vec<Want>,
    cache: Option<PathBuf>,
    started: bool,
}

impl Thumbs {
    pub fn new(cache: Option<PathBuf>) -> Thumbs {
        Thumbs { queue: Default::default(), done: HashMap::new(), asked: Vec::new(), cache, started: false }
    }

    pub fn get(&self, key: &Key) -> Option<&(Option<Arc<Thumb>>, Instant)> {
        self.done.get(key)
    }

    /// Some asked for aren't there yet.
    pub fn pending(&self) -> bool {
        self.asked.iter().any(|w| !self.done.contains_key(&w.key()))
    }

    pub fn arrived(&mut self, key: Key, t: Option<Thumb>) {
        if self.done.len() >= MAX {
            // the oldest half (what's in the strip again is read from the cache)
            let mut times: Vec<Instant> = self.done.values().map(|v| v.1).collect();
            times.sort();
            let mid = times[times.len() / 2];
            self.done.retain(|_, v| v.1 > mid);
        }
        self.done.insert(key, (t.map(Arc::new), Instant::now()));
    }

    /// Make these next, in this order, instead of what was still waiting.
    pub fn ask(&mut self, wants: Vec<Want>, out: impl Fn(Key, Option<Thumb>) + Send + Clone + 'static) {
        let wants: Vec<Want> = wants.into_iter().filter(|w| !self.done.contains_key(&w.key())).collect();
        if wants == self.asked {
            return;
        }
        let (m, cv) = &*self.queue;
        if let Ok(mut q) = m.lock() {
            q.waiting = wants.iter().filter(|w| !q.working.contains(&w.key())).cloned().collect();
        }
        cv.notify_all();
        self.asked = wants;
        if !self.started && !self.asked.is_empty() {
            self.started = true;
            for i in 0..WORKERS {
                let (queue, cache, out) = (self.queue.clone(), self.cache.clone(), out.clone());
                let _ = std::thread::Builder::new().name(format!("thumbs-{i}")).spawn(move || {
                    if let Some(c) = cache.as_ref().filter(|_| i == 0) {
                        prune(c, CACHE_MAX);
                    }
                    work(&queue, cache.as_deref(), out)
                });
            }
        }
    }
}

fn work(queue: &(Mutex<Queue>, Condvar), cache: Option<&Path>, out: impl Fn(Key, Option<Thumb>)) {
    let (m, cv) = queue;
    loop {
        let w = {
            let Ok(mut q) = m.lock() else { return };
            loop {
                if let Some(w) = q.waiting.pop_front() {
                    q.working.insert(w.key());
                    break w;
                }
                q = match cv.wait(q) {
                    Ok(q) => q,
                    Err(_) => return,
                };
            }
        };
        let key = w.key();
        // (a bug that panics on one file doesn't take the worker down)
        let t = std::panic::catch_unwind(|| make(&w, cache)).unwrap_or(None);
        out(key.clone(), t);
        if let Ok(mut q) = m.lock() {
            q.working.remove(&key);
        }
    }
}

fn make(w: &Want, cache: Option<&Path>) -> Option<Thumb> {
    if let Some(part) = &w.part {
        let img = part_kept(w, part)?;
        // (a small video isn't enlarged)
        let (fw, fh) = part.fit;
        let img = if img.width() > fw || img.height() > fh { img.resize(fw, fh, image::imageops::FilterType::Triangle) } else { img };
        let px = (img.width(), img.height());
        return Some(Thumb::new(crate::preview::encode(&img, w.encode, 1)?, px));
    }
    let file = cache.filter(|_| w.keep).map(|d| cache_file(d, w));
    let kept = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| image::load_from_memory(&b).ok());
    let img = match kept {
        Some(img) => img,
        None => {
            let img = crate::preview::picture(&w.path, w.kind)?;
            let img = if img.width().max(img.height()) > SIDE { img.thumbnail(SIDE, SIDE) } else { img };
            if let Some(f) = file {
                // (what is transparent stays so)
                crate::preview::encode(&img, Encode::PngOrJpeg, 1).into_iter().for_each(|b| save(&f, &b));
            }
            img
        }
    };
    let img = if img.width().max(img.height()) > w.side { img.resize(w.side, w.side, image::imageops::FilterType::Triangle) } else { img };
    let px = (img.width(), img.height());
    Some(Thumb::new(crate::preview::encode(&img, w.encode, 1)?, px))
}

/// A part's picture, larger than the thumbnail: the last ones are kept, for the strip in its
/// other size (`→` widens the preview).
fn part_kept(w: &Want, part: &Part) -> Option<image::DynamicImage> {
    type Kept = VecDeque<((PathBuf, Option<SystemTime>, u32, u32), image::DynamicImage)>;
    const KEPT: usize = 64;
    static LAST: Mutex<Kept> = Mutex::new(VecDeque::new());
    let side = part.fit.0.max(part.fit.1).max(SIDE);
    let key = (w.path.clone(), w.modified, part.step, side);
    if let Some((_, img)) = LAST.lock().ok()?.iter().find(|(k, _)| *k == key) {
        return Some(img.clone());
    }
    let img = crate::preview::part(&w.path, &Part { fit: (side, side), ..*part })?;
    let mut last = LAST.lock().ok()?;
    if last.len() >= KEPT {
        last.pop_front();
    }
    last.push_back((key, img.clone()));
    Some(img)
}

const EXT: &str = "thumb";

fn cache_file(dir: &Path, w: &Want) -> PathBuf {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&w.path, w.modified, w.size, SIDE).hash(&mut h);
    dir.join(format!("{:016x}.{EXT}", h.finish()))
}

fn save(f: &Path, picture: &[u8]) {
    let Some(dir) = f.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    // what your pictures show is nobody else's business
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    // under another name first: one cut off never passes for a picture
    let part = f.with_extension(format!("{}-{:?}.part", std::process::id(), std::thread::current().id()));
    if std::fs::write(&part, picture).is_err() || std::fs::rename(&part, f).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

/// Remove the oldest thumbnails once they take more than `max` bytes. Only lazyfile's own
/// (by their names), nothing else that may be in the folder.
fn prune(dir: &Path, max: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let ours = |p: &Path| p.extension().is_some_and(|e| e == EXT) && p.file_stem().is_some_and(|s| s.len() == 16 && s.to_string_lossy().chars().all(|c| c.is_ascii_hexdigit()));
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter(|e| ours(&e.path()))
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= max {
        return;
    }
    files.sort();
    for (_, len, p) in files {
        if total <= max / 4 * 3 {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(p: &Path, keep: bool) -> Want {
        Want { path: p.to_path_buf(), modified: None, size: 1, kind: Kind::Image, encode: Encode::PngOrJpeg, side: 96, keep, part: None }
    }

    #[test]
    fn made_once_then_from_the_cache() {
        let d = tempfile::tempdir().unwrap();
        let (f, cache) = (d.path().join("photo-001.png"), d.path().join("cache"));
        image::RgbImage::new(960, 480).save(&f).unwrap();
        // on a stick: nothing is kept
        assert!(make(&want(&f, false), Some(&cache)).is_some());
        assert!(!cache.exists());
        let t = make(&want(&f, true), Some(&cache)).unwrap();
        assert_eq!(t.px, (96, 48));
        std::fs::write(&f, "no picture any more").unwrap();
        let again = make(&want(&f, true), Some(&cache)).unwrap();
        assert_eq!((again.px, &again.data), (t.px, &t.data), "from the cache");
        assert_ne!(again.n, t.n);
        assert!(make(&want(&f, false), Some(&cache)).is_none());
        // another window, another size: from the cache too
        assert_eq!(make(&Want { side: 200, ..want(&f, true) }, Some(&cache)).unwrap().px, (200, 100));
        // a broken one there: not taken for a picture
        for e in std::fs::read_dir(&cache).unwrap() {
            std::fs::write(e.unwrap().path(), [1; 20]).unwrap();
        }
        assert!(make(&want(&f, true), Some(&cache)).is_none());
    }

    #[test]
    fn the_cache_loses_its_oldest_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..8u64 {
            let p = d.path().join(format!("{i:016x}.{EXT}"));
            std::fs::write(&p, [0; 100]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(i)).unwrap();
        }
        std::fs::write(d.path().join("notes.txt"), [0; 5000]).unwrap();
        prune(d.path(), 800);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 9, "not over the limit");
        prune(d.path(), 400);
        let mut left: Vec<String> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["0000000000000005.thumb", "0000000000000006.thumb", "0000000000000007.thumb", "notes.txt"]);
    }

    #[test]
    fn asked_for_ones_arrive_and_are_not_made_again() {
        let d = tempfile::tempdir().unwrap();
        let (f, no) = (d.path().join("photo-001.png"), d.path().join("photo-002.png"));
        image::RgbImage::new(8, 8).save(&f).unwrap();
        std::fs::write(&no, "").unwrap();
        let mut t = Thumbs::new(None);
        let (tx, rx) = std::sync::mpsc::channel();
        let out = move |k, t| {
            let _ = tx.send((k, t));
        };
        t.ask(vec![want(&f, false), want(&no, false)], out.clone());
        for _ in 0..2 {
            let (k, got) = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            t.arrived(k, got);
        }
        assert!(t.get(&(f.clone(), None, 96, None)).is_some_and(|x| x.0.is_some()));
        assert!(t.get(&(no.clone(), None, 96, None)).is_some_and(|x| x.0.is_none()), "known to have none");
        t.ask(vec![want(&f, false), want(&no, false)], out);
        assert!(t.queue.0.lock().unwrap().waiting.is_empty());
    }
}
