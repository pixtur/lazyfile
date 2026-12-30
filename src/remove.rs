//! Deleting for good, file by file: it can be stopped anywhere and counts what went.
//! Links are removed, never followed, also when a folder is swapped for a link meanwhile
//! (each folder is opened from the one above it, refusing links, as the standard library's
//! `remove_dir_all` does, which can't be stopped or asked how far it is).
use anyhow::{Context, Result};
use std::path::Path;

/// Remove `path`: a file, a link, or a folder with all in it. `gone` hears of each file
/// after it went; its error stops everything there.
pub fn remove(path: &Path, gone: &mut dyn FnMut(&Path) -> Result<()>) -> Result<()> {
    if !std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_file(path)?;
        // (it was all there was to do: nothing to stop)
        let _ = gone(path);
        return Ok(());
    }
    empty(path, gone)?;
    Ok(std::fs::remove_dir(path)?)
}

#[cfg(unix)]
fn empty(path: &Path, gone: &mut dyn FnMut(&Path) -> Result<()>) -> Result<()> {
    let fd = rustix::fs::open(path, FOLDER, rustix::fs::Mode::empty()).with_context(|| path.display().to_string())?;
    empty_at(&fd, path, gone)
}

#[cfg(unix)]
const FOLDER: rustix::fs::OFlags = rustix::fs::OFlags::RDONLY.union(rustix::fs::OFlags::DIRECTORY).union(rustix::fs::OFlags::NOFOLLOW).union(rustix::fs::OFlags::CLOEXEC);

/// Remove all in the open folder `dir` (`path`: only for messages).
#[cfg(unix)]
fn empty_at(dir: &std::os::fd::OwnedFd, path: &Path, gone: &mut dyn FnMut(&Path) -> Result<()>) -> Result<()> {
    use rustix::fs::{AtFlags, Dir, FileType, Mode, openat, statat, unlinkat};
    use std::os::unix::ffi::OsStrExt;
    // (read to the end first: removing while reading can skip some)
    let mut items = Vec::new();
    for e in Dir::read_from(dir).with_context(|| path.display().to_string())? {
        let e = e.with_context(|| path.display().to_string())?;
        if !matches!(e.file_name().to_bytes(), b"." | b"..") {
            items.push((e.file_name().to_owned(), e.file_type()));
        }
    }
    for (name, kind) in items {
        let full = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
        let shown = || full.display().to_string();
        let kind = match kind {
            FileType::Unknown => FileType::from_raw_mode(statat(dir, &name, AtFlags::SYMLINK_NOFOLLOW).with_context(shown)?.st_mode),
            k => k,
        };
        if kind == FileType::Directory {
            match openat(dir, &name, FOLDER, Mode::empty()) {
                Ok(sub) => empty_at(&sub, &full, gone)?,
                // (can't be looked into: it still goes if it is empty)
                Err(e) => return unlinkat(dir, &name, AtFlags::REMOVEDIR).map_err(|_| e).with_context(shown),
            }
            unlinkat(dir, &name, AtFlags::REMOVEDIR).with_context(shown)?;
        } else {
            unlinkat(dir, &name, AtFlags::empty()).with_context(shown)?;
            gone(&full)?;
        }
    }
    Ok(())
}

/// (Elsewhere: what is directly in it one by one, each by the standard library.)
#[cfg(not(unix))]
fn empty(path: &Path, gone: &mut dyn FnMut(&Path) -> Result<()>) -> Result<()> {
    let items: Vec<std::fs::DirEntry> = std::fs::read_dir(path)?.collect::<std::io::Result<_>>()?;
    for e in items {
        let full = e.path();
        let folder = e.file_type()?.is_dir();
        if folder { std::fs::remove_dir_all(&full) } else { std::fs::remove_file(&full).or_else(|_| std::fs::remove_dir(&full)) }.with_context(|| full.display().to_string())?;
        gone(&full)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("x/a/b/empty")).unwrap();
        std::fs::create_dir(d.path().join("keep")).unwrap();
        for f in ["x/1", "x/a/2", "x/a/b/3", "keep/safe"] {
            std::fs::write(d.path().join(f), "x").unwrap();
        }
        d
    }

    #[test]
    fn a_folder_goes_with_all_in_it_and_is_counted() {
        let d = tree();
        let mut n = 0;
        remove(&d.path().join("x"), &mut |_| {
            n += 1;
            Ok(())
        })
        .unwrap();
        assert!(!d.path().join("x").exists() && d.path().join("keep/safe").exists());
        assert_eq!(n, 3);
    }

    #[cfg(unix)]
    #[test]
    fn links_go_not_what_they_lead_to() {
        let d = tree();
        let link = |at: &str, to: &str| std::os::unix::fs::symlink(d.path().join(to), d.path().join(at)).unwrap();
        link("x/a/folder", "keep");
        link("x/file", "keep/safe");
        link("x/broken", "nowhere");
        link("top", "keep");
        remove(&d.path().join("x"), &mut |_| Ok(())).unwrap();
        remove(&d.path().join("top"), &mut |_| Ok(())).unwrap();
        assert!(!d.path().join("x").exists() && std::fs::symlink_metadata(d.path().join("top")).is_err());
        assert!(d.path().join("keep/safe").exists());
    }

    #[test]
    fn it_stops_where_told_and_the_rest_stays() {
        let d = tree();
        let mut n = 0;
        let r = remove(&d.path().join("x"), &mut |_| {
            n += 1;
            if n == 2 { anyhow::bail!("stop") } else { Ok(()) }
        });
        assert!(r.is_err() && d.path().join("x").exists());
        let left = ["x/1", "x/a/2", "x/a/b/3"].iter().filter(|f| d.path().join(f).exists()).count();
        assert_eq!(left, 1);
    }
}
