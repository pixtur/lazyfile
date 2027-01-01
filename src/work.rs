//! Longer work begun by a command (a snapshot, looking for duplicates, ejecting): how far
//! it is, for the footer, and a way to stop it. File operations have their own
//! ([`crate::ops::Progress`]).
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// Shared between the thread doing it and the footer.
pub struct Work {
    pub label: String,
    /// Bytes done, and how many there are (0: not known, or not yet).
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// `total` is an estimate.
    pub about: bool,
    /// Files come across so far (shown while there's no total).
    pub files: AtomicU64,
    /// It reads at an even pace: its speed and the time left say something.
    pub steady: bool,
    pub can_stop: bool,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) over: AtomicBool,
    pub started: Instant,
}

impl Default for Work {
    fn default() -> Work {
        Work { label: String::new(), done: 0.into(), total: 0.into(), about: false, files: 0.into(), steady: false, can_stop: true, stop: Arc::default(), over: false.into(), started: Instant::now() }
    }
}

impl Work {
    pub fn add(&self, bytes: u64) {
        self.done.fetch_add(bytes, Relaxed);
    }

    /// Writing out a drive: `done` bytes so far, at most `waiting` to come. (Little: no
    /// total, it is over at once.)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn writing(&self, done: u64, waiting: u64) {
        const LITTLE: u64 = 4 << 20;
        let before = self.total.load(Relaxed);
        if before == 0 && waiting < LITTLE {
            return;
        }
        let total = done + waiting;
        // (never up again: what others write meanwhile isn't this drive's)
        self.total.store(if before == 0 { total } else { total.min(before.max(done)) }, Relaxed);
        self.done.store(done, Relaxed);
    }

    /// Stopped with this one, but counted apart: for reading whose bytes aren't progress.
    pub fn quiet(&self) -> Work {
        Work { stop: self.stop.clone(), ..Work::default() }
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }

    pub fn over(&self) -> bool {
        self.over.load(Relaxed)
    }
}

/// Held by whoever does the work: once dropped (also when that fails), it is over.
pub struct Doing(pub Arc<Work>);

impl Drop for Doing {
    fn drop(&mut self) {
        self.0.over.store(true, Relaxed);
    }
}
