//! Drives: USB sticks, SD cards and external disks the desktop mounted (on Windows: the
//! drive letters, the built-in disks too). Found in the mount table or the drive letters
//! (polled by a worker), shown in the sidebar with their free space.
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// Where it is mounted.
    pub root: PathBuf,
    /// Its name: the mount folder's name (the desktop names it after the volume label).
    pub label: String,
    /// File system type (vfat, exfat, ext4, …).
    pub fs: String,
    /// The block device (/dev/sdb1).
    pub dev: String,
    pub free: u64,
    pub total: u64,
    /// Mounted read-only (`ro`): nothing can be written there.
    pub read_only: bool,
    /// A disk that stays (Windows' built-in drives, `C:`): listed, never ejected, and its
    /// folders can be bookmarked.
    pub internal: bool,
}

impl Drive {
    /// Free space as a share of the total, 0.0 … 1.0.
    pub fn free_share(&self) -> f64 {
        if self.total == 0 { 1.0 } else { self.free as f64 / self.total as f64 }
    }

    /// Its short name, for the path line: a drive letter alone (`C:`, not `C: Windows`),
    /// else the label.
    pub fn short_name(&self) -> String {
        match self.label.split_once(' ') {
            Some((letter, _)) if letter.len() == 2 && letter.ends_with(':') => letter.to_string(),
            _ => self.label.clone(),
        }
    }
}

/// The file system's UUID of a block device (`/dev/sdb1`), from `/dev/disk/by-uuid`:
/// the same drive keeps it wherever it is mounted.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn fs_uuid(dev: &str) -> Option<String> {
    let dev = std::fs::canonicalize(dev).ok()?;
    std::fs::read_dir("/dev/disk/by-uuid").ok()?.flatten().find_map(|e| {
        (std::fs::canonicalize(e.path()).ok()? == dev).then(|| e.file_name().to_string_lossy().into_owned())
    })
}

/// The volume's UUID, asked at the folder it is mounted in.
#[cfg(target_os = "macos")]
pub fn fs_uuid(dev: &str) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    let at = mount_table().lines().find_map(|l| {
        let mut it = l.split(' ').map(unescape);
        (it.next()? == dev).then(|| it.next())?
    })?;
    let at = std::ffi::CString::new(Path::new(&at).as_os_str().as_bytes()).ok()?;
    // SAFETY: plain numbers; zero asks for nothing
    let mut ask: libc::attrlist = unsafe { std::mem::zeroed() };
    ask.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    ask.volattr = libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID;
    // the length of the answer (4 bytes), then the UUID
    let mut answer = [0u8; 20];
    // SAFETY: a valid C string, the list asked for and a buffer with its length
    let ok = unsafe { libc::getattrlist(at.as_ptr(), (&raw mut ask).cast(), answer.as_mut_ptr().cast(), answer.len(), 0) } == 0;
    let (len, uuid) = answer.split_at(4);
    (ok && len == 20u32.to_ne_bytes() && uuid.iter().any(|b| *b != 0)).then(|| uuid.iter().map(|b| format!("{b:02X}")).collect())
}

/// The volume's serial number (`dev` is the drive's root, `E:\`), written as Linux writes
/// a FAT file system's UUID: the same stick keeps it under any letter.
#[cfg(windows)]
pub fn fs_uuid(dev: &str) -> Option<String> {
    let s = win::volume(Path::new(dev))?.serial;
    Some(format!("{:04X}-{:04X}", s >> 16, s & 0xFFFF))
}

/// Where desktops mount removable drives (the user's own folders first).
pub fn default_roots() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        return vec![PathBuf::from("/Volumes")];
    }
    let user = std::env::var("USER").unwrap_or_default();
    let mut v = Vec::new();
    if !user.is_empty() {
        v.push(PathBuf::from("/run/media").join(&user));
        v.push(PathBuf::from("/media").join(&user));
    }
    v.push(PathBuf::from("/media"));
    v.push(PathBuf::from("/mnt"));
    v
}

/// What is mounted, as Linux writes it in /proc/mounts: a line each, `device folder type
/// options`, spaces in them as `\040`.
#[cfg(not(target_os = "macos"))]
pub fn mount_table() -> String {
    std::fs::read_to_string("/proc/mounts").unwrap_or_default()
}

/// The same from macOS, with the options `ro`, `local` (a disk, not a network) and
/// `nobrowse` (the system's own volumes, which the Finder doesn't show either).
#[cfg(target_os = "macos")]
pub fn mount_table() -> String {
    let size = std::mem::size_of::<libc::statfs>();
    // SAFETY: without a buffer it only counts
    let n = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    // (room for some mounted in between)
    let room = n.max(0) as usize + 8;
    let mut all: Vec<libc::statfs> = Vec::with_capacity(room);
    // SAFETY: the buffer holds `room` entries, and its size is given; as many as it says
    // are filled in
    unsafe {
        let n = libc::getfsstat(all.as_mut_ptr(), (room * size) as libc::c_int, libc::MNT_NOWAIT);
        all.set_len((n.max(0) as usize).min(room));
    }
    let text = |s: &[libc::c_char]| {
        let bytes: Vec<u8> = s.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    all.iter()
        .map(|m| {
            let has = |flag: libc::c_int| m.f_flags & flag as u32 != 0;
            mount_line(&text(&m.f_mntfromname), &text(&m.f_mntonname), &text(&m.f_fstypename), has(libc::MNT_RDONLY), has(libc::MNT_LOCAL), has(libc::MNT_DONTBROWSE))
        })
        .collect()
}

/// A line of [`mount_table`] on macOS. FAT and exFAT may come as `lifs` from
/// `msdos://disk4s1/STICK`: the type is in front there.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mount_line(dev: &str, at: &str, fs: &str, ro: bool, local: bool, hidden: bool) -> String {
    let fs = if fs == "lifs" { dev.split_once("://").map_or(fs, |(scheme, _)| scheme) } else { fs };
    let options: String = [(true, if ro { "ro" } else { "rw" }), (local, ",local"), (hidden, ",nobrowse")].into_iter().filter(|o| o.0).map(|o| o.1).collect();
    let escape = |s: &str| s.replace('\\', "\\134").replace(' ', "\\040").replace('\t', "\\011").replace('\n', "\\012");
    format!("{} {} {} {options}\n", escape(dev), escape(at), escape(fs))
}

/// The drives in a mount table ([`mount_table`]): block devices mounted below
/// one of `roots` (not a root itself), in mount order.
/// Drives in the mount table: (mount point, file system, device, read-only).
pub fn parse(mounts: &str, roots: &[PathBuf]) -> Vec<(PathBuf, String, String, bool)> {
    let mut out: Vec<(PathBuf, String, String, bool)> = Vec::new();
    for l in mounts.lines() {
        let mut it = l.split_whitespace();
        let (Some(dev), Some(mp), Some(fs)) = (it.next(), it.next(), it.next()) else { continue };
        let options = it.next().unwrap_or_default();
        let option = |name: &str| options.split(',').any(|o| o == name);
        let ro = option("ro");
        // local disks only: network mounts aren't drives to plug out
        // phones (ifuse) count wherever they are mounted
        let phone = fs == crate::phones::FS;
        if !dev.starts_with("/dev/") && !option("local") && !phone || option("nobrowse") {
            continue;
        }
        let mp = PathBuf::from(unescape(mp));
        if (phone || roots.iter().any(|r| mp.starts_with(r) && mp != *r)) && !out.iter().any(|(p, ..)| *p == mp) {
            out.push((mp, fs.to_string(), dev.to_string(), ro));
        }
    }
    out
}

/// /proc/mounts writes spaces and the like as octal escapes (`\040`).
pub fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `a` and `b` are on the same file system (a move there is a rename).
#[cfg(unix)]
pub fn same_fs(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::symlink_metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev(),
        _ => true,
    }
}

#[cfg(windows)]
pub fn same_fs(a: &Path, b: &Path) -> bool {
    match (win::volume_root(a), win::volume_root(b)) {
        (Some(x), Some(y)) => x.as_os_str().eq_ignore_ascii_case(y.as_os_str()),
        _ => true,
    }
}

#[cfg(not(any(unix, windows)))]
pub fn same_fs(_a: &Path, _b: &Path) -> bool {
    true
}

/// The file system type holding `p`, lowercase: "ntfs", "fat32", "exfat".
#[cfg(windows)]
pub fn fs_type(p: &Path) -> Option<String> {
    Some(win::volume(&win::volume_root(p)?)?.fs.to_lowercase())
}

/// The file system type holding `p` (from the mount table), e.g. "vfat".
#[cfg(not(windows))]
pub fn fs_type(p: &Path) -> Option<String> {
    #[cfg(test)]
    if let Some(fs) = TEST_FS.with(|t| t.borrow().clone()) {
        return Some(fs);
    }
    let p = std::fs::canonicalize(p).ok()?;
    let text = mount_table();
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let _dev = it.next()?;
            let mp = PathBuf::from(unescape(it.next()?));
            Some((mp, it.next()?.to_string()))
        })
        .filter(|(mp, _)| p.starts_with(mp))
        .max_by_key(|(mp, _)| mp.as_os_str().len())
        .map(|(_, fs)| fs)
}

#[cfg(test)]
thread_local! {
    /// Tests: the file system every path is on (a FAT drive, without one).
    pub static TEST_FS: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// Tests: folders taken as on a read-only mount (and everything below them).
    pub static TEST_RO: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// FAT32 holds no file of 4 GiB or more.
pub const FAT_MAX_FILE: u64 = 4 * 1024 * 1024 * 1024 - 1;

/// What would go wrong copying `items` (name, size, is folder) onto a file system of type
/// `fs` with `free` bytes: a message naming the problem and the first items, or None.
pub fn check_fit(items: &[(String, u64, bool)], fs: &str, free: Option<u64>, target: &str) -> Option<String> {
    let needed: u64 = items.iter().filter(|i| !i.2).map(|i| i.1).sum();
    let human = crate::listing::human_size;
    if let Some(free) = free
        && needed > free
    {
        return Some(format!("Not enough room on {target}: needs {}, {} free", human(needed), human(free)));
    }
    let first = |v: &[&String]| {
        let mut s = v.iter().take(3).map(|n| visible_name(n)).collect::<Vec<_>>().join(", ");
        if v.len() > 3 {
            s.push_str(", …");
        }
        s
    };
    let fat32 = matches!(fs, "vfat" | "msdos" | "fat" | "fat32");
    if fat32 {
        let big: Vec<&String> = items.iter().filter(|i| !i.2 && i.1 > FAT_MAX_FILE).map(|i| &i.0).collect();
        if !big.is_empty() {
            return Some(format!("{target} is FAT32, which holds no file over 4 GB: {} ({})", first(&big), big.len()));
        }
    }
    if fat32 || fs == "exfat" {
        let bad: Vec<&String> = items.iter().filter(|i| !fat_name_ok(&i.0)).map(|i| &i.0).collect();
        if !bad.is_empty() {
            return Some(format!("{target} ({fs}) can't hold these names (no : ? * \" < > | \\, no trailing dot or space): {} ({})", first(&bad), bad.len()));
        }
    }
    None
}

/// Whether reading in the background slows other work on the drive of `p` down: a USB drive,
/// a spinning disk, a network share, exFAT and FAT.
pub fn is_slow(p: &Path) -> bool {
    fs_type(p).is_some_and(|fs| fat_names(&fs)) || crate::sizes::is_remote(p) || slow_device(p)
}

/// Whether the drive of `p` is one to be pulled out: connected over USB, or FAT or exFAT
/// (cards, in any reader).
pub fn leaves(p: &Path) -> bool {
    fs_type(p).is_some_and(|fs| fat_names(&fs)) || on_usb(p)
}

/// The block device `p` is on, in /sys. (A file system over several devices has none.)
#[cfg(target_os = "linux")]
fn device(p: &Path) -> Option<PathBuf> {
    let dev = crate::pause::dev_of(&std::fs::metadata(p).ok()?);
    std::fs::canonicalize(format!("/sys/dev/block/{}:{}", libc::major(dev), libc::minor(dev))).ok()
}

/// How far writing out the drive at `root` is, kept in `work` until it is over: what its
/// device has written since, against what the system still holds in memory. That counts
/// every drive's, so the total is at most this, and shrinks as others are written.
#[cfg(target_os = "linux")]
pub fn follow_writing(root: &Path, work: std::sync::Arc<crate::work::Work>) {
    // (found now: the device stays when the drive is off the mount table)
    let Some(stat) = device(root).map(|d| d.join("stat")) else { return };
    let written = move || written_bytes(&std::fs::read_to_string(&stat).ok()?);
    let waiting = || waiting_bytes(&std::fs::read_to_string("/proc/meminfo").ok()?);
    let Some(start) = written() else { return };
    std::thread::spawn(move || {
        while !work.over() {
            let (Some(now), Some(waiting)) = (written(), waiting()) else { return };
            work.writing(now.saturating_sub(start), waiting);
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

/// Bytes written, from a block device's `stat` (its 7th number: sectors of 512 bytes).
#[cfg(target_os = "linux")]
fn written_bytes(stat: &str) -> Option<u64> {
    Some(stat.split_whitespace().nth(6)?.parse::<u64>().ok()? * 512)
}

/// Bytes in memory not yet on any drive, from /proc/meminfo.
#[cfg(target_os = "linux")]
fn waiting_bytes(meminfo: &str) -> Option<u64> {
    let kb = |name: &str| meminfo.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse::<u64>().ok());
    Some((kb("Dirty:")? + kb("Writeback:")?) * 1024)
}

#[cfg(target_os = "linux")]
fn on_usb(p: &Path) -> bool {
    device(p).is_some_and(|at| at.iter().any(|c| c.to_string_lossy().starts_with("usb")))
}

/// (macOS: a disk the Finder shows as one of its own, wherever it is connected)
#[cfg(target_os = "macos")]
fn on_usb(p: &Path) -> bool {
    std::fs::canonicalize(p).is_ok_and(|p| parse(&mount_table(), &default_roots()).iter().any(|(at, ..)| p.starts_with(at)))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn on_usb(_p: &Path) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn slow_device(p: &Path) -> bool {
    let Some(at) = device(p) else { return false };
    // (a partition's queue is its disk's)
    let spins = |d: &Path| std::fs::read_to_string(d.join("queue/rotational")).is_ok_and(|s| s.trim() == "1");
    on_usb(p) || spins(&at) || at.parent().is_some_and(spins)
}

#[cfg(not(target_os = "linux"))]
fn slow_device(_p: &Path) -> bool {
    false
}

/// Whether a file system has FAT's rules for names (FAT, exFAT).
pub fn fat_names(fs: &str) -> bool {
    matches!(fs, "vfat" | "msdos" | "fat" | "fat32" | "exfat")
}

/// A name FAT and exFAT accept: each character they can't hold as `_` (a trailing dot or
/// space too).
pub fn fat_name(name: &str) -> String {
    let mut s: String = name.chars().map(|c| if c < ' ' || "\"*/:<>?\\|".contains(c) { '_' } else { c }).collect();
    // (dots and spaces are one byte each)
    let keep = s.trim_end_matches(['.', ' ']).len();
    let n = s.len() - keep;
    s.truncate(keep);
    s.push_str(&"_".repeat(n));
    s
}

/// A name with what can't be seen made visible (`Icon\r`: the carriage return a Mac
/// folder's custom icon file ends in), a trailing space as `␠`.
pub fn visible_name(name: &str) -> String {
    let mut s: String = name.chars().map(|c| if c < ' ' || c == '\u{7f}' { c.escape_default().to_string() } else { c.to_string() }).collect();
    if s.ends_with(' ') {
        s.pop();
        s.push('␠');
    }
    s
}

/// A name FAT and exFAT accept.
pub fn fat_name_ok(name: &str) -> bool {
    !name.chars().any(|c| c < ' ' || "\"*/:<>?\\|".contains(c)) && !name.ends_with('.') && !name.ends_with(' ')
}

/// The commands that eject a drive, tried in order until one unmounts it: udisks
/// (unmount, then power off the stick, as the desktop does), gio, plain umount. The
/// second command of a pair (power off) may fail: unmounted is safe to pull.
#[cfg_attr(windows, allow(dead_code))]
pub fn eject_commands(d: &Drive, have: impl Fn(&str) -> bool) -> Vec<Vec<String>> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let root = d.root.to_string_lossy().into_owned();
    let mut out = Vec::new();
    // a phone: a FUSE mount
    if d.fs == crate::phones::FS {
        for t in ["fusermount3", "fusermount"] {
            if have(t) {
                out.push(s(&[t, "-u", &root]));
            }
        }
        out.push(s(&["umount", &root]));
        return out;
    }
    // macOS: as the Finder ejects it
    if have("diskutil") {
        out.push(s(&["diskutil", "eject", &root]));
    }
    if have("udisksctl") {
        out.push(s(&["udisksctl", "unmount", "--no-user-interaction", "-b", &d.dev]));
    }
    if have("gio") {
        out.push(s(&["gio", "mount", "-u", &root]));
    }
    out.push(s(&["umount", &root]));
    out
}

/// Why drive `d` can't be ejected, if it can't.
pub fn cant_eject(d: &Drive) -> Option<String> {
    d.internal.then(|| format!("{} is a built-in disk: nothing to eject", d.label))
}

/// Unmount (flushing what's still being written), then power the stick off when udisks is
/// there. Ok(powered off) or the last error.
pub fn eject(d: &Drive) -> Result<bool, String> {
    #[cfg(windows)]
    return win::eject(&d.root);
    #[cfg(not(windows))]
    eject_by_command(d)
}

/// Write out what is still cached for the drive mounted at `root`. Linux takes a drive off
/// the mount table as soon as unmounting begins, and only then writes the rest: written
/// before, the drive is listed for as long as it must stay in. And what couldn't be written
/// is known here, which unmounting doesn't say.
#[cfg(target_os = "linux")]
pub fn write_out(root: &Path) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let said = |e: std::io::Error| format!("not everything could be written to it ({e}): check the files copied last");
    let dir = std::fs::File::open(root).map_err(|e| e.to_string())?;
    // SAFETY: an open file's descriptor
    if unsafe { libc::syncfs(dir.as_raw_fd()) } != 0 {
        return Err(said(std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(not(windows))]
fn eject_by_command(d: &Drive) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    write_out(&d.root)?;
    if d.fs == crate::phones::FS {
        crate::phones::ejected(&d.root);
    }
    let have = |t: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(t).is_file()));
    // the first way's error says most (udisks: "target is busy"); the fallbacks' are
    // about themselves (gio on btrfs: "Error finding object for block device 0:68")
    let mut first: Option<String> = None;
    for cmd in eject_commands(d, have) {
        match std::process::Command::new(&cmd[0]).args(&cmd[1..]).output() {
            Ok(o) if o.status.success() => {
                let off = cmd[0] == "diskutil"
                    || cmd[0] == "udisksctl"
                    && std::process::Command::new("udisksctl").args(["power-off", "--no-user-interaction", "-b", &d.dev]).output().is_ok_and(|o| o.status.success());
                return Ok(off);
            }
            Ok(o) => {
                let e = String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("failed").to_string();
                first.get_or_insert(e);
            }
            Err(e) => {
                first.get_or_insert(e.to_string());
            }
        }
    }
    let why = first.unwrap_or_else(|| "no way to unmount".into());
    // in use: by whom (a program with a folder open there, or a file)
    let users = users_of(&d.root);
    if !users.is_empty() {
        return Err(format!("in use by {}: close it there, then eject again", users.join(", ")));
    }
    if let Some(p) = own_open(&d.root) {
        return Err(format!("lazyfile itself still has {} open: eject again, or quit lazyfile and eject it from the desktop", p.display()));
    }
    Err(why)
}

/// The programs (their names) with a folder or file open below `root`; not lazyfile
/// itself. Linux only (from /proc); elsewhere none.
#[cfg_attr(windows, allow(dead_code))]
pub fn users_of(root: &Path) -> Vec<String> {
    let me = std::process::id().to_string();
    let mut out: Vec<String> = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else { return out };
    for e in rd.flatten() {
        let pid = e.file_name().to_string_lossy().into_owned();
        if !pid.bytes().all(|b| b.is_ascii_digit()) || pid == me {
            continue;
        }
        let p = e.path();
        let below = |l: &Path| std::fs::read_link(l).is_ok_and(|t| t.starts_with(root));
        let holds = below(&p.join("cwd")) || std::fs::read_dir(p.join("fd")).is_ok_and(|fds| fds.flatten().any(|f| below(&f.path())));
        if holds && let Ok(name) = std::fs::read_to_string(p.join("comm")) {
            let name = name.trim().to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// A file or folder below `root` that lazyfile itself has open (Linux only, from /proc).
#[cfg_attr(windows, allow(dead_code))]
pub fn own_open(root: &Path) -> Option<PathBuf> {
    let open = std::fs::read_dir("/proc/self/fd").ok()?;
    open.flatten().filter_map(|f| std::fs::read_link(f.path()).ok()).find(|p| p.starts_with(root))
}

/// Free and total bytes of the file system holding `p`.
#[cfg(unix)]
pub fn space(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and a zeroed struct for the call to fill
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frag = st.f_frsize as u64;
    Some((st.f_bavail as u64 * frag, st.f_blocks as u64 * frag))
}

#[cfg(windows)]
pub fn space(p: &Path) -> Option<(u64, u64)> {
    win::space(p)
}

#[cfg(not(any(unix, windows)))]
pub fn space(_p: &Path) -> Option<(u64, u64)> {
    None
}

/// Whether `p` is on a stick, card or external disk, which may have no Recycle Bin.
#[cfg(windows)]
pub fn may_lack_trash(p: &Path) -> bool {
    win::volume_root(p).is_some_and(|r| win::leaves(&r))
}

/// Whether the file system holding `p` is mounted read-only (nothing there can be
/// written, whatever the permissions say).
#[cfg(unix)]
pub fn read_only(p: &Path) -> bool {
    #[cfg(test)]
    if TEST_RO.with(|t| t.borrow().iter().any(|r| p.starts_with(r))) {
        return true;
    }
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return false };
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and a zeroed struct for the call to fill
    unsafe { libc::statvfs(c.as_ptr(), &mut st) == 0 && st.f_flag & libc::ST_RDONLY != 0 }
}

/// Why nothing can be written in the folder `p`, if so: a drive mounted read-only, or a
/// folder that isn't yours to write in (a new drive's top folder often belongs to root).
/// Asked before anything is walked or copied.
pub fn cant_write(p: &Path) -> Option<String> {
    let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
    if read_only(p) {
        return Some(format!("{name} is on a drive mounted read-only"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        // SAFETY: a valid C string
        if unsafe { libc::access(c.as_ptr(), libc::W_OK) } != 0 {
            let owner = std::fs::metadata(p).map(|m| m.uid()).ok();
            return Some(match owner {
                Some(0) => format!("{name} belongs to root: you can't write in it (once: sudo chown $USER \"{}\")", p.display()),
                _ => format!("{name}: no permission to write in it"),
            });
        }
    }
    None
}

#[cfg(windows)]
pub fn read_only(p: &Path) -> bool {
    win::volume_root(p).and_then(|r| win::volume(&r)).is_some_and(|v| v.read_only)
}

#[cfg(not(any(unix, windows)))]
pub fn read_only(_p: &Path) -> bool {
    false
}

/// The drives now, with their free space.
#[cfg(not(windows))]
pub fn scan(roots: &[PathBuf]) -> Vec<Drive> {
    let text = mount_table();
    parse(&text, roots)
        .into_iter()
        .filter_map(|(root, fs, dev, read_only)| {
            let (free, total) = space(&root)?;
            let label = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
            Some(Drive { root, label, fs, dev, free, total, read_only, internal: false })
        })
        .collect()
}

/// The drives now: the local drive letters (built-in, removable, optical; not network
/// drives, which can hang while their server is away), with their free space. A drive with
/// nothing in it (a card reader, an optical drive) is left out.
#[cfg(windows)]
pub fn scan(_roots: &[PathBuf]) -> Vec<Drive> {
    win::quiet_errors();
    win::letters()
        .into_iter()
        .filter_map(|c| {
            let root = PathBuf::from(format!("{c}:\\"));
            let internal = match win::drive_type(&root) {
                // (Windows calls an external hard disk fixed too)
                win::DRIVE_FIXED => !win::external(&root),
                win::DRIVE_RAMDISK => true,
                win::DRIVE_REMOVABLE | win::DRIVE_CDROM => false,
                _ => return None,
            };
            let v = win::volume(&root)?;
            let (free, total) = space(&root)?;
            let label = if v.label.is_empty() { format!("{c}:") } else { format!("{c}: {}", v.label) };
            let dev = root.display().to_string();
            Some(Drive { root, label, fs: v.fs.to_lowercase(), dev, free, total, read_only: v.read_only, internal })
        })
        .collect()
}

/// The Windows calls for drives (kernel32).
#[cfg(windows)]
mod win {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows_sys::Win32::Devices::Properties::DEVPKEY_Device_InstanceId;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{BusType1394, BusTypeUsb, CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::*;

    pub const DRIVE_REMOVABLE: u32 = 2;
    pub const DRIVE_FIXED: u32 = 3;
    pub const DRIVE_CDROM: u32 = 5;
    pub const DRIVE_RAMDISK: u32 = 6;
    const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeInformationW(root: *const u16, name: *mut u16, name_len: u32, serial: *mut u32, max_component: *mut u32, flags: *mut u32, fs: *mut u16, fs_len: u32) -> i32;
        fn GetVolumePathNameW(path: *const u16, out: *mut u16, out_len: u32) -> i32;
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        fn SetThreadErrorMode(mode: u32, old: *mut u32) -> i32;
    }

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    fn text(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    /// No "insert a disk" dialog for an empty drive on this thread: the call just fails.
    pub fn quiet_errors() {
        let mut old = 0;
        // SAFETY: sets a flag of this thread; `old` is a u32 for the call to fill
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut old) };
    }

    /// The drive letters in use, A to Z.
    pub fn letters() -> Vec<char> {
        // SAFETY: no arguments
        let mask = unsafe { GetLogicalDrives() };
        (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i) as char).collect()
    }

    pub fn drive_type(root: &Path) -> u32 {
        // SAFETY: a NUL-terminated wide string
        unsafe { GetDriveTypeW(wide(root).as_ptr()) }
    }

    pub struct Volume {
        pub label: String,
        pub fs: String,
        pub serial: u32,
        pub read_only: bool,
    }

    /// The volume whose root is `root` (`C:\`, with the backslash); None when the drive is
    /// empty or not ready.
    pub fn volume(root: &Path) -> Option<Volume> {
        let (mut name, mut fs) = ([0u16; 261], [0u16; 261]);
        let (mut serial, mut max, mut flags) = (0u32, 0u32, 0u32);
        // SAFETY: a NUL-terminated wide string, two buffers with their lengths and three
        // u32s for the call to fill
        let ok = unsafe { GetVolumeInformationW(wide(root).as_ptr(), name.as_mut_ptr(), name.len() as u32, &mut serial, &mut max, &mut flags, fs.as_mut_ptr(), fs.len() as u32) };
        (ok != 0).then(|| Volume { label: text(&name), fs: text(&fs), serial, read_only: flags & FILE_READ_ONLY_VOLUME != 0 })
    }

    /// The root of the volume holding `p` (`D:\`, or the folder a disk is mounted in).
    pub fn volume_root(p: &Path) -> Option<PathBuf> {
        let p = std::path::absolute(p).ok()?;
        let mut buf = [0u16; 1024];
        // SAFETY: a NUL-terminated wide string and a buffer with its length
        if unsafe { GetVolumePathNameW(wide(&p).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } == 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..end])))
    }

    /// Whether a drive is taken out by the user: a stick, a card, a disc, an external disk.
    pub fn leaves(root: &Path) -> bool {
        matches!(drive_type(root), DRIVE_REMOVABLE | DRIVE_CDROM) || external(root)
    }

    /// Whether the disk of the drive `root` (`E:\`) is connected over USB or FireWire; the
    /// drive Windows runs from never counts.
    pub fn external(root: &Path) -> bool {
        let Some(letter) = letter(root) else { return false };
        if std::env::var("SystemDrive").is_ok_and(|s| s.eq_ignore_ascii_case(&letter)) {
            return false;
        }
        Device::open(&format!(r"\\.\{letter}"), 0).and_then(|d| d.bus()).is_some_and(|b| b == BusTypeUsb || b == BusType1394)
    }

    /// `E:` of `E:\`.
    fn letter(root: &Path) -> Option<String> {
        let s = root.to_str()?.trim_end_matches('\\');
        (s.len() == 2 && s.ends_with(':')).then(|| s.to_string())
    }

    fn wide_str(s: &str) -> Vec<u16> {
        wide(Path::new(s))
    }

    /// An open volume or disk; closed when dropped.
    struct Device(HANDLE);

    impl Drop for Device {
        fn drop(&mut self) {
            // SAFETY: a handle this opened
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Device {
        /// `access` 0: to ask about it only, which needs no rights and reads nothing.
        fn open(name: &str, access: u32) -> Option<Device> {
            let name = wide_str(name);
            // SAFETY: a NUL-terminated wide string; the other pointers may be null
            let h = unsafe { CreateFileW(name.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            (h != INVALID_HANDLE_VALUE).then_some(Device(h))
        }

        /// Ask or tell the driver something: what goes in, and room for what comes out.
        fn control(&self, code: u32, give: &[u8], take: &mut [u8]) -> bool {
            let mut got = 0;
            // SAFETY: both buffers come with their lengths
            unsafe { DeviceIoControl(self.0, code, give.as_ptr().cast(), give.len() as u32, take.as_mut_ptr().cast(), take.len() as u32, &mut got, std::ptr::null_mut()) != 0 }
        }

        /// What it is connected by (`BusTypeUsb`, …).
        fn bus(&self) -> Option<i32> {
            // STORAGE_PROPERTY_QUERY: the device's description, as a standard query
            let ask = [0u8; std::mem::size_of::<STORAGE_PROPERTY_QUERY>()];
            let mut answer = [0u8; 1024];
            let at = std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType);
            self.control(IOCTL_STORAGE_QUERY_PROPERTY, &ask, &mut answer).then(|| i32::from_ne_bytes(answer[at..at + 4].try_into().unwrap()))
        }

        /// The disk it is on: (device type, number).
        fn disk(&self) -> Option<(u32, u32)> {
            let mut a = [0u8; std::mem::size_of::<STORAGE_DEVICE_NUMBER>()];
            let n = |a: &[u8], i: usize| u32::from_ne_bytes(a[i..i + 4].try_into().unwrap());
            self.control(IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], &mut a).then(|| (n(&a, 0), n(&a, 4)))
        }
    }

    /// Make the drive `root` safe to pull out. Ok(true): the whole device is off.
    pub fn eject(root: &Path) -> Result<bool, String> {
        let letter = letter(root).ok_or("not a drive letter")?;
        if !leaves(root) {
            return Err("a built-in disk: nothing to eject".into());
        }
        match drive_type(root) {
            DRIVE_FIXED => eject_disk(&letter).map(|()| true),
            kind => eject_media(&letter, kind == DRIVE_CDROM).map(|()| false),
        }
    }

    /// A stick, a card, a disc: the volume alone. Locking it writes out what is cached, and
    /// fails while a file there is open. (Not the device: a card reader would be off too.)
    fn eject_media(letter: &str, disc: bool) -> Result<(), String> {
        let access = if disc { GENERIC_READ } else { GENERIC_READ | GENERIC_WRITE };
        let d = Device::open(&format!(r"\\.\{letter}"), access).ok_or_else(|| format!("can't open it: {}", std::io::Error::last_os_error()))?;
        // (lazyfile's own watcher and previews may take a moment to let go)
        let locked = (0..10).any(|i| {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            d.control(FSCTL_LOCK_VOLUME, &[], &mut [])
        });
        if !locked {
            return Err(IN_USE.into());
        }
        if !d.control(FSCTL_DISMOUNT_VOLUME, &[], &mut []) {
            return Err(format!("can't unmount it: {}", std::io::Error::last_os_error()));
        }
        // (unmounted is safe to pull: these two may fail)
        d.control(IOCTL_STORAGE_MEDIA_REMOVAL, &[0], &mut []);
        d.control(IOCTL_STORAGE_EJECT_MEDIA, &[], &mut []);
        Ok(())
    }

    /// An external disk, as Safely Remove Hardware does it: Windows unmounts all its drives
    /// and turns it off, or refuses.
    fn eject_disk(letter: &str) -> Result<(), String> {
        let disk = Device::open(&format!(r"\\.\{letter}"), 0).and_then(|d| d.disk()).ok_or("can't tell which disk it is on")?;
        let node = disk_node(disk).and_then(removable_above).ok_or("Windows doesn't say how to remove it")?;
        for i in 0..10 {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            let (mut veto, mut name) = (0, [0u16; 260]);
            // SAFETY: an i32 and a buffer with its length to fill. With them given, Windows
            // shows no message of its own
            let r = unsafe { CM_Request_Device_EjectW(node, &mut veto, name.as_mut_ptr(), name.len() as u32, 0) };
            if r == CR_SUCCESS && veto == 0 {
                return Ok(());
            }
        }
        Err(IN_USE.into())
    }

    const IN_USE: &str = "still in use: close the files and programs open on it, then eject again";

    /// The device of a disk, found among all disks by its number.
    fn disk_node(disk: (u32, u32)) -> Option<u32> {
        let mut len = 0;
        // SAFETY: a u32 to fill
        if unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, &GUID_DEVINTERFACE_DISK, std::ptr::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } != CR_SUCCESS {
            return None;
        }
        let mut list = vec![0u16; len as usize];
        // SAFETY: a buffer with its length
        if unsafe { CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_DISK, std::ptr::null(), list.as_mut_ptr(), len, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } != CR_SUCCESS {
            return None;
        }
        let name = list.split(|c| *c == 0).filter(|n| !n.is_empty()).map(String::from_utf16_lossy).find(|n| Device::open(n, 0).and_then(|d| d.disk()) == Some(disk))?;
        let (mut kind, mut id) = (0, [0u16; 512]);
        let mut size = std::mem::size_of_val(&id) as u32;
        let mut node = 0;
        // SAFETY: NUL-terminated wide strings (the buffer starts as zeros and is longer than
        // any id), and a buffer with its size in bytes
        unsafe {
            if CM_Get_Device_Interface_PropertyW(wide_str(&name).as_ptr(), &DEVPKEY_Device_InstanceId, &mut kind, id.as_mut_ptr().cast(), &mut size, 0) != CR_SUCCESS {
                return None;
            }
            (CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS).then_some(node)
        }
    }

    /// The nearest device above a disk that can be taken out: the case or stick itself,
    /// never the hub it is plugged into.
    fn removable_above(disk: u32) -> Option<u32> {
        let mut node = disk;
        for _ in 0..3 {
            let mut up = 0;
            // SAFETY: a u32 to fill
            if unsafe { CM_Get_Parent(&mut up, node, 0) } != CR_SUCCESS {
                return None;
            }
            node = up;
            let (mut can, mut size) = (0u32, 4u32);
            // SAFETY: a u32 to fill, with its size
            let r = unsafe { CM_Get_DevNode_Registry_PropertyW(node, CM_DRP_CAPABILITIES, std::ptr::null_mut(), (&raw mut can).cast(), &mut size, 0) };
            if r == CR_SUCCESS && can & CM_DEVCAP_REMOVABLE != 0 {
                return Some(node);
            }
        }
        None
    }

    /// The calls [`eject_disk`] makes up to the last, for the disk of a built-in drive:
    /// (bus, whether its device is found, whether something above it can be taken out).
    #[cfg(test)]
    pub fn look_up(root: &Path) -> (Option<i32>, bool, bool) {
        let d = Device::open(&format!(r"\\.\{}", letter(root).unwrap()), 0).unwrap();
        let node = d.disk().and_then(disk_node);
        (d.bus(), node.is_some(), node.and_then(removable_above).is_some())
    }

    /// Free (for this user) and total bytes of the file system holding `p`.
    pub fn space(p: &Path) -> Option<(u64, u64)> {
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: a NUL-terminated wide string and three u64s for the call to fill
        if unsafe { GetDiskFreeSpaceExW(wide(p).as_ptr(), &mut avail, &mut total, &mut free) } == 0 {
            return None;
        }
        Some((avail, total))
    }
}

/// What the system writes to a drive, from one look to the next.
#[derive(Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Flow {
    /// Bytes written by then.
    last: Option<u64>,
    /// Bytes a second, evened out.
    rate: f64,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl Flow {
    /// `secs` later: `written` in all, and `waiting` in memory (for any drive). The seconds
    /// it still takes, at most; None when next to nothing is on its way.
    fn look(&mut self, written: u64, waiting: u64, secs: f64) -> Option<u64> {
        // (less is a file's date or a journal, not a copy)
        const LITTLE: f64 = 512.0 * 1024.0;
        let rate = self.last.replace(written).map_or(0.0, |l| written.saturating_sub(l) as f64 / secs);
        if rate < LITTLE || waiting < 4 << 20 {
            self.rate = 0.0;
            return None;
        }
        self.rate = if self.rate == 0.0 { rate } else { (self.rate + rate) / 2.0 };
        Some((waiting as f64 / self.rate) as u64)
    }
}

/// The drives being written to, with the seconds to go.
#[cfg(target_os = "linux")]
fn look_at_writing(drives: &[Drive], flows: &mut std::collections::HashMap<PathBuf, Flow>, secs: f64) -> std::collections::HashMap<PathBuf, u64> {
    flows.retain(|r, _| drives.iter().any(|d| d.root == *r));
    let Some(waiting) = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| waiting_bytes(&t)) else { return Default::default() };
    let look = |d: &Drive| {
        let written = written_bytes(&std::fs::read_to_string(device(&d.root)?.join("stat")).ok()?)?;
        Some((d.root.clone(), flows.entry(d.root.clone()).or_default().look(written, waiting, secs)?))
    };
    drives.iter().filter_map(look).collect()
}

#[cfg(not(target_os = "linux"))]
fn look_at_writing(_: &[Drive], _: &mut std::collections::HashMap<PathBuf, Flow>, _: f64) -> std::collections::HashMap<PathBuf, u64> {
    Default::default()
}

/// Poll the drives every two seconds; `out` gets the list whenever it changed (drives
/// came or went, or their free space moved), `writing` those the system writes to.
pub fn watch(roots: Vec<PathBuf>, phones: bool, out: impl Fn(Vec<Drive>) + Send + 'static, note: impl Fn(String) + Send + 'static, writing: impl Fn(std::collections::HashMap<PathBuf, u64>) + Send + 'static) {
    std::thread::Builder::new()
        .name("drives".into())
        .spawn(move || {
            let mut last: Option<Vec<Drive>> = None;
            let mut failed = Vec::new();
            let (mut flows, mut wrote, mut looked) = (Default::default(), Default::default(), std::time::Instant::now());
            loop {
                // phones plugged in are mounted (and unmounted when they're gone)
                if phones {
                    let mounts = mount_table();
                    let mounted: Vec<PathBuf> = parse(&mounts, &[]).into_iter().filter(|m| m.1 == crate::phones::FS).map(|m| m.0).collect();
                    if let Some(n) = crate::phones::tend(&mounted, &mut failed) {
                        note(n);
                    }
                }
                let now = scan(&roots);
                let w = look_at_writing(&now, &mut flows, looked.elapsed().as_secs_f64().max(0.1));
                looked = std::time::Instant::now();
                if w != wrote {
                    writing(w.clone());
                    wrote = w;
                }
                if last.as_ref() != Some(&now) {
                    out(now.clone());
                    last = Some(now);
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        })
        .expect("spawn drives watcher");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_how_long_a_drive_is_still_written_to() {
        const MIB: u64 = 1 << 20;
        let mut f = Flow::default();
        assert_eq!(f.look(500 * MIB, 300 * MIB, 2.0), None, "nothing to compare with yet");
        assert_eq!(f.look(520 * MIB, 300 * MIB, 2.0), Some(30));
        assert_eq!(f.look(560 * MIB, 150 * MIB, 2.0), Some(10), "evened out: 15 MiB/s");
        assert_eq!(f.look(560 * MIB, 150 * MIB, 2.0), None, "what waits isn't for this one");
        assert_eq!(f.look(600 * MIB, MIB, 2.0), None, "over in a moment");
    }

    #[test]
    fn the_path_line_names_a_drive_letter_alone() {
        let d = |label: &str| Drive { root: PathBuf::from("x"), label: label.into(), fs: String::new(), dev: String::new(), free: 1, total: 2, read_only: false, internal: false };
        assert_eq!(d("C: Windows").short_name(), "C:");
        assert_eq!(d("D:").short_name(), "D:");
        assert_eq!(d("My Card").short_name(), "My Card");
    }

    #[test]
    fn finds_drives_in_the_mount_table() {
        let roots = vec![PathBuf::from("/run/media/me"), PathBuf::from("/mnt")];
        let mounts = "\
/dev/nvme0n1p2 / ext4 rw 0 0
/dev/sdb1 /run/media/me/STICK vfat rw 0 0
/dev/sdc1 /run/media/me/My\\040Card exfat ro,nosuid 0 0
//server/share /mnt/share cifs rw 0 0
ifuse /run/user/1000/lazyfile/phones/Phone fuse.ifuse rw,nosuid,nodev 0 0
tmpfs /run/media/me/tmp tmpfs rw 0 0
/dev/sdd1 /mnt ext4 rw 0 0
";
        let found = parse(mounts, &roots);
        assert_eq!(
            found,
            vec![
                (PathBuf::from("/run/media/me/STICK"), "vfat".to_string(), "/dev/sdb1".to_string(), false),
                (PathBuf::from("/run/media/me/My Card"), "exfat".to_string(), "/dev/sdc1".to_string(), true),
                (PathBuf::from("/run/user/1000/lazyfile/phones/Phone"), "fuse.ifuse".to_string(), "ifuse".to_string(), false)
            ],
            "block devices below a root, and phones wherever they are"
        );
        // a phone comes off with fusermount, never udisks
        let phone = Drive { root: PathBuf::from("/x/Phone"), label: "Phone".into(), fs: "fuse.ifuse".into(), dev: "ifuse".into(), free: 1, total: 2, read_only: false, internal: false };
        let cmds = eject_commands(&phone, |t| t != "fusermount");
        assert_eq!(cmds.iter().map(|c| c[0].as_str()).collect::<Vec<_>>(), ["fusermount3", "umount"]);
    }

    #[test]
    fn finds_drives_among_the_volumes_of_macos() {
        let table = [
            mount_line("/dev/disk3s1s1", "/", "apfs", true, true, false),
            mount_line("/dev/disk3s5", "/System/Volumes/Data", "apfs", false, true, true),
            mount_line("/dev/disk4s1", "/Volumes/My Stick", "exfat", false, true, false),
            mount_line("msdos://disk5s1/CARD", "/Volumes/CARD", "lifs", true, true, false),
            mount_line("/dev/disk6s2", "/Volumes/Backup", "apfs", false, true, true),
            mount_line("//me@server/share", "/Volumes/share", "smbfs", false, false, false),
        ]
        .concat();
        let found: Vec<_> = parse(&table, &[PathBuf::from("/Volumes")]).into_iter().map(|(p, fs, _, ro)| (p, fs, ro)).collect();
        assert_eq!(found, [(PathBuf::from("/Volumes/My Stick"), "exfat".to_string(), false), (PathBuf::from("/Volumes/CARD"), "msdos".to_string(), true)]);
        assert!(found.iter().all(|(_, fs, _)| fat_names(fs)), "names are checked before copying there");
    }

    /// A disk image mounted in the test's own folder, like a stick.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mounted_volume_is_found_and_ejected() {
        let d = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(d.path()).unwrap();
        let (image, at) = (dir.join("stick.dmg"), dir.join("volumes/My Stick"));
        std::fs::create_dir_all(&at).unwrap();
        let run = |args: &[&std::ffi::OsStr]| {
            let o = std::process::Command::new("hdiutil").args(args).output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        };
        run(&["create", "-size", "20m", "-fs", "ExFAT", "-volname", "STICK"].map(std::ffi::OsStr::new).into_iter().chain([image.as_os_str()]).collect::<Vec<_>>());
        run(&["attach".as_ref(), image.as_os_str(), "-noautoopen".as_ref(), "-mountpoint".as_ref(), at.as_os_str()]);
        let found = scan(&[dir.join("volumes")]);
        let fs = fs_type(&at);
        let uuid = found.first().and_then(|d| fs_uuid(&d.dev));
        // a copy to it is written out, and keeps nothing open there
        let copied = (|| {
            use std::io::Write;
            crate::settle::step(Some(&at.join("photo-001.jpg")));
            let mut f = std::fs::File::create_new(at.join("photo-001.jpg"))?;
            crate::settle::file(&f);
            f.write_all(&vec![7u8; 9 << 20])?;
            crate::settle::wrote(9 << 20);
            crate::settle::file_over(true);
            crate::settle::finish()
        })();
        let times = crate::settle::TIMES.with(|t| t.get());
        // (ejected before anything is checked: nothing stays mounted)
        let ejected = found.first().map(eject);
        if !matches!(ejected, Some(Ok(_))) {
            let _ = std::process::Command::new("hdiutil").arg("detach").arg("-force").arg(&at).output();
        }
        assert_eq!(found.len(), 1, "{}", mount_table());
        assert_eq!((&found[0].root, found[0].label.as_str(), found[0].read_only), (&at, "My Stick", false));
        assert!(found[0].total > 0);
        assert!(copied.is_ok() && times == 1, "{copied:?}, {times}");
        assert!(uuid.is_some_and(|u| u.len() == 32), "for its index");
        assert_eq!((found[0].fs.as_str(), fs.as_deref()), ("exfat", Some("exfat")), "{}", mount_table());
        assert_eq!(ejected, Some(Ok(true)));
        assert!(scan(&[dir.join("volumes")]).is_empty());
    }

    #[test]
    fn checks_before_copying_onto_a_drive() {
        let f = |n: &str, s: u64| (n.to_string(), s, false);
        let ok = [f("a.txt", 10), ("docs".to_string(), 0, true)];
        assert_eq!(check_fit(&ok, "vfat", Some(100), "STICK"), None);
        assert!(check_fit(&ok, "vfat", Some(5), "STICK").unwrap().starts_with("Not enough room on STICK"));
        let big = [f("movie.mkv", FAT_MAX_FILE + 1)];
        assert!(check_fit(&big, "vfat", None, "STICK").unwrap().contains("FAT32"));
        assert_eq!(check_fit(&big, "exfat", None, "STICK"), None, "exFAT holds big files");
        let names = [f("a:b.txt", 1), f("end.", 1), f("fine.txt", 1)];
        let msg = check_fit(&names, "exfat", None, "STICK").unwrap();
        assert!(msg.contains("a:b.txt, end. (2)"), "{msg}");
        assert_eq!(check_fit(&names, "ext4", None, "DISK"), None, "Linux file systems take any name");
    }

    #[test]
    fn eject_tries_udisks_then_gio_then_umount() {
        let d = Drive { root: PathBuf::from("/run/media/me/STICK"), label: "STICK".into(), fs: "vfat".into(), dev: "/dev/sdb1".into(), free: 0, total: 0, read_only: false, internal: false };
        let all = eject_commands(&d, |t| t != "diskutil");
        assert_eq!(all.iter().map(|c| c[0].as_str()).collect::<Vec<_>>(), ["udisksctl", "gio", "umount"]);
        assert!(all[0].contains(&"/dev/sdb1".to_string()));
        assert_eq!(eject_commands(&d, |t| t == "diskutil")[0], ["diskutil", "eject", "/run/media/me/STICK"], "macOS");
        assert_eq!(eject_commands(&d, |_| false), vec![vec!["umount".to_string(), "/run/media/me/STICK".to_string()]]);
    }

    #[cfg(windows)]
    #[test]
    fn lists_the_drive_letters() {
        let d = tempfile::tempdir().unwrap();
        let root = win::volume_root(d.path()).expect("volume of the temp folder");
        let drives = scan(&[]);
        let here = drives.iter().find(|x| x.root.as_os_str().eq_ignore_ascii_case(root.as_os_str())).expect("the temp folder's drive is listed");
        assert!(here.label.starts_with(&root.to_string_lossy()[..2]), "named by its letter: {}", here.label);
        assert!(here.total > 0 && !here.fs.is_empty());
        assert!(fs_uuid(&here.dev).is_some(), "a serial number for its index");
        assert!(same_fs(d.path(), &here.root));
        assert_eq!(fs_type(d.path()).as_deref(), Some(here.fs.as_str()));
    }

    /// Everything up to the eject itself, on the disk Windows runs from, which is refused.
    #[cfg(windows)]
    #[test]
    fn the_system_disk_is_found_but_never_ejected() {
        let root = PathBuf::from(format!("{}\\", std::env::var("SystemDrive").unwrap()));
        let (bus, device, _) = win::look_up(&root);
        assert!(bus.is_some_and(|b| b > 0), "what it is connected by: {bus:?}");
        assert!(device, "its device");
        assert!(!win::external(&root) && !win::leaves(&root));
        assert!(win::eject(&root).unwrap_err().contains("built-in"));
        assert!(scan(&[]).iter().any(|d| d.root == root && d.internal));
    }

    #[test]
    fn built_in_disks_are_not_ejected() {
        let d = Drive { root: PathBuf::from("/"), label: "C:".into(), fs: "ntfs".into(), dev: String::new(), free: 0, total: 0, read_only: false, internal: true };
        assert!(cant_eject(&d).unwrap().contains("built-in"));
        assert_eq!(cant_eject(&Drive { internal: false, ..d }), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_what_was_written_and_what_waits() {
        assert_eq!(written_bytes("  176  2480 6577 192 1579 382 2000 217111 2 111678 217304 0 0\n"), Some(1_024_000));
        assert_eq!(written_bytes(""), None);
        assert_eq!(waiting_bytes("MemFree: 5 kB\nDirty:    700 kB\nWriteback:    24 kB\nWritebackTmp: 9 kB\n"), Some(724 * 1024));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn what_is_cached_is_written_out() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "a").unwrap();
        assert_eq!(write_out(d.path()), Ok(()));
        assert!(write_out(&d.path().join("gone")).is_err());
    }

    #[test]
    fn free_space_of_a_folder() {
        let d = tempfile::tempdir().unwrap();
        let (free, total) = space(d.path()).expect("free space");
        assert!(total > 0 && free <= total);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_with_a_folder_open_on_a_drive_is_named() {
        let d = tempfile::tempdir().unwrap();
        assert!(users_of(d.path()).is_empty());
        let Ok(mut child) = std::process::Command::new("sleep").arg("5").current_dir(d.path()).spawn() else { return };
        // (until the child has become sleep: before, it has the test's name)
        let mut users = Vec::new();
        for _ in 0..50 {
            users = users_of(d.path());
            if users == ["sleep"] {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(users, ["sleep"]);
    }

}
