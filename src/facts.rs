//! What the selection's items are and how big: asked of the disk in a worker, so drawing
//! (every frame) never waits on a slow one (a phone answers one question at a time, after
//! the copy's next block).
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// An answer is asked for again after this long; the old one shows until then.
const FRESH: Duration = Duration::from_secs(5);
/// How long the first look at a selection waits for its answers: a usual disk has them by
/// then, and nothing flickers.
const WAIT: Duration = Duration::from_millis(20);
/// Answers kept at most.
const MAX: usize = 10_000;

/// An item itself (a link isn't followed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact {
    Dir,
    File(u64),
    Gone,
}

fn look(p: &Path) -> Fact {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => Fact::Dir,
        Ok(m) => Fact::File(m.len()),
        Err(_) => Fact::Gone,
    }
}

#[derive(Default)]
struct State {
    known: HashMap<PathBuf, (Fact, Instant)>,
    /// Being asked by the worker, or waiting for it.
    asked: HashSet<PathBuf>,
    working: bool,
}

#[derive(Default)]
pub struct Facts(Arc<(Mutex<State>, Condvar)>);

impl Facts {
    /// What is known of `paths` (None: not answered yet), in their order. Asks for what's
    /// missing or old in a worker; waits a moment only for items never seen.
    pub fn of(&self, paths: &[&Path]) -> Vec<Option<Fact>> {
        self.of_with(paths, if cfg!(test) { Duration::from_secs(10) } else { WAIT }, look)
    }

    fn of_with(&self, paths: &[&Path], wait: Duration, look: impl Fn(&Path) -> Fact + Send + 'static) -> Vec<Option<Fact>> {
        let (m, cv) = &*self.0;
        let Ok(mut st) = m.lock() else { return vec![None; paths.len()] };
        if st.known.len() > MAX {
            st.known.clear();
        }
        let mut new = false;
        for p in paths {
            let known = st.known.get(*p);
            if known.is_some_and(|(_, t)| t.elapsed() < FRESH) || st.asked.contains(*p) {
                continue;
            }
            new |= known.is_none();
            st.asked.insert(p.to_path_buf());
        }
        if !st.asked.is_empty() && !st.working {
            st.working = true;
            let shared = self.0.clone();
            std::thread::spawn(move || {
                let (m, cv) = &*shared;
                loop {
                    let next = {
                        let Ok(mut st) = m.lock() else { return };
                        let next = st.asked.iter().next().cloned();
                        st.working = next.is_some();
                        next
                    };
                    let Some(p) = next else { return };
                    let fact = look(&p);
                    let Ok(mut st) = m.lock() else { return };
                    st.asked.remove(&p);
                    st.known.insert(p, (fact, Instant::now()));
                    cv.notify_all();
                }
            });
        }
        if new {
            let Ok((waited, _)) = cv.wait_timeout_while(st, wait, |st| paths.iter().any(|p| !st.known.contains_key(*p))) else { return vec![None; paths.len()] };
            st = waited;
        }
        paths.iter().map(|p| st.known.get(*p).map(|k| k.0)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_disk_is_not_waited_for_and_answers_later() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("f"), "abc").unwrap();
        let (f, gone) = (d.path().join("f"), d.path().join("gone"));
        let paths = [d.path(), f.as_path(), gone.as_path()];
        let facts = Facts::default();
        // the disk answers only once it's let go
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let slow = move |p: &Path| {
            let _ = rx.recv();
            look(p)
        };
        assert_eq!(facts.of_with(&paths, Duration::ZERO, slow), [None, None, None]);
        drop(tx);
        let t = Instant::now();
        let mut got = Vec::new();
        while t.elapsed() < Duration::from_secs(5) {
            got = facts.of_with(&paths, Duration::ZERO, look);
            if got.iter().all(Option::is_some) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(got, [Some(Fact::Dir), Some(Fact::File(3)), Some(Fact::Gone)]);
    }
}
