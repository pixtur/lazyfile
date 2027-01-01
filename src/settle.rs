//! Copies to a stick, a card or an external disk are written out as they go (Linux). Left
//! to the system, gigabytes wait in memory: the bar runs ahead, the copy is called done, and
//! a stick pulled out then has empty files on it. Written out a portion at a time, the bar
//! shows what has arrived, and the end of the operation is the end of the writing.
use std::cell::RefCell;
use std::path::Path;
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
/// Bytes written between two times of writing out: at first, and the limits.
const FIRST: u64 = 8 * MIB;
const LIMITS: (u64, u64) = (4 * MIB, 256 * MIB);
/// Written out at least this often (many small files).
const EVERY: Duration = Duration::from_secs(2);

struct Settle {
    /// A folder on the drive written to (opened once a drive), and its device number; None:
    /// a drive that stays, left to the system.
    on: Option<(u64, Option<std::fs::File>)>,
    /// The running step writes there.
    active: bool,
    /// Bytes since it was written out last, and when that was.
    bytes: u64,
    at: Instant,
    portion: u64,
    failed: Option<std::io::Error>,
}

thread_local! {
    static NOW: RefCell<Settle> = RefCell::new(fresh());
    /// Tests: how often it was written out.
    #[cfg(all(test, target_os = "linux"))]
    pub static TIMES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn fresh() -> Settle {
    Settle { on: None, active: false, bytes: 0, at: Instant::now(), portion: FIRST, failed: None }
}

impl Settle {
    fn write_out(&mut self) {
        let Some((_, Some(dir))) = &self.on else { return };
        if self.bytes == 0 {
            return;
        }
        let t = Instant::now();
        if let Err(e) = sync(dir) {
            self.failed.get_or_insert(e);
        }
        self.portion = next_portion(self.portion, t.elapsed());
        self.bytes = 0;
        self.at = Instant::now();
    }
}

/// A slow stick: small portions, so the bar keeps moving; a fast disk: large ones, which
/// hold it up less.
fn next_portion(portion: u64, took: Duration) -> u64 {
    let next = match took.as_millis() {
        0..100 => portion * 2,
        100..500 => portion,
        _ => portion / 2,
    };
    next.clamp(LIMITS.0, LIMITS.1)
}

#[cfg(target_os = "linux")]
fn sync(dir: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    #[cfg(test)]
    TIMES.with(|t| t.set(t.get() + 1));
    // SAFETY: an open file's descriptor
    if unsafe { libc::syncfs(dir.as_raw_fd()) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(not(target_os = "linux"))]
fn sync(_dir: &std::fs::File) -> std::io::Result<()> {
    Ok(())
}

/// A step begins that writes `to` (None: one that writes no files' content).
pub fn step(to: Option<&Path>) {
    if !cfg!(target_os = "linux") {
        return;
    }
    NOW.with(|s| {
        let mut s = s.borrow_mut();
        s.active = false;
        let Some(dir) = to.and_then(Path::parent) else { return };
        let Ok(m) = std::fs::metadata(dir) else { return };
        let dev = crate::pause::dev_of(&m);
        if s.on.as_ref().is_none_or(|(d, _)| *d != dev) {
            // (another drive: the one before is finished with)
            s.write_out();
            let leaves = crate::drives::leaves(dir);
            s.on = Some((dev, leaves.then(|| std::fs::File::open(dir).ok()).flatten()));
            s.bytes = 0;
            s.at = Instant::now();
            s.portion = FIRST;
        }
        s.active = true;
    });
}

/// `bytes` were written by the running step.
pub fn wrote(bytes: u64) {
    NOW.with(|s| {
        let mut s = s.borrow_mut();
        if !s.active {
            return;
        }
        s.bytes += bytes;
        if s.bytes >= s.portion || s.at.elapsed() >= EVERY {
            s.write_out();
        }
    });
}

/// The operation is over: the rest is written out, and nothing on the drive stays open. The
/// first error there was, of all the writing.
pub fn finish() -> Result<(), std::io::Error> {
    let mut s = NOW.with(|s| s.replace(fresh()));
    s.write_out();
    s.failed.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portions_follow_the_speed_of_the_drive() {
        let ms = Duration::from_millis;
        assert_eq!(next_portion(8 * MIB, ms(20)), 16 * MIB);
        assert_eq!(next_portion(8 * MIB, ms(300)), 8 * MIB);
        assert_eq!(next_portion(8 * MIB, ms(900)), 4 * MIB);
        assert_eq!(next_portion(4 * MIB, ms(9000)), 4 * MIB);
        assert_eq!(next_portion(256 * MIB, ms(1)), 256 * MIB);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_stick_is_written_out_as_it_goes_and_at_the_end() {
        let d = tempfile::tempdir().unwrap();
        let times = || TIMES.with(|t| t.replace(0));
        let fs = |fs: &str| crate::drives::TEST_FS.with(|t| *t.borrow_mut() = Some(fs.into()));
        fs("exfat");
        times();
        step(Some(&d.path().join("a.mov")));
        (0..20).for_each(|_| wrote(MIB));
        assert!(times() >= 1, "while it copies");
        wrote(1);
        // (a step that writes nothing: what it reports isn't bytes)
        step(None);
        wrote(u64::MAX / 2);
        assert_eq!(times(), 0);
        finish().unwrap();
        assert_eq!(times(), 1, "the rest");
        assert_eq!(crate::drives::own_open(d.path()), None);
        finish().unwrap();
        assert_eq!(times(), 0, "nothing was written");
    }
}
