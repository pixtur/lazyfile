//! `:setup`: the programs lazyfile can use and a font with its icons: which are there, the
//! command that installs the others (shown, run only on Enter), and where this terminal
//! has its font setting. See `agentic/plans/setup.md`.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Ffmpeg,
    Poppler,
    Font,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Ffmpeg, Part::Poppler, Part::Font];

    pub fn name(self) -> &'static str {
        match self {
            Part::Ffmpeg => "ffmpeg",
            Part::Poppler => "poppler",
            Part::Font => "Nerd Font",
        }
    }

    /// What lazyfile does with it.
    pub fn what(self) -> &'static str {
        match self {
            Part::Ffmpeg => "pictures and lengths of videos",
            Part::Poppler => "pages of PDFs",
            Part::Font => "icons",
        }
    }

    pub fn site(self) -> &'static str {
        match self {
            Part::Ffmpeg => "ffmpeg.org/download.html",
            Part::Poppler => "poppler.freedesktop.org",
            Part::Font => "nerdfonts.com/font-downloads",
        }
    }
}

/// A package manager `:setup` knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manager {
    Brew,
    Pacman,
}

impl Manager {
    fn find() -> Option<Manager> {
        if cfg!(target_os = "macos") {
            on_path("brew").then_some(Manager::Brew)
        } else {
            (Path::new("/etc/arch-release").exists() && on_path("pacman")).then_some(Manager::Pacman)
        }
    }

    /// The command that installs `parts` (None: nothing to install).
    pub fn command(self, parts: &[Part]) -> Option<String> {
        let has = |p| parts.contains(&p);
        let programs: Vec<&str> = [Part::Ffmpeg, Part::Poppler].into_iter().filter(|p| has(*p)).map(Part::name).collect();
        let programs = programs.join(" ");
        let both = match self {
            Manager::Brew => [
                (!programs.is_empty()).then(|| format!("brew install {programs}")),
                has(Part::Font).then(|| "brew install --cask font-jetbrains-mono-nerd-font".to_string()),
            ],
            Manager::Pacman => {
                let font = if has(Part::Font) { "ttf-jetbrains-mono-nerd" } else { "" };
                let all = format!("{programs} {font}");
                [(!all.trim().is_empty()).then(|| format!("sudo pacman -S --needed {}", all.trim())), None]
            }
        };
        let both: Vec<String> = both.into_iter().flatten().collect();
        (!both.is_empty()).then(|| both.join(" && "))
    }
}

/// The popup: what was found when it opened (or after installing).
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub missing: Vec<Part>,
    pub manager: Option<Manager>,
    /// Over SSH: the font belongs on the computer in front of you, not here.
    pub remote: bool,
    pub terminal: Terminal,
    /// The second page: where the font is set.
    pub font_page: bool,
}

impl Setup {
    pub fn look() -> Setup {
        let remote = ["SSH_CONNECTION", "SSH_TTY"].iter().any(|v| std::env::var_os(v).is_some());
        let terminal = Terminal::find(|v| std::env::var(v).unwrap_or_default());
        let there = |p: Part| match p {
            Part::Ffmpeg => on_path("ffmpeg") && on_path("ffprobe"),
            Part::Poppler => on_path("pdftoppm") && on_path("pdfinfo"),
            Part::Font => remote || terminal == Terminal::App || font_dirs().iter().any(|d| has_nerd_font(d, 5)),
        };
        Setup { missing: Part::ALL.into_iter().filter(|p| !there(*p)).collect(), manager: Manager::find(), remote, terminal, font_page: false }
    }

    /// The terminal shows pictures as blocks only, whatever is installed here.
    pub fn no_pictures(&self) -> bool {
        self.terminal == Terminal::Apple
    }

    /// What Enter runs (None: nothing missing, or no package manager it knows).
    pub fn command(&self) -> Option<String> {
        self.manager?.command(&self.missing)
    }
}

/// Which terminals show pictures (docs/preview.md).
pub const PICTURES_PAGE: &str = "github.com/pixtur/lazyfile/blob/main/docs/preview.md#sharp-pictures";

/// `command` as it runs in the terminal: what it said stays until Enter. (Through `sh`,
/// whatever the user's shell is.)
pub fn in_terminal(command: &str) -> String {
    format!("sh -c '{command}; echo; printf \"Enter: back to lazyfile \"; read _'")
}

fn on_path(tool: &str) -> bool {
    let file = format!("{tool}{}", std::env::consts::EXE_SUFFIX);
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(&file).is_file()))
}

fn font_dirs() -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        vec![home.join("Library/Fonts"), "/Library/Fonts".into()]
    } else if cfg!(windows) {
        let local = dirs::data_local_dir().unwrap_or_default();
        vec![local.join("Microsoft/Windows/Fonts"), PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| "C:/Windows".into())).join("Fonts")]
    } else {
        vec![home.join(".local/share/fonts"), home.join(".fonts"), "/usr/share/fonts".into(), "/usr/local/share/fonts".into()]
    }
}

/// A font file below `dir` with "Nerd Font" in its name.
fn has_nerd_font(dir: &Path, depth: usize) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| match e.file_type() {
        Ok(t) if t.is_dir() => depth > 0 && has_nerd_font(&e.path(), depth - 1),
        _ => {
            let n = e.file_name().to_string_lossy().to_lowercase().replace([' ', '-', '_'], "");
            n.contains("nerdfont") && [".ttf", ".otf", ".ttc"].iter().any(|x| n.ends_with(x))
        }
    })
}

/// The terminal lazyfile runs in, as far as it says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    /// lazyfile.app, which brings the font along.
    App,
    Apple,
    ITerm,
    Konsole,
    Gnome,
    Windows,
    VsCode,
    Kitty,
    Alacritty,
    Other,
}

impl Terminal {
    /// From the environment. Programs started from Konsole inherit its variable, so those
    /// that name themselves come first.
    pub fn find(var: impl Fn(&str) -> String) -> Terminal {
        let set = |v: &str| !var(v).is_empty();
        if set("LAZYFILE_APP") {
            return Terminal::App;
        }
        match var("TERM_PROGRAM").as_str() {
            "Apple_Terminal" => return Terminal::Apple,
            "iTerm.app" => return Terminal::ITerm,
            "vscode" => return Terminal::VsCode,
            // (tmux, WezTerm, ghostty, …: what it runs in isn't told, or not known here)
            p if !p.is_empty() => return Terminal::Other,
            _ => {}
        }
        match var("TERM").as_str() {
            "xterm-kitty" => Terminal::Kitty,
            "alacritty" => Terminal::Alacritty,
            _ if set("ALACRITTY_WINDOW_ID") => Terminal::Alacritty,
            _ if set("WT_SESSION") => Terminal::Windows,
            _ if set("KONSOLE_VERSION") => Terminal::Konsole,
            _ if set("GNOME_TERMINAL_SCREEN") => Terminal::Gnome,
            _ => Terminal::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Terminal::App => "lazyfile.app",
            Terminal::Apple => "Terminal",
            Terminal::ITerm => "iTerm2",
            Terminal::Konsole => "Konsole",
            Terminal::Gnome => "GNOME Terminal",
            Terminal::Windows => "Windows Terminal",
            Terminal::VsCode => "VS Code",
            Terminal::Kitty => "kitty",
            Terminal::Alacritty => "Alacritty",
            Terminal::Other => "your terminal",
        }
    }

    /// The way to its font setting, step by step.
    pub fn steps(self) -> &'static [&'static str] {
        match self {
            Terminal::App => &["The app has its own font, with the icons:", "there is nothing to set."],
            Terminal::Apple => &["Terminal menu → Settings… → Profiles", "choose the profile you use → Text", "Font: Change… → JetBrainsMono Nerd Font"],
            Terminal::ITerm => &["iTerm2 menu → Settings… → Profiles", "choose the profile you use → Text", "Font: JetBrainsMono Nerd Font"],
            Terminal::Konsole => &["Settings → Edit Current Profile… → Appearance", "Font: Choose… → JetBrainsMono Nerd Font"],
            Terminal::Gnome => &["Menu → Preferences", "choose the profile you use → Text", "Custom font: JetBrainsMono Nerd Font"],
            Terminal::Windows => &["Settings (Ctrl+,) → Profiles: Defaults → Appearance", "Font face: JetBrainsMono Nerd Font → Save"],
            Terminal::VsCode => &["Settings → search for: terminal font family", "enter: JetBrainsMono Nerd Font"],
            Terminal::Kitty => &["in ~/.config/kitty/kitty.conf:", "font_family JetBrainsMono Nerd Font"],
            Terminal::Alacritty => &["in ~/.config/alacritty/alacritty.toml:", "[font]", "normal = { family = \"JetBrainsMono Nerd Font\" }"],
            Terminal::Other => &["in its settings, mostly under Profile or Appearance:", "the font JetBrainsMono Nerd Font"],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Part::*;

    #[test]
    fn only_what_is_missing_is_installed() {
        assert_eq!(Manager::Brew.command(&Part::ALL).unwrap(), "brew install ffmpeg poppler && brew install --cask font-jetbrains-mono-nerd-font");
        assert_eq!(Manager::Brew.command(&[Poppler]).unwrap(), "brew install poppler");
        assert_eq!(Manager::Brew.command(&[Font]).unwrap(), "brew install --cask font-jetbrains-mono-nerd-font");
        assert_eq!(Manager::Pacman.command(&Part::ALL).unwrap(), "sudo pacman -S --needed ffmpeg poppler ttf-jetbrains-mono-nerd");
        assert_eq!(Manager::Pacman.command(&[Font]).unwrap(), "sudo pacman -S --needed ttf-jetbrains-mono-nerd");
        assert_eq!(Manager::Pacman.command(&[Ffmpeg]).unwrap(), "sudo pacman -S --needed ffmpeg");
        for m in [Manager::Brew, Manager::Pacman] {
            assert_eq!(m.command(&[]), None);
            // (it goes into single quotes)
            assert!(!m.command(&Part::ALL).unwrap().contains('\''));
        }
    }

    #[test]
    fn nerd_fonts_are_found_by_their_file_names() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("TTF/more");
        std::fs::create_dir_all(&sub).unwrap();
        // (a folder's name, or another font, is none)
        std::fs::create_dir(d.path().join("NerdFont.ttf")).unwrap();
        std::fs::write(sub.join("JetBrainsMono-Regular.ttf"), "").unwrap();
        std::fs::write(sub.join("NerdFont-license.txt"), "").unwrap();
        assert!(!has_nerd_font(d.path(), 5));
        std::fs::write(sub.join("JetBrainsMonoNerdFont-Regular.ttf"), "").unwrap();
        assert!(has_nerd_font(d.path(), 5));
        assert!(!has_nerd_font(&d.path().join("nowhere"), 5));
    }

    #[test]
    fn the_terminal_by_what_it_says() {
        let find = |vars: &[(&str, &str)]| Terminal::find(|v| vars.iter().find(|(k, _)| *k == v).map(|(_, x)| x.to_string()).unwrap_or_default());
        assert_eq!(find(&[("TERM_PROGRAM", "Apple_Terminal"), ("TERM", "xterm-256color")]), Terminal::Apple);
        assert_eq!(find(&[("TERM_PROGRAM", "ghostty"), ("LAZYFILE_APP", "1")]), Terminal::App);
        assert_eq!(find(&[("KONSOLE_VERSION", "260400"), ("TERM", "xterm-256color")]), Terminal::Konsole);
        // started from Konsole: its variable is inherited
        assert_eq!(find(&[("KONSOLE_VERSION", "260400"), ("TERM", "xterm-kitty")]), Terminal::Kitty);
        assert_eq!(find(&[("KONSOLE_VERSION", "260400"), ("TERM_PROGRAM", "tmux")]), Terminal::Other);
        assert_eq!(find(&[]), Terminal::Other);
    }

    #[cfg(unix)]
    #[test]
    fn the_command_waits_for_enter_in_any_shell() {
        use std::io::Write;
        for shell in ["sh", "bash", "zsh", "fish"].into_iter().filter(|s| on_path(s)) {
            let mut c = std::process::Command::new(shell).arg("-c").arg(in_terminal("echo one && echo two")).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
            c.stdin.take().unwrap().write_all(b"\n").unwrap();
            let o = c.wait_with_output().unwrap();
            assert!(o.status.success(), "{shell}");
            assert_eq!(String::from_utf8_lossy(&o.stdout), "one\ntwo\n\nEnter: back to lazyfile ", "{shell}");
        }
    }
}
