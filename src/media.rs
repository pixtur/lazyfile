//! What photos, videos and sound files are like: how long, how many pixels, for the search's
//! filters. Read by a few workers from the files' headers (JPEG, HEIC, MP4, MOV, MP3, WAV,
//! FLAC, OGG and M4A directly, other pictures through `image`, the rest with ffprobe), and kept in one cache file.
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::theme::{Kind, kind_of};

/// Files read at the same time.
const WORKERS: usize = 4;
/// Answers are sent together, this often.
const SEND: Duration = Duration::from_millis(120);
/// The cache file holds this many files at most.
const MAX: usize = 200_000;
const HEADER: &str = "#lazyfile-media 1";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Media {
    /// Videos and sound: how long.
    pub secs: Option<f32>,
    /// Width and height as it is seen (turned as the file says).
    pub px: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Photo,
    Video,
    Sound,
}

/// Photos, videos and sound files, told by the name.
pub fn what(name: &str) -> Option<What> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match kind_of(name, false) {
        // (drawings have no resolution; medical images are no photos)
        Kind::Image if !matches!(ext.as_str(), "svg" | "ico" | "dcm" | "dicom") => Some(What::Photo),
        Kind::Video => Some(What::Video),
        Kind::Audio => Some(What::Sound),
        _ => None,
    }
}

/// Read a file's own metadata; what can't be read is None.
pub fn read(path: &Path) -> Media {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if what(&name) == Some(What::Sound) {
        // (a cover picture says nothing of the sound)
        return Media { secs: sound(path, name.rsplit_once('.').map_or("", |n| n.1)).or_else(|| probe(path)?.secs), px: None };
    }
    if what(&name) == Some(What::Video) {
        return mp4(path).filter(|m| m.secs.is_some() && m.px.is_some()).or_else(|| probe(path)).unwrap_or_default();
    }
    let px = match name.rsplit_once('.').map_or("", |n| n.1) {
        "heic" | "heif" | "avif" => heic(path),
        "jpg" | "jpeg" => jpeg(path).or_else(|| other(path)).map(|px| turned(path, px)),
        _ => other(path).map(|px| turned(path, px)),
    };
    Media { secs: None, px: px.filter(|&(w, h)| w > 0 && h > 0) }
}

fn other(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
}

/// On its side by its EXIF orientation: width and height the other way round.
fn turned(path: &Path, (w, h): (u32, u32)) -> (u32, u32) {
    let side = std::fs::File::open(path)
        .ok()
        .and_then(|f| exif::Reader::new().read_from_container(&mut std::io::BufReader::new(f)).ok())
        .and_then(|e| e.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?.value.get_uint(0))
        .is_some_and(|o| (5..=8).contains(&o));
    if side { (h, w) } else { (w, h) }
}

/// The size in a JPEG's frame header (`image` would read the whole file for it).
fn jpeg(path: &Path) -> Option<(u32, u32)> {
    let mut f = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut two = [0u8; 2];
    f.read_exact(&mut two).ok()?;
    if two != [0xff, 0xd8] {
        return None;
    }
    loop {
        let mut b = [0u8; 1];
        f.read_exact(&mut b).ok()?;
        if b[0] != 0xff {
            return None;
        }
        // (any number of fill bytes before the marker)
        while b[0] == 0xff {
            f.read_exact(&mut b).ok()?;
        }
        match b[0] {
            0x01 | 0xd0..=0xd7 => continue,
            0xd9 | 0xda => return None,
            _ => {}
        }
        f.read_exact(&mut two).ok()?;
        let len = u16::from_be_bytes(two) as i64;
        // a frame, of any compression (C4, C8 and CC are other things)
        if (0xc0..=0xcf).contains(&b[0]) && !matches!(b[0], 0xc4 | 0xc8 | 0xcc) {
            let mut s = [0u8; 5];
            f.read_exact(&mut s).ok()?;
            return Some((u16::from_be_bytes([s[3], s[4]]) as u32, u16::from_be_bytes([s[1], s[2]]) as u32));
        }
        f.seek_relative((len - 2).max(0)).ok()?;
    }
}

/// The boxes of an MP4, MOV or HEIC between `start` and `end`: kind, content, its end.
fn boxes(f: &mut std::fs::File, start: u64, end: u64) -> Vec<([u8; 4], u64, u64)> {
    let mut out = Vec::new();
    let mut at = start;
    while at + 8 <= end && out.len() < 4096 {
        let mut h = [0u8; 16];
        let n = if at + 16 <= end { 16 } else { 8 };
        if f.seek(SeekFrom::Start(at)).is_err() || f.read_exact(&mut h[..n]).is_err() {
            break;
        }
        let size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let (size, header) = match size {
            0 => (end - at, 8),
            1 if n == 16 => (u64::from_be_bytes(h[8..].try_into().expect("eight")), 16),
            s => (s, 8),
        };
        if size < header {
            break;
        }
        let to = at.saturating_add(size);
        out.push((h[4..8].try_into().expect("four"), at + header, to.min(end)));
        at = to;
    }
    out
}

fn inside(f: &mut std::fs::File, start: u64, end: u64, kind: &[u8; 4]) -> Option<(u64, u64)> {
    boxes(f, start, end).into_iter().find(|b| b.0 == *kind).map(|b| (b.1, b.2))
}

/// The first `N` bytes of a box's content.
fn head<const N: usize>(f: &mut std::fs::File, at: u64, end: u64) -> Option<[u8; N]> {
    let mut b = [0u8; N];
    if at + N as u64 > end {
        return None;
    }
    f.seek(SeekFrom::Start(at)).ok()?;
    f.read_exact(&mut b).ok()?;
    Some(b)
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The largest picture in a HEIC or AVIF (the others: its tiles, a thumbnail, the depth).
fn heic(path: &Path) -> Option<(u32, u32)> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let (meta, end) = inside(&mut f, 0, len, b"meta")?;
    let (iprp, end) = inside(&mut f, meta + 4, end, b"iprp")?;
    let (ipco, end) = inside(&mut f, iprp, end, b"ipco")?;
    let mut best = None;
    let mut side = false;
    for (kind, at, to) in boxes(&mut f, ipco, end) {
        match &kind {
            b"ispe" => {
                if let Some(b) = head::<12>(&mut f, at, to) {
                    let px = (be32(&b, 4), be32(&b, 8));
                    if best.is_none_or(|(w, h)| area(px) > area((w, h))) {
                        best = Some(px);
                    }
                }
            }
            // quarter turns
            b"irot" => side |= head::<1>(&mut f, at, to).is_some_and(|b| b[0] & 1 == 1),
            _ => {}
        }
    }
    best.map(|(w, h)| if side { (h, w) } else { (w, h) })
}

fn area((w, h): (u32, u32)) -> u64 {
    w as u64 * h as u64
}

/// Length and size from the headers of an MP4 or MOV.
fn mp4(path: &Path) -> Option<Media> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let (moov, end) = inside(&mut f, 0, len, b"moov")?;
    let mut out = Media::default();
    for (kind, at, to) in boxes(&mut f, moov, end) {
        match &kind {
            b"mvhd" => {
                let b = head::<32>(&mut f, at, to)?;
                let (scale, long) = if b[0] == 1 { (be32(&b, 20), u64::from_be_bytes(b[24..32].try_into().ok()?)) } else { (be32(&b, 12), be32(&b, 16) as u64) };
                // (0: not known, as in a recording in pieces)
                out.secs = (scale > 0 && long > 0 && long < u32::MAX as u64 * 1000).then_some((long as f64 / scale as f64) as f32);
            }
            b"trak" => {
                let Some((at, to)) = inside(&mut f, at, to, b"tkhd") else { continue };
                // the turn (a 3×3 matrix), then width and height, 16.16
                let Some(b) = head::<84>(&mut f, at, to) else { continue };
                let m = if b[0] == 1 { 52 } else { 40 };
                let Some(size) = head::<8>(&mut f, at + m as u64 + 36, to) else { continue };
                let (w, h) = (be32(&size, 0) >> 16, be32(&size, 4) >> 16);
                let px = if be32(&b, m) == 0 && be32(&b, m + 4) != 0 { (h, w) } else { (w, h) };
                // (sound has none)
                if area(px) > out.px.map_or(0, area) {
                    out.px = Some(px);
                }
            }
            _ => {}
        }
    }
    Some(out)
}

/// How long a sound file is, by its own headers; None: not told there.
fn sound(path: &Path, ext: &str) -> Option<f32> {
    let secs = match ext {
        "m4a" => mp4(path)?.secs? as f64,
        "wav" => wav(path)?,
        "flac" => flac(path)?,
        "ogg" | "opus" => ogg(path)?,
        "mp3" => mp3(path)?,
        _ => return None,
    };
    (secs.is_finite() && secs > 0.0).then_some(secs as f32)
}

fn wav(path: &Path) -> Option<f64> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let h = head::<12>(&mut f, 0, len)?;
    if &h[..4] != b"RIFF" || &h[8..] != b"WAVE" {
        return None;
    }
    let (mut at, mut rate) = (12u64, 0u32);
    for _ in 0..1000 {
        let h = head::<8>(&mut f, at, len)?;
        let size = u32::from_le_bytes(h[4..].try_into().ok()?);
        at += 8;
        match &h[..4] {
            // (bytes a second)
            b"fmt " => rate = u32::from_le_bytes(head::<12>(&mut f, at, len)?[8..].try_into().ok()?),
            // (a recording cut off, or streamed: up to the end of the file)
            b"data" => {
                let size = if size == 0 { u64::MAX } else { size as u64 };
                return (rate > 0).then(|| size.min(len - at) as f64 / rate as f64);
            }
            _ => {}
        }
        // (chunks are padded to even)
        at += size as u64 + (size & 1) as u64;
    }
    None
}

/// Where a file begins behind an ID3v2 tag.
fn after_id3(f: &mut std::fs::File, len: u64) -> Option<u64> {
    let h = head::<10>(f, 0, len)?;
    if &h[..3] != b"ID3" {
        return Some(0);
    }
    let size = h[6..].iter().fold(0u64, |n, b| n << 7 | (b & 0x7f) as u64);
    Some(10 + size + if h[5] & 0x10 != 0 { 10 } else { 0 })
}

fn flac(path: &Path) -> Option<f64> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let at = after_id3(&mut f, len)?;
    // the mark, the first block's header (always the stream's facts), those
    let b = head::<26>(&mut f, at, len)?;
    if &b[..4] != b"fLaC" || b[4] & 0x7f != 0 {
        return None;
    }
    let packed = u64::from_be_bytes(b[18..26].try_into().ok()?);
    let (rate, samples) = (packed >> 44, packed & 0xf_ffff_ffff);
    (rate > 0 && samples > 0).then_some(samples as f64 / rate as f64)
}

/// Vorbis or Opus: the last page says how many samples came before its end.
fn ogg(path: &Path) -> Option<f64> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let first = head::<27>(&mut f, 0, len)?;
    if &first[..4] != b"OggS" {
        return None;
    }
    let b = head::<16>(&mut f, 27 + first[26] as u64, len)?;
    let (rate, skip) = if &b[..8] == b"OpusHead" {
        (48_000, u16::from_le_bytes([b[10], b[11]]) as u64)
    } else if &b[..7] == b"\x01vorbis" {
        (u32::from_le_bytes(b[12..].try_into().ok()?), 0)
    } else {
        return None;
    };
    // (a page is at most 65 307 bytes)
    let from = len.saturating_sub(128 * 1024);
    let mut end = Vec::new();
    f.seek(SeekFrom::Start(from)).ok()?;
    f.take(128 * 1024).read_to_end(&mut end).ok()?;
    let samples = end.windows(18).rev().filter(|w| &w[..4] == b"OggS" && w[14..18] == first[14..18]).map(|w| u64::from_le_bytes(w[6..14].try_into().expect("eight"))).find(|&n| n != u64::MAX)?;
    (rate > 0).then(|| samples.saturating_sub(skip) as f64 / rate as f64)
}

/// An MPEG layer III frame's header.
struct Frame {
    /// Kilobits a second.
    bits: u32,
    /// Samples a second, and in this frame.
    rate: u32,
    samples: u32,
    bytes: u64,
    /// Where the encoder's own header would be.
    info: u64,
}

fn frame(h: [u8; 4]) -> Option<Frame> {
    const V1: [u32; 14] = [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const V2: [u32; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let version = h[1] >> 3 & 3;
    if h[0] != 0xff || h[1] & 0xe0 != 0xe0 || h[1] >> 1 & 3 != 1 || version == 1 {
        return None;
    }
    let one = version == 3;
    let bits = *if one { V1 } else { V2 }.get((h[2] >> 4).checked_sub(1)? as usize)?;
    let rate = *[44_100, 48_000, 32_000].get((h[2] >> 2 & 3) as usize)? >> match version {
        3 => 0,
        2 => 1,
        _ => 2,
    };
    let samples = if one { 1152 } else { 576 };
    let mono = h[3] >> 6 == 3;
    let info = 4 + match (one, mono) {
        (true, false) => 32,
        (false, true) => 9,
        _ => 17,
    };
    Some(Frame { bits, rate, samples, bytes: (samples / 8 * bits * 1000 / rate + (h[2] >> 1 & 1) as u32) as u64, info })
}

fn mp3(path: &Path) -> Option<f64> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = after_id3(&mut f, len)?;
    // the first frame (some padding may come before it): another follows it
    let mut near = Vec::new();
    f.seek(SeekFrom::Start(start)).ok()?;
    (&mut f).take(16 * 1024).read_to_end(&mut near).ok()?;
    let mut at_frame = |at: u64| head::<4>(&mut f, at, len).and_then(frame);
    let (at, first) = near.windows(4).enumerate().filter_map(|(i, w)| Some((start + i as u64, frame(w.try_into().ok()?)?))).find(|(at, fr)| at_frame(at + fr.bytes).is_some())?;
    // variable: its first frame holds how many there are
    let frames = |f: &mut std::fs::File| {
        let x = head::<12>(f, at + first.info, len)?;
        if matches!(&x[..4], b"Xing" | b"Info") && x[7] & 1 == 1 {
            return Some(be32(&x, 8));
        }
        let v = head::<18>(f, at + 36, len)?;
        (&v[..4] == b"VBRI").then(|| be32(&v, 14))
    };
    if let Some(n) = frames(&mut f).filter(|&n| n > 0) {
        return Some(n as f64 * first.samples as f64 / first.rate as f64);
    }
    // constant, as far as a few frames tell: by the size
    let mut on = at;
    for _ in 0..24 {
        let Some(fr) = head::<4>(&mut f, on, len).and_then(frame) else { break };
        if fr.bits != first.bits {
            return None;
        }
        on += fr.bytes;
    }
    let tag = if len >= 128 && head::<3>(&mut f, len - 128, len)? == *b"TAG" { 128 } else { 0 };
    Some((len - tag).saturating_sub(at) as f64 * 8.0 / (first.bits as f64 * 1000.0))
}

fn probe(path: &Path) -> Option<Media> {
    if !crate::preview::have("ffprobe") {
        return None;
    }
    // (local files only, as for the preview)
    let entries = "format=duration:stream=width,height:stream_side_data=rotation:stream_tags=rotate";
    let mut cmd = std::process::Command::new("ffprobe");
    cmd.args(["-v", "error", "-protocol_whitelist", "file,pipe", "-select_streams", "v", "-show_entries", entries, "-of", "json"]).arg(path);
    let v: serde_json::Value = serde_json::from_slice(&crate::preview::limited(&mut cmd).ok()?.stdout).ok()?;
    let secs = v["format"]["duration"].as_str().and_then(|d| d.parse::<f32>().ok()).filter(|s| s.is_finite() && *s > 0.0);
    let size = |s: &serde_json::Value| {
        let (w, h) = (s["width"].as_u64()? as u32, s["height"].as_u64()? as u32);
        let turn = s["side_data_list"].as_array().and_then(|l| l.iter().find_map(|d| d["rotation"].as_f64())).or_else(|| s["tags"]["rotate"].as_str()?.parse().ok()).unwrap_or(0.0);
        Some(if (turn.abs() as u32 / 90) % 2 == 1 { (h, w) } else { (w, h) })
    };
    let px = v["streams"].as_array().into_iter().flatten().filter_map(size).filter(|&p| area(p) > 0).max_by_key(|&p| area(p));
    Some(Media { secs, px })
}

/// A file to read: its number for whoever asks, and how it was listed.
#[derive(Clone, Debug)]
pub struct Job {
    pub n: usize,
    pub path: PathBuf,
    pub size: u64,
    /// Milliseconds since 1970 (0: not known, then it isn't kept).
    pub modified: i64,
}

type Kept = HashMap<PathBuf, (u64, i64, Media)>;

#[derive(Default)]
struct Queue {
    /// Whose the waiting ones are (see [`Reader::ask`]).
    id: u64,
    waiting: VecDeque<Job>,
    working: usize,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    more: Condvar,
    /// The cache, once read (`true`: changed since saved).
    kept: Mutex<Option<(Kept, bool)>>,
}

pub struct Reader {
    shared: Arc<Shared>,
    cache: Option<PathBuf>,
    started: bool,
}

impl Reader {
    pub fn new(cache: Option<PathBuf>) -> Reader {
        Reader { shared: Default::default(), cache, started: false }
    }

    /// Read these next instead of what was still waiting; the answers come with `id`.
    pub fn ask(&mut self, id: u64, jobs: Vec<Job>, out: impl Fn(u64, Vec<(usize, Media)>) + Send + Clone + 'static) {
        if jobs.is_empty() && !self.started {
            return;
        }
        if let Ok(mut q) = self.shared.queue.lock() {
            (q.id, q.waiting) = (id, jobs.into());
        }
        self.shared.more.notify_all();
        if !self.started {
            self.started = true;
            for i in 0..WORKERS {
                let (shared, cache, out) = (self.shared.clone(), self.cache.clone(), out.clone());
                let _ = std::thread::Builder::new().name(format!("media-{i}")).spawn(move || work(&shared, cache.as_deref(), out));
            }
        }
    }

    /// Nobody asks any more: what waits is dropped.
    pub fn stop(&mut self) {
        if self.started
            && let Ok(mut q) = self.shared.queue.lock()
        {
            q.waiting.clear();
        }
    }
}

fn work(sh: &Shared, cache: Option<&Path>, out: impl Fn(u64, Vec<(usize, Media)>)) {
    loop {
        let mut id = {
            let Ok(mut q) = sh.queue.lock() else { return };
            while q.waiting.is_empty() {
                q = match sh.more.wait(q) {
                    Ok(q) => q,
                    Err(_) => return,
                };
            }
            q.working += 1;
            q.id
        };
        let mut batch = Vec::new();
        let mut sent = Instant::now();
        loop {
            let next = sh.queue.lock().ok().and_then(|mut q| Some((q.waiting.pop_front()?, q.id)));
            let Some((job, now)) = next else { break };
            if now != id || sent.elapsed() > SEND {
                if !batch.is_empty() {
                    out(id, std::mem::take(&mut batch));
                }
                (id, sent) = (now, Instant::now());
            }
            batch.push((job.n, look_up(sh, cache, &job)));
        }
        if !batch.is_empty() {
            out(id, batch);
        }
        // the last one out writes the cache
        let last = sh.queue.lock().is_ok_and(|mut q| {
            q.working -= 1;
            q.working == 0
        });
        if last && let Some(f) = cache {
            save(sh, f);
        }
    }
}

fn look_up(sh: &Shared, cache: Option<&Path>, job: &Job) -> Media {
    {
        let Ok(mut kept) = sh.kept.lock() else { return Media::default() };
        let (kept, _) = kept.get_or_insert_with(|| (cache.map(load).unwrap_or_default(), false));
        if let Some((_, _, m)) = kept.get(&job.path).filter(|k| (k.0, k.1) == (job.size, job.modified) && job.modified != 0) {
            return *m;
        }
    }
    // (a bug that panics on one file doesn't take the worker down)
    let m = std::panic::catch_unwind(|| read(&job.path)).unwrap_or_default();
    // (what couldn't be read isn't kept: ffprobe may come)
    if job.modified != 0
        && m != Media::default()
        && let Ok(mut kept) = sh.kept.lock()
        && let Some((kept, changed)) = kept.as_mut()
        && (kept.len() < MAX || kept.contains_key(&job.path))
    {
        kept.insert(job.path.clone(), (job.size, job.modified, m));
        *changed = true;
    }
    m
}

/// One line per file: size, date, seconds, width, height, path (`-`: none).
fn load(file: &Path) -> Kept {
    let Ok(f) = std::fs::File::open(file) else { return Kept::new() };
    let mut lines = std::io::BufReader::new(f).lines().map_while(Result::ok);
    if lines.next().as_deref() != Some(HEADER) {
        return Kept::new();
    }
    let line = |l: String| {
        let mut it = l.splitn(6, '\t');
        let mut next = || it.next();
        let (size, modified, secs, w, h, path) = (next()?.parse().ok()?, next()?.parse().ok()?, next()?.parse().ok(), next()?.parse().ok(), next()?.parse().ok(), next()?);
        Some((PathBuf::from(path), (size, modified, Media { secs, px: w.zip(h) })))
    };
    lines.filter_map(line).take(MAX).collect()
}

fn save(sh: &Shared, file: &Path) {
    let Ok(mut kept) = sh.kept.lock() else { return };
    let Some((kept, changed)) = kept.as_mut().filter(|k| k.1) else { return };
    // (full: files gone from it make room, else it starts over next time)
    if kept.len() >= MAX {
        kept.clear();
    }
    // another lazyfile may have written meanwhile
    for (p, k) in load(file) {
        if kept.len() >= MAX {
            break;
        }
        kept.entry(p).or_insert(k);
    }
    let text = |v: Option<String>| v.unwrap_or("-".into());
    let write = || -> std::io::Result<()> {
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let part = file.with_extension(format!("{}.part", std::process::id()));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut w = std::io::BufWriter::new(o.open(&part)?);
        writeln!(w, "{HEADER}")?;
        for (p, (size, modified, m)) in kept.iter() {
            // (names no line can hold are read again each time)
            let Some(p) = p.to_str().filter(|p| !p.contains(['\n', '\r'])) else { continue };
            writeln!(w, "{size}\t{modified}\t{}\t{}\t{}\t{p}", text(m.secs.map(|s| s.to_string())), text(m.px.map(|p| p.0.to_string())), text(m.px.map(|p| p.1.to_string())))?;
        }
        w.into_inner().map_err(|e| e.into_error())?;
        std::fs::rename(&part, file)
    };
    *changed = write().is_err();
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        [&(content.len() as u32 + 8).to_be_bytes()[..], kind, content].concat()
    }

    /// An MP4 that is nothing but its headers.
    pub(crate) fn clip(secs: u32, w: u32, h: u32, on_side: bool) -> Vec<u8> {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&600u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&(secs * 600).to_be_bytes());
        let mut tkhd = vec![0u8; 84];
        tkhd[if on_side { 44 } else { 40 }..][..4].copy_from_slice(&0x10000u32.to_be_bytes());
        tkhd[76..80].copy_from_slice(&(w << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(h << 16).to_be_bytes());
        let sound = boxed(b"trak", &boxed(b"tkhd", &[0; 84]));
        let moov = [boxed(b"mvhd", &mvhd), sound, boxed(b"trak", &boxed(b"tkhd", &tkhd))].concat();
        [boxed(b"ftyp", b"isom"), boxed(b"mdat", &[7; 50]), boxed(b"moov", &moov)].concat()
    }

    fn photo_heic(turn: u8) -> Vec<u8> {
        let ispe = |w: u32, h: u32| boxed(b"ispe", &[&[0; 4][..], &w.to_be_bytes(), &h.to_be_bytes()].concat());
        let ipco = boxed(b"ipco", &[ispe(512, 512), ispe(4032, 3024), boxed(b"irot", &[turn]), ispe(320, 240)].concat());
        let meta = [vec![0; 4], boxed(b"hdlr", &[0; 20]), boxed(b"iprp", &ipco)].concat();
        [boxed(b"ftyp", b"heic"), boxed(b"meta", &meta)].concat()
    }

    #[test]
    fn headers_say_how_long_and_how_big() {
        let d = tempfile::tempdir().unwrap();
        let file = |name: &str, b: &[u8]| {
            let p = d.path().join(name);
            std::fs::write(&p, b).unwrap();
            read(&p)
        };
        assert_eq!(file("a.mp4", &clip(12, 1920, 1080, false)), Media { secs: Some(12.0), px: Some((1920, 1080)) });
        assert_eq!(file("b.MOV", &clip(90, 1920, 1080, true)).px, Some((1080, 1920)), "filmed upright");
        assert_eq!(file("a.heic", &photo_heic(0)), Media { secs: None, px: Some((4032, 3024)) });
        assert_eq!(file("b.heic", &photo_heic(1)).px, Some((3024, 4032)));
        for name in ["c.jpg", "c.png", "c.bmp"] {
            image::RgbImage::new(30, 20).save(d.path().join(name)).unwrap();
            assert_eq!(read(&d.path().join(name)).px, Some((30, 20)), "{name}");
        }
        // broken, cut off, empty: nothing, and no panic
        let (whole, heic) = (clip(12, 1920, 1080, false), photo_heic(1));
        let jpg = std::fs::read(d.path().join("c.jpg")).unwrap();
        for n in 0..whole.len().max(heic.len()) {
            let cut = |b: &[u8]| b[..n.min(b.len())].to_vec();
            let p = d.path().join("cut");
            for b in [cut(&whole), cut(&heic), cut(&jpg)] {
                std::fs::write(&p, b).unwrap();
                let _ = (mp4(&p), heic_of(&p), jpeg(&p));
            }
        }
        assert_eq!(file("d.jpg", b"no picture"), Media::default());
    }

    #[test]
    fn sound_files_say_how_long() {
        let d = tempfile::tempdir().unwrap();
        let tag = |n: u8| [&b"ID3\x04\0\0\0\0\0"[..], &[n], &vec![0; n as usize]].concat();
        let chunk = |k: &[u8; 4], b: &[u8]| [k, &(b.len() as u32).to_le_bytes()[..], b, &vec![0; b.len() % 2]].concat();
        // 8000 bytes a second, 4 s of them, behind a chunk of odd length
        let fmt = [&[1, 0, 1, 0][..], &8000u32.to_le_bytes(), &8000u32.to_le_bytes(), &[1, 0, 8, 0]].concat();
        let wav = [&b"RIFF\0\0\0\0WAVE"[..], &chunk(b"fmt ", &fmt), &chunk(b"LIST", b"odd"), &chunk(b"data", &[0; 32_000])].concat();
        let packed = 44_100u64 << 44 | 1 << 41 | 15 << 36 | (44_100 * 90);
        let flac = [&tag(20)[..], b"fLaC\x80\0\0\x22", &[0; 10], &packed.to_be_bytes(), &[0; 16]].concat();
        let page = |granule: u64, body: &[u8]| [&b"OggS\0\0"[..], &granule.to_le_bytes(), b"abcd", &[0; 8], &[1, body.len() as u8], body].concat();
        let opus = [page(0, b"OpusHead\x01\x02\x38\x01\x80\xbb\0\0\0\0\0"), page(48_000, &[0; 200]), page(48_000 * 7 + 312, &[0; 200]), page(u64::MAX, &[0; 9])].concat();
        let vorbis = [page(0, &[&b"\x01vorbis\0\0\0\0\x02"[..], &22_050u32.to_le_bytes(), &[0; 14]].concat()), page(22_050 * 3, &[0; 50])].concat();
        // 128 kbit/s, 44.1 kHz, stereo: 417 bytes a frame
        let fr = |b: u8| [&[0xff, 0xfb, b, 0][..], &[0; 413]].concat();
        let constant = [tag(100), fr(0x90).repeat(200)].concat();
        let mut first = fr(0x90);
        first[36..48].copy_from_slice(&[&b"Xing\0\0\0\x01"[..], &5000u32.to_be_bytes()].concat());
        let variable = [first, fr(0x90), fr(0x90)].concat();
        let files: [(&str, &[u8], f32); 7] = [
            ("a.wav", &wav, 4.0),
            ("a.flac", &flac, 90.0),
            ("a.opus", &opus, 7.0),
            ("a.OGG", &vorbis, 3.0),
            ("a.mp3", &constant, 200.0 * 417.0 / 16_000.0),
            ("b.mp3", &variable, 5000.0 * 1152.0 / 44_100.0),
            ("a.m4a", &clip(33, 0, 0, false), 33.0),
        ];
        for (name, bytes, secs) in files {
            let p = d.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            let got = read(&p);
            assert!(got.px.is_none() && got.secs.is_some_and(|s| (s - secs).abs() < 0.01), "{name}: {got:?}, not {secs}");
            // cut off anywhere: no panic
            let ext = name.rsplit_once('.').unwrap().1.to_lowercase();
            for n in (0..bytes.len().min(600)).step_by(7) {
                std::fs::write(&p, &bytes[..n]).unwrap();
                let _ = sound(&p, &ext);
            }
        }
        // the bitrate changes and no header says so: not guessed
        let p = d.path().join("c.mp3");
        std::fs::write(&p, [fr(0x90), fr(0x90), [&[0xff, 0xfb, 0xa0, 0][..], &[0; 518]].concat().repeat(3)].concat()).unwrap();
        assert_eq!(sound(&p, "mp3"), None);
    }

    fn heic_of(p: &Path) -> Option<(u32, u32)> {
        heic(p)
    }

    #[test]
    fn read_once_then_from_the_cache_while_unchanged() {
        let d = tempfile::tempdir().unwrap();
        let (f, cache) = (d.path().join("clip-001.mp4"), d.path().join("cache/media"));
        std::fs::write(&f, clip(5, 640, 480, false)).unwrap();
        let ask = |modified: i64| {
            let mut r = Reader::new(Some(cache.clone()));
            let (tx, rx) = std::sync::mpsc::channel();
            r.ask(3, vec![Job { n: 7, path: f.clone(), size: 1, modified }], move |id, b| {
                let _ = tx.send((id, b));
            });
            let (id, got) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!((id, got.len(), got[0].0), (3, 1, 7));
            let t = Instant::now();
            while !cache.exists() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            got[0].1
        };
        assert_eq!(ask(1000).secs, Some(5.0));
        assert_eq!(load(&cache).len(), 1);
        std::fs::write(&f, clip(9, 640, 480, false)).unwrap();
        assert_eq!(ask(1000).secs, Some(5.0), "as it was listed: from the cache");
        assert_eq!(ask(2000).secs, Some(9.0), "changed: read again");
        // a broken cache is no cache
        let broken = d.path().join("broken");
        std::fs::write(&broken, "something else\n1\t2").unwrap();
        assert!(load(&broken).is_empty());
    }

    /// `LAZYFILE_MEDIA=folder cargo test print_media -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_media() {
        let Ok(d) = std::env::var("LAZYFILE_MEDIA") else { return };
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let t = Instant::now();
            let m = read(&e.path());
            println!("@{}\t{:?}\t{:?}\t{}", e.file_name().to_string_lossy(), m.secs, m.px, t.elapsed().as_micros());
        }
    }
}
