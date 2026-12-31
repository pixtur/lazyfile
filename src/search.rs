//! `/`: find files below the shown folder by name (fuzzy).
//!
//! A background thread lists everything below the folder, breadth first, and sends
//! the paths in batches; the UI matches the query against what has arrived so far.
use crate::media::What;
use crate::pause::Pause;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A path below the search's folder as text, parted by `/` on every system (patterns
/// and folder names typed in the search use `/`; Windows takes it as a separator too).
pub fn slashed(rel: &Path) -> String {
    let parts: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    parts.join("/")
}

/// A path below the root, whether it is a folder, its size and when it was modified
/// (milliseconds; 0: not known). Size and date for files only.
pub type Item = (String, bool, u64, i64);

/// What the matches are made of (for the sidebar).
#[derive(Default, Debug, Clone)]
pub struct Summary {
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    /// Extensions by number of files, most first: (extension, files, bytes). "" for none.
    pub exts: Vec<(String, usize, u64)>,
    /// Files by size, one bucket per factor of ten: < 100 B, < 1k, < 10k, … , ≥ 1G.
    pub sizes: [usize; SIZE_BUCKETS],
    /// The same, each bucket in four (see [`size_fine`]), for a finer histogram.
    pub fine: Vec<usize>,
    /// Files by the month they were modified in (see [`month_of`]), last those without a date.
    months: Vec<usize>,
    /// The same without the last, each month in four (see [`Summary::date_steps`]).
    weeks: Vec<usize>,
    /// Photos and videos by [`Group`] and row, and the lengths in four steps per row.
    media: [[usize; ROWS]; GROUPS],
    lengths: [[usize; FINE_STEPS]; UNKNOWN],
    /// What counts photos or videos that aren't read (see [`Summary::at_most`]).
    open_exts: HashSet<String>,
    open_sizes: [bool; SIZE_BUCKETS],
    open_months: Vec<bool>,
}

pub const SIZE_BUCKETS: usize = 9;
/// The lower bound of each size bucket.
pub const SIZE_LABELS: [&str; SIZE_BUCKETS] = ["0", "100", "1k", "10k", "100k", "1M", "10M", "100M", "1G"];

/// A size bucket's row: named by where it ends (from the row above up to that).
pub fn size_label(b: usize) -> String {
    match SIZE_LABELS.get(b + 1) {
        Some(end) => format!("<{end}"),
        None => format!("≥{}", SIZE_LABELS[b]),
    }
}

/// Steps per size bucket: quarters of its factor of ten, from its lower bound ×1, ×1.78,
/// ×3.16 and ×5.62 (the first bucket, 0–100 B, as if it started at 10). One braille
/// dot row each: a row of the histogram filled top to bottom.
pub const FINE_STEPS: usize = 4;
pub const SIZE_FINE: usize = SIZE_BUCKETS * FINE_STEPS;

/// The fine size step of `bytes` (bucket × 4 + step).
pub fn size_fine(bytes: u64) -> usize {
    let b = size_bucket(bytes);
    let lower = if b == 0 { 10 } else { 10u64.saturating_pow(b as u32 + 1) };
    let step = [178u64, 316, 562].iter().take_while(|&&k| bytes as u128 * 100 >= lower as u128 * k as u128).count();
    b * FINE_STEPS + step
}

/// The size bucket of `bytes`.
pub fn size_bucket(bytes: u64) -> usize {
    let mut b = 0;
    let mut limit = 100u64;
    while bytes >= limit && b + 1 < SIZE_BUCKETS {
        b += 1;
        limit = limit.saturating_mul(10);
    }
    b
}

/// The extension of a file name, lowercase; "" for none (also ".bashrc").
pub fn extension(name: &str) -> std::borrow::Cow<'_, str> {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => {
            let e = &name[i + 1..];
            if e.bytes().any(|c| c.is_ascii_uppercase()) { e.to_ascii_lowercase().into() } else { e.into() }
        }
        _ => "".into(),
    }
}

/// Months told apart by the date filter, from January 1970.
const MONTHS: usize = 230 * 12;

/// Days counted per month, so that a day's place is its month × this + the day.
pub const DAYS: usize = 31;

/// The month (since January 1970, local time) of a modification date in milliseconds, and
/// the day in it (from 0); None when it isn't known.
pub fn month_of(ms: i64) -> Option<(usize, usize)> {
    use chrono::TimeZone;
    static STARTS: std::sync::OnceLock<Vec<i64>> = std::sync::OnceLock::new();
    if ms <= 0 {
        return None;
    }
    // when each month starts here: looked up, a list of millions stays quick
    let starts = STARTS.get_or_init(|| {
        let start = |m: usize| {
            let (y, m) = (1970 + (m / 12) as i32, m as u32 % 12 + 1);
            let local = chrono::Local.with_ymd_and_hms(y, m, 1, 0, 0, 0).earliest().map(|t| t.timestamp_millis());
            // (a zone whose clocks skip that midnight)
            local.unwrap_or_else(|| chrono::Utc.with_ymd_and_hms(y, m, 1, 0, 0, 0).unwrap().timestamp_millis())
        };
        (0..MONTHS).map(start).collect()
    });
    let month = starts.partition_point(|&t| t <= ms).saturating_sub(1);
    // (after the clocks changed in it, up to an hour off: enough for a bar)
    let day = (ms - starts[month]).max(0) as usize / 86_400_000;
    Some((month, day.min(DAYS - 1)))
}

/// A row of the date filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum When {
    Year(usize),
    /// Since January 1970.
    Month(usize),
    /// No date known (a broken one).
    Unknown,
}

impl When {
    pub fn label(self) -> String {
        match self {
            When::Year(y) => y.to_string(),
            When::Month(m) => format!("{}-{:02}", 1970 + m / 12, m % 12 + 1),
            When::Unknown => "unknown".into(),
        }
    }
}

/// A row of the search summary: a filter to tick.
#[derive(Clone, Debug, PartialEq)]
pub enum Facet {
    Ext(String),
    Size(usize),
    Date(When),
    /// Of photos and videos: a row of a group.
    Media(Group, usize),
    /// Show every extension / only the most common.
    MoreExts,
    /// Start reading the photos and videos.
    ReadMedia,
}

/// What photos and videos are filtered by. Each has rows of its own, the last one
/// ([`UNKNOWN`]) for files that couldn't be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// How long a video or a sound file is.
    Length,
    Resolution,
    /// The sides' ratio, upright or not.
    Aspect,
    Shape,
}

const GROUPS: usize = Group::ALL.len();
const ROWS: usize = 9;
/// The row of files whose metadata couldn't be read.
pub const UNKNOWN: usize = ROWS - 1;
/// Where the rows of [`Group::Length`] begin, in seconds (the last: where its bar ends).
const LENGTHS: [f32; UNKNOWN + 1] = [0.0, 3.0, 10.0, 30.0, 60.0, 300.0, 1200.0, 3600.0, 10800.0];

impl Group {
    pub const ALL: [Group; 4] = [Group::Length, Group::Resolution, Group::Aspect, Group::Shape];

    pub fn title(self) -> &'static str {
        match self {
            Group::Length => "Length",
            Group::Resolution => "Resolution",
            Group::Aspect => "Aspect",
            Group::Shape => "Orientation",
        }
    }

    /// A row's label: a length by where it ends, as the sizes; a resolution by its name.
    pub fn label(self, row: usize) -> &'static str {
        let rows: &[&str] = match self {
            Group::Length => &["<3s", "<10s", "<30s", "<1m", "<5m", "<20m", "<1h", "≥1h"],
            Group::Resolution => &["<480p", "480p", "720p", "1080p", "4K", "20MP", "40MP"],
            Group::Aspect => &["1:1", "4:3", "3:2", "16:9", "wider", "other"],
            Group::Shape => &["landscape", "portrait", "square"],
        };
        rows.get(row).copied().unwrap_or("unknown")
    }

    /// Whether it is said of these at all (a photo has no length, sound no resolution).
    fn fits(self, what: What) -> bool {
        what != if self == Group::Length { What::Photo } else { What::Sound }
    }

    /// The row a file is in (None: this isn't said of it).
    fn row(self, k: &Known) -> Option<usize> {
        if !self.fits(k.what) {
            return None;
        }
        let m = k.info.as_ref()?;
        match self {
            Group::Length => Some(m.secs.map_or(UNKNOWN, |s| LENGTHS[1..UNKNOWN].iter().take_while(|&&b| s >= b).count())),
            Group::Resolution => Some(m.px.map_or(UNKNOWN, |(w, h)| {
                // by either side: a 1920×800 film is 1080p, upright ones as well
                let (long, short) = (w.max(h), w.min(h));
                match w as u64 * h as u64 {
                    40_000_000.. => 6,
                    20_000_000.. => 5,
                    _ if long >= 3840 || short >= 2160 => 4,
                    _ if long >= 1920 || short >= 1080 => 3,
                    _ if long >= 1280 || short >= 720 => 2,
                    _ if long >= 640 || short >= 480 => 1,
                    _ => 0,
                }
            })),
            Group::Aspect => Some(m.px.map_or(UNKNOWN, |(w, h)| {
                let ratio = w.max(h) as f32 / w.min(h).max(1) as f32;
                // (within 2%: 1366×768 is 16:9, too)
                let near = |r: f32| (ratio / r - 1.0).abs() <= 0.02;
                match [1.0, 4.0 / 3.0, 3.0 / 2.0, 16.0 / 9.0].into_iter().position(near) {
                    Some(row) => row,
                    None if ratio > 16.0 / 9.0 => 4,
                    None => 5,
                }
            })),
            Group::Shape => Some(m.px.map_or(UNKNOWN, |(w, h)| {
                // (square: within 2%)
                if w.abs_diff(h) as u64 * 50 <= w.max(h) as u64 { 2 } else { usize::from(h > w) }
            })),
        }
    }
}

/// The step of its row a length is in (see [`FINE_STEPS`]).
fn length_step(secs: f32, row: usize) -> usize {
    let (from, to) = (LENGTHS[row], LENGTHS[row + 1]);
    (((secs - from) / (to - from) * FINE_STEPS as f32) as usize).min(FINE_STEPS - 1)
}

/// A photo, video or sound file among the paths, and what is known of it (None: not read yet).
#[derive(Clone, Copy, Debug)]
pub struct Known {
    pub what: What,
    pub info: Option<crate::media::Media>,
}

/// By their index in the paths.
pub type Medias = HashMap<usize, Known>;

/// What is ticked in the summary. Within a group any of them, the groups all together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
    /// Extensions ("" for none).
    pub exts: BTreeSet<String>,
    /// Size buckets.
    pub sizes: BTreeSet<usize>,
    pub dates: BTreeSet<When>,
    pub media: BTreeSet<(Group, usize)>,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        self.exts.is_empty() && self.sizes.is_empty() && self.dates.is_empty() && self.media.is_empty()
    }

    /// Tick `f`, or untick it.
    pub fn toggle(&mut self, f: &Facet) {
        fn flip<T: Ord>(set: &mut BTreeSet<T>, v: T) {
            if !set.remove(&v) {
                set.insert(v);
            }
        }
        match f {
            Facet::Ext(e) => flip(&mut self.exts, e.clone()),
            Facet::Size(b) => flip(&mut self.sizes, *b),
            Facet::Date(w) => {
                // a year or some of its months, not both: the one ticked last counts
                match *w {
                    When::Year(y) => self.dates.retain(|d| !matches!(d, When::Month(m) if 1970 + m / 12 == y)),
                    When::Month(m) => {
                        self.dates.remove(&When::Year(1970 + m / 12));
                    }
                    When::Unknown => {}
                }
                flip(&mut self.dates, *w);
            }
            Facet::Media(g, row) => flip(&mut self.media, (*g, *row)),
            Facet::MoreExts | Facet::ReadMedia => {}
        }
    }

    pub fn has(&self, f: &Facet) -> bool {
        match f {
            Facet::Ext(e) => self.exts.contains(e),
            Facet::Size(b) => self.sizes.contains(b),
            Facet::Date(w) => self.dates.contains(w),
            Facet::Media(g, row) => self.media.contains(&(*g, *row)),
            Facet::MoreExts | Facet::ReadMedia => false,
        }
    }

    /// In words, a part per group: ".jpg .png", "1M–10M", "2024-03".
    pub fn labels(&self) -> Vec<String> {
        let size = |b: &usize| format!("{}–{}", SIZE_LABELS[*b], SIZE_LABELS.get(b + 1).unwrap_or(&""));
        let media = |g: Group| -> Vec<String> {
            let ticked = self.media.iter().filter(|m| m.0 == g).map(|m| m.1);
            let text = |row: usize| match g {
                _ if row == UNKNOWN => format!("{} unknown", g.title().to_lowercase()),
                // (from where the row above ends)
                Group::Length if row > 0 && row + 1 < UNKNOWN => format!("{}–{}", &g.label(row - 1)[1..], &g.label(row)[1..]),
                Group::Aspect if row == 4 => "wider than 16:9".to_string(),
                Group::Aspect if row == 5 => "other aspect".to_string(),
                _ => g.label(row).to_string(),
            };
            ticked.map(text).collect()
        };
        let groups: [Vec<String>; 7] = [
            self.exts.iter().map(|e| if e.is_empty() { "no extension".to_string() } else { format!(".{e}") }).collect(),
            self.sizes.iter().map(size).collect(),
            media(Group::Length),
            media(Group::Resolution),
            media(Group::Aspect),
            media(Group::Shape),
            self.dates.iter().map(|w| if *w == When::Unknown { "no date".into() } else { w.label() }).collect(),
        ];
        groups.into_iter().filter(|g| !g.is_empty()).map(|g| g.join(" ")).collect()
    }

    /// Which months pass (the last one: no date); None: all.
    fn months(&self) -> Option<Vec<bool>> {
        (!self.dates.is_empty()).then(|| {
            let mut ok = vec![false; MONTHS + 1];
            for d in &self.dates {
                match *d {
                    When::Year(y) => {
                        let from = (y - 1970) * 12;
                        ok[from..from + 12].fill(true);
                    }
                    When::Month(m) => ok[m] = true,
                    When::Unknown => ok[MONTHS] = true,
                }
            }
            ok
        })
    }
}

/// Extensions listed until "show more".
pub const EXTS_SHOWN: usize = 6;

impl Summary {
    /// The extension rows (indices into `exts`): the most common and what is ticked, or all.
    pub fn ext_rows(&self, ticked: &Filters, all: bool) -> Vec<usize> {
        (0..self.exts.len()).filter(|&k| all || k < EXTS_SHOWN || ticked.exts.contains(&self.exts[k].0)).collect()
    }

    /// The date rows, newest first: the years; the months of one that is ticked (or has
    /// a month ticked), and of the only one there is.
    pub fn date_rows(&self, ticked: &Filters) -> Vec<(When, usize)> {
        let count = |m: usize| self.months.get(m).copied().unwrap_or(0);
        let mut years: BTreeMap<usize, (usize, bool)> = BTreeMap::new();
        for m in (0..MONTHS).filter(|&m| count(m) > 0) {
            years.entry(1970 + m / 12).or_default().0 += count(m);
        }
        for d in &ticked.dates {
            match *d {
                When::Year(y) => years.entry(y).or_default().1 = true,
                When::Month(m) => years.entry(1970 + m / 12).or_default().1 = true,
                When::Unknown => {}
            }
        }
        let single = years.len() == 1;
        let mut out = Vec::new();
        for (&y, &(n, open)) in years.iter().rev() {
            out.push((When::Year(y), n));
            if open || single {
                let from = (y - 1970) * 12;
                out.extend((from..from + 12).rev().filter(|m| count(*m) > 0 || ticked.dates.contains(&When::Month(*m))).map(|m| (When::Month(m), count(m))));
            }
        }
        let unknown = count(MONTHS);
        if unknown > 0 || ticked.dates.contains(&When::Unknown) {
            out.push((When::Unknown, unknown));
        }
        out
    }

    /// A date row's files in four steps, newest first as the rows are: the quarters of a
    /// year, about the weeks of a month; without a date, evenly.
    pub fn date_steps(&self, w: When) -> [usize; FINE_STEPS] {
        let mut steps = match w {
            When::Year(y) => std::array::from_fn(|q| (0..3).map(|m| self.months.get((y - 1970) * 12 + q * 3 + m).copied().unwrap_or(0)).sum()),
            When::Month(m) => std::array::from_fn(|q| self.weeks.get(m * FINE_STEPS + q).copied().unwrap_or(0)),
            When::Unknown => [self.months.get(MONTHS).copied().unwrap_or(0).div_ceil(FINE_STEPS); FINE_STEPS],
        };
        steps.reverse();
        steps
    }

    /// A row's count is a limit: it has photos or videos that weren't read, as another
    /// filter leaves them out, and that may not pass what is ticked of length, resolution or
    /// orientation. Ticking the row reads them.
    pub fn at_most(&self, f: &Facet) -> bool {
        let month = |m: usize| self.open_months.get(m).copied().unwrap_or(false);
        match f {
            Facet::Ext(e) => self.open_exts.contains(e),
            Facet::Size(b) => self.open_sizes[*b],
            Facet::Date(When::Year(y)) => (0..12).any(|m| month((y - 1970) * 12 + m)),
            Facet::Date(When::Month(m)) => month(*m),
            Facet::Date(When::Unknown) => month(MONTHS),
            Facet::Media(..) | Facet::MoreExts | Facet::ReadMedia => false,
        }
    }

    /// A group's rows (which, how many files); none when it has nothing to say.
    pub fn media_rows(&self, g: Group, ticked: &Filters) -> Vec<(usize, usize)> {
        let counts = &self.media[g as usize];
        let listed = |row: &usize| counts[*row] > 0 || ticked.media.contains(&(g, *row));
        let mut rows: Vec<usize> = (0..UNKNOWN).filter(listed).collect();
        // (a scale: without gaps)
        if matches!(g, Group::Length | Group::Resolution) && let (Some(&a), Some(&b)) = (rows.first(), rows.last()) {
            rows = (a..=b).collect();
        }
        rows.extend(Some(UNKNOWN).filter(listed));
        rows.into_iter().map(|r| (r, counts[r])).collect()
    }

    /// The four thin bars of such a row.
    pub fn media_steps(&self, g: Group, row: usize) -> [usize; FINE_STEPS] {
        match g {
            Group::Length if row < UNKNOWN => self.lengths[row],
            Group::Length => [self.media[g as usize][row].div_ceil(FINE_STEPS); FINE_STEPS],
            _ => [self.media[g as usize][row]; FINE_STEPS],
        }
    }

    /// The size buckets listed: from the smallest to the biggest with files or a tick.
    pub fn size_rows(&self, ticked: &Filters) -> std::ops::Range<usize> {
        size_rows(&self.sizes, Some(ticked))
    }
}

/// See [`Summary::size_rows`].
pub fn size_rows(sizes: &[usize; SIZE_BUCKETS], ticked: Option<&Filters>) -> std::ops::Range<usize> {
    let listed = |b: &usize| sizes[*b] > 0 || ticked.is_some_and(|t| t.sizes.contains(b));
    let first = (0..SIZE_BUCKETS).find(listed).unwrap_or(0);
    first..(0..SIZE_BUCKETS).rev().find(listed).map_or(0, |b| b + 1)
}

/// Narrow `ranked` (indices into `paths`, best first) to what is ticked, and count what
/// they are made of. Like shop filters, each part of the summary counts as if its own
/// filter weren't set: the extensions within the ticked sizes and dates, the sizes within
/// the ticked extensions and dates, … Folders drop out while a filter is set.
pub fn facet(paths: &[Item], ranked: &[usize], ticked: &Filters, medias: &Medias) -> (Vec<usize>, Summary) {
    let mut sum = Summary { fine: vec![0; SIZE_FINE], months: vec![0; MONTHS + 1], weeks: vec![0; MONTHS * FINE_STEPS], open_months: vec![false; MONTHS + 1], ..Default::default() };
    let mut exts: HashMap<std::borrow::Cow<'_, str>, (usize, u64, bool)> = HashMap::new();
    let filtering = !ticked.is_empty();
    let months = ticked.months();
    let media_ticked = Group::ALL.map(|g| ticked.media.iter().any(|m| m.0 == g));
    let mut hits = if filtering { Vec::new() } else { ranked.to_vec() };
    for &i in ranked {
        let (p, is_dir, bytes, modified) = &paths[i];
        if *is_dir {
            if !filtering {
                sum.dirs += 1;
            }
            continue;
        }
        let name = p.rsplit('/').next().unwrap_or(p);
        let e = extension(name);
        let bucket = size_bucket(*bytes);
        let day = month_of(*modified);
        let month = day.map_or(MONTHS, |d| d.0);
        let known = medias.get(&i);
        // which row of each group it is in, and the groups it fails
        let rows = Group::ALL.map(|g| known.and_then(|k| g.row(k)));
        let ext_ok = ticked.exts.is_empty() || ticked.exts.contains(e.as_ref());
        let size_ok = ticked.sizes.is_empty() || ticked.sizes.contains(&bucket);
        let date_ok = months.as_ref().is_none_or(|m| m[month]);
        // not read, as another filter leaves it out: it may pass (a photo has no length)
        let open = !(ext_ok && size_ok && date_ok) && media_ticked.contains(&true) && known.is_some_and(|k| k.info.is_none() && Group::ALL.iter().all(|&g| !media_ticked[g as usize] || g.fits(k.what)));
        let media_ok: [bool; GROUPS] = std::array::from_fn(|g| open || !media_ticked[g] || rows[g].is_some_and(|r| ticked.media.contains(&(Group::ALL[g], r))));
        let failed = [ext_ok, size_ok, date_ok].iter().chain(&media_ok).filter(|ok| !**ok).count();
        // counted in a group when it is the only one that leaves it out, or none does
        let counts = |ok: bool| failed == 0 || (failed == 1 && !ok);
        if counts(ext_ok) {
            let c = exts.entry(e).or_default();
            c.0 += 1;
            c.1 += bytes;
            c.2 |= open;
        }
        if counts(size_ok) {
            sum.sizes[bucket] += 1;
            sum.open_sizes[bucket] |= open;
            sum.fine[size_fine(*bytes)] += 1;
        }
        if counts(date_ok) {
            sum.months[month] += 1;
            sum.open_months[month] |= open;
            if let Some((m, d)) = day {
                sum.weeks[m * FINE_STEPS + d * FINE_STEPS / DAYS] += 1;
            }
        }
        for g in (0..GROUPS).filter(|&g| counts(media_ok[g])) {
            let Some(row) = rows[g] else { continue };
            sum.media[g][row] += 1;
            if Group::ALL[g] == Group::Length && let Some(secs) = known.and_then(|k| k.info?.secs) {
                sum.lengths[row][length_step(secs, row)] += 1;
            }
        }
        if failed == 0 {
            sum.files += 1;
            sum.bytes += bytes;
            if filtering {
                hits.push(i);
            }
        }
    }
    // (a ticked one stays listed, to untick it)
    for e in &ticked.exts {
        exts.entry(e.as_str().into()).or_default();
    }
    sum.open_exts = exts.iter().filter(|e| e.1.2).map(|e| e.0.to_string()).collect();
    sum.exts = exts.into_iter().map(|(k, (n, b, _))| (k.into_owned(), n, b)).collect();
    sum.exts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    (hits, sum)
}

/// Count what `hits` are made of (no filters).
#[cfg(test)]
pub fn summarize(paths: &[Item], hits: &[usize]) -> Summary {
    facet(paths, hits, &Filters::default(), &Medias::new()).1
}

/// Folders never read (noise): by the drive index always, by the search unless the
/// config's `search_skip` says otherwise (this is its default).
pub(crate) const SKIP: [&str; 2] = [".git", "node_modules"];

pub struct Search {
    pub root: PathBuf,
    /// What makes the check of the index's paths wait, and for which drive.
    hold: Option<(Arc<Pause>, u64)>,
    pub input: crate::input::TextInput,
    /// Relative paths and whether they are folders.
    pub paths: Vec<Item>,
    pub done: bool,
    /// The listing stops after this many entries.
    pub max: usize,
    /// All matches of the query, best first (indices into paths).
    ranked: Vec<usize>,
    /// The matches shown: `ranked` narrowed by the filters. Only the rows on screen are
    /// drawn, and their matched characters are found when drawn.
    pub hits: Vec<usize>,
    /// What is ticked in the sidebar.
    pub ticked: Filters,
    /// The keys go to the sidebar's filters (Tab), and the row they are on.
    pub in_filters: bool,
    pub filter_at: Option<Facet>,
    /// Keep that row in view (until the wheel scrolls the sidebar), and its first line shown.
    pub filter_follow: bool,
    pub side_offset: usize,
    /// The last cursor step went up: the previews above are prepared next.
    pub going_up: bool,
    /// The photos and videos are read: since the filters were opened.
    pub media_on: bool,
    media: Medias,
    /// How many of them are still to be read, and which reading the answers belong to.
    pub media_left: usize,
    media_id: u64,
    media_asked_for: HashSet<usize>,
    /// The hits changed since they were asked for (and when that was); answers came since
    /// the hits were last filtered (when, and how long it took).
    media_stale: bool,
    media_asked: Option<Instant>,
    media_new: bool,
    media_shown: (Instant, Duration),
    /// How the hits are ordered (Shift+S); None: best match first.
    pub sort: Option<crate::listing::SortKey>,
    /// Modification times of hits the listing has none for (folders), read when sorting
    /// by date (by path index).
    mtimes: HashMap<usize, i64>,
    /// The sidebar lists every extension, not only the most common.
    pub all_exts: bool,
    /// First extension row shown while all are listed (the wheel scrolls them).
    pub ext_offset: usize,
    /// Matched character positions of the rows drawn so far.
    positions: HashMap<usize, Vec<u32>>,
    /// What the matches are made of.
    pub summary: Summary,
    pub cursor: usize,
    pub offset: usize,
    /// Scroll to keep the cursor in view; off after the mouse wheel scrolled.
    pub follow: bool,
    /// Identifies the listing, so batches of an older search are ignored.
    pub generation: u64,
    /// Set to stop this search's listing.
    stop: Arc<AtomicBool>,
    /// Fuzzy (m.*p.*3) instead of plain text matching.
    pub fuzzy: bool,
    /// The query is one regular expression (any case).
    pub regex: bool,
    /// Below the folder's own items, too (off: only what is right in it).
    pub subfolders: bool,
    /// The regex doesn't compile (shown in the title).
    pub bad_regex: bool,
    /// What hides hits, and how many each hides: (as shown, count, from the config).
    /// The config's `search_hide` first, then the words after `|` in the query.
    pub hidden: Vec<(String, usize, bool)>,
    /// The config's `search_hide` for this search: (as written, as a pattern here).
    pub standing: Vec<(String, String)>,
    /// The list of what's hidden is open (under the hits).
    pub hidden_open: bool,
    /// Names never read in this search (the config's `search_skip`).
    skip: Vec<String>,
    /// Which of them it came across (shown in the hidden row, without counts).
    skipped: Arc<std::sync::Mutex<Vec<String>>>,
    matched_query: Option<(String, usize, bool, bool)>,
    matched_at: Instant,
    /// A matching pass under way.
    matching: Option<Matching>,
    /// How long one slice of it may take.
    slice: Duration,
    /// Text to look for inside the files (Tab switches to it).
    pub grep: crate::input::TextInput,
    /// Typing goes into `grep` instead of the name query.
    pub in_grep: bool,
    /// Files whose content matches `grep_for`: path index → (line number, the line).
    pub grep_hits: HashMap<usize, (u32, String)>,
    /// What the content scan looks for, and over which name query (empty: none).
    grep_for: (String, String, usize),
    pub grep_done: bool,
    /// A new scan started: the old hits stay shown until its first batch.
    grep_stale: bool,
    /// Identifies the content scan, so batches of an older one are ignored.
    pub grep_gen: u64,
    grep_stop: Arc<AtomicBool>,
    /// Paths from the drive's index (shown at once), by path → their index in `paths`,
    /// until the listing has checked them; and which of them the listing found.
    seed: HashMap<String, usize>,
    seen: Vec<bool>,
    /// Entries the listing reported (to tell whether it stopped at the limit).
    walked: usize,
    /// Items gone to the trash since listed (by index): never shown again.
    gone: std::collections::HashSet<usize>,
}

/// How long one slice of matching may take (then keys and drawing get a turn).
const SLICE: Duration = Duration::from_millis(6);

/// A matching pass, done in slices.
struct Matching {
    /// The query, how many paths, fuzzy, regex.
    key: (String, usize, bool, bool),
    scorer: Scorer,
    /// What hides hits, with how many each hid, and how it's shown.
    hide: Vec<regex::Regex>,
    entries: Vec<(String, String, bool)>,
    counts: Vec<usize>,
    hits: Vec<Score>,
    /// The next path to look at.
    next: usize,
    same_query: bool,
}

/// A file whose content matches: path index, line number (1-based), the line.
pub type GrepHit = (usize, u32, String);

/// Files bigger than this aren't searched inside.
const GREP_MAX_BYTES: u64 = 32 * 1024 * 1024;

static GENERATION: AtomicU64 = AtomicU64::new(0);

impl Search {
    /// List below `root` in a worker. `seed`: what the drive's index knows there, shown
    /// at once and checked by the listing (gone ones leave when it's done).
    pub fn start(root: PathBuf, show_hidden: bool, max: usize, skip: &[String], seed: Vec<Item>, pause: Arc<Pause>, out: impl Fn(u64, Vec<Item>, bool) + Send + 'static) -> Search {
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        let stop = Arc::new(AtomicBool::new(false));
        let skip: Vec<String> = skip.iter().map(|w| w.trim_end_matches('/').to_string()).filter(|w| !w.is_empty()).collect();
        let skipped = Arc::new(std::sync::Mutex::new(Vec::new()));
        // the index never has .git and node_modules, but may have what's skipped here
        let seed: Vec<Item> = seed.into_iter().filter(|it| !it.0.split('/').any(|n| skip.iter().any(|w| w == n))).collect();
        let (r, st, sk, sd) = (root.clone(), stop.clone(), skip.clone(), skipped.clone());
        // with the index's paths shown, checking them can wait while files there go to the
        // trash; without, the listing is all there is to show and goes on
        let hold = if seed.is_empty() { None } else { std::fs::metadata(&root).ok().map(|m| (pause, crate::pause::dev_of(&m))) };
        let held = hold.clone();
        std::thread::Builder::new().name("search".into()).spawn(move || walk(&r, show_hidden, max, &sk, &sd, generation, &st, held, out)).expect("spawn search");
        Search {
            root,
            hold,
            input: Default::default(),
            seen: vec![false; seed.len()],
            seed: seed.iter().enumerate().map(|(i, it)| (it.0.clone(), i)).collect(),
            walked: 0,
            gone: Default::default(),
            paths: seed,
            done: false,
            max,
            ranked: Vec::new(),
            hits: Vec::new(),
            ticked: Default::default(),
            in_filters: false,
            filter_at: None,
            filter_follow: false,
            side_offset: 0,
            going_up: false,
            media_on: false,
            media: Medias::new(),
            media_left: 0,
            media_id: 0,
            media_asked_for: HashSet::new(),
            media_stale: true,
            media_asked: None,
            media_new: false,
            media_shown: (Instant::now(), Duration::ZERO),
            sort: None,
            mtimes: Default::default(),
            all_exts: false,
            ext_offset: 0,
            positions: HashMap::new(),
            summary: Summary::default(),
            cursor: 0,
            offset: 0,
            follow: true,
            generation,
            stop,
            fuzzy: false,
            regex: false,
            subfolders: true,
            bad_regex: false,
            hidden: Vec::new(),
            standing: Vec::new(),
            skip,
            skipped,
            hidden_open: false,
            matched_query: None,
            matched_at: Instant::now(),
            matching: None,
            slice: if cfg!(test) { Duration::MAX } else { SLICE },
            grep: Default::default(),
            in_grep: false,
            grep_hits: HashMap::new(),
            grep_for: Default::default(),
            grep_done: true,
            grep_stale: false,
            grep_gen: 0,
            grep_stop: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The text being typed: the name query or the content query.
    pub fn typing(&mut self) -> &mut crate::input::TextInput {
        if self.in_grep { &mut self.grep } else { &mut self.input }
    }

    /// Content search wanted: something typed in its field.
    pub fn grepping(&self) -> bool {
        !self.grep.text().is_empty()
    }

    /// Start (or restart) the content scan when its text, the name query or the listing
    /// changed. The scan covers the files the name query matches.
    pub fn update_grep(&mut self, out: impl Fn(u64, Vec<GrepHit>, bool) + Send + 'static) {
        let want = (self.grep.text(), self.input.text(), if self.done { self.paths.len() } else { 0 });
        // (still matching: which files is known once that's done)
        if want == self.grep_for || self.matching.is_some() {
            return;
        }
        self.grep_stop.store(true, Ordering::Relaxed);
        self.grep_for = want.clone();
        self.positions.clear();
        if want.0.is_empty() {
            self.grep_hits.clear();
            self.grep_done = true;
            self.apply_filters();
            return;
        }
        // the old hits stay until the new scan reports (no blank list while typing)
        self.grep_stale = true;
        self.grep_gen = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        self.grep_stop = Arc::new(AtomicBool::new(false));
        self.grep_done = false;
        let files: Vec<(usize, PathBuf)> = self.ranked.iter().filter(|&&i| !self.paths[i].1).map(|&i| (i, self.root.join(&self.paths[i].0))).collect();
        let (g, stop, text) = (self.grep_gen, self.grep_stop.clone(), want.0);
        std::thread::Builder::new().name("grep".into()).spawn(move || grep_files(files, &text, g, &stop, out)).expect("spawn grep");
    }

    /// Batches of the content scan.
    pub fn add_grep(&mut self, batch: Vec<GrepHit>, done: bool) {
        if self.grep_stale {
            self.grep_stale = false;
            self.grep_hits.clear();
        }
        for (i, line, text) in batch {
            self.grep_hits.insert(i, (line, text));
        }
        self.grep_done = done;
        self.apply_filters();
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.grep_stop.store(true, Ordering::Relaxed);
    }

    pub fn add(&mut self, batch: Vec<Item>, done: bool) {
        self.walked += batch.len();
        if self.seed.is_empty() {
            self.paths.extend(batch);
        } else {
            for it in batch {
                match self.seed.get(&it.0) {
                    Some(&i) => {
                        self.seen[i] = true;
                        self.paths[i] = it;
                    }
                    None => self.paths.push(it),
                }
            }
        }
        self.done = done;
        if done && !self.seed.is_empty() {
            self.checked();
        }
    }

    /// Still showing paths from the index the listing hasn't confirmed yet.
    pub fn checking(&self) -> bool {
        !self.seed.is_empty()
    }

    /// The check waits: an operation has the drive.
    pub fn paused(&self) -> bool {
        self.checking() && self.hold.as_ref().is_some_and(|(p, dev)| p.is_held(*dev))
    }

    /// The listing is done: paths from the index it didn't find are gone (unless it
    /// stopped at the limit, when they may just not have been reached).
    fn checked(&mut self) {
        let seen = std::mem::take(&mut self.seen);
        self.seed.clear();
        if self.walked >= self.max || seen.iter().all(|s| *s) {
            self.matched_query = None;
            return self.refresh();
        }
        let paths = std::mem::take(&mut self.paths);
        self.paths = paths.into_iter().enumerate().filter(|(i, _)| seen.get(*i).is_none_or(|s| *s)).map(|(_, it)| it).collect();
        // indices changed: everything keyed by them starts over
        self.ranked.clear();
        self.hits.clear();
        self.positions.clear();
        self.mtimes.clear();
        self.media.clear();
        self.media_id = 0;
        self.grep_hits.clear();
        self.grep_for = Default::default();
        self.matched_query = None;
        self.refresh();
    }

    /// The listing stopped at the limit: there may be more below.
    pub fn capped(&self) -> bool {
        self.done && self.paths.len() >= self.max
    }

    /// Items were renamed (old path → new path, folders included): follow them.
    pub fn renamed(&mut self, pairs: &[(PathBuf, PathBuf)]) {
        if pairs.is_empty() {
            return;
        }
        let to: HashMap<&Path, &Path> = pairs.iter().map(|(a, b)| (a.as_path(), b.as_path())).collect();
        let mut any = false;
        for item in &mut self.paths {
            let full = self.root.join(&item.0);
            if let Some((a, b)) = full.ancestors().find_map(|a| to.get(a).map(|b| (a, *b)))
                && let Ok(rest) = full.strip_prefix(a)
                // (`join` with nothing would end it in a slash)
                && let Ok(rel) = if rest.as_os_str().is_empty() { b.to_path_buf() } else { b.join(rest) }.strip_prefix(&self.root)
            {
                item.0 = slashed(rel);
                any = true;
            }
        }
        if !any {
            return;
        }
        // the cursor stays on its file, at the same height
        let on = self.hits.get(self.cursor).copied();
        let up = self.cursor.saturating_sub(self.offset);
        self.positions.clear();
        self.matched_query = None;
        self.refresh();
        if let Some(at) = on.and_then(|i| self.hits.iter().position(|&h| h == i)) {
            self.cursor = at;
            self.offset = at.saturating_sub(up);
        }
    }

    /// An operation finished: rows gone to the trash whose item is back (undone), or never
    /// went, show again. `back`: what may be there (only that is looked up on the disk).
    pub fn unremoved(&mut self, back: &HashSet<&Path>) {
        if back.is_empty() || self.gone.is_empty() {
            return;
        }
        let before = self.gone.len();
        let (root, paths) = (&self.root, &self.paths);
        self.gone.retain(|&i| {
            paths.get(i).is_some_and(|p| {
                let full = root.join(&p.0);
                !(full.ancestors().any(|a| back.contains(a)) && crate::ops::exists(&full))
            })
        });
        if self.gone.len() != before {
            self.filter_in_place();
        }
    }

    /// `by` rows down (or up).
    pub fn move_cursor(&mut self, by: isize) {
        self.going_up = by < 0;
        self.cursor = self.cursor.saturating_add_signed(by).min(self.hits.len().saturating_sub(1));
    }

    /// [`Self::apply_filters`] after rows went or came back: on the same file as before. When
    /// it went, on the next one left (else the one before), as in the list. At the
    /// same height on screen.
    fn filter_in_place(&mut self) {
        let was = self.cursor.min(self.hits.len());
        let left = |i: &&usize| !self.gone.contains(i);
        let on = self.hits[was..].iter().find(left).or_else(|| self.hits[..was].iter().rev().find(left)).copied();
        self.apply_filters();
        if let Some(at) = on.and_then(|i| self.hits.iter().position(|&h| h == i)) {
            self.offset = (self.offset + at).saturating_sub(was);
            self.cursor = at;
        }
    }

    /// Items went to the trash (folders: with all inside): their rows go at once.
    pub fn removed(&mut self, gone: &[PathBuf]) {
        let gone: HashSet<&Path> = gone.iter().map(PathBuf::as_path).collect();
        for (i, item) in self.paths.iter().enumerate() {
            let full = self.root.join(&item.0);
            if full.ancestors().any(|a| gone.contains(a)) {
                self.gone.insert(i);
            }
        }
        self.filter_in_place();
    }

    /// Only the folder's own items, or those of its subfolders too: matched again, and the
    /// contents looked through again.
    pub fn toggle_subfolders(&mut self) {
        self.subfolders = !self.subfolders;
        (self.matching, self.matched_query) = (None, None);
        self.refresh();
    }

    /// Match the query again if it or the paths changed. While the listing grows, at
    /// most every 300 ms (matching millions of paths takes a moment).
    pub fn refresh(&mut self) {
        let q = self.input.text();
        let key = (q.clone(), self.paths.len(), self.fuzzy, self.regex);
        // a pass under way for this query goes on (over what the listing added, too)
        if let Some(m) = &mut self.matching {
            if (&m.key.0, m.key.2, m.key.3) == (&q, self.fuzzy, self.regex) && self.paths.len() >= m.key.1 {
                m.key.1 = self.paths.len();
                return self.work();
            }
            self.matching = None;
        }
        if self.matched_query.as_ref() == Some(&key) {
            return;
        }
        let same_query = self.matched_query.as_ref().is_some_and(|(old, _, f, r)| *old == q && *f == self.fuzzy && *r == self.regex);
        if same_query && !self.done && self.matched_at.elapsed() < Duration::from_millis(300) {
            return;
        }
        self.matched_query = Some(key.clone());
        self.matched_at = Instant::now();
        self.bad_regex = false;
        // after `|`: what to hide (not in regex mode, where `|` means "or")
        let (q, hide) = if self.regex { (q.as_str(), Vec::new()) } else { split_query(&q) };
        let scorer = if self.fuzzy {
            Scorer::fuzzy(q)
        } else {
            match patterns(q, self.regex) {
                Some(Ok(res)) => Scorer::Patterns(res),
                Some(Err(_)) => {
                    self.bad_regex = true;
                    self.ranked = Vec::new();
                    self.positions.clear();
                    self.hidden.clear();
                    self.apply_filters();
                    return;
                }
                None => Scorer::text(q),
            }
        };
        // the config's first (not in regex mode either: its hits stay as typed)
        let mut entries: Vec<(String, String, bool)> = if self.regex { Vec::new() } else { self.standing.iter().map(|(w, p)| (w.clone(), p.clone(), true)).collect() };
        entries.extend(hide.iter().map(|w| (w.to_string(), w.to_string(), false)));
        let hide: Vec<regex::Regex> = entries.iter().map(|(_, p, standing)| regex::RegexBuilder::new(&if *standing { exclude_regex(p) } else { typed_exclude_regex(p) }).case_insensitive(true).build().expect("escaped")).collect();
        let counts = vec![0; hide.len()];
        self.matching = Some(Matching { key, scorer, hide, entries, counts, hits: Vec::new(), next: 0, same_query });
        self.work();
    }

    /// Matching is under way (the hits shown are the last query's until it's done).
    pub fn matching(&self) -> bool {
        self.matching.is_some()
    }

    /// The next slice of the pass, a few milliseconds: keys aren't held up by a big
    /// list. Done: the hits are the new ones.
    fn work(&mut self) {
        let Some(m) = &mut self.matching else { return };
        let budget = self.slice;
        let t = Instant::now();
        while m.next < self.paths.len() {
            let end = (m.next + 4096).min(self.paths.len());
            for (i, it) in self.paths.iter().enumerate().take(end).skip(m.next) {
                if !self.subfolders && it.0.contains('/') {
                    continue;
                }
                let Some(sc) = m.scorer.score(i, it) else { continue };
                if !m.hide.is_empty() {
                    let s = subject(&it.0, it.1);
                    if let Some(k) = m.hide.iter().position(|r| r.is_match(&s)) {
                        m.counts[k] += 1;
                        continue;
                    }
                }
                m.hits.push(sc);
            }
            m.next = end;
            if t.elapsed() > budget {
                return;
            }
        }
        let Some(mut m) = self.matching.take() else { return };
        if !matches!(m.scorer, Scorer::All) {
            m.hits.sort_unstable();
        }
        self.media_stale = true;
        self.ranked = m.hits.into_iter().map(|h| h.3 as usize).collect();
        self.matched_query = Some(m.key);
        self.positions.clear();
        self.hidden = m.entries.into_iter().zip(m.counts).map(|((w, _, standing), n)| (w, n, standing)).collect();
        self.apply_filters();
        if !m.same_query {
            // (other files, by another way of matching too: looked into again)
            self.grep_for = Default::default();
            self.cursor = 0;
            self.offset = 0;
        }
    }

    fn apply_filters(&mut self) {
        // with a content query: only files whose content matched
        let base: Vec<usize> = self.ranked.iter().copied().filter(|i| !self.gone.contains(i) && (!self.grepping() || self.grep_hits.contains_key(i))).collect();
        (self.hits, self.summary) = facet(&self.paths, &base, &self.ticked, &self.media);
        self.sort_hits();
        self.cursor = self.cursor.min(self.hits.len().saturating_sub(1));
    }

    /// Read the photos and videos among the hits from now on.
    pub fn read_media(&mut self) {
        self.media_stale |= !self.media_on;
        self.media_on = true;
    }

    /// The photos and videos to read now, when that changed: those of the name
    /// query's hits that aren't known and that the other filters leave (the others can't
    /// pass, whatever they are), with the number their answers are to come with.
    pub fn media_to_read(&mut self) -> Option<(u64, Vec<crate::media::Job>)> {
        // (while the listing grows: not for every batch)
        let soon = !self.done && self.media_asked.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        if !self.media_on || !self.media_stale || self.matching.is_some() || soon {
            return None;
        }
        self.media_stale = false;
        self.media_asked = Some(Instant::now());
        if self.media_id == 0 {
            self.media_id = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        }
        let t = &self.ticked;
        let months = t.months();
        let mut jobs = Vec::new();
        for &i in &self.ranked {
            let (p, is_dir, size, modified) = &self.paths[i];
            if *is_dir {
                continue;
            }
            let name = p.rsplit('/').next().unwrap_or(p);
            let known = match self.media.get(&i) {
                Some(k) => *k,
                None => {
                    let Some(what) = crate::media::what(name) else { continue };
                    let k = Known { what, info: None };
                    self.media.insert(i, k);
                    k
                }
            };
            let fits = t.media.iter().all(|m| m.0.fits(known.what))
                && (t.exts.is_empty() || t.exts.contains(extension(name).as_ref()))
                && (t.sizes.is_empty() || t.sizes.contains(&size_bucket(*size)))
                && months.as_ref().is_none_or(|m| m[month_of(*modified).map_or(MONTHS, |d| d.0)]);
            if known.info.is_none() && fits {
                jobs.push(crate::media::Job { n: i, path: self.root.join(p), size: *size, modified: *modified });
            }
        }
        self.media_asked_for = jobs.iter().map(|j| j.n).collect();
        self.media_left = jobs.len();
        Some((self.media_id, jobs))
    }

    /// Answers of the reading `id`.
    pub fn add_media(&mut self, id: u64, batch: Vec<(usize, crate::media::Media)>) {
        if id != self.media_id {
            return;
        }
        for (i, m) in batch {
            if let Some(k) = self.media.get_mut(&i) {
                self.media_asked_for.remove(&i);
                k.info = Some(m);
                self.media_new = true;
            }
        }
        self.media_left = self.media_asked_for.len();
    }

    /// Count what came in, now and then (a long list takes a moment). The focused hit
    /// stays focused, unless it is still the first.
    pub fn show_media(&mut self) {
        let (at, took) = self.media_shown;
        if !self.media_new || (self.media_left > 0 && at.elapsed() < (took * 5).max(Duration::from_millis(250))) {
            return;
        }
        self.media_new = false;
        let t = Instant::now();
        let on = self.hits.get(self.cursor).copied().filter(|_| self.cursor > 0);
        self.apply_filters();
        if let Some(k) = on.and_then(|i| self.hits.iter().position(|&h| h == i)) {
            self.cursor = k;
        }
        self.media_shown = (Instant::now(), t.elapsed());
    }

    /// There are photos, videos or sound files among the hits.
    pub fn has_media(&self) -> bool {
        self.summary.exts.iter().any(|e| crate::media::what(&format!("x.{}", e.0)).is_some())
    }

    /// Shift+S: best match → name → date → size → extension → best match.
    pub fn next_sort(&mut self) {
        use crate::listing::SortKey;
        self.sort = match self.sort {
            None => Some(SortKey::Name),
            Some(SortKey::Extension) => None,
            Some(k) => Some(k.next()),
        };
        self.apply_filters();
        self.cursor = 0;
        self.offset = 0;
    }

    pub fn sort_label(&self) -> &'static str {
        self.sort.map_or("best match", |k| k.label())
    }

    fn sort_hits(&mut self) {
        use crate::listing::SortKey;
        let Some(key) = self.sort else { return };
        let paths = &self.paths;
        let name = |i: usize| {
            let p = &paths[i].0;
            p[p.rfind('/').map_or(0, |x| x + 1)..].to_lowercase()
        };
        match key {
            SortKey::Name => self.hits.sort_by_cached_key(|&i| (name(i), paths[i].0.clone())),
            SortKey::Size => self.hits.sort_by_key(|&i| (std::cmp::Reverse(paths[i].2), paths[i].0.clone())),
            SortKey::Extension => self.hits.sort_by_cached_key(|&i| {
                let n = name(i);
                let ext = n.rfind('.').filter(|&d| d > 0).map(|d| n[d + 1..].to_string()).unwrap_or_default();
                (ext, n)
            }),
            SortKey::Modified => {
                // read once per hit, newest first
                for &i in &self.hits {
                    if paths[i].3 == 0
                        && !self.mtimes.contains_key(&i)
                        && let Ok(t) = std::fs::symlink_metadata(self.root.join(&paths[i].0)).and_then(|m| m.modified())
                    {
                        self.mtimes.insert(i, crate::sizes::millis(Some(t)));
                    }
                }
                let m = &self.mtimes;
                self.hits.sort_by_key(|i| std::cmp::Reverse(if paths[*i].3 != 0 { Some(paths[*i].3) } else { m.get(i).copied() }));
            }
        }
    }

    /// Apply changed filters.
    pub fn refresh_filters(&mut self) {
        self.media_stale = true;
        self.apply_filters();
        self.cursor = 0;
        self.offset = 0;
    }

    /// Tick a filter, or untick it (Facet::MoreExts: list every extension, or not).
    pub fn tick(&mut self, f: &Facet) {
        if *f == Facet::ReadMedia {
            return self.read_media();
        }
        if *f == Facet::MoreExts {
            self.all_exts = !self.all_exts;
            self.ext_offset = 0;
            return;
        }
        self.ticked.toggle(f);
        self.refresh_filters();
    }

    /// The rows of the sidebar's filters, top to bottom.
    pub fn filter_rows(&self) -> Vec<Facet> {
        let sum = &self.summary;
        let exts = sum.ext_rows(&self.ticked, self.all_exts);
        let more = self.all_exts || exts.len() < sum.exts.len();
        let mut out: Vec<Facet> = exts.into_iter().map(|k| Facet::Ext(sum.exts[k].0.clone())).collect();
        out.extend(more.then_some(Facet::MoreExts));
        out.extend(sum.size_rows(&self.ticked).map(Facet::Size));
        for g in Group::ALL {
            out.extend(sum.media_rows(g, &self.ticked).into_iter().map(|(row, _)| Facet::Media(g, row)));
        }
        out.extend(sum.date_rows(&self.ticked).into_iter().map(|(w, _)| Facet::Date(w)));
        out
    }

    /// Move `by` rows in the filters. A row that went (a month whose year closed) counts
    /// as its year, any other as the first.
    pub fn move_filter(&mut self, by: isize) {
        let rows = self.filter_rows();
        let find = |f: &Facet| rows.iter().position(|r| r == f);
        let at = self.filter_at.as_ref().and_then(|f| {
            find(f).or_else(|| match f {
                Facet::Date(When::Month(m)) => find(&Facet::Date(When::Year(1970 + m / 12))),
                _ => None,
            })
        });
        let to = at.unwrap_or(0).saturating_add_signed(by).min(rows.len().saturating_sub(1));
        self.filter_at = rows.into_iter().nth(to);
        self.filter_follow = true;
    }

    /// Tab: the name, the text inside files, the filters, and round again.
    pub fn next_field(&mut self, back: bool) {
        (self.in_grep, self.in_filters) = match (self.in_grep, self.in_filters, back) {
            (_, true, false) | (true, _, true) => (false, false),
            (true, _, false) | (false, false, true) => (false, true),
            (_, true, true) | (false, false, false) => (true, false),
        };
        if self.in_filters {
            self.focus_filters();
        }
    }

    /// The keys go to the filters.
    pub fn focus_filters(&mut self) {
        (self.in_grep, self.in_filters) = (false, true);
        self.read_media();
        self.move_filter(0);
    }

    /// The config's `search_hide` for this search (see [`standing_pattern`]).
    pub fn set_standing(&mut self, list: &[String], home: Option<&Path>) {
        self.standing = list.iter().filter_map(|w| standing_pattern(w, &self.root, home).map(|p| (w.clone(), p))).collect();
        self.matched_query = None;
        self.refresh();
    }

    /// The names of `search_skip` this search came across (never read), in the config's
    /// order.
    pub fn skipped(&self) -> Vec<String> {
        let seen = self.skipped.lock().expect("not poisoned");
        self.skip.iter().filter(|w| seen.contains(w)).cloned().collect()
    }

    /// The names never read (to list again with the same).
    pub fn skip(&self) -> &[String] {
        &self.skip
    }

    /// How many hits are hidden in all.
    pub fn hidden_total(&self) -> usize {
        self.hidden.iter().map(|h| h.1).sum()
    }

    /// Shows again what the `k`-th word after `|` hid: the word leaves the query (and
    /// the `|` with the last one).
    pub fn unhide(&mut self, k: usize) {
        // one of the config's: shown for this search only
        if k < self.standing.len() {
            self.standing.remove(k);
            self.matched_query = None;
            self.refresh();
            return;
        }
        let k = k - self.standing.len();
        let text = self.input.text();
        let (inc, hide) = split_query(&text);
        let rest: Vec<&str> = hide.iter().enumerate().filter(|(i, _)| *i != k).map(|(_, w)| *w).collect();
        let q = if rest.is_empty() { inc.trim_end().to_string() } else { format!("{} | {}", inc.trim_end(), rest.join(" ")).trim_start().to_string() };
        self.input.set(&q);
        self.refresh();
    }

    pub fn focused(&self) -> Option<PathBuf> {
        self.path_at(self.cursor)
    }

    /// The path of the hit in row `row`.
    pub fn path_at(&self, row: usize) -> Option<PathBuf> {
        self.hits.get(row).map(|i| self.root.join(&self.paths[*i].0))
    }

    /// The matched character positions in path `i` (for underlining).
    pub fn positions(&mut self, i: usize) -> &[u32] {
        let q = self.input.text();
        let (fuzzy, regex) = (self.fuzzy, self.regex);
        let (path, is_dir) = (&self.paths[i].0, self.paths[i].1);
        let q = if regex { q } else { split_query(&q).0.to_string() };
        self.positions.entry(i).or_insert_with(|| {
            if fuzzy {
                return fuzzy_positions(path, &q);
            }
            match patterns(&q, regex) {
                Some(Ok(res)) => pattern_positions(&subject(path, is_dir), &res),
                Some(Err(_)) => Vec::new(),
                None => text_positions(path, &q),
            }
        })
    }
}

/// Where `w` (lowercase ASCII) occurs last in `hay`, ignoring ASCII case.
fn rfind_ascii(hay: &[u8], w: &[u8]) -> Option<usize> {
    if w.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - w.len()).rev().find(|&s| hay[s..s + w.len()].eq_ignore_ascii_case(w))
}

/// Where each word occurs last in the path (char positions), or None if one is missing.
fn text_match(lower: &[char], words: &[Vec<char>]) -> Option<Vec<usize>> {
    words
        .iter()
        .map(|w| {
            if w.len() > lower.len() {
                return None;
            }
            (0..=lower.len() - w.len()).rev().find(|&s| lower[s..s + w.len()] == w[..])
        })
        .collect()
}

fn lower_chars(s: &str) -> Vec<char> {
    s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

/// Plain text: every word of the query appears in the path (any case). Hits in the
/// file name come first, then shallower and shorter paths. All matches, best first.
/// How well a path matches, as a key that sorts best first: (fewer words in the name
/// last, depth, length, index).
type Score = (u32, u32, u32, u32);

/// A query made ready for scoring paths one by one (so a big list can be gone through
/// in slices).
pub enum Scorer {
    All,
    Text { words: Vec<String>, ascii: bool, wchars: Vec<Vec<char>> },
    Patterns(Vec<regex::Regex>),
    Fuzzy { m: Box<Matcher>, pat: Pattern, buf: Vec<char> },
}

impl Scorer {
    pub fn text(query: &str) -> Scorer {
        let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
        if words.is_empty() {
            return Scorer::All;
        }
        let ascii = words.iter().all(|w| w.is_ascii());
        let wchars = words.iter().map(|w| w.chars().collect()).collect();
        Scorer::Text { words, ascii, wchars }
    }

    pub fn fuzzy(query: &str) -> Scorer {
        if query.trim().is_empty() {
            return Scorer::All;
        }
        let mut cfg = Config::DEFAULT;
        cfg.set_match_paths();
        Scorer::Fuzzy { m: Box::new(Matcher::new(cfg)), pat: Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart), buf: Vec::new() }
    }

    pub fn score(&mut self, i: usize, item: &Item) -> Option<Score> {
        let (p, is_dir, ..) = item;
        match self {
            Scorer::All => Some((0, 0, 0, i as u32)),
            Scorer::Text { words, ascii, wchars } => text_score(p, words, *ascii, wchars).map(|in_name| {
                let depth = p.bytes().filter(|&c| c == b'/').count() as u32;
                (u32::MAX - in_name, depth, p.len() as u32, i as u32)
            }),
            Scorer::Patterns(res) => {
                let name_start = p.rfind('/').map_or(0, |x| x + 1);
                let s = subject(p, *is_dir);
                let mut in_name = 0;
                for re in res.iter() {
                    // the last match counts (the file name is at the end)
                    in_name += u32::from(match_start(re, &s)? >= name_start);
                }
                let depth = p.bytes().filter(|&c| c == b'/').count() as u32;
                Some((u32::MAX - in_name, depth, p.len() as u32, i as u32))
            }
            // best score first; shorter paths win ties
            Scorer::Fuzzy { m, pat, buf } => pat.score(Utf32Str::new(p, buf), m).map(|sc| (u32::MAX - sc, p.len() as u32, 0, i as u32)),
        }
    }
}

/// Every path scored and sorted best first.
#[cfg(test)]
fn rank_all(paths: &[Item], mut sc: Scorer) -> Vec<usize> {
    if matches!(sc, Scorer::All) {
        return (0..paths.len()).collect();
    }
    let mut hits: Vec<Score> = paths.iter().enumerate().filter_map(|(i, it)| sc.score(i, it)).collect();
    hits.sort_unstable();
    hits.into_iter().map(|h| h.3 as usize).collect()
}

#[cfg(test)]
pub fn rank_text(paths: &[Item], query: &str) -> Vec<usize> {
    rank_all(paths, Scorer::text(query))
}

/// How many of the words are in the file name; None when one is missing.
fn text_score(p: &str, words: &[String], ascii: bool, wchars: &[Vec<char>]) -> Option<u32> {
    {
        let in_name = if ascii {
            // fast path: bytes, no allocation
            let b = p.as_bytes();
            let name_start = b.iter().rposition(|&c| c == b'/').map(|x| x + 1).unwrap_or(0);
            let mut n = 0;
            let mut ok = true;
            for w in words {
                match rfind_ascii(b, w.as_bytes()) {
                    Some(s) => n += u32::from(s >= name_start),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                return None;
            }
            n
        } else {
            let lower = lower_chars(p);
            let name_start = lower.iter().rposition(|&c| c == '/').map(|x| x + 1).unwrap_or(0);
            text_match(&lower, wchars)?.iter().filter(|&&s| s >= name_start).count() as u32
        };
        Some(in_name)
    }
}

/// A word that is a pattern (gitignore style), not plain text.
fn is_pattern(w: &str) -> bool {
    w.contains(['*', '?']) || w.starts_with('/') || w.ends_with('/')
}

/// What a character of the query does, for coloring it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Plain,
    /// Stands for other characters, repeats or anchors (`*` `?`; in a regex also `.` `+` `^` `$` …).
    Wild,
    /// Parts folders, or a regex's alternatives and groups.
    Part,
    /// A regex's escape or character class: `\.` `[a-z]`.
    Class,
    /// The `|` and the words after it: what's hidden.
    Hide,
}

/// How the query is read, only to show it: nothing here takes part in matching.
#[derive(Debug, Default, PartialEq)]
pub struct Look {
    /// One per character.
    pub marks: Vec<Mark>,
    /// Where words start that a name must begin with (`abc*`; not `*abc`, nor plain words).
    pub starts: Vec<usize>,
    /// How the query could go on after a pattern (`abc*` → `.ext|exclude`, `a*r` →
    /// `.*|exclude`) or a `|`; empty: nothing to say.
    pub hint: String,
}

pub fn look(q: &[char], fuzzy: bool, regex: bool) -> Look {
    let mut l = Look { marks: vec![Mark::Plain; q.len()], ..Look::default() };
    if regex {
        mark_regex(q, &mut l.marks);
        return l;
    }
    let bar = q.iter().position(|c| *c == '|').unwrap_or(q.len());
    l.marks[bar..].fill(Mark::Hide);
    let mut at = 0;
    while at < q.len() {
        if q[at].is_whitespace() || at == bar {
            at += 1;
            continue;
        }
        let end = (at..q.len()).find(|&i| q[i].is_whitespace() || i == bar).unwrap_or(q.len());
        let hides = at > bar;
        let word: String = q[at..end].iter().collect();
        if fuzzy && !hides {
            // the matcher's own signs: ^start 'exact !not end$
            if end - at > 1 {
                if matches!(q[at], '^' | '\'' | '!') {
                    l.marks[at] = Mark::Wild;
                }
                if q[end - 1] == '$' {
                    l.marks[end - 1] = Mark::Wild;
                }
            }
        } else if hides || is_pattern(&word) {
            for (c, mark) in q[at..end].iter().zip(&mut l.marks[at..end]) {
                match c {
                    '*' | '?' => *mark = Mark::Wild,
                    '/' => *mark = Mark::Part,
                    _ => {}
                }
            }
            if !matches!(q[at], '*' | '/') {
                l.starts.push(at);
            }
            if !hides && q[end..].iter().all(|c| c.is_whitespace()) {
                l.hint = if end == q.len() { format!("{}|exclude", hint(&word)) } else { "|exclude".into() };
            }
        }
        at = end;
    }
    if bar < q.len() && q[bar + 1..].iter().all(|c| c.is_whitespace()) {
        l.hint = "exclude".into();
    }
    l
}

/// How a pattern could go on: it matches whole names, so one without a dot leaves the
/// extension open (`abc*`) or finds only names without one (`a*r`).
fn hint(word: &str) -> &'static str {
    let name = word.rsplit('/').next().unwrap_or(word);
    if !name.contains(['*', '?']) || name.contains("**") {
        return "";
    }
    // (a dot in front is a hidden file's, not an extension's)
    match name.get(1..).and_then(|n| n.split_once('.')) {
        None if name.ends_with('*') => ".ext",
        None => ".*",
        Some((stem, "")) if name.starts_with('*') && stem.is_empty() || stem.ends_with('*') => "ext",
        Some((_, "")) => "*",
        Some(_) => "",
    }
}

fn mark_regex(q: &[char], marks: &mut [Mark]) {
    let mut i = 0;
    while i < q.len() {
        let end = match q[i] {
            '\\' => (i + 2).min(q.len()),
            // up to the closing bracket (one right after `[` or `[^` is a plain one)
            '[' => {
                let mut j = i + 1 + usize::from(q.get(i + 1) == Some(&'^'));
                j += usize::from(q.get(j) == Some(&']'));
                while j < q.len() && q[j] != ']' {
                    j += if q[j] == '\\' { 2 } else { 1 };
                }
                (j + 1).min(q.len())
            }
            _ => i + 1,
        };
        let mark = match q[i] {
            '\\' | '[' => Mark::Class,
            '(' | ')' | '|' => Mark::Part,
            '.' | '*' | '+' | '?' | '^' | '$' | '{' | '}' => Mark::Wild,
            _ => Mark::Plain,
        };
        marks[i..end].fill(mark);
        i = end;
    }
}

/// What patterns are matched against: the path, with a `/` at the end for a folder
/// (so `build/` matches folders only, as in gitignore).
pub fn subject(path: &str, is_dir: bool) -> std::borrow::Cow<'_, str> {
    if is_dir { format!("{path}/").into() } else { path.into() }
}

/// The query, and the words after its first `|`: what to hide (Total Commander's
/// `*.obj | bin/ obj/`).
pub fn split_query(q: &str) -> (&str, Vec<&str>) {
    match q.split_once('|') {
        Some((inc, hide)) => (inc.trim_end(), hide.split_whitespace().collect()),
        None => (q, Vec::new()),
    }
}

/// An entry of the config's `search_hide` as a pattern for a search below `root`: a
/// name pattern (`obj/`) as it is; a place on disk (`~/.claude/`, `/mnt/x/`, `C:\x\`) as a path
/// from `root`, anchored. None when the place isn't below `root` (nothing to hide), or is
/// `root` itself or holds it (searching in there is on purpose).
pub fn standing_pattern(w: &str, root: &Path, home: Option<&Path>) -> Option<String> {
    let abs = if let Some(rest) = w.strip_prefix("~/") {
        home?.join(rest)
    } else if w.starts_with('/') || Path::new(w).is_absolute() {
        // (on Windows also C:\… and C:/…)
        PathBuf::from(w)
    } else {
        return Some(w.to_string());
    };
    let rel = abs.strip_prefix(root).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    let folder = w.ends_with('/') || (cfg!(windows) && w.ends_with('\\'));
    Some(format!("/{}{}", slashed(rel), if folder { "/" } else { "" }))
}

/// What a word typed after `|` hides, as a regex on [`subject`]: a plain word whatever has
/// it anywhere in its path, as before the `|`; with a wildcard or a `/` see [`exclude_regex`].
pub fn typed_exclude_regex(w: &str) -> String {
    if w.contains(['*', '?', '/']) { exclude_regex(w) } else { regex::escape(w) }
}

/// What an entry of `search_hide` hides (and a pattern after `|`): a gitignore pattern (a
/// plain word is one too: `build` is anything named build) matching the path or a folder
/// it is in, so a hidden folder takes everything below it.
pub fn exclude_regex(w: &str) -> String {
    let (start, body) = glob_body(w);
    // `build/` ends at a folder already; otherwise the name ends there
    let end = if w.ends_with('/') { "" } else { "(?:/|$)" };
    format!("{start}(?:{body}){end}")
}

/// A pattern's start anchor and its body as regex (see [`glob_regex`]).
fn glob_body(w: &str) -> (&'static str, String) {
    let (anchored, body) = match w.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, w),
    };
    let mut p = String::new();
    let mut rest = body;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("**/") {
            p.push_str("(?:.*/)?");
            rest = r;
        } else if let Some(r) = rest.strip_prefix("**") {
            p.push_str(".*");
            rest = r;
        } else {
            let c = rest.chars().next().expect("not empty");
            match c {
                '*' => p.push_str("[^/]*"),
                '?' => p.push_str("[^/]"),
                c => p.push_str(&regex::escape(&c.to_string())),
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    (if anchored { "^" } else { "(?:^|/)" }, p)
}

/// A gitignore-style pattern as a regex (the part to mark in the group `m`):
/// - no `/`: a whole name at any depth (`*.obj`, `pro*t`);
/// - a trailing `/`: folders only (`build/`);
/// - a leading `/`: right below the search folder (`/src/*.rs`);
/// - a `/` inside: the end of the path, name by name, at any depth (`assets*/*.obj`;
///   gitignore would anchor it at the top, a search looks anywhere below);
/// - `*`: any characters within a name, `?`: one, `**`: any number of folders.
pub fn glob_regex(w: &str) -> String {
    let (start, body) = glob_body(w);
    format!("{start}(?P<m>{body})$")
}

/// The query as regular expressions, when it needs them: in regex mode the whole query
/// is one; otherwise words with `*` or `?`, or starting or ending with `/`, are
/// patterns ([`glob_regex`]) and the other words plain text (anywhere in the path).
/// None: plain text only (the fast path).
pub fn patterns(query: &str, regex: bool) -> Option<Result<Vec<regex::Regex>, regex::Error>> {
    let build = |p: &str| regex::RegexBuilder::new(p).case_insensitive(true).build();
    if regex {
        let q = query.trim();
        return if q.is_empty() { None } else { Some(build(q).map(|r| vec![r])) };
    }
    if !query.split_whitespace().any(is_pattern) {
        return None;
    }
    let words = query.split_whitespace().map(|w| if is_pattern(w) { build(&glob_regex(w)) } else { build(&format!("(?P<m>{})", regex::escape(w))) });
    Some(words.collect())
}

/// Where a pattern matched last in `s`, fast (no groups): a pattern's match may begin
/// with the `/` before the name, which isn't part of what it marks.
fn match_start(re: &regex::Regex, s: &str) -> Option<usize> {
    let m = re.find_iter(s).last()?;
    let slash = m.as_str().starts_with('/') && re.capture_names().any(|n| n == Some("m"));
    Some(m.start() + usize::from(slash))
}

/// Where a pattern matched last in `s`: its marked part (group `m`), else all of it.
fn last_match(re: &regex::Regex, s: &str) -> Option<std::ops::Range<usize>> {
    let caps = re.captures_iter(s).last()?;
    let m = caps.name("m").or_else(|| caps.get(0))?;
    Some(m.range())
}

/// Paths every pattern matches; hits in the file name first, then shallower and shorter.
#[cfg(test)]
pub fn rank_patterns(paths: &[Item], res: &[regex::Regex]) -> Vec<usize> {
    rank_all(paths, Scorer::Patterns(res.to_vec()))
}

/// The characters of `path` the patterns matched (the last match of each).
pub fn pattern_positions(path: &str, res: &[regex::Regex]) -> Vec<u32> {
    let mut idx: Vec<u32> = Vec::new();
    // a folder's trailing `/` (see `subject`) isn't shown
    let shown = path.trim_end_matches('/').chars().count() as u32;
    for re in res {
        if let Some(m) = last_match(re, path) {
            let start = path[..m.start].chars().count();
            idx.extend((start..start + path[m].chars().count()).map(|x| x as u32).filter(|&x| x < shown));
        }
    }
    idx.sort_unstable();
    idx.dedup();
    idx
}

/// The characters of `path` the text query matched.
pub fn text_positions(path: &str, query: &str) -> Vec<u32> {
    let words: Vec<Vec<char>> = query.split_whitespace().map(lower_chars).collect();
    let lower = lower_chars(path);
    let Some(starts) = text_match(&lower, &words) else { return Vec::new() };
    let mut idx: Vec<u32> = starts.iter().zip(&words).flat_map(|(&s, w)| (s..s + w.len()).map(|x| x as u32)).collect();
    idx.sort_unstable();
    idx.dedup();
    idx
}

/// All fuzzy matches of `query`, best first; without a query all paths (shallow first).
#[cfg(test)]
pub fn rank(paths: &[Item], query: &str) -> Vec<usize> {
    rank_all(paths, Scorer::fuzzy(query))
}

/// The characters of `path` the fuzzy query matched.
pub fn fuzzy_positions(path: &str, query: &str) -> Vec<u32> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let mut cfg = Config::DEFAULT;
    cfg.set_match_paths();
    let mut m = Matcher::new(cfg);
    let pat = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut buf = Vec::new();
    let mut idx = Vec::new();
    pat.indices(Utf32Str::new(path, &mut buf), &mut m, &mut idx);
    idx.sort_unstable();
    idx.dedup();
    idx
}

#[allow(clippy::too_many_arguments)]
fn walk(root: &Path, show_hidden: bool, max: usize, skip: &[String], skipped: &std::sync::Mutex<Vec<String>>, generation: u64, stop: &AtomicBool, hold: Option<(Arc<Pause>, u64)>, out: impl Fn(u64, Vec<Item>, bool)) {
    let mut queue = VecDeque::from([PathBuf::new()]);
    let mut batch = Vec::new();
    let mut count = 0;
    let mut last_send = std::time::Instant::now();
    let wait = || {
        if let Some((p, dev)) = &hold {
            p.wait(*dev, || stop.load(Ordering::Relaxed));
        }
    };
    while let Some(rel) = queue.pop_front() {
        wait();
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(rd) = std::fs::read_dir(root.join(&rel)) else { continue };
        for e in rd.flatten() {
            wait();
            let name = e.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            if skip.contains(&name) {
                let mut s = skipped.lock().expect("not poisoned");
                if !s.contains(&name) {
                    s.push(name);
                }
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let child = rel.join(&name);
            let is_dir = ft.is_dir();
            if is_dir {
                queue.push_back(child.clone());
            }
            // sizes and dates of files (symlinks: the link itself)
            let meta = if ft.is_file() { e.metadata().ok() } else { None };
            let (size, modified) = meta.map_or((0, 0), |m| (m.len(), crate::sizes::millis(m.modified().ok())));
            batch.push((slashed(&child), is_dir, size, modified));
            count += 1;
            if count >= max {
                out(generation, std::mem::take(&mut batch), true);
                return;
            }
        }
        if batch.len() >= 5000 || (!batch.is_empty() && last_send.elapsed().as_millis() > 100) {
            out(generation, std::mem::take(&mut batch), false);
            last_send = std::time::Instant::now();
        }
    }
    out(generation, batch, true);
}

/// Look for `text` (any case) inside `files`, on all cores; report matches in batches.
fn grep_files(files: Vec<(usize, PathBuf)>, text: &str, generation: u64, stop: &AtomicBool, out: impl Fn(u64, Vec<GrepHit>, bool) + Send) {
    let Ok(re) = regex::bytes::RegexBuilder::new(&regex::escape(text)).case_insensitive(true).build() else {
        out(generation, Vec::new(), true);
        return;
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel::<GrepHit>();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            let (tx, re, next, files) = (tx.clone(), &re, &next, &files);
            sc.spawn(move || {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    if k >= files.len() || stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let (i, path) = &files[k];
                    if let Some((line, text)) = grep_file(path, re) {
                        let _ = tx.send((*i, line, text));
                    }
                }
            });
        }
        drop(tx);
        // batches every 100 ms, so the list fills while it runs
        let mut batch = Vec::new();
        let mut sent = Instant::now();
        while let Ok(h) = rx.recv() {
            batch.push(h);
            if sent.elapsed() > Duration::from_millis(100) {
                out(generation, std::mem::take(&mut batch), false);
                sent = Instant::now();
            }
        }
        if !stop.load(Ordering::Relaxed) {
            out(generation, batch, true);
        }
    });
}

/// The first line of a text file that matches: (line number, the line, trimmed).
fn grep_file(path: &Path, re: &regex::bytes::Regex) -> Option<(u32, String)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > GREP_MAX_BYTES {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    // binary files: skipped
    if data[..data.len().min(8192)].contains(&0) {
        return None;
    }
    let m = re.find(&data)?;
    let start = data[..m.start()].iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1);
    let end = data[m.start()..].iter().position(|&b| b == b'\n').map_or(data.len(), |p| m.start() + p);
    let line = data[..m.start()].iter().filter(|&&b| b == b'\n').count() as u32 + 1;
    // (in a very long line, from shortly before the match)
    let before = String::from_utf8_lossy(&data[start..m.start()]);
    let far = before.trim_start().chars().count();
    let from = if far > 200 { far - 40 } else { 0 };
    let line_text = String::from_utf8_lossy(&data[start..end]);
    let text: String = if from > 0 { "…" } else { "" }.chars().chain(line_text.trim().chars().skip(from)).take(300).collect();
    Some((line, text))
}

#[cfg(test)]
mod tests {
    fn skip_default() -> Vec<String> {
        super::SKIP.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn wildcards_and_regex() {
        let paths: Vec<super::Item> = ["Editor/ProjectXml.cs", "Editor/Project.cs", "Core/readme.md", "Editor/project/notes.txt"].iter().map(|p| (p.to_string(), false, 0, 0)).collect();
        let names = |v: Vec<usize>| v.into_iter().map(|i| paths[i].0.clone()).collect::<Vec<_>>();
        // wildcards in text mode: a whole name
        let res = super::patterns("project*.cs", false).unwrap().unwrap();
        assert_eq!(names(super::rank_patterns(&paths, &res)), vec!["Editor/Project.cs", "Editor/ProjectXml.cs"]);
        let res = super::patterns("proj?ct.cs", false).unwrap().unwrap();
        assert_eq!(names(super::rank_patterns(&paths, &res)), vec!["Editor/Project.cs"]);
        assert!(names(super::rank_patterns(&paths, &super::patterns("pro*t", false).unwrap().unwrap())).is_empty(), "a name starting with pro, ending in t: none");
        // no wildcard: the plain text path
        assert!(super::patterns("project", false).is_none());
        // regex mode
        let res = super::patterns(r"project.*\.cs$", true).unwrap().unwrap();
        assert_eq!(names(super::rank_patterns(&paths, &res)).len(), 2);
        assert!(super::patterns("(", true).unwrap().is_err());
        assert_eq!(super::pattern_positions("Editor/Project.cs", &super::patterns("pro*.cs", false).unwrap().unwrap()), (7..17).collect::<Vec<u32>>());
    }

    #[test]
    fn how_a_query_is_shown() {
        let of = |q: &str, fuzzy: bool, regex: bool| {
            let l = super::look(&q.chars().collect::<Vec<_>>(), fuzzy, regex);
            let m: String = l.marks.iter().map(|m| match m { super::Mark::Plain => '.', super::Mark::Wild => 'w', super::Mark::Part => 'p', super::Mark::Class => 'c', super::Mark::Hide => 'h' }).collect();
            (m, l.starts, l.hint.clone())
        };
        let text = |q: &str| of(q, false, false);
        // plain words are found anywhere: nothing to show
        assert_eq!(text("abc"), ("...".into(), vec![], "".into()));
        assert_eq!(text(""), ("".into(), vec![], "".into()));
        // a wildcard: from the start of the name on
        assert_eq!(text("abc*"), ("...w".into(), vec![0], ".ext|exclude".into()));
        assert_eq!(text("*abc"), ("w...".into(), vec![], ".*|exclude".into()));
        assert_eq!(text("tree ab*"), (".......w".into(), vec![5], ".ext|exclude".into()), "only the pattern's word");
        assert_eq!(text("/src/a*"), ("p...p.w".into(), vec![], ".ext|exclude".into()), "the / says where it starts");
        assert_eq!(text("build/"), (".....p".into(), vec![0], "|exclude".into()));
        assert_eq!(text("*.o | bin/ x*"), ("w...hhhhhphhw".into(), vec![6, 11], "".into()));
        // how it could go on
        for (q, hint) in [("a*r", ".*|exclude"), ("a*r.", "*|exclude"), ("a*r.*", "|exclude"), ("a*.", "ext|exclude"), ("*.", "ext|exclude"), ("*", ".ext|exclude"), ("*.jpg", "|exclude"), ("._*", ".ext|exclude"), ("a*r ", "|exclude"), ("a* |", "exclude"), ("abc | ", "exclude"), ("a* | b", ""), ("a?", ".*|exclude"), ("a/**", "|exclude"), ("ä*", ".ext|exclude")] {
            assert_eq!(text(q).2, hint, "{q:?}");
        }
        // regex and fuzzy: their own signs, nothing added
        assert_eq!(of(r"(^|/)\._[^/]*$", false, true), ("pwp.pcc.ccccww".into(), vec![], "".into()));
        assert_eq!(of(r"[]a]\", false, true).0, "ccccc", "unfinished ones too");
        assert_eq!(of("^ab* c$ | x", true, false), ("w.....w.hhh".into(), vec![10], "".into()));
    }

    #[test]
    fn config_entries_for_a_search() {
        use std::path::Path;
        let home = Path::new("/home/me");
        let root = Path::new("/home/me");
        assert_eq!(super::standing_pattern("obj/", root, Some(home)).as_deref(), Some("obj/"));
        assert_eq!(super::standing_pattern("~/.claude/", root, Some(home)).as_deref(), Some("/.claude/"));
        assert_eq!(super::standing_pattern("~/.claude/", Path::new("/home/me/Documents"), Some(home)), None, "not below the search");
        assert_eq!(super::standing_pattern("~/.claude/", Path::new("/home/me/.claude/projects"), Some(home)), None, "searching in there");
        assert_eq!(super::standing_pattern("/mnt/data/cache/", Path::new("/mnt"), Some(home)).as_deref(), Some("/data/cache/"));
        #[cfg(windows)]
        {
            assert_eq!(super::standing_pattern("C:\\data\\cache\\", Path::new("C:\\data"), None).as_deref(), Some("/cache/"));
            assert_eq!(super::standing_pattern("C:/data/cache/", Path::new("C:\\data"), None).as_deref(), Some("/cache/"));
        }
    }

    #[test]
    fn what_words_after_the_bar_hide() {
        assert_eq!(super::split_query("*.obj | build/ bin"), ("*.obj", vec!["build/", "bin"]));
        assert_eq!(super::split_query("no bar"), ("no bar", vec![]));
        let hides = |w: &str, p: &str, d: bool| regex::RegexBuilder::new(&super::exclude_regex(w)).case_insensitive(true).build().unwrap().is_match(&super::subject(p, d));
        // a folder and all below it
        assert!(hides("build/", "src/build", true) && hides("build/", "src/build/x/out.obj", false));
        assert!(!hides("build/", "src/build", false), "build/ is folders only");
        assert!(!hides("build/", "src/builder/x.obj", false));
        // a plain word is a name, as in gitignore: files and folders called so
        assert!(hides("bin", "a/bin", false) && hides("bin", "a/bin/x.dll", false) && !hides("bin", "a/binary.txt", false));
        // anchored, and wildcards
        assert!(hides("/out/", "out/x", false) && !hides("/out/", "src/out/x", false));
        assert!(hides("*.tmp", "a/b/c.TMP", false));
        // typed after the bar a plain word is anywhere in the path, as before the bar
        let hides = |w: &str, p: &str, d: bool| regex::RegexBuilder::new(&super::typed_exclude_regex(w)).case_insensitive(true).build().unwrap().is_match(&super::subject(p, d));
        assert!(hides("docu", "Documents/images/cat.jpg", false) && hides("docu", "a/my-docu.txt", false) && !hides("docu", "a/doc.txt", false));
        assert!(hides(".bak", "a/x.bak.txt", false) && !hides(".bak", "a/xbak", false), "no wildcard");
        assert!(hides("bin/", "a/bin/x", false) && !hides("bin/", "a/cabin/x", false), "with a / still a name");
    }

    #[test]
    fn commander_and_gitignore_patterns() {
        let paths: Vec<super::Item> = [
            ("model.obj", false),
            ("assets/tree.obj", false),
            ("assets2/deep/rock.obj", false),
            ("textures.obj.bak/notes.txt", false),
            ("src/build", true),
            ("build", true),
            ("build/out.obj", false),
            ("docs/build.md", false),
        ]
        .iter()
        .map(|(p, d)| (p.to_string(), *d, 0, 0))
        .collect();
        let find = |q: &str| -> Vec<String> {
            let res = super::patterns(q, false).unwrap().unwrap();
            let mut v: Vec<String> = super::rank_patterns(&paths, &res).into_iter().map(|i| paths[i].0.clone()).collect();
            v.sort();
            v
        };
        // a name at any depth, not "contains"
        assert_eq!(find("*.obj"), ["assets/tree.obj", "assets2/deep/rock.obj", "build/out.obj", "model.obj"]);
        // a file in a folder, at any depth
        assert_eq!(find("assets*/*.obj"), ["assets/tree.obj"]);
        // ** crosses folders (none too)
        assert_eq!(find("assets*/**/*.obj"), ["assets/tree.obj", "assets2/deep/rock.obj"]);
        // a leading / anchors at the search folder
        assert_eq!(find("/*.obj"), ["model.obj"]);
        // a trailing / is folders only
        assert_eq!(find("build/"), ["build", "src/build"]);
        assert_eq!(find("/build/"), ["build"]);
        // plain words beside a pattern stay "contains"
        assert_eq!(find("*.obj tree"), ["assets/tree.obj"]);
        // marks: the name, not the anchoring slash; a folder's trailing / isn't marked
        let res = super::patterns("*.obj", false).unwrap().unwrap();
        assert_eq!(super::pattern_positions("assets/tree.obj", &res), (7..15).collect::<Vec<u32>>());
        let res = super::patterns("build/", false).unwrap().unwrap();
        assert_eq!(super::pattern_positions(&super::subject("src/build", true), &res), (4..9).collect::<Vec<u32>>());
    }

    #[test]
    fn grep_finds_lines() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "one\ntwo Needle here\nthree").unwrap();
        std::fs::write(d.path().join("b.bin"), b"needle\0binary").unwrap();
        std::fs::write(d.path().join("c.txt"), "nothing").unwrap();
        let files = vec![(0, d.path().join("a.txt")), (1, d.path().join("b.bin")), (2, d.path().join("c.txt"))];
        let found = std::sync::Mutex::new(Vec::new());
        super::grep_files(files, "needle", 1, &std::sync::atomic::AtomicBool::new(false), |_, b, _| found.lock().unwrap().extend(b));
        let found = found.into_inner().unwrap();
        assert_eq!(found, vec![(0, 2, "two Needle here".to_string())], "text files only, any case");
    }

    use super::*;

    #[test]
    fn fuzzy_rank() {
        let paths: Vec<Item> = ["src/main.rs", "src/app.rs", "docs/manual.md", "Cargo.toml"].iter().map(|p| (p.to_string(), false, 0, 0)).collect();
        let hits = rank(&paths, "main");
        assert_eq!(paths[hits[0]].0, "src/main.rs");
        assert!(!fuzzy_positions(&paths[hits[0]].0, "main").is_empty());
        assert!(rank(&paths, "zzz").is_empty());
        assert_eq!(rank(&paths, "").len(), 4);
    }

    #[test]
    fn text_rank() {
        let paths: Vec<Item> =
            ["build/x1mp3y.o", "music/song.mp3", "mp3/readme.txt", "deep/er/other.MP3", "m/p/3.txt"].iter().map(|p| (p.to_string(), false, 0, 0)).collect();
        let hits = rank_text(&paths, "mp3");
        let names: Vec<&str> = hits.iter().map(|&i| paths[i].0.as_str()).collect();
        // contiguous only; names before folders; shallow first
        assert_eq!(names, vec!["build/x1mp3y.o", "music/song.mp3", "deep/er/other.MP3", "mp3/readme.txt"]);
        assert!(!names.contains(&"m/p/3.txt"));
        assert_eq!(text_positions("music/song.mp3", "mp3"), vec![11, 12, 13]);
        assert_eq!(rank_text(&paths, "song mp3").len(), 1);
        // non-ASCII queries take the slow path, with the same result
        let umlaut: Vec<Item> = ["Bilder/Übersicht.png", "x/ueber.txt"].iter().map(|p| (p.to_string(), false, 0, 0)).collect();
        assert_eq!(rank_text(&umlaut, "über"), vec![0]);
        assert_eq!(text_positions("Bilder/Übersicht.png", "über"), vec![7, 8, 9, 10]);
    }

    #[test]
    fn walks_breadth_first() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        std::fs::write(d.path().join("a/b/deep.txt"), "").unwrap();
        std::fs::write(d.path().join("top.txt"), "").unwrap();
        std::fs::create_dir_all(d.path().join(".git/objects")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = Search::start(d.path().to_path_buf(), true, 1000, &skip_default(), Vec::new(), Default::default(), move |g, b, done| {
            tx.send((g, b, done)).unwrap();
        });
        while !s.done {
            let (_, b, done) = rx.recv().unwrap();
            s.add(b, done);
        }
        let names: Vec<&str> = s.paths.iter().map(|(p, ..)| p.as_str()).collect();
        assert!(names.contains(&"a/b/deep.txt"));
        assert!(!names.iter().any(|n| n.starts_with(".git")));
        let top = names.iter().position(|n| *n == "top.txt").unwrap();
        let deep = names.iter().position(|n| *n == "a/b/deep.txt").unwrap();
        assert!(top < deep);
        s.input.set("deep");
        s.refresh();
        assert_eq!(s.focused().unwrap(), d.path().join("a/b/deep.txt"));
        assert!(!s.capped());
    }

    #[test]
    fn a_big_list_is_matched_in_slices_and_keys_go_on() {
        let d = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        // a list from the index alone: 20 000 paths, no listing needed for the test
        let seed: Vec<Item> = (0..20_000).map(|i| (format!("dir{}/photo-{i:05}.jpg", i % 50), false, i as u64, 0)).collect();
        let mut s = Search::start(d.path().to_path_buf(), true, 100_000, &skip_default(), seed.clone(), Default::default(), move |g, b, done| {
            let _ = tx.send((g, b, done));
        });
        s.slice = Duration::ZERO;
        s.input.set("photo-1");
        s.refresh();
        assert!(s.matching(), "one slice, not all of it");
        // a key meanwhile: the pass starts again for the new query
        s.input.set("photo-12");
        let mut rounds = 0;
        while {
            s.refresh();
            s.matching()
        } {
            rounds += 1;
        }
        assert!(rounds >= 3, "{rounds} slices");
        assert_eq!(s.ranked, rank_text(&s.paths, "photo-12"), "the same as all at once");
        drop(rx);
    }

    #[test]
    fn thousands_of_rows_go_at_once_folders_with_what_is_inside() {
        let d = tempfile::tempdir().unwrap();
        let seed: Vec<Item> = (0..300_000).map(|i| (format!("dir{}/sub/photo-{i:06}.jpg", i % 500), false, 1, 0)).collect();
        let mut s = Search::start(d.path().to_path_buf(), true, 1_000_000, &skip_default(), seed.clone(), Default::default(), |_, _, _| {});
        // 4000 files of other folders, and one folder with all in it
        let mut gone: Vec<PathBuf> = seed.iter().filter(|it| !it.0.starts_with("dir7/")).take(4000).map(|it| d.path().join(&it.0)).collect();
        gone.push(d.path().join("dir7"));
        s.removed(&gone);
        assert_eq!(s.gone.len(), 4000 + 600);
    }

    #[test]
    fn a_search_from_the_index_shows_at_once_and_is_corrected() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("a")).unwrap();
        std::fs::write(d.path().join("a/kept.jpg"), "1234").unwrap();
        std::fs::write(d.path().join("new.jpg"), "").unwrap();
        // the index knows a/kept.jpg (with an old size) and a file deleted since
        let seed: Vec<Item> = vec![("a".into(), true, 0, 0), ("a/kept.jpg".into(), false, 1, 0), ("gone.jpg".into(), false, 9, 0)];
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = Search::start(d.path().to_path_buf(), true, 1000, &skip_default(), seed, Default::default(), move |g, b, done| {
            tx.send((g, b, done)).unwrap();
        });
        // before the listing reports: the index's paths, searchable
        assert!(s.checking());
        s.input.set("gone");
        s.refresh();
        assert_eq!(s.focused().unwrap(), d.path().join("gone.jpg"));
        while !s.done {
            let (_, b, done) = rx.recv().unwrap();
            s.add(b, done);
        }
        assert!(!s.checking());
        let mut names: Vec<(&str, u64)> = s.paths.iter().map(|(p, _, b, _)| (p.as_str(), *b)).collect();
        names.sort();
        assert_eq!(names, vec![("a", 0), ("a/kept.jpg", 4), ("new.jpg", 0)], "gone left, new came, kept once with its size");
        assert!(s.focused().is_none(), "the gone file no longer matches");
    }

    #[test]
    fn summary_of_matches() {
        assert_eq!(size_bucket(0), 0);
        assert_eq!(size_bucket(99), 0);
        assert_eq!(size_bucket(100), 1);
        assert_eq!(size_bucket(12_345), 3);
        assert_eq!(size_bucket(5_000_000_000), SIZE_BUCKETS - 1);
        // four steps per bucket: ×1, ×1.78, ×3.16, ×5.62 of its lower bound
        assert_eq!([size_fine(5), size_fine(20), size_fine(40), size_fine(99)], [0, 1, 2, 3]);
        assert_eq!([size_fine(1000), size_fine(1780), size_fine(3160), size_fine(5620), size_fine(9999)], [8, 9, 10, 11, 11]);
        assert_eq!(size_fine(u64::MAX), SIZE_FINE - 1);
        let paths: Vec<Item> = vec![
            ("a/one.PNG".into(), false, 2000, 0),
            ("a/two.png".into(), false, 50, 0),
            ("b/notes.txt".into(), false, 300, 0),
            ("b/.bashrc".into(), false, 10, 0),
            ("b".into(), true, 0, 0),
        ];
        let s = summarize(&paths, &[0, 1, 2, 3, 4]);
        assert_eq!((s.files, s.dirs, s.bytes), (4, 1, 2360));
        assert_eq!(s.exts[0], ("png".to_string(), 2, 2050));
        assert!(s.exts.iter().any(|e| e.0.is_empty() && e.1 == 1), "no extension");
        assert_eq!(s.sizes[0], 2);
        assert_eq!(s.sizes[1], 1);
        assert_eq!(s.sizes[2], 1);
        // only what matches
        assert_eq!(summarize(&paths, &[2]).files, 1);
        // filters: each part counts without its own filter
        let all = [0, 1, 2, 3, 4];
        let (hits, s) = facet(&paths, &all, &ticks(&[Facet::Ext("png".into())]), &Medias::new());
        assert_eq!(hits, vec![0, 1]);
        assert_eq!((s.files, s.dirs), (2, 0));
        assert_eq!(s.exts.len(), 3, "every extension stays listed");
        assert_eq!(s.sizes.iter().sum::<usize>(), 2, "sizes of the pngs");
        let (hits, s) = facet(&paths, &all, &ticks(&[Facet::Ext("png".into()), Facet::Size(2)]), &Medias::new());
        assert_eq!(hits, vec![0]);
        assert_eq!(s.exts.iter().map(|e| e.1).sum::<usize>(), 1, "extensions within 1k–10k");
        let (hits, _) = facet(&paths, &all, &ticks(&[Facet::Ext("".into())]), &Medias::new());
        assert_eq!(hits, vec![3]);
    }

    #[test]
    fn listing_limit() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..20 {
            std::fs::write(d.path().join(format!("f{i}")), "").unwrap();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = Search::start(d.path().to_path_buf(), true, 5, &skip_default(), Vec::new(), Default::default(), move |g, b, done| {
            tx.send((g, b, done)).unwrap();
        });
        while !s.done {
            let (_, b, done) = rx.recv().unwrap();
            s.add(b, done);
        }
        assert_eq!(s.paths.len(), 5);
        assert!(s.capped());
    }

    fn ticks(f: &[Facet]) -> Filters {
        let mut t = Filters::default();
        f.iter().for_each(|f| t.toggle(f));
        t
    }

    #[test]
    fn sound_has_a_length_and_no_resolution() {
        let paths: Vec<Item> = ["a.mp3", "b.wav", "c.mp4", "d.jpg", "e.flac"].iter().map(|n| (n.to_string(), false, 10, 0)).collect();
        let info = |secs, px| Some(crate::media::Media { secs, px });
        let medias = Medias::from([
            (0, Known { what: What::Sound, info: info(Some(200.0), None) }),
            (1, Known { what: What::Sound, info: info(Some(2.0), None) }),
            (2, Known { what: What::Video, info: info(Some(200.0), Some((1920, 1080))) }),
            (3, Known { what: What::Photo, info: info(None, Some((1920, 1080))) }),
            (4, Known { what: What::Sound, info: info(None, None) }),
        ]);
        let ranked = [0, 1, 2, 3, 4];
        let (_, sum) = facet(&paths, &ranked, &Filters::default(), &medias);
        assert_eq!((sum.media[Group::Length as usize][4], sum.media[Group::Length as usize][0], sum.media[Group::Length as usize][UNKNOWN]), (2, 1, 1));
        assert_eq!(sum.media[Group::Resolution as usize].iter().sum::<usize>(), 2, "the video and the photo; no unknown ones");
        let ticked = |m: &[(Group, usize)]| Filters { media: m.iter().copied().collect(), ..Default::default() };
        assert_eq!(facet(&paths, &ranked, &ticked(&[(Group::Length, 4)]), &medias).0, [0, 2]);
        assert_eq!(facet(&paths, &ranked, &ticked(&[(Group::Length, 4), (Group::Resolution, 3)]), &medias).0, [2]);
    }

    #[test]
    fn photos_and_videos_by_length_resolution_and_shape() {
        let paths: Vec<Item> = ["short.mp4", "long.mp4", "broken.mp4", "photo.jpg", "new.jpg", "notes.txt"].iter().map(|p| (p.to_string(), false, 20, 0)).collect();
        let known = |video: bool, secs, px| Known { what: if video { What::Video } else { What::Photo }, info: Some(crate::media::Media { secs, px }) };
        let medias = Medias::from([
            (0, known(true, Some(9.9), Some((640, 360)))),
            (1, known(true, Some(60.0), Some((1080, 1920)))),
            (2, known(true, None, None)),
            (3, known(false, None, Some((3024, 3024)))),
            (4, Known { what: What::Photo, info: None }),
        ]);
        let of = |f: &[Facet]| facet(&paths, &[0, 1, 2, 3, 4, 5], &ticks(f), &medias);
        let (len, res, shape) = (|r| Facet::Media(Group::Length, r), |r| Facet::Media(Group::Resolution, r), |r| Facet::Media(Group::Shape, r));
        let (all, sum) = of(&[]);
        assert_eq!(all.len(), 6);
        let none = Filters::default();
        assert_eq!(sum.media_rows(Group::Length, &none), [(1, 1), (2, 0), (3, 0), (4, 1), (UNKNOWN, 1)], "videos only, without gaps");
        assert_eq!(sum.media_steps(Group::Length, 1), [0, 0, 0, 1], "9.9 s: the end of its row");
        assert_eq!(sum.media_rows(Group::Shape, &none), [(0, 1), (1, 1), (2, 1), (UNKNOWN, 1)]);
        // short AND small; what isn't read yet, or no video, doesn't pass
        assert_eq!(of(&[len(1), res(1)]).0, [0]);
        assert_eq!(of(&[len(1), len(4), len(UNKNOWN)]).0, [0, 1, 2]);
        assert_eq!(of(&[res(3)]).0, [1], "1080p, upright");
        assert_eq!(of(&[res(4), shape(2)]).0, [3]);
        // the counts leave out their own group's ticks only
        let (_, sum) = of(&[len(1)]);
        assert_eq!((sum.media_rows(Group::Length, &none).len(), sum.media_rows(Group::Resolution, &none)), (5, vec![(1, 1)]));
        assert_eq!(ticks(&[len(0), len(5), len(7), res(2), shape(1), res(UNKNOWN)]).labels(), ["<3s 5m–20m ≥1h", "720p resolution unknown", "portrait"]);
        // rows by where they end
        assert_eq!([0, 1, 4, 8].map(size_label), ["<100", "<1k", "<1M", "≥1G"]);
        assert_eq!([0, 1, 7].map(|r| Group::Length.label(r)), ["<3s", "<10s", "≥1h"]);
        assert_eq!(ticks(&[len(1), len(6), Facet::Size(4)]).labels(), ["100k–1M", "3s–10s 20m–1h"]);
        // the sides' ratio, upright or not
        let aspect = |w, h| Group::Aspect.label(Group::Aspect.row(&known(true, None, Some((w, h)))).unwrap());
        for (w, h, want) in [(1440, 1080, "4:3"), (1080, 1440, "4:3"), (1308, 980, "4:3"), (1920, 1080, "16:9"), (1080, 1920, "16:9"), (1366, 768, "16:9"), (6000, 4000, "3:2"), (3024, 3024, "1:1"), (1170, 2532, "wider"), (1280, 1024, "other")] {
            assert_eq!(aspect(w, h), want, "{w}×{h}");
        }
        assert_eq!(ticks(&[Facet::Media(Group::Aspect, 1), Facet::Media(Group::Aspect, 4)]).labels(), ["4:3 wider than 16:9"]);
        assert!(facet(&paths, &[5], &none, &medias).1.media_rows(Group::Resolution, &none).is_empty());
    }

    #[test]
    fn what_was_not_read_counts_as_at_most() {
        let paths: Vec<Item> = ["a.mov", "b.mov", "c.mp4", "d.mp4", "e.jpg"].iter().map(|p| (p.to_string(), false, 20, 0)).collect();
        let read = |secs| Known { what: What::Video, info: Some(crate::media::Media { secs: Some(secs), px: None }) };
        let unread = |video: bool| Known { what: if video { What::Video } else { What::Photo }, info: None };
        let medias = Medias::from([(0, read(5.0)), (1, read(50.0)), (2, unread(true)), (3, unread(true)), (4, unread(false))]);
        let (mov, short) = (Facet::Ext("mov".into()), Facet::Media(Group::Length, 1));
        let (hits, sum) = facet(&paths, &[0, 1, 2, 3, 4], &ticks(&[mov.clone(), short]), &medias);
        assert_eq!(hits, [0]);
        // the mp4 may be short, a photo can't
        assert_eq!(sum.exts.iter().map(|e| (e.0.as_str(), e.1)).collect::<Vec<_>>(), [("mp4", 2), ("mov", 1)]);
        assert!(sum.at_most(&Facet::Ext("mp4".into())) && !sum.at_most(&mov) && !sum.at_most(&Facet::Size(0)));
        // no length ticked: nothing depends on what they are
        let (_, sum) = facet(&paths, &[0, 1, 2, 3, 4], &ticks(&[mov]), &medias);
        assert!(!sum.at_most(&Facet::Ext("mp4".into())));
    }

    fn day(y: i32, m: u32, d: u32) -> i64 {
        use chrono::TimeZone;
        chrono::Local.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap().timestamp_millis()
    }

    #[test]
    fn ticks_add_up_in_a_group_and_narrow_across_groups() {
        let paths: Vec<Item> = vec![
            ("a.jpg".into(), false, 2_000_000, day(2024, 3, 31)),
            ("b.jpg".into(), false, 20, day(2024, 4, 1)),
            ("c.png".into(), false, 2_000_000, day(2023, 12, 31)),
            ("d.txt".into(), false, 20, 0),
        ];
        let all = [0, 1, 2, 3];
        let of = |f: &[Facet]| facet(&paths, &all, &ticks(f), &Medias::new());
        let (jpg, png) = (Facet::Ext("jpg".into()), Facet::Ext("png".into()));
        assert_eq!(of(&[jpg.clone(), png.clone()]).0, [0, 1, 2], "either extension");
        let (hits, sum) = of(&[jpg.clone(), png.clone(), Facet::Size(5)]);
        assert_eq!(hits, [0, 2], "and that size");
        assert_eq!((sum.sizes[5], sum.sizes[0]), (2, 1), "sizes count as if none were ticked");
        // dates: a year, one of its months, those without
        assert_eq!(of(&[Facet::Date(When::Year(2024))]).0, [0, 1]);
        let march = When::Month((2024 - 1970) * 12 + 2);
        assert_eq!(march.label(), "2024-03");
        assert_eq!(of(&[Facet::Date(When::Year(2024)), Facet::Date(march)]).0, [0], "a month narrows its year");
        assert_eq!(of(&[Facet::Date(march), Facet::Date(When::Year(2024))]).0, [0, 1], "the year takes all of it again");
        assert_eq!(of(&[Facet::Date(When::Unknown), Facet::Date(march)]).0, [0, 3]);
        // the rows: years, the open one with its months; what is ticked stays with 0 files
        let t = ticks(&[Facet::Date(march), png]);
        let (hits, sum) = facet(&paths, &all, &t, &Medias::new());
        assert!(hits.is_empty());
        assert_eq!(sum.date_rows(&t), [(When::Year(2024), 0), (march, 0), (When::Year(2023), 1)]);
        assert!(sum.exts.contains(&("png".into(), 0, 0)));
        assert_eq!(t.labels(), [".png", "2024-03"]);
        // in four: December in the newest quarter; the 31st, the 1st at their month's ends
        let (_, sum) = facet(&paths, &all, &Filters::default(), &Medias::new());
        assert_eq!(sum.date_steps(When::Year(2023)), [1, 0, 0, 0]);
        assert_eq!(sum.date_steps(When::Year(2024)), [0, 0, 1, 1]);
        assert_eq!((sum.date_steps(march), sum.date_steps(When::Month((2024 - 1970) * 12 + 3))), ([1, 0, 0, 0], [0, 0, 0, 1]));
        // one year only: its months at once
        let (_, sum) = facet(&paths, &[0, 1], &Filters::default(), &Medias::new());
        assert_eq!(sum.date_rows(&Filters::default()).len(), 3);
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// `cargo test --release bench_ -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_two_million() {
        let paths: Vec<Item> = (0..2_000_000).map(|i| (format!("dir{}/sub{}/some-file-name-{i}.txt", i % 997, i % 31), false, i as u64, 1_000_000_000_000 + i as i64 * 300_000)).collect();
        for q in ["", "file", "name-1999", "sub3 name"] {
            let t = Instant::now();
            let n = rank_text(&paths, q).len();
            println!("text {q:>12}: {n:>8} hits in {:?}", t.elapsed());
        }
        let all: Vec<usize> = (0..paths.len()).collect();
        let t = Instant::now();
        let sum = summarize(&paths, &all);
        println!("summary of {} files in {:?}", sum.files, t.elapsed());
        let t = Instant::now();
        let n = rank(&paths, "sfn19").len();
        println!("fuzzy sfn19: {n} hits in {:?}", t.elapsed());
        for q in ["*.txt", "sub3*/*-19??.txt", "/dir1/**/*.txt name", "*-1999.txt"] {
            let res = patterns(q, false).unwrap().unwrap();
            let t = Instant::now();
            let n = rank_patterns(&paths, &res).len();
            println!("pattern {q:>18}: {n:>8} hits in {:?}", t.elapsed());
        }
    }
}
