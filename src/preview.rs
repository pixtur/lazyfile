//! The preview panel's content, made in background threads.
//!
//! Text gets syntax highlighting; images are decoded (and EXIF read); PDFs and videos
//! become an image through `pdftoppm` and `ffmpeg` when those are installed; folders get
//! counts. Only the latest request counts; results are cached by path and mtime.
use crate::listing::human_size;
use crate::theme::{self, Kind};
use image::DynamicImage;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::SystemTime;

pub enum Body {
    Text(Vec<Line<'static>>),
    Image(DynamicImage),
    /// A CSV or TSV file.
    Table(crate::table::Table),
    /// Nothing to show beyond the facts.
    None,
}

pub struct Preview {
    pub path: PathBuf,
    /// The image as a file ([`encode`]), for terminals where lazyfile places images itself.
    pub encoded: Option<Vec<u8>>,
    pub modified: Option<SystemTime>,
    /// Key/value facts: dimensions, EXIF, duration, item counts, …
    pub facts: Vec<(String, String)>,
    pub body: Body,
    /// An archive's contents: extensions (name, count, most first) and file sizes by
    /// factor of ten, drawn like a folder's.
    pub stats: Option<ArchiveStats>,
    /// A PDF: the page shown (0-based) and how many there are. A video: the position
    /// shown, of `VIDEO_STEPS`.
    pub page: u32,
    /// A binary file: its first bytes, for a dump as wide as the pane allows (the body
    /// is the same at 8 a row).
    pub hex: Option<Vec<u8>>,
    /// A folder: what the lines of the body are, a folder or not and its name.
    pub items: Vec<(bool, String)>,
    pub pages: Option<u32>,
    /// Rendered text (Markdown): for each shown line, the source line it starts at.
    pub line_map: Option<Vec<usize>>,
    /// A video with positions to go to: how long it is.
    pub seconds: Option<f64>,
    /// A JSON file: the body is its tree as it opens first, or a table of its entries.
    pub json: Option<Arc<crate::json::Json>>,
}

impl Preview {
    /// The same JSON file with a part of it as a table.
    pub fn with_table(&self, t: crate::table::Table) -> Preview {
        Preview { path: self.path.clone(), encoded: None, modified: self.modified, facts: Vec::new(), body: Body::Table(t), stats: None, page: 0, hex: None, items: Vec::new(), pages: None, line_map: None, seconds: None, json: self.json.clone() }
    }

    /// The shown line where source line `src` (0-based) is.
    pub fn shown_line(&self, src: usize) -> usize {
        if let Body::Table(t) = &self.body {
            return t.row_at(src);
        }
        match &self.line_map {
            Some(m) => m.iter().rposition(|&s| s <= src).unwrap_or(0),
            None => src,
        }
    }

    /// The source line shown line `shown` starts at.
    pub fn source_line(&self, shown: usize) -> usize {
        if let Body::Table(t) = &self.body {
            return t.line_of(shown);
        }
        match &self.line_map {
            Some(m) => m.get(shown).or(m.last()).copied().unwrap_or(0),
            None => shown,
        }
    }
}

/// Extensions (name, count, bytes; most first) and file counts by size bucket.
pub type ArchiveStats = (Vec<(String, usize, u64)>, [usize; crate::search::SIZE_BUCKETS]);

#[derive(Clone)]
pub struct Request {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub is_dir: bool,
    pub kind: Kind,
    pub max_bytes: u64,
    /// A CSV or TSV file up to this size is read whole, as a table.
    pub table_bytes: u64,
    /// Images are scaled to fit this many pixels (the preview area).
    pub max_px: (u32, u32),
    /// Also encode images for the terminal, and how.
    pub encode: Encode,
    /// Small images are enlarged to fill `max_px`, at most this many times
    /// (`preview_enlarge`: 1 never, 0 without a limit).
    pub enlarge: u32,
    /// A file that [`has_raw`] as it is written, not as a table or a page.
    pub raw: bool,
    /// The page of a PDF (0-based).
    pub page: u32,
    /// Outside programs from the config, tried before the built-in previews.
    pub previewers: std::sync::Arc<Vec<crate::previewers::Previewer>>,
}

/// The entry to show now, and neighbors to prepare in the cache, the likeliest first.
pub struct Job {
    pub main: Request,
    pub prefetch: Vec<Request>,
    /// On a stick, a phone or a network: one file at a time, as reading several at once is
    /// slower there.
    pub slow: bool,
}

impl Request {
    /// Asks for the same preview.
    fn same(&self, o: &Request) -> bool {
        self.path == o.path && self.raw == o.raw && self.page == o.page && self.modified == o.modified && self.max_px == o.max_px && self.encode == o.encode
    }
}

/// Starts the workers. Only the newest job counts; what is being made for an older one is
/// finished, for the cache.
pub fn spawn(out: impl Fn(Arc<Preview>) + Send + 'static) -> Sender<Job> {
    // (ffmpeg and the like use several cores themselves)
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    spawn_with((cores / 2).clamp(1, 3), make_safe, out)
}

/// `ahead`: how many neighbors are prepared at the same time. One worker more, so the entry
/// to show never waits for them.
fn spawn_with(ahead: usize, make: fn(&Request) -> Preview, out: impl Fn(Arc<Preview>) + Send + 'static) -> Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    let pool = Arc::new((Mutex::new(Pool { cache: Cache { map: HashMap::new(), order: Vec::new() }, wanted: None, main: None, ahead: VecDeque::new(), making: Vec::new(), slow: false, closed: false, out: Box::new(out) }), Condvar::new()));
    let start = |name: String, f: Box<dyn FnOnce() + Send>| {
        std::thread::Builder::new().name(name).spawn(f).expect("spawn preview worker");
    };
    for i in 0..=ahead {
        let pool = pool.clone();
        start(format!("preview-{i}"), Box::new(move || worker(&pool, ahead, make)));
    }
    start("preview".into(), Box::new(move || {
        for job in rx {
            let Ok(mut p) = pool.0.lock() else { return };
            p.take(job);
            pool.1.notify_all();
        }
        if let Ok(mut p) = pool.0.lock() {
            p.closed = true;
        }
        pool.1.notify_all();
    }));
    tx
}

struct Pool {
    cache: Cache,
    /// What is to be shown, until it was.
    wanted: Option<Request>,
    /// The same, until a worker has it.
    main: Option<Request>,
    ahead: VecDeque<Request>,
    /// Being made now; whether it was for later.
    making: Vec<(Request, bool)>,
    slow: bool,
    closed: bool,
    out: Box<dyn Fn(Arc<Preview>) + Send>,
}

impl Pool {
    fn making(&self, r: &Request) -> bool {
        self.making.iter().any(|(m, _)| m.same(r))
    }

    fn take(&mut self, job: Job) {
        (self.main, self.wanted) = (None, None);
        match self.cache.get(&job.main) {
            Some(p) => (self.out)(p),
            None => {
                // (being prepared already: shown once it's done)
                if !self.making(&job.main) {
                    self.main = Some(job.main.clone());
                }
                self.wanted = Some(job.main);
            }
        }
        self.ahead = job.prefetch.into();
        self.slow = job.slow;
    }

    /// What to make next, and whether it's for later.
    fn next(&mut self, ahead: usize) -> Option<(Request, bool)> {
        if self.slow && !self.making.is_empty() {
            return None;
        }
        if let Some(r) = self.main.take() {
            return Some((r, false));
        }
        while self.making.iter().filter(|m| m.1).count() < ahead {
            let r = self.ahead.pop_front()?;
            if self.cache.get(&r).is_none() && !self.making(&r) {
                return Some((r, true));
            }
        }
        None
    }
}

fn worker(pool: &(Mutex<Pool>, Condvar), ahead: usize, make: fn(&Request) -> Preview) {
    let Ok(mut p) = pool.0.lock() else { return };
    loop {
        if p.closed {
            return;
        }
        let Some((r, later)) = p.next(ahead) else {
            p = match pool.1.wait(p) {
                Ok(p) => p,
                Err(_) => return,
            };
            continue;
        };
        p.making.push((r.clone(), later));
        drop(p);
        let round = round();
        let made = Arc::new(make(&r));
        p = match pool.0.lock() {
            Ok(p) => p,
            Err(_) => return,
        };
        p.making.retain(|(m, _)| !m.same(&r));
        p.cache.put(&r, made.clone(), round);
        if p.wanted.as_ref().is_some_and(|w| w.same(&r)) {
            p.wanted = None;
            (p.out)(made);
        }
        // (room for another one, or a slow drive free again)
        pool.1.notify_all();
    }
}

/// What the tables in the cache may take together (the last one stays, whatever its size).
const TABLES_KEPT: usize = 64 * 1024 * 1024;

type CacheKey = (PathBuf, u32);

struct Cache {
    /// By path and page.
    map: HashMap<CacheKey, Made>,
    order: Vec<CacheKey>,
}

struct Made {
    preview: Arc<Preview>,
    raw: bool,
    /// The pixel size it was made for.
    px: (u32, u32),
    /// The [`round`] it was made in.
    round: u32,
}

impl Cache {
    fn get(&self, r: &Request) -> Option<Arc<Preview>> {
        self.map.get(&(r.path.clone(), r.page)).filter(|m| m.raw == r.raw && m.round == round() && m.preview.modified == r.modified && m.px == r.max_px && (m.preview.encoded.is_some() || r.encode == Encode::No || !matches!(m.preview.body, Body::Image(_)))).map(|m| m.preview.clone())
    }
    fn put(&mut self, r: &Request, p: Arc<Preview>, round: u32) {
        self.map.insert((r.path.clone(), r.page), Made { preview: p, raw: r.raw, px: r.max_px, round });
        let key = (r.path.clone(), r.page);
        self.order.retain(|x| *x != key);
        self.order.push(key);
        if self.order.len() > 40 {
            let old = self.order.remove(0);
            self.map.remove(&old);
        }
        // big tables: only the last ones
        let mut room = TABLES_KEPT;
        let mut newest = true;
        for key in self.order.clone().into_iter().rev() {
            let Some(p) = self.map.get(&key).map(|m| &m.preview) else { continue };
            let weight = p.json.as_ref().map_or(0, |j| j.weight()) + if let Body::Table(t) = &p.body { t.weight() } else { 0 };
            if weight == 0 {
                continue;
            }
            if weight > room && !newest {
                self.map.remove(&key);
                self.order.retain(|k| *k != key);
            }
            room = room.saturating_sub(weight);
            newest = false;
        }
    }
}

/// [`make`], but a bug that panics on one file says so in that file's facts, instead of
/// taking the worker down with it (and every preview after it).
fn make_safe(req: &Request) -> Preview {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(req))).unwrap_or_else(|e| {
        let why = e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_default();
        let facts = vec![("Preview".into(), format!("failed, a bug in lazyfile: {why}"))];
        Preview { path: req.path.clone(), encoded: None, modified: req.modified, facts, body: Body::None, stats: None, page: req.page, pages: None, line_map: None, seconds: None, hex: None, items: Vec::new(), json: None }
    })
}

/// Files inside an archive are unpacked for a look up to this size.
const ARCHIVE_PEEK_MAX: u64 = 512 * 1024 * 1024;

fn make(req: &Request) -> Preview {
    let mut p = Preview { path: req.path.clone(), encoded: None, modified: req.modified, facts: Vec::new(), body: Body::None, stats: None, page: req.page, pages: None, line_map: None, seconds: None, hex: None, items: Vec::new(), json: None };
    // a file inside an archive: unpacked to a temporary file, previewed as any file
    if !req.is_dir
        && !req.path.exists()
        && let Some((archive, inner)) = crate::archive::split(&req.path)
    {
        // a file in a snapshot: its checksum is all there is of it
        if crate::archive::detect(&archive) == Some(crate::archive::Format::Snapshot) {
            let hash = crate::archive::index(&archive).ok().and_then(|l| l.hash(&inner));
            p.facts.push(("Checksum".into(), hash.map_or_else(|| "none (it couldn't be read)".into(), |h| format!("{h:016x} (xxh3)"))));
            p.facts.push(("Snapshot".into(), "names, sizes, dates and checksums, not the files".into()));
            return p;
        }
        return match crate::archive::extract_temp(&archive, &inner, ARCHIVE_PEEK_MAX) {
            Ok(tmp) => {
                let mut q = make(&Request { path: tmp, ..req.clone() });
                q.path = req.path.clone();
                q
            }
            Err(e) => {
                p.facts.push(("Inside".into(), e));
                p
            }
        };
    }
    if req.is_dir {
        folder(&req.path, &mut p);
        return p;
    }
    // previewers from the config first; one failing leaves the file to the built-in ones
    if !req.previewers.is_empty() {
        use std::io::Read;
        let mut head = Vec::new();
        if let Ok(f) = std::fs::File::open(&req.path) {
            let _ = f.take(4096).read_to_end(&mut head);
        }
        for pv in req.previewers.iter().filter(|pv| pv.matches(&req.path, &head)) {
            match crate::previewers::run(pv, &req.path, req.max_px, req.page) {
                Ok(shown) => {
                    match shown {
                        crate::previewers::Shown::Image(img) => {
                            p.facts.push(("Size".into(), format!("{} × {} px", img.width(), img.height())));
                            p.body = Body::Image(img);
                        }
                        crate::previewers::Shown::Text(lines) => p.body = Body::Text(lines.into_iter().map(Line::raw).collect()),
                    }
                    p.facts.push(("Preview".into(), format!("via {}", pv.label())));
                    return finish(req, p);
                }
                Err(e) => p.facts.push(("Previewer".into(), format!("{}: {e}", pv.label()))),
            }
        }
    }
    // DICOM (by content or name): a frame, built in
    if crate::dicom::is_dicom(&req.path) {
        dicom(&req.path, req.page, &mut p);
        return finish(req, p);
    }
    // documents (HTML, Word, OpenDocument, PowerPoint, Excel, EPUB, RTF): read as
    // Markdown, shown as Markdown is
    if !req.raw
        && let Some(doc) = crate::docs::read(&req.path, req.max_bytes)
    {
        p.facts.extend(doc.facts);
        let (lines, _) = crate::markdown::render(&doc.markdown, 5000);
        p.body = Body::Text(lines);
        return p;
    }
    // archives by content (.nupkg, .docx, … are zips too)
    if !matches!(req.kind, Kind::Image | Kind::Video | Kind::Audio | Kind::Pdf)
        && let Some(format) = crate::archive::detect(&req.path)
    {
        archive(&req.path, format, &mut p);
        return p;
    }
    if req.raw {
        p.facts.push(("View".into(), "raw (:raw switches)".into()));
    } else if crate::table::is_table(&req.path) && table(req, &mut p) || crate::json::is_json(&req.path) && json(req, &mut p) {
        return p;
    }
    match req.kind {
        Kind::Image => image_file(&req.path, &mut p),
        Kind::Video => video(&req.path, req.page, req.max_px, &mut p),
        Kind::Audio => {
            media_facts(&req.path, &mut p);
        }
        Kind::Pdf => pdf(&req.path, req.page, &mut p),
        _ => text(&req.path, req.max_bytes, !req.raw, &mut p),
    }
    finish(req, p)
}

/// The last touches: a picture fitted to the preview area (a big one smaller, less to
/// encode for the terminal; a small one bigger, up to `preview_enlarge` times), and
/// encoded where the terminal takes it so.
fn finish(req: &Request, mut p: Preview) -> Preview {
    if let Body::Image(img) = &p.body {
        let (w, h) = req.max_px;
        if w > 16 && h > 16 && (img.width() > w || img.height() > h) {
            p.body = Body::Image(img.resize(w, h, image::imageops::FilterType::Triangle));
        } else if w > 16 && h > 16 && req.enlarge != 1 {
            // a small picture (a 512 px CT slice on a big screen) fills the room, smoothly;
            // by default not beyond a few times its size: an icon doesn't become a blur
            let most = if req.enlarge == 0 { f64::INFINITY } else { f64::from(req.enlarge) };
            let f = (f64::from(w) / f64::from(img.width().max(1))).min(f64::from(h) / f64::from(img.height().max(1))).min(most);
            if f > 1.1 {
                let (nw, nh) = ((f64::from(img.width()) * f) as u32, (f64::from(img.height()) * f) as u32);
                p.body = Body::Image(img.resize(nw, nh, image::imageops::FilterType::CatmullRom));
            }
        }
    }
    if let Body::Image(img) = &p.body {
        // (a video or photo was never exact: no PNG tried first)
        let lossy = req.kind == Kind::Video || req.path.extension().is_some_and(|e| ["jpg", "jpeg", "heic", "heif"].iter().any(|x| e.eq_ignore_ascii_case(x)));
        p.encoded = encode(img, req.encode, if lossy { 0 } else { PNG_MAX });
    }
    p
}

/// How a picture is encoded for a terminal where lazyfile places it itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encode {
    /// Not at all: the terminal gets its pictures another way.
    #[default]
    No,
    /// As PNG, what the kitty graphics protocol asks for.
    Png,
    /// PNG, or JPEG where that is much less to send (Konsole takes both).
    PngOrJpeg,
}

/// A PNG up to this size is sent as it is: quick enough, and exact (screenshots, text).
const PNG_MAX: usize = 256 * 1024;

/// The picture as a file. A photo as PNG is around ten times the size of its JPEG, and the
/// terminal takes that much longer to show it; what is transparent stays PNG, and what is
/// up to `png_max` bytes (0: a JPEG right away).
pub fn encode(img: &DynamicImage, how: Encode, png_max: usize) -> Option<Vec<u8>> {
    if how == Encode::No {
        return None;
    }
    let to_jpeg = || {
        let mut jpeg = Vec::new();
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90);
        img.to_rgb8().write_with_encoder(enc).is_ok().then_some(jpeg)
    };
    if how == Encode::PngOrJpeg && png_max == 0 && !img.color().has_alpha() && let Some(jpeg) = to_jpeg() {
        return Some(jpeg);
    }
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).ok()?;
    let png = png.into_inner();
    let clear = || img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p.0[3] < 255);
    if how == Encode::PngOrJpeg
        && png.len() > png_max
        && !clear()
        && let Some(jpeg) = to_jpeg().filter(|j| j.len() < png.len())
    {
        return Some(jpeg);
    }
    Some(png)
}

// ----- folders -----

/// An item's name in a folder's or archive's list: folders blue with a `/`, files with
/// their extension dimmer, as in the list.
fn item_name(n: String, dir: bool) -> Vec<Span<'static>> {
    if dir {
        return vec![Span::styled(n, Style::default().fg(theme::BLUE)), Span::styled("/", Style::default().fg(theme::blend(theme::BLUE, theme::BASE, 0.5)))];
    }
    match n.rfind('.').filter(|&i| i > 0 && i + 1 < n.len()) {
        Some(i) => {
            let ext = n[i..].to_string();
            let mut base = n;
            base.truncate(i);
            vec![Span::styled(base, Style::default().fg(theme::SUBTEXT)), Span::styled(ext, Style::default().fg(theme::blend(theme::SUBTEXT, theme::BASE, 0.65)))]
        }
        None => vec![Span::styled(n, Style::default().fg(theme::SUBTEXT))],
    }
}

fn folder(path: &Path, p: &mut Preview) {
    // (also a folder inside an archive)
    let Ok(entries) = crate::listing::read_dir(path) else {
        p.facts.push(("Error".into(), "can't read this folder".into()));
        return;
    };
    let mut names: Vec<(bool, String)> = entries.into_iter().map(|e| (e.is_dir, e.name)).collect();
    names.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| crate::listing::natural_cmp(&a.1, &b.1)));
    names.truncate(200);
    p.items = names.clone();
    let lines = names
        .into_iter()
        .map(|(d, n)| {
            let k = theme::kind_of(&n, d);
            let mut v = vec![Span::styled(format!("{} ", theme::file_icon(&n, k)), Style::default().fg(theme::file_color(&n, k)))];
            v.extend(item_name(n, d));
            Line::from(v)
        })
        .collect();
    p.body = Body::Text(lines);
}

// ----- archives -----

/// Entries listed at most (a tar.gz must be unpacked to be listed).
const ARCHIVE_MAX_ENTRIES: usize = 200_000;

/// A tar must be read through to be listed (a tar.gz unpacked): bigger ones aren't.
const TAR_MAX_BYTES: u64 = 512 * 1024 * 1024;

fn archive(path: &Path, format: crate::archive::Format, p: &mut Preview) {
    let packed = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if format != crate::archive::Format::Zip && packed > TAR_MAX_BYTES {
        p.facts.push(("Archive".into(), format.label().into()));
        p.facts.push(("Contents".into(), "too big to list here".into()));
        return;
    }
    let listing = match crate::archive::list(path, format, ARCHIVE_MAX_ENTRIES) {
        Ok(l) => l,
        Err(e) => {
            p.facts.push(("Archive".into(), format.label().into()));
            p.facts.push(("Error".into(), e));
            return;
        }
    };
    let files: Vec<&crate::archive::Entry> = listing.entries.iter().filter(|e| !e.is_dir).collect();
    let unpacked: u64 = files.iter().map(|e| e.size).sum();
    let more = if listing.truncated { "+" } else { "" };
    p.facts.push(("Archive".into(), format.label().into()));
    p.facts.push(("Contents".into(), format!("{}{more} files · {}{more} unpacked", files.len(), human_size(unpacked))));
    if unpacked > 0 && packed > 0 {
        p.facts.push(("Packed".into(), format!("{}% of the unpacked size", (packed * 100 / unpacked).max(1))));
    }
    if listing.encrypted > 0 {
        p.facts.push(("Encrypted".into(), format!("{} entries (need a password)", listing.encrypted)));
    }
    // what it's made of, like a folder
    let mut exts: HashMap<String, (usize, u64)> = HashMap::new();
    let mut sizes = [0usize; crate::search::SIZE_BUCKETS];
    for e in &files {
        let name = e.path.rsplit('/').next().unwrap_or(&e.path);
        let slot = exts.entry(crate::search::extension(name).into_owned()).or_default();
        slot.0 += 1;
        slot.1 += e.size;
        sizes[crate::search::size_bucket(e.size)] += 1;
    }
    let mut exts: Vec<(String, usize, u64)> = exts.into_iter().map(|(k, (n, b))| (k, n, b)).collect();
    exts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if !files.is_empty() {
        p.stats = Some((exts, sizes));
    }
    // the first level, folders first, with what's below them
    let lines = crate::archive::top_level(&listing.entries)
        .into_iter()
        .take(200)
        .map(|(n, d, count, bytes)| {
            let k = theme::kind_of(&n, d);
            let info = if d { format!("  {count} · {}", human_size(bytes)) } else { format!("  {}", human_size(bytes)) };
            let mut v = vec![Span::styled(format!("{} ", theme::file_icon(&n, k)), Style::default().fg(theme::file_color(&n, k)))];
            v.extend(item_name(n, d));
            v.push(Span::styled(info, Style::default().fg(theme::OVERLAY0)));
            Line::from(v)
        })
        .collect();
    p.body = Body::Text(lines);
}

// ----- text -----

pub fn syntax_set() -> &'static syntect::parsing::SyntaxSet {
    static S: OnceLock<syntect::parsing::SyntaxSet> = OnceLock::new();
    // syntect's own syntaxes and those in src/syntaxes, put together by build.rs
    S.get_or_init(|| syntect::dumps::from_uncompressed_data(include_bytes!(concat!(env!("OUT_DIR"), "/syntaxes.packdump"))).expect("the syntax set built in"))
}

pub fn theme_set() -> &'static syntect::highlighting::Theme {
    static T: OnceLock<syntect::highlighting::Theme> = OnceLock::new();
    T.get_or_init(|| {
        let ts = syntect::highlighting::ThemeSet::load_defaults();
        let mut t = ts.themes.get("base16-eighties.dark").or_else(|| ts.themes.values().next()).cloned().expect("a syntect theme");
        // Markdown's list items are all red there, like removed lines: plain text instead,
        // only the bullet or number colored
        for (scope, (r, g, b)) in [("markup.list", (0xd3, 0xd0, 0xc8)), ("markup.list.unnumbered.bullet, markup.list.numbered.bullet", (0x66, 0xcc, 0xcc))] {
            let scope: syntect::highlighting::ScopeSelectors = scope.parse().expect("a scope");
            t.scopes.retain(|i| i.scope != scope);
            let foreground = Some(syntect::highlighting::Color { r, g, b, a: 0xff });
            t.scopes.push(syntect::highlighting::ThemeItem { scope, style: syntect::highlighting::StyleModifier { foreground, ..Default::default() } });
        }
        t
    })
}

/// A CSV or TSV file as a table. Returns false when it is to be shown as text (the facts say
/// why).
fn table(req: &Request, p: &mut Preview) -> bool {
    let Some(bytes) = whole(req, "Table", p) else { return false };
    match crate::table::Table::read(bytes, &req.path) {
        Some(Ok(t)) => {
            p.facts.extend(t.facts());
            p.body = Body::Table(t);
            true
        }
        Some(Err(why)) => {
            p.facts.push(("Table".into(), format!("{why}, shown as text")));
            false
        }
        None => false,
    }
}

/// The whole file, unless it is too big (the facts say so) or empty.
fn whole(req: &Request, what: &str, p: &mut Preview) -> Option<Vec<u8>> {
    let size = std::fs::metadata(&req.path).map(|m| m.len()).ok().filter(|s| *s > 0)?;
    if size > req.table_bytes.min(u32::MAX as u64 - 1) {
        p.facts.push((what.into(), format!("over {}, shown as text", human_size(req.table_bytes))));
        return None;
    }
    std::fs::read(&req.path).ok()
}

/// Lines of a tree in the preview; all of them are inside it.
const TREE_LINES: usize = 2000;

/// A JSON file as a tree, or as a table when it is a list of similar objects without tables of their own. Returns false
/// when it is to be shown as text.
fn json(req: &Request, p: &mut Preview) -> bool {
    let Some(text) = whole(req, "JSON", p).and_then(|b| String::from_utf8(b).ok()) else { return false };
    let many = req.path.extension().is_some_and(|e| ["jsonl", "ndjson"].iter().any(|k| e.eq_ignore_ascii_case(k)));
    let mut j = match crate::json::Json::parse(text, many) {
        Ok(j) => j,
        Err(why) => {
            p.facts.push(("JSON".into(), format!("{why}; shown as text")));
            return false;
        }
    };
    // (one plain value, or nothing in it: as it is)
    if !j.opens(0) {
        return false;
    }
    if j.is_rows(0) && !j.nests {
        let t = j.table(0);
        p.facts.extend(t.facts());
        p.body = Body::Table(t);
    } else {
        p.facts.extend(j.facts());
        let open = j.first_open();
        let rows = j.rows(|n| if open.contains(&n) { crate::json::How::Open } else { crate::json::How::Closed }, None);
        let rows = rows[..rows.len().min(TREE_LINES)].to_vec();
        p.body = Body::Text(rows.iter().map(|r| j.line(r, 200)).collect());
        p.line_map = Some(j.lines_of(&rows));
        j.first = rows;
    }
    p.json = Some(Arc::new(j));
    true
}

/// A file read whole for its preview, however big (up to `table_bytes`).
pub fn read_whole(path: &Path) -> bool {
    crate::table::is_table(path) || crate::json::is_json(path)
}

fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["md", "markdown", "mdown", "mkd"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// A text file that shows as something else than its lines: a table or a page.
pub fn has_raw(path: &Path) -> bool {
    read_whole(path) || is_markdown(path) || path.extension().is_some_and(|e| ["html", "htm", "xhtml"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// `page`: Markdown rendered.
fn text(path: &Path, max: u64, page: bool, p: &mut Preview) {
    let Ok(f) = std::fs::File::open(path) else {
        p.facts.push(("Error".into(), "can't open".into()));
        return;
    };
    let mut buf = Vec::new();
    use std::io::Read;
    let _ = f.take(max).read_to_end(&mut buf);
    let sample = &buf[..buf.len().min(8192)];
    if sample.contains(&0) || std::str::from_utf8(sample).is_err() && String::from_utf8_lossy(sample).chars().filter(|&c| c == '\u{FFFD}').count() > 8 {
        p.facts.push(("Content".into(), "binary".into()));
        let bytes = buf[..buf.len().min(HEX_BYTES)].to_vec();
        p.body = Body::Text(hexdump(&bytes, 8));
        p.hex = Some(bytes);
        return;
    }
    let s = String::from_utf8_lossy(&buf).into_owned();
    let line_count = s.lines().count();
    p.facts.push(("Lines".into(), if buf.len() as u64 >= max { format!("{line_count}+") } else { line_count.to_string() }));
    // Markdown reads like a page (the source is what quick edit shows)
    if page && is_markdown(path) {
        let (lines, map) = crate::markdown::render(&s, 5000);
        p.body = Body::Text(lines);
        p.line_map = Some(map);
        return;
    }
    p.body = Body::Text(highlight(path, &s, 5000));
}

/// The syntax for a file: by extension, by name (Makefile), by its first line (#!).
pub fn find_syntax(path: &Path, first_line: &str) -> Option<&'static syntect::parsing::SyntaxReference> {
    let ss = syntax_set();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    ss.find_syntax_by_extension(&ext).or_else(|| ss.find_syntax_by_extension(&name)).or_else(|| ss.find_syntax_by_first_line(first_line))
}

/// Text highlighted as `path`'s kind (code blocks in Markdown use a made-up name).
pub fn highlight_text(path: &Path, s: &str, max_lines: usize) -> Vec<Line<'static>> {
    highlight(path, s, max_lines)
}

fn highlight(path: &Path, s: &str, max_lines: usize) -> Vec<Line<'static>> {
    use syntect::easy::HighlightLines;
    let ss = syntax_set();
    let syntax = find_syntax(path, s.lines().next().unwrap_or(""));
    let Some(syntax) = syntax else {
        return s.lines().take(max_lines).map(|l| Line::styled(l.replace('\t', "    "), Style::default().fg(theme::SUBTEXT))).collect();
    };
    let mut h = HighlightLines::new(syntax, theme_set());
    let mut out = Vec::new();
    for line in syntect::util::LinesWithEndings::from(s).take(max_lines) {
        let Ok(regions) = h.highlight_line(line, ss) else { break };
        let spans: Vec<Span<'static>> = regions
            .into_iter()
            .map(|(st, t)| {
                let c = st.foreground;
                let mut style = Style::default().fg(Color::Rgb(c.r, c.g, c.b));
                if st.font_style.contains(syntect::highlighting::FontStyle::BOLD) {
                    style = style.add_modifier(Modifier::BOLD);
                }
                Span::styled(t.trim_end_matches(['\n', '\r']).replace('\t', "    "), style)
            })
            .collect();
        out.push(Line::from(spans));
    }
    out
}

/// The bytes a binary file's preview shows.
const HEX_BYTES: usize = 1024;

/// Columns a hex dump of `per` bytes a row takes.
pub fn hexdump_width(per: usize) -> usize {
    6 + per * 3 + 1 + per
}

/// Bytes as rows of `per`: the offset, the bytes in hex, the printable ones as text.
pub fn hexdump(b: &[u8], per: usize) -> Vec<Line<'static>> {
    b.chunks(per)
        .enumerate()
        .map(|(i, c)| {
            let hex: String = c.iter().map(|x| format!("{x:02x} ")).collect();
            let txt: String = c.iter().map(|&x| if (32..127).contains(&x) { x as char } else { '·' }).collect();
            Line::from(vec![
                Span::styled(format!("{:04x}  ", i * per), Style::default().fg(theme::SURFACE1)),
                Span::styled(format!("{hex:<w$} ", w = per * 3), Style::default().fg(theme::OVERLAY0)),
                Span::styled(txt, Style::default().fg(theme::SUBTEXT)),
            ])
        })
        .collect()
}

// ----- images -----

/// Images are scaled down to this many pixels on the long side before display.
const MAX_PX: u32 = 1600;

fn image_file(path: &Path, p: &mut Preview) {
    exif_facts(path, p);
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let decoded = if ext == "heic" || ext == "heif" { heif(path) } else { decode_upright(path) };
    match decoded {
        Ok(img) => {
            // (a JPEG 2000 may be decoded smaller: its own size from its header)
            let (w, h) = jpeg2000_size(path).unwrap_or((img.width(), img.height()));
            p.facts.insert(0, ("Size".into(), format!("{w} × {h} px")));
            p.body = Body::Image(shrink(img));
        }
        Err(e) => p.facts.push(("Image".into(), format!("can't decode: {e}"))),
    }
}

/// A DICOM file: one frame (its frames are pages, as a PDF's), what it says about it.
fn dicom(path: &Path, frame: u32, p: &mut Preview) {
    match crate::dicom::read(path, frame) {
        Ok(s) => {
            p.facts.extend(s.facts);
            p.pages = (s.frames > 1).then_some(s.frames);
            p.body = Body::Image(shrink(s.image));
        }
        Err(e) => p.facts.push(("DICOM".into(), format!("can't decode: {e}"))),
    }
}

/// Decode an image the way it is meant to be seen: turned as its EXIF orientation says
/// (phones store photos as the sensor saw them and note the turn).
pub fn decode_upright(path: &Path) -> Result<DynamicImage, String> {
    use image::ImageDecoder;
    // JPEG 2000: a decoder of its own (by content, whatever the name)
    if let Some(dims) = jpeg2000_size(path) {
        return jpeg2000(path, dims);
    }
    let r = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
    let mut dec = r.into_decoder().map_err(|e| e.to_string())?;
    let orientation = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// A JPEG 2000 file's width and height, from its header (a .jp2's `ihdr` box, or a
/// bare codestream's `SIZ` marker); None when it isn't one.
pub fn jpeg2000_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(64 * 1024).read_to_end(&mut head).ok()?;
    jpeg2000_size_in(&head)
}

fn jpeg2000_size_in(head: &[u8]) -> Option<(u32, u32)> {
    let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    const JP2: [u8; 12] = [0, 0, 0, 0x0c, b'j', b'P', b' ', b' ', 0x0d, 0x0a, 0x87, 0x0a];
    if head.starts_with(&JP2) {
        // the image header box: height, then width
        let at = head.windows(4).position(|w| w == b"ihdr")? + 4;
        let b = head.get(at..at + 8)?;
        return Some((be(&b[4..8]), be(&b[0..4])));
    }
    // a bare codestream: SOC, then SIZ (length, capabilities, then the grid's size and offset)
    if head.starts_with(&[0xff, 0x4f, 0xff, 0x51]) {
        let b = head.get(8..24)?;
        let (w, h, x0, y0) = (be(&b[0..4]), be(&b[4..8]), be(&b[8..12]), be(&b[12..16]));
        return Some((w.saturating_sub(x0), h.saturating_sub(y0)));
    }
    None
}

/// Previews need no more than this many pixels a side: a bigger JPEG 2000 is decoded at
/// a reduced resolution (each step halves the sides, and saves most of the work).
const J2K_SIDE_MAX: u32 = 2048;

fn jpeg2000(path: &Path, (w, h): (u32, u32)) -> Result<DynamicImage, String> {
    if w == 0 || h == 0 {
        return Err("no picture in it".into());
    }
    let mut reduce = 0;
    while reduce < 16 && (w.max(h) >> reduce) > J2K_SIDE_MAX {
        reduce += 1;
    }
    // a file with fewer resolution levels can't be reduced that far: less, then, but
    // never into a picture too big to hold
    let mut last = String::new();
    for r in (0..=reduce).rev() {
        if u64::from(w >> r) * u64::from(h >> r) > 100_000_000 {
            return Err(format!("too big to show ({w} × {h} px){}", if last.is_empty() { String::new() } else { format!(": {last}") }));
        }
        match jpeg2k::Image::from_file_with(path, jpeg2k::DecodeParameters::new().reduce(r)) {
            Ok(img) => return DynamicImage::try_from(&img).map_err(|e| e.to_string()),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// HEIC/HEIF (iPhone photos): decoded by an outside tool into a temporary JPEG, which
/// comes out upright (the tools apply the file's own rotation). libheif's `heif-dec`
/// (`heif-convert` before 1.17), else ImageMagick; without them, no picture.
fn heif(path: &Path) -> Result<DynamicImage, String> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()).hash(&mut h);
    let dir = crate::private::dir("heif")?;
    // the tools have turned it already: the pixels are read as they are
    through_file(&dir.join(format!("{:016x}.jpg", h.finish())), &|part| {
        let src = path.as_os_str();
        let tries: [(&str, Vec<&std::ffi::OsStr>); 3] = [
            ("heif-dec", vec!["-q".as_ref(), "85".as_ref(), src, part.as_os_str()]),
            ("heif-convert", vec!["-q".as_ref(), "85".as_ref(), src, part.as_os_str()]),
            ("magick", vec![src, "-auto-orient".as_ref(), "-thumbnail".as_ref(), "2000x2000>".as_ref(), part.as_os_str()]),
        ];
        let mut last = String::from("needs heif-dec (libheif) or ImageMagick");
        for (tool, args) in tries {
            match limited(std::process::Command::new(tool).args(&args)) {
                Ok(o) if o.status.success() && part.is_file() => return Ok(()),
                Ok(o) => last = String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("failed").to_string(),
                Err(_) => {}
            }
        }
        Err(last)
    })
}

/// Unpacked photos kept at most, and their size together: the folder is in memory on most
/// systems, and other programs need it too.
const UNPACKED: usize = 40;
const UNPACKED_BYTES: u64 = 200 * 1024 * 1024;

/// The picture in the JPEG `out`, which `make` writes (to the path it's given) if it isn't
/// there yet. One cut off (no room left) never passes for the picture, now or later.
fn through_file(out: &Path, make: &dyn Fn(&Path) -> Result<(), String>) -> Result<DynamicImage, String> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    // (gone in between, or damaged: made again)
    if whole_jpeg(out)
        && let Ok(img) = image::open(out)
    {
        return Ok(img);
    }
    let dir = out.parent().ok_or("no folder")?;
    let _ = std::fs::remove_file(out);
    trim(dir, UNPACKED, UNPACKED_BYTES);
    // a name of its own: the preview and the thumbnail may be made at the same time
    let part = out.with_extension(format!("{}-{}.part.jpg", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let img = make(&part).and_then(|()| {
        if !whole_jpeg(&part) {
            return Err(format!("the temporary folder is full ({}); the file itself may be fine", dir.display()));
        }
        image::open(&part).map_err(|e| e.to_string())
    });
    if img.is_err() || std::fs::rename(&part, out).is_err() {
        let _ = std::fs::remove_file(&part);
    }
    img
}

/// A JPEG that was written to its end.
fn whole_jpeg(p: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let mut end = [0; 2];
    std::fs::File::open(p).is_ok_and(|mut f| f.seek(SeekFrom::End(-2)).is_ok() && f.read_exact(&mut end).is_ok()) && end == [0xff, 0xd9]
}

/// Remove the oldest files in lazyfile's own `dir` until at most `n` with `bytes` are left.
fn trim(dir: &Path, n: usize, bytes: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd.flatten().filter_map(|e| Some((e.metadata().ok().filter(|m| m.is_file())?, e.path()))).filter_map(|(m, p)| Some((m.modified().ok()?, m.len(), p))).collect();
    files.sort();
    let (mut left, mut total) = (files.len(), files.iter().map(|f| f.1).sum::<u64>());
    for (_, len, p) in files {
        if left <= n && total <= bytes {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            left -= 1;
            total -= len;
        }
    }
}

fn shrink(img: DynamicImage) -> DynamicImage {
    if img.width().max(img.height()) > MAX_PX { img.thumbnail(MAX_PX, MAX_PX) } else { img }
}

fn exif_facts(path: &Path, p: &mut Preview) {
    let Ok(f) = std::fs::File::open(path) else { return };
    let mut r = std::io::BufReader::new(f);
    let Ok(ex) = exif::Reader::new().read_from_container(&mut r) else { return };
    use exif::{In, Tag};
    let get = |t: Tag| ex.get_field(t, In::PRIMARY).map(|f| f.display_value().with_unit(&ex).to_string().trim_matches('"').to_string());
    let camera = [get(Tag::Make), get(Tag::Model)].into_iter().flatten().collect::<Vec<_>>().join(" ");
    if !camera.is_empty() {
        p.facts.push(("Camera".into(), camera));
    }
    if let Some(l) = get(Tag::LensModel) {
        p.facts.push(("Lens".into(), short_decimals(&l)));
    }
    let exposure = [get(Tag::FNumber), get(Tag::ExposureTime), get(Tag::PhotographicSensitivity).map(|i| format!("ISO {i}")), get(Tag::FocalLength)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    if !exposure.is_empty() {
        p.facts.push(("Exposure".into(), short_decimals(&exposure)));
    }
    if !place_facts(path, p)
        && let (Some(la), Some(lo)) = (get(Tag::GPSLatitude), get(Tag::GPSLongitude))
    {
        p.facts.push(("Location".into(), format!("{la}, {lo}")));
    }
}

/// Numbers with two decimals or more rounded to one (none when that's a 0): `f/1.7799999`
/// becomes `f/1.8`. What would round to nothing stays as it is.
fn short_decimals(s: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\d+\.\d{2,}").expect("valid"));
    re.replace_all(s, |c: &regex::Captures| match c[0].parse::<f64>() {
        Ok(n) if n >= 0.05 => format!("{n:.1}").trim_end_matches(".0").to_string(),
        _ => c[0].to_string(),
    })
    .into_owned()
}

/// Where a photo or video was taken: the place from the built-in list of cities (as
/// `$P` names it when renaming), and the position in brackets; false without one.
fn place_facts(path: &Path, p: &mut Preview) -> bool {
    let Some((lat, lon)) = crate::taken::read(path).and_then(|t| t.pos) else { return false };
    let name = crate::places::at(lat, lon).map(|place| crate::places::format(&place, "city, region, country")).filter(|n| !n.is_empty());
    let gps = gps_text(lat, lon);
    p.facts.push(("Location".into(), name.map_or(gps.clone(), |n| format!("{n} ({gps})"))));
    true
}

/// `52.478° N, 13.424° E` (three decimals: about a hundred metres).
fn gps_text(lat: f64, lon: f64) -> String {
    format!("{:.3}° {}, {:.3}° {}", lat.abs(), if lat < 0.0 { 'S' } else { 'N' }, lon.abs(), if lon < 0.0 { 'W' } else { 'E' })
}

// ----- external tools -----

static FOUND: OnceLock<std::sync::Mutex<HashMap<String, bool>>> = OnceLock::new();

/// Counts up when the previews made so far no longer hold ([`start_over`]).
static ROUND: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn round() -> u32 {
    ROUND.load(std::sync::atomic::Ordering::Relaxed)
}

/// Programs were installed, or the icons changed: look for the programs again, and make
/// the previews again.
pub fn start_over() {
    ROUND.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Some(m) = FOUND.get() {
        m.lock().unwrap().clear();
    }
}

pub fn have(tool: &str) -> bool {
    let m = FOUND.get_or_init(Default::default);
    let mut m = m.lock().unwrap();
    *m.entry(tool.to_string()).or_insert_with(|| Command::new(tool).arg("-version").output().is_ok() || Command::new(tool).arg("-v").output().is_ok())
}

/// How long an outside tool may take for a preview: one that hangs on a file (broken,
/// or made to) would hold up every preview after it.
const TOOL_MAX: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 2 } else { 10 });

/// Run a preview tool, its output collected, killed when it takes longer than
/// [`TOOL_MAX`].
pub fn limited(cmd: &mut Command) -> std::io::Result<std::process::Output> {
    use std::io::Read;
    let mut child = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn()?;
    // read beside it, so a full pipe never stalls the tool
    let pipe = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = pipe(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let err = pipe(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() > TOOL_MAX {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "took too long"));
        }
        // (often at first: most take a few hundredths of a second)
        std::thread::sleep((start.elapsed() / 20).clamp(std::time::Duration::from_millis(1), std::time::Duration::from_millis(15)));
    };
    Ok(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

/// A file for one picture (its own name: several workers make them at once).
fn tmp_png(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static TIDY: std::sync::Once = std::sync::Once::new();
    let dir = match crate::private::dir("frames") {
        Ok(d) => {
            // what a tool that failed, or a lazyfile that was killed, left behind
            TIDY.call_once(|| {
                let old = |e: &std::fs::DirEntry| e.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()?.elapsed().ok()).is_some_and(|a| a.as_secs() > 600);
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten().filter(old) {
                    let _ = std::fs::remove_file(e.path());
                }
            });
            d
        }
        Err(_) => std::env::temp_dir(),
    };
    dir.join(format!("{}-{}-{tag}.png", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))
}

/// A photo, a video's first frame shown or a PDF's first page: what the strip's
/// thumbnails are made of.
pub fn picture(path: &Path, kind: Kind) -> Option<DynamicImage> {
    Some(match kind {
        Kind::Image => {
            let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if ext == "heic" || ext == "heif" { heif(path) } else { decode_upright(path) }.ok()?
        }
        Kind::Video | Kind::Pdf => {
            let mut p = Preview { path: path.to_path_buf(), encoded: None, modified: None, facts: Vec::new(), body: Body::None, stats: None, page: 0, pages: None, line_map: None, seconds: None, hex: None, items: Vec::new(), json: None };
            if kind == Kind::Video { video(path, 0, (512, 512), &mut p) } else { pdf(path, 0, &mut p) }
            match p.body {
                Body::Image(img) => img,
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn load_png(path: &Path) -> Option<DynamicImage> {
    let img = image::open(path).ok();
    let _ = std::fs::remove_file(path);
    img.map(shrink)
}

fn pdf(path: &Path, page: u32, p: &mut Preview) {
    if have("pdfinfo")
        && let Ok(o) = limited(Command::new("pdfinfo").arg(path))
    {
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            if let Some((k, v)) = line.split_once(':') {
                let (k, v) = (k.trim(), v.trim());
                if k == "Pages" {
                    p.pages = v.parse().ok();
                } else if ["Title", "Author", "Page size"].contains(&k) && !v.is_empty() {
                    p.facts.push((k.to_string(), v.to_string()));
                }
            }
        }
        // which page is shown, of how many (the wheel, or Shift+↑↓ while reading, turn pages)
        if let Some(n) = p.pages {
            let at = if n > 1 { format!("{} / {n}", page.min(n - 1) + 1) } else { "1".into() };
            p.facts.insert(0, ("Page".into(), at));
        }
    }
    let page = p.pages.map_or(page, |n| page.min(n.saturating_sub(1)));
    if !have("pdftoppm") {
        p.facts.push(("Preview".into(), "needs poppler (:setup)".into()));
        return;
    }
    if let Some(img) = pdf_page(path, page, 1200) {
        p.body = Body::Image(img);
    }
}

/// Page `page` (from 0), its longer side `side` pixels.
fn pdf_page(path: &Path, page: u32, side: u32) -> Option<DynamicImage> {
    let out = tmp_png("pdf");
    let stem = out.with_extension("");
    let (n, side) = ((page + 1).to_string(), side.to_string());
    let ok = limited(Command::new("pdftoppm").args(["-png", "-f", &n, "-l", &n, "-singlefile", "-scale-to", &side]).arg(path).arg(&stem)).is_ok_and(|o| o.status.success());
    load_png(&out).filter(|_| ok)
}

/// Duration, codecs, size… from ffprobe; returns the duration in seconds.
fn media_facts(path: &Path, p: &mut Preview) -> Option<f64> {
    if !have("ffprobe") {
        return None;
    }
    // local files only: a "video" that is a playlist doesn't make it fetch anything
    let Ok(o) = limited(Command::new("ffprobe").args(["-v", "error", "-protocol_whitelist", "file,pipe", "-show_entries", "format=duration,bit_rate:stream=codec_type,codec_name,width,height,r_frame_rate", "-of", "json"]).arg(path)) else {
        return None;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout) else { return None };
    let duration = v["format"]["duration"].as_str().and_then(|d| d.parse::<f64>().ok());
    if let Some(d) = duration {
        let s = d as u64;
        p.facts.push(("Duration".into(), if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }));
    }
    for st in v["streams"].as_array().into_iter().flatten() {
        let codec = st["codec_name"].as_str().unwrap_or("?");
        match st["codec_type"].as_str() {
            Some("video") => {
                let fps = st["r_frame_rate"].as_str().and_then(|r| r.split_once('/')).and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)).filter(|f| f.is_finite());
                let fps = fps.map(|f| short_decimals(&format!(" · {f:.3} fps"))).unwrap_or_default();
                p.facts.push(("Video".into(), format!("{codec} {}×{}{fps}", st["width"], st["height"])));
            }
            Some("audio") => p.facts.push(("Audio".into(), codec.to_string())),
            _ => {}
        }
    }
    duration
}

/// Positions a video can be scrubbed to (the wheel moves one, like PDF pages).
pub const VIDEO_STEPS: u32 = 50;

/// One picture out of a video or a PDF, for the film strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    /// Which position, of [`VIDEO_STEPS`], in a video so long; without a length: which page.
    pub step: u32,
    pub seconds: Option<f64>,
    /// Made to fit this many pixels.
    pub fit: (u32, u32),
}

pub fn part(path: &Path, p: &Part) -> Option<DynamicImage> {
    match p.seconds {
        Some(s) => have("ffmpeg").then(|| video_frame(path, &frame_times(p.step, s), p.fit)).flatten(),
        None => have("pdftoppm").then(|| pdf_page(path, p.step, p.fit.0.max(p.fit.1))).flatten(),
    }
}

pub fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Where step `step` of a video `duration` seconds long is: step 0 a little in (the first
/// frame is often black), the last just before the end.
pub fn video_time(step: u32, duration: f64) -> f64 {
    if step == 0 {
        return 3.0f64.min(duration / 10.0);
    }
    // (a clip of 3 seconds may look quite different half a second before its end)
    let end = if duration < 3.0 { 0.1 } else { 0.5 };
    (duration * step as f64 / (VIDEO_STEPS - 1) as f64).min((duration - end).max(0.0))
}

/// Where to look for the frame of `step`: there, else earlier.
fn frame_times(step: u32, duration: f64) -> Vec<String> {
    let t = video_time(step, duration);
    [t, t.min(duration - 0.5).max(0.0), 0.0].map(|t| format!("{t:.2}")).to_vec()
}

/// The first of `times` that has a frame, made no larger than `fit` pixels.
fn video_frame(path: &Path, times: &[String], (w, h): (u32, u32)) -> Option<DynamicImage> {
    // (BMP: written and read in a third of the time a PNG takes)
    let out = tmp_png("video").with_extension("bmp");
    let scale = format!("scale='min({w},iw)':'min({h},ih)':force_original_aspect_ratio=decrease");
    times.iter().find_map(|at| {
        let ok = limited(
            Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-protocol_whitelist", "file,pipe", "-ss", at.as_str(), "-i"])
                .arg(path)
                .args(["-frames:v", "1", "-vf", scale.as_str()])
                .arg(&out),
        )
        .is_ok_and(|o| o.status.success());
        load_png(&out).filter(|_| ok)
    })
}

/// The frame is made no larger than `fit` pixels (the preview area; not known: moderate).
fn video(path: &Path, step: u32, fit: (u32, u32), p: &mut Preview) {
    let duration = media_facts(path, p);
    place_facts(path, p);
    if !have("ffmpeg") {
        p.facts.push(("Preview".into(), "needs ffmpeg (:setup)".into()));
        return;
    }
    // scrubbing: where we are, as a little timeline
    let mut times = vec!["3".to_string(), "0".to_string()];
    if let Some(d) = duration.filter(|d| *d > 0.3) {
        let step = step.min(VIDEO_STEPS - 1);
        p.pages = Some(VIDEO_STEPS);
        p.page = step;
        p.seconds = Some(d);
        let t = video_time(step, d);
        const BAR: usize = 24;
        let at = ((step as usize * (BAR - 1)) / (VIDEO_STEPS as usize - 1)).min(BAR - 1);
        let bar: String = (0..BAR).map(|i| if i == at { '●' } else if i < at { '━' } else { '─' }).collect();
        // the seek bar shows the duration: no separate row (audio keeps it)
        p.facts.retain(|(k, _)| k != "Duration");
        p.facts.insert(0, ("At".into(), format!("{bar} {} / {}", clock(t), clock(d))));
        times = frame_times(step, d);
    }
    let fit = if fit.0 > 16 && fit.1 > 16 { (fit.0.min(MAX_PX), fit.1.min(MAX_PX)) } else { (1200, 1200) };
    if let Some(img) = video_frame(path, &times, fit) {
        p.body = Body::Image(img);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A request nothing is read for, and a maker that takes 60 ms and counts how many run.
    fn asked(name: &str) -> Request {
        Request { path: name.into(), modified: None, is_dir: false, kind: Kind::Video, max_bytes: 0, table_bytes: 1 << 20, max_px: (1, 1), encode: Encode::No, enlarge: 1, raw: false, page: 0, previewers: Default::default() }
    }

    static RUN: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(Vec::new());
    static NOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn slow_make(r: &Request) -> Preview {
        use std::sync::atomic::Ordering::SeqCst;
        let n = NOW.fetch_add(1, SeqCst) + 1;
        RUN.lock().unwrap().push((r.path.clone(), n));
        std::thread::sleep(std::time::Duration::from_millis(60));
        NOW.fetch_sub(1, SeqCst);
        Preview { path: r.path.clone(), encoded: None, modified: None, facts: Vec::new(), body: Body::None, stats: None, page: 0, pages: None, line_map: None, seconds: None, hex: None, items: Vec::new(), json: None }
    }

    /// `LAZYFILE_PREVIEW=file cargo test time_preview -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn time_preview() {
        let Ok(f) = std::env::var("LAZYFILE_PREVIEW") else { return };
        let path = PathBuf::from(f);
        let kind = theme::kind_of(&path.file_name().unwrap().to_string_lossy(), false);
        let r = Request { path, kind, max_px: (850, 1100), encode: Encode::PngOrJpeg, ..asked("") };
        for _ in 0..5 {
            let t = std::time::Instant::now();
            let p = make(&r);
            let Body::Image(i) = &p.body else { panic!("no picture: {:?}", p.facts) };
            println!("@{} ms, {}×{}, {} bytes", t.elapsed().as_millis(), i.width(), i.height(), p.encoded.as_ref().map_or(0, |e| e.len()));
        }
    }

    #[test]
    fn neighbors_are_prepared_side_by_side_and_each_once() {
        let wait = std::time::Duration::from_secs(5);
        let before = round();
        let (otx, orx) = std::sync::mpsc::channel();
        let tx = spawn_with(3, slow_make, move |p| otx.send(p.path.clone()).unwrap());
        let job = |main: &str, ahead: &[&str], slow| Job { main: asked(main), prefetch: ahead.iter().map(|a| asked(a)).collect(), slow };
        let made = || -> Vec<PathBuf> { RUN.lock().unwrap().iter().map(|r| r.0.clone()).collect() };
        let until = |n: usize| {
            let t = std::time::Instant::now();
            while (made().len() < n || NOW.load(std::sync::atomic::Ordering::SeqCst) > 0) && t.elapsed() < wait {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        tx.send(job("a", &["b", "c", "d"], false)).unwrap();
        // on while b is still being made: shown when that is done, not made again
        tx.send(job("b", &["c", "d", "e"], false)).unwrap();
        assert_eq!(orx.recv_timeout(wait).unwrap().to_str(), Some("b"), "the newest only");
        // (a too, if it was begun before b was asked for)
        let t = std::time::Instant::now();
        while !["b", "c", "d", "e"].iter().all(|n| made().contains(&PathBuf::from(n))) && t.elapsed() < wait {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        until(4);
        let once = made();
        let mut all = once.clone();
        all.sort();
        all.dedup();
        // (another test may change the icons meanwhile: then they are made again, rightly)
        assert!(all.len() == once.len() || round() != before, "each once: {once:?}");
        // ready: there at once (and nothing else to do)
        tx.send(job("c", &[], false)).unwrap();
        assert_eq!(orx.recv_timeout(wait).unwrap().to_str(), Some("c"));
        // a slow drive: one after the other
        until(0);
        RUN.lock().unwrap().clear();
        tx.send(job("s1", &["s2", "s3"], true)).unwrap();
        assert_eq!(orx.recv_timeout(wait).unwrap().to_str(), Some("s1"));
        until(3);
        assert_eq!(*RUN.lock().unwrap(), [("s1".into(), 1), ("s2".into(), 1), ("s3".into(), 1)]);
    }

    #[test]
    fn photos_turn_as_their_exif_says() {
        let d = tempfile::tempdir().unwrap();
        // a 4 × 2 picture, stored as the sensor saw it, noted "turn 90° clockwise" (6)
        let mut jpg = Vec::new();
        DynamicImage::new_rgb8(4, 2).write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        let tiff: &[u8] = &[b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0];
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(tiff);
        let len = (app1.len() + 2) as u16;
        let mut out = jpg[..2].to_vec();
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpg[2..]);
        let p = d.path().join("photo-001.jpg");
        std::fs::write(&p, &out).unwrap();
        let img = decode_upright(&p).unwrap();
        assert_eq!((img.width(), img.height()), (2, 4), "shown upright, as portrait");
        // without the note: as stored
        let q = d.path().join("photo-002.jpg");
        std::fs::write(&q, &jpg).unwrap();
        let img = decode_upright(&q).unwrap();
        assert_eq!((img.width(), img.height()), (4, 2));
    }

    /// A tiny PDF with `n` empty pages (no xref table: poppler rebuilds it).
    pub(crate) fn tiny_pdf(n: usize) -> String {
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i)).collect();
        let mut out = format!("%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [{}] /Count {n} >> endobj\n", kids.join(" "));
        for i in 0..n {
            out.push_str(&format!("{} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >> endobj\n", 3 + i));
        }
        out.push_str("trailer << /Root 1 0 R >>\n%%EOF\n");
        out
    }

    #[test]
    fn a_photo_cut_off_on_the_way_is_not_taken_for_broken() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("0123.jpg");
        let mut whole = std::io::Cursor::new(Vec::new());
        DynamicImage::new_rgb8(64, 48).write_to(&mut whole, image::ImageFormat::Jpeg).unwrap();
        let whole = whole.into_inner();
        // no room: said, and nothing kept
        let e = through_file(&out, &|p| std::fs::write(p, &whole[..whole.len() / 2]).map_err(|e| e.to_string())).unwrap_err();
        assert!(e.contains("temporary folder is full"), "{e}");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
        // one an earlier version left there cut off: made again
        std::fs::write(&out, &whole[..whole.len() / 2]).unwrap();
        assert_eq!(through_file(&out, &|p| std::fs::write(p, &whole).map_err(|e| e.to_string())).unwrap().width(), 64);
        // then it's kept
        assert!(through_file(&out, &|_| panic!("made again")).is_ok());
        // and the oldest go: room for the next
        for i in 0..100 {
            let p = d.path().join(format!("{i}.jpg"));
            std::fs::write(&p, [0; 10]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(i)).unwrap();
        }
        through_file(&d.path().join("next.jpg"), &|p| std::fs::write(p, &whole).map_err(|e| e.to_string())).unwrap();
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), UNPACKED + 1);
        assert!(out.exists() && d.path().join("99.jpg").exists() && !d.path().join("5.jpg").exists());
        trim(d.path(), UNPACKED, 30);
        assert!(std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum::<u64>() <= 30);
    }

    #[test]
    fn long_decimals_are_rounded_to_one() {
        for (long, short) in [
            ("f/1.7799999713880652 · 1/470 s · ISO 100 · 6.7649998 mm", "f/1.8 · 1/470 s · ISO 100 · 6.8 mm"),
            ("back triple camera 6.765mm f/1.78", "back triple camera 6.8mm f/1.8"),
            ("24-70mm f/2.8", "24-70mm f/2.8"),
            ("60.000 fps, 59.940 fps", "60 fps, 59.9 fps"),
            ("0.004 s", "0.004 s"),
        ] {
            assert_eq!(short_decimals(long), short);
        }
    }

    #[test]
    fn video_scrubbing() {
        assert_eq!(video_time(0, 100.0), 3.0);
        assert_eq!(video_time(VIDEO_STEPS - 1, 100.0), 99.5);
        assert_eq!(frame_times(VIDEO_STEPS - 1, 2.0), ["1.90", "1.50", "0.00"]);
        assert!((video_time(VIDEO_STEPS / 2, 100.0) - 51.0).abs() < 1.5);
        if !have("ffmpeg") || !have("ffprobe") {
            return; // ffmpeg is optional
        }
        // a 4 second test pattern, made here
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("clip.mp4");
        let ok = Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "testsrc=duration=4:size=64x48:rate=10", "-pix_fmt", "yuv420p"]).arg(&f).output().is_ok_and(|o| o.status.success());
        if !ok {
            return;
        }
        let mut r = req(&f, false);
        r.page = 30;
        let p = make(&r);
        assert_eq!(p.pages, Some(VIDEO_STEPS));
        assert!(p.facts.iter().any(|(k, v)| k == "At" && v.contains("/ 0:04")), "{:?}", p.facts);
        assert!(matches!(p.body, Body::Image(_)), "the frame there");
    }

    #[test]
    fn pdf_pages() {
        if !have("pdfinfo") || !have("pdftoppm") {
            return; // poppler is optional
        }
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("doc.pdf");
        std::fs::write(&f, tiny_pdf(3)).unwrap();
        let mut r = req(&f, false);
        r.page = 1;
        let p = make(&r);
        assert_eq!(p.pages, Some(3));
        assert!(p.facts.iter().any(|(k, v)| k == "Page" && v == "2 / 3"), "{:?}", p.facts);
        assert!(matches!(p.body, Body::Image(_)), "page 2 rendered");
    }

    fn req(path: &Path, is_dir: bool) -> Request {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        Request { path: path.to_path_buf(), modified: None, is_dir, kind: theme::kind_of(&name, is_dir), max_bytes: 4096, table_bytes: 1 << 20, max_px: (0, 0), encode: Encode::Png, enlarge: 1, raw: false, page: 0, previewers: Default::default() }
    }

    #[test]
    fn a_file_in_a_snapshot_shows_its_checksum() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("project");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("notes.txt"), "hello").unwrap();
        let snap = d.path().join("project.ncdu.json");
        crate::snapshot::write(&folder, &snap, &mut |_| {}).unwrap();
        let p = make(&req(&snap.join("notes.txt"), false));
        let want = format!("{:016x} (xxh3)", crate::snapshot::checksum(&folder.join("notes.txt")).unwrap());
        assert!(p.facts.contains(&("Checksum".into(), want)), "{:?}", p.facts);
    }

    #[test]
    #[cfg(unix)]
    fn a_tool_that_hangs_is_stopped() {
        let t = std::time::Instant::now();
        // (a short limit would need a parameter; sleep longer than the limit instead)
        let r = limited(Command::new("sh").args(["-c", "echo hi; sleep 30"]));
        assert!(r.is_err_and(|e| e.kind() == std::io::ErrorKind::TimedOut));
        assert!(t.elapsed() < TOOL_MAX + std::time::Duration::from_secs(2));
        let o = limited(Command::new("sh").args(["-c", "echo hi"])).unwrap();
        assert_eq!(o.stdout, b"hi\n");
    }

    #[test]
    fn small_pictures_fill_the_preview() {
        let shown = |w: u32, h: u32, max_px: (u32, u32), enlarge: u32| {
            let req = Request { max_px, enlarge, encode: Encode::No, ..req(Path::new("/x.png"), false) };
            let p = Preview { path: req.path.clone(), encoded: None, modified: None, facts: Vec::new(), body: Body::Image(DynamicImage::new_rgb8(w, h)), stats: None, page: 0, pages: None, line_map: None, seconds: None, hex: None, items: Vec::new(), json: None };
            match finish(&req, p).body {
                Body::Image(img) => (img.width(), img.height()),
                _ => panic!("a picture"),
            }
        };
        // a 512 px slice in a 1000 × 1400 px preview: as wide as the preview
        assert_eq!(shown(512, 512, (1000, 1400), 4), (1000, 1000));
        // a 300 × 100 strip: as wide as it fits, keeping its shape
        assert_eq!(shown(300, 100, (900, 900), 4), (900, 300));
        // an icon: at most four times its size
        assert_eq!(shown(16, 16, (1000, 1000), 4), (64, 64));
        // nearly fitting already, or switched off: as it is
        assert_eq!(shown(950, 950, (1000, 1000), 4), (950, 950));
        assert_eq!(shown(512, 512, (1000, 1400), 1), (512, 512));
        // a big one still made smaller
        assert_eq!(shown(4000, 2000, (1000, 1000), 4), (1000, 500));
        assert_eq!(shown(4000, 2000, (1000, 1000), 1), (1000, 500));
        // a 194 px slice: four times by default, eight when set, the whole room without a limit
        assert_eq!(shown(194, 194, (1600, 1400), 4), (776, 776));
        assert_eq!(shown(194, 194, (1600, 1400), 8), (1400, 1400));
        assert_eq!(shown(194, 194, (1600, 1400), 0), (1400, 1400));
        assert_eq!(shown(16, 16, (1000, 1000), 0), (1000, 1000));
    }

    #[test]
    #[cfg(unix)]
    fn previewers_come_first_and_fall_back() {
        use crate::previewers::{Output, Previewer};
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("data.txt");
        std::fs::write(&f, "plain text\n").unwrap();
        let pv = |cmd: &str| Previewer { name: "upper".into(), matches: vec!["*.txt".into()], command: vec!["sh".into(), "-c".into(), cmd.into(), "sh".into(), "{path}".into()], output: Output::Text };
        let text = |p: &Preview| match &p.body {
            Body::Text(l) => l.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>()).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        };
        // matching: its output, before the built-in text preview
        let r = Request { previewers: std::sync::Arc::new(vec![pv("tr a-z A-Z < \"$1\"")]), ..req(&f, false) };
        let p = make(&r);
        assert_eq!(text(&p), "PLAIN TEXT");
        assert!(p.facts.contains(&("Preview".into(), "via upper".into())));
        // failing: the built-in preview, and why it failed
        let r = Request { previewers: std::sync::Arc::new(vec![pv("echo broken >&2; exit 1")]), ..req(&f, false) };
        let p = make(&r);
        assert!(text(&p).contains("plain text"), "{}", text(&p));
        assert!(p.facts.contains(&("Previewer".into(), "upper: broken".into())), "{:?}", p.facts);
        // not matching: not run
        let other = d.path().join("data.md");
        std::fs::write(&other, "x").unwrap();
        let r = Request { previewers: std::sync::Arc::new(vec![pv("exit 1")]), ..req(&other, false) };
        assert!(!make(&r).facts.iter().any(|(k, _)| k == "Previewer"));
    }

    #[test]
    fn positions_read_short_with_their_place() {
        assert_eq!(gps_text(52.478283, 13.423633), "52.478° N, 13.424° E");
        assert_eq!(gps_text(-33.8688, -70.5), "33.869° S, 70.500° W");
        let berlin = crate::places::at(52.4783, 13.4236).expect("near Berlin");
        assert!(crate::places::format(&berlin, "city, region, country").starts_with("Berlin"));
    }

    #[test]
    fn jpeg_2000_files_and_codestreams() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata");
        for name in ["gradient.jp2", "gradient.j2k"] {
            assert_eq!(jpeg2000_size(&dir.join(name)), Some((64, 48)), "{name}");
            let img = decode_upright(&dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((img.width(), img.height()), (64, 48));
        }
        // wide: decoded at a reduced resolution, its size told from the header
        let wide = dir.join("wide.jp2");
        let img = decode_upright(&wide).unwrap();
        assert!(img.width() <= J2K_SIDE_MAX && img.width() >= J2K_SIDE_MAX / 2, "{}", img.width());
        let p = make(&req(&wide, false));
        assert!(p.facts.contains(&("Size".into(), "5000 × 40 px".into())), "{:?}", p.facts);
        // found by content, whatever the name; not a JPEG 2000: None
        let d = tempfile::tempdir().unwrap();
        std::fs::copy(dir.join("gradient.jp2"), d.path().join("scan.bin")).unwrap();
        assert_eq!(jpeg2000_size(&d.path().join("scan.bin")), Some((64, 48)));
        assert_eq!(jpeg2000_size_in(b"\x89PNG\r\n"), None);
    }

    #[test]
    fn dicom_files_show_a_frame() {
        let d = tempfile::tempdir().unwrap();
        // no extension, as scanners write them: found by content
        let f = d.path().join("IM0001");
        let frame: Vec<u16> = (0..12).collect();
        std::fs::write(&f, crate::dicom::sample(4, 3, &[frame.clone(), frame], 8, "MONOCHROME2")).unwrap();
        let mut r = req(&f, false);
        r.page = 1;
        let p = make(&r);
        assert!(matches!(p.body, Body::Image(_)), "{:?}", p.facts);
        assert_eq!(p.pages, Some(2), "frames turn as pages");
        assert!(p.facts.contains(&("Frame".into(), "2 / 2".into())), "{:?}", p.facts);
        // one that can't be read says so, and shows nothing
        let bad = d.path().join("broken.dcm");
        std::fs::write(&bad, b"nothing").unwrap();
        let p = make(&req(&bad, false));
        assert!(p.facts.iter().any(|(k, v)| k == "DICOM" && v.starts_with("can't decode")), "{:?}", p.facts);
    }

    #[test]
    fn html_reads_like_a_page() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("index.html");
        std::fs::write(&f, "<html><head><title>Home</title></head><body><h1>Welcome</h1><p>Hello <b>there</b>.</p></body></html>").unwrap();
        let p = make(&req(&f, false));
        let Body::Text(lines) = p.body else { panic!() };
        let text: Vec<String> = lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
        assert_eq!(text.iter().filter(|l| !l.is_empty()).cloned().collect::<Vec<_>>(), ["Welcome", "Hello there."], "no tags, no marks");
        assert!(p.facts.contains(&("Title".into(), "Home".into())), "{:?}", p.facts);
    }

    #[test]
    fn toml_is_highlighted() {
        let src = "# lazyfile\n[[previewers]]\nname = \"DICOM\" # a comment\nmatch = [\"*.dcm\", 'x']\nsize = 1_000\nok = true\nwhen = 2026-12-15\nt = { a = 1, b = \"c\" }\n";
        assert_eq!(find_syntax(Path::new("config.toml"), "").map(|s| s.name.as_str()), Some("TOML"));
        assert_eq!(find_syntax(Path::new("Cargo.lock"), "").map(|s| s.name.as_str()), Some("TOML"));
        let lines = highlight(Path::new("config.toml"), src, 100);
        assert_eq!(lines.len(), 8);
        // every line in more than one color: comment, section, key, string, number, …
        for (i, l) in lines.iter().enumerate().skip(1) {
            let colors: std::collections::HashSet<_> = l.spans.iter().filter(|s| !s.content.trim().is_empty()).map(|s| s.style.fg).collect();
            assert!(colors.len() > 1, "line {i}: {:?}", l.spans);
        }
        let text: String = lines.iter().flat_map(|l| l.spans.iter().map(|s| s.content.to_string())).collect::<Vec<_>>().join("");
        assert_eq!(text.replace('\n', ""), src.replace('\n', ""));
    }

    #[test]
    fn text_is_highlighted() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("main.rs");
        std::fs::write(&f, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
        let p = make(&req(&f, false));
        let Body::Text(lines) = p.body else { panic!() };
        assert_eq!(lines.len(), 3);
        assert!(lines[0].spans.len() > 1, "highlighted into several spans");
    }

    #[test]
    fn binary_detected() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("blob.dat");
        std::fs::write(&f, [0u8, 1, 2, 3, 255, 0]).unwrap();
        let p = make(&req(&f, false));
        assert!(p.facts.iter().any(|(_, v)| v == "binary"));
        // the bytes kept: a dump as wide as the pane allows
        assert_eq!(p.hex.as_deref(), Some(&[0u8, 1, 2, 3, 255, 0][..]));
        let bytes: Vec<u8> = (0..40).collect();
        let text = |l: &Line| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>();
        let rows = hexdump(&bytes, 16);
        assert_eq!(rows.len(), 3);
        assert!(text(&rows[1]).starts_with("0010  10 11 12"), "{:?}", text(&rows[1]));
        assert_eq!(text(&rows[0]).chars().count(), hexdump_width(16), "a full row fills its width");
        assert_eq!(hexdump(&bytes, 8).len(), 5);
        assert!(p.facts.iter().any(|(_, v)| v == "binary"));
    }

    #[test]
    fn folder_preview_has_no_directly_row() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("a.png"), "x").unwrap();
        std::fs::write(d.path().join("b.txt"), "xy").unwrap();
        let p = make(&req(d.path(), true));
        let get = |k: &str| p.facts.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.clone()).unwrap();
        assert!(p.facts.iter().all(|(k, _)| k != "Directly"), "the counts are in Total and the histograms");
        let _ = get;
    }

    #[test]
    fn image_decoded() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("pic.png");
        image::RgbImage::new(4, 3).save(&f).unwrap();
        let p = make(&req(&f, false));
        assert!(matches!(p.body, Body::Image(_)));
        assert!(p.encoded.as_ref().is_some_and(|b| b.starts_with(b"\x89PNG")));
        assert!(p.facts.iter().any(|(_, v)| v == "4 × 3 px"));
    }

    #[test]
    fn photos_go_as_jpeg_where_the_terminal_takes_it() {
        // noise: as PNG far bigger than as JPEG, like a photo
        let mut n = 1u32;
        let mut noise = || {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (n >> 24) as u8
        };
        let photo = image::RgbaImage::from_fn(400, 300, |_, _| image::Rgba([noise(), noise(), noise(), 255]));
        let mut clear = photo.clone();
        clear.get_pixel_mut(7, 7).0[3] = 100;
        let (photo, clear) = (DynamicImage::from(photo), DynamicImage::from(clear));
        let is_png = |b: Option<Vec<u8>>| b.unwrap().starts_with(b"\x89PNG");
        let jpeg = encode(&photo, Encode::PngOrJpeg, PNG_MAX).unwrap();
        assert!(jpeg.starts_with(&[0xff, 0xd8]));
        assert_eq!(image::load_from_memory(&jpeg).unwrap().width(), 400);
        assert!(is_png(encode(&photo, Encode::Png, PNG_MAX)), "only where the terminal takes it");
        assert!(is_png(encode(&clear, Encode::PngOrJpeg, PNG_MAX)), "transparency stays");
        assert!(is_png(encode(&DynamicImage::new_rgb8(1200, 800), Encode::PngOrJpeg, PNG_MAX)), "flat pictures stay exact");
        assert!(encode(&photo, Encode::No, PNG_MAX).is_none());
    }
}
