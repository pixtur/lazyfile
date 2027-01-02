//! Catppuccin Mocha palette (as lazyissue; the grounds a step darker) and file icons.
use ratatui::style::Color;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

/// The grounds, each a step darker than Mocha has them, for more contrast: the main one is its
/// mantle, the footer's its crust.
pub const BASE: Color = Color::Rgb(0x18, 0x18, 0x25);
pub const MANTLE: Color = Color::Rgb(0x11, 0x11, 0x1b);
pub const SURFACE0: Color = Color::Rgb(0x31, 0x32, 0x44);
pub const SURFACE1: Color = Color::Rgb(0x45, 0x47, 0x5a);
pub const OVERLAY0: Color = Color::Rgb(0x6c, 0x70, 0x86);
pub const SUBTEXT: Color = Color::Rgb(0xa6, 0xad, 0xc8);
pub const TEXT: Color = Color::Rgb(0xcd, 0xd6, 0xf4);
pub const LAVENDER: Color = Color::Rgb(0xb4, 0xbe, 0xfe);
pub const BLUE: Color = Color::Rgb(0x89, 0xb4, 0xfa);
pub const SAPPHIRE: Color = Color::Rgb(0x74, 0xc7, 0xec);
pub const TEAL: Color = Color::Rgb(0x94, 0xe2, 0xd5);
pub const GREEN: Color = Color::Rgb(0xa6, 0xe3, 0xa1);
pub const YELLOW: Color = Color::Rgb(0xf9, 0xe2, 0xaf);
pub const PEACH: Color = Color::Rgb(0xfa, 0xb3, 0x87);
pub const RED: Color = Color::Rgb(0xf3, 0x8b, 0xa8);
pub const MAUVE: Color = Color::Rgb(0xcb, 0xa6, 0xf7);
pub const PINK: Color = Color::Rgb(0xf5, 0xc2, 0xe7);
/// Numbers in tables and JSON (peach is for what was looked for).
pub const NUMBER: Color = Color::Rgb(0xf2, 0xcd, 0xcd);

/// `a` mixed into `b` by `k` (1.0 = all `a`).
pub fn blend(a: Color, b: Color, k: f32) -> Color {
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
            let k = k.clamp(0.0, 1.0);
            let m = |x: u8, y: u8| (y as f32 + (x as f32 - y as f32) * k).round() as u8;
            Color::Rgb(m(r1, r2), m(g1, g2), m(b1, b2))
        }
        _ => {
            if k > 0.5 {
                a
            } else {
                b
            }
        }
    }
}

/// How colors are sent: as they are (24 bit), or the nearest of the terminal's 256.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    /// 256 in a terminal known to lack 24-bit color, else 24 bit.
    #[default]
    Auto,
    Truecolor,
    #[serde(rename = "256")]
    Palette,
}

impl ColorMode {
    /// Whether colors go out as the nearest of the 256.
    pub fn limited(self) -> bool {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        match self {
            ColorMode::Auto => lacks_truecolor(&var("TERM_PROGRAM"), &var("TERM_PROGRAM_VERSION"), &var("COLORTERM")),
            ColorMode::Truecolor => false,
            ColorMode::Palette => true,
        }
    }
}

/// macOS's Terminal before macOS 26 (version 464) reads a 24-bit color as several other
/// attributes: blinking, and wild grounds.
fn lacks_truecolor(program: &str, version: &str, colorterm: &str) -> bool {
    let version: u32 = version.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0);
    program == "Apple_Terminal" && version < 464 && !matches!(colorterm, "truecolor" | "24bit")
}

/// The nearest of the 256 colors: from the 6×6×6 cube or the gray ramp (the first 16 are
/// the user's own, so they're left out).
pub fn nearest_256(c: Color) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    let far = |(x, y, z): (u8, u8, u8)| {
        let d = |a: u8, b: u8| (a as i32 - b as i32).pow(2);
        d(r, x) + d(g, y) + d(b, z)
    };
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let step = |v: u8| (0..6).min_by_key(|&i| v.abs_diff(STEPS[i])).unwrap_or(0);
    let (i, j, k) = (step(r), step(g), step(b));
    let gray = ((r as u32 + g as u32 + b as u32) / 3).saturating_sub(3).min(235) as u8 / 10;
    let level = 8 + 10 * gray;
    if far((level, level, level)) < far((STEPS[i], STEPS[j], STEPS[k])) {
        Color::Indexed(232 + gray)
    } else {
        Color::Indexed((16 + 36 * i + 6 * j + k) as u8)
    }
}

/// A drawn frame, in the 256 colors.
pub fn limit_colors(buf: &mut ratatui::buffer::Buffer) {
    for cell in &mut buf.content {
        cell.fg = nearest_256(cell.fg);
        cell.bg = nearest_256(cell.bg);
    }
}

/// How icons are drawn: Nerd Font glyphs, emoji, or plain ASCII.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum IconStyle {
    #[default]
    Nerd,
    Emoji,
    Ascii,
}

impl IconStyle {
    /// As the config has it.
    pub fn name(self) -> &'static str {
        match self {
            IconStyle::Nerd => "nerd",
            IconStyle::Emoji => "emoji",
            IconStyle::Ascii => "ascii",
        }
    }
}

/// The style now (an [`IconStyle`] as a number): the icons question changes it.
static STYLE: AtomicU8 = AtomicU8::new(IconStyle::Nerd as u8);

/// `LF_NO_ICONS`: plain ones, whatever the config says.
pub fn no_icons() -> bool {
    static SET: OnceLock<bool> = OnceLock::new();
    *SET.get_or_init(|| std::env::var("LF_NO_ICONS").is_ok())
}

pub fn set_icon_style(s: IconStyle) {
    STYLE.store(s as u8, Ordering::Relaxed);
}

pub fn icon_style() -> IconStyle {
    match STYLE.load(Ordering::Relaxed) {
        _ if no_icons() => IconStyle::Ascii,
        s if s == IconStyle::Emoji as u8 => IconStyle::Emoji,
        s if s == IconStyle::Ascii as u8 => IconStyle::Ascii,
        _ => IconStyle::Nerd,
    }
}

/// A folder, a picture and a note in the Nerd Font, for the question whether they show.
pub const NERD_SAMPLE: [&str; 3] = ["\u{f07b}", "\u{f03e}", "\u{f001}"];

/// What kind of file this is, by extension: decides icon, color and preview.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Dir,
    Image,
    Video,
    Audio,
    Pdf,
    Archive,
    Code,
    Text,
    Doc,
    Exec,
    Other,
}

pub fn kind_of(name: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Dir;
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "svg" | "heic" | "heif" | "avif" | "tga" | "exr" | "hdr" | "qoi" | "jp2" | "j2k" | "j2c" | "jpx" | "jpf" | "jph" | "dcm" | "dicom" => Kind::Image,
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg" => Kind::Video,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "wma" => Kind::Audio,
        "pdf" => Kind::Pdf,
        "zip" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "7z" | "rar" | "zst" | "deb" | "rpm" | "iso" | "dmg" => Kind::Archive,
        "rs" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs" | "go" | "py" | "js" | "ts" | "tsx" | "jsx" | "java" | "kt" | "swift" | "rb" | "php" | "lua"
        | "sh" | "zsh" | "bash" | "fish" | "ps1" | "hlsl" | "glsl" | "wgsl" | "css" | "scss" | "html" | "htm" | "vue" | "svelte" | "sql" | "zig"
        | "nim" | "dart" | "ex" | "exs" | "hs" | "ml" | "clj" | "scala" | "r" | "jl" => Kind::Code,
        "txt" | "md" | "markdown" | "rst" | "log" | "csv" | "tsv" | "json" | "jsonl" | "toml" | "yaml" | "yml" | "xml" | "ini" | "cfg" | "conf"
        | "lock" | "env" | "gitignore" | "editorconfig" => Kind::Text,
        "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp" | "rtf" | "epub" | "fig" | "psd" | "blend" | "afdesign" => Kind::Doc,
        "exe" | "msi" | "appimage" | "bin" | "run" => Kind::Exec,
        _ => Kind::Other,
    }
}

/// A family of file colors: one hue, from strong to light.
struct Family {
    strong: Color,
    medium: Color,
    light: Color,
}

/// Media (video, sound, pictures): pink.
const MEDIA: Family = Family { strong: Color::Rgb(0xee, 0x72, 0xb8), medium: Color::Rgb(0xf2, 0x9c, 0xd2), light: Color::Rgb(0xf5, 0xc6, 0xe6) };
/// Text (prose, data, settings): green.
const WORDS: Family = Family { strong: Color::Rgb(0x7c, 0xd6, 0x74), medium: Color::Rgb(0xa6, 0xe3, 0xa1), light: Color::Rgb(0xcb, 0xea, 0xc4) };
/// Code: blue, toward cyan (folders have the plain blue).
const CODE: Family = Family { strong: Color::Rgb(0x45, 0xb4, 0xe8), medium: Color::Rgb(0x7c, 0xc8, 0xee), light: Color::Rgb(0xb2, 0xdf, 0xf3) };
/// Archives and disk images: orange.
const PACKED: Family = Family { strong: Color::Rgb(0xf5, 0x93, 0x5a), medium: Color::Rgb(0xfa, 0xb3, 0x87), light: Color::Rgb(0xf8, 0xd0, 0xb2) };
/// Documents (PDF, office): red.
const PAPERS: Family = Family { strong: Color::Rgb(0xf0, 0x6e, 0x88), medium: Color::Rgb(0xf3, 0x96, 0xab), light: Color::Rgb(0xf2, 0xbd, 0xc8) };

/// The color of a kind of file: its family's middle shade ([`file_color`] picks the shade
/// by the extension).
pub fn kind_color(k: Kind) -> Color {
    match k {
        Kind::Dir => BLUE,
        Kind::Image => MEDIA.medium,
        Kind::Video | Kind::Audio => MEDIA.strong,
        Kind::Pdf => PAPERS.strong,
        Kind::Archive => PACKED.strong,
        Kind::Code => CODE.medium,
        Kind::Text => WORDS.medium,
        Kind::Doc => PAPERS.medium,
        Kind::Exec => YELLOW,
        Kind::Other => SUBTEXT,
    }
}

/// The color of a file's icon: its kind's family (media pink, text green, code blue,
/// archives orange, documents red), strong to light by what it is: video and sound
/// strong, photos medium, GIFs and drawings light; compiled languages strong, scripts
/// medium, shell and markup light; prose strong, data medium, settings and logs light.
pub fn file_color(name: &str, kind: Kind) -> Color {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let e = ext.as_str();
    match kind {
        Kind::Video | Kind::Audio => MEDIA.strong,
        Kind::Image if matches!(e, "gif" | "svg" | "ico") => MEDIA.light,
        Kind::Image => MEDIA.medium,
        Kind::Code if matches!(e, "sh" | "zsh" | "bash" | "fish" | "ps1" | "html" | "htm" | "css" | "scss") => CODE.light,
        Kind::Code if matches!(e, "py" | "js" | "ts" | "tsx" | "jsx" | "rb" | "php" | "lua" | "ex" | "exs" | "clj" | "r" | "jl" | "sql" | "vue" | "svelte") => CODE.medium,
        Kind::Code => CODE.strong,
        Kind::Text if matches!(e, "txt" | "md" | "markdown" | "rst") => WORDS.strong,
        Kind::Text if matches!(e, "csv" | "tsv" | "json" | "jsonl" | "xml" | "yaml" | "yml") => WORDS.medium,
        Kind::Text => WORDS.light,
        Kind::Archive if matches!(e, "iso" | "dmg" | "deb" | "rpm") => PACKED.light,
        Kind::Archive => PACKED.strong,
        // design files are pictures in the making
        Kind::Doc if matches!(e, "psd" | "fig" | "blend" | "afdesign") => MEDIA.strong,
        Kind::Doc if matches!(e, "rtf" | "epub") => PAPERS.light,
        k => kind_color(k),
    }
}

/// The icon of a file or folder. Some well-known names get their own.
pub fn file_icon(name: &str, kind: Kind) -> &'static str {
    match icon_style() {
        IconStyle::Ascii => match kind {
            Kind::Dir => "/",
            _ => " ",
        },
        IconStyle::Emoji => match kind {
            Kind::Dir => "📁",
            Kind::Image => "🖼️",
            Kind::Video => "🎬",
            Kind::Audio => "🎵",
            Kind::Pdf => "📕",
            Kind::Archive => "📦",
            Kind::Code => "📜",
            Kind::Text => "📄",
            Kind::Doc => "📘",
            Kind::Exec => "⚙️",
            Kind::Other => "📄",
        },
        IconStyle::Nerd => {
            let lower = name.to_ascii_lowercase();
            let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
            match (kind, lower.as_str(), ext) {
                (Kind::Dir, ".git", _) => "\u{e5fb}",
                (Kind::Dir, "node_modules", _) => "\u{e5fa}",
                (Kind::Dir, _, _) => "\u{f07b}",
                (_, "cargo.toml" | "cargo.lock", _) => "\u{e7a8}",
                (_, "license" | "license.md" | "license.txt", _) => "\u{f02d}",
                (_, "dockerfile", _) => "\u{f308}",
                (_, _, "rs") => "\u{e7a8}",
                (_, _, "py") => "\u{e73c}",
                (_, _, "js" | "jsx") => "\u{e74e}",
                (_, _, "ts" | "tsx") => "\u{e628}",
                                (_, _, "md" | "markdown") => "\u{e73e}",
                (_, _, "json" | "jsonl") => "\u{e60b}",
                (_, _, "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf") => "\u{e615}",
                (_, _, "sh" | "zsh" | "bash" | "fish") => "\u{f489}",
                (_, _, "html" | "htm") => "\u{e736}",
                (_, _, "css" | "scss") => "\u{e749}",
                (Kind::Image, _, _) => "\u{f03e}",
                (Kind::Video, _, _) => "\u{f03d}",
                (Kind::Audio, _, _) => "\u{f001}",
                (Kind::Pdf, _, _) => "\u{f1c1}",
                (Kind::Archive, _, _) => "\u{f410}",
                (Kind::Code, _, _) => "\u{f121}",
                (Kind::Text, _, _) => "\u{f15c}",
                (Kind::Doc, _, _) => "\u{f1c2}",
                (Kind::Exec, _, _) => "\u{f489}",
                (Kind::Other, _, _) => "\u{f016}",
            }
        }
    }
}

/// Signs that fill a cell but for a small corner, to round a ground: top left, top right, low
/// left, low right. Only where the terminal is known to draw them itself or to have them in a
/// font ("Symbols for Legacy Computing"); elsewhere corners are square.
pub fn corners() -> Option<[&'static str; 4]> {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    let known = *KNOWN.get_or_init(|| cfg!(test) || draws_corners(|name| std::env::var(name).unwrap_or_default()));
    (known && icon_style() == IconStyle::Nerd).then_some(["\u{1fb41}", "\u{1fb4c}", "\u{1fb52}", "\u{1fb5d}"])
}

fn draws_corners(var: impl Fn(&str) -> String) -> bool {
    use crate::setup::Terminal::*;
    match crate::setup::Terminal::find(&var) {
        App | Konsole | Gnome | Kitty => true,
        Other => matches!(var("TERM_PROGRAM").to_lowercase().as_str(), "ghostty" | "wezterm") || ["foot", "xterm-ghostty"].iter().any(|t| var("TERM").starts_with(t)),
        _ => false,
    }
}

pub struct Icons {
    pub search: &'static str,
    pub filter: &'static str,
    pub link: &'static str,
    pub warn: &'static str,
    /// The pointed end of a tab (the space's name in the list's title).
    pub point: &'static str,
    /// The ends of a capsule around a number.
    pub caps: [&'static str; 2],
    /// An external drive (a USB stick, a card, a disk), before its name in the path.
    pub drive: &'static str,
    /// Ejects the drive (clickable).
    pub eject: &'static str,
    /// A bookmark, and a folder that could be one (clickable).
    pub star: &'static str,
    pub no_star: &'static str,
}

const NERD: Icons = Icons {
    search: "\u{f422}",
    filter: "\u{f422}",
    link: "\u{f0337}", // (a level chain; f0c1 leans)
    warn: "\u{f071}",
    point: "\u{e0b0}",
    caps: ["\u{e0b6}", "\u{e0b4}"],
    drive: "\u{f287}",
    eject: "\u{f052}",
    star: "\u{f005}",
    no_star: "\u{f006}",
};

const PLAIN: Icons = Icons { search: "/", filter: ">", link: "@", warn: "!", point: "▌", caps: ["▐", "▌"], drive: "", eject: "⏏", star: "★", no_star: "☆" };

pub fn icons() -> &'static Icons {
    if icon_style() == IconStyle::Nerd { &NERD } else { &PLAIN }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_extension() {
        assert_eq!(kind_of("a.PNG", false), Kind::Image);
        assert_eq!(kind_of("movie.mkv", false), Kind::Video);
        assert_eq!(kind_of("main.rs", false), Kind::Code);
        assert_eq!(kind_of("README", false), Kind::Other);
        assert_eq!(kind_of("photos.jpg", true), Kind::Dir);
    }

    #[test]
    fn only_the_old_macos_terminal_lacks_truecolor() {
        assert!(lacks_truecolor("Apple_Terminal", "455.1", ""));
        assert!(lacks_truecolor("Apple_Terminal", "", ""));
        assert!(!lacks_truecolor("Apple_Terminal", "464", ""));
        assert!(!lacks_truecolor("Apple_Terminal", "455.1", "truecolor"));
        assert!(!lacks_truecolor("iTerm.app", "3.5", ""));
        assert!(!lacks_truecolor("", "", ""));
    }

    #[test]
    fn corners_are_round_only_where_they_show() {
        let on = |set: &[(&str, &str)]| draws_corners(|n| set.iter().find(|s| s.0 == n).map_or(String::new(), |s| s.1.into()));
        assert!(on(&[("KONSOLE_VERSION", "260400"), ("TERM", "xterm-256color")]));
        assert!(on(&[("TERM_PROGRAM", "WezTerm")]) && on(&[("TERM", "xterm-kitty")]));
        assert!(!on(&[("TERM_PROGRAM", "Apple_Terminal"), ("TERM", "xterm-256color")]));
        assert!(!on(&[("KONSOLE_VERSION", "260400"), ("TERM", "alacritty")]) && !on(&[]));
    }

    #[test]
    fn nearest_of_256() {
        assert_eq!(nearest_256(Color::Rgb(255, 0, 0)), Color::Indexed(196));
        assert_eq!(nearest_256(Color::Rgb(0, 0, 0)), Color::Indexed(16));
        assert_eq!(nearest_256(Color::Rgb(255, 255, 255)), Color::Indexed(231));
        assert_eq!(nearest_256(Color::Rgb(8, 8, 8)), Color::Indexed(232));
        assert_eq!(nearest_256(Color::Rgb(238, 238, 238)), Color::Indexed(255));
        assert_eq!(nearest_256(Color::Reset), Color::Reset);
        // the grounds stay apart
        let grounds = [MANTLE, BASE, SURFACE0, SURFACE1].map(nearest_256);
        assert_eq!(grounds, [233, 234, 237, 239].map(Color::Indexed));
    }

    #[test]
    fn a_limited_frame_has_no_rgb() {
        let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 3, 1));
        buf.set_string(0, 0, "abc", ratatui::style::Style::new().fg(TEXT).bg(BASE));
        limit_colors(&mut buf);
        assert!(buf.content.iter().all(|c| matches!((c.fg, c.bg), (Color::Indexed(_), Color::Indexed(_)))));
    }

    #[test]
    fn blend_ends() {
        assert_eq!(blend(TEXT, BASE, 1.0), TEXT);
        assert_eq!(blend(TEXT, BASE, 0.0), BASE);
    }
}
