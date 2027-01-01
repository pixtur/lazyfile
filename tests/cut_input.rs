//! Keys typed after an escape sequence that lost its end arrive (the patched crossterm in
//! `vendor/`): lazyfile runs in a pseudo-terminal, and its key log says what came through.
#![cfg(target_os = "linux")]
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Term {
    child: Child,
    pty: std::fs::File,
    dir: tempfile::TempDir,
}

impl Drop for Term {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Term {
    /// lazyfile in an empty folder, with settings of its own, its search open. None: no
    /// pseudo-terminals here.
    fn start() -> Option<Term> {
        let dir = tempfile::tempdir().unwrap();
        let (mut main, mut side) = (0, 0);
        let size = libc::winsize { ws_row: 24, ws_col: 100, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: both descriptors are written by a call that succeeded, and owned below
        let (pty, side) = unsafe {
            if libc::openpty(&mut main, &mut side, std::ptr::null_mut(), std::ptr::null(), &size) != 0 {
                return None;
            }
            libc::fcntl(main, libc::F_SETFL, libc::O_NONBLOCK);
            libc::fcntl(main, libc::F_SETFD, libc::FD_CLOEXEC);
            (std::fs::File::from_raw_fd(main), OwnedFd::from_raw_fd(side))
        };
        let files = dir.path().join("files");
        std::fs::create_dir(&files).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lazyfile"));
        cmd.arg(&files).env("HOME", dir.path()).env("TERM", "xterm-256color").env("LAZYFILE_KEYLOG", dir.path().join("keys"));
        for v in ["CONFIG", "STATE", "CACHE", "DATA"] {
            cmd.env(format!("XDG_{v}_HOME"), dir.path().join(v));
        }
        // (the icons are chosen: no question at the first start)
        std::fs::create_dir_all(dir.path().join("CONFIG/lazyfile")).unwrap();
        std::fs::write(dir.path().join("CONFIG/lazyfile/config.toml"), "icons = \"nerd\"\n").unwrap();
        let child = cmd.stdin(Stdio::from(side.try_clone().unwrap())).stdout(Stdio::from(side.try_clone().unwrap())).stderr(Stdio::from(side)).spawn().unwrap();
        let mut t = Term { child, pty, dir };
        // it's up once a key gets through
        let start = Instant::now();
        while !t.keys().contains('/') {
            assert!(start.elapsed() < Duration::from_secs(20), "lazyfile takes no keys");
            t.run(500);
            t.send(b"/");
            t.run(200);
        }
        Some(t)
    }

    /// Read what it draws for a while, answering what it asks the terminal.
    fn run(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut buf = [0; 65536];
        while Instant::now() < end {
            match self.pty.read(&mut buf) {
                Ok(n) if buf[..n].windows(3).any(|w| w == b"\x1b[c") => self.send(b"\x1b[?62c"),
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.pty.write_all(bytes).unwrap();
    }

    /// The characters that arrived as keys so far.
    fn keys(&self) -> String {
        let log = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        log(&self.dir.path().join("keys")).split("Press Char('").skip(1).filter_map(|s| s.chars().next()).collect()
    }

    /// The keys that arrive of `abcd` typed after `cut`, `wait` later.
    fn after(&mut self, cut: &[u8], wait: u64) -> String {
        let before = self.keys().len();
        self.send(cut);
        self.run(wait);
        for k in b"abcd" {
            self.send(&[*k]);
            self.run(60);
        }
        self.run(150);
        self.keys()[before..].to_string()
    }
}

#[test]
fn keys_arrive_after_a_cut_off_mouse_report() {
    let Some(mut t) = Term::start() else { return };
    assert_eq!(t.after(b"", 50), "abcd");
    assert_eq!(t.after(b"\x1b[<0;12", 50), "abcd", "a key ends it");
    assert_eq!(t.after(b"\x1b[<35;4;\x1b[I", 50), "abcd", "the focus coming back ends it");
    // whole ones are still read as such, also in two parts
    assert_eq!(t.after(b"\x1b[<35;4;7M", 50), "abcd");
    t.send(b"\x1b[<35;4");
    t.run(80);
    assert_eq!(t.after(b";7M", 50), "abcd");
}

#[test]
fn keys_arrive_after_a_paste_without_its_end() {
    let Some(mut t) = Term::start() else { return };
    assert_eq!(t.after(b"\x1b[200~x", 1400), "abcd", "over after a second");
    assert_eq!(t.after(b"\x1b[200~x\x1b[<0y\x1b[201~", 50), "abcd", "a whole one, an ESC in its text");
    // one that comes slowly stays one paste
    t.send(b"\x1b[200~x");
    t.run(600);
    t.send(b"y");
    t.run(600);
    assert_eq!(t.after(b"z\x1b[201~", 50), "abcd");
}
