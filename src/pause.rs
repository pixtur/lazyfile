//! Background reading of a drive (the size scan, a search checking what its index knew)
//! waits while files on it go to the trash or come back, while a folder to show is read,
//! and on a slow drive during any long operation (a copy): they'd hold each other up. Other drives are read on.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
pub struct Pause {
    /// How many operations hold each drive (by device number).
    held: Mutex<HashMap<u64, usize>>,
    freed: Condvar,
    /// How many drives are held: nothing to lock when none is.
    any: AtomicUsize,
}

/// The drives of an operation, held until this is dropped.
pub struct Hold {
    pause: Arc<Pause>,
    devs: HashSet<u64>,
}

impl Pause {
    /// Hold the drives `paths` are on (by the folders they're in: the items may be gone).
    pub fn hold<'a>(self: &Arc<Self>, paths: impl Iterator<Item = &'a PathBuf>) -> Hold {
        let folders: HashSet<&Path> = paths.filter_map(|p| p.parent()).collect();
        self.hold_folders(folders.into_iter())
    }

    /// Hold those drives of `paths` that are slow, for a long operation on them. (On a fast
    /// one reading beside it costs little, and waiting would leave sizes unknown for hours.)
    pub fn hold_slow(self: &Arc<Self>, paths: &[PathBuf]) -> Hold {
        // (a target may not be there yet: the nearest folder that is)
        let parents: HashSet<&Path> = paths.iter().filter_map(|p| p.parent()).collect();
        let folders: HashSet<&Path> = parents.into_iter().filter_map(|p| p.ancestors().find(|a| a.is_dir())).collect();
        // (each drive looked at once: a selection can come from many folders)
        let mut by_dev: HashMap<u64, &Path> = HashMap::new();
        for f in folders {
            if let Ok(m) = std::fs::metadata(f) {
                by_dev.entry(dev_of(&m)).or_insert(f);
            }
        }
        self.hold_folders(by_dev.into_values().filter(|f| crate::drives::is_slow(f)))
    }

    /// Hold the drives these folders are on.
    pub fn hold_folders<'a>(self: &Arc<Self>, folders: impl Iterator<Item = &'a Path>) -> Hold {
        let devs: HashSet<u64> = folders.filter_map(|f| std::fs::metadata(f).ok()).map(|m| dev_of(&m)).collect();
        let mut held = self.held.lock().unwrap();
        for d in &devs {
            *held.entry(*d).or_default() += 1;
        }
        self.any.store(held.len(), Ordering::Relaxed);
        drop(held);
        Hold { pause: self.clone(), devs }
    }

    pub fn is_held(&self, dev: u64) -> bool {
        self.any.load(Ordering::Relaxed) > 0 && self.held.lock().unwrap().contains_key(&dev)
    }

    /// Wait until nothing holds the drive, or `stop` says so.
    pub fn wait(&self, dev: u64, stop: impl Fn() -> bool) {
        if self.any.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut held = self.held.lock().unwrap();
        while held.contains_key(&dev) && !stop() {
            held = self.freed.wait_timeout(held, Duration::from_millis(50)).unwrap().0;
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut held = self.pause.held.lock().unwrap();
        for d in &self.devs {
            if let Some(n) = held.get_mut(d) {
                *n -= 1;
                if *n == 0 {
                    held.remove(d);
                }
            }
        }
        self.pause.any.store(held.len(), Ordering::Relaxed);
        self.pause.freed.notify_all();
    }
}

#[cfg(unix)]
pub fn dev_of(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.dev()
}

/// (no device numbers: all drives count as one)
#[cfg(not(unix))]
pub fn dev_of(_m: &std::fs::Metadata) -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_while_held_and_only_for_that_drive() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("f");
        let dev = dev_of(&std::fs::metadata(d.path()).unwrap());
        let p = Arc::new(Pause::default());
        let a = p.hold([&file].into_iter());
        let b = p.hold([&file].into_iter());
        assert!(p.is_held(dev) && !p.is_held(dev.wrapping_add(1)));
        p.wait(dev.wrapping_add(1), || false); // another drive: at once
        p.wait(dev, || true); // told to stop: at once
        drop(a);
        assert!(p.is_held(dev), "the other one still has it");
        let (tx, rx) = std::sync::mpsc::channel();
        let q = p.clone();
        std::thread::spawn(move || {
            q.wait(dev, || false);
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(120)).is_err(), "waits");
        drop(b);
        rx.recv_timeout(Duration::from_secs(5)).expect("goes on");
        assert!(!p.is_held(dev));
    }
}
