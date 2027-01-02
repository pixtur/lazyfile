use super::*;
use ratatui::crossterm::event::KeyEventState;

pub fn key(code: KeyCode) -> KeyEvent {
    KeyEvent { code, modifiers: KeyModifiers::NONE, kind: ratatui::crossterm::event::KeyEventKind::Press, state: KeyEventState::NONE }
}

pub fn ch(c: char) -> KeyEvent {
    let mut k = key(KeyCode::Char(c));
    if c.is_uppercase() {
        k.modifiers = KeyModifiers::SHIFT;
    }
    k
}

pub fn fixture() -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    for f in ["alpha.txt", "beta.rs", "Cargo.toml", ".hidden"] {
        std::fs::write(root.join(f), "x").unwrap();
    }
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
    // the tests were written with hidden files hidden, and for the commander keys
    let cfg = Config { show_hidden: false, keys: "commander".into(), ..Config::default() };
    let app = App::new(cfg, root, test_env(d.path()));
    (d, app)
}

/// Wait until the search has listed everything and has hits.
pub fn wait_search(app: &mut App) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
        app.tick();
        if let Mode::Search(s) = &mut app.mode {
            s.refresh();
            if s.done && !s.hits.is_empty() {
                return;
            }
        }
    }
}

/// The folder the fixture's app starts in.
pub fn root(d: &tempfile::TempDir) -> PathBuf {
    d.path().join("root")
}

/// Trash, journal and undo stack in `<tmp>/side`, no watcher.
pub fn test_env(tmp: &Path) -> Env {
    let side = tmp.join("side");
    Env {
        trash: Arc::new(ops::FolderTrash::new(side.join("trash"))),
        journal: Some(side.join("journal.jsonl")),
        undo: Some(side.join("undo.json")),
        bookmarks: Some(side.join("bookmarks.json")),
        sizes: Some(side.join("sizes.json")),
        index_dir: Some(side.join("index")),
        watch: false,
        config: Some(side.join("config.toml")),
        session: Some(side.join("session.json")),
        folders: None,
        hashes: None,
        thumbs: None,
        collections: Some(side.join("collections")),
    }
}

/// Wait until the worker has finished everything sent.
pub fn settle(app: &mut App) {
    let t = Instant::now();
    while app.pending > 0 && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(50)) {
            app.on_msg(m);
        }
    }
    assert_eq!(app.pending, 0, "worker timed out");
}

fn names(app: &App) -> Vec<String> {
    app.view.iter().map(|&i| app.entries[i].name.clone()).collect()
}

#[cfg(unix)]
#[test]
fn the_command_line_runs_here_and_the_list_shows_what_it_made() {
    let (d, mut app) = fixture();
    app.on_key(ch(':'));
    assert!(app.cmd_shown && matches!(app.mode, Mode::Command));
    for c in "!touch made.txt && echo ok".chars() {
        app.on_key(ch(c));
    }
    assert!(names(&app).iter().all(|n| n != "made.txt"), "typing goes into the row, not the filter");
    app.on_key(key(KeyCode::Enter));
    let t = Instant::now();
    while (app.cmd.running() || app.cmd.run.is_none()) && t.elapsed() < Duration::from_secs(10) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let r = app.cmd.run.as_ref().unwrap();
    assert_eq!((r.status.clone(), r.lines.clone()), (crate::command::Status::Exited(0), vec!["ok".to_string()]));
    assert!(root(&d).join("made.txt").exists());
    assert!(names(&app).contains(&"made.txt".to_string()), "the folder is read again");
    assert_eq!(app.cmd.input.text(), "", "the row is cleared, the command in the history");
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.cmd.input.text(), "!touch made.txt && echo ok");
    // Alt+Enter: handed to the main loop, to run with the terminal
    app.cmd.input.set("!htop");
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
    assert_eq!(app.shell.as_ref().map(|(c, _)| c.as_str()), Some("htop"));
    // Esc leaves the row; Esc again hides it
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal) && app.cmd_shown);
    app.on_key(key(KeyCode::Esc));
    assert!(!app.cmd_shown);
}

#[test]
fn the_free_space_of_this_drive_shows_bottom_left() {
    let (_d, mut app) = fixture();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
    // read in a thread: the first frames may come before the answer
    let mut screen = Vec::new();
    for _ in 0..100 {
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        screen = term.backend().buffer().content.chunks(140).map(|r| r.iter().map(|c| c.symbol()).collect::<String>()).collect();
        if screen.iter().any(|l| l.contains(" free ")) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let row = screen.iter().find(|l| l.contains(" free ")).unwrap_or_else(|| panic!("{}", screen.join("\n")));
    // on the list's bottom rule, left of the order
    assert!(row.contains("─ ") && row.find(" free ") < row.find("by name"), "{row}");
}

#[test]
fn after_trashing_the_focus_goes_to_the_next_whichever_way_you_went() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for n in ["photo-001.jpg", "photo-002.jpg", "photo-003.jpg", "photo-004.jpg", "photo-005.jpg", "photo-006.jpg"] {
        std::fs::write(r.join(n), "x").unwrap();
    }
    app.reload();
    let at = |app: &App| app.focused().map(|e| e.name.clone()).unwrap_or_default();
    type_text(&mut app, "photo-005");
    app.on_key(key(KeyCode::Esc));
    assert_eq!(at(&app), "photo-005.jpg");
    // going up: the one below all the same
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Up));
    assert_eq!(at(&app), "photo-003.jpg");
    app.on_key(key(KeyCode::Delete));
    settle(&mut app);
    assert_eq!(at(&app), "photo-004.jpg", "gone up: the next one");
    app.on_key(key(KeyCode::Down));
    assert_eq!(at(&app), "photo-005.jpg");
    app.on_key(key(KeyCode::Delete));
    settle(&mut app);
    assert_eq!(at(&app), "photo-006.jpg", "gone down: the next one");
}

fn c_sides(app: &App) -> (PathBuf, PathBuf) {
    let Mode::Compare(c) = &app.mode else { panic!() };
    (c.left.clone(), c.right.clone())
}

#[test]
fn up_goes_back_through_the_command_history() {
    let (_d, mut app) = fixture();
    app.cmd.history = vec!["!ls".into(), "hidden".into(), "compare".into()];
    app.on_key(ch(':'));
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.cmd.input.text(), "compare");
    // "compare" names a command, yet ↑ goes on back
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.cmd.input.text(), "hidden");
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.cmd.input.text(), "!ls");
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.cmd.input.text(), "hidden");
}

#[test]
fn a_click_runs_a_command_from_the_list() {
    let (_d, mut app) = fixture();
    app.on_key(ch(':'));
    // (browsing, it is far down: typed, it is near the top)
    for c in "comp".chars() {
        app.on_key(ch(c));
    }
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 40)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let &(r, _) = app.hits.commands.iter().find(|(_, n)| *n == "compare").expect("listed");
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 2, row: r.y, modifiers: KeyModifiers::NONE });
    // ran: one list, so it says why not
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("select two files")), "{:?}", app.message);
    assert!(!matches!(app.mode, Mode::Command));
    assert_eq!(app.cmd.used.last().map(String::as_str), Some("compare"));
}

#[test]
fn a_click_focuses_a_row_of_the_compare_view_the_wheel_does_not() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    for i in 0..20 {
        std::fs::write(a.join(format!("file-{i:02}.txt")), "x").unwrap();
    }
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let t0 = Instant::now();
    while matches!(&app.mode, Mode::Compare(c) if c.outcome.is_none()) && t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let l = app.hits.list;
    let wheel = |kind| MouseEvent { kind, column: l.x + 3, row: l.y + 2, modifiers: KeyModifiers::NONE };
    // (all rows in view: nothing to scroll)
    app.on_mouse(wheel(MouseEventKind::ScrollDown));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.cursor == 0 && c.offset == 0));
    // a click focuses that row
    app.on_mouse(wheel(MouseEventKind::Down(MouseButton::Left)));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.cursor == 2));
    // f: remembered for the next compare
    app.on_key(ch('f'));
    assert_eq!(app.compare_show, Show::All);
}

#[test]
fn down_chooses_from_the_command_list() {
    let (_d, mut app) = fixture();
    app.cmd.used("compare");
    app.on_key(ch(':'));
    // ↓: the first of the list, the last used; Enter runs it
    app.on_key(key(KeyCode::Down));
    assert!(app.cmd.listing && app.cmd.pick == 0);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Enter));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("select two files")), "{:?}", app.message);
    // ↑ at the top stays there (leaving showed the last output, or an empty panel)
    app.on_key(ch(':'));
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Up));
    assert!(app.cmd.listing && app.cmd.pick == 0);
}

#[test]
fn the_next_pairs_differences_are_asked_ahead() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    for i in 0..6 {
        std::fs::write(a.join(format!("f{i}.txt")), format!("left {i}\n")).unwrap();
        std::fs::write(b.join(format!("f{i}.txt")), format!("right {i}\n")).unwrap();
    }
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) && !matches!(&app.mode, Mode::Compare(c) if c.diffs.len() >= 4) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    // the focused one and the next ones, before moving there
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert!(["f0.txt", "f1.txt", "f2.txt", "f3.txt"].iter().all(|n| c.diffs.contains_key(*n)), "{:?}", c.diffs.keys());
}

#[test]
fn a_folder_compared_against_its_snapshot() {
    use crate::compare::State;
    let (d, mut app) = fixture();
    let r = root(&d);
    let live = r.join("install");
    std::fs::create_dir_all(live.join("bin")).unwrap();
    std::fs::write(live.join("bin/tool.dll"), "original").unwrap();
    std::fs::write(live.join("gone.txt"), "x").unwrap();
    std::fs::write(live.join("same.txt"), "same").unwrap();
    let snap = r.join("install.ncdu.json");
    crate::snapshot::write(&live, &snap, &mut |_| {}).unwrap();
    // then: one file changed in place (same size, same date), one gone, one new
    let when = std::fs::metadata(live.join("bin/tool.dll")).unwrap().modified().unwrap();
    std::fs::write(live.join("bin/tool.dll"), "modified").unwrap();
    std::fs::File::options().write(true).open(live.join("bin/tool.dll")).unwrap().set_modified(when).unwrap();
    std::fs::remove_file(live.join("gone.txt")).unwrap();
    std::fs::write(live.join("new.txt"), "n").unwrap();
    // the snapshot opens like a folder
    app.reload();
    let row = app.view.iter().position(|&i| app.entries[i].name == "install.ncdu.json").unwrap();
    app.cursor = row;
    app.on_key(key(KeyCode::Right));
    assert_eq!(app.cwd, snap, "inside the snapshot");
    assert!(app.entries.iter().any(|e| e.name == "bin" && e.is_dir) && app.entries.iter().any(|e| e.name == "gone.txt"));
    // compared: the live folder on the left, the snapshot on the right
    app.go_to(&live);
    app.open_panel(&snap);
    app.start_compare();
    let t0 = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()) && t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let Mode::Compare(c) = &app.mode else { panic!("comparing") };
    let rows: Vec<(String, State)> = c.outcome.as_ref().unwrap().rows.iter().map(|r| (r.rel.clone(), r.state)).collect();
    assert!(rows.contains(&("bin/tool.dll".into(), State::Differs)), "changed in place: the checksum tells: {rows:?}");
    assert!(rows.contains(&("same.txt".into(), State::Same)), "{rows:?}");
    assert!(rows.contains(&("gone.txt".into(), State::Right)), "{rows:?}");
    assert!(rows.contains(&("new.txt".into(), State::Left)), "{rows:?}");
    // no syncing into or out of a snapshot
    app.on_key(ch('c'));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.asking.is_none()));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("read-only")));
}

#[test]
fn a_file_on_one_side_previews_as_in_the_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(b.join("notes.txt"), "a line only the right has").unwrap();
    std::fs::write(a.join("both.txt"), "one").unwrap();
    std::fs::write(b.join("both.txt"), "two!").unwrap();
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let t0 = Instant::now();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 14)).unwrap();
    let shown = |term: &ratatui::Terminal<ratatui::backend::TestBackend>| term.backend().buffer().content.iter().map(|c| c.symbol()).collect::<String>();
    loop {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
        if let Mode::Compare(c) = &mut app.mode
            && let Some(o) = &c.outcome
            && let Some(i) = c.view.iter().position(|&i| o.rows[i].rel == "notes.txt")
            && c.cursor != i
        {
            c.cursor = i;
            app.on_key(key(KeyCode::Null));
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        if shown(&term).contains("a line only the right has") || t0.elapsed() > Duration::from_secs(5) {
            break;
        }
    }
    assert!(shown(&term).contains("a line only the right has"), "the right one's text, in the side pane");
    assert!(matches!(app.mode, Mode::Compare(_)));
}

#[test]
fn a_sync_copies_as_proposed_or_set_and_compares_again() {
    use crate::compare::{Dir, State};
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(a.join("sub")).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("only-left.txt"), "l").unwrap();
    std::fs::write(a.join("sub/deep.txt"), "deep").unwrap();
    std::fs::write(b.join("only-right.txt"), "r").unwrap();
    std::fs::write(b.join("keep-mine.txt"), "mine").unwrap();
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let pump = |app: &mut App, until: &dyn Fn(&App) -> bool| {
        let t0 = Instant::now();
        while !until(app) && t0.elapsed() < Duration::from_secs(5) {
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
    };
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()));
    // proposed: what's on one side goes across, both ways; nothing chosen yet
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    assert_eq!(c.plan(true), [(2, 5, 0), (2, 5, 0)]);
    assert_eq!(c.plan(false), [(0, 0, 0), (0, 0, 0)]);
    // c with nothing chosen chooses all; any other key: as before
    app.on_key(ch('c'));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.asking.is_some() && c.chosen.len() == 4));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.asking.is_none() && c.chosen.is_empty()));
    // a: all; Space on keep-mine.txt: not that one
    app.on_key(ch('a'));
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    c.cursor = c.view.iter().position(|&i| c.outcome.as_ref().unwrap().rows[i].rel == "keep-mine.txt").unwrap();
    app.on_key(ch(' '));
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert!(!c.chosen.contains("keep-mine.txt") && c.chosen.len() == 3);
    let row = c.outcome.as_ref().unwrap().rows.iter().find(|r| r.rel == "keep-mine.txt").unwrap();
    assert_eq!(c.dir(row), Dir::ToLeft, "its direction stays, it's just not chosen");
    app.on_key(ch('c'));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.asking.as_ref().is_some_and(|q| q.contains("▶ 2") && q.contains("◀ 1"))));
    app.on_key(ch('y'));
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if !c.syncing && c.outcome.is_some()) && app.pending == 0);
    assert_eq!(std::fs::read_to_string(b.join("sub/deep.txt")).unwrap(), "deep");
    assert!(b.join("only-left.txt").exists() && a.join("only-right.txt").exists());
    assert!(!a.join("keep-mine.txt").exists(), "left as it is");
    // compared again: only what was left
    let Mode::Compare(c) = &app.mode else { panic!() };
    let left: Vec<(String, State)> = c.view.iter().map(|&i| &c.outcome.as_ref().unwrap().rows[i]).map(|r| (r.rel.clone(), r.state)).collect();
    assert_eq!(left, vec![("keep-mine.txt".to_string(), State::Right)]);
    // chosen to go over a file on the other side: that one crossed out
    std::fs::write(b.join("keep-mine.txt"), "mine, edited").unwrap();
    std::fs::write(a.join("keep-mine.txt"), "older").unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(86_400);
    std::fs::File::options().write(true).open(a.join("keep-mine.txt")).unwrap().set_modified(old).unwrap();
    app.on_key(key(KeyCode::F(5)));
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()));
    app.on_key(ch('a'));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer();
    let crossed: String = buf.content.iter().filter(|c| c.modifier.contains(ratatui::style::Modifier::CROSSED_OUT)).map(|c| c.symbol()).collect();
    assert!(crossed.contains("keep-mine.txt"), "the left one, replaced by the newer right one: {crossed:?}");
    app.on_key(ch('a'));
    // one undo takes the whole sync back (the last sync, before this)
    assert_eq!(app.undo.last().map(|b| b.label.as_str()), Some("Sync 3 items"));
    app.on_key(ch('u'));
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if !c.syncing && c.outcome.is_some()) && app.pending == 0);
    assert!(!b.join("sub").exists() && !b.join("only-left.txt").exists() && !a.join("only-right.txt").exists());
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!(c.view.len(), 4, "all as before, compared again");
}

#[test]
fn the_command_panel_has_recent_here_then_every_area() {
    use crate::app::CmdRow;
    let (_d, mut app) = fixture();
    let heads = |app: &App| -> Vec<&str> { app.cmd_rows().iter().filter_map(|r| if let CmdRow::Head(h) = r { Some(*h) } else { None }).collect() };
    // nothing run yet: no recent; what fits the focus, then every area in order
    let h = heads(&app);
    assert_ne!(h[0], "recent");
    let areas: Vec<&str> = crate::keymap::Area::ALL.iter().map(|a| a.title()).collect();
    assert!(h.ends_with(&areas), "{h:?}");
    // every command can be found by browsing (the nine bookmarks: one row), and every note
    let rows = app.cmd_rows();
    for a in crate::keymap::ACTIONS.iter().filter(|a| !a.name.starts_with("bookmark_") || a.name == "bookmark_1") {
        assert!(rows.iter().any(|r| matches!(r, CmdRow::Cmd(c) if c.name == a.name)), "{} missing", a.name);
    }
    assert_eq!(rows.iter().filter(|r| matches!(r, CmdRow::Note(_))).count(), crate::keymap::NOTES.len());
    // what fits comes under "here"
    let ctx = app.context();
    let here_at = rows.iter().position(|r| matches!(r, CmdRow::Head("here"))).expect("something fits the focus");
    let here: Vec<&str> = rows[here_at + 1..].iter().map_while(|r| if let CmdRow::Cmd(a) = r { Some(a.name) } else { None }).collect();
    assert!(!here.is_empty() && here.iter().all(|n| crate::command::find(n).unwrap().fits(&ctx)), "{here:?}");
    // run from the line: first, under "recent", the last one first
    app.cmd.used("compare");
    app.cmd.used("swap_sides");
    assert_eq!(heads(&app)[0], "recent");
    let names: Vec<&str> = app.cmd_list().iter().take(2).map(|a| a.name).collect();
    assert_eq!(names, ["swap_sides", "compare"]);
    app.cmd.used("compare");
    assert_eq!(app.cmd_list()[0].name, "compare");
    // typing: the matches, then the notes that say it
    app.cmd.input.set("eject");
    let rows = app.cmd_rows();
    assert!(rows.iter().any(|r| matches!(r, CmdRow::Note(n) if n.what.contains("eject"))));
}

#[test]
fn compare_shows_how_the_two_panels_differ() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // only with two panels
    app.start_compare();
    assert!(matches!(app.mode, Mode::Normal) && app.message.as_ref().is_some_and(|m| m.0.contains("select two files")));
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("same.txt"), "x").unwrap();
    std::fs::copy(a.join("same.txt"), b.join("same.txt")).unwrap();
    let t = std::fs::metadata(a.join("same.txt")).unwrap().modified().unwrap();
    std::fs::File::options().write(true).open(b.join("same.txt")).unwrap().set_modified(t).unwrap();
    std::fs::write(a.join("only-left.txt"), "x").unwrap();
    std::fs::write(b.join("only-right.txt"), "x").unwrap();
    // the right list active: the left one becomes active, and is the left side
    app.go_to(&b);
    app.open_panel(&a);
    app.active_left = false;
    app.on_msg(Msg::Note(String::new()));
    // from the command line: the row goes once the view is open
    app.on_key(ch(':'));
    app.cmd.input.set("compare");
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Compare(_)) && !app.cmd_shown, "{:?}", app.message);
    app.on_key(key(KeyCode::Esc));
    app.start_compare();
    assert!(app.active_left);
    let Mode::Compare(c) = &app.mode else { panic!("{:?}", app.message) };
    assert_eq!((c.left.clone(), c.right.clone()), (a.clone(), b.clone()), "the active (left) list is the left side");
    // the outcome arrives from a worker
    let t0 = Instant::now();
    while matches!(&app.mode, Mode::Compare(c) if c.outcome.is_none()) && t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let rows = |app: &App| -> Vec<(String, crate::compare::State)> {
        let Mode::Compare(c) = &app.mode else { panic!() };
        c.view.iter().map(|&i| c.outcome.as_ref().unwrap().rows[i].clone()).map(|r| (r.rel, r.state)).collect()
    };
    use crate::compare::State;
    assert_eq!(rows(&app), vec![("only-left.txt".into(), State::Left), ("only-right.txt".into(), State::Right)], "the same file hidden");
    // counted: on one side only, and the same; nothing on both sides differs
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!(c.tally(), Tally { only_left: 1, only_right: 1, same: 1, ..Default::default() });
    // s: all, the same files too; then only what changed (nothing here); then back
    app.on_key(ch('f'));
    assert!(rows(&app).contains(&("same.txt".into(), State::Same)));
    app.on_key(ch('f'));
    assert!(rows(&app).is_empty(), "nothing on both sides differs");
    app.on_key(ch('f'));
    app.on_key(ch('f'));
    assert!(app.lit(Lit::CompareShown).is_some());
    // drawn: the title and the states
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("…/root/a ⇄ …/root/b") && screen.contains("only-left.txt") && screen.contains("▶") && screen.contains("Modified"), "{screen}");
    // a text file on both sides, different: → shows its lines by side
    std::fs::write(a.join("notes.txt"), "same line\nleft words\n").unwrap();
    std::fs::write(b.join("notes.txt"), "same line\nright words\n").unwrap();
    app.on_key(key(KeyCode::F(5)));
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
        if let Mode::Compare(c) = &mut app.mode
            && c.outcome.is_some()
        {
            if let Some(i) = c.view.iter().position(|&i| c.outcome.as_ref().unwrap().rows[i].rel == "notes.txt") {
                c.cursor = i;
            }
            if c.focused().is_some_and(|r| r.rel == "notes.txt") && c.diffs.contains_key("notes.txt") {
                break;
            }
        }
        app.ask_diff();
    }
    app.on_key(key(KeyCode::Right));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("left words") && screen.contains("right words") && (screen.contains("1 only left") || screen.contains("1 new") || screen.contains("1 old")), "{screen}");
    app.on_key(key(KeyCode::Left));
    assert!(matches!(&app.mode, Mode::Compare(c) if !c.reading));
    // Ctrl+X swaps the sides, here and behind
    let before = (app.active_left, c_sides(&app));
    app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert_eq!((app.active_left, c_sides(&app)), (!before.0, (before.1.1.clone(), before.1.0.clone())));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.tally().only_left == 1 && c.tally().only_right == 1));
    // Shift+Q quits from here too
    app.on_key(ch('Q'));
    assert!(app.quit);
    app.quit = false;
    // Esc: back to the two panels
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal) && app.panel.is_some());
}

#[test]
fn named_commands_run_from_the_command_line() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let run = |app: &mut App, line: &str| {
        app.on_key(ch(':'));
        app.cmd.input.set(line);
        app.on_key(key(KeyCode::Enter));
    };
    // with an argument; the row goes once it ran, as in vim
    run(&mut app, "sort size");
    assert_eq!(app.sort.key, crate::listing::SortKey::Size);
    assert!(matches!(app.mode, Mode::Normal) && !app.cmd_shown);
    // without: the action's key (S: the next sort)
    run(&mut app, "sort");
    assert_eq!(app.sort.key, crate::listing::SortKey::Extension);
    // cd (an alias of goto), relative and quoted
    std::fs::create_dir(r.join("my dir")).unwrap();
    run(&mut app, "cd 'my dir'");
    assert_eq!(app.cwd, r.join("my dir"));
    run(&mut app, "cd ..");
    assert_eq!(app.cwd.canonicalize().unwrap(), r.canonicalize().unwrap());
    // mistakes keep the line, in the row
    run(&mut app, "sort colour");
    assert!(matches!(app.mode, Mode::Command) && app.cmd.input.text() == "sort colour");
    app.on_key(key(KeyCode::Esc));
    run(&mut app, "nosuchthing x");
    assert!(matches!(app.mode, Mode::Command));
    app.on_key(key(KeyCode::Esc));
    // a part of a name: the chosen match runs; ↓ chooses the next, Tab completes
    app.on_key(ch(':'));
    app.cmd.input.set("");
    for c in "hidd".chars() {
        app.on_key(ch(c));
    }
    assert_eq!(app.cmd_list()[0].name, "hidden");
    let before = app.show_hidden;
    app.on_key(key(KeyCode::Enter));
    assert_ne!(app.show_hidden, before, "hidden ran");
    app.on_key(ch(':'));
    for c in "new".chars() {
        app.on_key(ch(c));
    }
    assert_eq!(app.cmd_matches()[0].name, "new_folder");
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.cmd.input.text(), "new_file");
    // history: the commands that ran
    app.cmd.input.set("");
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.cmd.input.text(), "hidd");
}

#[test]
fn the_command_line_shows_what_enter_would_run() {
    let (_d, mut app) = fixture();
    let hint = |app: &mut App, typed: &str| {
        app.on_key(ch(':'));
        app.cmd.input.set("");
        for c in typed.chars() {
            app.on_key(ch(c));
        }
        app.cmd_hint()
    };
    let (rest, what) = hint(&mut app, "com").unwrap();
    assert!(rest == "pare" && what.starts_with(" - ") && what.len() > 5, "{rest}{what}");
    // (its row is the last one that starts so)
    let line = |app: &mut App| {
        let all = screen(app);
        all.rfind(" :com").map(|i| all[i..].chars().take(120).collect::<String>()).unwrap_or_default()
    };
    let start: String = format!(":compare{what}").chars().take(20).collect();
    assert!(line(&mut app).contains(&start), "{}", line(&mut app));
    // the cursor inside the text: no hint
    app.on_key(key(KeyCode::Left));
    assert!(!line(&mut app).contains(":compare -"));
    // another row chosen: that one
    app.on_key(key(KeyCode::End));
    app.on_key(key(KeyCode::Down));
    let Some(crate::app::CmdRow::Cmd(a)) = app.cmd_chosen() else { panic!("a command") };
    assert!(a.name != "compare" && app.cmd_hint().unwrap().0.ends_with(a.name.strip_prefix("com").unwrap_or(a.name)));
    // found elsewhere in the name: the whole name; typed in full: what it does; arguments,
    // a shell command, nothing found: none
    assert_eq!(hint(&mut app, "duplicates").unwrap().0, " → find_duplicates");
    assert_eq!(hint(&mut app, "compare").unwrap().0, "");
    for t in ["sort name", "!ls", "qqqqzz", ""] {
        assert_eq!(hint(&mut app, t), None, "{t}");
    }
    // it is only shown, never typed
    hint(&mut app, "com");
    assert_eq!(app.cmd.input.text(), "com");
}

#[test]
fn the_command_list_is_drawn_while_typing_a_name() {
    let (_d, mut app) = fixture();
    app.on_key(ch(':'));
    for c in "so".chars() {
        app.on_key(ch(c));
    }
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: Vec<String> = term.backend().buffer().content.chunks(120).map(|r| r.iter().map(|c| c.symbol()).collect()).collect();
    if std::env::var("SHOW").is_ok() {
        eprintln!("{}", screen.join("\n"));
    }
    let all = screen.join("\n");
    assert!(all.contains("Commands"), "the list's heading");
    assert!(screen.iter().any(|l| l.contains("▌:sort") && l.contains("Sort by")), "sort chosen, with its description");
    assert!(screen.iter().any(|l| l.contains(" :so")), "the prompt");
}

#[test]
fn a_folder_on_a_drive_has_the_drive_as_tab_in_its_title() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_msg(Msg::Drives(vec![crate::drives::Drive { root: r.clone(), label: "STICK".into(), fs: "vfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: false }]));
    app.go_to(&r.join("src"));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let top: String = term.backend().buffer().content.iter().take(120).map(|c| c.symbol()).collect();
    assert!(top.contains(" STICK/") && top.contains("src"), "{top}");
    assert!(!top.contains(&r.to_string_lossy().into_owned()), "not the mount path: {top}");
}

#[test]
fn zip_each_asks_then_keeps_or_trashes_the_folder() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // asked; Enter: the zip, the folder stays
    unpack(&mut app, "src", "zip_each", KeyCode::Enter);
    assert!(r.join("src.zip").exists() && r.join("src").is_dir(), "{:?}", app.message);
    // the question says both ways
    std::fs::remove_file(r.join("src.zip")).unwrap();
    app.reload();
    type_text(&mut app, "src");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch(':'));
    app.cmd.input.set("zip_each");
    app.on_key(key(KeyCode::Enter));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Zip src into src.zip?") && screen.contains("zip, keep the folder") && screen.contains("zip, move the folder to the trash"), "{screen}");
    // t: the folder to the trash once the zip is checked
    app.on_key(ch('t'));
    settle(&mut app);
    assert!(r.join("src.zip").exists() && !r.join("src").exists());
    assert_eq!(app.focused().map(|e| e.name.as_str()), Some("src.zip"), "the zip is focused");
    // a file: refused
    app.on_key(ch(':'));
    app.cmd.input.set("zip_each");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(!r.join("src.zip.zip").exists() && matches!(app.mode, Mode::Normal));
}

#[test]
fn bang_opens_the_command_line_for_a_shell_command_in_vim() {
    // (US keyboard: ! is Shift+1, which sends to space 1; on others it stays the shell)
    let (_d, mut app) = fixture_with(Config { keyboard_layout: "fr".into(), keys: "vim".into(), ..Config::default() });
    app.on_key(ch('!'));
    assert!(matches!(app.mode, Mode::Command));
    assert_eq!(app.cmd.input.text(), "!");
    assert!(!app.cmd_list_shown(), "a shell command: no list of commands");
}

#[cfg(unix)]
#[test]
fn the_wheel_scrolls_the_command_output() {
    let (_d, mut app) = fixture();
    app.on_key(ch(':'));
    app.cmd.input.set("!seq 1 100");
    app.on_key(key(KeyCode::Enter));
    let t = Instant::now();
    while app.cmd.running() && t.elapsed() < Duration::from_secs(10) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    screen_text(&mut app);
    let over = app.hits.preview.x + 5;
    let wheel = |kind, x| MouseEvent { kind, column: x, row: 5, modifiers: KeyModifiers::NONE };
    app.on_mouse(wheel(MouseEventKind::ScrollUp, over));
    assert_eq!(app.cmd.run.as_ref().unwrap().scroll, 3, "up: back into the output");
    app.on_mouse(wheel(MouseEventKind::ScrollDown, over));
    assert_eq!(app.cmd.run.as_ref().unwrap().scroll, 0, "down: to the end again");
    assert!(matches!(app.mode, Mode::Command), "the row keeps the focus");
    app.on_mouse(wheel(MouseEventKind::Down(MouseButton::Left), 5));
    assert!(matches!(app.mode, Mode::Normal), "a click elsewhere goes back to the list");
}

/// The fixture with another config (the vim keys unless it says otherwise).
fn fixture_with(cfg: Config) -> (tempfile::TempDir, App) {
    let (d, _) = fixture();
    let app = App::new(Config { show_hidden: false, ..cfg }, root(&d), test_env(d.path()));
    (d, app)
}

#[test]
fn git_marks_and_branch_in_a_repository() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let git = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&r).args(args).output();
    if !git(&["init", "-q", "-b", "trunk"]).is_ok_and(|o| o.status.success()) {
        return; // no git here: nothing to test
    }
    std::fs::write(r.join(".gitignore"), "beta.rs\n").unwrap();
    app.reload();
    let t0 = Instant::now();
    while app.git.is_none() && t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 14)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let rows: Vec<String> = term.backend().buffer().content.chunks(160).map(|r| r.iter().map(|c| c.symbol()).collect()).collect();
    assert!(rows[0].contains("⎇ trunk"), "{}", rows[0]);
    let alpha = rows.iter().find(|l| l.contains("alpha.txt")).unwrap();
    assert!(alpha.contains("+ "), "untracked: {alpha}");
    let src = rows.iter().find(|l| l.contains("src/")).unwrap();
    assert!(src.contains("+ "), "an untracked folder: {src}");
    let beta = rows.iter().find(|l| l.contains("beta.rs")).unwrap();
    assert!(!beta.contains("+ ") && beta.contains("beta.rs  (ignored)"), "ignored, not marked, labeled: {beta}");
    // outside a repository: nothing
    app.cfg.git = false;
    app.reload();
    assert!(app.git.is_none());
}

#[test]
fn size_bars_right_of_the_sizes() {
    let (d, mut app) = fixture();
    std::fs::write(root(&d).join("big.bin"), vec![0u8; 4000]).unwrap();
    std::fs::write(root(&d).join("half.bin"), vec![0u8; 2000]).unwrap();
    app.reload();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 14)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer();
    let rows: Vec<String> = buf.content.chunks(160).map(|r| r.iter().map(|c| c.symbol()).collect()).collect();
    let big = rows.iter().find(|r| r.contains("big.bin")).unwrap();
    let half = rows.iter().find(|r| r.contains("half.bin")).unwrap();
    assert!(big.contains("4.0k  █████  "), "right of the size: {big}");
    assert!(half.contains("2.0k  ██▌    ") && !half.contains("███"), "{half}");
    // off in the config: none
    app.cfg.size_bars = false;
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert!(!term.backend().buffer().content.iter().any(|c| c.symbol() == "█"));
}

#[test]
fn into_a_folder_the_new_list_slides_in_from_the_right() {
    let (d, mut app) = fixture_with(Config { transitions: true, transition_ms: 300, ..Config::default() });
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 12)).unwrap();
    let col = |term: &ratatui::Terminal<ratatui::backend::TestBackend>, text: &str| {
        let rows: Vec<String> = term.backend().buffer().content.chunks(120).map(|r| r.iter().map(|c| c.symbol()).collect()).collect();
        rows.iter().find_map(|r| r.find(text).map(|i| r[..i].chars().count()))
    };
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let resting = col(&term, "alpha.txt").expect("listed");
    app.go_to(&root(&d).join("src"));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let moving = col(&term, "main.rs").expect("listed, on its way");
    assert!(moving > resting, "starts to the right: {moving} vs {resting}");
    std::thread::sleep(app.turn_len() + Duration::from_millis(20));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert_eq!(col(&term, "main.rs"), Some(resting), "then where it belongs");
    assert!(app.turn.is_none());
}

#[test]
fn config_opens_made_with_the_defaults_and_resets_with_undo() {
    let (d, mut app) = fixture();
    let p = d.path().join("side/config.toml");
    assert!(!p.exists());
    // :config: made, every default in it, and open in quick edit there
    app.open_config();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), crate::config::default_text());
    let t = Instant::now();
    while !matches!(app.mode, Mode::Edit(_)) && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert!(
        // (the file itself, the temporary folder's links followed: /private/var on macOS)
        matches!(&app.mode, Mode::Edit(ed) if ed.path == crate::ops::real_path(&p).unwrap()),
        "editing the config: cwd {:?}, focused {:?}, message {:?}, editing {:?}",
        app.cwd,
        app.focused().map(|e| &e.path),
        app.message.as_ref().map(|m| &m.0),
        match &app.mode {
            Mode::Edit(ed) => Some(&ed.path),
            _ => None,
        }
    );
    assert_eq!(app.cwd, d.path().join("side"));
    app.mode = Mode::Normal;
    // :config_reset: what was changed goes, the defaults come back; u undoes that
    std::fs::write(&p, "wrap = false\n").unwrap();
    app.reset_config();
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), crate::config::default_text());
    app.reset_config();
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("default already")));
    app.undo_last();
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "wrap = false\n");
}

#[test]
fn a_snapshot_shows_a_slash_and_opens_in_the_other_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    crate::snapshot::write(&r.join("src"), &r.join("src.ncdu.json"), &mut |_| {}).unwrap();
    app.reload();
    let t = Instant::now();
    while !app.enterable.contains_key(&r.join("src.ncdu.json")) && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert!(app.enterable.contains_key(&r.join("src.ncdu.json")), "found to open as a folder");
    assert!(!app.enterable.contains_key(&r.join("Cargo.toml")));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let text: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
    assert!(text.contains("src.ncdu.json/  (snapshot)"), "drawn with a slash, said what it is");
    // Ctrl+→ on it: it's the other list
    type_text(&mut app, "ncdu");
    app.on_key(key(KeyCode::Esc));
    app.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
    let p = app.panel.as_ref().expect("two panels");
    assert_eq!(p.dir, r.join("src.ncdu.json"));
    assert!(p.entries.iter().any(|e| e.name == "main.rs"), "{:?}", p.entries.iter().map(|e| &e.name).collect::<Vec<_>>());
    // Tab: the lists swap, the snapshot isn't "gone"
    app.swap_panel();
    assert!(!app.message.as_ref().is_some_and(|(_, failed, _)| *failed), "{:?}", app.message);
    assert_eq!(app.cwd, r.join("src.ncdu.json"));
}

#[test]
fn two_lazyfiles_quitting_keep_both_histories() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("root");
    for n in ["a", "b", "c"] {
        std::fs::create_dir_all(r.join(n)).unwrap();
    }
    let env = || test_env(d.path());
    let mut one = App::new(Config::default(), r.clone(), env());
    let mut two = App::new(Config::default(), r.clone(), env());
    one.back = vec![r.join("a")];
    two.back = vec![r.join("b")];
    one.cmd.history = vec!["ls".into()];
    two.cmd.history = vec!["make".into()];
    one.save_session();
    two.go_to(&r.join("c"));
    two.save_session();
    let h = crate::session::Session::load(Some(&d.path().join("side/session.json"))).history;
    assert!(h.contains(&r.join("a")) && h.contains(&r.join("b")), "the first one's folders kept: {h:?}");
    assert_eq!(h.last(), Some(&two.cwd), "ends where the last one was left");
    let c = crate::session::Session::load(Some(&d.path().join("side/session.json"))).command_history;
    assert_eq!(c, ["ls", "make"], "both command lines' histories, the last one's newest");
    // the run counts: both kept, a command counted in both keeps the larger count
    one.cmd.ran("hidden", 100);
    one.cmd.ran("hidden", 200);
    two.cmd.ran("hidden", 300);
    two.cmd.ran("sort", 300);
    one.save_session();
    two.save_session();
    let runs = crate::session::Session::load(Some(&d.path().join("side/session.json"))).command_runs;
    let hidden = runs.iter().find(|u| u.name == "hidden").unwrap();
    assert_eq!((hidden.count, hidden.last), (2, 300));
    assert!(runs.iter().any(|u| u.name == "sort"));
}

#[test]
fn two_weighty_commands_in_a_blink_the_second_is_held_back() {
    let (_d, mut app) = fixture_with(Config { keyboard_guard_ms: 500, ..Config::default() });
    // undo, then redo right after: the redo doesn't run
    let guard = |app: &App| app.message.as_ref().is_some_and(|m| m.0.contains("keyboard_guard_ms"));
    app.on_key(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::SHIFT));
    assert!(!guard(&app), "the first one isn't held back");
    app.on_key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT));
    assert!(guard(&app) && app.message.as_ref().unwrap().0.contains("redo") && app.message.as_ref().unwrap().1, "{:?}", app.message);
    // the same command again is no mashing (redo, redo)
    app.message = None;
    app.on_key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT));
    assert!(!guard(&app));
    // and after a moment a different one is fine
    std::thread::sleep(Duration::from_millis(550));
    app.on_key(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::SHIFT));
    assert!(!guard(&app));
    // off: nothing held back
    app.cfg.keyboard_guard_ms = 0;
    app.on_key(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::SHIFT));
    app.on_key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT));
    assert!(!app.message.as_ref().is_some_and(|m| m.0.contains("keyboard_guard_ms")));
}

#[test]
fn vim_w_wraps_and_shift_w_bookmarks() {
    let (_d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    let was = app.wrap;
    app.on_key(ch('w'));
    assert_eq!(app.wrap, !was, "w: wrap");
    // on a folder: that folder; on a file: this one
    app.go_to_item(&app.cwd.join("src"));
    app.on_key(ch('W'));
    assert_eq!(app.bookmarks.index_of(&app.cwd.join("src")), Some(0));
    app.go_to_item(&app.cwd.join("alpha.txt"));
    app.on_key(ch('W'));
    assert_eq!(app.bookmarks.index_of(&app.cwd.clone()), Some(1));
}

#[test]
fn vim_keys_move_and_slash_filters() {
    let (d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    // src/, alpha.txt, beta.rs, Cargo.toml
    app.on_key(ch('j'));
    app.on_key(ch('j'));
    assert_eq!(app.cursor, 2);
    app.on_key(ch('k'));
    assert_eq!(app.cursor, 1);
    app.on_key(ch('G'));
    assert_eq!(app.cursor, 3, "G: the last");
    app.on_key(ch('g'));
    app.on_key(ch('g'));
    assert_eq!(app.cursor, 0, "gg: the first");
    app.on_key(ch('l'));
    assert_eq!(app.cwd, root(&d).join("src"), "l: into the folder");
    app.on_key(ch('h'));
    assert_eq!(app.cwd, root(&d), "h: back up");
    // plain letters don't filter; / does, Enter keeps it, Esc clears it
    app.on_key(ch('b'));
    assert!(app.filter.is_empty());
    app.on_key(ch('/'));
    for c in "beta".chars() {
        app.on_key(ch(c));
    }
    assert_eq!(app.filter, "beta");
    assert!(app.filtering);
    app.on_key(key(KeyCode::Enter));
    assert!(!app.filtering && app.filter == "beta", "Enter keeps the filter");
    assert_eq!(app.focused().map(|e| e.name.as_str()), Some("beta.rs"));
    app.on_key(key(KeyCode::Esc));
    assert!(app.filter.is_empty());
    // Shift commands still work (S sorts), as do their plain letters (s)
    let before = app.sort.key;
    app.on_key(ch('S'));
    assert_ne!(app.sort.key, before);
    app.on_key(ch('s'));
    app.on_key(ch('s'));
    app.on_key(ch('s'));
    assert_eq!(app.sort.key, before, "four keys: around once");
    // J: extend the selection downwards
    app.on_key(ch('g'));
    app.on_key(ch('g'));
    app.on_key(ch('J'));
    assert_eq!(app.selection.len(), 2);
}

#[test]
fn vim_direct_keys_change_files_without_shift() {
    let (d, mut app) = fixture_with(Config { keys: "vim-direct".into(), ..Config::default() });
    app.on_key(ch('n'));
    assert!(matches!(app.mode, Mode::Input { kind: InputKind::NewFolder, .. }), "n: new folder");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('j'));
    app.on_key(ch('d'));
    settle(&mut app);
    assert!(!root(&d).join("alpha.txt").exists(), "d trashes");
}

#[test]
fn vim_keys_commands_need_no_shift_but_changes_do() {
    let (d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    app.on_key(ch('.'));
    assert!(app.show_hidden, ". shows hidden files");
    app.on_key(ch('.'));
    // what changes files: a plain letter says it needs Shift, and does nothing
    for c in ['n', 't', 'r', 'm', 'c'] {
        app.on_key(ch(c));
        assert!(matches!(app.mode, Mode::Normal), "{c}: nothing");
        assert!(app.message.as_ref().is_some_and(|m| m.0.contains("needs Shift") && m.0.starts_with(c.to_ascii_uppercase())), "{c}: {:?}", app.message);
    }
    app.on_key(ch('N'));
    assert!(matches!(app.mode, Mode::Input { kind: InputKind::NewFolder, .. }), "N: new folder");
    app.on_key(key(KeyCode::Esc));
    // alpha.txt: d leaves it, D to the trash and u back
    app.on_key(ch('j'));
    app.on_key(ch('d'));
    settle(&mut app);
    assert!(root(&d).join("alpha.txt").exists(), "d alone does nothing");
    app.on_key(ch('D'));
    settle(&mut app);
    assert!(!root(&d).join("alpha.txt").exists());
    assert!(app.lit(Lit::Undo).is_some() && app.animating(), "the undo hint lights up");
    app.on_key(ch('u'));
    settle(&mut app);
    assert!(root(&d).join("alpha.txt").exists(), "u: undo");
    // H L: history back and forward
    app.on_key(ch('g'));
    app.on_key(ch('g'));
    app.on_key(ch('l'));
    app.jumping = true;
    app.on_key(ch('h'));
    app.on_key(ch('H'));
    assert_eq!(app.cwd, root(&d).join("src"), "H: back where we were");
}

#[test]
fn ctrl_n_and_p_go_through_the_matches() {
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    // vim keys, typing the quick filter: the next and previous match, the filter as typed
    let (_d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    app.on_key(ch('/'));
    app.on_key(ch('a'));
    let first = app.cursor;
    app.on_key(ctrl('n'));
    let next = app.cursor;
    assert_ne!(next, first);
    assert_eq!(app.filter, "a", "n isn't typed into the filter");
    assert!(app.filtering, "still typing");
    app.on_key(ctrl('p'));
    assert_eq!(app.cursor, first);
    // the same as ↓ ↑
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.cursor, next);

    // commander keys: typing always filters
    let (_d, mut app) = fixture();
    app.on_key(ch('a'));
    let first = app.cursor;
    app.on_key(ctrl('n'));
    assert_ne!(app.cursor, first);
    assert_eq!(app.filter, "a");

    // the search below the folder (/ in the commander keys)
    let (_d, mut app) = fixture();
    app.on_key(ch('/'));
    type_text(&mut app, "rs");
    wait_search(&mut app);
    let at = |app: &App| match &app.mode {
        Mode::Search(s) => s.cursor,
        _ => panic!("in the search"),
    };
    assert_eq!(at(&app), 0);
    app.on_key(ctrl('n'));
    assert_eq!(at(&app), 1);
    app.on_key(ctrl('p'));
    assert_eq!(at(&app), 0);

    // the command line's list of commands
    let (_d, mut app) = fixture();
    app.on_key(ch(':'));
    app.on_key(ch('s'));
    assert!(app.cmd_list().len() > 1);
    app.on_key(ctrl('n'));
    assert_eq!(app.cmd.pick, 1);
    assert_eq!(app.cmd.input.text(), "s");
    app.on_key(ctrl('p'));
    assert_eq!(app.cmd.pick, 0);
}

#[test]
fn ctrl_n_bound_in_the_config_does_that() {
    let cfg: Config = toml::from_str("keys = \"vim\"\n[bindings]\nhidden = \"ctrl-n\"\n").unwrap();
    let (_d, mut app) = fixture_with(cfg);
    let ctrl_n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
    let before = app.show_hidden;
    app.on_key(ctrl_n);
    assert_ne!(app.show_hidden, before, "the binding wins in the list");
    assert_eq!(app.cursor, 0);
    // typing the filter, bindings don't apply: the next match
    app.on_key(ch('/'));
    app.on_key(ch('a'));
    let first = app.cursor;
    app.on_key(ctrl_n);
    assert_ne!(app.cursor, first);
}

#[test]
fn bindings_from_the_config() {
    let toml = "keys = \"vim\"\nunbind = [\"d\"]\n[bindings]\ntrash = \"x\"\ngoto = \"ctrl-o\"\nfilter = \"z\"\n";
    let cfg: Config = toml::from_str(toml).unwrap();
    assert_eq!(cfg.keys, "vim");
    let (d, mut app) = fixture_with(cfg);
    assert!(app.keymap.warnings.is_empty(), "{:?}", app.keymap.warnings);
    app.on_key(ch('j')); // alpha.txt
    app.on_key(ch('d'));
    settle(&mut app);
    assert!(root(&d).join("alpha.txt").exists(), "d is unbound");
    app.on_key(ch('x'));
    settle(&mut app);
    assert!(!root(&d).join("alpha.txt").exists(), "x trashes");
    // goto's built-in key is G, which the vim keys use for the last row: the binding
    // still goes to "go to a path"
    let mut k = key(KeyCode::Char('o'));
    k.modifiers = KeyModifiers::CONTROL;
    app.on_key(k);
    assert!(matches!(app.mode, Mode::Input { kind: InputKind::GoTo, .. }));
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('z'));
    assert!(app.filtering, "f: the filter, as /");
}

#[test]
fn enter_after_typing_a_filter_opens_the_match() {
    let (d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    app.on_key(ch('/'));
    app.on_key(ch('s'));
    app.on_key(ch('r'));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, root(&d).join("src"), "one Enter: into the folder");
    assert!(!app.filtering && app.filter.is_empty());
    // → while typing goes in too, and the typing ends there
    app.on_key(ch('h'));
    app.on_key(ch('/'));
    app.on_key(ch('s'));
    app.on_key(key(KeyCode::Right));
    assert_eq!(app.cwd, root(&d).join("src"));
    assert!(!app.filtering);
}

#[test]
fn default_keys_still_filter_by_typing() {
    let (_d, mut app) = fixture();
    app.on_key(ch('j'));
    assert_eq!(app.filter, "j");
}

#[test]
fn editor_external_opens_the_editor_instead_of_quick_edit() {
    let (d, mut app) = fixture_with(Config { editor: "external".into(), editor_command: "my-editor --wait".into(), keys: "commander".into(), ..Config::default() });
    assert_eq!(app.cfg.editor_cmd(), "my-editor --wait");
    app.on_key(key(KeyCode::Down)); // alpha.txt
    app.on_key(key(KeyCode::Right)); // read it
    assert!(app.reading);
    app.on_key(key(KeyCode::Right)); // edit: the editor, not quick edit
    assert_eq!(app.edit.as_deref(), Some(root(&d).join("alpha.txt").as_path()));
    assert!(!matches!(app.mode, Mode::Edit(_)));
}

#[test]
fn handing_out_the_file_being_read_keeps_reading() {
    let (_d, mut app) = fixture();
    app.on_key(key(KeyCode::Down)); // alpha.txt
    app.on_key(key(KeyCode::Right)); // read it
    assert!(app.reading);
    // drag, the clipboard, the paths: done, still reading
    app.on_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("Drag: alpha.txt")), "{:?}", app.message);
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    app.on_key(ch('P'));
    assert!(app.reading, "still reading");
    // another key: back to the list
    app.on_key(key(KeyCode::Left));
    assert!(!app.reading);
}

#[test]
fn folders_first_hidden_hidden() {
    let (_d, app) = fixture();
    assert_eq!(names(&app), vec!["src", "alpha.txt", "beta.rs", "Cargo.toml"]);
}

#[test]
fn typing_filters_and_jumps() {
    let (_d, mut app) = fixture();
    app.on_key(ch('c'));
    app.on_key(ch('a'));
    assert_eq!(app.filter, "ca");
    assert_eq!(app.focused().unwrap().name, "Cargo.toml");
    // rows that don't match stay in the list
    assert_eq!(app.view.len(), 4);
    assert_eq!(app.match_count(), 1);
    app.on_key(key(KeyCode::Backspace));
    assert_eq!(app.filter, "c");
    app.on_key(key(KeyCode::Esc));
    assert_eq!(app.filter, "");
}

#[test]
fn cursor_skips_non_matches() {
    let (_d, mut app) = fixture();
    app.on_key(ch('r'));
    // src, beta.rs, Cargo.toml match "r"; alpha.txt doesn't
    assert_eq!(app.focused().unwrap().name, "src");
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.focused().unwrap().name, "beta.rs");
}

#[test]
fn navigation_remembers_position() {
    let (d, mut app) = fixture();
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, root(&d).join("src"));
    assert_eq!(app.focused().unwrap().name, "main.rs");
    app.on_key(key(KeyCode::Backspace));
    assert_eq!(app.cwd, root(&d));
    assert_eq!(app.focused().unwrap().name, "src");
}

#[test]
fn selection_survives_folders() {
    let (d, mut app) = fixture();
    app.on_key(key(KeyCode::Down));
    app.on_key(ch(' '));
    assert!(app.selection.contains(&root(&d).join("alpha.txt")));
    app.on_key(key(KeyCode::Home));
    app.on_key(key(KeyCode::Enter));
    app.on_key(ch(' '));
    assert_eq!(app.selection.len(), 2);
    assert_eq!(app.selection_dirs().len(), 2);
    assert!(app.has_selection_below(&root(&d)));
    app.on_key(key(KeyCode::Esc));
    assert!(app.selection.is_empty());
}

#[test]
fn hidden_toggle() {
    let (_d, mut app) = fixture();
    app.on_key(ch('H'));
    assert!(names(&app).contains(&".hidden".to_string()));
}

fn type_text(app: &mut App, t: &str) {
    for c in t.chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
}

#[test]
fn move_selection_here_and_undo() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // select alpha.txt, walk into src, Shift+M
    app.on_key(ch('a'));
    app.on_key(ch('l'));
    app.on_key(ch(' '));
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Home));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, r.join("src"));
    app.on_key(ch('M'));
    settle(&mut app);
    assert!(r.join("src/alpha.txt").exists());
    assert!(!r.join("alpha.txt").exists());
    assert!(app.selection.is_empty());
    assert_eq!(app.focused().unwrap().name, "alpha.txt");
    assert_eq!(app.undo.len(), 1);
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(r.join("alpha.txt").exists());
    assert!(!r.join("src/alpha.txt").exists());
    assert_eq!(app.redo.len(), 1);
    app.on_key(ch('Y'));
    settle(&mut app);
    assert!(r.join("src/alpha.txt").exists());
}

#[test]
fn copy_conflict_asks() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("src/beta.rs"), "old").unwrap();
    type_text(&mut app, "beta");
    app.on_key(ch(' '));
    app.on_key(key(KeyCode::Esc));
    app.go_to(&r.join("src"));
    app.on_key(ch('C'));
    assert!(matches!(app.mode, Mode::Conflict { .. }));
    app.on_key(key(KeyCode::Char('k')));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("src/beta (2).rs")).unwrap(), "x");
    assert_eq!(std::fs::read_to_string(r.join("src/beta.rs")).unwrap(), "old");
}

#[test]
fn a_copy_into_a_folder_there_already_is_merged() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // an earlier copy of src stopped part way in out/
    std::fs::create_dir_all(r.join("out/src")).unwrap();
    app.go_to(&r);
    settle(&mut app);
    app.open_panel(&r.join("out"));
    type_text(&mut app, "src");
    app.on_key(ch('C'));
    assert!(matches!(app.mode, Mode::Conflict { .. }));
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    let names = |p: &std::path::Path| {
        let mut v: Vec<_> = std::fs::read_dir(p).unwrap().flatten().map(|e| e.file_name()).collect();
        v.sort();
        v
    };
    assert_eq!(names(&r.join("out/src")), names(&r.join("src")));
    assert!(!r.join("out/src (2)").exists());
}

#[test]
fn rename_inline() {
    let (d, mut app) = fixture();
    type_text(&mut app, "alpha");
    app.on_key(ch('R'));
    // cursor before ".txt"
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "-2");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(root(&d).join("alpha-2.txt").exists());
    assert_eq!(app.focused().unwrap().name, "alpha-2.txt");
}

#[test]
fn new_folder_and_undo() {
    let (d, mut app) = fixture();
    app.on_key(ch('N'));
    type_text(&mut app, "Photos");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(root(&d).join("Photos").is_dir());
    assert_eq!(app.focused().unwrap().name, "Photos");
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!root(&d).join("Photos").exists());
}

#[test]
fn trash_one_without_question_many_with() {
    let (d, mut app) = fixture();
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Delete));
    settle(&mut app);
    assert!(!root(&d).join("alpha.txt").exists());
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('A'));
    app.on_key(ch('D'));
    assert!(matches!(app.mode, Mode::Confirm { .. }));
    app.on_key(key(KeyCode::Char('n')));
    assert!(root(&d).join("beta.rs").exists());
    app.on_key(ch('D'));
    app.on_key(key(KeyCode::Char('y')));
    settle(&mut app);
    assert!(!root(&d).join("beta.rs").exists());
    // undo brings them back
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(root(&d).join("beta.rs").exists());
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(root(&d).join("alpha.txt").exists());
}

#[test]
fn a_folder_goes_to_the_trash_only_after_a_question_unless_told_not_to_ask() {
    let (d, mut app) = fixture();
    type_text(&mut app, "src");
    app.on_key(key(KeyCode::Delete));
    assert!(matches!(app.mode, Mode::Confirm { dont_ask: true, .. }), "a folder asks");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Move the folder src to the trash?") && screen.contains("don't ask again"));
    // another key: nothing happens
    app.on_key(ch('n'));
    assert!(root(&d).join("src").is_dir());
    // a: yes, and not again (written in the config, nothing else there changes)
    let config = d.path().join("side/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "# mine\nkeys = \"commander\"\n\n[bindings]\ntrash = \"x\"\n").unwrap();
    app.on_key(key(KeyCode::Delete));
    app.on_key(ch('a'));
    settle(&mut app);
    assert!(!root(&d).join("src").exists());
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "confirm_trash = \"multiple\"\n# mine\nkeys = \"commander\"\n\n[bindings]\ntrash = \"x\"\n");
    std::fs::create_dir(root(&d).join("docs")).unwrap();
    app.reload();
    app.on_key(key(KeyCode::Esc));
    type_text(&mut app, "docs");
    app.on_key(key(KeyCode::Delete));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Normal) && !root(&d).join("docs").exists(), "no question now");
    // several still ask, without the offer
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('A'));
    app.on_key(ch('D'));
    assert!(matches!(app.mode, Mode::Confirm { dont_ask: false, .. }));
}

#[test]
fn duplicate_makes_a_copy_under_a_new_name() {
    let (d, mut app) = fixture();
    let r = root(&d);
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch(':'));
    app.cmd.input.set("duplicate");
    app.on_key(key(KeyCode::Enter));
    // the next name; its new part is selected: typed over
    assert!(matches!(&app.mode, Mode::Input { kind: InputKind::Duplicate, input, .. } if input.text() == "alpha (2).txt"));
    type_text(&mut app, "-draft");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("alpha-draft.txt")).unwrap(), "x");
    assert!(r.join("alpha.txt").is_file(), "the original stays");
    // a name that's taken: refused, nothing overwritten
    app.on_key(ch(':'));
    app.cmd.input.set("duplicate");
    app.on_key(key(KeyCode::Enter));
    if let Mode::Input { input, .. } = &mut app.mode {
        input.set("beta.rs");
    }
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("beta.rs")).unwrap(), "x");
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("exists")), "{:?}", app.message.as_ref().map(|m| &m.0));
    // undo takes the copy away again
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("alpha-draft.txt").exists() && r.join("alpha.txt").is_file());
}

#[test]
fn toggles_history_and_two_panels_survive_a_restart() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    assert!(!app.show_hidden);
    app.on_key(ch('H'));
    app.on_key(ch('S'));
    let sort = app.sort;
    // visit src, come back; two panels, the other list on out with a filter
    app.go_to(&r.join("src"));
    app.arrived = Instant::now() - Duration::from_secs(5);
    app.go_to(&r);
    app.open_panel(&out);
    app.panel.as_mut().unwrap().filter = "x".into();
    app.active_left = false;
    app.compare_show = Show::All;
    app.save_session();
    // a new start, in another folder
    let cfg = Config { show_hidden: false, keys: "commander".into(), ..Config::default() };
    let again = App::new(cfg, r.join("src"), test_env(d.path()));
    assert!(again.show_hidden, "the toggle as left wins over the config");
    assert_eq!(again.sort, sort);
    assert!(again.back.contains(&r), "where it was left is a step back");
    assert!(!again.back.contains(&r.join("src")), "not the folder it starts in");
    let p = again.panel.as_ref().expect("two panels again");
    assert_eq!((p.dir.clone(), p.filter.as_str()), (out.clone(), "x"));
    assert!(!again.active_left, "on the side they were");
    assert_eq!(again.compare_show, Show::All, "the compare view lists as it did");
    assert!(p.entries.is_empty() || p.entries.iter().all(|e| e.path.starts_with(&out)), "listed");
    // the other list's folder gone: one panel
    std::fs::remove_dir(&out).unwrap();
    let cfg = Config { show_hidden: false, keys: "commander".into(), ..Config::default() };
    assert!(App::new(cfg, r.clone(), test_env(d.path())).panel.is_none());
}

#[test]
fn an_archive_is_entered_like_a_folder_and_nothing_changes_inside() {
    use std::io::Write;
    let (d, mut app) = fixture();
    let r = root(&d);
    let zp = r.join("pack.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, body) in [("docs/a.txt", "hello"), ("docs/deep/b.txt", "bb"), ("readme.md", "hi")] {
        z.start_file(name, opts).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    app.reload();
    // Enter goes in
    type_text(&mut app, "pack");
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, zp);
    assert_eq!(app.archive.as_deref(), Some(zp.as_path()));
    let names: Vec<&str> = app.view.iter().map(|&i| app.entries[i].name.as_str()).collect();
    assert_eq!(names, ["docs", "readme.md"]);
    let docs = app.entries.iter().find(|e| e.name == "docs").unwrap();
    assert!(docs.is_dir && docs.size == 7, "a folder's size from the index");
    // into a folder inside, and back up and out
    app.on_key(key(KeyCode::Right));
    assert_eq!(app.cwd, zp.join("docs"));
    let names: Vec<&str> = app.view.iter().map(|&i| app.entries[i].name.as_str()).collect();
    assert_eq!(names, ["deep", "a.txt"]);
    // nothing changes inside (yet): said, the archive untouched
    let before = std::fs::read(&zp).unwrap();
    app.on_key(key(KeyCode::End));
    app.on_key(key(KeyCode::Delete));
    settle(&mut app);
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("Inside an archive")), "{:?}", app.message);
    assert_eq!(std::fs::read(&zp).unwrap(), before);
    app.on_key(key(KeyCode::Left));
    assert_eq!(app.cwd, zp);
    assert_eq!(app.focused().unwrap().name, "docs", "back on the folder it came from");
    app.on_key(key(KeyCode::Left));
    assert_eq!(app.cwd, r);
    assert!(app.archive.is_none());
    assert_eq!(app.focused().unwrap().name, "pack.zip");
    // the history steps back into it
    app.go_to(&zp.join("docs/deep"));
    assert_eq!(app.cwd, zp.join("docs/deep"));
}

/// `name` in `dir`: a zip of these files (stored).
fn make_zip(dir: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
    use std::io::Write;
    let zp = dir.join(name);
    let mut z = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (n, body) in files {
        z.start_file(*n, opts).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    zp
}

#[test]
fn items_are_copied_out_of_an_archive_and_undone() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let zp = make_zip(&r, "pack.zip", &[("docs/a.txt", "hello"), ("docs/deep/b.txt", "bb"), ("readme.md", "hi")]);
    let before = std::fs::read(&zp).unwrap();
    app.reload();
    // inside: select a folder and a file, then copy them into src
    app.go_to(&zp);
    for name in ["docs", "readme"] {
        type_text(&mut app, name);
        app.on_key(ch(' '));
        app.on_key(key(KeyCode::Esc));
    }
    assert_eq!(app.selection.len(), 2);
    app.go_to(&r.join("src"));
    app.on_key(ch('C'));
    settle(&mut app);
    assert!(app.message.as_ref().is_some_and(|m| !m.1), "{:?}", app.message);
    assert_eq!(std::fs::read_to_string(r.join("src/docs/a.txt")).unwrap(), "hello");
    assert_eq!(std::fs::read_to_string(r.join("src/docs/deep/b.txt")).unwrap(), "bb");
    assert_eq!(std::fs::read_to_string(r.join("src/readme.md")).unwrap(), "hi");
    assert_eq!(std::fs::read(&zp).unwrap(), before, "the archive untouched");
    // undo: the copies go (to the trash: their original isn't a real file)
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("src/docs").exists() && !r.join("src/readme.md").exists());
    app.on_key(ch('Y'));
    settle(&mut app);
    assert!(r.join("src/docs/deep/b.txt").exists() && r.join("src/readme.md").exists());
    // a name taken there asks; keep both (what differs)
    std::fs::write(r.join("src/readme.md"), "mine").unwrap();
    app.go_to(&zp);
    type_text(&mut app, "readme");
    app.on_key(ch(' '));
    app.on_key(key(KeyCode::Esc));
    app.go_to(&r.join("src"));
    app.on_key(ch('C'));
    assert!(matches!(app.mode, Mode::Conflict { .. }));
    app.on_key(key(KeyCode::Char('k')));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("src/readme (2).md")).unwrap(), "hi");
    assert_eq!(std::fs::read_to_string(r.join("src/readme.md")).unwrap(), "mine");
}

#[test]
fn nothing_moves_out_of_or_into_an_archive_yet() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let zp = make_zip(&r, "pack.zip", &[("readme.md", "hi")]);
    let before = std::fs::read(&zp).unwrap();
    app.reload();
    app.go_to(&zp);
    type_text(&mut app, "readme");
    app.on_key(ch(' '));
    app.on_key(key(KeyCode::Esc));
    app.go_to(&r.join("src"));
    app.on_key(ch('M'));
    settle(&mut app);
    assert!(app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("copy it out")), "{:?}", app.message);
    assert!(!r.join("src/readme.md").exists());
    // into an archive: refused too
    app.selection.clear();
    app.selection.insert(r.join("alpha.txt"));
    app.go_to(&zp);
    app.on_key(ch('C'));
    settle(&mut app);
    assert!(app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("read-only")), "{:?}", app.message);
    assert_eq!(std::fs::read(&zp).unwrap(), before);
}

/// Focus `name`, then run the command `cmd` on it.
/// `cmd` on the item `name`; asked to keep or trash it: `answer` (Enter keeps, `t` trashes).
fn unpack(app: &mut App, name: &str, cmd: &str, answer: KeyCode) {
    type_text(app, name);
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch(':'));
    app.cmd.input.set(cmd);
    app.on_key(key(KeyCode::Enter));
    if matches!(app.mode, Mode::KeepOrTrash { .. }) {
        app.on_key(key(answer));
    }
    settle(app);
}

#[test]
fn extract_unpacks_beside_the_archive_and_keeps_it() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let zp = make_zip(&r, "mixed.zip", &[("one.txt", "1"), ("two/t.txt", "2")]);
    let before = std::fs::read(&zp).unwrap();
    app.reload();
    unpack(&mut app, "mixed.zip", "extract", KeyCode::Enter);
    assert!(app.message.as_ref().is_some_and(|m| !m.1 && m.0.starts_with("Extract mixed.zip")), "{:?}", app.message);
    assert_eq!(std::fs::read_to_string(r.join("mixed/two/t.txt")).unwrap(), "2");
    assert_eq!(std::fs::read(&zp).unwrap(), before, "the archive stays as it is");
    // undo: what came out goes, the archive still there
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("mixed").exists() && zp.exists());
    // the other name for it
    unpack(&mut app, "mixed.zip", "unpack", KeyCode::Enter);
    assert!(r.join("mixed/one.txt").exists() && zp.exists());
}

#[test]
fn extract_with_t_trashes_the_archive_and_undo_brings_it_back() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // one folder at the top (as :zip makes them): out as it is
    make_zip(&r, "photos.zip", &[("photos/a.jpg", "jpg"), ("photos/b/c.jpg", "c")]);
    // several items: into a folder named after the archive
    make_zip(&r, "mixed.zip", &[("one.txt", "1"), ("two/t.txt", "2")]);
    app.reload();
    let unzip = |app: &mut App, name: &str| unpack(app, name, "extract", KeyCode::Char('t'));
    unzip(&mut app, "photos.zip");
    assert_eq!(std::fs::read_to_string(r.join("photos/b/c.jpg")).unwrap(), "c");
    assert!(!r.join("photos.zip").exists(), "the archive to the trash");
    unzip(&mut app, "mixed.zip");
    assert_eq!(std::fs::read_to_string(r.join("mixed/one.txt")).unwrap(), "1");
    assert_eq!(std::fs::read_to_string(r.join("mixed/two/t.txt")).unwrap(), "2");
    // undo: the archive back, what came out of it to the trash
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(r.join("mixed.zip").exists() && !r.join("mixed").exists());
    // a name taken beside it: refused, the archive stays
    std::fs::create_dir(r.join("mixed")).unwrap();
    app.reload();
    unzip(&mut app, "mixed.zip");
    assert!(app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("exists")), "{:?}", app.message);
    assert!(r.join("mixed.zip").exists());
    // not an archive: said
    unzip(&mut app, "alpha.txt");
    assert!(app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("isn't an archive")), "{:?}", app.message);
}

#[test]
fn undo_survives_restart() {
    let (d, mut app) = fixture();
    app.on_key(ch('N'));
    type_text(&mut app, "keep");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    let app2 = App::new(Config::default(), root(&d), test_env(d.path()));
    assert_eq!(app2.undo.len(), 1);
}

#[test]
fn undo_asks_before_a_step_of_an_earlier_session() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for n in ["old-1", "old-2"] {
        app.send(Request::Create { path: r.join(n), dir: true });
    }
    settle(&mut app);
    let mut app = App::new(Config::default(), r.clone(), test_env(d.path()));
    assert!(screen(&mut app).contains("U undo: earlier session"));
    app.send(Request::Create { path: r.join("new"), dir: true });
    settle(&mut app);
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("new").exists(), "this session's at once");
    // pressed on and on: it stays at the question
    for _ in 0..3 {
        app.on_key(ch('U'));
        settle(&mut app);
    }
    let text = screen(&mut app);
    assert!(r.join("old-2").exists() && text.contains("From an earlier session. Undo it?") && text.contains("y undo it"), "{text}");
    // Esc leaves it, and so does any other key
    app.on_key(key(KeyCode::Esc));
    assert!(app.undo_view.is_none() && app.undo.len() == 2);
    app.on_key(ch('U'));
    app.on_key(key(KeyCode::Down));
    assert!(app.undo_view.is_none() && r.join("old-2").exists());
    app.on_key(ch('U'));
    app.on_key(ch('y'));
    settle(&mut app);
    assert!(!r.join("old-2").exists() && r.join("old-1").exists() && app.filter.is_empty());
    // done again now, it is this session's; above it the line between them
    app.on_key(ch('Y'));
    settle(&mut app);
    assert!(r.join("old-2").exists() && screen(&mut app).contains("earlier session ──"));
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("old-2").exists());
}

#[test]
fn path_completion() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("Pictures")).unwrap();
    std::fs::create_dir(d.path().join("Public")).unwrap();
    let base = format!("{}/", d.path().display());
    assert_eq!(complete_path(&format!("{base}Pi")), Some(format!("{base}Pictures/")));
    assert_eq!(complete_path(&format!("{base}p")), Some(format!("{base}P")));
}

#[test]
fn wheel_scrolls_without_moving_the_cursor() {
    let (d, mut app) = fixture();
    for i in 0..50 {
        std::fs::write(root(&d).join(format!("f{i:02}")), "x").unwrap();
    }
    app.reload();
    app.hits.list = Rect::new(0, 0, 40, 10);
    let wheel = |kind| MouseEvent { kind, column: 5, row: 5, modifiers: KeyModifiers::NONE };
    app.on_mouse(wheel(MouseEventKind::ScrollDown));
    app.on_mouse(wheel(MouseEventKind::ScrollDown));
    assert_eq!(app.cursor, 0);
    assert_eq!(app.offset, 6);
    assert!(!app.follow);
    // a key brings the cursor back into view
    app.on_key(key(KeyCode::Down));
    assert!(app.follow);
    assert_eq!(app.cursor, 1);
}

#[test]
fn wheel_over_the_preview_scrolls_the_text() {
    let (d, mut app) = fixture();
    let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
    std::fs::write(root(&d).join("long.txt"), text).unwrap();
    app.reload();
    type_text(&mut app, "long");
    app.on_key(key(KeyCode::Esc));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    for _ in 0..200 {
        app.ask_preview();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        if app.hits.preview.height > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let r = app.hits.preview;
    assert!(r.height > 0, "text preview drawn");
    let wheel = |kind| MouseEvent { kind, column: r.x + 2, row: r.y + 2, modifiers: KeyModifiers::NONE };
    let cursor = app.cursor;
    app.on_mouse(wheel(MouseEventKind::ScrollDown));
    app.on_mouse(wheel(MouseEventKind::ScrollDown));
    let path = root(&d).join("long.txt");
    assert_eq!(app.preview_offset(&path), 6);
    assert_eq!(app.cursor, cursor, "the list didn't move");
    assert_eq!(app.offset, 0);
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(text.contains("line 6 ") && !text.contains("line 5 "), "drawn from line 6");
    app.on_mouse(wheel(MouseEventKind::ScrollUp));
    assert_eq!(app.preview_offset(&path), 3);
}

#[test]
fn right_on_a_file_reads_it() {
    let (d, mut app) = fixture();
    let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
    std::fs::write(root(&d).join("long.txt"), text).unwrap();
    app.reload();
    type_text(&mut app, "long");
    app.on_key(key(KeyCode::Esc));
    let cursor = app.cursor;
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    for _ in 0..200 {
        app.ask_preview();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        if app.hits.preview.height > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let path = root(&d).join("long.txt");
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT);
    app.on_key(down);
    app.on_key(down);
    assert_eq!(app.preview_offset(&path), 2);
    assert_eq!(app.cursor, cursor, "Shift+↑↓ scroll, the list stays");
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.cursor, cursor - 1, "↑ goes to the previous file");
    assert!(app.reading && app.selection.is_empty());
    app.on_key(key(KeyCode::Left));
    assert!(!app.reading);
    // a letter ends reading and goes into the filter
    app.on_key(key(KeyCode::Right));
    app.on_key(ch('a'));
    assert!(!app.reading);
    assert_eq!(app.filter, "a");
}

#[test]
fn no_flash_on_first_look() {
    let (d, mut app) = fixture();
    assert!(app.flash.is_empty(), "starting doesn't flash");
    std::fs::write(root(&d).join("new.txt"), "x").unwrap();
    app.reload();
    assert!(app.flash.contains_key(&root(&d).join("new.txt")));
    assert_eq!(app.flash.len(), 1);
    app.go_to(&root(&d).join("src"));
    assert!(!app.flash.contains_key(&root(&d).join("src/main.rs")), "entering a folder doesn't flash");
}

#[test]
fn sidebar_filters_narrow_the_search() {
    let (d, mut app) = fixture();
    app.on_key(ch('/'));
    wait_search(&mut app);
    let Mode::Search(s) = &mut app.mode else { panic!() };
    let all = s.hits.len();
    s.tick(&Facet::Ext("rs".into()));
    assert!(s.hits.iter().all(|&i| s.paths[i].0.ends_with(".rs")));
    assert!(s.hits.len() < all);
    // Backspace with nothing typed drops the filter
    app.on_key(key(KeyCode::Backspace));
    let Mode::Search(s) = &app.mode else { panic!() };
    assert_eq!(s.hits.len(), all);
    // a click on a size row in the drawn sidebar filters by it
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let (r, facet) = app.hits.facets.iter().find(|(_, f)| matches!(f, Facet::Size(_))).cloned().expect("size rows drawn");
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 1, row: r.y, modifiers: KeyModifiers::NONE });
    let Mode::Search(s) = &app.mode else { panic!() };
    let Facet::Size(b) = facet else { unreachable!() };
    assert!(s.ticked.sizes.contains(&b));

    // Backspace: first the filter, then out of the search, staying put
    app.on_key(key(KeyCode::Backspace));
    assert!(matches!(app.mode, Mode::Search(_)));
    app.on_key(key(KeyCode::Backspace));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, root(&d));
}

#[test]
fn wheel_over_the_sidebar_scrolls_the_extensions() {
    let (d, mut app) = fixture();
    // more extensions than the sidebar has rows
    for e in 'a'..='z' {
        std::fs::write(root(&d).join(format!("file.{e}{e}")), "x").unwrap();
    }
    app.on_key(ch('/'));
    wait_search(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    // "show more", then the wheel over the sidebar scrolls the extensions, not the list
    let (r, _) = app.hits.facets.iter().find(|(_, f)| *f == Facet::MoreExts).cloned().expect("show more drawn");
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 1, row: r.y, modifiers: KeyModifiers::NONE });
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let sum = app.hits.summary;
    let offset_before = if let Mode::Search(s) = &app.mode { s.offset } else { 0 };
    app.on_mouse(MouseEvent { kind: MouseEventKind::ScrollDown, column: sum.x + 1, row: sum.y + 1, modifiers: KeyModifiers::NONE });
    let Mode::Search(s) = &app.mode else { panic!() };
    assert!(s.all_exts);
    assert_eq!(s.offset, offset_before, "the list didn't scroll");
    let Mode::Search(s) = &app.mode else { panic!() };
    assert!(s.ext_offset > 0, "the extensions scrolled");
}

#[test]
fn capitals_in_search_are_commands() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_key(ch('/'));
    type_text(&mut app, "beta");
    wait_search(&mut app);
    app.on_key(ch('D'));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Search(_)), "the search stays");
    assert!(!r.join("beta.rs").exists(), "D trashed the hit");
    assert!(app.search().unwrap().hits.is_empty(), "its row went");
    // U: back, its row too; the search stays
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Search(_)));
    assert!(r.join("beta.rs").exists());
    assert_eq!(app.search().unwrap().hits.len(), 1);
    // W: bookmarks the hit's folder; the search stays
    app.on_key(ch('W'));
    assert!(matches!(app.mode, Mode::Search(_)));
    assert!(app.bookmarks.list.iter().any(|b| b.root == r));
    // M: picks where in the jump list, the search behind it; Esc: back to the search
    app.on_key(ch('M'));
    assert!(matches!(app.mode, Mode::History(_)), "picks where");
    app.on_key(key(KeyCode::Esc));
    while !matches!(app.mode, Mode::Search(_) | Mode::Normal) {
        app.on_key(key(KeyCode::Esc));
    }
    assert!(matches!(app.mode, Mode::Search(_)), "back in the search");
    // N T: nothing (a search has no folder of its own)
    app.on_key(ch('N'));
    app.on_key(ch('T'));
    assert!(matches!(&app.mode, Mode::Search(s) if s.input.text() == "beta"));
    app.on_key(ch('Q'));
    assert!(app.quit);
}

#[test]
fn rename_from_the_search_comes_back_to_it() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_key(ch('/'));
    type_text(&mut app, "main");
    wait_search(&mut app);
    app.on_key(ch('R'));
    assert!(matches!(app.mode, Mode::Input { kind: InputKind::Rename, .. }));
    assert!(app.search().is_some(), "the search waits");
    app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, "mainx");
    app.on_key(key(KeyCode::Enter));
    let Mode::Search(s) = &app.mode else { panic!("back in the search") };
    assert_eq!(s.focused(), Some(r.join("src/mainx.rs")), "shows the new name");
    settle(&mut app);
    assert!(r.join("src/mainx.rs").exists());
}

#[test]
fn select_in_the_search_and_rename_them() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_key(ch('/'));
    type_text(&mut app, "rs");
    wait_search(&mut app);
    // Shift+A selects every hit (two .rs files in different folders), the search
    // stays; Shift+R opens the dialog
    app.on_key(ch('A'));
    assert!(matches!(app.mode, Mode::Search(_)));
    assert_eq!(app.selection.len(), 2);
    app.on_key(ch('R'));
    assert!(matches!(app.mode, Mode::MultiRename(_)));
    app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, "$&-x");
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Search(_)), "back in the search");
    settle(&mut app);
    assert!(r.join("beta-x.rs").exists());
    assert!(r.join("src/main-x.rs").exists());
}

#[test]
fn undoing_a_rename_in_the_search_shows_the_names_from_before() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = r.join("photos");
    std::fs::create_dir_all(dir.join("more")).unwrap();
    let names = ["photo-1.jpg", "photo-2.jpg", "photo-3.jpg", "photo-4.jpg", "more/photo-5.jpg"];
    for n in names {
        std::fs::write(dir.join(n), n).unwrap();
    }
    app.go_to(&dir);
    settle(&mut app);
    app.on_key(ch('/'));
    type_text(&mut app, "jpg");
    wait_search(&mut app);
    let shown = |app: &App| {
        let s = app.search().expect("still the search");
        let mut v: Vec<String> = s.hits.iter().map(|&i| s.paths[i].0.clone()).collect();
        v.sort();
        v
    };
    let before = shown(&app);
    assert_eq!(before.len(), 5);
    app.on_key(ch('A'));
    let selected = app.selection.clone();
    app.on_key(ch('R'));
    app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, "$&-x");
    // two of them left out
    let Mode::MultiRename(dlg) = &mut app.mode else { panic!("the dialog") };
    dlg.toggle_skip(0);
    dlg.toggle_skip(1);
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    let after = shown(&app);
    assert_eq!(after.iter().filter(|n| n.contains("-x.jpg")).count(), 3, "{after:?}");
    for (k, want) in [('z', &before), ('y', &after), ('z', &before)] {
        app.on_key(KeyEvent::new(KeyCode::Char(k), KeyModifiers::CONTROL));
        settle(&mut app);
        assert_eq!(&shown(&app), want);
        assert!(shown(&app).iter().all(|n| dir.join(n).exists()));
        assert_eq!(app.selection.len(), 5, "all still selected");
    }
    assert!(names.iter().all(|n| dir.join(n).exists()));
    assert_eq!(app.selection, selected);
    // the click on the undo hint takes the same way; the names swapped: right too
    let swap = |a: &str, b: &str| (dir.join(a), dir.join(b));
    app.focus_after = None;
    let Mode::Search(search) = std::mem::replace(&mut app.mode, Mode::Normal) else { panic!() };
    app.parked_search = Some(search);
    app.apply_rename(vec![swap("photo-1.jpg", "photo-2.jpg"), swap("photo-2.jpg", "photo-1.jpg")]);
    app.unpark_search();
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(dir.join("photo-1.jpg")).unwrap(), "photo-2.jpg", "swapped");
    app.undo_last();
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(dir.join("photo-1.jpg")).unwrap(), "photo-1.jpg");
    assert_eq!((shown(&app), app.selection.len()), (before, 5));
}

#[test]
fn tab_in_the_search_looks_inside_files() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_key(ch('/'));
    wait_search(&mut app);
    app.on_key(key(KeyCode::Tab));
    type_text(&mut app, "n main");
    let Mode::Search(s) = &app.mode else { panic!() };
    assert_eq!(s.grep.text(), "n main", "spaces are text here");
    // the scan runs in the background
    let t = Instant::now();
    loop {
        app.tick();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        if let Mode::Search(s) = &app.mode
            && s.grep_done
            && s.grepping()
            && !s.hits.is_empty()
        {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "content search timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    let Mode::Search(s) = &app.mode else { panic!() };
    // only src/main.rs contains "main" ("fn main() {}")
    assert_eq!(s.hits.len(), 1);
    assert_eq!(s.focused(), Some(r.join("src/main.rs")));
    assert_eq!(app.grep_line(&r.join("src/main.rs")), Some(1));
    // Backspace in the empty field: back to names
    for _ in 0..6 {
        app.on_key(key(KeyCode::Backspace));
    }
    app.on_key(key(KeyCode::Backspace));
    let Mode::Search(s) = &app.mode else { panic!() };
    assert!(!s.in_grep && !s.grepping());
}

#[test]
fn a_slow_folder_is_read_in_the_background() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // no waiting: as if the drive were slow
    app.list_wait = Duration::ZERO;
    app.go_to(&r.join("src"));
    assert_eq!(app.cwd, r.join("src"));
    if app.loading.is_some() {
        assert!(app.view.is_empty(), "not the old folder's items under the new name");
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("reading…"));
    }
    let t = Instant::now();
    while app.loading.is_some() && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert!(app.loading.is_none());
    assert_eq!(names(&app), vec!["main.rs".to_string()], "the listing arrived");
    // going on before it arrives: the late listing is dropped
    app.go_to(&r);
    app.go_to(&r.join("src"));
    app.go_to(&r);
    let t = Instant::now();
    while app.loading.is_some() && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert_eq!(app.cwd, r);
    assert!(names(&app).contains(&"alpha.txt".to_string()), "the folder shown is the one listed");
    // the cursor goes back to where we came from, as with a quick listing
    assert_eq!(app.focused().map(|e| e.name.as_str()), Some("src"));
}

#[test]
fn empty_folders_are_marked_after_the_list_shows() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir(r.join("hollow")).unwrap();
    app.reload();
    let hollow = |app: &App| app.entries.iter().find(|e| e.name == "hollow").unwrap().empty;
    let t = Instant::now();
    while !hollow(&app) && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert!(hollow(&app), "marked by the worker");
    assert!(!app.entries.iter().find(|e| e.name == "src").unwrap().empty);
    // reading the folder again keeps the mark until the check confirms it
    app.reload();
    assert!(hollow(&app), "no flicker");
    // leaving an empty folder: it stays marked (it was listed, with nothing in it)
    app.go_to(&r.join("hollow"));
    app.go_to(&r);
    let t = Instant::now();
    while !hollow(&app) && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert!(hollow(&app), "still empty after a visit");
}

#[test]
fn folders_without_files_say_so() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("shell/inner")).unwrap();
    app.reload();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
    let t = Instant::now();
    loop {
        app.tick();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        if text.contains("shell/  (no files)") {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "no hint: {text}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn preview_comes_back_after_the_list_was_empty() {
    let (d, mut app) = fixture();
    let r = root(&d);
    type_text(&mut app, "alpha");
    app.ask_preview();
    let asked = app.preview_asked.clone();
    assert!(asked.is_some());
    // the list goes empty for a moment (a filter matching nothing), then back
    app.set_filter("zzz".into());
    app.cursor = usize::MAX;
    app.ask_preview();
    assert!(app.preview.is_none());
    app.set_filter("alpha".into());
    app.ask_preview();
    assert_eq!(app.preview_asked.as_ref().map(|k| k.0.clone()), Some(r.join("alpha.txt")), "asked again");
}

#[test]
fn click_an_extension_in_a_folder_preview_searches_it() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("src/lib.rs"), "x").unwrap();
    std::fs::write(r.join("src/notes.txt"), "x").unwrap();
    type_text(&mut app, "src");
    app.on_key(key(KeyCode::Esc));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    let t = Instant::now();
    while app.hits.preview_facets.is_empty() {
        app.tick();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(5), "no stats in the folder preview");
        std::thread::sleep(Duration::from_millis(10));
    }
    let (rect, _) = app.hits.preview_facets.iter().find(|(r, f)| *f == Facet::Ext("rs".into()) && r.width > 10).cloned().expect("an .rs row");
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: rect.x + 2, row: rect.y, modifiers: KeyModifiers::NONE });
    assert_eq!(app.cwd, r.join("src"));
    let Mode::Search(s) = &app.mode else { panic!("searching") };
    assert!(s.ticked.exts.contains("rs"));
}

#[test]
fn click_focuses_rename_fields() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("beta.rs"));
    app.on_key(ch('R'));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let click = |app: &mut App, n: usize| {
        let (rect, _) = *app.hits.rename_fields.iter().find(|(_, k)| *k == n).expect("drawn");
        app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: rect.x + 3, row: rect.y + 1.min(rect.height - 1), modifiers: KeyModifiers::NONE });
    };
    click(&mut app, 0);
    click(&mut app, 11);
    let Mode::MultiRename(dlg) = &app.mode else { panic!() };
    assert_eq!(dlg.field, 0, "Match focused");
    assert!(dlg.regex, "regex switched on");
}

#[test]
fn the_picture_before_stays_while_the_next_is_made() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let path = r.join("alpha.txt");
    // as if the worker had answered with a picture for the file before
    let img = image::DynamicImage::new_rgb8(4, 4);
    app.preview = Some(std::sync::Arc::new(crate::preview::Preview {
        json: None,
        path: path.clone(),
        encoded: None,
        modified: None,
        facts: vec![("Size".into(), "4 × 4 px".into()), ("Preview".into(), "via test".into())],
        body: crate::preview::Body::Image(img.clone()),
        stats: None,
        page: 0,
        pages: None,
        line_map: None,
        seconds: None,
        hex: None, items: Vec::new(),
    }));
    let picker = ratatui_image::picker::Picker::halfblocks();
    app.images.push((path.clone(), picker.new_resize_protocol(img)));
    app.preview_waiting = true;
    app.preview_waiting_since = std::time::Instant::now();
    // without images (image_protocol = "none", tests): nothing kept
    assert_eq!(app.picture_before(), None);
    app.image_mode = ImageMode::Protocol;
    assert_eq!(app.picture_before(), Some((path.clone(), 2)), "the picture and its two fact rows");
    // the next one there: nothing to keep
    app.preview_waiting = false;
    assert_eq!(app.picture_before(), None);
    // taking long: it shows that it's coming instead
    app.preview_waiting = true;
    app.preview_waiting_since = std::time::Instant::now() - std::time::Duration::from_secs(1);
    assert_eq!(app.picture_before(), None);
}

#[test]
fn scrolling_a_pdf_turns_pages() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("doc.pdf"), "%PDF-1.4").unwrap();
    app.reload();
    type_text(&mut app, "doc");
    app.on_key(key(KeyCode::Esc));
    let path = r.join("doc.pdf");
    // as if the worker had answered: a PDF of 3 pages
    app.preview = Some(std::sync::Arc::new(crate::preview::Preview {
        json: None,
        path: path.clone(),
        encoded: None,
        modified: None,
        facts: Vec::new(),
        body: crate::preview::Body::None,
        stats: None,
        page: 0,
        pages: Some(3),
        hex: None, items: Vec::new(),
        line_map: None,
        seconds: None,
    }));
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    app.on_key(key(KeyCode::PageDown));
    assert_eq!(app.preview_offset(&path), 1, "one page per step");
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT);
    app.on_key(down);
    app.on_key(down);
    assert_eq!(app.preview_offset(&path), 2, "stops at the last page");
    app.ask_preview();
    assert_eq!(app.preview_asked.as_ref().map(|k| k.3), Some(2), "asks for page 3");
}

#[test]
fn drives_in_the_jump_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // a "drive" that is just a folder of the fixture; low on space
    app.drives = vec![crate::drives::Drive { root: r.join("src"), label: "STICK".into(), fs: "vfat".into(), dev: String::new(), free: 1_000_000, total: 100_000_000, read_only: false, internal: false }];
    backtick(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer();
    let text: String = buf.content().iter().map(|c| c.symbol()).collect();
    assert!(text.contains("drives") && text.contains("STICK"), "section shown");
    let row = (0..30).find(|&y| (0..120).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().contains("1.0M free")).expect("free space shown");
    let line: String = (0..120).map(|x| buf[(x, row)].symbol().to_string()).collect();
    let x = line.find("1.0M").map(|b| line[..b].chars().count()).unwrap() as u16;
    assert_eq!(buf[(x, row)].fg, crate::theme::RED, "critical free space is red");
    // Enter goes there
    jump_down_to(&mut app, JumpKind::Drive);
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, r.join("src"));
}

#[test]
fn a_plugged_in_drive_is_said() {
    let (d, mut app) = fixture();
    let disk = |name: &str, internal| crate::drives::Drive { root: d.path().join(name), label: name.into(), fs: "vfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal };
    // the drives there at the start are not news
    app.on_msg(Msg::Drives(vec![disk("C", true), disk("OLD", false)]));
    assert!(app.message.is_none());
    app.on_msg(Msg::Drives(vec![disk("C", true), disk("OLD", false), disk("STICK", false)]));
    assert!(app.message.as_ref().is_some_and(|m| m.0.starts_with("STICK plugged in")), "{:?}", app.message);
}


#[test]
fn eject_waits_for_running_copies() {
    let (d, mut app) = fixture();
    let stick = d.path().join("stick");
    std::fs::create_dir(&stick).unwrap();
    app.on_msg(Msg::Drives(vec![crate::drives::Drive { root: stick.clone(), label: "STICK".into(), fs: "vfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: false }]));
    // a copy still running: ejecting only notes it (no unmount command runs here)
    app.pending = 1;
    // Delete on the drive does nothing (the key of deleting); the footer names Ctrl+E
    backtick(&mut app);
    jump_down_to(&mut app, JumpKind::Drive);
    app.on_key(key(KeyCode::Delete));
    assert!(app.ejecting.is_empty() && matches!(app.mode, Mode::History(_)));
    let screen = screen_text(&mut app);
    assert!(screen.contains("ctrl-e eject") && !screen.contains("remove"), "{screen}");
    // Ctrl+E ejects it; the list stays open, the list behind it off the drive
    assert_eq!(app.cwd, stick, "shown while on its row");
    app.on_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    assert_eq!(app.ejecting.get(&stick), Some(&false), "waits");
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("when the copying is done")));
    assert!(matches!(app.mode, Mode::History(_)));
    assert!(!app.cwd.starts_with(&stick));
    // ejected: gone from the list at once, the cursor on a row still there
    app.on_msg(Msg::Ejected("STICK".into(), stick.clone(), Ok(true)));
    assert!(app.drives.is_empty());
    let Mode::History(h) = &app.mode else { panic!() };
    assert!(h.cursor < app.jump_rows().len());
}


#[test]
fn trash_folders_are_not_trashed() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join(".Trash-1000/files")).unwrap();
    assert!(is_trash_folder(&r.join(".Trash-1000")) && is_trash_folder(&r.join(".Trash-1000/files")));
    assert!(!is_trash_folder(&r.join(".Trash-x")) && !is_trash_folder(&r.join("src")));
    app.selection.insert(r.join(".Trash-1000"));
    app.selection.insert(r.join("alpha.txt"));
    app.on_key(ch('D'));
    assert!(matches!(app.mode, Mode::Normal), "refused before asking");
    assert!(app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("trash folder")));
    assert!(r.join("alpha.txt").exists(), "nothing trashed");
}

#[test]
fn a_paste_typed_in_as_keys_keeps_its_indentation() {
    use ratatui::crossterm::event::{Event, KeyEventKind};
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("alpha.txt"), "").unwrap();
    app.reload();
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    assert!(matches!(app.mode, Mode::Edit(_)));
    // as Windows Terminal sends a paste: a key (press and release) for each character
    let text = "a({\n    b\n    c\n})";
    let mut burst = Vec::new();
    for c in text.chars() {
        let code = if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) };
        let mods = if c == '{' || c == '}' { KeyModifiers::CONTROL | KeyModifiers::ALT } else { KeyModifiers::NONE };
        burst.push(Event::Key(KeyEvent::new(code, mods)));
        let mut up = KeyEvent::new(code, mods);
        up.kind = KeyEventKind::Release;
        burst.push(Event::Key(up));
    }
    let events = paste_runs(burst);
    assert!(matches!(events.as_slice(), [Event::Paste(t)] if t == text), "{events:?}");
    for e in events {
        if let Event::Paste(t) = e {
            app.on_paste(&t);
        }
    }
    let Mode::Edit(ed) = &app.mode else { panic!("editing") };
    assert_eq!(ed.lines, ["a({", "    b", "    c", "})"], "no staircase");
    // a few keys typed fast, or one line and Enter: still keys
    let keys = |s: &str| s.chars().map(|c| Event::Key(KeyEvent::new(if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) }, KeyModifiers::NONE))).collect::<Vec<_>>();
    assert!(paste_runs(keys("jjk")).iter().all(|e| matches!(e, Event::Key(_))));
    assert!(paste_runs(keys("abc\n")).iter().all(|e| matches!(e, Event::Key(_))));
    assert!(matches!(paste_runs(keys("ab\ncd")).as_slice(), [Event::Paste(_)]));
}

#[test]
fn quick_edit_saves_and_undoes() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("alpha.txt"), "one\ntwo\n").unwrap();
    app.reload();
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    // → reads, → again edits
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    assert!(matches!(app.mode, Mode::Edit(_)));
    app.on_key(key(KeyCode::End));
    type_text(&mut app, "!");
    app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("alpha.txt")).unwrap(), "one!\ntwo\n");
    let Mode::Edit(ed) = &app.mode else { panic!("still editing") };
    assert!(!ed.dirty() && !ed.saving);
    // nothing changed since: Esc leaves at once, back to reading
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal) && app.reading);
    // U brings the old content back
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('U'));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("alpha.txt")).unwrap(), "one\ntwo\n");
}

#[test]
#[cfg(unix)]
fn quick_edit_through_a_link_edits_the_file() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("real.txt"), "one\n").unwrap();
    std::os::unix::fs::symlink(r.join("real.txt"), r.join("zlink.txt")).unwrap();
    app.reload();
    type_text(&mut app, "zlink");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    assert!(matches!(app.mode, Mode::Edit(_)));
    // the file changes on disk meanwhile: saving refuses
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(r.join("real.txt"), "changed elsewhere\n").unwrap();
    type_text(&mut app, "x");
    app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("real.txt")).unwrap(), "changed elsewhere\n", "not saved over");
    // opened again and saved: the file has it, the link is still a link
    app.mode = Mode::Normal;
    app.reading = false;
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "y");
    app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("real.txt")).unwrap(), "ychanged elsewhere\n");
    assert!(std::fs::symlink_metadata(r.join("zlink.txt")).unwrap().file_type().is_symlink());
}

#[test]
fn history_back_forward_and_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let a = d.path().join("archive");
    std::fs::create_dir_all(a.join("2024")).unwrap();
    let alt = |c| KeyEvent::new(c, KeyModifiers::ALT);
    app.go_to(&a);
    app.go_to(&a.join("2024"));
    // Alt+←: back the way we came, Alt+→ forward again
    app.on_key(alt(KeyCode::Left));
    assert_eq!(app.cwd, a);
    app.on_key(alt(KeyCode::Left));
    assert_eq!(app.cwd, r);
    app.on_key(alt(KeyCode::Right));
    assert_eq!(app.cwd, a);
    // `: where you are first, then the history, newest first
    backtick(&mut app);
    // (the second: the row that bookmarks it)
    assert_eq!(app.history_shown(), [a.clone(), a.clone(), r.clone(), a.join("2024")]);
    // ↓ shows that folder in the list right away (not a visit)
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.cwd, r);
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.cwd, a.join("2024"));
    // typing filters, and the list follows
    type_text(&mut app, "roo");
    assert_eq!(app.history_shown(), std::slice::from_ref(&r));
    assert_eq!(app.cwd, r);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains(&format!(" Go to {} roo ", crate::theme::icons().search)) && screen.contains("root/"), "the title, what's typed behind it");
    // the matched letters are underlined in orange
    let buf = term.backend().buffer();
    // in the jump column (left of the file list)
    let end = app.hits.list.x.saturating_sub(1);
    assert!(end > 20, "the jump list is left of the list");
    let row = (2..30).find(|&y| (0..end).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().contains("root/")).unwrap();
    let col = 0;
    let line: String = (col..end).map(|x| buf[(x, row)].symbol().to_string()).collect();
    let x = col + line.find("root/").map(|b| line[..b].chars().count()).unwrap() as u16;
    assert_eq!(buf[(x, row)].fg, crate::theme::PEACH);
    assert_ne!(buf[(x + 3, row)].fg, crate::theme::PEACH, "t isn't part of the match");
    // Esc (twice: the filter, then the list): back where it was opened
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, a);
    // Enter stays where the list shows, and that is a visit
    backtick(&mut app);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, r);
    assert_eq!(app.back.last(), Some(&a));
}

#[test]
fn history_filter_finds_home_by_name() {
    // only the path's text: nothing is read
    let home = dirs::home_dir().unwrap();
    let name = home.file_name().unwrap().to_string_lossy().to_lowercase();
    assert!(history_match(&home, &name[..1]), "home shows as ~ but its name matches");
    assert!(history_match(&home.join("project"), "proj"));
    assert!(!history_match(&home.join("project"), "home"), "not by the folders it is in");
}

#[test]
fn passing_through_folders_quickly_is_not_history() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // → into src and ← out again at once: not visits
    app.go_right();
    assert_eq!(app.cwd, r.join("src"));
    app.go_up();
    assert!(app.back.is_empty(), "{:?}", app.back);
    // a jump always records where it came from
    app.go_to(d.path());
    assert_eq!(app.back, [r]);
}


#[test]
fn copies_show_up_in_the_target_panel_one_by_one() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    app.open_panel(&out);
    app.on_key(ch('A'));
    assert!(app.selection.len() >= 4);
    app.on_key(ch('C'));
    // the messages one at a time: something lands in the panel before it's all done
    let mut before_done = 0;
    let t = Instant::now();
    while app.pending > 0 && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(50)) {
            let done = matches!(m, Msg::Ops(ops::Event::Done { .. }));
            app.on_msg(m);
            if !done && app.pending > 0 {
                before_done = before_done.max(app.panel.as_ref().unwrap().entries.len());
            }
        }
    }
    assert!(before_done > 0, "items arrived in the panel while copying");
    assert!(app.flash.keys().any(|p| p.starts_with(&out)), "they glow as they land");
    assert_eq!(app.panel.as_ref().unwrap().entries.len(), 4, "all there at the end");
    let _ = r;
}

#[cfg(unix)]
#[test]
fn a_rename_that_fails_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::set_permissions(&r, std::fs::Permissions::from_mode(0o555)).unwrap();
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('R'));
    if let Mode::Input { input, .. } = &mut app.mode {
        input.set("renamed.txt");
    }
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    std::fs::set_permissions(&r, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(r.join("alpha.txt").exists());
    let msg = app.message.clone();
    assert!(matches!(&msg, Some((_, true, _))), "an error is shown: {msg:?}");
}

#[test]
fn nothing_is_tried_on_a_read_only_drive() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_msg(Msg::Drives(vec![crate::drives::Drive { root: r.clone(), label: "OLD".into(), fs: "hfsplus".into(), dev: String::new(), free: 1, total: 2, read_only: true, internal: false }]));
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('D'));
    assert_eq!(app.pending, 0, "not sent");
    let (text, err, _) = app.message.clone().unwrap();
    assert!(err && text.contains("OLD is read-only"), "{text}");
    assert!(r.join("alpha.txt").exists());
    // copying from it elsewhere is fine
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    app.transfer_paths(vec![r.join("alpha.txt")], out.clone(), false);
    settle(&mut app);
    assert!(out.join("alpha.txt").exists());
}

#[test]
fn alt_t_renames_by_date_and_shows_the_date_row() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_key(ch('A'));
    let n = app.selection.len();
    app.on_key(ch('R'));
    assert!(matches!(app.mode, Mode::MultiRename(_)));
    app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::ALT));
    let t = Instant::now();
    while matches!(&app.mode, Mode::MultiRename(dl) if dl.reading_dates()) && t.elapsed() < Duration::from_secs(5) {
        app.tick();
    }
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Date  YYYY MM DD hh mm ss") && screen.contains("file date"), "the date row and the fallback are shown");
    // just the year: all the same, so numbered
    if let Mode::MultiRename(dl) = &mut app.mode {
        dl.date.set("YYYY");
    }
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    let year = chrono::Local::now().format("%Y").to_string();
    let names: Vec<String> = std::fs::read_dir(&r).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.iter().filter(|n| n.starts_with(&year)).count(), n, "{names:?}");
}

#[test]
fn a_new_folder_does_not_wait_behind_a_copy() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // many files keep the copy busy for a while
    std::fs::create_dir_all(r.join("big")).unwrap();
    for j in 0..3000 {
        std::fs::write(r.join("big").join(format!("f{j}.bin")), "data").unwrap();
    }
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    app.transfer_paths(vec![r.join("big")], out.clone(), false);
    app.send(Request::Create { path: r.join("fresh"), dir: true });
    assert_eq!(app.pending, 2);
    let mut order = Vec::new();
    let t = Instant::now();
    while app.pending > 0 && t.elapsed() < Duration::from_secs(10) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(50)) {
            if let Msg::Ops(ops::Event::Done { batch, .. }) | Msg::QuickOps(ops::Event::Done { batch, .. }) = &m {
                order.push(batch.label.clone());
            }
            app.on_msg(m);
        }
    }
    assert!(order.first().is_some_and(|l| l.contains("fresh")), "the folder came first: {order:?}");
    assert!(r.join("fresh").is_dir() && out.join("big").join("f2999.bin").exists());
}

#[test]
fn the_footer_shows_progress_and_how_to_stop_and_the_panel_closes_with_a_click() {
    let (d, mut app) = fixture();
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    app.open_panel(&out);
    // as if a copy were running
    app.pending = 1;
    app.progress = Some(ops::Progress { label: "Copy 3 items".into(), done: 50, total: 100, current: "photos".into(), ..Default::default() });
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Copying 3 items ⣿⣿⣿⣿⣿⡀⣀⣀⣀⣀  50% · photos        ctrl-c stop"), "progress with a bar and the way to stop");
    // running a while: the time left instead of the item (half done in 10 min: 10 more)
    app.progress_clock = Some((("Copy 3 items".into(), 100), Instant::now() - Duration::from_secs(600)));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("50% · ~10min left   ctrl-c stop"), "the time left");
    app.progress_clock = None;
    let at = |r: ratatui::layout::Rect| MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 1, row: r.y, modifiers: KeyModifiers::NONE };
    let stop = app.hits.stop;
    app.on_mouse(at(stop));
    assert!(app.worker.cancel.load(std::sync::atomic::Ordering::Relaxed), "a click on stop cancels");
    app.worker.cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    // Esc leaves two panels; the copy goes on
    app.on_key(key(KeyCode::Esc));
    assert!(app.panel.is_none() && !app.worker.cancel.load(std::sync::atomic::Ordering::Relaxed));
    app.pending = 0;
}

#[test]
fn renames_and_moves_on_one_drive_pass_a_copy_unless_they_touch_it() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("big")).unwrap();
    for j in 0..3000 {
        std::fs::write(r.join("big").join(format!("f{j}.bin")), "data").unwrap();
    }
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    app.transfer_paths(vec![r.join("big")], out.clone(), false);
    // free of the copy: these go ahead
    app.send(Request::Rename { pairs: vec![(r.join("alpha.txt"), r.join("first.txt"))] });
    app.send(Request::Move { sources: vec![r.join("beta.rs")], dest: r.join("src"), conflict: ops::Conflict::Skip, names: ops::Names::Refuse, under: None });
    // the copy's own source, and the name it is about to make: these wait for it
    app.send(Request::Rename { pairs: vec![(r.join("Cargo.toml"), out.join("big"))] });
    app.send(Request::Move { sources: vec![r.join("big").join("f0.bin")], dest: r.clone(), conflict: ops::Conflict::Skip, names: ops::Names::Refuse, under: None });
    let mut order = Vec::new();
    let t = Instant::now();
    while app.pending > 0 && t.elapsed() < Duration::from_secs(10) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(50)) {
            if let Msg::Ops(ops::Event::Done { batch, error, .. }) | Msg::QuickOps(ops::Event::Done { batch, error, .. }) = &m {
                order.push((batch.label.clone(), error.is_some()));
            }
            app.on_msg(m);
        }
    }
    let labels: Vec<&str> = order.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, ["Rename 1 file", "Move 1 file", "Copy 1 folder", "Rename 1 file", "Move 1 file"], "{order:?}");
    assert!(r.join("first.txt").exists() && r.join("src").join("beta.rs").exists());
    // the waiting rename found the copy's folder there: refused, nothing overwritten
    assert!(order[3].1, "renaming onto the copied folder fails: {order:?}");
    assert!(out.join("big").join("f2999.bin").exists() && r.join("Cargo.toml").exists());
    assert!(r.join("f0.bin").exists(), "the file moved out after it was copied");
    assert!(app.lane_main.is_empty() && app.lane_quick.is_empty());
}

#[test]
fn quitting_while_copying_asks_first() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    // as if a copy were running (nothing is sent: the answers are what's tested)
    app.pending = 1;
    app.progress = Some(ops::Progress { label: "Copy 462 items".into(), done: 39, total: 100, current: "Rock".into(), ..Default::default() });
    app.on_key(ch('Q'));
    assert!(!app.quit && matches!(app.mode, Mode::QuitBusy), "a popup, no quitting yet");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Quit while working?") && screen.contains("Copy 462 items") && screen.contains("wait until it's done"));
    // Esc: keep working
    app.on_key(key(KeyCode::Esc));
    assert!(!app.quit && matches!(app.mode, Mode::Normal) && !app.quit_when_idle);
    // w: wait; nothing is cancelled, and it quits when the work is done
    app.on_key(ch('Q'));
    app.on_key(ch('w'));
    assert!(!app.worker.cancel.load(std::sync::atomic::Ordering::Relaxed));
    app.op_done(ops::Batch::new("Copy 462 items"), None, DoneKind::Do, None);
    assert!(app.quit, "quits once done");
    // s: stop, then quit
    app.quit = false;
    app.quit_when_idle = false;
    app.pending = 1;
    app.on_key(ch('Q'));
    app.on_key(ch('s'));
    assert!(app.worker.cancel.load(std::sync::atomic::Ordering::Relaxed) && !app.quit);
    app.on_key(ch('Q'));
    assert!(app.quit, "asked again while stopping: quits now");
    app.worker.cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = r;
}

#[test]
fn a_new_folder_leads_the_history_in_the_jump_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.send(Request::Create { path: r.join("sorted"), dir: true });
    settle(&mut app);
    // visited since; the history in the jump list leads with it all the same
    app.go_to(&r.join("src"));
    assert_eq!(app.history_items().first(), Some(&r.join("sorted")), "the folder just made comes first");
    // undone: gone from the list
    app.undo_last();
    settle(&mut app);
    assert!(!app.history_items().contains(&r.join("sorted")));
}

#[test]
fn words_after_the_bar_hide_hits_and_a_click_brings_them_back() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("build")).unwrap();
    std::fs::write(r.join("build").join("gen.rs"), "").unwrap();
    app.on_key(ch('/'));
    type_text(&mut app, "*.rs | build/");
    wait_search(&mut app);
    let Mode::Search(s) = &app.mode else { panic!() };
    let hits: Vec<String> = s.hits.iter().map(|&i| s.paths[i].0.clone()).collect();
    assert!(!hits.is_empty() && hits.iter().all(|h| h.ends_with(".rs") && !h.starts_with("build/")), "{hits:?}");
    assert_eq!(s.hidden, vec![("build/".to_string(), 1, false)]);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(!screen.contains("hidden (") && app.hits.hidden_chips.is_empty(), "no list of them until asked");
    let screen = open_hidden_list(&mut app);
    assert!(screen.contains("hidden (1)") && screen.contains("build/") && screen.contains("1 hits"), "the list under the hits");
    let chip = app.hits.hidden_chips[0].0;
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: chip.x + 1, row: chip.y, modifiers: KeyModifiers::NONE });
    let Mode::Search(s) = &app.mode else { panic!() };
    assert_eq!(s.input.text(), "*.rs", "the word and the bar are gone");
    assert!(s.hidden.is_empty() && s.hits.iter().any(|&i| s.paths[i].0 == "build/gen.rs"), "shown again");
}

#[test]
fn a_new_order_lights_up_in_the_bottom_border() {
    let (_d, mut app) = fixture();
    app.on_key(ch('/'));
    wait_search(&mut app);
    assert!(app.lit(Lit::Sort).is_none());
    app.on_key(ch('S'));
    assert!(app.lit(Lit::Sort).is_some() && app.animating(), "lit, and drawn again while it fades");
    // in the list too (S and I), not only in the search
    let (_d, mut app) = fixture();
    app.on_key(ch('S'));
    assert!(app.lit(Lit::Sort).is_some() && app.animating());
    app.lit.clear();
    app.on_key(ch('I'));
    assert!(app.lit(Lit::Sort).is_some());
    // hidden files: the same light, on "hidden shown" and the count
    app.on_key(ch('H'));
    assert!(app.lit(Lit::Hidden).is_some());
    assert_eq!(crate::ui::lit_color(&app, Lit::Hidden, crate::theme::OVERLAY0), crate::theme::PEACH, "just changed: orange");
    app.lit.clear();
    assert_eq!(crate::ui::lit_color(&app, Lit::Hidden, crate::theme::OVERLAY0), crate::theme::OVERLAY0);
}

/// Click "n hidden" in the search's bottom border; the screen after.
fn open_hidden_list(app: &mut App) -> String {
    let draw = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().clone()
    };
    let b = draw(app);
    let r = app.hits.hidden_count.expect("a count to click");
    let under: String = (r.x..r.x + r.width).map(|x| b[(x, r.y)].symbol().to_string()).collect();
    assert!(under.contains("hidden") || under.contains("ignoring"), "the click lands on the count: {under:?}");
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 1, row: r.y, modifiers: KeyModifiers::NONE });
    draw(app).content().iter().map(|c| c.symbol()).collect()
}

#[test]
fn skipped_folders_are_never_read_and_the_search_says_so() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for f in ["node_modules/lib/a.js", "target/debug/b.js", "src/c.js"] {
        std::fs::create_dir_all(r.join(f).parent().unwrap()).unwrap();
        std::fs::write(r.join(f), "").unwrap();
    }
    let hits = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        let Mode::Search(s) = &app.mode else { panic!() };
        let mut hits: Vec<String> = s.hits.iter().map(|&i| s.paths[i].0.clone()).collect();
        hits.sort();
        (hits, screen)
    };
    // the default: node_modules
    app.on_key(ch('/'));
    type_text(&mut app, "*.js");
    wait_search(&mut app);
    let (found, screen) = hits(&mut app);
    assert_eq!(found, ["src/c.js", "target/debug/b.js"]);
    assert!(screen.contains("ignoring some ▴"), "said, not silent");
    assert!(open_hidden_list(&mut app).contains("ignoring node_modules (not read)"));
    app.on_key(key(KeyCode::Esc));
    app.go_to(&r);
    // a list of one's own replaces it
    app.cfg.search_skip = vec!["target/".into()];
    app.on_key(ch('/'));
    type_text(&mut app, "*.js");
    wait_search(&mut app);
    let (found, screen) = hits(&mut app);
    assert_eq!(found, ["node_modules/lib/a.js", "src/c.js"]);
    assert!(screen.contains("ignoring target (not read)") && !screen.contains("node_modules (not read)"), "the list stays open");
}

#[test]
fn folders_hidden_in_the_config_are_counted_and_can_be_shown() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for f in ["junk/a.log", "junk/b.log", "deep/notes/c.log", "keep.log"] {
        std::fs::create_dir_all(r.join(f).parent().unwrap()).unwrap();
        std::fs::write(r.join(f), "").unwrap();
    }
    // a name everywhere, and a place on disk
    app.cfg.search_hide = vec!["junk/".into(), format!("{}/deep/", r.display())];
    app.on_key(ch('/'));
    type_text(&mut app, "*.log");
    wait_search(&mut app);
    let Mode::Search(s) = &app.mode else { panic!() };
    let hits: Vec<String> = s.hits.iter().map(|&i| s.paths[i].0.clone()).collect();
    assert_eq!(hits, ["keep.log"]);
    assert_eq!(s.hidden, vec![("junk/".to_string(), 2, true), (format!("{}/deep/", r.display()), 1, true)]);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("· 3 hidden ▴"), "the total at the bottom");
    let shown = open_hidden_list(&mut app);
    assert!(shown.contains("junk/"));
    // a click shows them for this search; the query and the config stay
    let chip = app.hits.hidden_chips[0].0;
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: chip.x + 1, row: chip.y, modifiers: KeyModifiers::NONE });
    let Mode::Search(s) = &app.mode else { panic!() };
    assert_eq!(s.input.text(), "*.log");
    assert_eq!(s.hits.len(), 3, "junk shown again");
    assert_eq!(app.cfg.search_hide.len(), 2);
    // searching inside a hidden place: on purpose, nothing hidden
    app.on_key(key(KeyCode::Esc));
    app.go_to(&r.join("deep"));
    app.on_key(ch('/'));
    type_text(&mut app, "*.log");
    wait_search(&mut app);
    let Mode::Search(s) = &app.mode else { panic!() };
    assert_eq!(s.hits.len(), 1);
}

#[cfg(windows)]
#[test]
fn a_link_windows_wont_list_shows_where_it_leads() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // like C:\Programme: a junction to a folder, listing it denied to everyone
    let (link, target) = (r.join("Programme"), r.join("src"));
    let run = |cmd: &str, args: &[&std::ffi::OsStr]| std::process::Command::new(cmd).args(args).output().unwrap().status.success();
    assert!(run("cmd", &["/C".as_ref(), "mklink".as_ref(), "/J".as_ref(), link.as_os_str(), target.as_os_str()]));
    assert!(run("icacls", &[link.as_os_str(), "/deny".as_ref(), "*S-1-1-0:(RD)".as_ref()]));
    assert!(std::fs::read_dir(&link).is_err(), "listing it is denied");
    app.go_to(&link);
    assert_eq!(crate::ops::real_path(&app.cwd).unwrap(), crate::ops::real_path(&target).unwrap());
    assert!(app.error.is_none() && app.entries.iter().any(|e| e.name == "main.rs"));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("Programme is a link")));
    // back: where it was, not the link again
    app.on_key(key(KeyCode::Left));
    assert_ne!(app.cwd, link);
    run("icacls", &[link.as_os_str(), "/remove:d".as_ref(), "*S-1-1-0".as_ref()]);
}

#[test]
fn ctrl_g_ctrl_c_and_p_in_the_search_take_the_selected_hits_or_the_focused_one() {
    let (_d, mut app) = fixture();
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let msg = |app: &App| app.message.as_ref().map(|m| m.0.clone()).unwrap_or_default();
    let stays = |app: &App| matches!(&app.mode, Mode::Search(s) if s.input.text() == "*.rs");
    app.on_key(ch('/'));
    type_text(&mut app, "*.rs");
    wait_search(&mut app);
    // nothing selected: the focused hit, and the search stays with its query
    app.on_key(ctrl('g'));
    assert_eq!(msg(&app).matches(".rs").count(), 1, "{}", msg(&app));
    assert!(stays(&app));
    app.on_key(ctrl('c'));
    assert!(msg(&app).starts_with("1 file on the clipboard"), "{}", msg(&app));
    app.on_key(ch('P'));
    assert!(msg(&app).contains("1 path"), "{}", msg(&app));
    assert!(stays(&app));
    // both selected (in different folders): both
    app.on_key(key(KeyCode::Char(' ')));
    app.on_key(key(KeyCode::Char(' ')));
    app.on_key(ctrl('g'));
    assert!(msg(&app).contains("beta.rs") && msg(&app).contains("main.rs"), "{}", msg(&app));
    app.on_key(ctrl('c'));
    assert!(msg(&app).starts_with("2 files on the clipboard"), "{}", msg(&app));
    app.on_key(ch('P'));
    assert!(msg(&app).contains("2 path"), "{}", msg(&app));
    assert!(stays(&app), "nothing typed into the query either");
}

#[test]
fn a_search_can_leave_out_subfolders() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("src/alpha-too.txt"), "x").unwrap();
    app.on_key(ch('/'));
    type_text(&mut app, "alpha");
    wait_search(&mut app);
    let hits = |app: &App| {
        let s = app.search().unwrap();
        let mut v: Vec<String> = s.hits.iter().map(|&i| s.paths[i].0.clone()).collect();
        v.sort();
        v
    };
    assert_eq!(hits(&app), ["alpha.txt", "src/alpha-too.txt"]);
    let text = screen(&mut app);
    assert!(text.contains("□ regex  ■ subfolders") && text.contains("Search below"), "{text}");
    // the box clicked: only what is right here
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let area = |app: &App, c| area_of(app, |a| *a == OnClick::Key(ctrl(c), false) ).expect("a box");
    let at = app.hits.areas.iter().filter(|(a, c)| a.y == 1 && *c == OnClick::Key(ctrl('s'), false)).map(|(a, _)| *a).next().expect("the box");
    mouse_at(&mut app, at, PRESS);
    assert_eq!(hits(&app), ["alpha.txt"]);
    let text = screen(&mut app);
    assert!(text.contains("□ regex  □ subfolders") && text.contains("Search only in") && text.contains("1 here"), "{text}");
    // nothing here: says how to look below
    type_text(&mut app, "-too");
    assert!(hits(&app).is_empty() && screen(&mut app).contains("nothing found in this folder (ctrl-s: its subfolders too)"));
    app.on_key(ctrl('s'));
    assert_eq!(hits(&app), ["src/alpha-too.txt"]);
    // looking inside files: the switch looks again, in the files left
    let wait_inside = |app: &mut App| {
        let t = Instant::now();
        app.tick();
        while !app.search().unwrap().grep_done && t.elapsed() < Duration::from_secs(5) {
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
    };
    if let Mode::Search(s) = &mut app.mode {
        s.input.set("alpha");
        s.grep.set("x");
    }
    app.on_key(ctrl('s'));
    std::fs::write(r.join("alpha.txt"), "x").unwrap();
    wait_inside(&mut app);
    assert_eq!(hits(&app), ["alpha.txt"]);
    app.on_key(ctrl('s'));
    wait_inside(&mut app);
    assert_eq!(hits(&app), ["alpha.txt", "src/alpha-too.txt"]);
    if let Mode::Search(s) = &mut app.mode {
        s.grep.set("");
    }
    app.tick();
    // the regex box
    screen(&mut app);
    let at = area(&app, 'r');
    mouse_at(&mut app, at, PRESS);
    assert!(app.search().unwrap().regex && screen(&mut app).contains("■ regex  ■ subfolders"));
    // narrow: the query keeps the room
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
}

#[test]
fn deep_hits_fold_in_the_middle_and_the_preview_names_the_folder() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let deep = "project/build/output/linux-x64/release/package/share/doc/licenses";
    std::fs::create_dir_all(r.join(deep)).unwrap();
    std::fs::write(r.join(deep).join("EULA.pdf"), "").unwrap();
    app.on_key(ch('/'));
    type_text(&mut app, "*.pdf");
    wait_search(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("project/build/") && screen.contains("…") && screen.contains("licenses/EULA.pdf"), "start, …, end");
    assert!(screen.contains("Folder"), "the whole folder in the preview");
    assert!(app.hits.areas.iter().any(|(_, c)| matches!(c, OnClick::Go(_))), "its folders can be clicked");
}

#[test]
fn tab_opens_two_panels_with_this_list_on_the_left() {
    let (d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    let r = root(&d);
    // one list, on a file: Tab opens a second here, on the right; this one stays left, active
    let file = app.view.iter().position(|&i| !app.entries[i].is_dir).unwrap();
    app.cursor = file;
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.panel.as_ref().map(|p| p.dir.clone()), Some(r.clone()));
    assert!(app.active_left);
    assert_eq!(app.cwd, r);
    // with two: Tab switches
    app.go_to(&r.join("src"));
    app.on_key(key(KeyCode::Tab));
    assert_eq!((app.cwd.clone(), app.panel.as_ref().unwrap().dir.clone()), (r.clone(), r.join("src")));
    // back to one list (Esc); on a folder: Tab opens that folder as the other list
    app.on_key(key(KeyCode::Esc));
    assert!(app.panel.is_none());
    let src = app.view.iter().position(|&i| app.entries[i].name == "src").unwrap();
    app.cursor = src;
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.panel.as_ref().map(|p| p.dir.clone()), Some(r.join("src")));
    assert_eq!(app.cwd, r);
}

#[test]
fn ctrl_x_swaps_the_sides_of_two_panels() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // one list: says how to get two
    app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(app.panel.is_none() && app.message.as_ref().is_some_and(|m| m.0.contains("tab opens")));
    app.open_panel(&r.join("src"));
    assert!(app.active_left);
    let (cwd, focus) = (app.cwd.clone(), app.focused().map(|e| e.name.clone()));
    app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    // the same list, still active, now on the right; the other one on the left
    assert!(!app.active_left);
    assert_eq!((app.cwd.clone(), app.focused().map(|e| e.name.clone())), (cwd, focus));
    assert_eq!(app.panel.as_ref().unwrap().dir, r.join("src"));
    app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(app.active_left);
}

#[test]
fn two_panels_tab_switches_and_each_keeps_its_own_state() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    for f in ["one.txt", "two.txt", "three.txt"] {
        std::fs::write(out.join(f), "o").unwrap();
    }
    app.open_panel(&out);
    let draw = |app: &mut App| {
        // the layout in place (not sliding)
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
    };
    draw(&mut app);
    let (list, panel) = (app.hits.list, app.hits.panel);
    assert!(list.x < panel.x && list.width > panel.width, "the active list on the left, wide");
    // the list here has a filter and a cursor on beta
    type_text(&mut app, "beta");
    assert_eq!(app.focused().unwrap().name, "beta.rs");
    // Tab: the other list is active, wide, on the right; m goes to the first one
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.cwd, out);
    assert!(app.filter.is_empty(), "the other list's own filter (none)");
    draw(&mut app);
    assert!(app.hits.list.x > app.hits.panel.x && app.hits.list.width > app.hits.panel.width, "the wide one moved");
    assert_eq!(app.target_dir(), r);
    assert_eq!(app.panel.as_ref().unwrap().filter, "beta", "kept for when it's active again");
    app.move_cursor(1);
    let here = app.focused().unwrap().name.clone();
    app.on_key(ch('M'));
    settle(&mut app);
    assert!(r.join(&here).is_file(), "moved to the other list's folder");
    // Tab back: folder, filter and cursor as they were; no visit in the history
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.cwd, r);
    assert_eq!(app.filter, "beta");
    assert_eq!(app.focused().unwrap().name, "beta.rs");
    assert!(!app.back.contains(&out), "each list keeps its own history");
    // Esc: the filter, then the panels
    app.on_key(key(KeyCode::Esc));
    assert!(app.filter.is_empty() && app.panel.is_some());
    app.on_key(key(KeyCode::Esc));
    assert!(app.panel.is_none());
}

#[test]
fn the_divider_slides_into_place() {
    let (d, mut app) = fixture();
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    // transitions on, on a clock the test moves
    app.cfg.transitions = true;
    let t0 = Instant::now();
    app.anim.clock = Some(t0);
    let cols = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        (app.hits.list, app.hits.panel)
    };
    let one = cols(&mut app).0;
    // opening: at first as with one panel, the other list not there yet
    app.open_panel(&out);
    let (list, panel) = cols(&mut app);
    assert!(app.animating());
    assert!(list.x <= one.x + 1 && panel.width <= 2, "starts from one panel: {list:?} {panel:?}");
    app.anim.clock = Some(t0 + Duration::from_secs(1));
    let (list, panel) = cols(&mut app);
    assert!(list.width > panel.width && panel.width > 20, "in place");
    let (wide, narrow) = (list.width, panel.width);
    // Tab: the divider starts where it was (the wide column on the left) and moves
    app.on_key(key(KeyCode::Tab));
    let (list, panel) = cols(&mut app);
    assert!(panel.x < list.x && panel.width > list.width, "still where it was: {list:?} {panel:?}");
    app.anim.clock = Some(t0 + Duration::from_secs(2));
    let (list, panel) = cols(&mut app);
    assert!(panel.x < list.x && list.width.abs_diff(wide) <= 1 && panel.width.abs_diff(narrow) <= 1, "moved across");
    assert!(!app.anim.busy());
}

#[test]
fn sizes_and_dates_fade_across_when_panels_switch() {
    let (d, mut app) = fixture();
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("one.txt"), "o").unwrap();
    app.cfg.transitions = true;
    let t0 = Instant::now();
    app.anim.clock = Some(t0);
    // the dates ("now") in each column, and how bright the wide one's are
    let look = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let b = term.backend().buffer().clone();
        let text = |r: Rect| (r.y..r.y + r.height).map(|y| (r.x..r.x + r.width).map(|x| b[(x, y)].symbol().to_string()).collect::<String>()).collect::<String>();
        let (list, panel) = (app.hits.list, app.hits.panel);
        let at = (list.y..list.y + list.height).flat_map(|y| (list.x..list.x + list.width).map(move |x| (x, y))).find(|&(x, y)| b[(x, y)].symbol() == "n" && b[(x + 1, y)].symbol() == "o" && b[(x + 2, y)].symbol() == "w");
        let bright = at.map(|p| b[p].fg);
        (text(panel).contains("now"), bright)
    };
    app.open_panel(&out);
    look(&mut app);
    app.anim.clock = Some(t0 + Duration::from_secs(1));
    look(&mut app);
    app.on_key(key(KeyCode::Tab));
    // the start: the narrow one still has its dates, the wide one's are faded out
    let (narrow_dates, start) = look(&mut app);
    assert!(narrow_dates, "the dates leaving with the narrowing list");
    app.anim.clock = Some(t0 + Duration::from_secs(2));
    let (narrow_dates, end) = look(&mut app);
    assert!(!narrow_dates, "gone once in place");
    let lum = |c: Option<ratatui::style::Color>| match c {
        Some(ratatui::style::Color::Rgb(r, g, b)) => r as u32 + g as u32 + b as u32,
        _ => 0,
    };
    assert!(lum(start) < lum(end), "the wide one's dates come in: {start:?} → {end:?}");
}


#[test]
fn target_panel_takes_moves_and_swaps() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("old.txt"), "o").unwrap();
    let ctrl = |c| KeyEvent::new(c, KeyModifiers::CONTROL);
    // Ctrl+← on a folder without a panel: opens it there (nothing moves)
    assert!(app.focused().unwrap().is_dir);
    app.on_key(ctrl(KeyCode::Left));
    assert_eq!(app.panel.as_ref().unwrap().dir, r.join("src"));
    assert!(r.join("src").exists());
    app.close_panel();
    // on a file without a panel: two panels, where they were last
    type_text(&mut app, "cargo");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ctrl(KeyCode::Left));
    assert_eq!(app.panel.as_ref().map(|p| p.dir.clone()), Some(r.join("src")));
    app.close_panel();
    // (Ctrl+← left the other list on the left; a fresh pair keeps that: here on the right)
    app.active_left = true;
    app.open_panel(&out);
    assert_eq!(app.cwd, r);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("out") && screen.contains("old.txt"), "the panel shows the folder");
    assert!(screen.contains("move \u{f0054} out"), "the footer says where M goes");
    assert!(app.hits.panel.width > 0);
    // M moves the focused file into the panel's folder
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('M'));
    settle(&mut app);
    assert!(out.join("alpha.txt").exists() && !r.join("alpha.txt").exists());
    let p = app.panel.as_ref().unwrap();
    assert!(p.entries.iter().any(|e| e.name == "alpha.txt"), "the panel shows it");
    assert!(app.flash.contains_key(&out.join("alpha.txt")), "and it glows");
    // Tab switches: the list shows the other folder, the other list the old one
    app.selection.insert(r.join("beta.rs"));
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.cwd, out);
    assert_eq!(app.panel.as_ref().unwrap().dir, r);
    assert_eq!(app.selection.len(), 1, "the selection stays");
    // a click on the panel swaps back
    let h = app.hits.panel;
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let h = if h.width > 0 { app.hits.panel } else { h };
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: h.x + 1, row: h.y + 1, modifiers: KeyModifiers::NONE });
    assert_eq!(app.cwd, r);
    // Esc: first the selection, then the panel
    app.on_key(key(KeyCode::Esc));
    assert!(app.selection.is_empty() && app.panel.is_some());
    app.on_key(key(KeyCode::Esc));
    assert!(app.panel.is_none());
    // without the panel, M is "here" again
    assert_eq!(app.target_dir(), r);
    // with it on the right: Ctrl+→ on a file sends this folder there (nothing moves);
    // the active list stays active
    app.open_panel(&out);
    assert!(app.active_left);
    type_text(&mut app, "beta");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ctrl(KeyCode::Right));
    settle(&mut app);
    assert!(r.join("beta.rs").exists() && app.panel.as_ref().unwrap().dir == r && app.active_left && app.cwd == r);
    app.open_panel(&out);
    app.on_key(KeyEvent::new(KeyCode::Char('M'), KeyModifiers::SHIFT));
    settle(&mut app);
    assert!(out.join("beta.rs").exists() && !r.join("beta.rs").exists());
    // Ctrl+← (toward this list): the other's folder here; the other list keeps it, the
    // sides stay
    app.on_key(ctrl(KeyCode::Left));
    settle(&mut app);
    assert!(app.cwd == out && app.panel.as_ref().unwrap().dir == out && app.active_left);
    // on a folder, Ctrl+→: that folder goes there (nothing moves)
    app.go_to(&r);
    settle(&mut app);
    app.on_key(key(KeyCode::Home));
    assert!(app.focused().unwrap().is_dir);
    app.on_key(ctrl(KeyCode::Right));
    assert_eq!(app.panel.as_ref().unwrap().dir, r.join("src"));
    assert!(r.join("src").is_dir());
}

#[test]
fn trashing_the_last_item_keeps_the_cursor_at_the_end() {
    let (_d, mut app) = fixture();
    // src/, alpha.txt, beta.rs, Cargo.toml: on the last one
    app.on_key(key(KeyCode::End));
    let n = app.view.len();
    app.on_key(ch('D'));
    settle(&mut app);
    assert_eq!(app.view.len(), n - 1);
    assert_eq!(app.cursor, n - 2, "the one before takes its place, not the first");
    // in the middle: the next one takes its place
    app.on_key(key(KeyCode::Home));
    app.on_key(key(KeyCode::Down));
    let next = app.entries[app.view[2]].name.clone();
    app.on_key(ch('D'));
    settle(&mut app);
    assert_eq!(app.focused().unwrap().name, next);
}

#[test]
fn shift_h_in_the_search_lists_hidden_files_too() {
    let (_d, mut app) = fixture();
    app.on_key(ch('/'));
    wait_search(&mut app);
    type_text(&mut app, "hid");
    app.on_key(ch('H'));
    assert!(app.show_hidden && matches!(app.mode, Mode::Search(_)), "still searching");
    wait_search(&mut app);
    let Mode::Search(s) = &mut app.mode else { panic!() };
    s.refresh();
    assert_eq!(s.input.text(), "hid", "the query stays");
    assert!(s.hits.iter().any(|&i| s.paths[i].0 == ".hidden"));
}

#[test]
fn shift_s_sorts_search_hits() {
    let (_d, mut app) = fixture();
    app.on_key(ch('/'));
    wait_search(&mut app);
    app.on_key(ch('S'));
    let Mode::Search(s) = &app.mode else { panic!("still searching") };
    assert_eq!(s.sort_label(), "name");
    let names: Vec<String> = s.hits.iter().map(|&i| s.paths[i].0.rsplit('/').next().unwrap().to_lowercase()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    for _ in 0..4 {
        app.on_key(ch('S'));
    }
    let Mode::Search(s) = &app.mode else { panic!("still searching") };
    assert_eq!(s.sort_label(), "best match", "round again");
}


#[test]
fn quick_edit_find_bar_is_drawn() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("alpha.txt"), "one\ntwo one\n").unwrap();
    app.reload();
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    app.on_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
    type_text(&mut app, "one");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Find one  1/2"), "the bar shows the text and the count");
    // Esc closes the bar, still editing (the place stays selected)
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Edit(_)));
}

#[test]
fn quick_edit_leaving_with_changes() {
    let (d, mut app) = fixture();
    let r = root(&d);
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "y");
    // Esc asks; y saves and leaves
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('y'));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(std::fs::read_to_string(r.join("alpha.txt")).unwrap(), "yx");
    // a binary file isn't opened
    std::fs::write(r.join("beta.rs"), [0u8, 1, 2]).unwrap();
    app.reload();
    type_text(&mut app, "beta");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    assert!(matches!(app.mode, Mode::Normal));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("not a text file")));
}

#[test]
fn quick_edit_save_refused_when_changed_on_disk() {
    let (d, mut app) = fixture();
    let r = root(&d);
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "mine ");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(r.join("alpha.txt"), "theirs").unwrap();
    app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("alpha.txt")).unwrap(), "theirs", "not overwritten");
    let Mode::Edit(ed) = &app.mode else { panic!("still editing") };
    assert!(ed.dirty() && !ed.saving, "the edit is kept");
    assert!(app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("changed on disk")));
}

#[test]
fn editing_a_content_search_hit_starts_at_the_match() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let text: String = (1..=30).map(|i| if i == 20 { "the needle is here\n".to_string() } else { format!("line {i}\n") }).collect();
    std::fs::write(r.join("notes.txt"), text).unwrap();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
    app.on_key(ch('/'));
    wait_search(&mut app);
    type_text(&mut app, "notes");
    app.on_key(key(KeyCode::Tab));
    type_text(&mut app, "NEEDLE");
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Search(s) if s.grep_done && s.grepping() && s.hits.len() == 1 && !s.grep_hits.is_empty()) {
        app.tick();
        if let Mode::Search(s) = &mut app.mode {
            s.refresh();
        }
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        if t.elapsed() > Duration::from_secs(5) {
            let Mode::Search(s) = &app.mode else { panic!("left the search") };
            panic!("timed out: hits {:?} done {} grep {:?} query {:?}", s.hits.iter().map(|&i| s.paths[i].0.clone()).collect::<Vec<_>>(), s.grep_done, s.grep.text(), s.input.text());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let list: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(list.contains("notes.txt:20  the needle is here"), "{list}");
    // → reads (at the match), → edits
    app.on_key(key(KeyCode::Right));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    app.on_key(key(KeyCode::Right));
    let Mode::Edit(ed) = &app.mode else { panic!("editing") };
    assert_eq!((ed.row, ed.col), (19, 4), "on the word");
    assert_eq!(ed.top, 16, "the view the preview had (4 lines above the match)");
    assert_eq!(ed.find.as_deref(), Some("NEEDLE"));
    // the word is marked in the editor
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer();
    let marked = buf.content().iter().filter(|c| c.bg == crate::theme::blend(crate::theme::PEACH, crate::theme::BASE, 0.35)).count();
    assert_eq!(marked, 6);
    // Esc: back to reading in the search
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Search(_)) && app.reading);
}

#[test]
fn done_messages_say_how_to_undo() {
    let (_d, mut app) = fixture();
    type_text(&mut app, "alpha");
    app.on_key(ch('D'));
    settle(&mut app);
    assert!(app.message.as_ref().is_some_and(|m| m.0.ends_with("· U to undo")), "{:?}", app.message);
    app.on_key(ch('U'));
    settle(&mut app);
    // (undone: the popup says it)
    let text = screen(&mut app);
    assert!(app.message.is_none() && text.contains("nothing left to undo") && text.contains("Y redo (1)"), "{text}");
}

#[test]
fn markdown_preview_maps_back_to_the_source() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let mut text = String::from("# Title\n\n");
    for i in 0..20 {
        text.push_str(&format!("Paragraph {i} starts\nand goes on\n\n"));
    }
    text.push_str("Last one with\nthe NEEDLE here\n");
    std::fs::write(r.join("doc.md"), text).unwrap();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
    app.on_key(ch('/'));
    wait_search(&mut app);
    type_text(&mut app, "doc");
    app.on_key(key(KeyCode::Tab));
    type_text(&mut app, "needle");
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Search(s) if s.grep_done && !s.grep_hits.is_empty()) {
        app.tick();
        if let Mode::Search(s) = &mut app.mode {
            s.refresh();
        }
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        assert!(t.elapsed() < Duration::from_secs(5), "content search timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    // the preview (rendered: paragraphs joined) arrives
    for _ in 0..200 {
        app.ask_preview();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        if app.preview.as_ref().is_some_and(|p| p.line_map.is_some()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let p = r.join("doc.md");
    let shown = app.preview.as_ref().unwrap().shown_line(63);
    assert!(shown < 63, "fewer lines shown than in the source");
    app.on_key(key(KeyCode::Right));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    app.on_key(key(KeyCode::Right));
    let Mode::Edit(ed) = &app.mode else { panic!("editing") };
    assert_eq!((ed.row, ed.col), (63, 4), "on the word, in the source");
    // back: the preview shows that part again
    app.on_key(key(KeyCode::Esc));
    assert!(app.preview_offset(&p) <= shown);
}

#[test]
fn moving_to_another_disk_copies_then_trashes_the_source() {
    // two temporary folders on different file systems, when the machine has them
    let shm = std::path::Path::new("/dev/shm");
    let (d, mut app) = fixture();
    let r = root(&d);
    let Ok(other) = tempfile::tempdir_in(shm) else { return };
    if crate::drives::same_fs(&r, other.path()) {
        return;
    }
    let stick = other.path().to_path_buf();
    app.bookmarks.add(&stick);
    app.bookmarks.set_key(0, Some(3));
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    // M 3: moved onto the other disk (copied, then the original goes to the trash)
    app.on_key(ch('M'));
    app.on_key(ch('3'));
    settle(&mut app);
    assert!(stick.join("alpha.txt").exists() && !r.join("alpha.txt").exists(), "moved across");
    // undone like every move
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(r.join("alpha.txt").exists() && !stick.join("alpha.txt").exists(), "back");
}

#[test]
fn right_reads_in_the_search_too() {
    let (_d, mut app) = fixture();
    app.on_key(ch('/'));
    type_text(&mut app, "rs");
    wait_search(&mut app);
    let first = if let Mode::Search(s) = &app.mode { s.focused() } else { None };
    assert!(first.as_ref().is_some_and(|p| p.is_file()));
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    app.on_key(key(KeyCode::Down));
    let Mode::Search(s) = &app.mode else { panic!("still searching") };
    assert_eq!(s.cursor, 1, "↓: the next hit");
    let second = s.focused().unwrap();
    app.on_key(ch(' '));
    assert!(app.reading && app.selection.contains(&second), "Space selects, still reading");
    assert!(app.reading);
    app.on_key(key(KeyCode::Left));
    assert!(!app.reading);
    assert!(matches!(app.mode, Mode::Search(_)));
}



#[test]
fn multi_rename_numbers() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_key(ch('A'));
    // only files: unselect src
    app.selection.remove(&r.join("src"));
    app.on_key(ch('R'));
    assert!(matches!(app.mode, Mode::MultiRename(_)));
    app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, "file-$n");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    // list order: alpha.txt, beta.rs, Cargo.toml
    assert!(r.join("file-1.txt").exists());
    assert!(r.join("file-2.rs").exists());
    assert!(r.join("file-3.toml").exists());
    assert_eq!(app.selection.len(), 3);
    assert!(app.selection.contains(&r.join("file-2.rs")));
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(r.join("beta.rs").exists());
}

#[test]
fn search_and_jump() {
    let (d, mut app) = fixture();
    app.on_key(ch('/'));
    assert!(matches!(app.mode, Mode::Search(_)));
    type_text(&mut app, "main");
    wait_search(&mut app);
    // Enter opens the file with its app; the search stays
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Search(_)));
    assert!(app.message.as_ref().is_some_and(|(t, _, _)| t.starts_with("Opened")));
    app.on_key(ch(' '));
    assert!(app.selection.contains(&root(&d).join("src/main.rs")));
    // Esc closes it at the hit's folder
    if let Mode::Search(s) = &mut app.mode {
        s.cursor = 0;
    }
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, root(&d).join("src"));
    assert_eq!(app.focused().unwrap().name, "main.rs");
}

#[test]
fn items_in_a_running_copy_are_marked_until_done() {
    let (_d, mut app) = fixture();
    let files: Vec<PathBuf> = app.entries.iter().filter(|e| !e.is_dir).take(2).map(|e| e.path.clone()).collect();
    let [a, b] = &files[..] else { panic!("two files in the fixture") };
    let name = |p: &PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
    // as if a copy of both were queued and working on the first
    app.pending = 1;
    app.lane_main.push_back(Queued { touches: Some(files.clone()), ..Default::default() });
    app.busy_changed();
    let prog = |current: &str| ops::Progress { label: "Copy 2 items".into(), done: 1, total: 10, current: current.into(), ..Default::default() };
    app.on_msg(Msg::Ops(ops::Event::Progress(prog(&name(a)))));
    assert_eq!((app.busy(a), app.busy(b)), (Some(true), Some(false)), "the first worked on, the second waits");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let row = screen_row(&term, &name(b));
    assert!(row.trim_start().starts_with('·') && !row.contains(&format!("{} ·", name(b))), "a dot before the waiting one's icon: {row}");
    // the next one: the first is done
    app.on_msg(Msg::Ops(ops::Event::Progress(prog(&name(b)))));
    assert_eq!((app.busy(a), app.busy(b)), (None, Some(true)));
    // all done: no marks
    app.on_msg(Msg::Ops(ops::Event::Done { batch: ops::Batch::new("Copy 2 items"), error: None, kind: DoneKind::Do, names: None }));
    assert_eq!((app.busy(a), app.busy(b)), (None, None));
}

#[test]
fn rename_setups_come_back_with_up_and_presets_after_them() {
    // (Ctrl+↑↓; plain ↑↓ go from field to field: checked at the end)
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = r.join("pics");
    std::fs::create_dir(&dir).unwrap();
    for n in ["a b.txt", "c d.txt"] {
        std::fs::write(dir.join(n), n).unwrap();
    }
    let items = vec![dir.join("a b.txt"), dir.join("c d.txt")];
    // a rename that ran: remembered
    app.rename_paths(items.clone());
    let Mode::MultiRename(dlg) = &mut app.mode else { panic!("the dialog") };
    dlg.to.set("x $n");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(app.rename_history.last().map(|s| s.to.as_str()), Some("x $n"));
    // next time: ↑ brings it back, then the presets; ↓ back to what was typed
    let items = vec![dir.join("x 1.txt"), dir.join("x 2.txt")];
    app.rename_paths(items);
    let to = |app: &App| match &app.mode {
        Mode::MultiRename(d) => d.to.text(),
        _ => panic!("the dialog"),
    };
    assert_eq!(to(&app), "$&", "opens as always");
    app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
    assert_eq!(to(&app), "x $n");
    app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
    assert_eq!(to(&app), "$T", "then the presets");
    for _ in 0..4 {
        app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
    }
    assert_eq!(to(&app), "_", "the last preset: spaces to underscores");
    let Mode::MultiRename(dlg) = &app.mode else { panic!() };
    assert_eq!(dlg.setup().find, " ");
    app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
    assert_eq!(to(&app), "_", "stays at the end");
    for _ in 0..6 {
        app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::CONTROL));
    }
    assert_eq!(to(&app), "$&", "back to what was typed");
    // plain ↑↓: the next field and back, the text as it was
    let Mode::MultiRename(dlg) = &app.mode else { panic!() };
    assert_eq!(dlg.field, 1);
    app.on_key(key(KeyCode::Down));
    let Mode::MultiRename(dlg) = &app.mode else { panic!() };
    assert_ne!(dlg.field, 1);
    app.on_key(key(KeyCode::Up));
    let Mode::MultiRename(dlg) = &app.mode else { panic!() };
    assert_eq!(dlg.field, 1);
    assert_eq!(to(&app), "$&");
    app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
    assert_ne!(to(&app), "$&", "Shift+↑ recalls too");
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    assert_eq!(to(&app), "$&");
    // from another field too
    app.on_key(key(KeyCode::Down));
    app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
    assert_ne!(to(&app), "$&", "Ctrl+↑ in any field");
    app.on_key(key(KeyCode::Esc));
    // kept across sessions
    app.save_session();
    let again = App::new(Config::default(), r.clone(), test_env(d.path()));
    assert_eq!(again.rename_history.last().map(|s| s.to.as_str()), Some("x $n"));
}

#[test]
fn moving_away_items_above_and_at_the_cursor_lands_on_the_next_one_left() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = r.join("many");
    std::fs::create_dir(&dir).unwrap();
    for i in 1..=10 {
        std::fs::write(dir.join(format!("f{i:02}.txt")), "x").unwrap();
    }
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    app.go_to_item(&dir.join("f06.txt"));
    let t = Instant::now();
    while app.focused().map(|e| e.name.as_str()) != Some("f06.txt") && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert_eq!(app.focused().map(|e| e.name.as_str()), Some("f06.txt"));
    // two above it and the focused one go
    let gone: Vec<PathBuf> = ["f02.txt", "f03.txt", "f06.txt"].iter().map(|n| dir.join(n)).collect();
    app.send(Request::Move { sources: gone, dest: out, conflict: ops::Conflict::Skip, names: ops::Names::Refuse, under: None });
    settle(&mut app);
    app.reload();
    let t = Instant::now();
    while app.entries.iter().any(|e| e.name == "f02.txt") && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert_eq!(app.focused().map(|e| e.name.as_str()), Some("f07.txt"), "the next one, not three rows further");
}

#[test]
fn vim_keys_half_page() {
    let (_d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    // src/, alpha.txt, beta.rs, Cargo.toml in a list of 4 rows: half a page is 2
    app.hits.list = Rect::new(0, 0, 40, 4);
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    app.on_key(ctrl('d'));
    assert_eq!(app.cursor, 2);
    app.on_key(ctrl('d'));
    assert_eq!(app.cursor, 3, "stops at the last row");
    app.on_key(ctrl('u'));
    assert_eq!(app.cursor, 1);
    // while typing the filter, ctrl-u clears it
    app.on_key(ch('/'));
    app.on_key(ch('b'));
    app.on_key(ctrl('u'));
    assert!(app.filter.is_empty());
}

#[cfg(unix)]
#[test]
fn the_list_says_what_is_unusual_about_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let screen = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
    };
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("deploy.sh"), "#!/bin/sh").unwrap();
    std::fs::set_permissions(r.join("deploy.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir(r.join("empty")).unwrap();
    std::fs::set_permissions(r.join("empty"), std::fs::Permissions::from_mode(0o555)).unwrap();
    app.go_to_item(&r.join("deploy.sh"));
    settle(&mut app);
    let s = screen(&mut app);
    assert!(s.contains("deploy.sh  (executable)"), "{s}");
    assert!(s.contains("Mode      rwxr-xr-x (755)"), "the preview has the whole mode");
    assert!(!s.contains("alpha.txt  ("), "a normal file: nothing");
    // after "empty" or "no files", whichever was found first (not as root)
    let root_user = unsafe { libc::geteuid() } == 0;
    let row: String = s.split("empty/").nth(1).unwrap_or("").chars().take(30).collect();
    assert!(row.contains("read-only)") || root_user, "{s}");
    // permission_marks = false: none
    app.cfg.permission_marks = false;
    let s = screen(&mut app);
    assert!(!s.contains("(executable)") && !s.contains("read-only"));
    std::fs::set_permissions(r.join("empty"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn chmod_from_the_command_line_asks_when_it_should_and_undoes() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &std::path::Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777;
    let (d, mut app) = fixture();
    let r = root(&d);
    let run = |app: &mut App, line: &str| {
        app.on_key(ch(':'));
        app.cmd.input.set(line);
        app.on_key(key(KeyCode::Enter));
    };
    std::fs::set_permissions(r.join("alpha.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(r.join("beta.rs"), std::fs::Permissions::from_mode(0o644)).unwrap();
    // the selection, at once (nothing to ask)
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("beta.rs"));
    run(&mut app, "chmod u+x");
    settle(&mut app);
    assert_eq!((mode(&r.join("alpha.txt")), mode(&r.join("beta.rs"))), (0o744, 0o744));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("U to undo")), "{:?}", app.message);
    app.undo_last();
    settle(&mut app);
    assert_eq!(mode(&r.join("alpha.txt")), 0o644);
    // a mistake stays on the line to fix
    run(&mut app, "chmod u+q");
    assert!(matches!(app.mode, Mode::Command));
    app.on_key(key(KeyCode::Esc));
    // -R asks first; n: nothing
    app.selection.clear();
    app.go_to_item(&r.join("src"));
    run(&mut app, "chmod -R go-r");
    assert!(matches!(&app.mode, Mode::Confirm { question, .. } if question.contains("everything inside")), "asks");
    app.on_key(ch('n'));
    settle(&mut app);
    assert_eq!(mode(&r.join("src")) & 0o044, 0o044, "unchanged");
    // taking your own read permission: asks, says why
    app.go_to_item(&r.join("alpha.txt"));
    run(&mut app, "chmod u-r");
    assert!(matches!(&app.mode, Mode::Confirm { question, .. } if question.contains("your own access")));
    app.on_key(ch('y'));
    settle(&mut app);
    assert_eq!(mode(&r.join("alpha.txt")), 0o244);
    std::fs::set_permissions(r.join("alpha.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
    // from a key: the command line, waiting for the mode
    app.do_target(crate::keymap::Target::Named("chmod"));
    assert!(matches!(app.mode, Mode::Command) && app.cmd.input.text() == "chmod ");
}

#[test]
fn with_two_panels_a_selection_made_elsewhere_comes_into_the_active_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = r.join("out");
    std::fs::create_dir(&out).unwrap();
    app.open_panel(&out);
    // select alpha.txt here, then switch to the other list (out/)
    app.go_to_item(&r.join("alpha.txt"));
    app.on_key(ch(' '));
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.cwd, out);
    assert_eq!(app.target_dir(), out, "the selection is elsewhere: it comes here");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("copy here"), "the footer says so");
    app.on_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
    settle(&mut app);
    assert!(out.join("alpha.txt").exists() && r.join("alpha.txt").exists(), "copied into the active list");
    // a selection here still goes to the other list
    app.selection.clear();
    app.go_to_item(&out.join("alpha.txt"));
    app.on_key(ch(' '));
    assert_eq!(app.target_dir(), r);
}

#[test]
fn reading_an_image_up_and_down_go_through_the_files() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for f in ["photo-001.jpg", "photo-002.jpg"] {
        std::fs::write(r.join(f), "").unwrap();
    }
    app.reload();
    app.go_to_item(&r.join("photo-001.jpg"));
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    app.on_key(key(KeyCode::Down));
    assert!(app.reading, "still reading");
    assert_eq!(app.focused().unwrap().name, "photo-002.jpg");
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.focused().unwrap().name, "photo-001.jpg");
}

#[test]
fn slash_while_reading_finds_in_the_text() {
    let (d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    let r = root(&d);
    let text: String = (0..200).map(|i| if i == 50 || i == 150 { format!("line {i} with a Needle\n") } else { format!("line {i}\n") }).collect();
    std::fs::write(r.join("long.txt"), text).unwrap();
    app.reload();
    app.go_to_item(&r.join("long.txt"));
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    // the preview read and drawn
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    let t0 = Instant::now();
    while app.hits.preview_lines < 200 && t0.elapsed() < Duration::from_secs(5) {
        app.ask_preview();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let path = r.join("long.txt");
    app.on_key(ch('/'));
    type_text(&mut app, "needle");
    let current = |app: &App| app.read_find.as_ref().and_then(|f| f.current.as_ref().map(|c| c.1));
    assert_eq!(current(&app), Some(50), "the first match as you type");
    assert!(app.preview_offset(&path) <= 50 && app.preview_offset(&path) + 5 > 40, "scrolled there");
    app.on_key(key(KeyCode::Enter));
    // n and N step (round at the ends), still reading
    app.on_key(ch('n'));
    assert_eq!(current(&app), Some(150));
    app.on_key(ch('n'));
    assert_eq!(current(&app), Some(50));
    app.on_key(ch('N'));
    assert_eq!(current(&app), Some(150));
    assert!(app.reading && matches!(app.mode, Mode::Normal));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("2/2") && screen.contains("━"), "the bar counts, the scrollbar has ticks");
    // Esc closes the find, the next leaves reading
    app.on_key(key(KeyCode::Esc));
    assert!(app.read_find.is_none() && app.reading);
    app.on_key(key(KeyCode::Esc));
    assert!(!app.reading);
}

#[test]
fn compare_links_what_moved() {
    use crate::compare::Dir;
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(b.join("docs")).unwrap();
    let text = "a report, long enough to be told apart\n".repeat(8);
    std::fs::write(a.join("report.txt"), &text).unwrap();
    std::fs::write(b.join("docs/report.txt"), &text).unwrap();
    std::fs::write(a.join("new.txt"), "n").unwrap();
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let t0 = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()) && t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    // moved: counted as moved, not new, and nothing proposed for it
    let t = c.tally();
    assert_eq!((t.moved, t.only_left, t.only_right), (1, 1, 0));
    assert_eq!(c.plan(true), [(1, 1, 0), (0, 0, 0)], "only the new file would be copied");
    let rep = c.outcome.as_ref().unwrap().rows.iter().find(|r| r.rel == "report.txt").unwrap().clone();
    assert_eq!(c.dir(&rep), Dir::Skip);
    // f: moved rows only (changed, then moved)
    c.show = crate::app::Show::Changed;
    c.refilter();
    app.on_key(ch('f'));
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    let listed: Vec<String> = c.view.iter().map(|&i| c.outcome.as_ref().unwrap().rows[i].rel.clone()).collect();
    assert_eq!(listed, vec!["docs".to_string(), "report.txt".to_string()]);
    // drawn, focus elsewhere (all rows, on the new file): arrows towards the other half
    c.show = crate::app::Show::All;
    c.refilter();
    c.cursor = c.view.iter().position(|&i| c.outcome.as_ref().unwrap().rows[i].rel == "new.txt").unwrap();
    let draw = |app: &mut App| -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content.iter().map(|c| c.symbol()).collect()
    };
    let screen = draw(&mut app);
    assert!(screen.contains('↗') && screen.contains('↙') && screen.contains("1 moved"), "{screen}");
    // on the moved file: the facts say where
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    c.show = crate::app::Show::Moved;
    c.refilter();
    c.cursor = 1;
    let screen = draw(&mut app);
    assert!(screen.contains("moved: on the right as") && screen.contains("docs/report.txt") && screen.contains("the same contents"), "{screen}");
    // the focus link: a line from this half (left, below) up to the other (right, above),
    // ending in ⇥: it went inside docs/ (→ when it became that row)
    assert!(screen.contains("─╯") && screen.contains("╭─⇥") && screen.contains("tab: the other half, 1 row up"), "{screen}");
    // the same bytes: no differences to show; the file's preview instead
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!(c.diff_paths(c.focused().unwrap()), None);
    // tab: to the other half and back
    app.on_key(key(KeyCode::Tab));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.cursor == 0));
    app.on_key(key(KeyCode::Tab));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.cursor == 1));
    // a probable move (quick: not read) shows the differences of its two paths
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    let mut rep = c.focused().unwrap().clone();
    rep.moved.as_mut().unwrap().sure = false;
    assert_eq!(c.diff_paths(&rep), Some((a.join("report.txt"), b.join("docs").join("report.txt"))));
}

#[test]
fn a_sync_moves_what_moved() {
    use crate::compare::Dir;
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(b.join("docs")).unwrap();
    let text = "a report, long enough to be told apart\n".repeat(8);
    std::fs::write(a.join("report.txt"), &text).unwrap();
    std::fs::write(b.join("docs/report.txt"), &text).unwrap();
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let pump = |app: &mut App, until: &dyn Fn(&App) -> bool| {
        let t0 = Instant::now();
        while !until(app) && t0.elapsed() < Duration::from_secs(5) {
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
    };
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()));
    // on the left file: < puts it where the right has it (moved on the left, the folder made)
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    c.cursor = c.view.iter().position(|&i| c.outcome.as_ref().unwrap().rows[i].rel == "report.txt").unwrap();
    let row = c.focused().unwrap().clone();
    assert_eq!((row.move_for(Dir::ToLeft), row.move_for(Dir::ToRight)), (Some(("report.txt", "docs/report.txt")), Some(("docs/report.txt", "report.txt"))));
    app.on_key(ch('<'));
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!(c.plan(false), [(0, 0, 0), (0, 0, 0)], "nothing copied");
    assert_eq!(c.moves(false).len(), 1, "the other half isn't moved twice");
    // the other half chosen too: still one move
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    c.chosen.insert("docs".into());
    c.dirs.insert("docs".into(), Dir::ToLeft);
    assert_eq!(c.moves(false).len(), 1);
    app.on_key(ch('c'));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.asking.as_ref().is_some_and(|q| q.contains("1 moved on the left") && !q.contains("trash"))), "{:?}", match &app.mode { Mode::Compare(c) => c.asking.clone(), _ => None });
    app.on_key(ch('y'));
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if !c.syncing && c.outcome.is_some()) && app.pending == 0);
    assert_eq!(std::fs::read_to_string(a.join("docs/report.txt")).unwrap(), text);
    assert!(!a.join("report.txt").exists(), "moved, not copied");
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert!(c.view.is_empty(), "the same now");
    // one undo: back, and the folder made for it gone
    app.on_key(ch('u'));
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if !c.syncing && c.outcome.is_some()) && app.pending == 0);
    assert!(a.join("report.txt").exists() && !a.join("docs").exists());
}

#[test]
fn folders_partly_the_same_are_one_row_and_copied_under_their_own_names() {
    use crate::compare::Dir;
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    for (side, name, own) in [(&a, "build-1", "left.txt"), (&b, "build-2", "right.txt")] {
        std::fs::create_dir_all(side.join(name)).unwrap();
        std::fs::write(side.join(name).join("shared.txt"), "in both of them").unwrap();
        std::fs::write(side.join(name).join(own), format!("only in {name}")).unwrap();
    }
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let pump = |app: &mut App, until: &dyn Fn(&App) -> bool| {
        let t0 = Instant::now();
        while !until(app) && t0.elapsed() < Duration::from_secs(5) {
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
    };
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()));
    let shown = screen(&mut app);
    assert!(shown.lines().any(|l| l.contains("build-1/") && l.contains('≈') && l.contains("build-2/")), "{shown}");
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    assert_eq!((c.view.len(), c.tally().moved, c.dir(c.focused().unwrap())), (1, 1, Dir::Skip));
    // the sides swapped and back: still that row
    c.swap();
    assert_eq!(c.focused().unwrap().rels(), ("build-2", "build-1"));
    c.swap();
    // >: the left one is copied beside the right one; nothing is moved or replaced
    app.on_key(ch('>'));
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!((c.plan(false)[0].0, c.plan(false)[0].2, c.moves(false).len()), (1, 0, 0));
    app.on_key(ch('c'));
    app.on_key(ch('y'));
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if !c.syncing && c.outcome.is_some()) && app.pending == 0);
    assert!(b.join("build-1/left.txt").exists() && b.join("build-2/right.txt").exists() && a.join("build-1/left.txt").exists());
    assert!(!a.join("build-2").exists());
}

#[test]
fn a_rename_is_one_row_and_syncs_as_a_rename() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let bytes = "a program, long enough to be told apart\n".repeat(8);
    std::fs::write(a.join("tool.exe"), &bytes).unwrap();
    std::fs::write(b.join("tool-renamed.exe"), &bytes).unwrap();
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let pump = |app: &mut App, until: &dyn Fn(&App) -> bool| {
        let t0 = Instant::now();
        while !until(app) && t0.elapsed() < Duration::from_secs(5) {
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
    };
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()));
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!(c.view.len(), 1, "one row for the rename");
    assert_eq!((c.tally().moved, c.other_half()), (1, None));
    // drawn: both names on one line, ≈ between them
    let draw = |app: &mut App| -> Vec<String> {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 12)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect()
    };
    let lines = draw(&mut app);
    assert!(lines.iter().any(|l| l.contains("tool.exe") && l.contains('≈') && l.contains("tool-renamed.exe")), "{lines:#?}");
    // Ctrl+X: the sides swap, and so do the names
    app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!(c.focused().unwrap().rels(), ("tool-renamed.exe", "tool.exe"));
    app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    // >: the right one takes the left one's name
    app.on_key(ch('>'));
    app.on_key(ch('c'));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.asking.as_ref().is_some_and(|q| q.contains("1 moved on the right"))));
    app.on_key(ch('y'));
    pump(&mut app, &|app| matches!(&app.mode, Mode::Compare(c) if !c.syncing && c.outcome.is_some()) && app.pending == 0);
    assert!(b.join("tool.exe").exists() && !b.join("tool-renamed.exe").exists());
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert!(c.view.is_empty(), "the same now");
}

#[test]
fn the_compare_list_grows_while_comparing() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    for i in 0..3 {
        std::fs::write(a.join(format!("only-left-{i}.txt")), "l").unwrap();
    }
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let t0 = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()) && t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    // played again by hand: the rows as found, then the outcome
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    let o = c.outcome.take().unwrap();
    let g = c.generation;
    c.refilter();
    assert!(c.view.is_empty());
    app.on_msg(Msg::CompareFound(g, o.rows[..2].to_vec()));
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    assert_eq!(c.view.len(), 2, "listed as found");
    c.cursor = 1;
    // drawn: the rows, and how far the comparison got
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("only-left-1.txt") && screen.contains("comparing…"), "{screen}");
    // not chosen or synced before it's done
    app.on_key(ch('>'));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("Still comparing")));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.chosen.is_empty()));
    // another run's rows: dropped
    app.on_msg(Msg::CompareFound(g + 1, o.rows.clone()));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.view.len() == 2));
    // done: all of them, the cursor still on its row
    app.on_msg(Msg::Compared(g, o));
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!((c.view.len(), c.found.is_none()), (3, true));
    assert_eq!(c.focused().map(|r| r.rel.as_str()), Some("only-left-1.txt"));
    // reading the differences: Shift+↑↓ scroll them, ↑↓ go through the pairs
    app.on_key(key(KeyCode::Home));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Down));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.reading && c.cursor == 1));
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.cursor == 1), "the pair stays");
    // Backspace steps back; again: back to the two panels
    app.on_key(key(KeyCode::Backspace));
    assert!(matches!(&app.mode, Mode::Compare(c) if !c.reading));
    app.on_key(key(KeyCode::Backspace));
    assert!(matches!(app.mode, Mode::Normal), "back, as in the list");
}

#[test]
fn spaces_become_bookmarks_and_history_once() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("root");
    for f in ["kept", "recent"] {
        std::fs::create_dir_all(r.join(f)).unwrap();
    }
    let side = d.path().join("side");
    std::fs::create_dir_all(&side).unwrap();
    let spaces = serde_json::json!({ "slots": [null, { "root": r.join("kept"), "pinned": true, "used": 2 }, { "root": r.join("recent"), "pinned": false, "used": 3 }] });
    std::fs::write(side.join("spaces.json"), spaces.to_string()).unwrap();
    let app = App::new(Config::default(), r.clone(), test_env(d.path()));
    assert_eq!(app.bookmarks.by_key(2), Some(0), "the pinned space, with its number");
    assert_eq!(app.bookmarks.get(0).unwrap().root, r.join("kept"));
    assert!(app.back.contains(&r.join("recent")), "the unpinned space is in the history");
    assert!(!app.back.contains(&r.join("kept")));
    assert!(side.join("bookmarks.json").is_file());
}

/// The screen as one string (160 × 20).
fn screen_text(app: &mut App) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, app)).unwrap();
    term.backend().buffer().content().iter().map(|c| c.symbol()).collect()
}

#[test]
fn the_jump_lists_filter_has_the_terminals_own_cursor() {
    let (_d, mut app) = fixture();
    backtick(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 20)).unwrap();
    let mut at = |app: &mut App| {
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let p = term.get_cursor_position().unwrap();
        let row: Vec<String> = term.backend().buffer().content().iter().skip(p.y as usize * 160).take(160).map(|c| c.symbol().to_string()).collect();
        (row[..p.x as usize].concat(), row[p.x as usize..].concat())
    };
    // before the hint; then behind what's typed, which starts in the same column
    let (before, after) = at(&mut app);
    assert!(before.contains("Go to ") && after.starts_with("name or path"), "{before:?} {after:?}");
    type_text(&mut app, "ro");
    let (typed, _) = at(&mut app);
    assert_eq!(typed, format!("{before}ro"));
}

#[test]
fn jump_list_bookmarks_numbers_and_digits() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let photos = d.path().join("photos");
    std::fs::create_dir_all(photos.join("2024")).unwrap();
    app.go_to(&photos);
    app.go_to(&r);
    // ` opens it on where you are; the history below
    backtick(&mut app);
    assert!(matches!(app.mode, Mode::History(_)));
    let rows = app.jump_rows();
    assert_eq!((rows[0].kind, &rows[0].path), (JumpKind::Here, &r));
    assert_eq!((rows[1].kind, &rows[1].path), (JumpKind::Add, &r));
    assert_eq!((rows[2].kind, &rows[2].path), (JumpKind::Recent, &photos));
    // ↓ shows it; Insert bookmarks it, the cursor goes along to its row
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.cwd, photos);
    app.on_key(key(KeyCode::Insert));
    assert_eq!(app.bookmarks.index_of(&photos), Some(0));
    assert_eq!(app.jump_focused().unwrap().kind, JumpKind::Bookmark(0));
    assert!(!app.jump_rows().iter().any(|r| r.kind == JumpKind::Recent && r.path == photos), "not twice");
    assert_eq!(app.bookmarks.by_key(1), Some(0), "the first free number");
    // Alt+3 gives it number 3
    app.on_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT));
    assert_eq!(app.bookmarks.by_key(3), Some(0));
    let s = screen_text(&mut app);
    let column = |t: &str| s.find(t).map(|b| s[..b].chars().count() % 160).unwrap_or_else(|| panic!("no {t}: {s}"));
    assert_eq!((column("▌3 ") + 1, column("Go to")), (column("bookmarks ─"), column("bookmarks ─")), "the title, a heading and the number start together, the mark before them");
    assert_eq!(column("▌3 "), 1, "a column free at the edge");
    // a recent folder: no empty column where the numbers are
    app.on_key(key(KeyCode::Delete));
    app.on_key(key(KeyCode::Home));
    let at = app.jump_rows().iter().position(|r| r.kind == JumpKind::Recent && r.path == photos).expect("recent again");
    let s = screen(&mut app);
    let y = app.hits.jump_rows.iter().find(|(_, i)| *i == at).unwrap().0;
    let row: String = s.chars().skip(y.y as usize * 180 + y.x as usize).take(y.width as usize).collect();
    assert!(row.chars().take_while(|c| [' ', '▌'].contains(c)).count() == 1 && row.contains("photos/"), "{row:?}");
    app.on_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    // ` again: closed, back where it was opened
    backtick(&mut app);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, r);
    // inside, then away: 3 in the jump list picks the bookmark itself
    app.go_to(&photos.join("2024"));
    app.go_to(&r);
    backtick(&mut app);
    app.on_key(ch('3'));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, photos);
    assert_eq!(app.back.last(), Some(&r), "a visit: back goes where you were");
    // Shift+3 (the US layout's #; or the digit with Shift reported) there: as 3, whatever row
    // the cursor is on, and no number changes
    for k in [ch('#'), KeyEvent::new(KeyCode::Char('3'), KeyModifiers::SHIFT)] {
        app.go_to(&r);
        backtick(&mut app);
        app.on_key(key(KeyCode::Down));
        app.on_key(k);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!((app.cwd.clone(), app.bookmarks.by_key(3), app.bookmarks.list.len()), (photos.clone(), Some(0), 1));
    }
    // Shift+3 in the list: its own folder too (a starting point, not where you were)
    app.go_to(&photos.join("2024"));
    app.go_to(&r);
    app.on_key(ch('#'));
    assert_eq!(app.cwd, photos);
    // a number no bookmark has: says so, and the list closes (the next ` opens it again)
    backtick(&mut app);
    app.on_key(ch('7'));
    assert!(matches!(app.mode, Mode::Normal));
    backtick(&mut app);
    assert!(matches!(app.mode, Mode::History(_)));
}

#[test]
fn undo_brings_a_removed_bookmark_back_also_with_the_jump_list_closed() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let undo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    // a file operation, then two bookmarks removed by their stars
    app.trash_paths(vec![r.join("alpha.txt")], false);
    settle(&mut app);
    assert!(!r.join("alpha.txt").exists());
    app.undo_view = None;
    let (a, b) = (r.join("src"), d.path().join("side"));
    std::fs::create_dir_all(&b).unwrap();
    app.bookmarks.add_numbered(&a);
    app.bookmarks.add_numbered(&b);
    backtick(&mut app);
    for p in [&a, &b] {
        screen(&mut app);
        let at = area_of(&app, |c| *c == OnClick::Unbookmark(p.clone())).expect("its star");
        mouse_at(&mut app, at, PRESS);
    }
    assert!(app.bookmarks.list.is_empty());
    // in the jump list, then with it closed: the bookmarks, not the file
    app.on_key(undo);
    assert_eq!(app.bookmarks.by_key(2), app.bookmarks.index_of(&b));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    app.on_key(undo);
    settle(&mut app);
    assert_eq!((app.bookmarks.by_key(1), app.bookmarks.list.len()), (app.bookmarks.index_of(&a), 2));
    assert!(!r.join("alpha.txt").exists(), "the file operation stays");
    // what was done before: the file
    app.on_key(undo);
    settle(&mut app);
    assert!(r.join("alpha.txt").exists());
    // a bookmark removed, then a file operation: that one is undone
    app.unbookmark(&a);
    app.trash_paths(vec![r.join("alpha.txt")], false);
    settle(&mut app);
    app.on_key(undo);
    settle(&mut app);
    assert!(r.join("alpha.txt").exists() && app.bookmarks.index_of(&a).is_none());
    // removed and brought back by hand: nothing of it left to undo
    app.unbookmark(&b);
    assert_eq!(app.bookmarks_gone, 1);
    app.bookmark_from_list(&b);
    assert_eq!(app.bookmarks_gone, 0);
}

#[test]
fn the_collections_cross_in_the_jump_list_empties_it_after_a_question() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.go_to(&r.join("src"));
    app.go_to(&r);
    let c = crate::collection::the(&d.path().join("side/collections"));
    app.selection.insert(r.join("alpha.txt"));
    app.collect();
    settle(&mut app);
    // on its row (the list beside shows it): the × is red under the mouse, and asks
    backtick(&mut app);
    app.on_key(key(KeyCode::Down));
    settle(&mut app);
    assert_eq!(app.cwd, c);
    screen(&mut app);
    let at = area_of(&app, |a| *a == OnClick::DropCollection).expect("its cross");
    assert_eq!(app.clickable(at.x, at.y).map(|(_, danger)| danger), Some(true));
    mouse_at(&mut app, at, PRESS);
    assert!(matches!(&app.mode, Mode::Confirm { question, .. } if question.contains("1 path")));
    // the jump list shows on, without taking clicks
    let text = screen(&mut app);
    assert!(text.contains("Go to") && text.contains("Collection (1 path)"), "{text}");
    assert!(app.hits.jump_rows.is_empty() && area_of(&app, |a| *a == OnClick::DropCollection).is_none());
    // no: nothing changes, the jump list goes on
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::History(_)) && c.exists() && app.jump_parked.is_none());
    // yes: emptied, the row gone, the files stay
    screen(&mut app);
    let at = area_of(&app, |a| *a == OnClick::DropCollection).expect("its cross");
    mouse_at(&mut app, at, PRESS);
    app.on_key(ch('y'));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::History(_)) && !c.exists() && r.join("alpha.txt").exists());
    assert_eq!(app.cwd, r);
    assert!(!app.jump_rows().iter().any(|row| row.kind == JumpKind::Collection));
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('U'));
    settle(&mut app);
    assert_eq!(crate::collection::count(&c), 1, "undone");
    // opened inside it: closed, and out of it
    app.open_collection();
    settle(&mut app);
    backtick(&mut app);
    screen(&mut app);
    let at = area_of(&app, |a| *a == OnClick::DropCollection).expect("its cross");
    mouse_at(&mut app, at, PRESS);
    app.on_key(ch('y'));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Normal) && !c.exists());
    assert_eq!(app.cwd, r);
}

#[test]
fn the_cross_of_the_jump_list_closes_it_where_it_was_opened() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.go_to(&r.join("src"));
    app.go_to(&r);
    backtick(&mut app);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.cwd, r.join("src"));
    // (with something typed, too: Esc would clear that first)
    type_text(&mut app, "sr");
    let text = screen(&mut app);
    let row: String = text.chars().skip(180).take(180).collect();
    let at = area_of(&app, |c| *c == OnClick::CloseJump).expect("its cross");
    assert!(row.contains("Go to") && at.y == 1, "{row}");
    assert_eq!(row.chars().nth(at.x as usize + 1), Some('×'));
    // in the column of the stars
    let star = area_of(&app, |c| matches!(c, OnClick::Bookmark(_))).expect("a star");
    assert_eq!(star.x, at.x);
    mouse_at(&mut app, at, PRESS);
    assert!(matches!(app.mode, Mode::Normal) && app.cwd == r);
}

#[test]
fn a_click_beside_the_jump_list_closes_it_and_goes_there() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = r.join("photos");
    std::fs::create_dir_all(dir.join("2024")).unwrap();
    for i in 0..40 {
        std::fs::write(dir.join(format!("photo-{i:03}.jpg")), "x").unwrap();
    }
    app.go_to(&dir);
    app.go_to(&r);
    backtick(&mut app);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Down));
    settle(&mut app);
    assert_eq!(app.cwd, dir);
    screen(&mut app);
    let list = app.hits.list;
    let at = |row: u16| Rect { y: list.y + row, height: 1, ..list };
    // the wheel scrolls the list, the jump list stays
    mouse_at(&mut app, at(2), MouseEventKind::ScrollDown);
    assert!(app.offset == 3 && matches!(app.mode, Mode::History(_)));
    mouse_at(&mut app, at(2), MouseEventKind::ScrollUp);
    screen(&mut app);
    // a file: closed, on it; back goes to where the jump list was opened
    mouse_at(&mut app, at(2), PRESS);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!((app.cwd.clone(), app.focused().unwrap().name.clone()), (dir.clone(), "photo-001.jpg".into()));
    assert_eq!(app.back.last(), Some(&r));
    // a folder, clicked twice: into it
    app.go_to(&r);
    backtick(&mut app);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Down));
    settle(&mut app);
    screen(&mut app);
    mouse_at(&mut app, at(0), PRESS);
    assert!(matches!(app.mode, Mode::Normal) && app.cwd == dir);
    screen(&mut app);
    mouse_at(&mut app, at(0), PRESS);
    assert_eq!(app.cwd, dir.join("2024"));
}

#[test]
fn a_star_in_the_jump_list_adds_and_removes_a_bookmark() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dirs = ["a", "b", "c"].map(|n| r.join(format!("dir-{n}")));
    for p in &dirs {
        std::fs::create_dir(p).unwrap();
        app.bookmarks.add_numbered(p);
    }
    backtick(&mut app);
    // the cursor on the last one
    for _ in 0..3 {
        app.on_key(key(KeyCode::Down));
    }
    assert_eq!(app.jump_focused().unwrap().path, dirs[2]);
    let text = screen(&mut app);
    assert_eq!(text.matches(crate::theme::icons().star).count(), 3, "{text}");
    let at = area_of(&app, |c| *c == OnClick::Unbookmark(dirs[0].clone())).expect("its star");
    // under the mouse it stands out from the red
    let cross = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(180, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        at.positions().find(|p| buf[*p].symbol() == crate::theme::icons().star).map(|p| buf[p].fg).expect("in its area")
    };
    let faint = cross(&mut app);
    mouse_at(&mut app, at, MouseEventKind::Moved);
    assert!(faint != crate::theme::TEXT && cross(&mut app) == crate::theme::TEXT);
    mouse_at(&mut app, at, PRESS);
    assert_eq!(app.bookmarks.list.iter().map(|b| b.root.clone()).collect::<Vec<_>>(), dirs[1..]);
    assert!(matches!(app.mode, Mode::History(_)) && dirs[0].is_dir(), "only the bookmark; the list stays open");
    assert_eq!(app.jump_focused().unwrap().path, dirs[2], "the cursor on its row");
    app.on_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!((app.bookmarks.list.len(), app.bookmarks.by_key(1)), (3, Some(0)));
    // a recent folder: its outlined star makes it a bookmark, the cursor stays
    app.on_key(key(KeyCode::Esc));
    app.go_to(&r.join("src"));
    app.go_to(&r);
    backtick(&mut app);
    app.on_key(key(KeyCode::Down));
    let on = app.jump_focused().unwrap().path;
    assert!(screen(&mut app).contains(crate::theme::icons().no_star));
    let at = area_of(&app, |c| *c == OnClick::Bookmark(r.join("src"))).expect("its star");
    mouse_at(&mut app, at, PRESS);
    assert_eq!((app.bookmarks.index_of(&r.join("src")), app.bookmarks.by_key(4)), (Some(3), Some(3)));
    assert_eq!(app.jump_focused().unwrap().path, on);
    assert!(app.message.as_ref().is_some_and(|m| m.0.starts_with("Bookmarked src as 4")), "{:?}", app.message);
    // and back: among the recent ones again
    screen(&mut app);
    let at = area_of(&app, |c| *c == OnClick::Unbookmark(r.join("src"))).expect("its star, filled");
    mouse_at(&mut app, at, PRESS);
    assert!(app.jump_rows().iter().any(|row| row.kind == JumpKind::Recent && row.path == r.join("src")));
}

#[test]
fn jump_list_filtered_lists_a_bookmarked_here_once() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let a = d.path().join("alpha");
    std::fs::create_dir_all(&a).unwrap();
    app.bookmarks.add(&a);
    app.go_to(&a);
    backtick(&mut app);
    type_text(&mut app, "alp");
    let rows = app.jump_rows();
    assert_eq!(rows.iter().filter(|row| row.path == a).count(), 1, "once: {rows:?}");
    assert_eq!(rows[0].kind, JumpKind::Bookmark(0));
    assert!(screen_text(&mut app).contains("alpha/ here"), "its row says here");
    // Enter on it: stays
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, a);
    // not bookmarked: the here row stays
    app.go_to(&r);
    backtick(&mut app);
    type_text(&mut app, &r.file_name().unwrap().to_string_lossy());
    assert_eq!(app.jump_rows()[0].kind, JumpKind::Here);
}

#[test]
fn jump_list_reorder_remove_and_name() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (d.path().join("alpha"), d.path().join("beta"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    app.bookmarks.add(&a);
    app.bookmarks.add(&b);
    app.bookmarks.set_key(0, Some(1));
    backtick(&mut app);
    // on the second bookmark: Shift+↑ moves it first, the number stays with alpha
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.jump_focused().unwrap().path, b);
    app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
    assert_eq!(app.bookmarks.list[0].root, b);
    assert_eq!(app.jump_focused().unwrap().path, b, "the cursor went along");
    assert_eq!(app.bookmarks.by_key(1), Some(1));
    // Alt+1 on beta takes the number from alpha
    app.on_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT));
    assert_eq!(app.bookmarks.by_key(1), Some(0));
    assert_eq!(app.bookmarks.list[1].key, None);
    // F2: a name of its own; the list opens again on it
    app.on_key(key(KeyCode::F(2)));
    assert!(matches!(app.mode, Mode::Input { kind: InputKind::BookmarkName, .. }));
    app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, "Second");
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::History(_)));
    assert_eq!(app.bookmarks.list[0].name(), "Second");
    assert_eq!(app.jump_focused().unwrap().label, "Second");
    // the filter finds it by that name
    type_text(&mut app, "seco");
    assert_eq!(app.jump_rows().len(), 1);
    app.on_key(key(KeyCode::Esc));
    // Delete removes it, Ctrl+Z brings it back with its number
    let i = app.jump_rows().iter().position(|r| r.path == b).unwrap();
    if let Mode::History(h) = &mut app.mode {
        h.cursor = i;
    }
    app.on_key(key(KeyCode::Delete));
    assert_eq!(app.bookmarks.index_of(&b), None);
    app.on_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(app.bookmarks.index_of(&b), Some(0));
    assert_eq!(app.bookmarks.by_key(1), Some(0));
    // Ctrl+→: opens it as the other list, this one back where it was
    app.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, r);
    assert_eq!(app.panel.as_ref().map(|p| p.dir.clone()), Some(b));
}

#[test]
fn jump_list_typed_path_goes_there() {
    let (d, mut app) = fixture();
    let r = root(&d);
    backtick(&mut app);
    type_text(&mut app, "./s");
    app.on_key(key(KeyCode::Tab));
    assert!(matches!(&app.mode, Mode::History(h) if h.filter == "./src/"));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, r.join("src"));
    // digits are part of a path; a folder that isn't there: said, stays open
    backtick(&mut app);
    type_text(&mut app, "../2024");
    assert!(matches!(&app.mode, Mode::History(h) if h.filter == "../2024"));
    assert!(screen_text(&mut app).contains("2024 not found") || screen_text(&mut app).contains("2024/ not found"));
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::History(_)), "stays open to fix the path");
}

#[test]
fn m_with_one_panel_picks_where_in_the_jump_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dest = r.join("archive/2024/newsletters");
    std::fs::create_dir_all(&dest).unwrap();
    app.folder_index.folders.insert(dest.clone(), 0);
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    // M on the focused file: the jump list, saying what Enter does
    app.on_key(ch('M'));
    assert!(matches!(&app.mode, Mode::History(h) if h.send.as_ref().is_some_and(|s| s.moving && s.sources == [r.join("alpha.txt")])));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Move alpha.txt to") && screen.contains("enter move here"), "{screen}");
    // a few letters find the folder; Enter moves it there and the list is back here
    type_text(&mut app, "newsl");
    let at = app.jump_rows().iter().position(|row| row.path == dest).unwrap();
    if let Mode::History(h) = &mut app.mode {
        h.cursor = at;
    }
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, r);
    assert!(dest.join("alpha.txt").exists() && !r.join("alpha.txt").exists());
    // undone like every move
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(r.join("alpha.txt").exists());
}

#[test]
fn c_sends_to_a_bookmark_by_its_digit_and_esc_cancels() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let shelf = r.join("shelf");
    std::fs::create_dir(&shelf).unwrap();
    app.bookmarks.add(&shelf);
    app.bookmarks.set_key(0, Some(3));
    type_text(&mut app, "beta");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch(' '));
    // Esc: nothing copied
    app.on_key(ch('C'));
    assert!(matches!(&app.mode, Mode::History(h) if h.send.as_ref().is_some_and(|s| !s.moving)));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.pending, 0);
    // C 3: copied into bookmark 3 at once, here stays
    app.on_key(ch('C'));
    app.on_key(ch('3'));
    settle(&mut app);
    assert_eq!(app.cwd, r);
    assert!(shelf.join("beta.rs").exists() && r.join("beta.rs").exists());
}

/// `` ` `` as a hand presses it: never right after the last one (that would be a dead
/// key's echo).
fn backtick(app: &mut App) {
    app.backtick_at = None;
    app.on_key(ch('`'));
}

#[test]
fn a_doubled_backtick_is_one_press() {
    let (_d, mut app) = fixture();
    // US-International: pressed twice, the dead key sends two at once
    backtick(&mut app);
    app.on_key(ch('`'));
    assert!(matches!(app.mode, Mode::History(_)), "opened, not closed again");
    backtick(&mut app);
    app.on_key(ch('`'));
    assert!(matches!(app.mode, Mode::Normal), "closed, not opened again");
}


#[test]
fn bookmarks_remember_the_place_inside() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // W bookmarks src (the next free number), again removes it; going deeper is remembered
    app.go_to(&r.join("src"));
    app.on_key(ch('W'));
    assert_eq!(app.bookmarks.index_of(&r.join("src")), Some(0));
    assert!(app.message.as_ref().is_some_and(|m| m.0.starts_with("Bookmarked src as 1 (W again")), "{:?}", app.message);
    app.bookmarks.set_key(0, Some(4));
    app.on_key(ch('W'));
    assert!(app.message.as_ref().is_some_and(|m| m.0.starts_with("Removed the bookmark 4 src")), "{:?}", app.message);
    assert!(app.bookmarks.list.is_empty() && r.join("src").is_dir());
    app.on_key(ch('W'));
    assert_eq!((app.bookmarks.list.len(), app.bookmarks.by_key(4)), (1, Some(0)), "back with its number");
    std::fs::create_dir(r.join("src/deep")).unwrap();
    app.go_to(&r.join("src/deep"));
    app.go_to(&r);
    // the jump list: passing over it (which shows src) leaves the place it remembers
    backtick(&mut app);
    type_text(&mut app, "sr");
    assert!(app.filter.is_empty(), "the jump list's text stays in the jump list");
    assert_eq!(app.jump_focused().unwrap().kind, JumpKind::Bookmark(0));
    app.history_follow();
    assert_eq!(app.cwd, r.join("src"), "the bookmark itself is shown");
    app.on_key(key(KeyCode::Esc));
    // (the first Esc clears the text)
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, r);
    // Enter on it: the bookmark itself, not the place inside
    backtick(&mut app);
    jump_down_to(&mut app, JumpKind::Bookmark(0));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, r.join("src"));
    assert!(matches!(app.mode, Mode::Normal));
    assert!(app.filter.is_empty());
}

#[test]
fn shift_digit_goes_to_a_bookmark_and_never_moves_anything() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let deep = r.join("src/deep");
    std::fs::create_dir(&deep).unwrap();
    let i = app.bookmarks.add(&r.join("src"));
    app.bookmarks.set_key(i, Some(1));
    app.go_to(&deep);
    app.go_to(&r);
    // something selected: Shift+1 (the US layout's !) goes, nothing moves
    type_text(&mut app, "alpha");
    app.on_key(ch(' '));
    app.on_key(ch('!'));
    assert_eq!(app.cwd, r.join("src"), "a starting point: its own folder, not where you were in it");
    // Ctrl+Shift+1 sends nothing any more
    app.go_to(&r);
    app.on_key(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::CONTROL | KeyModifiers::SHIFT));
    settle(&mut app);
    assert!(r.join("alpha.txt").exists() && !r.join("src/alpha.txt").exists());
    // the digit with Shift reported (kitty keyboard protocol) goes too
    app.on_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::SHIFT));
    assert_eq!(app.cwd, r.join("src"), "where you were last inside it: its own folder");
    // a number without a bookmark: said, nothing happens
    app.on_key(ch('@'));
    assert_eq!(app.cwd, r.join("src"), "nothing happens");
}

#[test]
fn vim_shift_digit_goes_plain_digit_does_nothing_and_minus_goes_back() {
    let (d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    let r = root(&d);
    let src = r.join("src");
    let i = app.bookmarks.add(&src);
    app.bookmarks.set_key(i, Some(2));
    // a plain digit: nothing (it says where the bookmarks are)
    app.on_key(ch('2'));
    assert_eq!(app.cwd, r);
    // Shift+2 (the US layout's @): there, nothing moved
    app.on_key(ch('j'));
    app.on_key(ch(' '));
    app.on_key(ch('@'));
    settle(&mut app);
    assert_eq!(app.cwd, src);
    assert_eq!(std::fs::read_dir(&src).unwrap().count(), 1, "only main.rs");
    // -: the folder before, and again back
    app.on_key(ch('-'));
    assert_eq!(app.cwd, r);
    app.on_key(ch('-'));
    assert_eq!(app.cwd, src);
    app.on_key(ch('-'));
    assert_eq!(app.cwd, r);
}

#[test]
fn the_jump_key_is_the_key_above_tab_of_the_layout() {
    let (_d, mut app) = fixture_with(Config { keyboard_layout: "de".into(), ..Config::default() });
    assert_eq!(app.jump_key, '^');
    app.on_key(ch('`'));
    assert!(matches!(app.mode, Mode::Normal), "a backtick isn't it on a German layout");
    app.on_key(ch('^'));
    assert!(matches!(app.mode, Mode::History(_)));
    // a dead key pressed twice: ^^ is one press
    app.on_key(ch('^'));
    assert!(matches!(app.mode, Mode::History(_)));
}

/// In the jump list: ↓ until the focused row is `kind` (looking at each on the way).
fn jump_down_to(app: &mut App, kind: JumpKind) {
    for _ in 0..20 {
        if app.jump_focused().is_some_and(|r| r.kind == kind) {
            return;
        }
        app.on_key(key(KeyCode::Down));
    }
    panic!("no {kind:?} row");
}

#[test]
fn the_selection_box_shows_what_is_out_of_sight() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let draw = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
    };
    // selected here: the list is the selection, no box
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("beta.rs"));
    assert!(!draw(&mut app).contains("Selection"));
    // elsewhere: the box, one row per item
    app.go_to(&r.join("src"));
    let s = draw(&mut app);
    assert!(s.contains("Selection") && s.contains("2 files") && s.contains("alpha.txt") && s.contains("beta.rs"), "{s}");
    // two panels with the other list on that folder: in sight again
    app.open_panel(&r);
    assert!(!draw(&mut app).contains("Selection"));
    app.close_panel();
    // more than fit: one row per folder, with counts
    for i in 0..10 {
        let p = r.join(format!("src/f{i}.txt"));
        std::fs::write(&p, "x").unwrap();
        app.selection.insert(p);
    }
    app.go_to(&r);
    let s = draw(&mut app);
    assert!(s.contains("12 files") && s.contains("src/") && !s.contains("f3.txt"), "{s}");
    // a click on an item row: its folder, on it
    app.selection.retain(|p| !p.starts_with(r.join("src")));
    app.go_to(&r.join("src"));
    draw(&mut app);
    let (row, _) = app.hits.folders.iter().find(|(_, p)| p.ends_with("beta.rs")).cloned().unwrap();
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: row.x + 2, row: row.y, modifiers: KeyModifiers::NONE });
    settle(&mut app);
    assert_eq!(app.cwd, r);
    assert_eq!(app.focused().unwrap().name, "beta.rs");
}

#[test]
fn the_jump_list_opens_on_the_left_and_keeps_both_lists() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.open_panel(&r.join("src"));
    assert!(app.active_left);
    backtick(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    // both lists still there, the jump list left of them
    let (list, panel) = (app.hits.list, app.hits.panel);
    assert!(panel.width > 0, "the other list stays");
    assert!(list.x < panel.x, "left active, right the other list");
    let row: String = (0..160).map(|x| term.backend().buffer()[(x, 1)].symbol().to_string()).collect();
    let jump = row.find("Go to").map(|b| row[..b].chars().count()).expect("jump list drawn") as u16;
    assert!(jump < list.x && jump < panel.x, "left of both lists: {text}");
}

#[test]
fn tab_opens_two_panels_on_the_side_they_were_closed() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_key(key(KeyCode::Tab));
    assert!(app.panel.is_some() && app.active_left, "at first: the other list on the right");
    // Tab: the other list is now on the left; Esc closes; Tab opens it on the left again
    app.on_key(key(KeyCode::Tab));
    assert!(!app.active_left);
    app.on_key(key(KeyCode::Esc));
    assert!(app.panel.is_none());
    app.on_key(key(KeyCode::Tab));
    assert!(app.panel.is_some() && !app.active_left, "on the left, as closed");
    // and so after a restart
    app.on_key(key(KeyCode::Esc));
    app.save_session();
    let again = App::new(Config::default(), r.clone(), test_env(d.path()));
    assert!(!again.active_left);
}

#[test]
fn tab_plays_no_folder_transition() {
    // switching lists isn't going into another folder: the old rows don't fade out in the
    // other column (the layout eases the change instead)
    let (d, mut app) = fixture();
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("one.txt"), "o").unwrap();
    app.cfg.transitions = true;
    app.open_panel(&out);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert!(!app.list_shot.is_empty());
    app.on_key(key(KeyCode::Tab));
    assert!(app.turn_from.is_none() && app.turn.is_none(), "no folder transition");
    // going into a folder still has one
    app.on_key(key(KeyCode::Tab));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    app.go_to(&d.path().join("root").join("src"));
    assert!(app.turn_from.is_some() || app.turn.is_some(), "into a folder: the transition");
}

#[test]
fn every_panel_draws_at_any_size_and_mid_transition() {
    // each state of the layout, drawn at many window sizes, at the start, the middle and
    // the end of the transition into it: nothing panics, nothing is drawn outside
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("one.txt"), "o").unwrap();
    std::fs::create_dir(r.join("empty-dir")).unwrap();
    app.reload();
    settle(&mut app);
    app.cfg.transitions = true;
    let t0 = Instant::now();
    let mut t = 0u64;
    let sizes = [(1u16, 1u16), (3, 2), (10, 4), (25, 6), (40, 8), (79, 12), (80, 12), (99, 20), (100, 20), (130, 24), (200, 40)];
    let mut draw_all = |app: &mut App, what: &str| {
        for (w, h) in sizes {
            for ms in [0u64, 40, 400] {
                app.anim.clock = Some(t0 + Duration::from_millis(t + ms));
                let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    term.draw(|f| crate::ui::draw(f, app)).unwrap();
                }));
                assert!(res.is_ok(), "{what} at {w}x{h}, +{ms} ms");
            }
            t += 1000;
        }
    };
    draw_all(&mut app, "one list");
    app.on_key(key(KeyCode::Down));
    app.on_key(ch(' '));
    app.on_key(key(KeyCode::Tab));
    settle(&mut app);
    draw_all(&mut app, "two lists");
    app.on_key(key(KeyCode::Tab));
    draw_all(&mut app, "two lists, right active");
    app.open_jump();
    draw_all(&mut app, "jump list with two");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    draw_all(&mut app, "one list again");
    app.open_jump();
    draw_all(&mut app, "jump list with one");
    app.on_key(key(KeyCode::Esc));
    app.go_to(&out);
    settle(&mut app);
    draw_all(&mut app, "a selection out of sight");
    app.on_key(key(KeyCode::Right));
    settle(&mut app);
    draw_all(&mut app, "reading a file");
    app.on_key(key(KeyCode::Left));
    app.on_key(key(KeyCode::Esc));
    app.start_search();
    draw_all(&mut app, "searching");
}

#[test]
fn columns_fade_in_as_the_list_gets_room() {
    // the size bar: where it first fits it is faint, with more room at full strength (no
    // popping in at full strength, as a transition or a resize widens the list)
    let (_d, mut app) = fixture();
    settle(&mut app);
    // (the folder sizes counted in the background change the bars: in before measuring)
    for _ in 0..30 {
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let bar_color = |app: &mut App, w: u16| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 8)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let b = term.backend().buffer().clone();
        (0..8).flat_map(|y| (0..w).map(move |x| (x, y))).find(|&p| b[p].symbol() == "▍").map(|p| b[p].fg)
    };
    let first = (40..120).find(|&w| bar_color(&mut app, w).is_some()).expect("the bar shows somewhere");
    let lum = |c: Option<ratatui::style::Color>| match c {
        Some(ratatui::style::Color::Rgb(r, g, b)) => r as u32 + g as u32 + b as u32,
        _ => 0,
    };
    let (faint, full) = (bar_color(&mut app, first), bar_color(&mut app, first + 20));
    assert!(lum(faint) < lum(full), "first {faint:?}, then {full:?}");
}

#[test]
fn frames_fade_between_active_and_quiet_on_tab() {
    use crate::theme::{LAVENDER, SURFACE1};
    let (d, mut app) = fixture();
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    app.cfg.transitions = true;
    let t0 = Instant::now();
    app.anim.clock = Some(t0);
    // the top-left corner of the active list's frame and of the other list's
    let corners = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let b = term.backend().buffer().clone();
        let (list, panel) = (app.hits.list, app.hits.panel);
        (b[(list.x - 1, list.y - 1)].fg, b[(panel.x, panel.y)].fg)
    };
    app.open_panel(&out);
    corners(&mut app);
    app.anim.clock = Some(t0 + Duration::from_secs(1));
    assert_eq!(corners(&mut app), (LAVENDER, SURFACE1), "in place: the active frame lavender, the other quiet");
    app.on_key(key(KeyCode::Tab));
    assert_eq!(corners(&mut app), (SURFACE1, LAVENDER), "at first each as it was");
    app.anim.clock = Some(t0 + Duration::from_millis(1040));
    let (active, other) = corners(&mut app);
    assert!(active != SURFACE1 && active != LAVENDER && other != SURFACE1 && other != LAVENDER, "on the way: {active:?} {other:?}");
    app.anim.clock = Some(t0 + Duration::from_secs(2));
    assert_eq!(corners(&mut app), (LAVENDER, SURFACE1), "then the other way round");
}

#[test]
fn the_command_panel_says_the_version() {
    let (_d, mut app) = fixture();
    app.on_key(key(KeyCode::F(1)));
    let text = screen(&mut app);
    assert!(text.contains(&format!("╰─ lazyfile {} ─", crate::VERSION)) && text.contains("! runs a shell command"), "{text}");
}

#[test]
fn question_mark_and_f1_open_the_command_panel_and_the_footer_points_there() {
    let (_d, mut app) = fixture();
    let screen = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..30).map(|y| (0..140).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect::<String>()
    };
    // the list's footer: the usual ones and where the rest is
    let s = screen(&mut app);
    let footer = s.lines().last().unwrap();
    for hint in ["filter", "space select", "C copy as…", "M move to…", "R rename", "D trash", "N new folder", "tab two panels", ": commands"] {
        assert!(footer.contains(hint), "{hint}: {footer}");
    }
    // narrower: the file actions go first
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let footer: String = (0..100).map(|x| term.backend().buffer()[(x, 29)].symbol().to_string()).collect();
    assert!(footer.contains("tab two panels  : commands") && footer.contains("space select") && !footer.contains("new folder"), "{footer}");
    // reading: what is about reading
    app.reading = true;
    let s = screen(&mut app);
    let footer = s.lines().last().unwrap();
    assert!(footer.contains("scroll") && footer.contains("edit  enter open") && !footer.contains("trash") && !footer.contains("back to"), "{footer}");
    app.reading = false;
    for k in [ch('?'), key(KeyCode::F(1))] {
        app.mode = Mode::Normal;
        // even with a shell command's output on the line, the panel shows, choosing
        app.cmd.run = None;
        app.on_key(k);
        assert!(matches!(app.mode, Mode::Command) && app.cmd_list_shown() && app.cmd.listing);
        let s = screen(&mut app);
        assert!(s.contains("Commands") && s.contains("moving"), "{s}");
    }
    // vim-direct: what changes files without Shift there too
    let (_d, mut app) = fixture_with(Config { keys: "vim-direct".into(), ..Config::default() });
    app.on_key(ch('?'));
    app.cmd.input.set("move");
    let s = screen(&mut app);
    assert!(s.lines().any(|l| l.contains("move") && l.contains(" m F6")), "{s}");
}

#[test]
fn help_topics_open_in_the_command_panel_and_go_back() {
    use crate::app::CmdRow;
    let (_d, mut app) = fixture();
    let screen = |app: &mut App, h: u16| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, h)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..140).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect::<String>()
    };
    // browsing: a "help" section with every topic
    app.on_key(ch(':'));
    let rows = app.cmd_rows();
    assert_eq!(rows.iter().filter(|r| matches!(r, CmdRow::Topic(_))).count(), crate::help::TOPICS.len());
    // typing finds one; → opens it, the page shows; ↓ scrolls; ← back to the list
    for c in "archiv".chars() {
        app.on_key(ch(c));
    }
    let at = app.cmd_choices().iter().position(|r| matches!(r, CmdRow::Topic(t) if t.name == "archives")).expect("found");
    app.cmd.pick = at;
    app.on_key(key(KeyCode::Right));
    assert_eq!(app.cmd.topic, Some("archives"));
    let s = screen(&mut app, 12);
    assert!(s.contains("Help · Archives") && s.contains("Copying out"), "{s}");
    app.on_key(key(KeyCode::Down));
    screen(&mut app, 12);
    assert_eq!(app.cmd.topic_scroll, 1);
    app.on_key(key(KeyCode::Left));
    assert_eq!(app.cmd.topic, None);
    assert!(matches!(app.mode, Mode::Command) && app.cmd.input.text() == "archiv", "back where it was");
    // a click on a topic's row opens it too
    app.cmd.input.set("");
    let s = screen(&mut app, 40);
    let &(r, name) = app.hits.topics.first().unwrap_or_else(|| panic!("a topic row shows\n{s}"));
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 2, row: r.y, modifiers: KeyModifiers::NONE });
    assert_eq!(app.cmd.topic, Some(name));
    // Esc: back to the list first, then out
    app.on_key(key(KeyCode::Esc));
    assert!(app.cmd.topic.is_none() && matches!(app.mode, Mode::Command));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn the_folder_index_is_read_at_start_and_kept_without_walking_when_fresh() {
    let (d, mut app) = fixture();
    // a fresh index in the state folder: read, not walked again (nothing outside the
    // temporary folder is read)
    let file = d.path().join("side/folders.txt");
    let mut ix = crate::folders::FolderIndex { walked: crate::command::now_secs(), ..Default::default() };
    ix.folders.insert(d.path().join("somewhere/new-things"), 1);
    ix.save(&file).unwrap();
    app.folders_path = Some(file.clone());
    app.start_folder_index();
    let t = Instant::now();
    while app.folder_index.folders.is_empty() && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert_eq!(app.folder_index.folders.len(), 1);
    // checked again soon after: still fresh, nothing started
    app.start_folder_index();
    assert!(app.folder_index.walked > 0);
    // off in the config: nothing
    let (_d2, mut off) = fixture_with(Config { folder_index: false, ..Config::default() });
    off.folders_path = Some(file);
    off.start_folder_index();
    std::thread::sleep(Duration::from_millis(50));
    while let Ok(m) = off.rx.try_recv() {
        off.on_msg(m);
    }
    assert!(off.folder_index.folders.is_empty() && off.folders_walk.is_none());
}

#[test]
fn the_jump_list_finds_folders_never_visited_in_the_folder_index() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let far = r.join("archive/2024/newsletters");
    std::fs::create_dir_all(&far).unwrap();
    // known to the index only (and one that is gone from the disk: not offered)
    app.folder_index.folders.insert(far.clone(), 0);
    app.folder_index.folders.insert(r.join("gone/news"), 0);
    backtick(&mut app);
    type_text(&mut app, "news");
    let rows = app.jump_rows();
    let found: Vec<&PathBuf> = rows.iter().filter(|r| r.kind == JumpKind::Found).map(|r| &r.path).collect();
    assert_eq!(found, [&far]);
    // drawn under "found"
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("found ") && screen.contains("newsletters/"), "{screen}");
    // Enter goes there
    let at = app.history_shown().iter().position(|p| *p == far).unwrap();
    if let Mode::History(h) = &mut app.mode {
        h.cursor = at;
    }
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.cwd, far);
}

#[test]
fn the_jump_list_goes_into_folders_and_back_out() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let photos = r.join("photos");
    std::fs::create_dir_all(photos.join("2024/summer")).unwrap();
    std::fs::create_dir_all(photos.join("2025")).unwrap();
    std::fs::create_dir_all(photos.join(".thumbs")).unwrap();
    app.show_hidden = false;
    app.bookmarks.add(&photos);
    backtick(&mut app);
    type_text(&mut app, "phot");
    let at = app.jump_rows().iter().position(|row| row.path == photos).unwrap();
    if let Mode::History(h) = &mut app.mode {
        h.cursor = at;
    }
    // →: the folder, then its subfolders (no hidden ones); the filter starts again
    app.on_key(key(KeyCode::Right));
    let rows = |app: &App| app.jump_rows().iter().map(|r| (r.kind, r.path.strip_prefix(&photos).unwrap_or(&r.path).to_string_lossy().replace('\\', "/"))).collect::<Vec<_>>();
    assert_eq!(rows(&app), [(JumpKind::Drilled, "".into()), (JumpKind::Sub, "2024".into()), (JumpKind::Sub, "2025".into())]);
    // deeper, typing filters the subfolders
    type_text(&mut app, "2024");
    assert_eq!(rows(&app).len(), 2);
    // (the cursor starts on the first folder inside: the folder gone into is the heading)
    assert_eq!(app.jump_focused().map(|r| r.kind), Some(JumpKind::Sub));
    app.on_key(key(KeyCode::Right));
    assert_eq!(rows(&app)[1], (JumpKind::Sub, "2024/summer".into()));
    assert_eq!(app.cwd, photos.join("2024/summer"), "the list shows the folder under the cursor");
    // ↑ reaches the folder itself
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.jump_focused().map(|r| r.kind), Some(JumpKind::Drilled));
    assert_eq!(app.cwd, photos.join("2024"));
    // ←: back out, the cursor on the folder left and the filter as it was
    app.on_key(key(KeyCode::Left));
    assert!(matches!(&app.mode, Mode::History(h) if h.filter == "2024" && h.drill.len() == 1));
    assert_eq!(app.jump_focused().map(|r| r.path), Some(photos.join("2024")));
    app.on_key(key(KeyCode::Left));
    assert!(matches!(&app.mode, Mode::History(h) if h.filter == "phot" && h.drill.is_empty()));
    // Esc: back where it was opened
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, r);
}

#[test]
fn a_new_folder_from_the_jump_list_and_the_file_moved_into_it() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let shelf = r.join("shelf");
    std::fs::create_dir(&shelf).unwrap();
    app.bookmarks.add(&shelf);
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('M'));
    let at = app.jump_rows().iter().position(|row| row.path == shelf).unwrap();
    if let Mode::History(h) = &mut app.mode {
        h.cursor = at;
    }
    // F7: a name; Esc gives the list back unchanged
    app.on_key(key(KeyCode::F(7)));
    assert!(matches!(app.mode, Mode::Input { kind: InputKind::JumpFolder, .. }));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(&app.mode, Mode::History(h) if h.send.is_some()));
    // again, typed: made, and the list is inside it, Enter moves the file there
    app.on_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
    type_text(&mut app, "letters");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(shelf.join("letters").is_dir());
    assert_eq!(app.jump_focused().map(|r| (r.kind, r.path)), Some((JumpKind::Drilled, shelf.join("letters"))));
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(shelf.join("letters/alpha.txt").exists());
    assert_eq!(app.cwd, r);
}

#[test]
fn rename_edits_the_name_in_its_row() {
    let (_d, mut app) = fixture();
    type_text(&mut app, "beta");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('R'));
    assert!(matches!(app.mode, Mode::Input { kind: InputKind::Rename, .. }));
    app.on_key(key(KeyCode::Home));
    type_text(&mut app, "new-");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer();
    let line = |y: u16| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>();
    let y = app.hits.list.y + (app.cursor - app.hits.list_offset) as u16;
    // the row holds the name being typed, where the name was; no box around it
    assert!(line(y).contains("new-beta.rs"), "{}", line(y));
    assert!(!line(y - 1).contains("Rename") && !line(y + 1).contains('╰'), "no box: {}", line(y - 1));
    // the rows around it stay
    let screen: String = (0..12).map(line).collect();
    assert!(screen.contains("alpha.txt") && screen.contains("Cargo.toml"));
    assert!(screen.contains("enter rename"));
}

#[test]
fn names_taken_docks_at_the_lists_bottom() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = r.join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("alpha.txt"), "old").unwrap();
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch(' '));
    app.go_to(&out);
    settle(&mut app);
    app.on_key(ch('C'));
    assert!(matches!(app.mode, Mode::Conflict { .. }));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer();
    let line = |y: u16| (0..140).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>();
    let list = app.hits.list;
    // its bottom frame line is the list's own bottom line; the top of the list stays
    let title = (0..30).find(|&y| line(y).contains("names taken")).expect("drawn");
    let bottom = (title..30).find(|&y| line(y).contains('╰')).unwrap();
    // (the bottom of the list's column: the selection box below the list included)
    assert_eq!(bottom, 28, "docked at the bottom, above the footer");
    assert!(title > list.y + 2, "the list's first rows stay");
    assert_eq!(buf[(list.x - 1, title)].symbol(), "╭", "as wide as the list");
}

#[test]
fn input_prompts_dock_on_the_lists_side_away_from_the_cursor() {
    let (_d, mut app) = fixture();
    app.on_key(ch('N'));
    let draw = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..20).find(|&y| (0..120).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().contains("New folder")).unwrap()
    };
    // the cursor at the top: the prompt at the bottom, the focused row in view
    let y = draw(&mut app);
    assert!(y > app.hits.list.y + app.hits.list.height / 2, "at the bottom: {y}");
    assert!(app.hits.list.x > 0 && y > app.hits.list.y + 1);
}

#[test]
fn f1_in_a_mode_shows_its_keys_and_page_first_and_esc_goes_back() {
    let (_d, mut app) = fixture();
    backtick(&mut app);
    type_text(&mut app, "ro");
    app.on_key(key(KeyCode::F(1)));
    assert!(matches!(app.mode, Mode::Command));
    let rows = app.cmd_rows();
    assert!(matches!(rows[0], CmdRow::Head("jump list")));
    assert!(rows.iter().take_while(|r| !matches!(r, CmdRow::Topic(_))).any(|r| matches!(r, CmdRow::Key("enter", "stay"))));
    // its page is the first choice
    assert!(matches!(app.cmd_chosen(), Some(CmdRow::Topic(t)) if t.name == "jump-list"));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("jump list") && screen.contains("into / out"), "{screen}");
    // Esc: the jump list again, as it was
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(&app.mode, Mode::History(h) if h.filter == "ro"));
    assert!(app.mode_help.is_none() && app.mode_parked.is_none());
    // `:` later opens the panel as usual, nothing parked comes back
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    app.open_command();
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn arrows_while_renaming_apply_the_name_and_go_on_with_the_next() {
    let (d, mut app) = fixture();
    let dir = root(&d).join("photos");
    std::fs::create_dir_all(dir.join("old.stuff")).unwrap();
    for n in ["a.jpg", "b.jpg", "c.jpg", "d.jpg"] {
        std::fs::write(dir.join(n), n).unwrap();
    }
    app.go_to(&dir);
    settle(&mut app);
    let field = |app: &App| match &app.mode {
        Mode::Input { kind: InputKind::Rename, input, target: Some(t) } => (t.file_name().unwrap().to_string_lossy().into_owned(), input.text(), input.selected),
        _ => panic!("not renaming"),
    };
    // a folder: all of its name; ↓ with nothing typed only goes on
    app.cursor = 0;
    app.on_key(ch('R'));
    assert_eq!(field(&app), ("old.stuff".into(), "old.stuff".into(), Some((0, 9))));
    app.on_key(key(KeyCode::Up));
    assert_eq!(field(&app).0, "old.stuff", "the first one stays");
    app.on_key(key(KeyCode::Down));
    assert_eq!(field(&app), ("a.jpg".into(), "a.jpg".into(), Some((0, 1))));
    assert!(app.undo.is_empty() && app.pending == 0);
    // typing replaces the name, not the extension; sorted to the end, on with b
    type_text(&mut app, "z");
    app.on_key(key(KeyCode::Down));
    assert_eq!(field(&app).0, "b.jpg");
    settle(&mut app);
    assert!(dir.join("z.jpg").exists() && !dir.join("a.jpg").exists());
    assert_eq!((field(&app).0, app.focused().unwrap().name.clone()), ("b.jpg".into(), "b.jpg".into()), "the cursor on the one being renamed");
    // a name that is taken: said, still here with what was typed
    type_text(&mut app, "c");
    app.on_key(key(KeyCode::Down));
    assert_eq!(field(&app), ("b.jpg".into(), "c.jpg".into(), None));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("c.jpg exists already")), "{:?}", app.message);
    // fast, before the first is done: both applied; then up again
    app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, "bb");
    app.on_key(key(KeyCode::Down));
    type_text(&mut app, "cc");
    app.on_key(key(KeyCode::Down));
    settle(&mut app);
    assert!(dir.join("bb.jpg").exists() && dir.join("cc.jpg").exists());
    assert_eq!(app.focused().unwrap().name, "d.jpg");
    app.on_key(key(KeyCode::Up));
    assert_eq!(field(&app).0, "cc.jpg");
    app.on_key(key(KeyCode::Esc));
    // each a step of its own
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(dir.join("c.jpg").exists() && dir.join("bb.jpg").exists());
    // in a search: its hits; a folder renamed, on with what's in it
    std::fs::write(dir.join("old.stuff/old.jpg"), "x").unwrap();
    app.on_key(ch('/'));
    type_text(&mut app, "old");
    wait_search(&mut app);
    if let Mode::Search(s) = &mut app.mode {
        s.cursor = s.hits.iter().position(|&h| s.paths[h].1).unwrap();
    }
    let below = matches!(&app.mode, Mode::Search(s) if s.cursor == 0);
    app.on_key(ch('R'));
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "er");
    app.on_key(key(if below { KeyCode::Down } else { KeyCode::Up }));
    assert_eq!(field(&app).0, "old.jpg");
    settle(&mut app);
    type_text(&mut app, "older");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(dir.join("old.stuffer/older.jpg").exists() && matches!(app.mode, Mode::Search(_)));
}

#[test]
fn f1_while_renaming_offers_the_renaming_page() {
    let (_d, mut app) = fixture();
    type_text(&mut app, "beta");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('R'));
    type_text(&mut app, "x");
    app.on_key(key(KeyCode::F(1)));
    assert!(matches!(app.cmd_rows()[0], CmdRow::Head("rename")));
    assert!(matches!(app.cmd_chosen(), Some(CmdRow::Topic(t)) if t.name == "renaming"));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(&app.mode, Mode::Input { kind: InputKind::Rename, input, .. } if input.text().contains('x')));
}

#[test]
fn a_previewed_file_says_where_its_copies_are() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("inbox")).unwrap();
    std::fs::create_dir_all(r.join("sorted/2024")).unwrap();
    std::fs::write(r.join("inbox/photo-001.jpg"), "same bytes").unwrap();
    std::fs::write(r.join("sorted/2024/photo-001.jpg"), "same bytes").unwrap();
    std::fs::write(r.join("inbox/photo-002.jpg"), "other byte").unwrap();
    let wait_copies = |app: &mut App, path: &Path| {
        let t = Instant::now();
        while app.copies.as_ref().is_none_or(|(p, _)| p != path) && t.elapsed() < Duration::from_secs(5) {
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
    };
    // seen once (previewed) in its sorted place
    app.go_to(&r.join("sorted/2024"));
    settle(&mut app);
    app.ask_preview();
    wait_copies(&mut app, &r.join("sorted/2024/photo-001.jpg"));
    // the one in the inbox: also in sorted/2024
    app.go_to(&r.join("inbox"));
    settle(&mut app);
    type_text(&mut app, "001");
    app.ask_preview();
    let me = r.join("inbox/photo-001.jpg");
    wait_copies(&mut app, &me);
    assert_eq!(app.copies, Some((me.clone(), vec![r.join("sorted/2024/photo-001.jpg")])));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Also in ─") && screen.contains("sorted/2024/") && screen.contains("  photo-001.jpg"), "{screen}");
    assert!(screen.contains("photo-001.jpg ≡"), "the row is marked");
    // a folder of its path clicked: there, on the way to it; its name: there, on it
    let copy = r.join("sorted/2024/photo-001.jpg");
    for (target, cwd, on) in [(r.join("sorted/2024"), r.join("sorted"), "2024"), (copy.clone(), r.join("sorted/2024"), "photo-001.jpg")] {
        let at = area_of(&app, |c| *c == OnClick::Go(target.clone())).expect("shown");
        mouse_at(&mut app, at, PRESS);
        assert_eq!((app.cwd.clone(), app.focused().unwrap().name.clone()), (cwd, on.to_string()));
    }
    app.go_to(&r.join("inbox"));
    settle(&mut app);
    type_text(&mut app, "001");
    app.ask_preview();
    wait_copies(&mut app, &me);
    // :collect_copies: the collection is the file and its copy
    let ctx = app.context();
    assert!(ctx.has_copies);
    app.collect_copies();
    let c = crate::collection::the(&d.path().join("side/collections"));
    assert_eq!(crate::collection::read(&c).unwrap(), [me.clone(), r.join("sorted/2024/photo-001.jpg")]);
    // the other one (same size, other bytes): nothing
    app.on_key(key(KeyCode::Esc));
    type_text(&mut app, "002");
    app.ask_preview();
    let other = r.join("inbox/photo-002.jpg");
    wait_copies(&mut app, &other);
    assert_eq!(app.copies, Some((other, vec![])));
}

#[test]
fn find_duplicates_lists_the_groups_of_a_folder() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let pics = r.join("pics");
    for (n, b) in [("inbox/photo-001.jpg", "aaaa"), ("2024/photo-001.jpg", "aaaa"), ("2024/copy.jpg", "aaaa"), ("inbox/photo-002.jpg", "bbbb"), ("2024/other.jpg", "cccc"), (".git/objects/x", "aaaa")] {
        let p = pics.join(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }
    app.go_to(&pics);
    app.go_to(&r);
    settle(&mut app);
    type_text(&mut app, "pics");
    assert_eq!(app.focused().map(|e| e.path.clone()), Some(pics.clone()));
    app.find_duplicates();
    let t = Instant::now();
    while app.cmd.run.is_none() && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let lines = app.cmd.run.as_ref().map(|r| r.lines.clone()).expect("shown");
    assert!(lines[0].starts_with("1 groups of copies among 5 files"), "{lines:?}");
    let paths: Vec<&String> = lines.iter().filter(|l| l.starts_with("  ")).collect();
    assert_eq!(paths.len(), 3, "the three copies, not the one in .git: {lines:?}");
    assert!(app.cmd_output_shown(), "the command output shows them");
    assert!(app.has_copies.contains(&pics.join("inbox/photo-001.jpg")));
}

#[test]
fn a_collection_of_the_selection_acts_on_the_real_files() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // select across two folders
    type_text(&mut app, "alpha");
    app.on_key(ch(' '));
    app.on_key(key(KeyCode::Esc));
    app.go_to(&r.join("src"));
    settle(&mut app);
    type_text(&mut app, "main");
    app.on_key(ch(' '));
    app.on_key(key(KeyCode::Esc));
    app.collect();
    app.open_collection();
    let c = app.collection.clone().expect("opened");
    assert!(c.starts_with(d.path().join("side/collections")), "kept in the state folder");
    assert_eq!(app.cwd, c);
    assert!(app.selection.is_empty());
    let shown: Vec<PathBuf> = app.entries.iter().map(|e| e.path.clone()).collect();
    assert_eq!(shown.len(), 2);
    assert!(shown.contains(&r.join("alpha.txt")) && shown.contains(&r.join("src/main.rs")), "the real paths");
    // each row says where it is
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("/root/ ") && screen.contains("▾ src/"), "{screen}");
    // moved to a folder with the picker: the row leaves with the file
    let dest = r.join("sorted");
    std::fs::create_dir(&dest).unwrap();
    app.bookmarks.add(&dest);
    app.bookmarks.set_key(0, Some(4));
    type_text(&mut app, "alpha");
    app.on_key(ch('M'));
    app.on_key(ch('4'));
    settle(&mut app);
    assert!(dest.join("alpha.txt").exists());
    assert_eq!(app.cwd, c, "still in the collection");
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("src/main.rs")]);
    // trashed: the row stays, gone, until taken out (which leaves files alone)
    app.on_key(key(KeyCode::Esc));
    type_text(&mut app, "main");
    app.on_key(ch('D'));
    if matches!(app.mode, Mode::Confirm { .. }) {
        app.on_key(ch('y'));
    }
    settle(&mut app);
    assert!(!r.join("src/main.rs").exists());
    assert!(app.entries.iter().any(|e| e.path == r.join("src/main.rs") && e.broken), "shown as gone");
    app.uncollect();
    assert!(crate::collection::read(&c).unwrap().is_empty());
    // no new folder in a collection
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('N'));
    type_text(&mut app, "x");
    app.on_key(key(KeyCode::Enter));
    assert!(app.error.is_some() || app.message.is_some());
    assert!(!d.path().join("side/collections/x").exists());
}

#[test]
fn collections_are_in_the_jump_list_and_take_what_is_sent_to_them() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = d.path().join("side/collections");
    let c = crate::collection::the(&dir);
    crate::collection::write(&c, &[r.join("beta.rs")]).unwrap();
    // M on a file, Enter on the collection's row: added, the file stays
    type_text(&mut app, "alpha");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('M'));
    let rows = app.jump_rows();
    let at = rows.iter().position(|row| row.kind == JumpKind::Collection && row.path == c).expect("listed");
    assert_eq!(rows[at].label, "Collection (1 path)");
    if let Mode::History(h) = &mut app.mode {
        h.cursor = at;
    }
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(r.join("alpha.txt").exists());
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("beta.rs"), r.join("alpha.txt")]);
    // ` and Enter on it: opened
    backtick(&mut app);
    let at = app.jump_rows().iter().position(|row| row.path == c).unwrap();
    if let Mode::History(h) = &mut app.mode {
        h.cursor = at;
    }
    app.history_follow();
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.collection.as_ref(), Some(&c));
    // ← goes back to the folder it was opened from
    app.go_up();
    assert_eq!(app.cwd, r);
    assert!(app.collection.is_none());
}

#[test]
fn the_collection_is_added_to_and_lasts_until_dropped() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // a command's paths: added (only those that exist); where you are stays
    app.cmd.show_text("find_duplicates", &r, vec!["1 groups".into(), String::new(), "4 × 2".into(), format!("  {}", r.join("alpha.txt").display()), "  ./beta.rs".into(), "  nothing-here.txt".into()]);
    app.collect();
    assert_eq!(app.cwd, r, "not opened");
    let c = crate::collection::the(&d.path().join("side/collections"));
    assert_eq!(crate::collection::name(&c), crate::collection::THE);
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("alpha.txt"), r.join("beta.rs")], "only paths that exist");
    // collected again: added to it, what it had stays (once)
    app.cmd.run = None;
    app.selection.insert(r.join("beta.rs"));
    app.selection.insert(r.join("src/main.rs"));
    app.collect_add();
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("alpha.txt"), r.join("beta.rs"), r.join("src/main.rs")]);
    assert!(app.selection.is_empty());
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("Added 1") && m.0.contains("1 were in it")), "{:?}", app.message);
    // in the jump list: one row, with how many it holds
    backtick(&mut app);
    let rows = app.jump_rows();
    assert_eq!(rows.iter().filter(|r| r.kind == JumpKind::Collection).count(), 1);
    assert!(rows.iter().find(|r| r.kind != JumpKind::Here).is_some_and(|row| row.kind == JumpKind::Collection && row.label.contains("3 paths")));
    let text = screen(&mut app);
    assert!(text.contains("≡ Collection (3 paths)"), "{text}");
    // under the bookmarks' heading, a line between it and them
    app.bookmarks.add_numbered(&r.join("src"));
    let text: Vec<String> = screen(&mut app).chars().collect::<Vec<_>>().chunks(180).map(|l| l.iter().take(50).collect()).collect();
    let at = text.iter().position(|l| l.contains("≡ Collection")).unwrap();
    assert!(text[at - 3].contains("bookmarks ─") && text[at - 2].contains("1 ") && text[at - 2].contains("src/") && text[at - 1].trim().is_empty(), "{text:#?}");
    app.bookmarks.remove(0);
    assert!(!screen_text(&mut app).contains(".collection"), "no storage path on its row");
    app.on_key(key(KeyCode::Esc));
    // :collection opens it: each row its folder, then its name, as the search shows them
    app.open_collection();
    settle(&mut app);
    assert_eq!(app.cwd, c);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("root/ ") && screen.contains("▾ src/") && screen.contains("▾ ./"), "{screen}");
    assert!(!screen.contains("(in "), "{screen}");
    // its title: a flat tab, not where its file is kept
    assert!(screen.contains("≡ Collection") && !screen.contains("collection.collection"), "{screen}");
    // the command panel suggests its commands here
    let ctx = app.context();
    let here: Vec<&str> = crate::keymap::ACTIONS.iter().filter(|a| a.fits(&ctx)).map(|a| a.name).collect();
    assert!(here.contains(&"uncollect") && here.contains(&"drop_collection"), "{here:?}");
    assert!(screen_text(&mut app).contains("X uncollect"), "the footer says so");
    // X takes the focused row out (the file stays)
    app.cursor = 1;
    let first = app.focused().unwrap().path.clone();
    app.on_key(ch('X'));
    assert_eq!(crate::collection::count(&c), 2);
    assert!(first.exists());
    crate::collection::add(&c, std::slice::from_ref(&first)).unwrap();
    app.reload();
    settle(&mut app);
    // ← back: it stays
    app.go_up();
    settle(&mut app);
    assert_eq!(app.cwd, r);
    assert_eq!(crate::collection::count(&c), 3);
    // dropped, from inside it: asks, the file to the trash, back out; U brings it back
    app.open_collection();
    settle(&mut app);
    app.drop_collection();
    assert!(matches!(&app.mode, Mode::Confirm { question, .. } if question.contains("3 paths")));
    app.on_key(ch('y'));
    settle(&mut app);
    assert!(!c.exists());
    assert_eq!(app.cwd, r, "back where it was opened");
    assert!(r.join("alpha.txt").exists(), "the files stay");
    app.on_key(ch('U'));
    settle(&mut app);
    assert_eq!(crate::collection::count(&c), 3);
}

#[test]
fn the_command_panel_scrolls_early_and_with_the_wheel() {
    let (_d, mut app) = fixture();
    app.open_help();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    let draw = |term: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content.chunks(140).map(|r| r.iter().map(|c| c.symbol()).collect::<String>()).collect::<Vec<String>>()
    };
    let screen = draw(&mut term, &mut app);
    if std::env::var("SHOW").is_ok() {
        eprintln!("{}", screen.join("\n"));
    }
    assert!(screen.iter().any(|l| l.contains("┃")), "a scrollbar");
    // ↓ to near the bottom: scrolled while the chosen row is still 3 rows above the edge
    let list = app.hits.preview;
    for _ in 0..40 {
        app.on_key(key(KeyCode::Down));
        draw(&mut term, &mut app);
        let at = screen_row_of_chosen(&draw(&mut term, &mut app));
        assert!(at.is_none_or(|y| y + 3 < (list.y + list.height) as usize), "the chosen row keeps away from the bottom");
    }
    assert!(app.cmd.list_scroll > 0);
    // the wheel: scrolled back up, the chosen row moved along
    let (pick, scroll) = (app.cmd.pick, app.cmd.list_scroll);
    let wheel = |kind| MouseEvent { kind, column: list.x + 2, row: list.y + 2, modifiers: KeyModifiers::NONE };
    app.on_mouse(wheel(MouseEventKind::ScrollUp));
    assert_eq!(app.cmd.list_scroll, scroll - 3);
    for _ in 0..20 {
        app.on_mouse(wheel(MouseEventKind::ScrollUp));
        draw(&mut term, &mut app);
    }
    assert_eq!(app.cmd.list_scroll, 0);
    assert!(app.cmd.pick < pick);
    assert!(app.cmd.listing, "still choosing");
    // ↑ at the top stays in the list
    for _ in 0..60 {
        app.on_key(key(KeyCode::Up));
    }
    assert!(app.cmd.listing && app.cmd.pick == 0);
}

fn screen_row_of_chosen(screen: &[String]) -> Option<usize> {
    screen.iter().position(|l| l.contains("▌:") || l.contains("→ read"))
}

#[test]
fn wrapped_text_scrolls_by_the_rows_shown() {
    let (d, mut app) = fixture();
    // a long paragraph (many rows when wrapped) between short lines
    let long = (0..120).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" ");
    std::fs::write(root(&d).join("notes.md"), format!("# Title\n\nfirst\n\n{long}\n\nlast\n")).unwrap();
    app.reload();
    app.wrap = true;
    type_text(&mut app, "notes");
    app.on_key(key(KeyCode::Esc));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 14)).unwrap();
    for _ in 0..200 {
        app.ask_preview();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        if app.hits.preview_lines > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let r = app.hits.preview;
    let path = root(&d).join("notes.md");
    let mut step = |app: &mut App, by: isize| -> Vec<String> {
        app.scroll_preview_by(by);
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        (r.y..r.y + r.height).map(|y| (r.x..r.x + r.width).map(|x| term.backend().buffer()[(x, y)].symbol().to_string()).collect::<String>()).collect()
    };
    // one step at a time: every row moves up by exactly one, also inside the paragraph
    let mut before = step(&mut app, 0);
    let mut inside = false;
    for _ in 0..10 {
        let after = step(&mut app, 1);
        assert_eq!(after[..after.len() - 1], before[1..], "scrolled by one row");
        inside |= app.preview_sub(&path) > 0;
        before = after;
    }
    assert!(inside, "stopped inside the paragraph's rows");
    // to the end and past it: the last line stays at the bottom
    let mut end = Vec::new();
    for _ in 0..50 {
        end = step(&mut app, 3);
    }
    assert!(end.last().is_some_and(|l| l.contains("last")), "{end:?}");
    // and back to the top
    let mut top = Vec::new();
    for _ in 0..60 {
        top = step(&mut app, -3);
    }
    assert!(top[0].contains("Title"), "{top:?}");
}

#[test]
fn question_mark_opens_help_where_it_means_nothing_typed() {
    let (_d, mut app) = fixture();
    // the jump list's filter: help, and Esc gives the list back with the filter
    backtick(&mut app);
    type_text(&mut app, "sr");
    app.on_key(ch('?'));
    assert!(matches!(app.mode, Mode::Command) && app.mode_help.is_some_and(|m| m.title == "jump list"));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(&app.mode, Mode::History(h) if h.filter == "sr"));
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    // a search pattern: typed (a glob's one character)
    app.start_search();
    type_text(&mut app, "a?c");
    assert!(matches!(&app.mode, Mode::Search(s) if s.input.text() == "a?c"));
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    // a shell command: typed
    app.on_key(ch(':'));
    type_text(&mut app, "!echo ?");
    assert_eq!(app.cmd.input.text(), "!echo ?");
    // an empty command line: the list
    app.cmd.input.set("");
    app.on_key(ch('?'));
    assert!(app.cmd.listing && app.cmd.input.text().is_empty());
    app.on_key(key(KeyCode::Esc));
    // a new folder's name: help on Windows (no ? in names there), typed elsewhere
    app.on_key(ch('N'));
    app.on_key(ch('?'));
    assert_eq!(matches!(app.mode, Mode::Command), cfg!(windows));
}

#[test]
fn a_new_folder_path_makes_only_what_is_missing() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir(r.join("TestFolder")).unwrap();
    // "TestFolder/B": B in the folder that is there
    app.on_key(ch('N'));
    type_text(&mut app, "TestFolder/B");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(!app.message.as_ref().is_some_and(|m| m.1), "{:?}", app.message);
    assert!(r.join("TestFolder/B").is_dir());
    // "x/y/z": all three, and one undo takes them all (the folder that was there stays)
    app.on_key(ch('N'));
    type_text(&mut app, "x/y/z");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(r.join("x/y/z").is_dir());
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("x").exists(), "one undo removes what was made");
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("TestFolder/B").exists() && r.join("TestFolder").is_dir());
    // there already: said so, nothing made
    app.on_key(ch('N'));
    type_text(&mut app, "TestFolder");
    app.on_key(key(KeyCode::Enter));
    assert!(app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("exists")), "{:?}", app.message);
}

#[test]
fn copying_from_a_collection_goes_to_the_other_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dest = r.join("TestFolder");
    std::fs::create_dir(&dest).unwrap();
    let c = crate::collection::create(&d.path().join("side/collections"), "picked", &[r.join("alpha.txt"), r.join("src/main.rs")]).unwrap();
    app.go_to(&c);
    settle(&mut app);
    app.open_panel(&dest);
    app.active_left = true;
    // everything selected (from two folders) is in the collection shown: "here"
    app.select_all();
    assert_eq!(app.selection.len(), 2);
    assert!(app.selection_here() && !app.selection_elsewhere());
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(!screen.contains("Selection "), "no box repeating the rows: {screen}");
    assert!(!screen.contains("copy here"), "{screen}");
    // C: copied into the other list's folder, the collection unchanged
    app.on_key(ch('C'));
    // from two folders: asked; all into one
    assert!(matches!(app.mode, Mode::KeepFolders { .. }));
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(dest.join("alpha.txt").exists() && dest.join("main.rs").exists());
    assert_eq!(crate::collection::read(&c).unwrap().len(), 2);
}

#[test]
fn moving_out_of_a_collection_takes_the_rows_along() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dest = r.join("sorted");
    std::fs::create_dir(&dest).unwrap();
    let side = d.path().join("side/collections");
    let c = crate::collection::create(&side, "picked", &[r.join("alpha.txt"), r.join("src/main.rs")]).unwrap();
    let other = crate::collection::create(&side, "also", &[r.join("src/main.rs")]).unwrap();
    // M from the collection to the other list: the files move, their rows leave it
    app.go_to(&c);
    settle(&mut app);
    app.open_panel(&dest);
    app.active_left = true;
    app.select_all();
    app.on_key(ch('M'));
    // from two folders: asked; all into one
    assert!(matches!(app.mode, Mode::KeepFolders { .. }));
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(dest.join("alpha.txt").exists() && !r.join("alpha.txt").exists(), "moved, not copied");
    assert!(crate::collection::read(&c).unwrap().is_empty());
    assert!(app.entries.is_empty(), "the list shows it at once");
    assert_eq!(crate::collection::read(&other).unwrap(), [dest.join("main.rs")], "another collection keeps it, at its new path");
    // undo: the files back where they were, and their rows
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(r.join("alpha.txt").exists());
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("alpha.txt"), r.join("src/main.rs")]);
    assert_eq!(crate::collection::read(&other).unwrap(), [r.join("src/main.rs")]);
    // redo: out again
    app.on_key(ch('Y'));
    settle(&mut app);
    assert!(crate::collection::read(&c).unwrap().is_empty());
    app.on_key(ch('U'));
    settle(&mut app);
    // the collection in the other list, a file of it moved from a folder list: it follows
    app.go_to(&r);
    settle(&mut app);
    app.open_panel(&c);
    app.send(Request::Move { sources: vec![r.join("alpha.txt")], dest: dest.clone(), conflict: ops::Conflict::Skip, names: ops::Names::Refuse, under: None });
    settle(&mut app);
    assert_eq!(crate::collection::read(&c).unwrap()[0], dest.join("alpha.txt"));
    assert!(app.panel.as_ref().unwrap().entries.iter().any(|e| e.path == dest.join("alpha.txt") && !e.broken), "the other list shows it where it is now");
}

#[test]
fn leaving_a_collection_goes_back_where_it_was_opened() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let side = d.path().join("side/collections");
    let c = crate::collection::create(&side, "picked", &[r.join("alpha.txt"), r.join("src/main.rs")]).unwrap();
    app.go_to(&r.join("src"));
    settle(&mut app);
    app.go_to(&c);
    settle(&mut app);
    // ← : back to the folder it was opened from, not to where collections are kept
    app.go_up();
    settle(&mut app);
    assert_eq!(app.cwd, r.join("src"));
    // on the row that was focused, when it is in that folder
    app.go_to(&c);
    settle(&mut app);
    app.go_to(&r);
    settle(&mut app);
    app.go_to(&c);
    settle(&mut app);
    app.cursor = (0..app.view.len()).find(|&k| app.row(k).is_some_and(|e| e.name == "alpha.txt")).unwrap();
    app.go_up();
    settle(&mut app);
    assert_eq!(app.cwd, r);
    assert_eq!(app.focused().unwrap().name, "alpha.txt");
    // opened with nothing before it: the folder it is kept in
    app.collection_from = None;
    app.go_to(&c);
    settle(&mut app);
    app.collection_from = None;
    app.go_up();
    settle(&mut app);
    assert_eq!(app.cwd, side);
}

#[test]
fn zip_puts_files_and_folders_into_one_new_zip() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("src"));
    app.start_zip();
    // the name asked, from the folder they are in: the whole path, the name selected
    assert!(matches!(&app.mode, Mode::Input { kind: InputKind::Zip, input, .. } if input.text().ends_with("/root/root.zip") && input.selected.is_some()), "{:?}", app.message);
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    let zip = r.join("root.zip");
    assert!(zip.is_file(), "{:?}", app.message);
    assert!(r.join("alpha.txt").exists() && r.join("src/main.rs").exists(), "the originals stay");
    let mut z = ::zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
    let names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().unwrap().to_string()).collect();
    assert!(names.contains(&"alpha.txt".to_string()) && names.contains(&"src/main.rs".to_string()), "{names:?}");
    assert!(app.selection.is_empty());
    // undo: the zip to the trash
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!zip.exists());
    // with two lists: into the other one; a name typed without .zip gets it
    let dest = r.join("sorted");
    std::fs::create_dir(&dest).unwrap();
    app.open_panel(&dest);
    type_text(&mut app, "beta");
    app.start_zip();
    assert!(matches!(&app.mode, Mode::Input { input, target: Some(t), .. } if input.text().ends_with("/sorted/beta.zip") && *t == dest));
    // typing replaces the name; the folder stays
    for c in "code".chars() {
        app.on_key(ch(c));
    }
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(dest.join("code.zip").is_file(), "{:?}", app.message);
    // ctrl-t: the originals to the trash once the zip is checked; undo brings them back
    app.close_panel();
    settle(&mut app);
    app.cursor = app.view.iter().position(|&i| app.entries[i].name == "Cargo.toml").unwrap();
    let gamma = app.focused().unwrap().path.clone();
    app.start_zip();
    app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
    settle(&mut app);
    assert!(r.join("Cargo.zip").is_file() && !gamma.exists(), "{:?}", app.message);
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(gamma.exists() && !r.join("Cargo.zip").exists());
}

#[test]
fn a_folder_picked_in_the_jump_list_starts_at_its_top_row() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let on = |app: &App| app.focused().map(|e| e.name.clone()).unwrap_or_default();
    // in root, on beta.rs; then away
    app.cursor = app.view.iter().position(|&i| app.entries[i].name == "beta.rs").unwrap();
    app.go_to(&r.join("src"));
    settle(&mut app);
    // back by a typed path in the jump list: the top row, not beta.rs
    backtick(&mut app);
    type_text(&mut app, "..");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(app.cwd, r);
    assert_eq!(app.cursor, 0, "on {}", on(&app));
    // Esc in the jump list: back on the row you were on
    app.cursor = app.view.iter().position(|&i| app.entries[i].name == "beta.rs").unwrap();
    backtick(&mut app);
    app.on_key(key(KeyCode::Down));
    settle(&mut app);
    app.on_key(key(KeyCode::Esc));
    settle(&mut app);
    assert_eq!(app.cwd, r);
    assert_eq!(on(&app), "beta.rs");
    // Shift+digit: where you were, on the row you were on
    let i = app.bookmarks.add(&r);
    app.bookmarks.set_key(i, Some(1));
    app.go_to(&r.join("src"));
    settle(&mut app);
    app.on_key(ch('!'));
    settle(&mut app);
    assert_eq!(app.cwd, r);
    assert_eq!(on(&app), "beta.rs");
}

#[test]
fn colon_in_the_search_opens_the_commands_and_collect_takes_its_hits() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.start_search();
    type_text(&mut app, "*.rs");
    wait_search(&mut app);
    // : is not typed into the pattern: the command line, the search kept
    app.on_key(ch(':'));
    assert!(matches!(app.mode, Mode::Command));
    assert!(matches!(&app.mode_parked, Some((m, _)) if matches!(**m, Mode::Search(_))));
    // the search stays on screen (its hits, its filter), the commands beside it
    app.selection.insert(r.join("beta.rs"));
    let s = screen_text(&mut app);
    assert!(s.contains("Search below") && s.contains("*.rs") && s.contains("main.rs"), "{s}");
    assert!(s.contains("Commands") && !s.contains(" items "), "no selection box: {s}");
    assert!(s.contains("esc back to the search"), "{s}");
    app.selection.clear();
    // collect: the hits added, back in the search as it was
    type_text(&mut app, "collect");
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(&app.mode, Mode::Search(s) if s.input.text() == "*.rs"), "back in the search");
    let c = crate::collection::the(&d.path().join("side/collections"));
    let got = crate::collection::read(&c).unwrap();
    assert!(got.contains(&r.join("beta.rs")) && got.contains(&r.join("src/main.rs")), "{got:?}");
    // Esc from the command line also comes back to the search
    app.on_key(ch(':'));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(&app.mode, Mode::Search(s) if s.input.text() == "*.rs"));
    // in the text looked for inside files, : is typed
    app.on_key(key(KeyCode::Tab));
    type_text(&mut app, "a:b");
    assert!(matches!(&app.mode, Mode::Search(s) if s.grep.text() == "a:b"));
}

#[test]
fn an_external_drive_shows_its_name_in_the_path_line() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let disk = |label: &str, internal| crate::drives::Drive { root: r.join("src"), label: label.into(), fs: "exfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal };
    app.drives = vec![disk("D: ESD-USB", false)];
    app.go_to(&r.join("src"));
    settle(&mut app);
    let screen = screen_text(&mut app);
    assert!(screen.contains("D:ESD-USB/"), "{screen}");
    // a built-in disk: its letter alone
    app.drives = vec![disk("C: Windows", true)];
    let screen = screen_text(&mut app);
    assert!(screen.contains("C:/") && !screen.contains("C:Windows"), "{screen}");
}

#[test]
fn a_click_on_a_jump_row_goes_there() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.drives = vec![crate::drives::Drive { root: r.join("src"), label: "STICK".into(), fs: "vfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: false }];
    backtick(&mut app);
    screen_text(&mut app);
    let i = app.jump_rows().iter().position(|row| row.kind == JumpKind::Drive).unwrap();
    let at = app.hits.jump_rows.iter().find(|(_, k)| *k == i).expect("drawn").0;
    app.on_mouse(ratatui::crossterm::event::MouseEvent { kind: ratatui::crossterm::event::MouseEventKind::Down(ratatui::crossterm::event::MouseButton::Left), column: at.x + 2, row: at.y, modifiers: KeyModifiers::NONE });
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.cwd, r.join("src"));
}

#[test]
fn a_long_panel_name_is_shortened_in_the_footer() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let far = r.join("Keep_the-drive-with-holiday-videos");
    std::fs::create_dir(&far).unwrap();
    app.open_panel(&far);
    settle(&mut app);
    let screen = screen_text(&mut app);
    let footer = screen.lines().last().unwrap_or_default().to_string();
    assert!(!footer.contains("Keep_the-drive-with-holiday-videos") && footer.contains("move \u{f0054} Keep_th"), "{footer}");
}

#[test]
fn in_the_jump_list_capitals_dont_filter_q_quits_and_its_number_again_unsets_it() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.bookmarks.add(&r.join("src"));
    backtick(&mut app);
    // a capital: not into the filter
    app.on_key(ch('S'));
    assert!(matches!(&app.mode, Mode::History(h) if h.filter.is_empty()));
    // Shift+9 numbers the bookmark; again: the number goes, the bookmark stays
    jump_down_to(&mut app, JumpKind::Bookmark(0));
    let i = app.bookmarks.list.iter().position(|b| b.root == r.join("src")).unwrap();
    while !matches!(app.jump_focused().map(|r| r.kind), Some(JumpKind::Bookmark(j)) if j == i) {
        app.on_key(key(KeyCode::Down));
    }
    app.jump_set_key(9);
    assert_eq!(app.bookmarks.list[i].key, Some(9));
    app.jump_set_key(9);
    assert_eq!(app.bookmarks.list[i].key, None);
    assert!(app.bookmarks.list.iter().any(|b| b.root == r.join("src")));
    // Q quits
    app.on_key(ch('Q'));
    assert!(app.quit);
}

#[test]
fn an_external_drive_has_its_icon_in_the_number_column() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let i = app.bookmarks.add(&r.join("src"));
    app.bookmarks.set_key(i, Some(1));
    let disk = |label: &str, root: &str, internal| crate::drives::Drive { root: r.join(root), label: label.into(), fs: "exfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal };
    app.drives = vec![disk("C: Windows", "src", true), disk("D: ESD-USB", "out", false)];
    std::fs::create_dir_all(r.join("out")).unwrap();
    backtick(&mut app);
    let screen = screen_text(&mut app);
    let icon = crate::theme::icons().drive;
    if !icon.is_empty() {
        assert!(screen.contains(&format!("{icon} D: ESD-USB")), "{screen}");
        assert!(!screen.contains(&format!("{icon} C: Windows")), "a built-in disk: none");
    }
}

#[test]
fn the_collection_can_be_replaced_and_u_brings_the_old_list_back() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let c = crate::collection::the(&d.path().join("side/collections"));
    // empty: replacing is adding, no question
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("beta.rs"));
    app.collect();
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(crate::collection::count(&c), 2);
    // not empty: only the selection is in it then, and the message says what happened
    app.selection.insert(r.join("src/main.rs"));
    app.collect();
    settle(&mut app);
    let (said, ..) = app.message.clone().unwrap();
    assert!(said.contains("Collected 1") && said.contains("the 2 from before") && said.contains("U brings"), "{said}");
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("src/main.rs")]);
    assert!(r.join("alpha.txt").exists(), "the files stay");
    // U: the old list again
    app.on_key(ch('U'));
    settle(&mut app);
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("alpha.txt"), r.join("beta.rs")]);
}

#[test]
fn trashing_from_the_search_keeps_it_and_drops_the_rows() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.start_search();
    type_text(&mut app, "*.rs");
    wait_search(&mut app);
    let before = app.search().unwrap().hits.len();
    app.selection.insert(r.join("beta.rs"));
    app.selection.insert(r.join("src/main.rs"));
    app.on_key(ch('D'));
    // several in other folders: a question, the search on screen behind it
    assert!(matches!(app.mode, Mode::Confirm { .. }), "asks");
    assert!(screen_text(&mut app).contains("*.rs"), "the search stays on screen");
    // cancelled: back in the search, nothing gone
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Search(_)));
    assert_eq!(app.search().unwrap().hits.len(), before);
    // yes: back in the search, without those rows
    app.on_key(ch('D'));
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Search(_)));
    let s = app.search().unwrap();
    assert_eq!(s.hits.len(), before - 2);
    assert!(s.hits.iter().all(|&i| !s.paths[i].0.ends_with("beta.rs")));
    settle(&mut app);
    assert!(!r.join("beta.rs").exists());
}

#[test]
fn the_copies_of_the_focused_file_get_a_dot_in_both_panels() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for dir in ["left", "right/practice"] {
        std::fs::create_dir_all(r.join(dir)).unwrap();
    }
    std::fs::write(r.join("left/clip-001.mp4"), "same bytes 1").unwrap();
    std::fs::write(r.join("left/clip-002.mp4"), "other bytes!").unwrap();
    std::fs::write(r.join("right/2026-06-16.mp4"), "same bytes 1").unwrap();
    std::fs::write(r.join("right/practice/take.mp4"), "same bytes 1").unwrap();
    std::fs::write(r.join("right/other.mp4"), "other bytes!").unwrap();
    // the subfolder's file known from earlier (previewed once)
    app.go_to(&r.join("right/practice"));
    settle(&mut app);
    app.ask_preview();
    // (recorded: gone from before that, it wouldn't be)
    let t = Instant::now();
    while app.copies.as_ref().is_none_or(|(p, _)| *p != r.join("right/practice/take.mp4")) && t.elapsed() < Duration::from_secs(5) {
        app.tick();
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    app.go_to(&r.join("left"));
    settle(&mut app);
    app.open_panel(&r.join("right"));
    settle(&mut app);
    let me = r.join("left/clip-001.mp4");
    while app.focused().is_some_and(|e| e.path != me) {
        app.on_key(key(KeyCode::Down));
    }
    let t = Instant::now();
    while app.copies.as_ref().is_none_or(|(p, c)| *p != me || c.len() < 2) && t.elapsed() < Duration::from_secs(5) {
        app.tick();
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    // its copies, and the folder holding one; not the other files, nor itself
    for p in ["right/2026-06-16.mp4", "right/practice/take.mp4", "right/practice"] {
        assert!(app.twin(&r.join(p)), "{p}: {:?}", app.copies);
    }
    for p in ["left/clip-001.mp4", "left/clip-002.mp4", "right/other.mp4"] {
        assert!(!app.twin(&r.join(p)), "{p}");
    }
    let screen = screen_text(&mut app);
    assert!(screen.contains("•2026-06-16.mp4") && screen.contains(" other.mp4") && screen.contains(" clip-002.mp4"), "{screen}");
}

#[test]
fn select_missing_then_copy_keeps_the_copies_at_hand() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("phone")).unwrap();
    std::fs::create_dir_all(r.join("target/sorted")).unwrap();
    std::fs::write(r.join("phone/IMG_0001.jpg"), "new photo, nowhere else").unwrap();
    std::fs::write(r.join("phone/IMG_0002.jpg"), "already sorted").unwrap();
    std::fs::copy(r.join("phone/IMG_0002.jpg"), r.join("target/sorted/beach.jpg")).unwrap();
    std::fs::create_dir_all(r.join("target/inbox")).unwrap();
    app.go_to(&r.join("phone"));
    settle(&mut app);
    app.open_panel(&r.join("target"));
    settle(&mut app);
    app.select_missing(crate::missing::Want::Missing);
    let t = Instant::now();
    while app.selection.is_empty() && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert_eq!(app.selection.iter().collect::<Vec<_>>(), [&r.join("phone/IMG_0001.jpg")], "only what the target lacks");
    assert!(matches!(app.mode, Mode::Normal), "no question, no panel in the way");
    let c = crate::collection::the(&d.path().join("side/collections"));
    app.collect();
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("phone/IMG_0001.jpg")]);
    // copied from the collection into the target's inbox: the collection holds the copies
    app.close_panel();
    app.open_collection();
    settle(&mut app);
    app.send(Request::Copy { sources: vec![r.join("phone/IMG_0001.jpg")], dest: r.join("target/inbox"), conflict: Conflict::KeepBoth, names: ops::Names::Refuse, under: None });
    settle(&mut app);
    assert!(r.join("target/inbox/IMG_0001.jpg").exists() && r.join("phone/IMG_0001.jpg").exists());
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("target/inbox/IMG_0001.jpg")]);
    // undone: the copy goes, the collection holds the original again
    app.on_key(ch('U'));
    settle(&mut app);
    assert_eq!(crate::collection::read(&c).unwrap(), [r.join("phone/IMG_0001.jpg")]);
}

#[test]
fn also_in_leaves_out_copies_on_another_external_drive() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("stick/backup")).unwrap();
    std::fs::create_dir_all(r.join("sorted")).unwrap();
    app.drives = vec![crate::drives::Drive { root: r.join("stick"), label: "STICK".into(), fs: "exfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: false }];
    let me = r.join("alpha.txt");
    while app.focused().is_some_and(|e| e.path != me) {
        app.on_key(key(KeyCode::Down));
    }
    app.copies = Some((me.clone(), vec![r.join("sorted/alpha.txt"), r.join("stick/backup/alpha.txt")]));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("sorted/") && !screen.contains("stick/backup/"), "{screen}");
}

#[test]
fn a_folder_without_files_goes_without_a_question_unless_a_hidden_file_is_in_it() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("empty-tree/a/b")).unwrap();
    std::fs::create_dir_all(r.join("quiet/sub")).unwrap();
    std::fs::write(r.join("quiet/sub/.hidden"), "x").unwrap();
    app.reload();
    settle(&mut app);
    // only folders below: no question, straight to the trash
    type_text(&mut app, "empty-tree");
    app.on_key(key(KeyCode::Delete));
    assert!(!matches!(app.mode, Mode::Confirm { .. }), "nothing in it to lose");
    settle(&mut app);
    assert!(!r.join("empty-tree").exists());
    // a hidden file deep inside: asks
    app.on_key(key(KeyCode::Esc));
    type_text(&mut app, "quiet");
    app.on_key(key(KeyCode::Delete));
    assert!(matches!(app.mode, Mode::Confirm { .. }), "a hidden file counts");
}

#[test]
fn an_empty_compare_view_says_why_and_what_f_shows() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(b.join("archive")).unwrap();
    // nothing changed: one file moved into a folder, one only on the left
    std::fs::write(a.join("track-01.mp3"), "a track ".repeat(40)).unwrap();
    std::fs::copy(a.join("track-01.mp3"), b.join("archive/track-01.mp3")).unwrap();
    std::fs::write(a.join("notes.txt"), "missed").unwrap();
    app.compare_show = crate::app::Show::Changed;
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let t0 = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()) && t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    // the view stays as chosen; the empty list says why and what the others hold
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!((c.show, c.view.len()), (crate::app::Show::Changed, 0));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("No changed files.") && screen.contains("f switches the view: 1 new · 1 moved"), "{screen}");
    assert!(screen.contains("none listed") && !screen.contains("no differences"), "{screen}");
}

#[test]
fn the_selection_shows_in_the_other_list() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("picked.txt"), "x").unwrap();
    std::fs::write(a.join("other.txt"), "x").unwrap();
    app.selection.insert(a.join("picked.txt"));
    // selected on the left, the right list active: the narrow list still marks it
    app.go_to(&b);
    app.open_panel(&a);
    settle(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer().clone();
    let row_of = |name: &str| (0..buf.area.height).find(|&y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>().contains(name)).unwrap();
    let dot_in = |y: u16| (0..buf.area.width).any(|x| buf[(x, y)].symbol() == "•" && buf[(x, y)].fg == crate::theme::YELLOW);
    assert!(dot_in(row_of("picked.txt")), "a yellow dot before the selected one");
    assert!(!dot_in(row_of("other.txt")));
}

#[test]
fn compare_takes_the_selection() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    for p in [a.join("mp3/x.mp3"), a.join("films/y.mkv"), a.join("notes/z.txt"), b.join("_mp3/x.mp3"), b.join("other/w.txt")] {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "bytes").unwrap();
    }
    app.go_to(&a);
    app.open_panel(&b);
    // one folder on each side: those two compared, whatever their names
    app.selection.extend([a.join("mp3"), b.join("_mp3")]);
    app.start_compare();
    let Mode::Compare(c) = &app.mode else { panic!() };
    assert_eq!((c.left.clone(), c.right.clone(), c.only.clone()), (a.join("mp3"), b.join("_mp3"), [None, None]));
    app.mode = Mode::Normal;
    // several on one side: that side is only those, the other whole
    app.selection.clear();
    app.selection.extend([a.join("mp3"), a.join("films")]);
    app.start_compare();
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    assert_eq!((c.left.clone(), c.right.clone()), (a.clone(), b.clone()));
    let mut left = c.only[0].clone().unwrap();
    left.sort();
    assert_eq!((left, c.only[1].clone()), (vec!["films".to_string(), "mp3".to_string()], None));
    // said in the title; Ctrl+X swaps it with the sides
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("(2 selected)"), "{screen}");
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    c.swap();
    assert!(c.only[0].is_none() && c.only[1].is_some());
}

#[test]
fn compare_one_way_and_a_read_only_side() {
    use crate::compare::Dir;
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("only-left.txt"), "l").unwrap();
    std::fs::write(b.join("only-right.txt"), "r").unwrap();
    app.compare_show = crate::app::Show::ChangedNew;
    app.go_to(&a);
    app.open_panel(&b);
    app.start_compare();
    let t0 = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()) && t0.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let listed = |app: &App| -> Vec<String> {
        let Mode::Compare(c) = &app.mode else { panic!() };
        c.view.iter().map(|&i| c.outcome.as_ref().unwrap().rows[i].rel.clone()).collect()
    };
    // ] only what goes to the right, [ only what goes to the left; again: both
    app.on_key(ch(']'));
    assert_eq!(listed(&app), ["only-left.txt"]);
    app.on_key(ch('['));
    assert_eq!(listed(&app), ["only-right.txt"]);
    app.on_key(ch('['));
    assert_eq!(listed(&app).len(), 2);
    // the left side read-only: nothing proposed towards it, and < says why
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    c.read_only = [true, false];
    let right_only = c.outcome.as_ref().unwrap().rows.iter().find(|r| r.rel == "only-right.txt").unwrap().clone();
    assert_eq!(c.dir(&right_only), Dir::Skip);
    c.cursor = c.view.iter().position(|&i| c.outcome.as_ref().unwrap().rows[i].rel == "only-right.txt").unwrap();
    app.on_key(ch('<'));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("left side is read-only")));
    // an empty one-way list says what hides the rest
    app.on_key(ch('['));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 12)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Nothing goes to the left.") && screen.contains("[ shows both ways") && screen.contains("only ◀"), "{screen}");
}

#[cfg(unix)]
#[test]
fn names_the_drive_cant_hold_are_asked_about_and_can_be_collected() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("stick")).unwrap();
    let icon = r.join("src/Icon\r");
    std::fs::create_dir_all(r.join("src")).unwrap();
    std::fs::write(&icon, "icon").unwrap();
    let request = Request::Copy { sources: vec![r.join("src")], dest: r.join("stick"), conflict: ops::Conflict::Skip, names: ops::Names::Refuse, under: None };
    // refused by the worker (nothing copied): asked, the paths shown
    let failed = Some("stick (exfat) can't hold 1 name: src/Icon\\r".to_string());
    app.on_msg(Msg::Ops(ops::Event::Done { batch: ops::Batch::new("Copy 1 item"), error: failed, kind: DoneKind::Do, names: Some((request, vec![icon.clone()])) }));
    assert!(matches!(app.mode, Mode::Names { .. }));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("src/Icon\\r") && screen.contains("replace what it can't hold with _") && screen.contains("[ ] collect it"), "{screen}");
    // l: collected too; esc: nothing copied, the path in the collection
    app.on_key(ch('l'));
    assert!(matches!(app.mode, Mode::Names { collect: true, .. }));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    let c = crate::collection::the(&d.path().join("side/collections"));
    assert_eq!(crate::collection::read(&c).unwrap(), [icon]);
}

#[test]
fn inside_a_folder_being_copied_rows_are_marked_too() {
    let (d, mut app) = fixture();
    let v = root(&d).join("videos");
    for f in ["a/1.mov", "b/1.mov", "b/2.mov", "c.mov"] {
        std::fs::create_dir_all(v.join(f).parent().unwrap()).unwrap();
        std::fs::write(v.join(f), "x").unwrap();
    }
    let other = root(&d).join("other");
    std::fs::create_dir_all(&other).unwrap();
    // a copy of videos and other queued, now at videos/b/1.mov
    app.pending = 1;
    app.lane_main.push_back(Queued { touches: Some(vec![v.clone(), other.clone()]), ..Default::default() });
    app.busy_changed();
    let at = |within: &str| ops::Progress { label: "Copy 2 items".into(), done: 1, total: 10, current: "videos".into(), within: within.into(), ..Default::default() };
    app.on_msg(Msg::Ops(ops::Event::Progress(at("b/1.mov"))));
    // done before it, worked on along its way, waiting after it
    assert_eq!(app.busy(&v.join("a")), None);
    assert_eq!(app.busy(&v.join("a/1.mov")), None);
    assert_eq!(app.busy(&v.join("b")), Some(true));
    assert_eq!(app.busy(&v.join("b/1.mov")), Some(true));
    assert_eq!(app.busy(&v.join("b/2.mov")), Some(false));
    assert_eq!(app.busy(&v.join("c.mov")), Some(false));
    // the queued item not reached yet: everything in it waits; outside: nothing
    std::fs::write(other.join("x.txt"), "x").unwrap();
    assert_eq!(app.busy(&other.join("x.txt")), Some(false));
    assert_eq!(app.busy(&root(&d).join("src")), None);
    // shown inside the folder: the marks in the list
    app.go_to(&v.join("b"));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let row = screen_row(&term, "2.mov");
    assert!(row.trim_start().starts_with('·'), "in the gutter: {row}");
}

#[test]
fn copying_hits_from_several_folders_asks_to_keep_their_folders() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for f in ["reviews/a/rating.txt", "reviews/b/rating.txt"] {
        std::fs::create_dir_all(r.join(f).parent().unwrap()).unwrap();
        std::fs::write(r.join(f), f).unwrap();
    }
    let out = r.join("out");
    std::fs::create_dir(&out).unwrap();
    app.selection.insert(r.join("reviews/a/rating.txt"));
    app.selection.insert(r.join("reviews/b/rating.txt"));
    app.transfer_paths(app.selection.iter().cloned().collect(), out.clone(), false);
    assert!(matches!(app.mode, Mode::KeepFolders { .. }));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("2 files from 2 folders") && screen.contains("keep their folders") && screen.contains("out/reviews/"), "{screen}");
    // f: each in its folder, nothing clashing
    app.on_key(ch('f'));
    settle(&mut app);
    assert!(out.join("reviews/a/rating.txt").exists() && out.join("reviews/b/rating.txt").exists());
    // one undo: all of it
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!out.join("reviews").exists());
}

/// The screen's line showing `text`, from the frame on (the first one; empty: none).
fn screen_row(term: &ratatui::Terminal<ratatui::backend::TestBackend>, text: &str) -> String {
    let buf = term.backend().buffer();
    let w = buf.area.width as usize;
    let cells: Vec<&str> = buf.content().iter().map(|c| c.symbol()).collect();
    cells.chunks(w).map(|r| r.concat()).find(|l| l.contains(text)).map(|l| l.trim_start_matches(['│', '┃', ' ']).to_string()).unwrap_or_default()
}

#[test]
fn inverting_the_selection_swaps_the_rows_here_and_keeps_the_rest() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // the rows shown (hidden files aren't)
    let rows: Vec<PathBuf> = (0..app.view.len()).filter_map(|i| app.row(i).map(|e| e.path.clone())).collect();
    assert!(rows.len() >= 3);
    // one selected here, one in another folder
    let elsewhere = r.join("src/main.rs");
    app.selection.insert(rows[0].clone());
    app.selection.insert(elsewhere.clone());
    app.on_key(ch(':'));
    app.cmd.input.set("invert_selection");
    app.on_key(key(KeyCode::Enter));
    assert!(!app.selection.contains(&rows[0]));
    assert!(rows[1..].iter().all(|p| app.selection.contains(p)));
    assert!(app.selection.contains(&elsewhere), "other folders keep theirs");
    // again: back as it was
    app.on_key(ch(':'));
    app.cmd.input.set("invert_selection");
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.selection.len(), 2);
    assert!(app.selection.contains(&rows[0]));
}


#[test]
fn a_scrolled_list_ticks_where_the_selection_and_the_copies_are() {
    let (d, mut app) = fixture();
    let dir = root(&d).join("many");
    std::fs::create_dir(&dir).unwrap();
    for i in 0..80 {
        std::fs::write(dir.join(format!("file-{i:03}.txt")), "x").unwrap();
    }
    app.go_to(&dir);
    settle(&mut app);
    let far = dir.join("file-070.txt");
    let near = dir.join("file-001.txt");
    // the last row selected (out of sight); the focused file's copy near the end
    app.selection.insert(dir.join("file-079.txt"));
    app.copies = Some((app.focused().unwrap().path.clone(), vec![far.clone()]));
    app.has_copies.insert(app.focused().unwrap().path.clone());
    app.has_copies.insert(near.clone());
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let list = app.hits.list;
    let col = list.x + list.width - 1;
    let buf = term.backend().buffer();
    let ticks: Vec<(u16, String, ratatui::style::Color)> = (list.y..list.y + list.height)
        .filter_map(|y| {
            let c = &buf[(col, y)];
            c.symbol().chars().next().is_some_and(|ch| ('\u{2801}'..='\u{28ff}').contains(&ch)).then(|| (y - list.y, c.symbol().to_string(), c.fg))
        })
        .collect();
    let teal = ticks.iter().find(|t| t.2 == crate::theme::TEAL).expect("a teal tick for the copy");
    let yellow = ticks.iter().find(|t| t.2 == crate::theme::YELLOW).expect("a yellow tick for the selection");
    assert!(teal.0 > list.height / 2 && yellow.0 >= teal.0, "near the end, the selection last: {ticks:?}");
    // ≡: the focused row only
    let screen: String = buf.content().iter().map(|c| c.symbol()).collect();
    assert_eq!(screen.matches('≡').count(), 1, "{screen}");
    // a list that fits: no ticks
    app.go_to(&root(&d));
    settle(&mut app);
    app.selection.insert(root(&d).join("alpha.txt"));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let list = app.hits.list;
    let buf = term.backend().buffer();
    assert!((list.y..list.y + list.height).all(|y| !buf[(list.x + list.width - 1, y)].symbol().chars().any(|ch| ('\u{2801}'..='\u{28ff}').contains(&ch))));
}

#[cfg(unix)]
#[test]
fn zipping_toward_a_read_only_list_starts_here_and_says_why() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let ro = r.join("archive");
    std::fs::create_dir(&ro).unwrap();
    crate::drives::TEST_RO.with(|t| t.borrow_mut().push(ro.clone()));
    app.open_panel(&ro);
    app.cursor = app.view.iter().position(|&i| app.entries[i].name == "alpha.txt").unwrap();
    app.start_zip();
    // the folder shown instead, said in the title
    let Mode::Input { input, .. } = &app.mode else { panic!("{:?}", app.message) };
    assert!(input.text().ends_with("/root/alpha.zip"), "{}", input.text());
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("archive is read-only: here instead"), "{screen}");
    // its keys in its own frame (the list is narrow with two panels: what decides); the
    // rest in the footer, nothing twice
    let row = screen_row(&term, "ctrl-t trash originals");
    assert!(row.contains("enter keep originals") && row.contains("esc cancel") && !row.contains("tab complete"), "{row}");
    assert!(screen.matches("ctrl-t").count() == 1 && screen.contains("complete"), "{screen}");
    // the path edited toward it: said at once, and Enter refuses
    if let Mode::Input { input, .. } = &mut app.mode {
        input.set(&format!("{}/alpha.zip", ro.display()));
    }
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("read-only: Enter can't write here"), "{screen}");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(!ro.join("alpha.zip").exists() && app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("read-only")), "{:?}", app.message);
    // a path from here: ./sub/x (made folders aren't: it must exist)
    app.start_zip();
    if let Mode::Input { input, .. } = &mut app.mode {
        input.set("./src/a");
    }
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(r.join("src/a.zip").is_file(), "{:?}", app.message);
    crate::drives::TEST_RO.with(|t| t.borrow_mut().clear());
}

#[test]
fn a_narrow_prompt_keeps_the_keys_that_decide_and_the_footer_gets_the_rest() {
    let (_d, mut app) = fixture();
    app.cursor = app.view.iter().position(|&i| app.entries[i].name == "alpha.txt").unwrap();
    app.start_zip();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(52, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buf = term.backend().buffer();
    let rows: Vec<String> = buf.content().chunks(52).map(|r| r.iter().map(|c| c.symbol()).collect()).collect();
    let frame = rows.iter().find(|r| r.contains("ctrl-t")).expect("the keys in the frame").clone();
    assert!(frame.contains("enter keep") && frame.contains("ctrl-t trash") && frame.contains("esc cancel"), "{frame}");
    assert!(!frame.contains("tab complete"), "tab left out first: {frame}");
    let footer = rows.last().unwrap();
    assert!(footer.contains("tab") && !footer.contains("ctrl-t"), "what didn't fit, in the footer: {footer}");
}


#[test]
fn something_selected_inside_a_selected_folder_is_said_marked_and_asked_about() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let src = r.join("src");
    std::fs::write(src.join("lib.rs"), "x").unwrap();
    // the folder selected, then something inside it
    app.selection.insert(src.clone());
    app.go_to(&src);
    settle(&mut app);
    app.cursor = app.view.iter().position(|&i| app.entries[i].name == "main.rs").unwrap();
    app.toggle_select(app.cursor);
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("main.rs is inside src, which is selected too")), "{:?}", app.message);
    // the rest of the folder: a dot before the icon; the frame says where you are
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let row = screen_row(&term, "lib.rs");
    assert!(row.trim_start().starts_with('•'), "{row}");
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("inside selected src/"), "{screen}");
    // copy or move: refused, saying which and how
    app.transfer_paths(app.selection.iter().cloned().collect(), r.join("TestFolder"), false);
    assert!(app.message.as_ref().is_some_and(|m| m.1 && m.0.contains("both are selected")), "{:?}", app.message);
    // trash: asked, saying the whole folder goes; yes: it goes (and nothing fails on the
    // item that went with it)
    app.trash_targets(false);
    let Mode::Confirm { question, .. } = &app.mode else { panic!("asked") };
    assert!(question.contains("all of src goes"), "{question}");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(!src.exists(), "{:?}", app.message);
    assert!(app.message.as_ref().is_none_or(|m| !m.1), "{:?}", app.message);
}

#[test]
fn the_frame_says_how_much_the_selection_is() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("a.bin"), vec![0u8; 3000]).unwrap();
    std::fs::write(r.join("b.bin"), vec![0u8; 2000]).unwrap();
    app.reload();
    settle(&mut app);
    app.selection.insert(r.join("a.bin"));
    app.selection.insert(r.join("b.bin"));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let row = screen_row(&term, "2 selected");
    assert!(row.contains(&format!("2 selected · {}", crate::listing::human_size(5000))), "{row}");
}

#[test]
fn ctrl_arrows_send_folders_with_spaces_between_far_apart_places() {
    let (d, mut app) = fixture();
    let a = d.path().join("one drive").join("demo reviews (1999 - 2005)");
    let b = d.path().join("other drive").join("_backup Tom");
    std::fs::create_dir_all(a.join("inner folder")).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("z notes.txt"), "x").unwrap();
    app.go_to(&a);
    settle(&mut app);
    app.active_left = false;
    app.open_panel(&b);
    let ctrl = |c| KeyEvent::new(c, KeyModifiers::CONTROL);
    // active on the right, on a folder: Ctrl+← sends it left
    app.on_key(ctrl(KeyCode::Left));
    settle(&mut app);
    assert_eq!(app.panel.as_ref().unwrap().dir, a.join("inner folder"));
    // Ctrl+→: the left list's folder here
    app.open_panel(&b);
    app.on_key(ctrl(KeyCode::Right));
    settle(&mut app);
    assert_eq!(app.cwd, b);
    assert!(!app.active_left, "the right list stays active");
    // sent there, Tab, back: the other list's folder as it was
    app.go_to(&a);
    settle(&mut app);
    app.open_panel(&b);
    app.on_key(key(KeyCode::End));
    app.on_key(ctrl(KeyCode::Left));
    settle(&mut app);
    assert_eq!(app.panel.as_ref().unwrap().dir, a);
    app.on_key(key(KeyCode::Tab));
    app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
    settle(&mut app);
    assert_eq!(app.cwd, b, "back where it was");
    assert_eq!(app.panel.as_ref().unwrap().dir, a);
}

#[test]
fn a_drive_picked_in_the_jump_list_goes_back_where_you_were_on_it() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let drive = d.path().join("Backup");
    let deep = drive.join("texts").join("demo reviews");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("a.txt"), "a").unwrap();
    std::fs::write(deep.join("b.txt"), "b").unwrap();
    app.drives = vec![crate::drives::Drive { root: drive.clone(), label: "Backup".into(), fs: "exfat".into(), dev: String::new(), free: 1 << 30, total: 1 << 31, read_only: false, internal: false }];
    // somewhere deep on it, the cursor on b.txt; then away
    app.go_to(&deep);
    settle(&mut app);
    app.cursor = app.view.iter().position(|&i| app.entries[i].name == "b.txt").unwrap();
    app.go_to(&r);
    settle(&mut app);
    // the drive's row says where it goes, and goes there, on the row you were on
    backtick(&mut app);
    jump_down_to(&mut app, JumpKind::Drive);
    assert_eq!(app.jump_focused().unwrap().go, deep);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let row = screen_row(&term, "G free");
    assert!(row.contains("Backup") && row.contains("→ ") && row.contains("ews/"), "{row}");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(app.cwd, deep);
    assert_eq!(app.focused().unwrap().name, "b.txt");
    // picked again from on it: its root
    backtick(&mut app);
    jump_down_to(&mut app, JumpKind::Drive);
    assert_eq!(app.jump_focused().unwrap().go, drive);
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(app.cwd, drive);
}


#[test]
fn renaming_several_hides_the_other_list_until_done() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let out = d.path().join("elsewhere");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("only-over-there.txt"), "x").unwrap();
    app.open_panel(&out);
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("beta.rs"));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
    let screen = |term: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        // (past the layout's transition)
        for _ in 0..2 {
            term.draw(|f| crate::ui::draw(f, app)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(app.cfg.layout_transition().as_millis() as u64 + 20));
        }
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
    };
    assert!(screen(&mut term, &mut app).contains("only-over-there"));
    app.on_key(ch('R'));
    assert!(matches!(app.mode, Mode::MultiRename(_)));
    assert!(!screen(&mut term, &mut app).contains("only-over-there"), "the other list out of the way");
    app.on_key(key(KeyCode::Esc));
    assert!(screen(&mut term, &mut app).contains("only-over-there"), "and back after");
    assert!(app.panel.is_some());
}

#[test]
fn shift_moves_select_from_an_unselected_row_and_unselect_from_a_selected_one() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = r.join("many");
    std::fs::create_dir(&dir).unwrap();
    for i in 1..=40 {
        std::fs::write(dir.join(format!("f{i:02}.txt")), "x").unwrap();
    }
    app.go_to(&dir);
    settle(&mut app);
    app.hits.list.height = 10;
    let shift = |c| KeyEvent::new(c, KeyModifiers::SHIFT);
    // Shift+PageDown from the first: a page selected
    app.on_key(shift(KeyCode::PageDown));
    assert_eq!(app.cursor, 9);
    assert_eq!(app.selection.len(), 10);
    // Shift+End keeps going, from the same start
    app.on_key(shift(KeyCode::End));
    assert_eq!(app.selection.len(), 40);
    // a plain move ends it; Shift+↓ from a selected row unselects
    app.on_key(key(KeyCode::Home));
    app.on_key(shift(KeyCode::Down));
    app.on_key(shift(KeyCode::Down));
    assert_eq!(app.selection.len(), 37, "the first three unselected");
    assert!(!app.selection.contains(&dir.join("f03.txt")) && app.selection.contains(&dir.join("f04.txt")));
    // a new start (after a plain move) on an unselected row: Shift+PageUp selects again
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Up));
    app.on_key(shift(KeyCode::PageUp));
    assert_eq!(app.selection.len(), 40);
}

#[test]
fn a_name_left_out_of_a_rename_keeps_its_name_and_takes_no_number() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_key(ch('A'));
    app.selection.remove(&r.join("src"));
    app.on_key(ch('R'));
    app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, "file-$n");
    // Tab to the names (past "Start numbers at"), ↓ to beta.rs, Space: left out
    app.on_key(key(KeyCode::Tab));
    app.on_key(key(KeyCode::Tab));
    let Mode::MultiRename(dlg) = &app.mode else { panic!() };
    assert_eq!(dlg.field, crate::rename::LIST);
    app.on_key(key(KeyCode::Down));
    app.on_key(ch(' '));
    // typing there types nothing
    app.on_key(ch('x'));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert!(screen_row(&term, "beta.rs").contains("[ ]") && screen_row(&term, "beta.rs").contains("left out"), "{}", screen_row(&term, "beta.rs"));
    assert!(screen_row(&term, "alpha.txt").contains("[x]"));
    let Mode::MultiRename(dlg) = &app.mode else { panic!() };
    assert_eq!(dlg.start.text(), "1");
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert_eq!(screen.matches("Start numbers at").count(), 1, "each field once");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    // numbers count only those renamed: 1 and 2, no gap
    assert!(r.join("file-1.txt").exists(), "{:?}", app.message);
    assert!(r.join("beta.rs").exists());
    assert!(r.join("file-2.toml").exists());
}

#[test]
fn the_scrollbar_can_be_dragged() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = r.join("many");
    std::fs::create_dir(&dir).unwrap();
    for i in 1..=100 {
        std::fs::write(dir.join(format!("f{i:03}.txt")), "x").unwrap();
    }
    app.go_to(&dir);
    settle(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = *app.hits.scrollbars.iter().find(|b| b.scrolls == crate::app::Scrolls::List).expect("the list's bar");
    let mouse = |kind, y| MouseEvent { kind, column: b.at.x, row: y, modifiers: KeyModifiers::NONE };
    let max = 100 - b.view;
    // pressed at its bottom: the end; dragged to the middle, then the top: there
    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), b.at.bottom() - 1));
    assert_eq!(app.offset, max);
    app.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), b.at.y + b.at.height / 2));
    assert!(app.offset > max / 3 && app.offset < max * 2 / 3, "{}", app.offset);
    app.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 0));
    assert_eq!(app.offset, 0);
    app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), 0));
    assert!(app.dragging.is_none());
    // the cursor stayed; drawn, the list stays where it was dragged
    assert_eq!(app.cursor, 0);
    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), b.at.bottom() - 1));
    app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), b.at.bottom() - 1));
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert_eq!(app.offset, max);
    assert!(screen_row(&term, "f100.txt").contains("f100"));
}

#[test]
fn the_search_results_scrollbar_can_be_dragged() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = r.join("many");
    std::fs::create_dir(&dir).unwrap();
    for i in 1..=100 {
        std::fs::write(dir.join(format!("shot{i:03}.txt")), "x").unwrap();
    }
    app.on_key(ch('/'));
    type_text(&mut app, "shot");
    wait_search(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = *app.hits.scrollbars.iter().find(|b| b.scrolls == crate::app::Scrolls::Search).expect("the search's bar");
    let mouse = |kind, y| MouseEvent { kind, column: b.at.x, row: y, modifiers: KeyModifiers::NONE };
    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), b.at.bottom() - 1));
    app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), b.at.bottom() - 1));
    assert_eq!(app.search().unwrap().offset, b.total - b.view);
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert_eq!(app.search().unwrap().offset, b.total - b.view, "stays there when drawn");
    assert!(matches!(app.mode, Mode::Search(_)));
}

#[test]
fn a_list_whose_folder_is_gone_climbs_to_the_nearest_one_left() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let deep = d.path().join("drive").join("backup").join("fotos");
    std::fs::create_dir_all(deep.join("2002")).unwrap();
    app.open_panel(&deep.join("2002"));
    // the copy it showed is removed: two levels go
    std::fs::remove_dir_all(d.path().join("drive").join("backup")).unwrap();
    app.refresh_panel();
    assert_eq!(app.panel.as_ref().unwrap().dir, d.path().join("drive"));
    assert_eq!(app.panel.as_ref().unwrap().focus.as_deref(), Some("backup"), "on the row it came from");
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("is gone: the other list shows")), "{:?}", app.message);
    // Tab works (it never refuses), and lands there
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.cwd, d.path().join("drive"));
    assert_eq!(app.panel.as_ref().unwrap().dir, r);
    // the active list's folder gone: up as well
    std::fs::create_dir_all(d.path().join("drive/x/y")).unwrap();
    app.go_to(&d.path().join("drive/x/y"));
    settle(&mut app);
    std::fs::remove_dir_all(d.path().join("drive/x")).unwrap();
    app.reload();
    assert_eq!(app.cwd, d.path().join("drive"));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("is gone: up to")), "{:?}", app.message);
}

#[test]
fn a_copy_stopped_part_way_asks_whether_to_keep_what_it_copied() {
    let (d, mut app) = fixture();
    let part = d.path().join("stick").join("videos");
    std::fs::create_dir_all(&part).unwrap();
    std::fs::write(part.join("clip-001.mp4"), "x").unwrap();
    let ask = |app: &mut App| {
        app.mode = Mode::KeepOrTrash {
            question: "Stopped: 1 file copied so far".into(),
            keep: None,
            trash: crate::ops::Request::Trash { paths: vec![part.clone()] },
            answers: ["keep what's copied".into(), "move what's copied to the trash".into()],
        };
    };
    // Enter: kept, nothing sent
    ask(&mut app);
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Normal) && part.exists());
    // t: to the trash
    ask(&mut app);
    app.on_key(ch('t'));
    settle(&mut app);
    assert!(!part.exists());
}

#[test]
fn the_selection_can_be_grouped_into_a_new_folder() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for f in ["2016-11-13 Berlin (8883).JPG", "2016-11-13 Berlin (8886).JPG"] {
        std::fs::write(r.join(f), "x").unwrap();
    }
    app.reload();
    for f in ["2016-11-13 Berlin (8883).JPG", "2016-11-13 Berlin (8886).JPG"] {
        app.selection.insert(r.join(f));
    }
    app.on_key(ch('N'));
    // named as the names begin, all of it selected: typing replaces it
    let Mode::Input { kind: InputKind::GroupFolder, input, .. } = &app.mode else { panic!("not the group prompt") };
    assert_eq!(input.text(), "2016-11-13 Berlin");
    let screen = screen_text(&mut app);
    assert!(screen.contains("New folder for the 2 files selected"), "{screen}");
    app.on_key(key(KeyCode::End));
    type_text(&mut app, " Walk");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    let dir = r.join("2016-11-13 Berlin Walk");
    assert!(dir.join("2016-11-13 Berlin (8883).JPG").exists() && dir.join("2016-11-13 Berlin (8886).JPG").exists());
    assert!(!r.join("2016-11-13 Berlin (8883).JPG").exists());
    assert!(app.selection.is_empty());
    assert_eq!(app.focused().map(|e| e.path.clone()), Some(dir.clone()));
    // one undo: the files back, the folder gone
    app.on_key(KeyEvent::new(KeyCode::Char('U'), KeyModifiers::SHIFT));
    settle(&mut app);
    assert!(r.join("2016-11-13 Berlin (8883).JPG").exists() && !dir.exists());
    // no selection: N is a plain new folder
    app.on_key(ch('N'));
    assert!(matches!(app.mode, Mode::Input { kind: InputKind::NewFolder, .. }));
}

#[test]
fn a_group_folder_is_named_as_the_names_begin() {
    let s = |v: &[&str]| super::operations::shared_start(&v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
    assert_eq!(s(&["2016-11-13 Berlin (8883).JPG", "2016-11-13 Berlin (8886).JPG"]), "2016-11-13 Berlin");
    assert_eq!(s(&["holiday-001.jpg", "holiday-002.jpg"]), "holiday");
    assert_eq!(s(&["photo-001.jpg"]), "photo-001");
    assert_eq!(s(&["Berlin.jpg", "Bern.jpg"]), "", "a word cut in half goes");
    assert_eq!(s(&["notes.txt", "notes.md"]), "notes");
    assert_eq!(s(&["a.txt", "zebra.txt"]), "");
}

#[test]
fn the_strip_shows_the_pictures_around_the_one_being_read() {
    let (d, mut app) = fixture();
    let r = root(&d).join("pics");
    std::fs::create_dir_all(&r).unwrap();
    for i in 1..=5 {
        image::RgbImage::new(90, 60).save(r.join(format!("photo-00{i}.png"))).unwrap();
    }
    std::fs::write(r.join("notes.txt"), "text").unwrap();
    app.image_mode = ImageMode::Direct;
    app.picker = Some(ratatui_image::picker::Picker::halfblocks());
    app.go_to(&r);
    settle(&mut app);
    app.go_to_item(&r.join("photo-002.png"));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).unwrap();
    let mut draw = |app: &mut App| {
        app.ask_preview();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
    };
    draw(&mut app);
    assert!(!app.strip.active, "only in the wide preview");
    app.on_key(key(KeyCode::Right));
    let before = draw(&mut app);
    assert!(app.strip.active && app.strip.places.len() == 1 && before.contains('…'), "the highlight; cards (their names shortened) until the pictures are read");
    let t = Instant::now();
    let count = |app: &App| app.strip.places.iter().filter(|p| matches!(p.pic, crate::strip::Pic::Thumb(_))).count();
    // (the large picture comes from a worker of its own)
    while (count(&app) < 5 || app.image_slot.is_none()) && t.elapsed() < Duration::from_secs(10) {
        draw(&mut app);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(count(&app), 5);
    // the highlight, and the focused one's thumbnail on it; the large picture right of them
    use crate::strip::Pic;
    let thumbs: Vec<_> = app.strip.places.iter().filter_map(|p| if let Pic::Thumb(t) = &p.pic { Some((t.n, p.clone())) } else { None }).collect();
    let on = app.strip.places.iter().find(|p| matches!(p.pic, Pic::Active)).unwrap().clone();
    let me = app.focused().map(|e| (e.path.clone(), e.modified, on.w - 2 * crate::strip::INSET, None)).unwrap();
    let n = app.thumbs.get(&me).and_then(|x| x.0.as_ref()).map(|x| x.n).unwrap();
    let mine = thumbs.iter().find(|t| t.0 == n).unwrap().1.clone();
    assert!(on.w == on.h && mine.x >= on.x && mine.y > on.y && mine.y + mine.h < on.y + on.h, "a square, the picture inside");
    let (_, large) = app.image_slot.clone().expect("the large picture");
    assert!(large.x as u32 * app.picker.as_ref().unwrap().font_size().width as u32 > on.x + on.w);
    // Space selects and goes on, still reading
    app.on_key(ch(' '));
    assert!(app.reading && app.selection.contains(&r.join("photo-002.png")));
    assert_eq!(app.focused().unwrap().name, "photo-003.png");
    // a text: the whole width is the file's
    app.go_to_item(&r.join("notes.txt"));
    app.reading = true;
    draw(&mut app);
    assert!(!app.strip.active && app.strip.places.is_empty());
    // switched off
    app.go_to_item(&r.join("photo-002.png"));
    app.reading = true;
    app.cfg.picture_strip = false;
    draw(&mut app);
    assert!(!app.strip.active);
}

/// Five pictures (empty files will do), the second being read.
fn reading_pictures(cfg: Config) -> (tempfile::TempDir, App, PathBuf) {
    let (d, mut app) = fixture_with(cfg);
    let r = root(&d).join("pics");
    std::fs::create_dir_all(&r).unwrap();
    std::fs::create_dir_all(root(&d).join("sorted")).unwrap();
    for i in 1..=5 {
        std::fs::write(r.join(format!("photo-00{i}.jpg")), format!("{i}")).unwrap();
    }
    app.go_to(&r);
    settle(&mut app);
    app.go_to_item(&r.join("photo-002.jpg"));
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    (d, app, r)
}

fn shown(app: &App) -> &str {
    app.focused().map_or("", |e| &e.name)
}

#[test]
fn trashing_while_reading_goes_on_with_the_next() {
    let (_d, mut app, r) = reading_pictures(Config::default());
    app.on_key(ch('D'));
    settle(&mut app);
    app.reload();
    assert!(!r.join("photo-002.jpg").exists() && r.join("photo-003.jpg").exists());
    assert!(app.reading && shown(&app) == "photo-003.jpg", "{}", shown(&app));
    // gone up: on with the next one all the same
    for k in [KeyCode::Down, KeyCode::Down, KeyCode::Up, KeyCode::Up] {
        app.on_key(key(k));
    }
    app.on_key(key(KeyCode::Delete));
    settle(&mut app);
    app.reload();
    assert!(app.reading && shown(&app) == "photo-004.jpg", "{}", shown(&app));
    // undone, both, still reading
    for _ in 0..2 {
        app.on_key(ch('U'));
        settle(&mut app);
    }
    app.reload();
    assert!(app.reading && r.join("photo-002.jpg").exists() && r.join("photo-003.jpg").exists());
    // for good: asked, the picture staying; any other key: nothing happened
    let name = shown(&app).to_string();
    app.on_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
    app.tick();
    assert!(app.reading && matches!(app.mode, Mode::Confirm { .. }));
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && matches!(app.mode, Mode::Normal) && r.join(&name).exists());
    // all of them: nothing left to read
    app.on_key(ch('A'));
    assert!(!app.reading, "A ends reading");
    app.on_key(key(KeyCode::Right));
    app.on_key(ch('D'));
    if matches!(app.mode, Mode::Confirm { .. }) {
        app.on_key(ch('y'));
    }
    settle(&mut app);
    app.reload();
    app.tick();
    assert!(app.view.is_empty() && !app.reading);
}

#[test]
fn moving_while_reading_goes_on_with_the_next() {
    let (d, mut app, r) = reading_pictures(Config::default());
    let sorted = root(&d).join("sorted");
    app.bookmarks.add(&sorted);
    app.bookmarks.set_key(0, Some(3));
    // M and a bookmark's number: moved, the next one shows
    app.on_key(ch('M'));
    app.tick();
    assert!(matches!(app.mode, Mode::History(_)) && !app.reading, "the list shows where it would go");
    app.on_key(ch('3'));
    settle(&mut app);
    app.reload();
    assert!(sorted.join("photo-002.jpg").exists() && !r.join("photo-002.jpg").exists());
    assert!(app.reading && shown(&app) == "photo-003.jpg");
    // looked around in the picker, then cancelled: back on the same one
    app.on_key(ch('M'));
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && app.cwd == r && shown(&app) == "photo-003.jpg" && r.join("photo-003.jpg").exists());
    // a name taken there: asked first, then on
    std::fs::write(sorted.join("photo-003.jpg"), "another").unwrap();
    app.on_key(ch('M'));
    app.on_key(ch('3'));
    app.tick();
    assert!(matches!(app.mode, Mode::Conflict { .. }) && !app.reading);
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && r.join("photo-003.jpg").exists());
    // two panels: straight into the other one, still reading
    app.reading = false;
    app.open_panel(&sorted);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Right));
    assert!(app.reading && shown(&app) == "photo-004.jpg");
    app.on_key(ch('M'));
    settle(&mut app);
    app.reload();
    assert!(app.reading && sorted.join("photo-004.jpg").exists() && shown(&app) == "photo-005.jpg");
}

#[test]
fn trashing_a_hit_while_reading_it_stays_in_the_search() {
    let (_d, mut app, r) = reading_pictures(Config::default());
    app.on_key(key(KeyCode::Left));
    app.on_key(ch('/'));
    type_text(&mut app, "photo");
    wait_search(&mut app);
    let hit = |app: &App| if let Mode::Search(s) = &app.mode { s.focused() } else { None };
    let first = hit(&app).unwrap();
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    app.on_key(ch('D'));
    settle(&mut app);
    assert!(app.reading && matches!(app.mode, Mode::Search(_)) && !first.exists());
    assert!(hit(&app).is_some_and(|p| p != first && p.starts_with(&r)));
}

#[test]
fn the_keyboard_guard_holds_while_reading_too() {
    let (_d, mut app, r) = reading_pictures(Config { keyboard_guard_ms: 500, ..Config::default() });
    app.on_key(ch('D'));
    app.on_key(ch('M'));
    assert!(matches!(app.mode, Mode::Normal) && app.reading && app.message.as_ref().is_some_and(|m| m.0.contains("keyboard_guard_ms")));
    settle(&mut app);
    assert!(!r.join("photo-002.jpg").exists());
}

#[test]
fn the_filters_are_ticked_with_the_keys() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("photo-001.jpg"), "1").unwrap();
    app.on_key(ch('/'));
    wait_search(&mut app);
    fn search(app: &App) -> &crate::search::Search {
        app.search().expect("searching")
    }
    let all = search(&app).hits.len();
    // name → inside files → filters → name; back the other way
    app.on_key(key(KeyCode::Tab));
    assert!(search(&app).in_grep);
    app.on_key(key(KeyCode::Tab));
    assert!(search(&app).in_filters && !search(&app).in_grep);
    app.on_key(key(KeyCode::Tab));
    assert!(!search(&app).in_filters && !search(&app).in_grep);
    app.on_key(key(KeyCode::BackTab));
    assert!(search(&app).in_filters);
    // down to .jpg, ticked: only that; a second one: both
    let jpg = Facet::Ext("jpg".into());
    while search(&app).filter_at.as_ref() != Some(&jpg) {
        let before = search(&app).filter_at.clone();
        app.on_key(key(KeyCode::Down));
        assert_ne!(search(&app).filter_at, before, "no .jpg row");
    }
    app.on_key(ch(' '));
    assert_eq!(search(&app).focused(), Some(r.join("photo-001.jpg")));
    assert_eq!((search(&app).hits.len(), search(&app).filter_at.clone()), (1, Some(jpg)));
    assert!(app.selection.is_empty(), "space ticks here, it doesn't select");
    app.on_key(key(KeyCode::Up));
    app.on_key(ch(' '));
    assert!(search(&app).ticked.exts.len() == 2 && search(&app).hits.len() > 1);
    // the commands of the hits do nothing here
    app.on_key(ch('D'));
    app.on_key(key(KeyCode::Delete));
    settle(&mut app);
    assert!(r.join("photo-001.jpg").exists() && search(&app).in_filters && search(&app).input.text().is_empty());
    // drawn with boxes, the cursor always in view, also in a low window
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 14)).unwrap();
    for _ in 0..40 {
        app.on_key(key(KeyCode::Down));
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let at = search(&app).filter_at.clone().unwrap();
        assert!(app.hits.facets.iter().any(|(_, f)| *f == at), "{at:?} out of view");
    }
    assert!(matches!(search(&app).filter_at, Some(Facet::Date(_))));
    // backspace: all off; esc: back to the name, the search stays
    app.on_key(key(KeyCode::Backspace));
    assert!(search(&app).ticked.is_empty() && search(&app).hits.len() == all);
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Search(_)) && !search(&app).in_filters);
    // the command goes to them, from the search and from the list
    app.on_key(ch(':'));
    type_text(&mut app, "search_filters");
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(&app.mode, Mode::Search(s) if s.in_filters && s.hits.len() == all));
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    app.on_key(ch(':'));
    type_text(&mut app, "search_filters");
    app.on_key(key(KeyCode::Enter));
    wait_search(&mut app);
    app.on_key(key(KeyCode::Down));
    assert!(matches!(&app.mode, Mode::Search(s) if s.in_filters && s.filter_at.is_some()));
}

#[test]
fn click_a_year_in_a_folder_preview_searches_it() {
    let (d, _) = fixture();
    let r = root(&d);
    // (noon on day 200 of 2022, 2023 and 2024)
    for (k, name) in ["a.txt", "b.txt", "c.txt"].iter().enumerate() {
        let p = r.join("src").join(name);
        std::fs::write(&p, "x").unwrap();
        let secs = 1_640_995_200 + (k as u64 * 365 + 200) * 86_400 + 43_200;
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
    }
    // (started only now: dating a file doesn't change its folder, a count begun before stays)
    let mut app = App::new(Config { show_hidden: false, ..Config::default() }, r.clone(), test_env(d.path()));
    app.go_to_item(&r.join("src"));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
    let year = Facet::Date(crate::search::When::Year(2023));
    let t = Instant::now();
    let rect = loop {
        app.tick();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        if let Some((r, _)) = app.hits.preview_facets.iter().find(|(_, f)| *f == year) {
            break *r;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "no dates in the folder preview");
        std::thread::sleep(Duration::from_millis(10));
    };
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: rect.x + 1, row: rect.y, modifiers: KeyModifiers::NONE });
    wait_search(&mut app);
    let Mode::Search(s) = &app.mode else { panic!("searching") };
    assert_eq!((s.hits.len(), s.focused()), (1, Some(r.join("src/b.txt"))));
}

#[test]
fn photos_and_videos_are_read_once_the_filters_are_open() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("clip-001.mp4"), crate::media::tests::clip(5, 640, 360, false)).unwrap();
    std::fs::write(r.join("clip-002.mp4"), crate::media::tests::clip(700, 3840, 2160, false)).unwrap();
    image::RgbImage::new(30, 20).save(r.join("photo-001.png")).unwrap();
    app.on_key(ch('/'));
    wait_search(&mut app);
    let s = app.search().unwrap();
    assert!(!s.media_on && s.has_media(), "nothing read for a search by name");
    app.on_key(key(KeyCode::BackTab));
    let wait = |app: &mut App| {
        let t = Instant::now();
        loop {
            app.tick();
            while let Ok(m) = app.rx.try_recv() {
                app.on_msg(m);
            }
            let s = app.search().unwrap();
            // (a ticked row shows before anything is read: a hit, too)
            if s.media_left == 0 && !s.hits.is_empty() && s.filter_rows().iter().any(|f| matches!(f, Facet::Media(..))) {
                return;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "not read");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait(&mut app);
    // short: down to its row, ticked
    use crate::search::Group;
    let short = Facet::Media(Group::Length, 1);
    for _ in 0..60 {
        if app.search().unwrap().filter_at.as_ref() == Some(&short) {
            break;
        }
        app.on_key(key(KeyCode::Down));
    }
    app.on_key(ch(' '));
    let s = app.search().unwrap();
    assert_eq!((s.hits.len(), s.focused()), (1, Some(r.join("clip-001.mp4"))));
    // drawn: the group and its rows
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 60)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert!(app.hits.facets.iter().any(|(_, f)| *f == Facet::Media(Group::Resolution, 1)));
    // hidden files shown: listed again, the ticks and the reading kept
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('H'));
    wait_search_done(&mut app);
    wait(&mut app);
    assert_eq!(app.search().unwrap().focused(), Some(r.join("clip-001.mp4")));
}

/// Until the search has listed everything (it may have no hits).
fn wait_search_done(app: &mut App) {
    let t = Instant::now();
    while !app.search().is_some_and(|s| s.done) && t.elapsed() < Duration::from_secs(5) {
        app.tick();
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(10)) {
            app.on_msg(m);
        }
    }
}

#[test]
fn page_keys_go_through_the_pictures_being_read() {
    let (_d, mut app, _) = reading_pictures(Config::default());
    app.hits.list.height = 3;
    app.on_key(key(KeyCode::PageDown));
    assert!(app.reading && shown(&app) == "photo-004.jpg", "a page is two files here: {}", shown(&app));
    app.on_key(key(KeyCode::PageUp));
    assert_eq!(shown(&app), "photo-002.jpg");
    app.on_key(key(KeyCode::End));
    assert_eq!(shown(&app), "photo-005.jpg");
    app.on_key(key(KeyCode::Home));
    assert!(app.reading && shown(&app) == "photo-001.jpg");
}

#[test]
fn page_keys_go_through_videos_and_shift_arrows_seek() {
    let (_d, mut app, r) = reading_pictures(Config::default());
    for i in 1..=5 {
        std::fs::rename(r.join(format!("photo-00{i}.jpg")), r.join(format!("clip-00{i}.mov"))).unwrap();
    }
    app.reload();
    settle(&mut app);
    app.go_to_item(&r.join("clip-002.mov"));
    app.reading = true;
    app.hits.list.height = 3;
    let path = r.join("clip-002.mov");
    app.preview = Some(std::sync::Arc::new(crate::preview::Preview { json: None, path: path.clone(), encoded: None, modified: None, facts: vec![], body: crate::preview::Body::None, stats: None, page: 0, pages: Some(9), line_map: None, seconds: None, hex: None, items: Vec::new() }));
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    let at = app.preview_offset(&path);
    assert!(at > 0 && shown(&app) == "clip-002.mov");
    app.on_key(key(KeyCode::PageDown));
    assert!(app.reading && shown(&app) == "clip-004.mov", "{}", shown(&app));
    app.on_key(key(KeyCode::PageUp));
    assert!(app.reading && shown(&app) == "clip-002.mov");
    // its own start and end
    app.on_key(key(KeyCode::End));
    assert!(app.reading && shown(&app) == "clip-002.mov");
}

#[test]
fn home_and_end_go_all_the_way_in_a_file_with_pages() {
    let (_d, mut app, _) = reading_pictures(Config::default());
    let path = app.preview_entry().unwrap().path;
    app.preview = Some(std::sync::Arc::new(crate::preview::Preview { json: None, path: path.clone(), encoded: None, modified: None, facts: vec![], body: crate::preview::Body::None, stats: None, page: 0, pages: Some(9), line_map: None, seconds: None, hex: None, items: Vec::new() }));
    for (code, at) in [(KeyCode::PageDown, 1), (KeyCode::End, 8), (KeyCode::PageUp, 7), (KeyCode::Home, 0)] {
        app.on_key(key(code));
        assert_eq!(app.preview_offset(&path), at, "{code:?}");
    }
}

#[test]
fn a_new_folder_for_the_selection_while_reading() {
    let (_d, mut app, r) = reading_pictures(Config::default());
    // 2 and 3 selected, on to 4: grouped, still on 4
    app.on_key(ch(' '));
    app.on_key(ch(' '));
    app.on_key(ch('N'));
    app.tick();
    assert!(app.reading && matches!(app.mode, Mode::Input { kind: InputKind::GroupFolder, .. }), "named while the picture stays");
    assert!(screen_text(&mut app).contains("New folder for the 2 files selected"));
    // (narrow: the list has no room of its own beside the picture)
    for w in [50, 70, 90, 99, 120, 200] {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let text: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains("New folder for"), "{w} columns");
    }
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && app.selection.len() == 2 && shown(&app) == "photo-004.jpg", "cancelled");
    app.on_key(ch('N'));
    type_text(&mut app, "best");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    app.reload();
    assert!(r.join("best/photo-002.jpg").exists() && r.join("best/photo-003.jpg").exists());
    assert!(app.reading && app.selection.is_empty() && shown(&app) == "photo-004.jpg", "{}", shown(&app));
    // the one shown is selected itself: on with the next
    app.selection.insert(r.join("photo-004.jpg"));
    app.on_key(key(KeyCode::F(7)));
    type_text(&mut app, "best");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    app.reload();
    assert!(app.reading && r.join("best/photo-004.jpg").exists() && shown(&app) == "photo-005.jpg");
    // nothing selected: an empty folder, the picture stays
    app.on_key(ch('N'));
    type_text(&mut app, "later");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(app.reading && r.join("later").is_dir() && shown(&app) == "photo-005.jpg");
    // the last ones: nothing left to read, back in the list on the folder
    app.selection.extend([r.join("photo-001.jpg"), r.join("photo-005.jpg")]);
    app.on_key(ch('N'));
    type_text(&mut app, "rest");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(!app.reading && shown(&app) == "rest" && r.join("rest/photo-005.jpg").exists());
}

#[test]
fn only_what_the_other_filters_leave_is_read() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for (name, secs) in [("clip-001.mov", 5), ("clip-002.mov", 700), ("clip-003.mp4", 6), ("clip-004.mp4", 800)] {
        std::fs::write(r.join(name), crate::media::tests::clip(secs, 640, 360, false)).unwrap();
    }
    app.on_key(ch('/'));
    wait_search_done(&mut app);
    let read = |app: &mut App, want: usize| {
        let t = Instant::now();
        while app.search().unwrap().media_left > 0 || app.search().unwrap().hits.len() != want {
            app.tick();
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(5)) {
                app.on_msg(m);
            }
            assert!(t.elapsed() < Duration::from_secs(5), "{} hits", app.search().unwrap().hits.len());
        }
    };
    let (mov, mp4, short) = (Facet::Ext("mov".into()), Facet::Ext("mp4".into()), Facet::Media(crate::search::Group::Length, 1));
    app.search_mut().unwrap().tick(&mov);
    app.on_key(key(KeyCode::BackTab));
    app.tick();
    assert_eq!(app.search().unwrap().media_left, 2, "the mov only");
    app.search_mut().unwrap().tick(&short);
    read(&mut app, 1);
    // the mp4 weren't read: at most both are short
    assert!(app.search().unwrap().summary.at_most(&mp4));
    assert!(screen_text(&mut app).contains("≤2"));
    // ticked: now they are
    app.search_mut().unwrap().tick(&mp4);
    read(&mut app, 2);
    assert!(!app.search().unwrap().summary.at_most(&mp4) && !screen_text(&mut app).contains('≤'));
}

#[test]
fn the_files_around_are_prepared_in_the_list_and_in_the_search() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for n in 1..=7 {
        std::fs::write(r.join(format!("clip-00{n}.mov")), "x").unwrap();
    }
    let ahead = |app: &App, slow: bool| -> Vec<(String, u32)> {
        let e = app.preview_entry().unwrap();
        let v = app.preview_ahead(&e, &app.preview_request(&e), slow);
        v.iter().map(|q| (q.path.file_name().unwrap().to_string_lossy().into_owned(), q.page)).collect()
    };
    let clips = |v: &[(u32, u32)]| -> Vec<(String, u32)> { v.iter().map(|(n, page)| (format!("clip-00{n}.mov"), *page)).collect() };
    app.reload();
    app.go_to_item(&r.join("clip-004.mov"));
    app.ask_preview();
    assert_eq!(ahead(&app, false), clips(&[(5, 0), (6, 0), (7, 0), (3, 0), (4, 1)]), "three on, one back, then on in this one");
    assert_eq!(ahead(&app, true), clips(&[(5, 0), (3, 0), (4, 1)]), "a slow drive: one each way");
    // going up: those above
    app.on_key(key(KeyCode::Up));
    app.ask_preview();
    let up: Vec<_> = ahead(&app, false).into_iter().filter(|a| a.0.starts_with("clip")).collect();
    assert_eq!(up, clips(&[(2, 0), (1, 0), (4, 0), (3, 1)]), "those above first");
    // among the filtered hits
    app.on_key(ch('/'));
    wait_search(&mut app);
    let s = app.search_mut().unwrap();
    s.tick(&Facet::Ext("mov".into()));
    s.cursor = 3;
    let hit = |app: &App, k: usize| app.search().unwrap().path_at(k).unwrap().file_name().unwrap().to_string_lossy().into_owned();
    app.ask_preview();
    let want: Vec<String> = [4, 5, 6, 2, 3].iter().map(|&k| hit(&app, k)).collect();
    assert_eq!(ahead(&app, false).into_iter().map(|a| a.0).collect::<Vec<_>>(), want);
}

#[test]
fn inverting_in_the_search_swaps_its_hits_only() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for n in 1..=3 {
        for ext in ["mov", "heic"] {
            std::fs::write(r.join(format!("photo-00{n}.{ext}")), "x").unwrap();
        }
    }
    app.reload();
    app.on_key(ch('/'));
    wait_search_done(&mut app);
    app.search_mut().unwrap().tick(&Facet::Ext("mov".into()));
    let t = Instant::now();
    while app.search().unwrap().hits.len() != 3 {
        app.tick();
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(5)) {
            app.on_msg(m);
        }
        assert!(t.elapsed() < Duration::from_secs(5), "three mov");
    }
    // one to keep; the others selected instead, no photo beside them
    app.selection.insert(r.join("photo-002.mov"));
    app.on_key(ch(':'));
    app.cmd.input.set("invert_selection");
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Search(_)), "back in the search");
    let mut got: Vec<PathBuf> = app.selection.iter().cloned().collect();
    got.sort();
    assert_eq!(got, [r.join("photo-001.mov"), r.join("photo-003.mov")]);
}

#[test]
fn filters_that_do_not_fit_have_a_scrollbar_beside_the_list() {
    let (_d, mut app) = fixture();
    app.on_key(ch('/'));
    wait_search(&mut app);
    let bar = |app: &App| app.hits.scrollbars.iter().find(|b| b.scrolls == crate::app::Scrolls::Filters).copied();
    let mut tall = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 60)).unwrap();
    tall.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert!(bar(&app).is_none(), "all of it fits");
    let frame = app.hits.list.x;
    let mut low = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 14)).unwrap();
    low.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = bar(&app).expect("a bar");
    assert_eq!(app.hits.list.x, frame, "it takes no room");
    assert!(b.at.x >= app.hits.summary.right() && b.at.x < frame);
    let column = |t: &ratatui::Terminal<ratatui::backend::TestBackend>| -> String { (b.at.y..b.at.bottom()).map(|y| t.backend().buffer()[(b.at.x, y)].symbol().to_string()).collect() };
    assert!(column(&low).starts_with('┃') && !column(&low).ends_with('┃'), "{}", column(&low));
    // dragged to its end: the last rows
    let mouse = |kind, y| MouseEvent { kind, column: b.at.x, row: y, modifiers: KeyModifiers::NONE };
    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), b.at.bottom() - 1));
    app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), b.at.bottom() - 1));
    low.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    assert_eq!(app.search().unwrap().side_offset, b.total - b.view);
    assert!(column(&low).ends_with('┃'));
}

#[test]
fn trashing_the_selection_leaves_the_cursor_on_its_file() {
    for (searching, filter) in [(true, false), (false, false), (false, true)] {
        let (d, mut app) = fixture();
        let r = root(&d).join("clips");
        std::fs::create_dir_all(&r).unwrap();
        for n in 1..=9 {
            std::fs::write(r.join(format!("clip-00{n}.mov")), "x").unwrap();
        }
        app.go_to(&r);
        settle(&mut app);
        if filter {
            // (others between them, filtered away)
            for n in 1..=9 {
                std::fs::write(r.join(format!("clip-00{n}.heic")), "x").unwrap();
            }
            app.reload();
            app.set_filter("mov".into());
        }
        if searching {
            app.on_key(ch('/'));
            wait_search(&mut app);
            let t = Instant::now();
            while app.search().unwrap().hits.len() != 9 && t.elapsed() < Duration::from_secs(5) {
                app.tick();
                if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(5)) {
                    app.on_msg(m);
                }
            }
        }
        let rows = |app: &App| -> Vec<PathBuf> {
            match app.search() {
                Some(s) => (0..s.hits.len()).filter_map(|k| s.path_at(k)).collect(),
                None => (0..app.view.len()).filter_map(|k| app.row(k).map(|e| e.path.clone())).filter(|p| p.extension().is_some_and(|e| e == "mov")).collect(),
            }
        };
        let on = |app: &App| app.search().map_or_else(|| app.focused().map(|e| e.path.clone()), |s| s.focused()).unwrap();
        let trash = |app: &mut App| {
            app.on_key(ch('D'));
            if matches!(app.mode, Mode::Confirm { .. }) {
                app.on_key(key(KeyCode::Enter));
            }
            settle(app);
        };
        let all = rows(&app);
        while on(&app) != all[5] {
            app.on_key(key(KeyCode::Down));
        }
        // three above it, one below
        app.selection.extend([0, 2, 3, 7].map(|k| all[k].clone()));
        trash(&mut app);
        assert_eq!((rows(&app).len(), on(&app)), (5, all[5].clone()), "searching: {searching}, filter: {filter}");
        // it and the next one: on the one after those; the last ones: on the one before
        app.selection.extend([5, 6].map(|k| all[k].clone()));
        trash(&mut app);
        assert_eq!(on(&app), all[8], "searching: {searching}, filter: {filter}");
        app.selection.insert(all[8].clone());
        trash(&mut app);
        assert_eq!(on(&app), all[4], "searching: {searching}, filter: {filter}");
        // back: still on the same file
        if searching {
            app.on_key(ch('U'));
            settle(&mut app);
            app.on_key(ch('U'));
            settle(&mut app);
            app.on_key(ch('U'));
            settle(&mut app);
            assert_eq!((rows(&app).len(), on(&app)), (9, all[4].clone()));
            app.on_key(key(KeyCode::Up));
            app.on_key(key(KeyCode::Up));
            trash(&mut app);
            assert_eq!(on(&app), all[3], "gone up: the next one all the same");
        }
    }
}

#[test]
fn a_video_has_a_film_strip_the_keys_go_along() {
    if !crate::preview::have("ffmpeg") || !crate::preview::have("ffprobe") {
        return; // ffmpeg is optional
    }
    let (d, mut app) = fixture();
    let r = root(&d).join("clips");
    std::fs::create_dir_all(&r).unwrap();
    for (n, s) in [(1, 2), (2, 6)] {
        let made = std::process::Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", &format!("testsrc=duration={s}:size=64x48:rate=10"), "-pix_fmt", "yuv420p"]).arg(r.join(format!("clip-00{n}.mp4"))).output();
        if !made.is_ok_and(|o| o.status.success()) {
            return;
        }
    }
    app.image_mode = ImageMode::Direct;
    app.picker = Some(ratatui_image::picker::Picker::halfblocks());
    app.go_to(&r);
    settle(&mut app);
    let term = std::cell::RefCell::new(ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).unwrap());
    let draw = |app: &mut App| {
        app.ask_preview();
        while let Ok(m) = app.rx.try_recv() {
            app.on_msg(m);
        }
        let mut term = term.borrow_mut();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
    };
    use crate::strip::Pic;
    let shift = |c| KeyEvent::new(c, KeyModifiers::SHIFT);
    let thumbs = |app: &App| app.film.places.iter().filter(|p| matches!(p.pic, Pic::Thumb(_))).count();
    let wait = |app: &mut App, ready: &dyn Fn(&App) -> bool| {
        let t = Instant::now();
        while !ready(app) && t.elapsed() < Duration::from_secs(20) {
            draw(app);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ready(app));
        draw(app)
    };
    let active = |app: &App| app.film.places.iter().find(|p| matches!(p.pic, Pic::Active)).map(|p| p.x).unwrap();
    app.go_to_item(&r.join("clip-001.mp4"));
    // beside the list: only to look at
    let text = wait(&mut app, &|a| thumbs(a) == 2);
    assert!(text.contains("Duration") && !text.contains(" / 0:02"));
    assert!(!app.film.places.iter().any(|p| matches!(p.pic, Pic::Active)));
    let small = app.film.places[0].h;
    // two seconds: the first and the last frame
    app.on_key(key(KeyCode::Right));
    let text = wait(&mut app, &|a| thumbs(a) == 2);
    assert!(app.film.places[0].h > small && text.contains(" / 0:02") && !text.contains("●━") && !text.contains("●─"), "the time over the strip, no seek bar");
    let (_, large) = app.image_slot.clone().unwrap();
    assert!(app.film.places.iter().all(|p| p.y >= large.bottom() as u32 * app.picker.as_ref().unwrap().font_size().height as u32), "below the picture");
    let row: String = text.chars().skip(200 * large.bottom() as usize).take(200).collect();
    assert!(row.contains("0:00 / 0:02"), "right below it: {row}");
    let below = |text: &str, app: &App| -> String {
        let end = app.film.places.iter().map(|p| p.y + p.h).max().unwrap().div_ceil(app.picker.as_ref().unwrap().font_size().height as u32);
        text.chars().skip(200 * end as usize).take(200).collect()
    };
    let times = below(&text, &app);
    assert!(times.contains("0:00 ") && times.contains("0:01 "), "the time of each: {times}");
    let first = active(&app);
    app.on_key(shift(KeyCode::Down));
    assert_eq!(app.preview_offset(&r.join("clip-001.mp4")), 49);
    draw(&mut app);
    assert!(active(&app) > first, "the highlight goes at once");
    app.on_key(shift(KeyCode::Down));
    app.on_key(shift(KeyCode::Up));
    assert_eq!(app.preview_offset(&r.join("clip-001.mp4")), 0);
    // six seconds: more of them; the wheel goes in finer steps
    app.on_key(key(KeyCode::Down));
    let text = wait(&mut app, &|a| a.film.active && thumbs(a) >= 8);
    let times = below(&text, &app);
    assert!(times.contains("0:00.6") && times.contains("0:05.5"), "tenths, or they would repeat: {times}");
    let p = r.join("clip-002.mp4");
    app.scroll_preview_by(3);
    assert_eq!(app.preview_offset(&p), 1);
    app.on_key(shift(KeyCode::Down));
    app.on_key(shift(KeyCode::Down));
    assert!(app.preview_offset(&p) > 3);
    // the same in the search
    app.on_key(key(KeyCode::Esc));
    wait(&mut app, &|a| thumbs(a) == 8 && a.film.places[0].h == small);
    app.on_key(ch('/'));
    wait_search(&mut app);
    wait(&mut app, &|a| a.search().is_some_and(|s| s.hits.len() == 2) && a.preview.is_some());
    app.on_key(key(KeyCode::Right));
    wait(&mut app, &|a| a.film.active && thumbs(a) >= 2);
    // switched off: the seek bar
    app.cfg.film_strip = false;
    let text = draw(&mut app);
    assert!(!app.film.active && app.film.places.is_empty() && text.contains("●"));
}

#[test]
fn a_pdfs_pages_slide_through_the_film_strip() {
    if !crate::preview::have("pdfinfo") || !crate::preview::have("pdftoppm") {
        return; // poppler is optional
    }
    let (d, mut app) = fixture();
    let r = root(&d).join("docs");
    std::fs::create_dir_all(&r).unwrap();
    std::fs::write(r.join("one.pdf"), crate::preview::tests::tiny_pdf(1)).unwrap();
    std::fs::write(r.join("report.pdf"), crate::preview::tests::tiny_pdf(60)).unwrap();
    app.image_mode = ImageMode::Direct;
    app.picker = Some(ratatui_image::picker::Picker::halfblocks());
    app.cfg.transitions = false;
    app.go_to(&r);
    settle(&mut app);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).unwrap();
    let mut wait = |app: &mut App, ready: &dyn Fn(&App) -> bool| {
        let t = Instant::now();
        loop {
            app.ask_preview();
            while let Ok(m) = app.rx.try_recv() {
                app.on_msg(m);
            }
            term.draw(|f| crate::ui::draw(f, app)).unwrap();
            if ready(app) {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    use crate::strip::Pic;
    let thumbs = |a: &App| a.film.places.iter().filter(|p| matches!(p.pic, Pic::Thumb(_))).count();
    let cells = |a: &App| a.film.places.iter().filter(|p| matches!(p.pic, Pic::Cell)).count();
    let active = |a: &App| a.film.places.iter().find(|p| matches!(p.pic, Pic::Active)).map(|p| p.x).unwrap();
    app.go_to_item(&r.join("one.pdf"));
    app.on_key(key(KeyCode::Right));
    wait(&mut app, &|a| a.image_slot.is_some());
    assert!(!app.film.active, "one page: no strip");
    app.on_key(key(KeyCode::Down));
    wait(&mut app, &|a| a.film.active && thumbs(a) == cells(a) && !a.film.moving);
    let (n, start) = (cells(&app), active(&app));
    assert!((8..60).contains(&n), "{n}");
    // the first ones: the highlight moves; from the middle on it stays, the pages slide
    let p = r.join("report.pdf");
    let turn = |app: &mut App| app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    turn(&mut app);
    assert_eq!(app.preview_offset(&p), 1, "a page a step");
    wait(&mut app, &|_| true);
    assert!(active(&app) > start);
    for _ in 0..n {
        turn(&mut app);
    }
    wait(&mut app, &|a| thumbs(a) == n);
    let middle = active(&app);
    turn(&mut app);
    wait(&mut app, &|a| thumbs(a) == n);
    assert_eq!((active(&app), cells(&app)), (middle, n));
    let (_, large) = app.image_slot.clone().unwrap();
    assert!(app.film.places.iter().all(|p| p.y >= large.bottom() as u32));
    // the last page: the highlight at the end
    app.on_key(key(KeyCode::End));
    wait(&mut app, &|a| thumbs(a) == n);
    assert_eq!(app.preview_offset(&p), 59);
    assert!(active(&app) > middle);
}

#[test]
fn facts_go_in_two_columns_where_there_is_room() {
    let (d, mut app) = fixture();
    let p = root(&d).join("photo-001.jpg");
    std::fs::write(&p, "x").unwrap();
    app.reload();
    app.go_to_item(&p);
    app.reading = true;
    let facts = [("Size", "4032 × 3024 px"), ("Camera", "Phone"), ("Lens", "4mm"), ("Exposure", "ISO 100"), ("Location", "Berlin, Germany (52.478° N, 13.424° E)")];
    let facts = facts.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
    app.preview = Some(std::sync::Arc::new(crate::preview::Preview { json: None, path: p, encoded: None, modified: None, facts, body: crate::preview::Body::None, stats: None, page: 0, pages: None, line_map: None, seconds: None, hex: None, items: Vec::new() }));
    let mut rows = |w: u16| -> Vec<String> {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 40)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        term.backend().buffer().content.chunks(w as usize).map(|r| r.iter().map(|c| c.symbol()).collect()).collect()
    };
    let at = |rows: &[String], s: &str| rows.iter().position(|r| r.contains(s));
    let wide = rows(200);
    let first = at(&wide, "1 byte").unwrap();
    assert!(wide[first].contains("4032 × 3024 px") && wide[first + 1].contains("Modified") && wide[first + 1].contains("Camera"), "{}", wide.join("\n"));
    let place = at(&wide, "Berlin, Germany (52.478° N, 13.424° E)").unwrap();
    assert_eq!(place, first + 4, "longer than the left column");
    // narrow: below each other, the position only where it fits
    let narrow = rows(100);
    let first = at(&narrow, "1 byte").unwrap();
    assert!(!narrow[first].contains("4032"), "{}", narrow.join("\n"));
    assert!(at(&narrow, "4032").unwrap() > at(&narrow, "Modified").unwrap());
    let l = &narrow[at(&narrow, "Berlin, Germany").unwrap()];
    assert!(l.contains("° E)") || !l.contains('('), "whole or not at all: {l}");
}

#[test]
fn messages_stay_clear_of_pictures() {
    let (d, mut app) = fixture();
    let p = root(&d).join("photo-001.png");
    image::RgbImage::new(90, 60).save(&p).unwrap();
    app.reload();
    app.go_to_item(&p);
    let place = |app: &mut App| -> (Rect, Rect) {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 40)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let b = term.backend().buffer().clone();
        let at = |s: &str| (0..40).flat_map(|y| (0..160).map(move |x| (x, y))).find(|&(x, y)| b[(x, y)].symbol() == s).unwrap();
        let (x, y) = at("✗");
        // (the box: its frame is two columns left of the mark, one row above)
        let w = (x..160).take_while(|&x| b[(x, y)].symbol() != "│").count() as u16;
        (Rect::new(x - 2, y - 1, w + 3, 3), app.hits.list)
    };
    app.fail("It didn't work");
    for reading in [false, true] {
        app.reading = reading;
        // text and pictures share the grid: at the bottom right of it all
        app.image_mode = ImageMode::Protocol;
        assert!(place(&mut app).0.right() >= 155);
        // pictures above the text: over the list
        app.image_mode = ImageMode::Direct;
        let (toast, list) = place(&mut app);
        assert!(toast.right() <= list.right() + 1, "{toast:?} {list:?}");
    }
}

#[test]
fn enter_opens_the_file_being_read_and_goes_on_reading() {
    let (_d, mut app, r) = reading_pictures(Config::default());
    let opened = |app: &mut App| app.message.take().is_some_and(|(m, err, _)| !err && m.starts_with("Opened ") && m.ends_with("photo-002.jpg"));
    app.on_key(key(KeyCode::Enter));
    assert!(opened(&mut app) && app.reading && shown(&app) == "photo-002.jpg");
    // in the search, too
    app.reading = false;
    app.on_key(ch('/'));
    type_text(&mut app, "photo-002");
    wait_search(&mut app);
    let t = Instant::now();
    while app.search().unwrap().hits.len() != 1 && t.elapsed() < Duration::from_secs(5) {
        app.tick();
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(5)) {
            app.on_msg(m);
        }
    }
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    app.on_key(key(KeyCode::Enter));
    assert!(opened(&mut app) && app.reading && app.search().is_some());
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    // on a folder: into it, nothing to read there
    std::fs::create_dir(r.join("more")).unwrap();
    app.reload();
    app.go_to_item(&r.join("more"));
    app.reading = true;
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(!app.reading && app.cwd == r.join("more"));
}

#[test]
fn renaming_while_reading_goes_on_reading() {
    let (_d, mut app, r) = reading_pictures(Config::default());
    let clear = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
    app.on_key(ch('R'));
    app.tick();
    assert!(app.reading && matches!(app.mode, Mode::Input { kind: InputKind::Rename, .. }), "named while the picture stays");
    app.on_key(clear);
    type_text(&mut app, "typed");
    for w in [50, 70, 90, 99, 120, 200] {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let text: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains("typed"), "{w} columns");
    }
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && shown(&app) == "photo-002.jpg", "cancelled");
    // the file goes elsewhere in the list: still the one read
    app.on_key(key(KeyCode::F(2)));
    app.on_key(clear);
    type_text(&mut app, "zoo");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    app.reload();
    assert!(r.join("zoo.jpg").exists() && !r.join("photo-002.jpg").exists());
    assert!(app.reading && shown(&app) == "zoo.jpg", "{}", shown(&app));
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(app.reading && r.join("photo-002.jpg").exists());
    // a folder, come to with the arrows
    std::fs::create_dir(r.join("more")).unwrap();
    app.reload();
    app.go_to_item(&r.join("more"));
    app.reading = true;
    app.on_key(ch('R'));
    app.on_key(clear);
    type_text(&mut app, "best");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(app.reading && r.join("best").is_dir() && shown(&app) == "best");
    // several: the dialog has the list's place, then on reading
    app.go_to_item(&r.join("photo-003.jpg"));
    app.reading = true;
    app.selection.extend([r.join("photo-004.jpg"), r.join("photo-005.jpg")]);
    app.on_key(ch('R'));
    assert!(matches!(app.mode, Mode::MultiRename(_)) && !app.reading);
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && shown(&app) == "photo-003.jpg");
}

#[test]
fn renaming_while_reading_in_the_search() {
    let (_d, mut app, r) = reading_pictures(Config::default());
    app.reading = false;
    app.on_key(ch('/'));
    type_text(&mut app, "photo-003");
    wait_search(&mut app);
    let t = Instant::now();
    while app.search().unwrap().hits.len() != 1 && t.elapsed() < Duration::from_secs(5) {
        app.tick();
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(5)) {
            app.on_msg(m);
        }
    }
    app.on_key(key(KeyCode::Right));
    assert!(app.reading);
    app.on_key(ch('R'));
    assert!(app.reading && matches!(app.mode, Mode::Input { kind: InputKind::Rename, .. }));
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && matches!(app.mode, Mode::Search(_)));
    app.on_key(ch('R'));
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "-b");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(app.reading && r.join("photo-003-b.jpg").exists());
    assert_eq!(app.search().and_then(|s| s.focused()), Some(r.join("photo-003-b.jpg")));
}

/// Take what the workers send, with ticks, until `ok` (5 s at most) or for `ms`.
fn run_until(app: &mut App, ms: u64, ok: impl Fn(&App) -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(5)) {
            app.on_msg(m);
        }
        app.tick();
        if ok(app) {
            return true;
        }
    }
    false
}

/// Two lists, the other one on `out` (one.txt, two.txt), both folders watched, nothing
/// waited for.
fn two_watched_lists() -> (tempfile::TempDir, App, PathBuf) {
    let (d, mut app) = fixture();
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("one.txt"), "1").unwrap();
    std::fs::write(out.join("two.txt"), "22").unwrap();
    app.watch = true;
    app.watch_dir();
    app.open_panel(&out);
    app.refresh_wait = Duration::ZERO;
    (d, app, out)
}

fn other(app: &App) -> Vec<String> {
    app.panel.as_ref().unwrap().entries.iter().map(|e| e.name.clone()).collect()
}

#[test]
fn a_reading_begun_before_an_operation_never_shows() {
    let (_d, mut app, out) = two_watched_lists();
    app.watch = false;
    app.panel.as_mut().unwrap().watcher = None;
    app.refresh_panel();
    // it is done, with one.txt, but not taken yet
    std::thread::sleep(Duration::from_millis(100));
    std::fs::remove_file(out.join("one.txt")).unwrap();
    let first = app.panel.as_ref().unwrap().as_of;
    app.refresh_panel();
    // (on a busy machine it can be read already)
    if app.panel.as_ref().unwrap().as_of == first {
        assert_eq!(other(&app), ["one.txt", "two.txt"], "the old list stays while it's read");
    }
    assert!(run_until(&mut app, 5000, |a| a.panel.as_ref().unwrap().as_of != first));
    assert_eq!(other(&app), ["two.txt"], "the first list to arrive is one without it");
}

#[test]
fn the_other_list_is_read_only_when_something_changed_there() {
    let (d, mut app, out) = two_watched_lists();
    let r = root(&d);
    let as_of = |a: &App| a.panel.as_ref().unwrap().as_of;
    // (macOS may still tell of the files made before the watching began)
    run_until(&mut app, 1000, |_| false);
    let before = as_of(&app);
    // an operation in this list's folder: the other one isn't read
    app.send(ops::Request::Trash { paths: vec![r.join("alpha.txt")] });
    settle(&mut app);
    assert!(!run_until(&mut app, 500, |a| as_of(a) != before || a.panel.as_ref().unwrap().read.is_some()));
    assert!(!names(&app).contains(&"alpha.txt".to_string()));
    // one in its folder: read, and not again for the watcher telling the same (a change from
    // before the reading began; how late the watcher tells is up to the system)
    let earlier = Instant::now();
    app.send(ops::Request::Trash { paths: vec![out.join("one.txt")] });
    settle(&mut app);
    assert!(run_until(&mut app, 5000, |a| as_of(a) != before));
    assert_eq!(other(&app), ["two.txt"]);
    run_until(&mut app, 500, |_| false);
    app.panel.as_mut().unwrap().due = None;
    app.panel_changed(&out, earlier);
    assert!(app.panel.as_ref().unwrap().due.is_none(), "known already");
    app.panel_changed(&out, Instant::now());
    assert!(app.panel.as_ref().unwrap().due.is_some(), "a later change");
    // a change made by another program shows too
    std::fs::write(out.join("three.txt"), "3").unwrap();
    assert!(run_until(&mut app, 5000, |a| other(a) == ["three.txt", "two.txt"]), "{:?}", other(&app));
}

#[test]
fn the_other_list_of_an_unwatched_folder_is_read_after_every_operation() {
    let (d, mut app, out) = two_watched_lists();
    app.watch = false;
    app.panel.as_mut().unwrap().watcher = None;
    std::fs::write(out.join("three.txt"), "3").unwrap();
    app.send(ops::Request::Trash { paths: vec![root(&d).join("alpha.txt")] });
    settle(&mut app);
    assert!(run_until(&mut app, 5000, |a| other(a).len() == 3));
}

#[test]
fn what_arrives_while_the_other_list_is_read_stays() {
    let (_d, mut app, out) = two_watched_lists();
    app.refresh_panel();
    std::thread::sleep(Duration::from_millis(100));
    std::fs::write(out.join("late.txt"), "").unwrap();
    app.arrived_in(&out, "late.txt");
    app.finish_panel(Duration::from_secs(5));
    assert_eq!(other(&app), ["late.txt", "one.txt", "two.txt"]);
}

#[test]
fn tab_keeps_the_list_and_its_watcher() {
    let (d, mut app, out) = two_watched_lists();
    let r = root(&d);
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.cwd, out);
    let p = app.panel.as_ref().unwrap();
    assert!(p.dir == r && !p.reading() && p.read.is_none() && p.watcher.is_some());
    assert!(other(&app).contains(&"alpha.txt".to_string()));
    // changes on either side still show
    std::fs::write(r.join("fresh.txt"), "").unwrap();
    std::fs::write(out.join("fresh2.txt"), "").unwrap();
    assert!(run_until(&mut app, 5000, |a| other(a).contains(&"fresh.txt".to_string()) && names(a).contains(&"fresh2.txt".to_string())));
}

#[test]
fn a_new_folder_in_the_other_list_says_it_is_read_and_hidden_ones_follow() {
    let (_d, mut app, out) = two_watched_lists();
    std::fs::create_dir(out.join("sub")).unwrap();
    std::fs::write(out.join("sub/.dot"), "").unwrap();
    app.list_wait = Duration::ZERO;
    let draw = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
    };
    app.panel.as_mut().unwrap().dir = out.join("sub");
    app.refresh_panel();
    if app.panel.as_ref().unwrap().reading() {
        assert!(other(&app).is_empty(), "not the old folder's items");
        assert!(draw(&mut app).contains("reading…"));
    }
    assert!(run_until(&mut app, 5000, |a| !a.panel.as_ref().unwrap().reading()));
    app.show_hidden = false;
    assert!(!draw(&mut app).contains(".dot"));
    app.show_hidden = true;
    assert!(draw(&mut app).contains(".dot"));
}

/// A folder of `r` (files a.txt … as named), entered while a reader fed by hand reads it.
fn slow_reading(app: &mut App, r: &Path, focus: Option<&str>) -> (PathBuf, std::sync::mpsc::Sender<folder::Part>) {
    let dir = r.join("slow");
    std::fs::create_dir_all(&dir).unwrap();
    for n in ["b.txt", "d.txt", "f.txt", "h.txt"] {
        std::fs::write(dir.join(n), "x").unwrap();
    }
    app.list_wait = Duration::ZERO;
    app.go_to(&dir);
    let (tx, rx) = std::sync::mpsc::channel();
    app.entries.clear();
    app.view.clear();
    app.last_view.clear();
    app.listed = None;
    app.loading = Some(Loading { dir: dir.clone(), focus: focus.map(str::to_string), rx, stop: Default::default(), began: Instant::now(), first: true, got: Vec::new(), placed: None });
    (dir, tx)
}

fn part(dir: &Path, names: &[&str]) -> Vec<Entry> {
    names.iter().map(|n| Entry::from_path(&dir.join(n)).unwrap()).collect()
}

fn at(app: &App) -> &str {
    &app.focused().unwrap().name
}

#[test]
fn a_slow_folder_shows_its_items_as_they_are_read() {
    let (d, mut app) = fixture();
    let (dir, tx) = slow_reading(&mut app, &root(&d), None);
    tx.send(folder::Part::Some(part(&dir, &["f.txt", "d.txt"]))).unwrap();
    app.finish_loading(&dir);
    assert_eq!(names(&app), ["d.txt", "f.txt"]);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(text.contains("reading… 2"));
    // not moved yet: a command would hit whatever is there just then
    assert!(app.targets().is_empty());
    app.trash_targets(false);
    assert!(app.pending == 0 && matches!(app.mode, Mode::Normal));
    assert!(app.message.as_ref().unwrap().0.contains("Still reading"));
    // at the top until moved, then on its item
    tx.send(folder::Part::Some(part(&dir, &["b.txt"]))).unwrap();
    app.finish_loading(&dir);
    assert_eq!(at(&app), "b.txt");
    app.on_key(key(KeyCode::Down));
    assert_eq!((at(&app), app.targets()), ("d.txt", vec![dir.join("d.txt")]));
    std::fs::write(dir.join("a.txt"), "").unwrap();
    tx.send(folder::Part::Some(part(&dir, &["a.txt"]))).unwrap();
    app.finish_loading(&dir);
    assert_eq!((at(&app), app.cursor), ("d.txt", 2));
    // moved back to where it was put: still moved
    app.on_key(key(KeyCode::Up));
    tx.send(folder::Part::Done(Ok(part(&dir, &["f.txt", "d.txt", "b.txt", "a.txt", "h.txt"])))).unwrap();
    app.finish_loading(&dir);
    assert!(app.loading.is_none() && !app.partly_listed());
    assert_eq!(names(&app), ["a.txt", "b.txt", "d.txt", "f.txt", "h.txt"]);
    assert_eq!(at(&app), "b.txt");
}

#[test]
fn the_wanted_item_gets_the_cursor_when_it_is_read() {
    let (d, mut app) = fixture();
    let (dir, tx) = slow_reading(&mut app, &root(&d), Some("f.txt"));
    tx.send(folder::Part::Some(part(&dir, &["d.txt", "h.txt"]))).unwrap();
    app.finish_loading(&dir);
    assert_eq!(at(&app), "d.txt");
    tx.send(folder::Part::Some(part(&dir, &["f.txt"]))).unwrap();
    app.finish_loading(&dir);
    assert_eq!((at(&app), app.targets()), ("f.txt", vec![dir.join("f.txt")]));
    tx.send(folder::Part::Done(Ok(part(&dir, &["d.txt", "h.txt", "f.txt", "b.txt"])))).unwrap();
    app.finish_loading(&dir);
    assert_eq!(at(&app), "f.txt");
}

#[test]
fn a_range_selected_while_reading_keeps_its_start() {
    let (d, mut app) = fixture();
    let (dir, tx) = slow_reading(&mut app, &root(&d), None);
    tx.send(folder::Part::Some(part(&dir, &["d.txt", "f.txt", "h.txt"]))).unwrap();
    app.finish_loading(&dir);
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    tx.send(folder::Part::Some(part(&dir, &["b.txt"]))).unwrap();
    app.finish_loading(&dir);
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    let want: std::collections::BTreeSet<PathBuf> = ["d.txt", "f.txt", "h.txt"].iter().map(|n| dir.join(n)).collect();
    assert_eq!(app.selection.iter().cloned().collect::<std::collections::BTreeSet<_>>(), want);
}

#[test]
fn a_slow_reload_keeps_the_list_and_the_cursor_where_it_was_moved() {
    let (d, mut app) = fixture();
    let (dir, tx) = slow_reading(&mut app, &root(&d), None);
    tx.send(folder::Part::Done(Ok(part(&dir, &["b.txt", "d.txt", "f.txt"])))).unwrap();
    app.finish_loading(&dir);
    app.reload_list();
    let (tx, rx) = std::sync::mpsc::channel();
    let l = app.loading.as_mut().expect("nothing waited for");
    assert!(!l.first);
    l.rx = rx;
    assert_eq!(names(&app).len(), 3, "the old list stays");
    app.on_key(key(KeyCode::Down));
    tx.send(folder::Part::Done(Ok(part(&dir, &["b.txt", "d.txt", "f.txt", "h.txt"])))).unwrap();
    app.finish_loading(&dir);
    assert_eq!((names(&app).len(), at(&app)), (4, "d.txt"));
    // left before it is read: the reading is given up
    app.reload_list();
    let stop = app.loading.as_ref().unwrap().stop.clone();
    app.go_to(&root(&d));
    assert!(stop.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn a_deleted_row_leaves_at_once_and_a_late_part_does_not_bring_it_back() {
    let (d, mut app) = fixture();
    let (dir, tx) = slow_reading(&mut app, &root(&d), None);
    tx.send(folder::Part::Some(part(&dir, &["b.txt", "d.txt", "f.txt"]))).unwrap();
    app.finish_loading(&dir);
    app.on_key(key(KeyCode::Down));
    let late = part(&dir, &["d.txt", "h.txt"]);
    app.send(ops::Request::Trash { paths: app.targets() });
    let t = Instant::now();
    while app.pending > 0 && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let _ = tx.send(folder::Part::Some(late));
    assert!(!names(&app).contains(&"d.txt".to_string()) && at(&app) == "f.txt", "{:?}", names(&app));
    assert!(run_until(&mut app, 5000, |a| a.loading.is_none()));
    assert_eq!((names(&app), at(&app)), (vec!["b.txt".to_string(), "f.txt".into(), "h.txt".into()], "f.txt"));
}

fn screen(app: &mut App) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(180, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, app)).unwrap();
    term.backend().buffer().content().iter().map(|c| c.symbol()).collect()
}

/// The worker held back: what is sent isn't taken until this is given to `let_go`.
fn hold_worker(app: &mut App) -> std::sync::mpsc::Receiver<ops::Request> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.worker.tx = tx;
    rx
}

/// Run the next request held back as the worker would; stopped before it if `cancel`.
fn run_next(app: &mut App, d: &tempfile::TempDir, held: &std::sync::mpsc::Receiver<ops::Request>, cancel: bool) {
    let env = test_env(d.path());
    let journal = ops::Journal::at(env.journal.clone());
    let cancel = std::sync::atomic::AtomicBool::new(cancel);
    let mut ctx = ops::Ctx { trash: env.trash.as_ref(), journal: &journal, cancel: &cancel, progress: &mut |_| {} };
    let (batch, error) = ops::run(held.try_recv().unwrap(), &mut ctx);
    app.on_msg(Msg::Ops(ops::Event::Done { batch, error, kind: DoneKind::Do, names: None }));
}

#[test]
fn rows_leave_when_deleting_starts_and_what_stays_comes_back() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.open_panel(&r);
    let held = hold_worker(&mut app);
    let (a, b) = (r.join("alpha.txt"), r.join("beta.rs"));
    app.selection.extend([a.clone(), b.clone()]);
    app.trash_targets(true);
    app.on_key(ch('y'));
    // gone from both lists and the selection, though nothing ran yet
    assert!(a.exists() && app.selection.is_empty());
    assert!(!names(&app).iter().any(|n| n == "alpha.txt" || n == "beta.rs"));
    let text = screen(&mut app);
    assert!(!text.contains("alpha.txt") && text.contains("Deleting 2 files"), "{text}");
    // reading the folder again meanwhile doesn't bring them back
    app.reload();
    assert!(!names(&app).contains(&"alpha.txt".to_string()));
    // undo now would take back something else
    app.undo.push(ops::Batch::new("Earlier"));
    app.undo_last();
    assert!(app.undo.len() == 1 && app.message.as_ref().unwrap().0.contains("Still removing 2 items"));
    // stopped before it did anything: they are back, and said
    run_next(&mut app, &d, &held, true);
    assert!(names(&app).contains(&"alpha.txt".to_string()) && names(&app).contains(&"beta.rs".to_string()));
    assert!(app.leaving.is_empty() && app.pending == 0 && screen(&mut app).contains("alpha.txt"));
    assert!(app.message.as_ref().unwrap().1, "an error");
    // this time for real
    app.send(ops::Request::Delete { files: 2, paths: vec![a.clone(), b.clone()] });
    run_next(&mut app, &d, &held, false);
    assert!(!a.exists() && !b.exists() && !names(&app).contains(&"alpha.txt".to_string()));
}

#[test]
fn a_search_shows_again_what_was_not_deleted() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let held = hold_worker(&mut app);
    app.on_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
    for c in "alpha".chars() {
        app.on_key(ch(c));
    }
    wait_search(&mut app);
    app.send(ops::Request::Trash { paths: vec![r.join("alpha.txt")] });
    assert!(app.search().unwrap().hits.is_empty());
    run_next(&mut app, &d, &held, true);
    assert_eq!(app.search().unwrap().hits.len(), 1);
}

#[test]
fn the_status_bar_says_which_job_of_how_many_runs() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let held = hold_worker(&mut app);
    app.send(ops::Request::Trash { paths: vec![r.join("alpha.txt")] });
    let text = screen(&mut app);
    assert!(text.contains("Trashing 1 file") && !text.contains("Job "), "one job isn't numbered");
    app.send(ops::Request::Delete { files: 0, paths: vec![r.join("beta.rs"), r.join("Cargo.toml")] });
    assert!(screen(&mut app).contains("Job 1/2: Trashing 1 file"), "the one running, not the one just queued");
    run_next(&mut app, &d, &held, false);
    assert!(screen(&mut app).contains("Job 2/2: Deleting 2 files"));
    app.send(ops::Request::Trash { paths: vec![r.join("src")] });
    assert!(screen(&mut app).contains("Job 2/3"));
    run_next(&mut app, &d, &held, false);
    run_next(&mut app, &d, &held, false);
    assert!(app.job_of().is_none() && app.pending == 0 && !screen(&mut app).contains("Job "));
}

#[test]
fn a_question_does_not_wait_for_a_slow_drive() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.list_wait = Duration::ZERO;
    // a folder: asked, whether or not it could be looked into in time
    app.trash_paths(vec![r.join("src")], false);
    assert!(matches!(app.mode, Mode::Confirm { .. }));
    app.mode = Mode::Normal;
    // files known from the list need no look at the disk
    assert_eq!(app.folders_with_files(&[r.join("alpha.txt"), r.join("beta.rs")]), 0);
    assert_eq!(app.files_in(&[r.join("alpha.txt"), r.join("beta.rs")]), 2);
}

/// `slow/` as an index remembers it (with gone.txt and gone/, without h.txt), attached.
/// The size scanner waits while the hold lives: it would bring the index up to date.
fn remembered(app: &mut App, r: &Path) -> (PathBuf, crate::pause::Hold) {
    let hold = app.pause.hold_folders(std::iter::once(r));
    let dir = r.join("slow");
    std::fs::create_dir_all(&dir).unwrap();
    for n in ["b.txt", "d.txt", "f.txt", "h.txt"] {
        std::fs::write(dir.join(n), "x").unwrap();
    }
    let side = r.with_file_name("side");
    std::fs::create_dir_all(&side).unwrap();
    let file = side.join("drive.gz");
    let mut ix = crate::index::Index::load(r, &file);
    let rec = |n: &str| crate::index::FileRec { name: n.into(), size: 5, mtime: 1_700_000_000_000 };
    ix.update(Path::new("slow/gone"), crate::index::Dir { mtime: 1, files: vec![rec("inside.txt")], subdirs: vec![] });
    ix.update(Path::new("slow"), crate::index::Dir { mtime: 1, files: vec![rec("b.txt"), rec("d.txt"), rec("f.txt"), rec("gone.txt")], subdirs: vec!["gone".into()] });
    ix.save().unwrap();
    app.sizes.attach_index(r.to_path_buf(), file);
    let t = Instant::now();
    while app.sizes.index_listing(&dir).is_none() {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    (dir, hold)
}

/// Enter `dir` with a reader fed by hand, as [`remembered`] shows it.
fn enter_remembered(app: &mut App, dir: &Path) -> std::sync::mpsc::Sender<folder::Part> {
    app.list_wait = Duration::ZERO;
    app.go_to(dir);
    let (tx, rx) = std::sync::mpsc::channel();
    // (the real reader may have been quick)
    app.listed = None;
    app.entries.clear();
    app.view.clear();
    app.last_view.clear();
    app.loading = Some(Loading { dir: dir.to_path_buf(), focus: None, rx, stop: Default::default(), began: Instant::now() - Duration::from_secs(1), first: true, got: Vec::new(), placed: None });
    app.show_remembered();
    tx
}

#[test]
fn a_slow_folder_shows_what_the_index_remembers_until_it_is_read() {
    let (d, mut app) = fixture();
    let (dir, _hold) = remembered(&mut app, &root(&d));
    let tx = enter_remembered(&mut app, &dir);
    assert_eq!(names(&app), ["gone", "b.txt", "d.txt", "f.txt", "gone.txt"], "at once");
    assert!(app.dims_unchecked() && app.unchecked.len() == 5);
    assert!(screen(&mut app).contains("from the index, checking… 0/5"));
    // some are found, one is new; the cursor stays on its row
    for _ in 0..4 {
        app.on_key(key(KeyCode::Down));
    }
    assert_eq!(at(&app), "gone.txt");
    tx.send(folder::Part::Some(part(&dir, &["b.txt", "h.txt"]))).unwrap();
    app.finish_loading(&dir);
    assert_eq!(names(&app), ["gone", "b.txt", "d.txt", "f.txt", "gone.txt", "h.txt"]);
    assert_eq!((at(&app), app.unchecked.len()), ("gone.txt", 4));
    assert_eq!(app.entries.iter().find(|e| e.name == "b.txt").unwrap().size, 1, "with its real size");
    assert!(screen(&mut app).contains("checking… 2/6"));
    // read to the end: what isn't there leaves, the cursor goes on to the next
    tx.send(folder::Part::Done(Ok(part(&dir, &["b.txt", "h.txt", "f.txt", "d.txt"])))).unwrap();
    app.finish_loading(&dir);
    assert_eq!(names(&app), ["b.txt", "d.txt", "f.txt", "h.txt"]);
    assert!(at(&app) == "h.txt" && app.unchecked.is_empty() && !screen(&mut app).contains("checking"));
}

#[test]
fn nothing_is_done_to_an_item_that_is_only_remembered() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (dir, _hold) = remembered(&mut app, &r);
    let _tx = enter_remembered(&mut app, &dir);
    app.send(ops::Request::Move { sources: vec![dir.join("b.txt"), dir.join("gone.txt")], dest: r.clone(), conflict: ops::Conflict::Skip, under: None, names: Default::default() });
    let t = Instant::now();
    while app.pending > 0 && t.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert!(dir.join("b.txt").exists() && !r.join("b.txt").exists(), "all or nothing");
    assert!(app.message.as_ref().unwrap().0.contains("no longer there: nothing was done"), "{:?}", app.message);
    let journal = std::fs::read_to_string(test_env(d.path()).journal.unwrap()).unwrap_or_default();
    assert!(!journal.contains("gone.txt"), "not even journaled");
    assert!(run_until(&mut app, 5000, |a| a.loading.is_none()));
    assert!(!names(&app).contains(&"gone.txt".to_string()));
}

#[test]
fn entering_a_remembered_folder_that_is_gone_leads_back() {
    let (d, mut app) = fixture();
    let (dir, _hold) = remembered(&mut app, &root(&d));
    let _tx = enter_remembered(&mut app, &dir);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Up));
    assert_eq!(at(&app), "gone");
    app.on_key(key(KeyCode::Enter));
    assert!(run_until(&mut app, 5000, |a| a.cwd == dir && a.loading.is_none()));
    assert!(app.message.as_ref().unwrap().0.contains("\"gone\" is no longer there"), "{:?}", app.message);
    assert_eq!((names(&app), at(&app)), (["b.txt", "d.txt", "f.txt", "h.txt"].map(String::from).to_vec(), "b.txt"));
    assert!(!app.back.contains(&dir.join("gone")));
    assert!(app.sizes.index_listing(&dir.join("gone")).is_none(), "the index forgot it");
}

#[test]
fn a_remembered_folder_that_cant_be_read_shows_the_error_not_the_guesses() {
    let (d, mut app) = fixture();
    let (dir, _hold) = remembered(&mut app, &root(&d));
    let tx = enter_remembered(&mut app, &dir);
    assert_eq!(app.entries.len(), 5);
    tx.send(folder::Part::Done(Err(std::io::Error::other("the drive says no")))).unwrap();
    app.finish_loading(&dir);
    assert!(names(&app).is_empty() && app.unchecked.is_empty(), "{:?}", names(&app));
    assert!(screen(&mut app).contains("the drive says no"));
}

#[test]
fn files_and_folders_are_named_and_only_a_mix_is_items() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("one")).unwrap();
    std::fs::create_dir_all(r.join("two")).unwrap();
    std::fs::write(r.join("one/x.txt"), "x").unwrap();
    app.reload();
    let at = |names: &[&str]| -> Vec<PathBuf> { names.iter().map(|n| r.join(n)).collect() };
    assert_eq!(app.count_of(&at(&["one", "two"])), "2 folders");
    assert_eq!(app.count_of(&at(&["one"])), "1 folder");
    assert_eq!(app.count_of(&at(&["alpha.txt", "beta.rs"])), "2 files");
    assert_eq!(app.count_of(&at(&["one", "beta.rs"])), "2 items");
    // elsewhere: looked up
    assert_eq!(app.count_of(&at(&["one/x.txt", "beta.rs"])), "2 files");
    // the same words once it is done (from the disk), so undo says them too
    let dest = r.join("two");
    app.send(ops::Request::Move { sources: at(&["alpha.txt", "beta.rs"]), dest, conflict: ops::Conflict::Skip, under: None, names: Default::default() });
    assert!(app.progress.as_ref().is_some_and(|p| p.label == "Move 2 files"), "named from the start");
    assert!(run_until(&mut app, 5000, |a| a.pending == 0));
    assert_eq!(app.undo.last().unwrap().label, "Move 2 files");
}

#[test]
fn an_estimated_total_says_so_and_keeps_its_clock() {
    let (_d, mut app) = fixture();
    app.pending = 1;
    let p = |done: u64, total: u64, about: bool| ops::Progress { label: "Copy 1 folder".into(), done, total, about, ..Default::default() };
    app.on_msg(Msg::Ops(ops::Event::Progress(p(0, 1000, true))));
    let began = Instant::now() - Duration::from_secs(600);
    app.progress_clock.as_mut().unwrap().1 = began;
    app.on_msg(Msg::Ops(ops::Event::Progress(p(400, 800, true))));
    assert_eq!(app.progress_clock, Some((("Copy 1 folder".into(), 800), began)));
    assert!(screen(&mut app).contains("~50% · ~10min left"));
    // the last folder read: exact
    app.on_msg(Msg::Ops(ops::Event::Progress(p(500, 1000, false))));
    assert_eq!(app.progress_clock.as_ref().unwrap().1, began);
    let s = screen(&mut app);
    assert!(s.contains(" 50% · ") && !s.contains("~50%"));
}

#[test]
fn only_the_running_job_spins_a_waiting_one_with_the_same_name_does_not() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (old, music) = (r.join("old/music"), r.join("music"));
    for p in [&old, &music] {
        std::fs::create_dir_all(p).unwrap();
        std::fs::write(p.join("a.mp3"), "x").unwrap();
    }
    app.reload();
    // old/music is being deleted, a copy of music waits
    app.pending = 2;
    app.lane_main.push_back(Queued { touches: Some(vec![old.clone()]), leaves: true, ..Default::default() });
    app.lane_main.push_back(Queued { touches: Some(vec![music.clone(), r.join("src/music")]), ..Default::default() });
    app.busy_changed();
    let at = |label: &str, current: &str| Msg::Ops(ops::Event::Progress(ops::Progress { label: label.into(), done: 1, total: 10, current: current.into(), within: "a.mp3".into(), ..Default::default() }));
    app.on_msg(at("Delete 2 folders", "music"));
    assert_eq!((app.busy(&old), app.busy(&music), app.busy(&music.join("a.mp3"))), (Some(true), Some(false), Some(false)));
    // done with old/music: the other still waits
    app.on_msg(at("Delete 2 folders", "next"));
    assert_eq!((app.busy(&old), app.busy(&music)), (None, Some(false)));
    // its turn
    app.on_msg(Msg::Ops(ops::Event::Done { batch: ops::Batch::new("Delete 2 folders"), error: None, kind: DoneKind::Do, names: None }));
    assert_eq!(app.busy(&music), Some(false), "not begun yet");
    app.on_msg(at("Copy 1 folder", "music"));
    assert_eq!((app.busy(&old), app.busy(&music)), (None, Some(true)));
    // in the running job and in one after it: done here, it waits for the other
    app.lane_main.push_back(Queued { touches: Some(vec![music.clone()]), ..Default::default() });
    app.busy_changed();
    assert_eq!(app.busy(&music), Some(true));
    app.on_msg(at("Copy 1 folder", "next"));
    assert_eq!(app.busy(&music), Some(false));
}

#[test]
#[cfg(not(windows))]
fn a_click_on_the_eject_icon_ejects_and_the_list_stays() {
    let (d, mut app) = fixture();
    let disk = |n: &str| crate::drives::Drive { root: d.path().join(n), label: n.into(), fs: "vfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: n == "BUILTIN" };
    for n in ["BUILTIN", "ONE", "TWO"] {
        std::fs::create_dir(d.path().join(n)).unwrap();
    }
    let (one, two) = (d.path().join("ONE"), d.path().join("TWO"));
    app.on_msg(Msg::Drives(vec![disk("BUILTIN"), disk("ONE"), disk("TWO")]));
    // (a copy runs: nothing is unmounted here)
    app.pending = 1;
    backtick(&mut app);
    let icon = crate::theme::icons().eject;
    let row = |app: &mut App, name: &str| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        screen_row(&term, name)
    };
    assert!(row(&mut app, "ONE").contains(icon) && !row(&mut app, "BUILTIN").contains(icon));
    let icons = app.hits.jump_eject.clone();
    assert_eq!(icons.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>(), [one.clone(), two.clone()]);
    // the cursor on TWO, a click on ONE's icon: only that, both wait when clicked too
    while app.jump_focused().is_none_or(|r| r.path != two) {
        app.on_key(key(KeyCode::Down));
    }
    let click = |r: Rect| MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 1, row: r.y, modifiers: KeyModifiers::NONE };
    // (its free space stays where it is: no count of folders beside it)
    std::fs::create_dir_all(two.join("photos")).unwrap();
    let text = screen(&mut app);
    assert!(text.contains(" free") && !text.contains("→ 1 folder"), "{text}");
    row(&mut app, "TWO");
    app.on_mouse(click(icons[0].0));
    assert!(matches!(app.mode, Mode::History(_)) && app.jump_focused().unwrap().path == two);
    assert_eq!(app.ejecting, HashMap::from([(one.clone(), false)]));
    app.on_mouse(click(icons[1].0));
    assert_eq!(app.ejecting.len(), 2, "the first isn't forgotten");
    assert!(!app.cwd.starts_with(&two), "off the drive");
    let waits = row(&mut app, "ONE");
    assert!(!waits.contains(icon) && waits.contains('·'), "{waits}");
    // being unmounted: the spinner; failed: the icon again
    app.ejecting.insert(one.clone(), true);
    let spins = row(&mut app, "ONE");
    assert!(spins.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c)) && !spins.contains(icon), "{spins}");
    app.on_msg(Msg::Ejected("ONE".into(), one.clone(), Err("in use".into())));
    assert!(row(&mut app, "ONE").contains(icon));
    // gone: the cursor stays on its row
    app.on_msg(Msg::Ejected("ONE".into(), one.clone(), Ok(true)));
    assert_eq!(app.jump_focused().unwrap().path, two);
    app.on_msg(Msg::Drives(vec![disk("BUILTIN")]));
    assert!(app.ejecting.is_empty() && matches!(app.mode, Mode::History(_)));
}

#[test]
fn the_speed_is_that_of_the_last_seconds() {
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    let p = |label: &str, done: u64| ops::Progress { label: label.into(), done, total: 1 << 40, bytes: true, ..Default::default() };
    let mut s = Speed::default();
    // 10 MB/s for 10 s
    s.add(&p("a", 0), at(0));
    assert_eq!(s.now(0, at(500)), None, "too early");
    for i in 1..=100 {
        s.add(&p("a", i * 1_000_000), at(i * 100));
    }
    let v = s.now(100_000_000, at(10_000)).unwrap();
    assert!((9_500_000..=10_500_000).contains(&v), "{v}");
    assert_eq!(s.now(150_000_000, at(10_900)), Some(v), "kept for a second");
    // then nothing moves: down to 0, without any more reports
    assert!(s.now(100_000_000, at(12_500)).unwrap() < 7_000_000);
    assert_eq!(s.now(100_000_000, at(20_000)), Some(0));
    // the next operation starts afresh
    s.add(&p("b", 5), at(21_000));
    assert_eq!(s.now(5, at(21_100)), None);
}

#[test]
fn the_progress_bar_stays_put() {
    let (_d, mut app) = fixture();
    app.pending = 1;
    let place = |app: &mut App, done: u64, about: bool, current: &str| {
        app.progress = Some(ops::Progress { label: "Copy 1 folder".into(), done, total: 100_000_000, bytes: true, about, current: current.into(), ..Default::default() });
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let row = screen_row(&term, "Copying 1 folder");
        (row.split("Copying").next().unwrap().chars().count(), row)
    };
    let (at, _) = place(&mut app, 0, true, "a.txt");
    let ago = |s: u64| Instant::now() - Duration::from_secs(s);
    assert_eq!(place(&mut app, 9_000_000, true, "a much longer name than fits.txt").0, at);
    app.progress_clock = Some((("Copy 1 folder".into(), 100_000_000), ago(4)));
    app.speed.add(&ops::Progress { label: "Copy 1 folder".into(), bytes: true, ..Default::default() }, ago(4));
    let (x, row) = place(&mut app, 12_800_000, true, "a.txt");
    assert!(x == at && row.contains("~12% ·  ~3.2MB/s · ~30s left"), "{row}");
    assert_eq!(place(&mut app, 99_000_000, false, "a.txt").0, at);
}

#[test]
fn names_taken_can_be_synced_file_by_file() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::create_dir_all(r.join("out/src")).unwrap();
    std::fs::write(r.join("out/alpha.txt"), "another").unwrap();
    let src = |names: &[&str]| -> Vec<PathBuf> { names.iter().map(|n| r.join(n)).collect() };
    // one folder: the two compared, all of them (without a second panel too)
    app.send_transfer(src(&["src"]), r.join("out"), false, None);
    let text = screen(&mut app);
    assert!(text.contains("overwrite files") && text.contains("keep both where they differ") && text.contains("sync: choose file by file") && !text.contains("skip"), "{text}");
    app.on_key(ch('s'));
    let Mode::Compare(c) = &app.mode else { panic!("compares") };
    assert_eq!((&c.left, &c.right, &c.only), (&r.join("src"), &r.join("out/src"), &[None, None]));
    assert!(run_until(&mut app, 5000, |a| matches!(&a.mode, Mode::Compare(c) if c.outcome.is_some())));
    screen(&mut app);
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal) && !r.join("out/src/main.rs").exists(), "nothing copied");
    // several: only these, of the folders they're in
    app.send_transfer(src(&["alpha.txt", "src"]), r.join("out"), true, None);
    app.on_key(ch('s'));
    let Mode::Compare(c) = &app.mode else { panic!("compares") };
    let names = Some(vec!["alpha.txt".to_string(), "src".to_string()]);
    assert_eq!((&c.left, &c.right, &c.only), (&r, &r.join("out"), &[names.clone(), names]));
    app.mode = Mode::Normal;
    // from several folders: not offered, and the key does nothing
    std::fs::write(r.join("out/main.rs"), "x").unwrap();
    app.send_transfer(src(&["alpha.txt", "src/main.rs"]), r.join("out"), false, None);
    assert!(!screen(&mut app).contains("sync: choose"));
    app.on_key(ch('s'));
    assert!(matches!(app.mode, Mode::Conflict { .. }));
}

fn mouse_at(app: &mut App, r: Rect, kind: MouseEventKind) {
    app.on_mouse(MouseEvent { kind, column: r.x, row: r.y, modifiers: KeyModifiers::NONE });
}

const PRESS: MouseEventKind = MouseEventKind::Down(MouseButton::Left);

/// The area doing `what`, as last drawn.
fn area_of(app: &App, what: impl Fn(&OnClick) -> bool) -> Option<Rect> {
    app.hits.areas.iter().find(|(_, c)| what(c)).map(|(r, _)| *r)
}

/// The ground of the cell at a place, drawn now.
fn ground(app: &mut App, r: Rect) -> ratatui::style::Color {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(180, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, app)).unwrap();
    term.backend().buffer()[(r.x, r.y)].bg
}

#[test]
fn what_can_be_clicked_lights_up_under_the_mouse_and_nothing_else_happens() {
    let (_d, mut app) = fixture();
    screen(&mut app);
    let l = app.hits.list;
    let row = Rect { x: l.x + 4, y: l.y + 2, width: 1, height: 1 };
    let (plain, cursor) = (ground(&mut app, row), app.cursor);
    mouse_at(&mut app, row, MouseEventKind::Moved);
    assert_ne!(ground(&mut app, row), plain, "lit");
    assert_eq!((app.cursor, app.selection.len()), (cursor, 0));
    // below the last row nothing is clicked, nothing lights up
    let below = Rect { y: l.y + app.view.len() as u16, ..row };
    assert!(app.clickable(below.x, below.y).is_none());
    // without the focus: not either
    app.focused = false;
    let quiet = ground(&mut app, row);
    app.mouse = None;
    assert_eq!(ground(&mut app, row), quiet);
    app.focused = true;
    // a key puts it out until the mouse moves again
    mouse_at(&mut app, row, MouseEventKind::Moved);
    app.on_key(key(KeyCode::End));
    assert_eq!(ground(&mut app, row), plain);
}

#[test]
fn items_of_a_previewed_folder_can_be_clicked() {
    for wrap in [true, false] {
        let (d, mut app) = fixture();
        let r = root(&d);
        app.wrap = wrap;
        std::fs::create_dir_all(r.join("src/deep")).unwrap();
        std::fs::write(r.join("src").join(format!("{}.txt", "long-name-".repeat(12))), "").unwrap();
        std::fs::write(r.join("src/zz.txt"), "").unwrap();
        for (what, cwd, on) in [(OnClick::Into(r.join("src/deep")), r.join("src/deep"), None), (OnClick::Go(r.join("src/zz.txt")), r.join("src"), Some("zz.txt"))] {
            app.go_to_item(&r.join("src"));
            settle(&mut app);
            app.ask_preview();
            settle(&mut app);
            let t = Instant::now();
            while app.preview.as_ref().is_none_or(|p| p.items.len() < 4) && t.elapsed() < Duration::from_secs(5) {
                if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                    app.on_msg(m);
                }
            }
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(180, 45)).unwrap();
            term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
            let at = area_of(&app, |c| *c == what).expect("listed in the preview");
            // (right on it, below a name that takes several rows when it wraps)
            let shown: String = (at.x..at.right()).map(|x| term.backend().buffer()[(x, at.y)].symbol().to_string()).collect();
            assert!(shown.ends_with("deep/") || shown.ends_with("zz.txt"), "{shown}");
            mouse_at(&mut app, at, PRESS);
            assert_eq!(app.cwd, cwd);
            assert!(on.is_none_or(|n| app.focused().unwrap().name == n));
        }
    }
}

#[test]
fn folders_of_the_path_can_be_clicked() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let deep = r.join("src/one/two");
    std::fs::create_dir_all(&deep).unwrap();
    app.go_to(&deep);
    app.turn = None;
    let text = screen(&mut app);
    let top: String = text.chars().take(180).collect();
    // each area is right on its folder's name
    for (r, c) in app.hits.areas.clone() {
        if let OnClick::Up(p) = c
            && r.y == 0
        {
            let name: String = top.chars().skip(r.x as usize).take(r.width as usize).collect();
            // (`p` is the folder below it on the way here)
            match p.parent().unwrap().file_name() {
                Some(n) => assert_eq!(n.to_string_lossy(), name, "{top}"),
                // (the topmost: "/", or a drive on Windows)
                None => assert!(name == "/" || name.ends_with(':'), "{name}: {top}"),
            }
        }
    }
    let src = area_of(&app, |c| *c == OnClick::Up(r.join("src/one"))).expect("src/ is there");
    mouse_at(&mut app, src, PRESS);
    assert_eq!((app.cwd.clone(), app.focused().unwrap().name.clone()), (r.join("src"), "one".into()), "there, on the folder it came from");
    // too narrow for all of it: the … opens the jump list
    app.go_to(&deep);
    app.turn = None;
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let dots = area_of(&app, |c| *c == OnClick::Jump).expect("cut");
    assert_eq!(term.backend().buffer()[(dots.x, dots.y)].symbol(), "…");
    mouse_at(&mut app, dots, PRESS);
    assert!(matches!(app.mode, Mode::History(_)));
}

#[test]
fn key_hints_can_be_clicked_and_what_removes_is_red() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let press = |c: char| move |x: &OnClick| matches!(x, OnClick::Key(k, _) if k.code == KeyCode::Char(c));
    screen(&mut app);
    let commands = area_of(&app, press(':')).expect("the : hint");
    mouse_at(&mut app, commands, PRESS);
    assert!(matches!(app.mode, Mode::Command));
    app.on_key(key(KeyCode::Esc));
    // selected: D trash, red under the mouse
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("beta.rs"));
    screen(&mut app);
    let trash = area_of(&app, press('D')).expect("the D hint");
    assert_eq!(app.clickable(trash.x, trash.y), Some((trash, true)));
    mouse_at(&mut app, trash, PRESS);
    assert!(matches!(app.mode, Mode::Confirm { .. }), "asks as the key does");
    screen(&mut app);
    // cancelled, then answered with a click
    let cancel = area_of(&app, |c| matches!(c, OnClick::Key(k, false) if k.code == KeyCode::Esc)).unwrap();
    mouse_at(&mut app, cancel, PRESS);
    assert!(matches!(app.mode, Mode::Normal) && app.pending == 0);
    app.last_weighty = None;
    app.on_key(ch('D'));
    screen(&mut app);
    let yes = area_of(&app, press('y')).unwrap();
    mouse_at(&mut app, yes, PRESS);
    settle(&mut app);
    assert!(!r.join("alpha.txt").exists() && !r.join("beta.rs").exists());
    // undone with a click, too
    screen(&mut app);
    let hint = area_of(&app, |c| *c == OnClick::UndoList).expect("the undo hint");
    mouse_at(&mut app, hint, PRESS);
    assert!(app.undo_view.is_some() && app.undo.len() == 1, "only looked at");
    screen(&mut app);
    let undo = area_of(&app, |c| *c == OnClick::Undo).expect("in the popup");
    mouse_at(&mut app, undo, PRESS);
    settle(&mut app);
    assert!(r.join("alpha.txt").exists() && r.join("beta.rs").exists());
}

#[test]
fn deleting_for_good_takes_the_key() {
    let (d, mut app) = fixture();
    app.selection.insert(root(&d).join("alpha.txt"));
    app.on_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
    let text = screen(&mut app);
    assert!(matches!(app.mode, Mode::Confirm { .. }) && text.contains("for good"), "{text}");
    assert_eq!(app.hits.areas.iter().filter(|(r, _)| r.y == 19).count(), 1, "only to cancel");
}

#[test]
fn the_footer_names_the_jump_list_with_its_key() {
    let (_d, mut app) = fixture();
    let text = screen(&mut app);
    assert!(text.contains("` go to"), "{text}");
    let hint = area_of(&app, |c| matches!(c, OnClick::Key(k, _) if k.code == KeyCode::Char('`'))).unwrap();
    mouse_at(&mut app, hint, PRESS);
    assert!(matches!(app.mode, Mode::History(_)));
    // another keyboard, another key
    let (_d, mut app) = fixture();
    app.jump_key = '^';
    let text = screen(&mut app);
    assert!(text.contains("^ go to"), "{text}");
}

#[test]
fn alt_down_opens_the_jump_list() {
    let alt = |c| KeyEvent::new(c, KeyModifiers::ALT);
    let (_d, mut app) = fixture();
    let at = app.cursor;
    app.on_key(alt(KeyCode::Down));
    assert!(matches!(app.mode, Mode::History(_)));
    assert_eq!(app.cursor, at);
    app.on_key(alt(KeyCode::Down));
    assert!(matches!(app.mode, Mode::History(_)), "held: stays open");
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    // while reading a file: as ` does
    let opens = |k: KeyEvent| {
        let (d, mut app) = fixture();
        app.go_to_item(&root(&d).join("alpha.txt"));
        app.reading = true;
        app.on_key(k);
        matches!(app.mode, Mode::History(_))
    };
    assert_eq!(opens(alt(KeyCode::Down)), opens(ch('`')));
    // the vim keys
    let (_d, mut app) = fixture_with(Config { keys: "vim".into(), ..Config::default() });
    app.on_key(alt(KeyCode::Char('j')));
    assert!(matches!(app.mode, Mode::History(_)));
}

/// The footer's row, 180 wide.
fn footer(app: &mut App) -> String {
    screen(app).chars().skip(180 * 19).collect()
}

#[test]
fn work_of_a_command_shows_in_the_footer_and_stops() {
    use std::sync::atomic::Ordering::Relaxed;
    let (_d, mut app) = fixture();
    let work = |label: &str| crate::work::Work { label: label.into(), ..Default::default() };
    // no total: how many files so far
    let first = app.begin(work("Looking for duplicates in photos"));
    first.0.files.store(1234, Relaxed);
    let text = footer(&mut app);
    assert!(text.contains("Looking for duplicates in photos · 1,234 files") || text.contains("Looking for duplicates in photos · 1 234 files") || text.contains("1234 files"), "{text}");
    assert!(text.contains("ctrl-c stop"), "{text}");
    // with one: percent; an even pace: the time left
    drop(first);
    let began = Instant::now() - Duration::from_secs(30);
    let snap = app.begin(crate::work::Work { total: 4000.into(), done: 1000.into(), steady: true, started: began, ..work("Snapshot of photos") });
    let eject = app.begin(crate::work::Work { can_stop: false, ..work("Ejecting STICK") });
    let text = footer(&mut app);
    assert!(text.contains("Snapshot of photos") && text.contains(" 25%") && text.contains("~2min left") && text.contains("1 more"), "{text}");
    // Ctrl+C, or a click, stops the one shown; then it is over
    let stop = app.hits.stop;
    assert_eq!(app.clickable(stop.x, stop.y), Some((stop, true)));
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(snap.0.stopped() && !eject.0.stopped());
    drop(snap);
    app.tick();
    let text = footer(&mut app);
    assert!(text.contains("Ejecting STICK") && !text.contains("ctrl-c"), "can't be stopped: {text}");
    assert!(!app.can_stop());
    drop(eject);
    app.tick();
    assert!(app.works.is_empty() && !footer(&mut app).contains("Ejecting"));
}

#[test]
fn a_snapshot_is_work_and_ends() {
    let (d, mut app) = fixture();
    app.write_snapshot();
    assert_eq!(app.works.len(), 1);
    let t = Instant::now();
    while !app.works.is_empty() {
        assert!(t.elapsed() < Duration::from_secs(5), "over");
        app.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(std::fs::read_dir(root(&d)).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".ncdu.json")));
}

/// What is struck out on the screen.
fn struck(app: &mut App) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(180, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, app)).unwrap();
    term.backend().buffer().content.iter().filter(|c| c.modifier.contains(ratatui::style::Modifier::CROSSED_OUT)).map(|c| c.symbol()).collect()
}

#[test]
fn undo_shows_the_queue_and_strikes_out_what_it_undid() {
    let (d, mut app) = fixture_with(Config { transitions: true, ..Config::default() });
    let r = root(&d);
    for i in 1..=7 {
        app.send(Request::Create { path: r.join(format!("new-{i}")), dir: true });
        settle(&mut app);
    }
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("new-7").exists());
    let text = screen(&mut app);
    assert!(text.contains("Undo (6)") && text.contains("new-6") && !text.contains("New folder new-1 "), "its end: {text}");
    // struck out from the right, bit by bit
    let label = app.redo.last().unwrap().label.clone();
    let at = |app: &mut App, ms: u64| {
        let v = app.undo_view.as_mut().expect("shown");
        v.done = Some((v.done.unwrap().0, Instant::now() - Duration::from_millis(ms)));
        struck(app)
    };
    let half = at(&mut app, 250);
    assert!(!half.is_empty() && half.len() < label.len() && label.ends_with(&half), "{half}");
    assert_eq!(at(&mut app, 600), label);
    // again: the next one, in its place
    app.on_key(ch('U'));
    settle(&mut app);
    let next = app.redo.last().unwrap().label.clone();
    assert!(next.ends_with("new-6") && at(&mut app, 2000) == next);
    // redo: back in the queue, the strike gone; below it the next to redo
    app.on_key(ch('Y'));
    settle(&mut app);
    assert!(r.join("new-6").exists());
    assert_eq!(at(&mut app, 2000), label);
    // another key closes it and does what it does
    let c = app.cursor;
    app.on_key(key(KeyCode::Down));
    assert!(app.undo_view.is_none() && app.cursor != c);
    // left alone it goes
    app.on_key(ch('U'));
    settle(&mut app);
    app.tick();
    assert!(app.undo_view.is_some());
    app.undo_view.as_mut().unwrap().touched = Instant::now() - Duration::from_secs(5);
    app.tick();
    assert!(app.undo_view.is_none());
}

#[test]
fn a_refused_undo_stays_in_the_queue_until_forgotten() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.send(Request::Create { path: r.join("first"), dir: true });
    app.send(Request::Rename { pairs: vec![(r.join("alpha.txt"), r.join("omega.txt"))] });
    settle(&mut app);
    // the name is taken again: it can't go back
    std::fs::write(r.join("alpha.txt"), "another").unwrap();
    app.on_key(ch('U'));
    settle(&mut app);
    assert_eq!(app.undo.len(), 2, "still there");
    assert_eq!(std::fs::read_to_string(r.join("alpha.txt")).unwrap(), "another");
    let text = screen(&mut app);
    assert!(text.contains("bksp forget it") && struck(&mut app).is_empty(), "{text}");
    // it waits, with the reason
    app.undo_view.as_mut().unwrap().touched = Instant::now() - Duration::from_secs(60);
    app.tick();
    assert!(app.undo_view.is_some());
    // the way free: tried again
    std::fs::remove_file(r.join("alpha.txt")).unwrap();
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(r.join("alpha.txt").exists() && app.undo.len() == 1);
    // or forgotten: only the entry goes, and the folder shown stays
    app.on_key(ch('Y'));
    settle(&mut app);
    std::fs::write(r.join("alpha.txt"), "another").unwrap();
    app.on_key(ch('U'));
    settle(&mut app);
    app.on_key(key(KeyCode::Backspace));
    assert_eq!((app.undo.len(), app.cwd.clone()), (1, r.clone()));
    assert!(r.join("omega.txt").exists() && r.join("alpha.txt").exists());
    app.on_key(ch('U'));
    settle(&mut app);
    assert!(!r.join("first").exists(), "the one before");
}

#[test]
fn select_missing_takes_a_snapshot_and_the_selection() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for (p, text) in [("drive/a/one.jpg", "first"), ("drive/a/two.jpg", "the second"), ("drive/b/three.jpg", "a third one"), ("new/kept.jpg", "a third one")] {
        std::fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
        std::fs::write(r.join(p), text).unwrap();
    }
    let snap = r.join("new/drive.ncdu.json");
    crate::snapshot::write(&r.join("drive"), &snap, &mut |_| {}).unwrap();
    let c = crate::collection::the(&d.path().join("side/collections"));
    let run = |app: &mut App| -> Vec<String> {
        app.cmd.run = None;
        app.select_missing(crate::missing::Want::Missing);
        let t = Instant::now();
        while app.cmd.run.is_none() {
            assert!(t.elapsed() < Duration::from_secs(5), "{:?}", app.message);
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
        if app.cmd_output_shown() {
            app.on_key(key(KeyCode::Esc));
        }
        app.cmd.run.as_ref().unwrap().lines.clone()
    };
    // in the snapshot, which lies in the folder beside: all of it, though a row is focused
    app.go_to_item(&snap);
    settle(&mut app);
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(app.archive.as_deref(), Some(snap.as_path()));
    app.open_panel(&r.join("new"));
    settle(&mut app);
    let lines = run(&mut app);
    assert!(lines[0].starts_with("2 of 3 files"), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with("  a/  (all 2 files")), "{lines:?}");
    assert_eq!(app.selection.iter().cloned().collect::<Vec<_>>(), [snap.join("a/one.jpg"), snap.join("a/two.jpg")]);
    assert!(app.has_selection_below(&snap.join("a")) && !app.has_selection_below(&snap.join("b")), "the dots lead there");
    assert_eq!(crate::collection::count(&c), 0, "the collection is left alone");
    // only what is selected
    app.selection = [snap.join("b")].into();
    let lines = run(&mut app);
    assert!(lines[0].starts_with("Nothing missing: all 1 file "), "{lines:?}");
    app.selection.clear();
    // selected on the other side: only in that
    std::fs::create_dir_all(r.join("new/inbox")).unwrap();
    app.selection.insert(r.join("new/inbox"));
    let lines = run(&mut app);
    assert!(lines[0].starts_with("3 of 3 files") && lines[0].contains("nowhere in the 1 selected in "), "{lines:?}");
    app.selection.clear();
    // something else selected while it runs: kept
    app.select_missing(crate::missing::Want::Missing);
    app.selection.insert(snap.join("b"));
    let t = Instant::now();
    while !app.cmd_output_shown() {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert_eq!(app.selection.iter().collect::<Vec<_>>(), [&snap.join("b")]);
    app.on_key(key(KeyCode::Esc));
    app.selection.clear();
    // the other way: real files
    app.go_to(&r.join("new"));
    settle(&mut app);
    std::fs::write(r.join("new/fresh.jpg"), "new since then").unwrap();
    app.open_panel(&snap.join("a"));
    settle(&mut app);
    run(&mut app);
    assert_eq!(app.selection.iter().cloned().collect::<Vec<_>>(), [r.join("new/fresh.jpg"), r.join("new/kept.jpg")]);
}

#[test]
fn select_doubles_selects_what_is_there_too() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for (p, text) in [("here/sub/one.jpg", "same in both"), ("here/two.jpg", "only here"), ("there/renamed.jpg", "same in both")] {
        std::fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
        std::fs::write(r.join(p), text).unwrap();
    }
    app.go_to(&r.join("here"));
    settle(&mut app);
    app.open_panel(&r.join("there"));
    settle(&mut app);
    app.on_key(ch(':'));
    for c in "select_doubles".chars() {
        app.on_key(ch(c));
    }
    app.on_key(key(KeyCode::Enter));
    let t = Instant::now();
    while app.selection.is_empty() {
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", app.message);
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert_eq!(app.selection.iter().collect::<Vec<_>>(), [&r.join("here/sub/one.jpg")]);
    let (said, ..) = app.message.clone().unwrap();
    assert!(said.starts_with("1 of 2 files") && said.contains("also in"), "{said}");
}

#[test]
fn drawing_stays_quick_with_a_huge_selection() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for i in 0..60 {
        std::fs::create_dir(r.join(format!("d{i}"))).unwrap();
    }
    app.reload();
    settle(&mut app);
    app.selection = (0..100_000).map(|i| r.join(format!("d{}/sub{}/{i}.jpg", i % 60, i % 700))).collect();
    footer(&mut app);
    // (the quickest of a few: a busy machine makes some slow)
    let one = (0..5)
        .map(|_| {
            let t = Instant::now();
            footer(&mut app);
            t.elapsed()
        })
        .min()
        .unwrap();
    println!("a frame with 100,000 selected: {} ms", one.as_millis());
    assert!(one < Duration::from_millis(1000), "{one:?}");
}

#[test]
fn ctrl_c_stops_work_wherever_the_footer_says_so() {
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    for (what, open) in [("the list", None), ("the jump list", Some('`')), ("the command panel", Some(':')), ("a search", Some('/')), ("a prompt", Some('N'))] {
        let (_d, mut app) = fixture();
        let doing = app.begin(crate::work::Work { label: "Looking for missing files".into(), ..Default::default() });
        if let Some(c) = open {
            app.on_key(ch(c));
        }
        let text = footer(&mut app);
        assert!(text.contains("ctrl-c stop"), "{what}: {text}");
        let mode = std::mem::discriminant(&app.mode);
        app.on_key(ctrl_c);
        assert!(doing.0.stopped(), "{what}");
        assert_eq!(std::mem::discriminant(&app.mode), mode, "{what} stays");
        // said until it is over, and no longer offered
        let text = footer(&mut app);
        assert!(text.contains("Stopping: Looking for missing files") && !text.contains("ctrl-c stop"), "{what}: {text}");
    }
    // where it copies text it isn't offered; a click stops
    let (d, mut app) = fixture();
    app.go_to_item(&root(&d).join("alpha.txt"));
    let doing = app.begin(crate::work::Work::default());
    app.reading = true;
    app.on_key(key(KeyCode::Right));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Edit(_)));
    assert!(!footer(&mut app).contains("ctrl-c stop"));
    app.on_key(ctrl_c);
    assert!(!doing.0.stopped());
    footer(&mut app);
    let stop = app.hits.stop;
    mouse_at(&mut app, stop, PRESS);
    assert!(doing.0.stopped());
}

/// The rows of a collection: `[folder]` lines, then file names.
fn group_rows(app: &App) -> Vec<String> {
    (0..app.view.len()).map(|r| app.group_at(r).map_or_else(|| app.row(r).unwrap().name.clone(), |g| format!("[{}]", g.name))).collect()
}

#[test]
fn a_collection_lists_folder_by_folder_and_says_what_is_in_a_snapshot() {
    let (d, mut app) = fixture();
    let r = root(&d);
    for p in ["drive/b/01.mp3", "drive/b/02.mp3", "drive/a/01.mp3", "drive/a/10.mp3", "drive/a/deep/09.mp3", "drive/00.mp3"] {
        std::fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
        std::fs::write(r.join(p), "twelve bytes").unwrap();
    }
    let snap = r.join("drive/old.ncdu.json");
    crate::snapshot::write(&r.join("drive/a"), &snap, &mut |_| {}).unwrap();
    let c = crate::collection::the(&d.path().join("side/collections"));
    let paths = ["00.mp3", "b/01.mp3", "a/01.mp3", "b/02.mp3", "a/10.mp3", "a/deep/09.mp3", "old.ncdu.json/01.mp3"].map(|p| r.join("drive").join(p));
    crate::collection::write(&c, &paths).unwrap();
    app.go_to(&r.join("src"));
    settle(&mut app);
    app.open_collection();
    settle(&mut app);
    assert_eq!(group_rows(&app), ["[drive/a/deep]", "09.mp3", "[drive/a]", "01.mp3", "10.mp3", "[drive/b]", "01.mp3", "02.mp3", "[drive/old.ncdu.json]", "01.mp3", "[drive]", "00.mp3"].map(|s| s.replace("[drive/", "[").replace("[drive]", "[.]")));
    // the record in the snapshot: not gone, its size known
    let e = app.entries.iter().find(|e| e.path == snap.join("01.mp3")).unwrap();
    assert_eq!((e.broken, e.size, e.inside), (false, 12, Some("in a snapshot")));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 14)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("(in a snapshot)") && screen.contains("by path") && screen.contains("drive/ "), "{screen}");
    assert!(screen.contains("▾ b/  2 files") && !screen.contains("drive/b/"), "the shared folder only in the title: {screen}");
    // the cursor goes on from the row taken out, not to another of the same name
    app.cursor = 6;
    app.on_key(ch('X'));
    settle(&mut app);
    assert_eq!(app.focused().unwrap().path, r.join("drive/b/02.mp3"));
    app.cursor = 8;
    app.reload();
    settle(&mut app);
    assert_eq!(app.cursor, 8);
    // Esc: the filter, the selection, then out
    app.set_filter("mp3".into());
    app.selection.insert(r.join("drive/00.mp3"));
    for _ in 0..2 {
        app.on_key(key(KeyCode::Esc));
    }
    assert!(app.filter.is_empty() && app.selection.is_empty() && app.collection.is_some());
    // (← never leaves: on a collapsed folder line it says what does; in a plain list too)
    app.cursor = 0;
    for _ in 0..3 {
        app.on_key(key(KeyCode::Left));
    }
    assert!(app.collection.is_some() && app.message.as_ref().is_some_and(|m| m.0.contains("Esc leaves")), "{:?}", app.message);
    app.sort.key = listing::SortKey::Size;
    app.rebuild(None);
    app.on_key(key(KeyCode::Left));
    assert!(app.collection.is_some());
    assert!(footer(&mut app).contains("esc leave"));
    app.on_key(key(KeyCode::Esc));
    settle(&mut app);
    assert_eq!(app.cwd, r.join("src"));
    assert_eq!(crate::collection::count(&c), 6, "it keeps what it holds");
}

#[test]
#[cfg(not(windows))]
fn the_jump_list_says_which_drives_have_an_index_and_adds_one() {
    let (d, mut app) = fixture();
    let disk = |n: &str| crate::drives::Drive { root: d.path().join(n), label: n.into(), fs: "vfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: n == "BUILTIN" };
    for n in ["BUILTIN", "ONE", "TWO"] {
        std::fs::create_dir_all(d.path().join(n).join("sub")).unwrap();
    }
    let one = d.path().join("ONE");
    app.on_msg(Msg::Drives(vec![disk("BUILTIN"), disk("ONE"), disk("TWO")]));
    app.indexable = vec![d.path().join("BUILTIN"), one.clone()];
    backtick(&mut app);
    let row = |app: &mut App, name: &str| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(180, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        screen_row(&term, name)
    };
    assert!(row(&mut app, "ONE").contains("(add index)  "), "{}", row(&mut app, "ONE"));
    assert!(row(&mut app, "ONE").contains(" free"), "beside its free space");
    assert!(!row(&mut app, "TWO").contains("index") && !row(&mut app, "BUILTIN").contains("index"), "only where one can be made, and helps");
    // a click on it, and Ctrl+X, ask for one (this drive has no device: said)
    let at = app.hits.areas.iter().find(|(_, c)| matches!(c, OnClick::Index(p) if *p == one)).unwrap().0;
    mouse_at(&mut app, at, PRESS);
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("ONE: can't tell")), "{:?}", app.message);
    assert!(matches!(app.mode, Mode::History(_)), "the list stays open");
    app.message = None;
    while app.jump_focused().is_none_or(|r| r.path != one) {
        app.on_key(key(KeyCode::Down));
    }
    assert!(footer(&mut app).contains("ctrl-x add index"), "{}", footer(&mut app));
    app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains("ONE: can't tell")), "{:?}", app.message);
    // with one, counted to its end
    app.sizes.attach_index(one.clone(), d.path().join("side-one.gz"));
    let t = Instant::now();
    while app.sizes.index_state(&one).is_none() {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    app.sizes.count_all(&one);
    while app.index_note(&one) != Some(("indexed", false)) {
        assert!(matches!(app.index_note(&one), Some(("indexing…", false))) && t.elapsed() < Duration::from_secs(5), "{:?}", app.index_note(&one));
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = screen(&mut app);
    assert!(text.contains("(indexed)  "), "{text}");
}

/// A collection of two albums and a file elsewhere, opened.
fn albums() -> (tempfile::TempDir, App, PathBuf) {
    let (d, mut app) = fixture();
    let r = root(&d).join("music");
    let paths = ["Jazz/Blue/01.mp3", "Jazz/Blue/02.mp3", "Rap/Kiz/01.mp3", "Rap/Kiz/02.mp3", "Rap/Kiz/03.mp3", "Rap/Solo/01.mp3"].map(|p| r.join(p));
    for p in &paths {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "song").unwrap();
    }
    // (in the album's folder, but not collected)
    std::fs::write(r.join("Rap/Kiz/cover.jpg"), "not collected").unwrap();
    let c = crate::collection::the(&d.path().join("side/collections"));
    crate::collection::write(&c, &paths).unwrap();
    app.open_collection();
    settle(&mut app);
    (d, app, r)
}

#[test]
fn a_folder_line_selects_and_collapses_its_files() {
    let (_d, mut app, r) = albums();
    let all = ["[Jazz/Blue]", "01.mp3", "02.mp3", "[Rap/Kiz]", "01.mp3", "02.mp3", "03.mp3", "[Rap/Solo]", "01.mp3"];
    assert_eq!(group_rows(&app), all);
    let space = |app: &mut App| app.on_key(key(KeyCode::Char(' ')));
    // space: all its files, and on to the next folder line; again: none
    space(&mut app);
    assert_eq!(app.selection.iter().cloned().collect::<Vec<_>>(), [r.join("Jazz/Blue/01.mp3"), r.join("Jazz/Blue/02.mp3")]);
    assert_eq!(app.cursor, 3);
    app.cursor = 0;
    space(&mut app);
    assert!(app.selection.is_empty());
    // one selected: the line says so, also collapsed; the rest of it with space
    app.cursor = 4;
    space(&mut app);
    app.on_key(key(KeyCode::Left));
    assert_eq!(app.cursor, 3, "from a file to its folder line");
    app.on_key(key(KeyCode::Left));
    assert_eq!(group_rows(&app), ["[Jazz/Blue]", "01.mp3", "02.mp3", "[Rap/Kiz]", "[Rap/Solo]", "01.mp3"]);
    assert_eq!(app.cursor, 3);
    let text = screen(&mut app);
    assert!(text.contains("▸ Rap/Kiz/  1 of 3 selected") && text.contains("6 in 3 folders"), "{text}");
    space(&mut app);
    assert_eq!(app.selection.len(), 3);
    app.on_key(key(KeyCode::Esc));
    // → opens it again, then goes to its first file
    app.cursor = 3;
    app.on_key(key(KeyCode::Right));
    assert_eq!((group_rows(&app).len(), app.cursor), (all.len(), 3));
    app.on_key(key(KeyCode::Right));
    assert_eq!(app.cursor, 4);
    // collapsed under the cursor (from one of its files): on its line
    app.cursor = 5;
    app.collapsed.insert(r.join("Rap/Kiz"));
    app.rebuild(None);
    assert_eq!(app.cursor, 3);
    // Shift+↓ over a collapsed line takes its files
    app.cursor = 2;
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    assert_eq!(app.selection.len(), 4);
    // another order: a flat list, nothing hidden; back: as it was
    app.selection.clear();
    app.sort.key = listing::SortKey::Size;
    app.rebuild(None);
    assert_eq!((app.view.len(), app.groups.len()), (6, 0));
}

#[test]
fn shift_a_then_left_collapses_all() {
    let (_d, mut app, _) = albums();
    app.cursor = 5;
    app.on_key(ch('A'));
    assert_eq!(app.selection.len(), 6);
    app.on_key(key(KeyCode::Left));
    assert_eq!(group_rows(&app), ["[Jazz/Blue]", "[Rap/Kiz]", "[Rap/Solo]"]);
    assert_eq!((app.cursor, app.selection.len()), (1, 6));
    // once more: not out by accident
    app.on_key(key(KeyCode::Left));
    assert!(app.collection.is_some());
    // A again: none, those in collapsed groups too
    app.on_key(ch('A'));
    assert!(app.selection.is_empty());
    app.on_key(ch('A'));
    app.on_key(key(KeyCode::Right));
    assert_eq!(group_rows(&app).len(), 9, "→ opens all");
    app.on_key(key(KeyCode::Esc));
    assert!(app.selection.is_empty() && app.collection.is_some());
}

#[test]
fn a_folder_line_is_its_collected_files_never_the_folder() {
    let (d, mut app, r) = albums();
    let c = crate::collection::the(&d.path().join("side/collections"));
    app.cursor = 3;
    assert!(app.focused().is_none());
    assert_eq!(app.targets(), ["01.mp3", "02.mp3", "03.mp3"].map(|n| r.join("Rap/Kiz").join(n)));
    // its preview is the folder
    assert_eq!(app.preview_entry().unwrap().path, r.join("Rap/Kiz"));
    // F2, quick edit, … don't take the folder for the item
    app.on_key(key(KeyCode::F(2)));
    assert!(!matches!(&app.mode, Mode::Input { target: Some(p), .. } if *p == r.join("Rap/Kiz")));
    app.mode = Mode::Normal;
    // D asks, and takes the files only
    app.on_key(ch('D'));
    let Mode::Confirm { question, request: Request::Trash { paths }, .. } = &app.mode else { panic!("no question") };
    assert!(question.contains('3') && paths.len() == 3, "{question}");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(r.join("Rap/Kiz/cover.jpg").exists() && !r.join("Rap/Kiz/01.mp3").exists());
    app.on_key(ch('U'));
    settle(&mut app);
    // even one file: asked
    app.cursor = group_rows(&app).iter().position(|g| g == "[Rap/Solo]").unwrap();
    app.on_key(ch('D'));
    assert!(matches!(app.mode, Mode::Confirm { .. }));
    app.on_key(key(KeyCode::Esc));
    // X: out of the collection, the files stay
    app.cursor = 3;
    app.on_key(ch('X'));
    settle(&mut app);
    assert_eq!(crate::collection::count(&c), 3);
    assert!(r.join("Rap/Kiz/01.mp3").exists());
    assert_eq!(app.group_at(app.cursor).unwrap().name, "Rap/Solo", "on the next");
}

#[test]
fn the_filter_finds_folders_and_what_is_collapsed() {
    let (_d, mut app, _) = albums();
    app.set_filter("kiz".into());
    let on = |app: &App| -> Vec<usize> { (0..app.view.len()).filter(|&r| app.is_match(r)).collect() };
    assert_eq!(on(&app), [3, 4, 5, 6], "the folder with its files");
    app.on_key(ch('A'));
    assert_eq!(app.selection.len(), 3);
    app.selection.clear();
    app.set_filter(String::new());
    // a match in a collapsed group: its line; space takes the match only
    app.collapsed.insert(app.groups[1].dir.clone());
    app.rebuild(None);
    app.set_filter("03".into());
    assert_eq!(on(&app), [3]);
    assert!(screen(&mut app).contains("1 match"));
    app.cursor = 3;
    app.on_key(key(KeyCode::Char(' ')));
    assert_eq!(app.selection.len(), 1);
}

#[test]
fn reading_passes_over_folder_lines() {
    let (_d, mut app, _) = albums();
    app.cursor = 2;
    app.reading = true;
    app.move_cursor(1);
    assert_eq!(app.cursor, 4);
    app.move_cursor(-1);
    assert_eq!(app.cursor, 2);
    app.cursor = 1;
    app.move_cursor(-1);
    assert_eq!(app.cursor, 1, "nothing before it");
}

#[test]
fn the_collection_is_by_folder_in_the_other_list_too() {
    let (_d, mut app, r) = albums();
    app.collapsed.insert(r.join("Jazz/Blue"));
    app.rebuild(None);
    // on the second album's 01 (three have that name)
    app.cursor = group_rows(&app).iter().position(|g| g == "[Rap/Kiz]").unwrap() + 1;
    app.open_panel(&r);
    settle(&mut app);
    app.swap_panel();
    settle(&mut app);
    assert!(app.panel.as_ref().is_some_and(|p| groups::named_collection(&p.dir)) && app.cwd == r);
    app.across_shot = None;
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 24)).unwrap();
    app.cfg.transitions = false;
    let mut draw = |app: &mut App| {
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let b = term.backend().buffer();
        b.content().chunks(b.area.width as usize).map(|l| l.iter().map(|c| c.symbol()).collect::<String>()).collect::<Vec<_>>().join("\n")
    };
    let text = draw(&mut app);
    for want in ["▸ Jazz/Blue/  2 files", "▾ Rap/Kiz/  3 files", "▾ Rap/Solo/  1 file", "C add to the collection"] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert!(!text.contains("move →"), "{text}");
    app.selection.insert(r.join("Rap/Kiz/02.mp3"));
    assert!(draw(&mut app).contains("Rap/Kiz/  1 of 3 selected"));
    app.selection.clear();
    // back in it: on the same row
    app.swap_panel();
    settle(&mut app);
    assert_eq!(app.focused().unwrap().path, r.join("Rap/Kiz/01.mp3"));
    // a folder line under the cursor stays, too
    app.cursor = group_rows(&app).iter().position(|g| g == "[Rap/Solo]").unwrap();
    app.swap_panel();
    settle(&mut app);
    app.swap_panel();
    settle(&mut app);
    assert_eq!(app.group_at(app.cursor).unwrap().name, "Rap/Solo");
}

#[test]
fn alt_c_collects_and_with_shift_adds() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let c = crate::collection::the(&d.path().join("side/collections"));
    let held = || crate::collection::read(&c).unwrap_or_default();
    let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
    app.selection.insert(r.join("alpha.txt"));
    assert!(footer(&mut app).contains("alt-c collect"));
    app.on_key(alt('c'));
    settle(&mut app);
    assert_eq!(held(), [r.join("alpha.txt")]);
    // with Shift: added, however the terminal says Shift; right after another command too
    app.last_weighty = Some(("trash", Instant::now()));
    app.selection.insert(r.join("beta.rs"));
    app.on_key(alt('C'));
    app.selection.insert(r.join("src/main.rs"));
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT | KeyModifiers::SHIFT));
    settle(&mut app);
    assert_eq!(held().len(), 3);
    // the vim keys: the same; reading goes on
    app.cfg.keys = "vim".into();
    app.reading = true;
    app.selection.insert(r.join("beta.rs"));
    app.on_key(alt('c'));
    settle(&mut app);
    assert!(app.reading);
    assert_eq!(held(), [r.join("beta.rs")]);
    app.reading = false;
    // in the search: its hits, and the search stays, nothing typed into it
    app.start_search();
    type_text(&mut app, "main");
    wait_search(&mut app);
    app.on_key(alt('C'));
    settle(&mut app);
    assert!(matches!(&app.mode, Mode::Search(s) if s.input.text() == "main"));
    assert_eq!(held(), [r.join("beta.rs"), r.join("src/main.rs")]);
    app.on_key(alt('c'));
    settle(&mut app);
    assert_eq!(held(), [r.join("src/main.rs")]);
}

#[test]
fn c_on_one_item_copies_it_as_its_next_version() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let asked = |app: &App| match &app.mode {
        Mode::Input { kind: InputKind::Duplicate, input, .. } => input.text(),
        _ => String::new(),
    };
    std::fs::write(r.join("script-v02.md"), "two").unwrap();
    std::fs::create_dir_all(r.join("take-v1/a")).unwrap();
    std::fs::write(r.join("take-v1/a/b.txt"), "b").unwrap();
    let on = |app: &mut App, name: &str| {
        app.load_dir(&r, Some(name));
        settle(app);
        assert_eq!(app.focused().unwrap().name, name);
    };
    on(&mut app, "script-v02.md");
    assert!(footer(&mut app).contains("C copy as"), "{}", footer(&mut app));
    app.on_key(ch('C'));
    assert_eq!(asked(&app), "script-v03.md");
    let s = screen_text(&mut app);
    assert!(s.contains("Copy script-v02.md as") && s.contains("copy elsewhere"), "{s}");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("script-v03.md")).unwrap(), "two");
    assert!(r.join("script-v02.md").exists());
    assert_eq!(app.focused().unwrap().name, "script-v03.md", "the cursor is on the new one");
    // v03 is there: the next free one
    on(&mut app, "script-v02.md");
    app.on_key(ch('C'));
    assert_eq!(asked(&app), "script-v04.md");
    // Tab: elsewhere, the places as before
    app.on_key(key(KeyCode::Tab));
    assert!(matches!(&app.mode, Mode::History(h) if h.send.as_ref().is_some_and(|s| !s.moving && s.sources == [r.join("script-v02.md")])));
    app.on_key(key(KeyCode::Esc));
    // a folder, with what is in it
    on(&mut app, "take-v1");
    app.on_key(ch('C'));
    assert_eq!(asked(&app), "take-v2");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(r.join("take-v2/a/b.txt")).unwrap(), "b");
    // a selection: where, as before
    on(&mut app, "script-v02.md");
    app.on_key(ch(' '));
    app.on_key(ch('C'));
    assert!(matches!(&app.mode, Mode::History(_)));
    app.on_key(key(KeyCode::Esc));
    app.selection.clear();
    // reading: the file stays shown, and reading goes on
    on(&mut app, "script-v02.md");
    app.reading = true;
    app.on_key(ch('C'));
    assert_eq!(asked(&app), "script-v04.md");
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && matches!(app.mode, Mode::Normal));
    app.reading = false;
    // from the search: the hit, and back in the search
    app.start_search();
    type_text(&mut app, "v02");
    wait_search(&mut app);
    app.on_key(ch('C'));
    settle(&mut app);
    assert_eq!(asked(&app), "script-v04.md");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert!(r.join("script-v04.md").exists());
    assert!(matches!(app.mode, Mode::Search(_)));
    app.on_key(key(KeyCode::Esc));
    settle(&mut app);
    // two panels: C copies there, Alt+D beside it
    app.open_panel(&r.join("src"));
    on(&mut app, "script-v02.md");
    app.on_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT));
    assert_eq!(asked(&app), "script-v05.md");
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('C'));
    settle(&mut app);
    assert!(r.join("src/script-v02.md").exists());
}

#[test]
fn selected_text_in_a_prompt_has_no_bar_cursor() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let bar = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        assert!(term.backend().buffer().content().iter().all(|c| !c.modifier.intersects(ratatui::style::Modifier::SLOW_BLINK | ratatui::style::Modifier::RAPID_BLINK)));
        let s = format!("{:?}", term.backend());
        assert!(s.contains("cursor: true") != s.contains("cursor: false"), "{s}");
        s.contains("cursor: true")
    };
    app.load_dir(&r, Some("alpha.txt"));
    settle(&mut app);
    app.on_key(ch('C'));
    assert!(!bar(&mut app), "( (2) is selected)");
    app.on_key(key(KeyCode::Right));
    assert!(bar(&mut app), "an arrow drops the selection: the bar is back");
    app.on_key(key(KeyCode::Esc));
    // not in the search behind it either
    app.start_search();
    type_text(&mut app, "alpha");
    wait_search(&mut app);
    assert!(bar(&mut app));
    app.on_key(ch('C'));
    settle(&mut app);
    assert!(matches!(app.mode, Mode::Input { .. }) && !bar(&mut app));
    app.on_key(ch('x'));
    assert!(bar(&mut app), "typed over it");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    settle(&mut app);
    // names with nothing in common: the empty field has its bar
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("beta.rs"));
    app.on_key(ch('N'));
    assert!(matches!(&app.mode, Mode::Input { input, .. } if input.text().is_empty()) && bar(&mut app));
}

#[test]
fn quick_edit_starts_where_it_was_left() {
    let (d, mut app) = fixture();
    let r = root(&d);
    std::fs::write(r.join("long.txt"), (0..200).map(|i| format!("line {i}\n")).collect::<String>()).unwrap();
    let read = |app: &mut App, name: &str| {
        app.load_dir(&r, Some(name));
        settle(app);
        app.reading = true;
        screen_text(app);
        let t = Instant::now();
        while app.preview.as_ref().is_none_or(|p| p.path != r.join(name)) && t.elapsed() < Duration::from_secs(5) {
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
            app.tick();
            screen_text(app);
        }
        assert!(app.preview.as_ref().is_some_and(|p| p.path == r.join(name)), "previewed");
    };
    let at = |app: &App| match &app.mode {
        Mode::Edit(ed) => (ed.row, ed.col, ed.top),
        _ => panic!("editing"),
    };
    read(&mut app, "long.txt");
    app.start_edit();
    assert_eq!(at(&app), (0, 0, 0));
    for _ in 0..120 {
        app.on_key(key(KeyCode::Down));
    }
    app.on_key(key(KeyCode::End));
    screen_text(&mut app);
    let left = at(&app);
    assert!(left.0 == 120 && left.1 == 8 && left.2 > 60, "{left:?}");
    app.on_key(key(KeyCode::Esc));
    // right away, and after another file (whose cursor is its own)
    app.start_edit();
    assert_eq!(at(&app), left);
    app.on_key(key(KeyCode::Esc));
    read(&mut app, "alpha.txt");
    app.start_edit();
    assert_eq!(at(&app), (0, 0, 0));
    app.on_key(key(KeyCode::Esc));
    app.preview_scroll = None;
    read(&mut app, "long.txt");
    app.start_edit();
    assert_eq!(at(&app), left);
    app.on_key(key(KeyCode::Esc));
    // scrolled elsewhere on purpose: there; the cursor still in view: on it
    app.preview_scroll = Some((r.join("long.txt"), 10, 0));
    app.start_edit();
    assert_eq!(at(&app), (10, 0, 10));
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Esc));
    app.preview_scroll = Some((r.join("long.txt"), 8, 0));
    app.start_edit();
    assert_eq!(at(&app), (11, 0, 8));
    app.on_key(key(KeyCode::Esc));
    // the file is shorter now: its end
    app.preview_scroll = None;
    std::fs::write(r.join("long.txt"), "a\nb").unwrap();
    app.start_edit();
    assert_eq!(at(&app).0, 1);
}

#[test]
fn compare_two_selected_files_shows_their_differences() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let text = |last: &str| (0..60).map(|i| format!("line {i}\n")).collect::<String>() + last;
    std::fs::write(r.join("script-v02.md"), text("the old end\n")).unwrap();
    std::fs::write(r.join("script-v03.md"), text("the new end\n")).unwrap();
    let past = std::time::SystemTime::now() - Duration::from_secs(5400);
    std::fs::File::options().write(true).open(r.join("script-v02.md")).unwrap().set_modified(past).unwrap();
    app.reload();
    settle(&mut app);
    let done = |app: &mut App| {
        let t = Instant::now();
        while !matches!(&app.mode, Mode::Compare(c) if c.outcome.as_ref().is_some_and(|o| o.rows.iter().all(|r| c.diff_paths(r).is_none() || c.diffs.contains_key(&r.rel)))) {
            assert!(t.elapsed() < Duration::from_secs(5), "compared");
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
        screen_text(app)
    };
    // one alone: says what it needs
    app.selection.insert(r.join("script-v02.md"));
    app.start_compare();
    assert!(matches!(app.mode, Mode::Normal) && app.message.as_ref().is_some_and(|m| m.0.contains("two files")));
    app.selection.insert(r.join("script-v03.md"));
    assert!(crate::keymap::ACTIONS.iter().find(|a| a.name == "compare").unwrap().fits(&app.context()), "suggested");
    app.start_compare();
    let s = done(&mut app);
    for want in ["script-v02.md", "script-v03.md", "script-v02.md  1 old line ", "script-v03.md  1 new line ", "the old end", "the new end", "esc back"] {
        assert!(s.contains(want), "{want}: {s}");
    }
    assert!(matches!(&app.mode, Mode::Compare(c) if c.left.ends_with("script-v02.md")), "in list order");
    // the newer one green, on the right here; swapped, on the left
    let bar_of = |app: &mut App, text: &str| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 40)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        let y = (0..40).find(|&y| (0..110).map(|x| buf[(x, y)].symbol()).collect::<String>().contains(text)).unwrap();
        let ratatui::style::Color::Rgb(_, g, b) = buf[(2, y)].fg else { panic!("{text}") };
        if g > b { "green" } else { "blue" }
    };
    // the word replaced, and only that one, is struck through
    let struck = |app: &mut App| -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 40)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().filter(|c| c.modifier.contains(ratatui::style::Modifier::CROSSED_OUT)).map(|c| c.symbol()).collect()
    };
    for _ in 0..2 {
        assert_eq!(struck(&mut app), "old");
        for (text, color) in [("the new end", "green"), ("the old end", "blue"), ("script-v03.md", "green"), ("script-v02.md", "blue")] {
            assert_eq!(bar_of(&mut app, text), color, "{text}");
        }
        // whichever side is newer: old above new, names and lines
        let s = screen_text(&mut app);
        let at = |t: &str| s.find(t).unwrap_or_else(|| panic!("{t}: {s}"));
        assert!(at("script-v02.md") < at("script-v03.md") && at("the old end") < at("the new end"), "{s}");
        app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        done(&mut app);
    }
    // all of it in view: no part of the strip is lit; too low for it: one is
    app.mouse = None;
    for (h, lit) in [(40, false), (12, true)] {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, h)).unwrap();
        app.message = None;
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let at = app.hits.diff_strip.as_ref().unwrap().area;
        assert_eq!(at.positions().any(|p| term.backend().buffer()[p].bg == crate::theme::SURFACE0), lit, "{h}");
    }
    // the end stops the scrolling; the sides swap; nothing here syncs
    app.on_key(key(KeyCode::End));
    screen_text(&mut app);
    assert!(matches!(&app.mode, Mode::Compare(c) if c.diff_scroll < 60));
    app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    done(&mut app);
    assert!(matches!(&app.mode, Mode::Compare(c) if c.left.ends_with("script-v03.md")));
    app.on_key(ch('>'));
    app.on_key(ch('c'));
    assert!(matches!(&app.mode, Mode::Compare(c) if c.asking.is_none() && c.chosen.is_empty()));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal) && app.selection.len() == 2);
    // the same contents; only line breaks
    std::fs::write(r.join("script-v03.md"), text("the old end\n")).unwrap();
    app.start_compare();
    assert!(done(&mut app).contains("The same contents"));
    app.on_key(key(KeyCode::Esc));
    std::fs::write(r.join("script-v03.md"), text("the old end\n").replace('\n', "\r\n")).unwrap();
    app.start_compare();
    assert!(done(&mut app).contains("only line breaks differ"));
    // gone meanwhile: said, no crash
    std::fs::remove_file(r.join("script-v03.md")).unwrap();
    app.on_key(key(KeyCode::F(5)));
    assert!(done(&mut app).contains("Can't read both files"));
    app.on_key(key(KeyCode::Esc));
    // two panels: one file on each side, the left panel's on the left
    app.selection.clear();
    app.open_panel(&r.join("src"));
    app.swap_panel();
    settle(&mut app);
    app.selection.insert(r.join("src/main.rs"));
    app.selection.insert(r.join("beta.rs"));
    app.start_compare();
    done(&mut app);
    let left = if app.active_left { app.cwd.clone() } else { app.panel.as_ref().unwrap().dir.clone() };
    assert!(matches!(&app.mode, Mode::Compare(c) if c.files && c.left.parent() == Some(left.as_path())));
    app.on_key(key(KeyCode::Esc));
    // both on one side: with the other folder, as before
    app.selection.clear();
    app.selection.insert(r.join("alpha.txt"));
    app.selection.insert(r.join("beta.rs"));
    app.start_compare();
    assert!(matches!(&app.mode, Mode::Compare(c) if !c.files));
    app.on_key(key(KeyCode::Esc));
    // one panel, two folders: those
    app.panel = None;
    app.selection.clear();
    std::fs::create_dir(r.join("src2")).unwrap();
    app.selection.insert(r.join("src"));
    app.selection.insert(r.join("src2"));
    app.start_compare();
    assert!(matches!(&app.mode, Mode::Compare(c) if !c.files && c.left.ends_with("src") && c.right.ends_with("src2")));
}

#[test]
fn the_strip_of_changes_stays_shows_where_you_are_and_takes_clicks() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    // 1000 lines, every 100th changed; the left one newer (not by whole hours: those count
    // as the same date)
    let text = |mark: &str| (0..1000).map(|i| if i % 100 == 50 { format!("line {i} {mark}\n") } else { format!("line {i}\n") }).collect::<String>();
    for (dir, mark, ago) in [(&a, "new", 0), (&b, "old", 7500)] {
        std::fs::create_dir(dir).unwrap();
        for name in ["long.txt", "other.txt"] {
            std::fs::write(dir.join(name), text(mark)).unwrap();
            let t = std::time::SystemTime::now() - Duration::from_secs(ago);
            std::fs::File::options().write(true).open(dir.join(name)).unwrap().set_modified(t).unwrap();
        }
    }
    app.go_to(&a);
    settle(&mut app);
    app.open_panel(&b);
    app.active_left = true;
    app.start_compare();
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some() && c.diffs.len() == 2) {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    app.on_key(key(KeyCode::Right));
    app.wrap = false;
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(170, 24)).unwrap();
    let mut draw = |app: &mut App| -> (Vec<String>, (u16, u16)) {
        // (the spot under the mouse is lit on its own)
        app.mouse = None;
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        let at = app.hits.diff_strip.as_ref().expect("the strip").area;
        let lit: Vec<u16> = (at.x..at.right()).filter(|&x| buf[(x, at.y)].bg == crate::theme::SURFACE0).collect();
        (buf.content().chunks(170).map(|l| l.iter().map(|c| c.symbol()).collect()).collect(), (lit[0] - at.x, lit[lit.len() - 1] - at.x))
    };
    let (screen, (from, _)) = draw(&mut app);
    let head = screen.iter().find(|l| l.contains("10 old · 10 new")).unwrap_or_else(|| panic!("{screen:#?}")).clone();
    let at = |t: &str| head.rfind(t).unwrap_or_else(|| panic!("{t}: {head}"));
    assert!(at("long.txt") < at("10 old · 10 new lines") && at("10 new") < at("left is newer by 2h"), "one line: {head}");
    assert_eq!(from, 0, "at the top");
    let y = app.hits.diff_strip.as_ref().unwrap().area.y as usize;
    let strip_x = app.hits.diff_strip.as_ref().unwrap().area.x as usize;
    let whole = |l: &str, dot: char| l.chars().skip(strip_x).take(app.hits.diff_strip.as_ref().unwrap().area.width as usize).filter(|&c| c == dot).count();
    assert!(whole(&screen[y], '▁') > 50 && whole(&screen[y + 1], '▔') > 50, "two lines, touching: {screen:#?}");
    // lined up: a changed line has both dots in the same column
    let [old, new] = &app.hits.diff_strip.as_ref().unwrap().dots;
    assert!(old.iter().filter(|d| **d).count() >= 10 && old == new, "{old:?} {new:?}");
    // a click in the middle: the change near there, and the strip says so
    let strip = app.hits.diff_strip.as_ref().unwrap().area;
    let x = strip.x + (strip.width as u32 * 555 / 1000) as u16;
    let click = |kind, x| MouseEvent { kind, column: x, row: strip.y, modifiers: KeyModifiers::NONE };
    app.on_mouse(click(MouseEventKind::Down(MouseButton::Left), x));
    let (screen, (from, to)) = draw(&mut app);
    assert!(screen.iter().any(|l| l.contains("line 550 new")), "{screen:#?}");
    assert!(screen.iter().any(|l| l.contains("10 old · 10 new lines")), "stays");
    assert!(from <= x - strip.x && x - strip.x <= to, "{from}..{to}: {}", x - strip.x);
    // dragged to the end; let go: over
    app.on_mouse(click(MouseEventKind::Drag(MouseButton::Left), strip.right() + 3));
    let (screen, (_, to)) = draw(&mut app);
    assert!(screen.iter().any(|l| l.contains("line 950 new")) && to == strip.width - 1, "{to}: {screen:#?}");
    app.on_mouse(click(MouseEventKind::Up(MouseButton::Left), strip.x));
    app.on_mouse(click(MouseEventKind::Drag(MouseButton::Left), strip.x));
    assert!(draw(&mut app).1.1 == strip.width - 1);
    // Space chooses the pair and goes on to the next, still reading; again: not chosen
    let state = |app: &App| match &app.mode {
        Mode::Compare(c) => (c.reading, c.cursor, c.chosen.len()),
        _ => panic!("comparing"),
    };
    app.on_key(ch(' '));
    assert_eq!(state(&app), (true, 1, 1));
    app.on_key(key(KeyCode::Up));
    app.on_key(ch(' '));
    assert_eq!(state(&app), (true, 1, 0));
    // narrow: no crash, whatever the size
    for (w, h) in [(60, 8), (30, 5), (12, 3), (170, 4)] {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        t.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        app.wrap = !app.wrap;
    }
}

#[test]
fn long_changed_lines_wrap_under_their_text() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let words = "word ".repeat(40);
    std::fs::write(r.join("a-v1.md"), format!("same {words}\nchanged one {words}end\n")).unwrap();
    std::fs::write(r.join("a-v2.md"), format!("same {words}\nchanged two {words}end\n")).unwrap();
    app.selection.extend([r.join("a-v1.md"), r.join("a-v2.md")]);
    app.start_compare();
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if !c.diffs.is_empty()) {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    app.wrap = true;
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    let mut draw = |app: &mut App| -> Vec<String> {
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().chunks(80).map(|l| l.iter().map(|c| c.symbol()).collect()).collect()
    };
    let rows = draw(&mut app);
    let first = rows.iter().position(|l| l.contains("▎ changed one")).unwrap_or_else(|| panic!("{rows:#?}"));
    let second = rows.iter().position(|l| l.contains("▎ changed two")).unwrap();
    assert!(second > first + 1 && rows[first + 1..second].iter().all(|l| l.starts_with("│   word") && !l.contains('▎')), "{rows:#?}");
    // the same line above wraps too, without a bar
    assert!(rows[first - 1].starts_with("│   word"), "{rows:#?}");
    // not wrapped: a row each
    app.wrap = false;
    let rows = draw(&mut app);
    assert!(rows.iter().position(|l| l.contains("▎ changed two")) == rows.iter().position(|l| l.contains("▎ changed one")).map(|i| i + 1));
}

#[test]
fn differences_side_by_side() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let text = |mark: &str, more: &str| (0..300).map(|i| if i % 100 == 50 { format!("line {i} {mark}\n{more}") } else { format!("line {i}\n") }).collect::<String>();
    std::fs::write(r.join("a-v1.md"), text("before", "")).unwrap();
    std::fs::write(r.join("a-v2.md"), text("after", &format!("added {}end\n", "word ".repeat(20)))).unwrap();
    app.selection.extend([r.join("a-v1.md"), r.join("a-v2.md")]);
    app.start_compare();
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if !c.diffs.is_empty()) {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    app.wrap = true;
    let draw = |app: &mut App, w: u16| -> Vec<String> {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 20)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().chunks(w as usize).map(|l| l.iter().map(|c| c.symbol()).collect()).collect()
    };
    // stacked: a row each; scrolled to the change in the middle
    draw(&mut app, 100);
    let strip = app.hits.diff_strip.clone().unwrap();
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    c.diff_scroll = strip.line_at(strip.area.x + strip.area.width / 2);
    let rows = draw(&mut app, 100);
    assert!(rows.iter().any(|l| l.contains("line 150 before") && !l.contains("after")), "{rows:#?}");
    // s: beside each other, the same place still in view
    // what's left out: a dotted line to the right edge
    let cut = |rows: &[String]| rows.iter().find(|l| l.contains(" unchanged lines ⋯")).unwrap_or_else(|| panic!("{rows:#?}")).clone();
    assert!(cut(&rows).trim_end_matches(['│', '┃', ' ']).ends_with("⋯⋯⋯") && cut(&rows).matches('⋯').count() > 70, "{rows:#?}");
    app.on_key(ch('s'));
    let rows = draw(&mut app, 100);
    // side by side: one line through both, its label over the line between them
    let across: Vec<char> = cut(&rows).chars().collect();
    let divider = rows.iter().find(|l| l.contains("line 150 before")).unwrap().chars().enumerate().skip(10).find(|(_, c)| *c == '│').unwrap().0;
    let label = across.iter().collect::<String>();
    assert_eq!(label.matches("unchanged").count(), 1, "{label}");
    let (from, to) = (across.iter().position(|c| c.is_ascii_digit()).unwrap(), across.iter().rposition(|c| *c == 's').unwrap());
    assert!(((from + to) / 2).abs_diff(divider) <= 1, "{from}..{to} around {divider}: {label}");
    assert!(label.contains("│   ⋯⋯⋯") && label.trim_end_matches(['│', '┃', ' ']).ends_with("⋯⋯⋯") && across.iter().filter(|c| **c == '│').count() <= 2, "{label}");
    let y = rows.iter().position(|l| l.contains("line 150 before")).unwrap_or_else(|| panic!("{rows:#?}"));
    let half = |l: &str| l.chars().position(|c| c == '│').map(|_| { let v: Vec<char> = l.chars().collect(); let m = v.iter().enumerate().skip(10).find(|(_, c)| **c == '│').unwrap().0; (v[..m].iter().collect::<String>(), v[m..].iter().collect::<String>()) }).unwrap();
    let (l, rt) = half(&rows[y]);
    assert!(l.contains("line 150 before") && rt.contains("line 150 after"), "{l} / {rt}");
    // what only the right one has: nothing beside it, wrapped in its half
    let ((l1, r1), (l2, r2)) = (half(&rows[y + 1]), half(&rows[y + 2]));
    assert!(r1.contains("added word") && r2.contains("word") && l1.trim_matches(['│', ' ']).is_empty() && l2.trim_matches(['│', ' ']).is_empty(), "{rows:#?}");
    // not wrapped: one row, still there
    app.on_key(ch('w'));
    let rows = draw(&mut app, 100);
    let y = rows.iter().position(|l| l.contains("line 150 before")).unwrap();
    assert!(rows[y + 1].contains("added word") && rows[y + 2].contains("line 151"), "{rows:#?}");
    // narrow: stacked, no crash; again: stacked
    for w in [50, 43, 30, 8] {
        draw(&mut app, w);
    }
    app.on_key(ch('s'));
    assert!(!app.beside && draw(&mut app, 100).iter().any(|l| l.contains("line 150 before") && !l.contains("after")));
}

/// Every bar drawn can be dragged: pressed at its bottom, the end shows; dragged to its top,
/// the start. `first` and `last` are what shows only there.
fn drag_bar_to_both_ends(app: &mut App, what: crate::app::Scrolls, first: &str, last: &str) {
    let draw = |app: &mut App| -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect()
    };
    draw(app);
    let b = *app.hits.scrollbars.iter().find(|b| b.scrolls == what).unwrap_or_else(|| panic!("{what:?}: no bar"));
    let mouse = |kind, y| MouseEvent { kind, column: b.at.x, row: y, modifiers: KeyModifiers::NONE };
    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), b.at.bottom() - 1));
    let s = draw(app);
    assert!(s.contains(last) && !s.contains(first), "{what:?}, the end: {s}");
    // (a frame later it is still there)
    assert!(draw(app).contains(last), "{what:?} stays");
    app.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), b.at.y + b.at.height / 2));
    let s = draw(app);
    assert!(!s.contains(last) && !s.contains(first), "{what:?}, the middle: {s}");
    app.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), b.at.y));
    let s = draw(app);
    assert!(s.contains(first) && !s.contains(last), "{what:?}, the start: {s}");
    app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), b.at.y));
    assert!(app.dragging.is_none());
}

#[test]
fn the_previews_scrollbar_can_be_dragged() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // (long lines: wrapped, each takes several rows)
    let text: String = (100..300).map(|i| format!("row{i} {}\n", "word ".repeat(30))).collect();
    std::fs::write(r.join("aaa.txt"), text).unwrap();
    app.reload();
    settle(&mut app);
    app.go_to_item(&r.join("aaa.txt"));
    settle(&mut app);
    let t = Instant::now();
    while app.preview.as_ref().is_none_or(|p| !p.path.ends_with("aaa.txt")) {
        assert!(t.elapsed() < Duration::from_secs(5), "previewed");
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
        app.tick();
    }
    for wrap in [false, true] {
        app.wrap = wrap;
        drag_bar_to_both_ends(&mut app, crate::app::Scrolls::Preview, "row100", "row299");
    }
}

#[test]
fn the_second_panels_scrollbar_can_be_dragged_and_the_wheel_leaves_its_cursor() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let dir = r.join("many");
    std::fs::create_dir(&dir).unwrap();
    for i in 100..200 {
        std::fs::write(dir.join(format!("f{i}.txt")), "x").unwrap();
    }
    app.open_panel(&dir);
    settle(&mut app);
    app.panel.as_mut().unwrap().focus = Some("f100.txt".into());
    drag_bar_to_both_ends(&mut app, crate::app::Scrolls::Panel, "f100.txt", "f199.txt");
    // the wheel, too, goes past the cursor
    let at = app.hits.panel;
    for _ in 0..3 {
        app.on_mouse(MouseEvent { kind: MouseEventKind::ScrollDown, column: at.x + 3, row: at.y + 3, modifiers: KeyModifiers::NONE });
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    }
    assert_eq!(app.hits.panel_offset, 9);
}

#[test]
fn the_command_lists_scrollbar_can_be_dragged() {
    let (_d, mut app) = fixture();
    app.on_key(ch(':'));
    app.on_key(ch('?'));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = *app.hits.scrollbars.iter().find(|b| b.scrolls == crate::app::Scrolls::Commands).expect("the list's bar");
    let mouse = |kind, y| MouseEvent { kind, column: b.at.x, row: y, modifiers: KeyModifiers::NONE };
    for (y, want) in [(b.at.bottom() - 1, b.total - b.view), (b.at.y, 0)] {
        app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), y));
        app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), y));
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        assert_eq!(app.cmd.list_scroll, want);
        assert!(matches!(app.mode, Mode::Command), "still open");
    }
}

#[cfg(unix)]
#[test]
fn the_command_outputs_scrollbar_can_be_dragged() {
    let (_d, mut app) = fixture();
    app.on_key(ch(':'));
    app.cmd.input.set("!for i in $(seq 100 299); do echo row$i word word word word word word word word word word word word word word word word word word word word word word word word word word word word word; done");
    app.on_key(key(KeyCode::Enter));
    let t = Instant::now();
    while app.cmd.running() && t.elapsed() < Duration::from_secs(10) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    for wrap in [false, true] {
        app.cmd.wrap = wrap;
        drag_bar_to_both_ends(&mut app, crate::app::Scrolls::Output, "row100", "row299");
    }
}

#[test]
fn the_differences_scrollbar_can_be_dragged() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let text = |mark: &str| (100..300).map(|i| format!("row{i} {mark}\n")).collect::<String>();
    std::fs::write(r.join("a-v1.md"), text("one")).unwrap();
    std::fs::write(r.join("a-v2.md"), text("two")).unwrap();
    app.selection.extend([r.join("a-v1.md"), r.join("a-v2.md")]);
    app.start_compare();
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if !c.diffs.is_empty()) {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    for beside in [false, true] {
        app.beside = beside;
        drag_bar_to_both_ends(&mut app, crate::app::Scrolls::Differences, "row100 one", "row299 two");
    }
}

#[test]
fn the_line_under_the_mouse_lights_its_place_on_the_strip() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let text = |mark: &str| (0..100).map(|i| if i == 50 { format!("line {i} {mark} {}\n", "word ".repeat(40)) } else { format!("line {i}\n") }).collect::<String>();
    std::fs::write(r.join("a-v1.md"), text("one")).unwrap();
    std::fs::write(r.join("a-v2.md"), text("two")).unwrap();
    app.selection.extend([r.join("a-v1.md"), r.join("a-v2.md")]);
    app.start_compare();
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if !c.diffs.is_empty()) {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    app.wrap = true;
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(104, 30)).unwrap();
    for beside in [false, true] {
        app.beside = beside;
        app.mouse = None;
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let strip = app.hits.diff_strip.clone().unwrap();
        assert_eq!(strip.area.width, 100, "a column a line");
        let rows: Vec<String> = term.backend().buffer().content().chunks(104).map(|l| l.iter().map(|c| c.symbol()).collect()).collect();
        let find = |t: &str| rows.iter().position(|l| l.contains(t)).unwrap_or_else(|| panic!("{t}: {rows:#?}")) as u16;
        // the old line, a wrapped row of it, its new version, those around, nothing: the spot
        // in the upper dots, the lower ones or both, and the rows shaded
        let (one, two) = (find("line 50 one"), find("line 50 two"));
        let right = strip.text.x + 70;
        let left = strip.text.x + 5;
        let high = |y: u16| rows[y as usize..].iter().take_while(|l| l.contains("word")).count() as u16;
        let all = high(one) / if beside { 1 } else { 2 };
        assert!(all > 1, "wrapped: {rows:#?}");
        let cases = [
            (left, one, Some((50, true, false)), all),
            (left, one + 1, Some((50, true, false)), all),
            (right, two, Some((50, false, true)), all),
            (left, find("line 51"), Some((51, true, true)), 1),
            (right, find("line 47"), Some((47, true, true)), 1),
            (left, strip.area.y, None, 0),
            (left, strip.text.bottom() - 1, None, 0),
        ];
        let plain = term.backend().buffer().clone();
        for (x, y, want, shaded) in cases {
            app.mouse = Some((x, y));
            term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
            let buf = term.backend().buffer();
            let lit = |row: u16| (0..100).filter(|&c| buf[(strip.area.x + c, strip.area.y + row)].bg == crate::theme::SURFACE1).collect::<Vec<u16>>();
            let want = |on: fn((u16, bool, bool)) -> bool| want.filter(|w| on(*w)).map(|w| w.0).into_iter().collect::<Vec<u16>>();
            assert_eq!((lit(0), lit(1)), (want(|w| w.1), want(|w| w.2)), "({x}, {y}), beside {beside}");
            // the whole width of the line's rows, the empty part too
            let dark = (strip.text.y..strip.text.bottom()).filter(|&y| [strip.text.x, strip.text.right() - 1].iter().all(|&x| buf[(x, y)].bg != plain[(x, y)].bg)).count() as u16;
            assert_eq!(dark, shaded, "rows shaded at ({x}, {y}), beside {beside}");
        }
    }
}

#[test]
fn the_wheel_scrolls_the_compare_list_and_leaves_its_cursor() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    for i in 100..200 {
        std::fs::write(a.join(format!("f{i}.txt")), "x").unwrap();
    }
    app.go_to(&a);
    settle(&mut app);
    app.open_panel(&b);
    app.active_left = true;
    app.start_compare();
    app.on_key(ch('f'));
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some() && c.view.len() == 100) {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        } else if matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()) {
            app.on_key(ch('f'));
        }
    }
    let draw = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let Mode::Compare(c) = &app.mode else { panic!() };
        (c.cursor, c.offset)
    };
    assert_eq!(draw(&mut app), (0, 0));
    let list = app.hits.list;
    let mouse = |kind, x, y| MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE };
    for _ in 0..2 {
        app.on_mouse(mouse(MouseEventKind::ScrollDown, list.x + 3, list.y + 3));
    }
    assert_eq!(draw(&mut app), (0, 6), "only scrolled");
    // the bar, too: to the end
    let bar = *app.hits.scrollbars.iter().find(|b| b.scrolls == crate::app::Scrolls::Compare).expect("the list's bar");
    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), bar.at.x, bar.at.bottom() - 1));
    app.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), bar.at.x, bar.at.bottom() - 1));
    let most = 100 - list.height as usize;
    assert_eq!(draw(&mut app), (0, most));
    app.on_mouse(mouse(MouseEventKind::ScrollDown, list.x + 3, list.y + 3));
    assert_eq!(draw(&mut app), (0, most), "no further");
    // a click takes the row under the mouse; nothing moves
    app.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), list.x + 3, list.y + 2));
    assert_eq!(draw(&mut app), (most + 2, most));
    // scrolled away, a key goes on from the cursor and brings it back
    for _ in 0..30 {
        app.on_mouse(mouse(MouseEventKind::ScrollUp, list.x + 3, list.y + 3));
    }
    assert_eq!(draw(&mut app), (most + 2, 0));
    app.on_key(key(KeyCode::Down));
    let (cursor, offset) = draw(&mut app);
    assert!(cursor == most + 3 && (offset..offset + list.height as usize).contains(&cursor));
}

#[test]
fn hovering_something_moved_shows_where_it_went() {
    use crate::theme::{SURFACE0, TEAL};
    let (d, mut app) = fixture();
    let r = root(&d);
    let (a, b) = (r.join("a"), r.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    // two moved into folders both sides have, with others between
    for dir in [a.join("x"), a.join("y"), b.join("x"), b.join("y")] {
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("same.txt"), "both").unwrap();
    }
    for (from, to, text) in [("b-one.txt", "x/b-one.txt", "the first of them\n"), ("c-two.txt", "y/c-two.txt", "another, not the same\n")] {
        std::fs::write(a.join(from), text.repeat(20)).unwrap();
        std::fs::write(b.join(to), text.repeat(20)).unwrap();
    }
    for i in 0..4 {
        std::fs::write(a.join(format!("m-{i}.txt")), format!("{i}")).unwrap();
    }
    app.go_to(&a);
    settle(&mut app);
    app.open_panel(&b);
    app.active_left = true;
    app.compare_show = Show::All;
    app.start_compare();
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if c.outcome.is_some()) {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let Mode::Compare(c) = &mut app.mode else { panic!() };
    let rels: Vec<String> = c.view.iter().map(|&i| c.outcome.as_ref().unwrap().rows[i].rel.clone()).collect();
    let row = |n: &str| rels.iter().position(|r| r == n).unwrap_or_else(|| panic!("{n}: {rels:?}"));
    c.cursor = row("b-one.txt");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    // the halves' ground and the joining line at a row
    let mut look = |app: &mut App, mouse: Option<(bool, usize)>| {
        app.mouse = None;
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let list = app.hits.list;
        let [l, r] = CompareView::halves(list);
        app.mouse = mouse.map(|(left, row)| (if left { l.x + 5 } else { r.x + 5 }, list.y + row as u16));
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        move |row: usize| {
            let y = list.y + row as u16;
            let middle: String = (l.right()..r.x).filter(|&x| buf[(x, y)].fg == TEAL).map(|x| buf[(x, y)].symbol().to_string()).collect();
            (buf[(l.x + 3, y)].bg, buf[(r.x + 3, y)].bg, middle)
        }
    };
    let (one, two, to_one, to_two) = (row("b-one.txt"), row("c-two.txt"), row("x/b-one.txt"), row("y/c-two.txt"));
    // the cursor's: its line, only its own half lit
    let at = look(&mut app, None);
    let plain = at(row("m-1.txt")).1;
    assert_eq!((at(one).0, at(one).1), (SURFACE0, plain));
    assert!(at(one).2.contains('╯') && at(to_one).2.contains('→') && at(to_one).1 != plain, "{:?} {:?}", at(one), at(to_one));
    let tint = at(to_one).1;
    assert_eq!(at(to_two).1, plain);
    // hovering the other: its line and its other half instead; the empty half stays as it is
    let at = look(&mut app, Some((true, two)));
    assert!(at(two).2.contains('╯') && at(to_two).2.contains('→') && !at(one).2.contains('╯'), "{:?} {:?}", at(two), at(to_two));
    assert_eq!((at(to_two).1, at(to_one).1), (tint, plain));
    assert!(at(two).0 != plain && at(two).1 == plain, "only the half that is there: {:?}", at(two));
    assert_eq!(at(one).0, SURFACE0, "the cursor stays");
    // from the other end as well
    let at = look(&mut app, Some((false, to_two)));
    assert_eq!(at(two).0, tint);
    assert!(at(to_two).0 == plain && at(two).2.contains('╯'));
    // a row that didn't move: the cursor's line again, the whole row lit
    let at = look(&mut app, Some((true, row("m-1.txt"))));
    assert!(at(one).2.contains('╯') && at(row("m-1.txt")).0 != plain && at(row("m-1.txt")).1 != plain);
    assert!(matches!(&app.mode, Mode::Compare(c) if c.cursor == one), "hovering changes nothing");
}

#[test]
fn the_strip_shows_the_old_above_the_new_in_both_layouts() {
    let (d, mut app) = fixture();
    let r = root(&d);
    // the left one newer; each has a line of its own in another place
    let text = |own: usize, mark: &str| (0..100).map(|i| if i == own { format!("line {i}\n{mark}\n") } else { format!("line {i}\n") }).collect::<String>();
    std::fs::write(r.join("a-left.md"), text(20, "only new")).unwrap();
    std::fs::write(r.join("b-right.md"), text(70, "only old")).unwrap();
    let past = std::time::SystemTime::now() - Duration::from_secs(5400);
    std::fs::File::options().write(true).open(r.join("b-right.md")).unwrap().set_modified(past).unwrap();
    app.selection.extend([r.join("a-left.md"), r.join("b-right.md")]);
    app.start_compare();
    let t = Instant::now();
    while !matches!(&app.mode, Mode::Compare(c) if !c.diffs.is_empty()) {
        assert!(t.elapsed() < Duration::from_secs(5));
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 40)).unwrap();
    for beside in [false, true] {
        app.beside = beside;
        app.mouse = None;
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let strip = app.hits.diff_strip.clone().unwrap();
        let buf = term.backend().buffer().clone();
        // the dots of a row: the columns, and whether they are green
        let dots = |row: u16| -> Vec<(u16, bool)> {
            strip.area.columns().map(|c| (c.x, strip.area.y + row)).filter(|&p| strip.dots[row as usize][(p.0 - strip.area.x) as usize]).map(|p| { let ratatui::style::Color::Rgb(_, g, b) = buf[p].fg else { panic!() }; (p.0, g > b) }).collect()
        };
        let (old, new) = (dots(0), dots(1));
        // between them the line goes on, much fainter
        let far = |p: (u16, u16)| { let ratatui::style::Color::Rgb(r, g, b) = buf[p].fg else { panic!() }; r.abs_diff(0x18) as u32 + g.abs_diff(0x18) as u32 + b.abs_diff(0x25) as u32 };
        for (row, dots) in [(0, &old), (1, &new)] {
            let y = strip.area.y + row;
            let gap = strip.area.x + 1;
            assert!(!dots.iter().any(|d| d.0 == gap) && buf[(gap, y)].symbol() != " ");
            assert!(far((gap, y)) > 10 && far((gap, y)) * 3 < far((dots[0].0, y)), "row {row}: {} {}", far((gap, y)), far((dots[0].0, y)));
        }
        assert!(!old.is_empty() && old.iter().all(|d| !d.1) && !new.is_empty() && new.iter().all(|d| d.1), "beside {beside}: {old:?} {new:?}");
        // lines left out: the whole gap between the dots before and after them, in both rows
        let cut = (strip.text.y..strip.text.bottom()).filter(|&y| (0..110).map(|x| buf[(x, y)].symbol()).collect::<String>().contains("unchanged lines")).collect::<Vec<u16>>();
        let (first, last) = (new[0].0, old[0].0);
        let ends = (new[new.len() - 1].0, old[old.len() - 1].0);
        for (y, want) in cut.iter().zip([(strip.area.x, first), (ends.0 + 1, last), (ends.1 + 1, strip.area.right())]) {
            app.mouse = Some((strip.text.x + 5, *y));
            term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
            let buf = term.backend().buffer();
            for row in 0..2 {
                let lit: Vec<u16> = strip.area.columns().map(|c| c.x).filter(|&x| buf[(x, strip.area.y + row)].bg == crate::theme::SURFACE1).collect();
                assert_eq!(lit, (want.0..want.1).collect::<Vec<u16>>(), "beside {beside}, row {y}");
            }
        }
        assert_eq!(cut.len(), 3);
        // the line under the mouse lights the row its dots are in
        for (text, row) in [("only new", 1), ("only old", 0)] {
            let at = strip.area.width;
            let y = (strip.text.y..strip.text.bottom()).find(|&y| (0..110).map(|x| buf[(x, y)].symbol()).collect::<String>().contains(text)).unwrap_or_else(|| panic!("{text}, {at}"));
            let (_, spot, _) = strip.line_under(strip.text.x + 5, y).unwrap();
            assert_eq!((spot.y, spot.height), (strip.area.y + row, 1), "{text}, beside {beside}");
        }
    }
}

#[cfg(not(windows))]
#[test]
fn several_files_are_dragged_together() {
    use super::operations::drag_args;
    assert_eq!(drag_args("ripdrag", 1), ["--and-exit"]);
    assert_eq!(drag_args("ripdrag", 3), ["--and-exit", "--all-compact"]);
    assert_eq!(drag_args("dragon", 3), ["--and-exit", "--all"]);
}

#[test]
fn the_tutorial_video_leads_the_help_and_says_its_address() {
    use crate::app::CmdRow;
    let (_d, mut app) = fixture();
    let rows = app.cmd_rows();
    let at = rows.iter().position(|r| matches!(r, CmdRow::Head("help"))).unwrap();
    assert!(matches!(rows[at + 1], CmdRow::Cmd(a) if a.name == "tutorial"));
    app.on_key(ch(':'));
    type_text(&mut app, "tutorial");
    app.on_key(key(KeyCode::Enter));
    assert!(app.message.as_ref().is_some_and(|m| m.0.contains(crate::help::TUTORIAL)), "{:?}", app.message);
}

#[test]
fn the_first_start_asks_whether_the_icons_show() {
    use crate::theme::IconStyle;
    let (d, mut app) = fixture();
    let config = d.path().join("side/config.toml");
    app.ask_icons_at_first();
    assert!(matches!(app.mode, Mode::Icons));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("Do you see these icons?") && screen.contains("a folder, a picture, a music note?") && screen.contains(":icons asks again"), "{screen}");
    // other keys do nothing; "they show" changes nothing, and writes nothing
    app.on_key(ch('x'));
    assert!(matches!(app.mode, Mode::Icons));
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Normal) && !config.exists());
    // emoji: at once, and in the config; the rest of it stays
    std::fs::write(&config, "wrap = false\n").unwrap();
    app.ask_icons_at_first();
    app.on_key(ch('e'));
    assert!(matches!(app.mode, Mode::Normal) && app.cfg.icons == IconStyle::Emoji);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "icons = \"emoji\"\nwrap = false\n");
    // chosen in the config: not asked; `:icons` asks again
    app.ask_icons_at_first();
    assert!(matches!(app.mode, Mode::Normal));
    app.on_key(ch(':'));
    type_text(&mut app, "icons");
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Icons));
    app.on_key(ch('y'));
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "icons = \"nerd\"\nwrap = false\n");
    // not the first start
    std::fs::remove_file(&config).unwrap();
    app.save_session();
    app.ask_icons_at_first();
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn the_jump_list_offers_to_bookmark_the_folder_you_are_in() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let adds = |app: &App| app.jump_rows().iter().position(|x| x.kind == JumpKind::Add);
    app.on_key(ch('`'));
    assert_eq!(adds(&app), Some(1), "the first row, below where you are");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(screen.contains("bookmarks ──") && screen.contains("Add root/"), "{screen}");
    // not while filtering
    app.on_key(ch('r'));
    assert_eq!(adds(&app), None);
    app.on_key(key(KeyCode::Backspace));
    // Enter adds it, the list stays open on the bookmark, and the offer is gone
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::History(_)) && adds(&app).is_none());
    assert_eq!((app.bookmarks.index_of(&r), app.bookmarks.by_key(1)), (Some(0), Some(0)));
    assert_eq!(app.jump_focused().unwrap().kind, JumpKind::Bookmark(0));
    // picking where to move to: no offer
    app.on_key(key(KeyCode::Delete));
    assert!(adds(&app).is_some());
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('M'));
    assert!(matches!(&app.mode, Mode::History(h) if h.send.is_some()));
    assert_eq!(adds(&app), None);
}

#[test]
fn on_macos_shift_arrows_go_back_and_forward_instead_of_alt() {
    for keys in ["commander", "vim"] {
        let (d, mut app) = fixture_with(Config { keys: keys.into(), ..Config::default() });
        app.mac_keys = true;
        let (r, src) = (root(&d), root(&d).join("src"));
        app.go_to(&src);
        app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(app.cwd, src, "{keys}: not there");
        app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
        assert_eq!(app.cwd, r, "{keys}");
        app.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));
        assert_eq!(app.cwd, src, "{keys}");
        if keys == "vim" {
            app.on_key(ch('H'));
            assert_eq!(app.cwd, r, "H as everywhere");
        }
    }
    // the config's own keys come first
    let cfg: Config = toml::from_str("unbind = [\"shift-left\"]\n[bindings]\nback = \"alt-left\"").unwrap();
    let (d, mut app) = fixture_with(cfg);
    app.mac_keys = true;
    app.go_to(&root(&d).join("src"));
    app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
    assert_eq!(app.cwd, root(&d).join("src"));
    app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
    assert_eq!(app.cwd, root(&d));
}

#[test]
fn on_macos_the_paragraph_key_opens_and_closes_the_jump_list_too() {
    for c in ['§', '`'] {
        let (_d, mut app) = fixture();
        app.mac_keys = true;
        app.on_key(ch(c));
        assert!(matches!(app.mode, Mode::History(_)), "{c}");
        std::thread::sleep(Duration::from_millis(120));
        app.on_key(ch(c));
        assert!(matches!(app.mode, Mode::Normal), "{c}");
    }
    let (_d, mut app) = fixture();
    app.on_key(ch('§'));
    assert!(matches!(app.mode, Mode::Normal), "elsewhere it filters");
}

#[test]
fn setup_shows_the_command_runs_it_and_goes_on_to_the_font() {
    use crate::setup::{Manager, Part, Setup, Terminal};
    let (_d, mut app) = fixture();
    let screen = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>()
    };
    let found = |missing: &[Part], manager| Setup { missing: missing.to_vec(), manager, remote: false, terminal: Terminal::Apple, font_page: false };
    // from the icons question
    app.mode = Mode::Icons;
    app.on_key(ch('s'));
    assert!(matches!(app.mode, Mode::Setup(_)));
    // only Enter runs something, and what it runs is on the screen
    app.mode = Mode::Setup(found(&[Part::Poppler, Part::Font], Some(Manager::Brew)));
    let text = screen(&mut app);
    assert!(text.contains("✓ ffmpeg") && text.contains("× poppler") && text.contains("brew install poppler ") && text.contains("brew install --cask font-jetbrains-mono-nerd-font"), "{text}");
    app.on_key(ch('x'));
    assert!(app.shell.is_none());
    app.on_key(key(KeyCode::Enter));
    let (command, _) = app.shell.take().expect("runs");
    assert!(command.contains("brew install poppler && brew install --cask font-jetbrains-mono-nerd-font;"), "{command}");
    // back: poppler failed, the font is there: said, and on to the font
    app.setup_now(found(&[Part::Poppler], Some(Manager::Brew)));
    assert!(app.message.as_ref().is_some_and(|m| m.0 == "Still missing: poppler"));
    let text = screen(&mut app);
    assert!(text.contains("Set the font in Terminal") && text.contains("Font: Change… → JetBrainsMono Nerd Font"), "{text}");
    app.on_key(key(KeyCode::Left));
    assert!(screen(&mut app).contains("× poppler"));
    app.on_key(ch('f'));
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Icons), "did it work?");
    // no package manager: links, and Enter runs nothing
    app.mode = Mode::Setup(found(&[Part::Ffmpeg], None));
    assert!(screen(&mut app).contains("ffmpeg.org/download.html"));
    app.on_key(key(KeyCode::Enter));
    assert!(app.shell.is_none() && matches!(&app.mode, Mode::Setup(s) if s.font_page));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn a_drive_stays_listed_until_its_eject_is_over() {
    let (d, mut app) = fixture();
    let root = d.path().join("stick");
    let stick = crate::drives::Drive { root: root.clone(), label: "STICK".into(), fs: "exfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: false };
    app.on_msg(Msg::Drives(vec![stick.clone()]));
    app.ejecting.insert(root.clone(), true);
    // off the mount table, and still being written to
    app.on_msg(Msg::Drives(Vec::new()));
    assert_eq!(app.drives, vec![stick.clone()]);
    assert_eq!(app.ejecting.get(&root), Some(&true));
    // quitting says so, once
    app.request_quit();
    assert!(!app.quit && app.message.as_ref().is_some_and(|m| m.0.contains("don't pull it out")));
    app.on_msg(Msg::Ejected("STICK".into(), root.clone(), Ok(true)));
    assert!(app.drives.is_empty() && app.ejecting.is_empty());
    assert!(app.message.as_ref().is_some_and(|m| m.0 == "STICK is off: pull it out"));
    // failed: listed as long as it is mounted
    app.on_msg(Msg::Drives(vec![stick.clone()]));
    for (mounted, left) in [(vec![stick.clone()], 1), (Vec::new(), 0)] {
        app.ejecting.insert(root.clone(), true);
        app.on_msg(Msg::Drives(mounted));
        app.on_msg(Msg::Ejected("STICK".into(), root.clone(), Err("busy".into())));
        assert_eq!(app.drives.len(), left);
    }
}

#[test]
fn ejecting_shows_the_time_left() {
    let (d, mut app) = fixture();
    let stick = crate::drives::Drive { root: d.path().join("stick"), label: "STICK".into(), fs: "exfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: false };
    app.drives = vec![stick.clone()];
    let started = Instant::now() - Duration::from_secs(10);
    let doing = app.begin(crate::work::Work { label: "Ejecting STICK".into(), can_stop: false, about: true, steady: true, started, ..Default::default() });
    let mib = 1 << 20;
    // (little to write: nothing to say)
    doing.0.writing(mib, mib);
    app.ejecting.insert(stick.root.clone(), true);
    assert_eq!(app.eject_left(&stick), None);
    // 100 of 400 MiB in 10 s
    doing.0.writing(0, 400 * mib);
    doing.0.writing(100 * mib, 300 * mib);
    assert_eq!(app.eject_left(&stick).as_deref(), Some("~30s left"));
    // another program writes elsewhere: not this drive's; another drive is done: less to come
    doing.0.writing(100 * mib, 900 * mib);
    assert_eq!(app.eject_left(&stick).as_deref(), Some("~30s left"));
    doing.0.writing(200 * mib, 100 * mib);
    assert_eq!(app.eject_left(&stick).as_deref(), Some("a few s left"));
    app.mode = Mode::Normal;
    app.on_key(ch('`'));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
    assert!(text.contains("(writing… a few s left)"), "{text}");
    drop(doing);
    assert_eq!(app.write_note(&stick).as_deref(), Some("ejecting…"), "not known, or about over");
    app.ejecting.clear();
    assert_eq!(app.write_note(&stick), None);
    // another program's copy, still in memory
    app.on_msg(Msg::Writing(HashMap::from([(stick.root.clone(), 32)])));
    assert_eq!(app.write_note(&stick).as_deref(), Some("writing… ~35s left"));
    app.on_msg(Msg::Writing(HashMap::new()));
    // a copy of our own, there and elsewhere
    app.pending = 1;
    app.progress = Some(crate::ops::Progress { label: "Copy".into(), done: 100, total: 400, bytes: true, dest: Some(stick.root.join("photos")), ..Default::default() });
    app.progress_clock = Some((("Copy".into(), 400), Instant::now() - Duration::from_secs(10)));
    assert_eq!(app.write_note(&stick).as_deref(), Some("writing… ~30s left"));
    app.progress.as_mut().unwrap().dest = Some(d.path().join("out"));
    assert_eq!(app.write_note(&stick), None);
}

#[test]
fn the_eject_icon_before_a_drive_in_the_path() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let disk = |internal| crate::drives::Drive { root: r.join("src"), label: "STICK".into(), fs: "exfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal };
    app.drives = vec![disk(false)];
    app.go_to(&r.join("src"));
    settle(&mut app);
    let eject = |app: &App| area_of(app, |c| *c == OnClick::Eject(r.join("src")));
    for dir in ["src", "src/one"] {
        std::fs::create_dir_all(r.join(dir)).unwrap();
        app.go_to(&r.join(dir));
        settle(&mut app);
        let screen = screen_text(&mut app);
        let line = screen.lines().find(|l| l.contains("STICK/")).unwrap().to_string();
        let at = eject(&app).expect("an icon");
        assert!(line.chars().skip(at.x as usize).collect::<String>().starts_with(crate::theme::icons().eject), "{line}");
        // the tab beside it still goes up to the drive
        let up = area_of(&app, |c| *c == OnClick::Up(r.join("src/one")) || *c == OnClick::Up(r.join("src")));
        assert!(up.is_none_or(|u| u.x >= at.x + at.width), "{up:?}");
    }
    let at = eject(&app).unwrap();
    // (a copy is running: ejecting only waits, no unmount command runs here)
    app.pending = 1;
    assert_eq!(app.clickable(at.x, at.y), Some((at, true)), "red under the mouse");
    mouse_at(&mut app, at, PRESS);
    assert_eq!(app.ejecting, HashMap::from([(r.join("src"), false)]));
    assert!(screen_text(&mut app).lines().any(|l| l.contains("STICK/") && l.contains("· ")), "waits");
    // in the other list too, whichever is active
    app.ejecting.clear();
    app.pending = 0;
    app.go_to(&r);
    settle(&mut app);
    app.open_panel(&r.join("src"));
    settle(&mut app);
    screen_text(&mut app);
    let at = eject(&app).expect("in the other list");
    app.pending = 1;
    mouse_at(&mut app, at, PRESS);
    assert!(app.ejecting.contains_key(&r.join("src")) && app.cwd == r, "ejected, not switched to");
    // a built-in disk has none
    app.ejecting.clear();
    app.drives = vec![disk(true)];
    screen_text(&mut app);
    assert_eq!(eject(&app), None);
}

#[test]
fn what_a_click_does_beside_the_name_stands_out() {
    let (d, mut app) = fixture();
    let r = root(&d);
    app.on_msg(Msg::Drives(vec![crate::drives::Drive { root: r.join("src"), label: "STICK".into(), fs: "vfat".into(), dev: String::new(), free: 1, total: 2, read_only: false, internal: false }]));
    app.indexable = vec![r.join("src")];
    backtick(&mut app);
    // (drawn at the size the grounds are looked at)
    ground(&mut app, Rect::default());
    let index = area_of(&app, |c| matches!(c, OnClick::Index(_))).expect("an offer");
    let row = app.hits.jump_rows.iter().map(|(r, _)| *r).find(|r| r.y == index.y).unwrap();
    assert!(index.x > row.x + row.width / 2, "away from the name: {index:?} in {row:?}");
    let star = area_of(&app, |c| matches!(c, OnClick::Bookmark(_))).expect("the row that adds this folder");
    app.focused = true;
    for at in [index, star] {
        app.mouse = None;
        let calm = ground(&mut app, at);
        app.mouse = Some((at.x, at.y));
        assert_ne!(ground(&mut app, at), calm);
        assert_eq!(ground(&mut app, at), crate::theme::LAVENDER);
    }
    // on the name: the whole row, as before
    app.mouse = Some((row.x + 4, row.y));
    assert_ne!(ground(&mut app, index), crate::theme::LAVENDER);
}

#[test]
fn ctrl_f_in_the_jump_list_searches_what_it_shows() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let ctrl_f = KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL);
    backtick(&mut app);
    app.on_key(ctrl_f);
    assert!(app.search().is_some() && app.cwd == r, "where you are");
    app.on_key(key(KeyCode::Esc));
    app.mode = Mode::Normal;
    backtick(&mut app);
    type_text(&mut app, "./src");
    app.on_key(ctrl_f);
    assert!(app.search().is_some() && app.cwd == r.join("src"), "{:?}", app.cwd);
}

#[test]
fn setup_says_where_pictures_are_only_blocks() {
    use crate::setup::{PICTURES_PAGE, Setup, Terminal};
    let (_d, mut app) = fixture();
    for (terminal, said) in [(Terminal::Apple, true), (Terminal::ITerm, false)] {
        app.mode = Mode::Setup(Setup { missing: vec![], manager: None, remote: false, terminal, font_page: false });
        assert_eq!(screen(&mut app).contains(PICTURES_PAGE), said, "{terminal:?}");
    }
    // (the page has the heading the link goes to)
    assert!(include_str!("../../docs/preview.md").contains("\n### Sharp pictures\n"));
}

#[test]
fn right_goes_into_a_zip_by_any_name() {
    use std::io::Write;
    let (d, mut app) = fixture();
    let r = root(&d);
    for name in ["slides.deck", "letter.docx"] {
        let mut z = zip::ZipWriter::new(std::fs::File::create(r.join(name)).unwrap());
        z.start_file("images/photo-001.jpg", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"x").unwrap();
        z.finish().unwrap();
    }
    app.reload();
    app.go_to_item(&r.join("slides.deck"));
    app.on_key(key(KeyCode::Right));
    assert_eq!(app.cwd, r.join("slides.deck"));
    assert_eq!(app.entries[0].name, "images");
    app.on_key(key(KeyCode::Left));
    assert_eq!((app.cwd.clone(), app.focused().unwrap().name.clone()), (r.clone(), "slides.deck".into()));
    // a document is read
    app.go_to_item(&r.join("letter.docx"));
    app.on_key(key(KeyCode::Right));
    assert!(app.reading && app.cwd == r);
    app.reading = false;
    // what a previewer of the user's shows, too
    app.go_to_item(&r.join("slides.deck"));
    app.previewers = Arc::new(vec![toml::from_str("match = [\"*.deck\"]\ncommand = [\"show\", \"{path}\"]").unwrap()]);
    app.on_key(key(KeyCode::Right));
    assert!(app.reading && app.cwd == r);
}

#[test]
fn a_csv_file_shows_as_a_table_that_scrolls_under_its_header() {
    let (d, mut app) = fixture();
    let r = root(&d);
    let mut csv = String::from("id;item;price;note\n");
    for i in 1..=200 {
        csv.push_str(&format!("{i};item-{i:03};{},50;{}\n", i * 7, if i % 10 == 0 { "" } else { "a note" }));
    }
    std::fs::write(r.join("list.csv"), &csv).unwrap();
    app.reload();
    app.go_to_item(&r.join("list.csv"));
    let wait = |app: &mut App, done: &dyn Fn(&App) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(app) {
            assert!(Instant::now() < end, "the preview never came");
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
    };
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
    let mut screen = |app: &mut App| {
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let b = term.backend().buffer();
        b.content.chunks(b.area.width as usize).map(|row| row.iter().map(|c| c.symbol()).collect::<String>()).collect::<Vec<_>>()
    };
    let has = |s: &[String], t: &str| s.iter().any(|l| l.contains(t));
    screen(&mut app);
    app.ask_preview();
    wait(&mut app, &|app| app.preview.as_ref().is_some_and(|p| p.path.ends_with("list.csv")));
    let s = screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{}", s.join("\n"));
    }
    assert!(has(&s, "200 rows × 4 columns") && has(&s, "semicolon") && has(&s, "Ø 704"), "{}", s.join("\n"));
    assert!(has(&s, "item-001") && !has(&s, "item-200"));
    // reading: to the end, the names still there
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::End));
    let s = screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{}", s.join("\n"));
    }
    assert!(has(&s, "item-200") && !has(&s, "item-001") && has(&s, "price") && has(&s, "text, 20 empty"), "{}", s.join("\n"));
    // one up moves it at once, and / finds in rows not shown
    app.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
    assert!(!has(&screen(&mut app), "item-200"));
    app.on_key(ch('/'));
    type_text(&mut app, "ITEM-042");
    let s = screen(&mut app);
    assert!(has(&s, "item-042") && has(&s, "1/1"), "{}", s.join("\n"));
    // too big for a table: text, and it says so
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Left));
    app.cfg.table_max_bytes = 1000;
    std::fs::write(r.join("list.csv"), csv + "201;last;1;\n").unwrap();
    app.reload();
    app.ask_preview();
    wait(&mut app, &|app| app.preview.as_ref().is_some_and(|p| matches!(p.body, crate::preview::Body::Text(_))));
    assert!(has(&screen(&mut app), "shown as text"));
}

/// An app reading `list.csv` with this text, and its screen.
fn reading_csv(csv: &str, keys: &str) -> (tempfile::TempDir, App) {
    reading_file("list.csv", csv, keys)
}

fn reading_file(name: &str, text: &str, keys: &str) -> (tempfile::TempDir, App) {
    let (d, mut app) = fixture();
    let p = root(&d).join(name);
    std::fs::write(&p, text).unwrap();
    app.cfg.keys = keys.into();
    app.reload();
    app.go_to_item(&p);
    csv_screen(&mut app);
    app.ask_preview();
    let end = Instant::now() + Duration::from_secs(10);
    while app.preview.as_ref().is_none_or(|q| q.path != p) {
        assert!(Instant::now() < end, "the preview never came");
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    app.on_key(key(KeyCode::Right));
    csv_screen(&mut app);
    (d, app)
}

fn csv_screen(app: &mut App) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, app)).unwrap();
    let b = term.backend().buffer();
    b.content.chunks(b.area.width as usize).map(|row| row.iter().map(|c| c.symbol()).collect::<String>() + "\n").collect()
}

/// The rows of the table gone into, the cells of its first column.
fn sheet_rows(app: &App) -> Vec<String> {
    let Mode::Table(s) = &app.mode else { panic!("not in the table") };
    s.view.iter().map(|&r| s.table().cell(r as usize, 0)).collect()
}

const LAMPS: &str = "item,price,note\nlamp,12.5,blue and tall\nchair,7,\nbig lamp,100,\"two, lines\nof it\"\n";

#[test]
fn inside_a_table_typing_filters_and_s_sorts() {
    let (_d, mut app) = reading_csv(LAMPS, "commander");
    app.on_key(key(KeyCode::Right));
    assert_eq!(sheet_rows(&app), ["lamp", "chair", "big lamp"]);
    let shift = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT);
    app.on_key(key(KeyCode::Right));
    app.on_key(shift('S'));
    assert_eq!(sheet_rows(&app), ["chair", "lamp", "big lamp"]);
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    assert!(s.contains("by price ↑") && s.contains("column 2 of 3"), "{s}");
    app.on_key(shift('S'));
    assert_eq!(sheet_rows(&app), ["big lamp", "lamp", "chair"]);
    // the words of a row, in any order; the sorting stays
    type_text(&mut app, "lamp");
    assert_eq!(sheet_rows(&app), ["big lamp", "lamp"]);
    assert!(csv_screen(&mut app).contains("2 of 3 rows"));
    type_text(&mut app, "&tall");
    assert_eq!(sheet_rows(&app), ["lamp"]);
    app.on_paste("x\ny");
    let s = csv_screen(&mut app);
    assert!(s.contains("No row and no column has this. Esc shows all 3"), "{s}");
    // Esc: first the filter, then out; in again as it was left
    app.on_key(key(KeyCode::Esc));
    assert_eq!(sheet_rows(&app), ["big lamp", "lamp", "chair"]);
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal) && app.reading);
    app.on_key(key(KeyCode::Right));
    assert_eq!(sheet_rows(&app), ["big lamp", "lamp", "chair"]);
    app.on_key(shift('S'));
    assert_eq!(sheet_rows(&app), ["lamp", "chair", "big lamp"], "as in the file again");
}

#[test]
fn a_sums_up_the_rows_shown_and_v_shows_the_file_as_it_is() {
    let (_d, mut app) = reading_csv("item,score\nlamp,0.123456789\nchair,0.5\nbig lamp,0.25\n", "commander");
    let shift = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT);
    let s = csv_screen(&mut app);
    assert!(s.contains("0.1235") && !s.contains("0.12345") && s.contains("1 column, in full inside"), "{s}");
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    assert!(s.contains("Ø 0.2912") && s.contains("score  0.123456789"), "{s}");
    app.on_key(shift('A'));
    assert!(csv_screen(&mut app).contains("Σ 0.8735"));
    type_text(&mut app, "lamp");
    assert!(csv_screen(&mut app).contains("Σ 0.3735"));
    // made wide: not rounded
    app.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
    assert_eq!(csv_screen(&mut app).matches("0.123456789").count(), 2);
    // a click on it: the next one
    let r = app.hits.areas.iter().find(|(_, c)| *c == OnClick::Measure).unwrap().0;
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x, row: r.y, modifiers: KeyModifiers::NONE });
    assert_eq!(app.measure, crate::table::Measure::Range);
    // V: the file as it is written, still reading; again: the table
    let wait = |app: &mut App, table: bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while app.preview.as_ref().is_none_or(|p| matches!(p.body, crate::preview::Body::Table(_)) != table) {
            assert!(Instant::now() < end, "the preview never came");
            if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
                app.on_msg(m);
            }
        }
    };
    app.on_key(shift('V'));
    wait(&mut app, false);
    let s = csv_screen(&mut app);
    assert!(app.reading && s.contains("lamp,0.123456789") && s.contains("raw (:raw switches)"), "{s}");
    app.on_key(shift('V'));
    wait(&mut app, true);
    assert!(app.reading && csv_screen(&mut app).contains("0.1235"));
}

#[test]
fn cells_and_columns_are_copied() {
    let (_d, mut app) = reading_csv(LAMPS, "commander");
    app.on_key(key(KeyCode::Right));
    let ctrl = |c| KeyEvent::new(c, KeyModifiers::CONTROL);
    app.on_key(key(KeyCode::End));
    app.on_key(ctrl(KeyCode::End));
    app.on_key(ctrl(KeyCode::Char('c')));
    assert_eq!(app.edit_clip, "two, lines\nof it");
    // a column: only the rows shown, one line each
    type_text(&mut app, "lamp");
    app.on_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
    assert_eq!(app.edit_clip, "blue and tall\ntwo, lines of it");
    assert!(app.message.as_ref().unwrap().0.contains("2 cells of note"));
}

#[test]
fn on_the_names_columns_are_selected_copied_and_closed() {
    let (_d, mut app) = reading_csv(LAMPS, "commander");
    app.on_key(key(KeyCode::Right));
    let ctrl = |c| KeyEvent::new(c, KeyModifiers::CONTROL);
    let copy = KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT);
    let head = |app: &App| matches!(&app.mode, Mode::Table(s) if s.head);
    // above the first row, and down again
    app.on_key(key(KeyCode::Up));
    assert!(head(&app));
    app.on_key(key(KeyCode::Down));
    assert!(matches!(&app.mode, Mode::Table(s) if !s.head && s.row == 0));
    app.on_key(key(KeyCode::Up));
    app.on_key(ctrl(KeyCode::Char('c')));
    assert_eq!(app.edit_clip, "item");
    // closed: a mark, its name in the frame; still to be selected and copied
    app.on_key(key(KeyCode::Right));
    app.on_key(ctrl(KeyCode::Left));
    app.message = None;
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    assert!(s.contains("list.csv  price ") && s.contains("item    ‹ ›  note") && !s.contains("12.5"), "{s}");
    assert!(s.contains("lamp      │  blue and tall") && s.contains("chair     │ "), "a line where it is: {s}");
    // the mark after a name is on the cursor's ground, too
    app.on_key(key(KeyCode::Left));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = term.backend().buffer();
    let x = (0..130).find(|&x| b[(x, 1)].symbol() == "‹").unwrap();
    assert_eq!((b[(x, 1)].bg, b[(x + 1, 1)].bg == crate::theme::LAVENDER), (crate::theme::LAVENDER, false));
    app.on_key(key(KeyCode::Right));
    app.on_key(ch(' '));
    app.on_key(ch(' '));
    app.message = None;
    let s = csv_screen(&mut app);
    assert!(s.contains("2 columns selected") && s.contains("copy as CSV"), "{s}");
    type_text(&mut app, "lamp");
    assert!(head(&app), "filtering leaves the cursor on the names");
    app.on_key(copy);
    assert_eq!(app.edit_clip, "price,note\n12.5,blue and tall\n100,\"two, lines\nof it\"\n");
    assert!(app.message.as_ref().unwrap().0.contains("2 columns of 2 rows as CSV"));
    // the selected ones together: both open, both closed
    app.on_key(ctrl(KeyCode::Right));
    assert!(csv_screen(&mut app).contains("12.5"));
    app.on_key(ctrl(KeyCode::Left));
    assert!(csv_screen(&mut app).contains("item    ‹ ››"));
    // Esc: the filter, the selection, out
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(&app.mode, Mode::Table(s) if s.cols.is_empty() && s.view.len() == 3));
    // Enter on a name: closed or opened, and on to the next
    let closed = |app: &App| if let Mode::Table(s) = &app.mode { ((0..3).filter(|&c| s.shapes[c] == crate::table::Shape::Closed).collect::<Vec<_>>(), s.col) } else { panic!() };
    app.on_key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    assert!(head(&app) && closed(&app) == (vec![1, 2], 0));
    (0..3).for_each(|_| app.on_key(key(KeyCode::Enter)));
    assert_eq!(closed(&app), (vec![0], 2), "the last one: stays");
    app.on_key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    (0..3).for_each(|_| app.on_key(key(KeyCode::Enter)));
    assert_eq!(closed(&app).0, [1, 2]);
    // the marks can be clicked
    for shown in [true, false] {
        csv_screen(&mut app);
        let r = app.hits.areas.iter().find(|(_, c)| *c == OnClick::Fold(1)).unwrap().0;
        app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x, row: r.y, modifiers: KeyModifiers::NONE });
        assert_eq!(csv_screen(&mut app).contains("12.5"), shown);
    }
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn a_click_on_how_many_columns_dont_fit_goes_on_to_them() {
    let click = |app: &mut App| {
        let s = csv_screen(app);
        let found = app.hits.areas.iter().find(|(_, c)| matches!(c, OnClick::More { .. })).cloned();
        let Some((r, OnClick::More { col, .. })) = found else { return None };
        let line: String = s.lines().nth(r.y as usize).unwrap().chars().skip(r.x as usize).take(r.width as usize).collect();
        assert!(line.starts_with('+') && line.ends_with('›'), "{line:?} {s}");
        app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x, row: r.y, modifiers: KeyModifiers::NONE });
        Some(col)
    };
    let at = |app: &App, c: usize| matches!(&app.mode, Mode::Table(s) if s.col == c);
    let names: Vec<String> = (0..30).map(|i| format!("name{i}")).collect();
    // from the preview into the table, and on to its end
    let (_d, mut app) = reading_csv(&format!("{}\n{}\n", names.join(","), ["some words"; 30].join(",")), "commander");
    let mut last = 0;
    while let Some(col) = click(&mut app) {
        let s = csv_screen(&mut app);
        assert!(col > last && at(&app, col) && s.contains(&format!("name{col} ")), "{col} {s}");
        last = col;
    }
    let s = csv_screen(&mut app);
    assert!(last > 10 && s.contains("name29"), "{s}");
    // a table in a JSON file: from its preview, and from the tree
    let row = names.iter().map(|n| format!(r#""{n}": ["some", "words"]"#)).collect::<Vec<_>>().join(", ");
    let json = format!(r#"{{"list": [{{{row}}}, {{{row}}}, {{{row}}}]}}"#);
    for inside in [false, true] {
        let (_d, mut app) = reading_file("x.json", &json, "commander");
        if inside {
            app.on_key(key(KeyCode::Right));
        }
        let col = click(&mut app).expect("it doesn't fit");
        assert!(col > 0 && at(&app, col), "{}", csv_screen(&mut app));
        app.on_key(key(KeyCode::Esc));
        assert!(matches!(app.mode, Mode::Tree(_)));
    }
}

#[test]
fn what_is_looked_for_in_a_wide_table_comes_on_screen() {
    let names: Vec<String> = (0..40).map(|i| format!("name{i}x")).collect();
    let row = |r: usize| (0..40).map(|c| format!("cell {r} {c}x")).collect::<Vec<_>>().join(",");
    let csv = format!("{}\n{}\n{}\n{}\n", names.join(","), row(0), row(1), row(2));
    let at = |app: &App| {
        let Mode::Table(s) = &app.mode else { panic!() };
        (s.head, s.row, s.col, s.view.len())
    };
    let (_d, mut app) = reading_csv(&csv, "commander");
    app.on_key(key(KeyCode::Right));
    // in a cell far to the right
    csv_screen(&mut app);
    type_text(&mut app, "cell&30x");
    assert!(csv_screen(&mut app).contains("cell 1 30x"));
    assert_eq!(at(&app), (false, 0, 30, 3), "the cell with both words");
    app.on_key(key(KeyCode::Esc));
    // in the name of a column alone: to it, all rows stay
    app.on_key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    app.on_key(key(KeyCode::Home));
    type_text(&mut app, "name35");
    let s = csv_screen(&mut app);
    assert_eq!(at(&app), (false, 0, 35, 3), "{s}");
    assert!(s.contains("name35x") && s.contains("in the name of 1 column") && s.contains("next match"), "{s}");
    // one more letter off it: from where it was before
    app.on_key(key(KeyCode::Backspace));
    assert_eq!(at(&app).2, 3, "name3x");
    // Tab: on to the next, and around; Shift back
    for to in [30, 31] {
        app.on_key(key(KeyCode::Tab));
        assert_eq!(at(&app), (false, 0, to, 3));
    }
    (0..3).for_each(|_| app.on_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)));
    assert_eq!(at(&app).2, 39);
    // a name and something in a cell: where they meet
    app.on_key(key(KeyCode::Esc));
    type_text(&mut app, "name12x&2");
    assert_eq!((at(&app).0, at(&app).2), (false, 12));
    // neither
    type_text(&mut app, "zzz");
    assert!(csv_screen(&mut app).contains("No row and no column has this. Esc shows all 3"));
}

#[test]
fn closed_columns_with_what_is_looked_for_are_open_meanwhile() {
    let (_d, mut app) = reading_csv(LAMPS, "commander");
    let closed = |app: &App| if let Mode::Table(s) = &app.mode { (0..3).filter(|&c| s.shapes[c] == crate::table::Shape::Closed).collect::<Vec<_>>() } else { panic!() };
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Right));
    (0..2).for_each(|_| app.on_key(key(KeyCode::Enter)));
    assert_eq!(closed(&app), [1, 2]);
    // by a value, by a name, by none
    type_text(&mut app, "tall");
    assert!(closed(&app) == [1] && csv_screen(&mut app).contains("blue and tall"));
    app.on_key(key(KeyCode::Esc));
    assert_eq!(closed(&app), [1, 2], "closed again");
    type_text(&mut app, "pri");
    assert_eq!(closed(&app), [2]);
    type_text(&mut app, "x");
    assert_eq!(closed(&app), [1, 2]);
    // made wider meanwhile: stays
    app.on_key(key(KeyCode::Backspace));
    app.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
    app.on_key(key(KeyCode::Esc));
    assert_eq!(closed(&app), [2]);
}

#[test]
fn e_closes_all_columns_but_the_selected_ones_and_opens_them_again() {
    for (keys, e) in [("commander", 'E'), ("vim", 'e')] {
        let (_d, mut app) = reading_csv(LAMPS, keys);
        let closed = |app: &App| if let Mode::Table(s) = &app.mode { (0..3).filter(|&c| s.shapes[c] == crate::table::Shape::Closed).collect::<Vec<_>>() } else { panic!() };
        app.on_key(key(KeyCode::Right));
        app.on_key(key(KeyCode::Up));
        assert!(csv_screen(&mut app).contains(&format!("{e} close all")));
        app.on_key(ch(e));
        assert_eq!(closed(&app), [0, 1, 2]);
        let s = csv_screen(&mut app);
        assert!(s.contains(&format!("{e} open all")) && s.contains("esc back"), "{s}");
        app.on_key(ch(e));
        assert!(closed(&app).is_empty());
        // one is open, one is selected: that stays, the others close first
        app.on_key(ch(' '));
        app.on_key(key(KeyCode::Home));
        app.on_key(key(KeyCode::Up));
        app.on_key(ch(e));
        assert_eq!(closed(&app), [1, 2]);
        // looking for something: what has it stays open, the cursor where it is
        if keys == "vim" {
            app.on_key(ch('/'));
        }
        type_text(&mut app, "pri");
        app.on_key(key(KeyCode::Enter));
        if keys == "commander" {
            // (Enter closed it, for good)
            continue;
        }
        assert_eq!(closed(&app), [2]);
        app.on_key(ch(e));
        assert!(closed(&app).is_empty(), "all were closed: open");
        app.on_key(ch(e));
        assert!(closed(&app) == [2] && matches!(&app.mode, Mode::Table(s) if s.col == 1));
        app.on_key(key(KeyCode::Esc));
        assert_eq!(closed(&app), [1, 2]);
    }
}

#[test]
fn back_and_forward_through_the_tables_of_a_json_file() {
    let item = |n: usize| format!(r#"{{"id": {n}, "parts": [{{"name": "a{n}", "size": 1}}, {{"name": "b{n}", "size": 2}}, {{"name": "c{n}", "size": 3}}]}}"#);
    let json = format!(r#"{{"items": [{}, {}, {}], "other": 1}}"#, item(1), item(2), item(3));
    let (d, mut app) = reading_file("x.json", &json, "commander");
    let file = root(&d).join("x.json");
    let alt = |app: &mut App, c| app.on_key(KeyEvent::new(c, KeyModifiers::ALT));
    let way = |app: &App| match &app.mode {
        Mode::Table(s) => format!("{} {} {}", s.preview.json.as_ref().unwrap().path(s.node), s.row, s.col),
        Mode::Tree(_) => format!("tree {}", tree_at(app)),
        _ => "out".into(),
    };
    app.on_key(key(KeyCode::Right));
    alt(&mut app, KeyCode::Left);
    assert!(way(&app).starts_with("tree") && app.message.as_ref().unwrap().0.contains("Nothing before this"));
    // the tree, the table in it, a table in a cell of that
    (0..3).for_each(|_| app.on_key(key(KeyCode::Down)));
    let start = way(&app);
    app.on_key(key(KeyCode::Enter));
    app.on_key(key(KeyCode::Right));
    csv_screen(&mut app);
    let outer = way(&app);
    assert!(outer.starts_with(".items ") && outer.ends_with(" 1"), "{outer}");
    app.on_key(key(KeyCode::Enter));
    // ... filtered, a column closed
    app.on_key(key(KeyCode::Right));
    app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL));
    type_text(&mut app, "b");
    let inner = way(&app);
    let as_left = |app: &App| matches!(&app.mode, Mode::Table(s) if s.shapes[1] == crate::table::Shape::Closed && s.view.len() == 1 && s.filter.text() == "b");
    assert!(as_left(&app) && inner.contains(".parts "), "{inner}");
    // back to the start, and on again
    alt(&mut app, KeyCode::Left);
    assert_eq!(way(&app), outer);
    let s = csv_screen(&mut app);
    assert!(s.contains("history") && s.contains("esc back"), "{s}");
    alt(&mut app, KeyCode::Left);
    assert_eq!(way(&app), start);
    alt(&mut app, KeyCode::Right);
    alt(&mut app, KeyCode::Right);
    assert!(way(&app) == inner && as_left(&app));
    alt(&mut app, KeyCode::Right);
    assert!(way(&app) == inner && app.message.as_ref().unwrap().0.contains("Nothing after this"));
    // Esc out of it is a step as well: back leads into it again, with its way out
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    assert_eq!(way(&app), outer);
    alt(&mut app, KeyCode::Left);
    assert!(way(&app) == ".items[2].parts 0 1" || way(&app).contains(".parts "), "{}", way(&app));
    app.on_key(key(KeyCode::Esc));
    assert_eq!(way(&app), outer);
    // a cell edited: the places before have its new value
    app.on_key(key(KeyCode::Left));
    edit_cell(&mut app, "77");
    assert!(std::fs::read_to_string(&file).unwrap().contains("\"id\": 77"));
    app.on_key(ch('T'));
    assert!(way(&app).starts_with("tree"));
    alt(&mut app, KeyCode::Left);
    assert!(csv_screen(&mut app).contains("77"));
    while app.places.there().0 {
        alt(&mut app, KeyCode::Left);
        assert!(way(&app).contains(".parts ") || csv_screen(&mut app).contains("77"), "{}", way(&app));
    }
    assert_eq!(way(&app), start);
    // going elsewhere drops what was ahead
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.places.there(), (true, false));
    // another file: none of it
    app.on_key(KeyEvent::new(KeyCode::Char('V'), KeyModifiers::SHIFT));
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn a_json_file_that_is_a_list_with_tables_in_it_shows_them_in_place() {
    let lamps = (0..3).map(|i| format!(r#"{{"level": {i}, "color": "blue{i}"}}"#)).collect::<Vec<_>>().join(", ");
    let rooms = (0..4).map(|i| format!(r#"{{"size": {i}0, "floor": "wood{i}"}}"#)).collect::<Vec<_>>().join(", ");
    let json = format!(r#"[{{"data": [{lamps}], "name": "lamps"}}, {{"data": [{rooms}], "name": "rooms"}}]"#);
    let (_d, mut app) = reading_file("x.json", &json, "commander");
    // both are open at once, in the preview, too
    let s = csv_screen(&mut app);
    assert!(s.contains("data") && s.contains("lamps") && s.contains("blue2") && s.contains("wood3"), "{s}");
    app.on_key(key(KeyCode::Right));
    assert_eq!(tree_at(&app), ".[0]");
    for c in [KeyCode::Up, KeyCode::Home, KeyCode::PageUp] {
        app.on_key(key(c));
        assert_eq!(tree_at(&app), ".[0]", "never on the names of the columns");
    }
    // Enter: into the one open in this row, and back out onto it
    app.on_key(key(KeyCode::Enter));
    assert_eq!(sheet_rows(&app), ["0", "1", "2"]);
    app.on_key(key(KeyCode::Esc));
    assert_eq!(tree_at(&app), ".[0]");
    app.on_key(key(KeyCode::Left));
    let s = csv_screen(&mut app);
    assert!(!s.contains("blue2") && s.contains("▸ 3× [level") && s.contains("wood3"), "{s}");
    // closed, Enter: all of it as a table; into the one in a cell; out again
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(&app.mode, Mode::Table(s) if s.view.len() == 2));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(sheet_rows(&app), ["0", "1", "2"]);
    app.on_key(ch('T'));
    assert_eq!(tree_at(&app), ".[0].data[0]");
    app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    assert_eq!(tree_at(&app), ".[0]");
    // what is looked for is gone to, in its table
    type_text(&mut app, "wood2");
    settle(&mut app);
    app.on_key(key(KeyCode::Enter));
    let s = csv_screen(&mut app);
    assert!(tree_at(&app) == ".[1].data[2]" && s.contains("size  floor"), "{} {s}", tree_at(&app));
    // lists without tables, and logs, are tables as before
    for (name, text) in [("a.json", r#"[{"a": 1, "b": [1, 2]}, {"a": 2, "b": []}]"#.to_string()), ("b.jsonl", format!("{{\"data\": [{lamps}]}}\n{{\"data\": [{rooms}]}}\n"))] {
        let (_d, mut app) = reading_file(name, &text, "commander");
        app.on_key(key(KeyCode::Right));
        assert!(matches!(app.mode, Mode::Table(_)), "{name}");
    }
}

#[test]
fn enter_edits_a_value_in_a_json_tree() {
    for keys in ["commander", "vim"] {
        let text = r#"{"name": "a lamp", "size": 12, "on": null, "tags": [], "more": {"x": 1}}"#;
        let (d, mut app) = reading_file("x.json", text, keys);
        let file = root(&d).join("x.json");
        let on_disk = || std::fs::read_to_string(&file).unwrap();
        app.on_key(key(KeyCode::Right));
        let s = csv_screen(&mut app);
        assert!(tree_at(&app) == ".name" && s.contains("enter edit"), "{s}");
        let edit = |app: &mut App, new: &str| {
            app.on_key(key(KeyCode::Enter));
            type_text(app, new);
            let s = csv_screen(app);
            assert!(s.contains("enter save") && s.contains(new), "{s}");
            app.on_key(key(KeyCode::Enter));
            settle(app);
        };
        // (letters are text now, not commands)
        edit(&mut app, "q\"U");
        assert_eq!(on_disk(), text.replace("a lamp", "q\\\"U"));
        assert!(tree_at(&app) == ".name" && csv_screen(&mut app).contains("name q\"U"));
        // Esc: as it was
        app.on_key(key(KeyCode::Enter));
        type_text(&mut app, "no");
        app.on_key(key(KeyCode::Esc));
        assert!(matches!(&app.mode, Mode::Tree(t) if t.edit.is_none()));
        // a number stays one
        app.on_key(key(KeyCode::Down));
        edit(&mut app, "big");
        assert!(app.message.as_ref().unwrap().0.contains("is no number"));
        app.on_key(key(KeyCode::Esc));
        edit(&mut app, "13.5");
        assert!(on_disk().contains(r#""size": 13.5,"#));
        // undone one by one, and again
        let (undo, redo) = if keys == "vim" { ('u', 'Y') } else { ('U', 'Y') };
        for (c, size) in [(undo, "12"), (redo, "13.5"), (undo, "12"), (undo, "12")] {
            app.on_key(ch(c));
            settle(&mut app);
            assert!(on_disk().contains(&format!(r#""size": {size},"#)) && csv_screen(&mut app).contains(&format!("size {size}")));
        }
        assert_eq!(on_disk(), text);
        // what holds others opens, an empty list isn't edited
        (0..2).for_each(|_| app.on_key(key(KeyCode::Down)));
        app.on_key(key(KeyCode::Enter));
        assert!(tree_at(&app) == ".tags" && matches!(&app.mode, Mode::Tree(t) if t.edit.is_none()));
        // changed meanwhile: not written over
        app.on_key(key(KeyCode::Home));
        app.on_key(key(KeyCode::Enter));
        std::fs::write(&file, "{}").unwrap();
        type_text(&mut app, "new");
        app.on_key(key(KeyCode::Enter));
        settle(&mut app);
        assert!(on_disk() == "{}" && app.message.as_ref().unwrap().0.contains("changed on disk"));
    }
}

#[test]
fn back_leads_to_what_was_looked_for_in_a_tree() {
    let (_d, mut app) = reading_file("x.json", r#"{"one": {"lamp": 1}, "two": {"lamp": 2}, "three": 3}"#, "vim");
    app.on_key(key(KeyCode::Right));
    app.on_key(ch('/'));
    type_text(&mut app, "lamp");
    settle(&mut app);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Enter));
    assert!(tree_at(&app) == ".two.lamp" && matches!(&app.mode, Mode::Tree(t) if t.found.is_none()));
    app.on_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::ALT));
    assert!(tree_at(&app) == ".two.lamp" && matches!(&app.mode, Mode::Tree(t) if t.found.is_some() && t.filter.text() == "lamp"));
    app.on_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::ALT));
    assert!(matches!(&app.mode, Mode::Tree(t) if t.found.is_none()));
}

#[test]
fn a_table_of_one_row_has_no_line_after_it() {
    let json = r#"{"one": [{"rate": 160, "filters": [], "name": "a"}], "more": [{"rate": 1, "filters": [], "name": "a", "on": {}}, {"rate": 2, "filters": [1, 2], "name": "b", "on": {}}]}"#;
    let (_d, mut app) = reading_file("x.json", json, "commander");
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Enter));
    let s = csv_screen(&mut app);
    assert!(s.contains("160") && !s.contains("Ø") && !s.contains("text"), "{s}");
    assert!(!app.hits.areas.iter().any(|a| a.1 == OnClick::Measure));
    app.on_key(key(KeyCode::Esc));
    while tree_at(&app) != ".more" {
        app.on_key(key(KeyCode::Down));
    }
    app.on_key(key(KeyCode::Enter));
    let s = csv_screen(&mut app);
    let foot = s.lines().find(|l| l.contains("Ø 1.5")).unwrap_or_else(|| panic!("{s}"));
    let at = |w: &str| foot.find(w).unwrap_or_else(|| panic!("{w}: {foot}"));
    assert!(at("list") < at("text") && at("text") < at("object"), "{foot}");
    // one left by the filter: still one of several
    type_text(&mut app, "name:b");
    assert!(csv_screen(&mut app).contains("Ø 2"));
}

#[test]
fn a_widened_column_gets_its_usual_width_back_first() {
    use crate::table::Shape;
    for on_names in [false, true] {
        let (_d, mut app) = reading_csv("item,price\nlamp,120\nbox,12\n", "commander");
        app.on_key(key(KeyCode::Right));
        if on_names {
            app.on_key(key(KeyCode::Up));
        }
        let mut press = |c: KeyCode| {
            app.on_key(KeyEvent::new(c, KeyModifiers::CONTROL));
            let Mode::Table(s) = &app.mode else { panic!() };
            s.shapes[0]
        };
        let shapes = [KeyCode::Right, KeyCode::Left, KeyCode::Left, KeyCode::Right].map(&mut press);
        assert_eq!(shapes, [Shape::Full, Shape::Fitting, Shape::Closed, Shape::Fitting], "on the names: {on_names}");
    }
    // several selected: a widened one first, then all of them
    let (_d, mut app) = reading_csv("item,price\nlamp,120\nbox,12\n", "commander");
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Up));
    app.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
    app.on_key(ch(' '));
    app.on_key(ch(' '));
    for shape in [Shape::Fitting, Shape::Closed] {
        app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL));
        assert!(matches!(&app.mode, Mode::Table(s) if s.shapes == [shape; 2]), "{shape:?}");
    }
}

#[test]
fn backspace_goes_back_as_esc_does() {
    let json = r#"{"rows": [{"a": 1, "b": 2}, {"a": 3, "b": 4}]}"#;
    for keys in ["commander", "vim"] {
        let (_d, mut app) = reading_file("x.json", json, keys);
        app.on_key(key(KeyCode::Right));
        app.on_key(key(KeyCode::Enter));
        assert!(matches!(app.mode, Mode::Table(_)));
        // what is typed first, a letter at a time
        type_text(&mut app, if keys == "vim" { "/3" } else { "3" });
        app.on_key(key(KeyCode::Backspace));
        assert!(matches!(&app.mode, Mode::Table(s) if s.view.len() == 2), "{keys}");
        if keys == "vim" {
            app.on_key(key(KeyCode::Backspace));
            assert!(matches!(&app.mode, Mode::Table(s) if !s.typing));
        }
        app.on_key(key(KeyCode::Backspace));
        assert!(matches!(app.mode, Mode::Tree(_)), "{keys}");
        app.on_key(key(KeyCode::Backspace));
        assert!(matches!(app.mode, Mode::Normal) && app.reading, "{keys}");
    }
}

#[test]
fn a_value_is_looked_for_by_its_name() {
    // in a table: the cursor goes to that column, the value is marked there alone
    let (_d, mut app) = reading_csv("item,price,size\nlamp,120,12\nchair,7,120\nbox,12,1\n", "commander");
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "pri:12");
    assert_eq!(sheet_rows(&app), ["lamp", "box"]);
    assert!(matches!(&app.mode, Mode::Table(s) if s.col == 1));
    app.on_key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = term.backend().buffer();
    let marked = |y: u16| (42..130).filter(|&x| b[(x, y)].fg == crate::theme::PEACH).map(|x| b[(x, y)].symbol()).collect::<String>();
    assert_eq!((marked(1), marked(2), marked(3)), ("pri".into(), "12".into(), "12".into()));
    // with another word, and none
    type_text(&mut app, "&box");
    assert_eq!(sheet_rows(&app), ["box"]);
    app.on_key(key(KeyCode::Esc));
    type_text(&mut app, "price:99");
    assert!(csv_screen(&mut app).contains("No row and no column has this"));
    // Tab without a row: nowhere to go
    for c in [KeyCode::Tab, KeyCode::BackTab] {
        app.on_key(key(c));
        assert!(sheet_rows(&app).is_empty());
    }
    // a space after the colon selects no row, it is part of this
    app.on_key(key(KeyCode::Esc));
    type_text(&mut app, "price: 12");
    assert_eq!(sheet_rows(&app), ["lamp", "box"]);
    assert!(matches!(&app.mode, Mode::Table(s) if s.picked.is_empty() && s.words() == ["price:12"]));
    app.on_key(key(KeyCode::Tab));
    assert!(matches!(&app.mode, Mode::Table(s) if (s.row, s.col) == (1, 1)));
    app.on_key(ch(' '));
    assert!(matches!(&app.mode, Mode::Table(s) if s.picked.len() == 1), "and else it selects");
    // in a tree: such a key, and the entries of its list
    let (_d, mut app) = reading_file("x.json", r#"{"lamp": {"price": 120, "size": 12}, "chair": {"price": 7, "size": 120}, "prices": [5, 12]}"#, "commander");
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "pri:12");
    settle(&mut app);
    let hits = |app: &App| if let Mode::Tree(t) = &app.mode { let mut h: Vec<String> = t.found.as_ref().unwrap().hits.iter().map(|&n| t.json.path(n)).collect(); h.sort(); h } else { panic!() };
    assert_eq!(hits(&app), [".lamp.price", ".prices[1]"]);
    type_text(&mut app, "0");
    settle(&mut app);
    assert_eq!(hits(&app), [".lamp.price"]);
    app.on_key(key(KeyCode::Esc));
    type_text(&mut app, "price:");
    settle(&mut app);
    assert_eq!(hits(&app), [".chair.price", ".lamp.price", ".prices"]);
}

#[test]
fn matches_are_gone_to_through_names_and_cells() {
    let (_d, mut app) = reading_csv("blue,price,note\nred,1,blue\ngreen,2,none\nblue,3,bluer\n", "vim");
    let at = |app: &App| if let Mode::Table(s) = &app.mode { (s.head, s.table_row(), s.col) } else { panic!() };
    app.on_key(key(KeyCode::Right));
    app.on_key(ch('/'));
    type_text(&mut app, "blue");
    assert_eq!(at(&app), (false, Some(0), 0), "in view: the cursor stays");
    app.on_key(key(KeyCode::Enter));
    for to in [(false, Some(0), 2), (false, Some(2), 0), (false, Some(2), 2), (true, Some(0), 0), (false, Some(0), 2)] {
        app.on_key(ch('n'));
        assert_eq!(at(&app), to);
    }
    app.on_key(ch('N'));
    assert_eq!(at(&app), (true, Some(0), 0));
    // sorting leaves the cursor in its column
    app.on_key(key(KeyCode::Right));
    app.on_key(ch('s'));
    assert_eq!(at(&app).2, 1);
}

/// The cell under the cursor replaced and saved.
fn edit_cell(app: &mut App, new: &str) {
    let head = matches!(&app.mode, Mode::Table(s) if s.head);
    app.on_key(if head { ch('R') } else { key(KeyCode::Enter) });
    assert!(matches!(&app.mode, Mode::Table(s) if s.edit.is_some()), "{:?}", app.message);
    type_text(app, new);
    app.on_key(key(KeyCode::Enter));
    settle(app);
    assert!(matches!(&app.mode, Mode::Table(s) if s.edit.is_none()), "{:?}", app.message);
}

#[test]
fn enter_edits_a_cell_of_a_csv_file_and_undo_takes_it_back() {
    let (d, mut app) = reading_csv(LAMPS, "commander");
    let file = root(&d).join("list.csv");
    let on_disk = || std::fs::read_to_string(&file).unwrap();
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    app.on_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
    assert_eq!(sheet_rows(&app), ["chair", "lamp", "big lamp"]);
    app.on_key(key(KeyCode::Home));
    // Esc leaves it as it was, and so does Enter with nothing typed
    app.on_key(key(KeyCode::Enter));
    type_text(&mut app, "99");
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    assert!(s.contains("99") && s.contains("enter save"), "{s}");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Enter));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(on_disk(), LAMPS);
    // saved: only this cell; the rows stay where they are, the average is of the new ones
    edit_cell(&mut app, "70");
    assert_eq!(on_disk(), LAMPS.replace("chair,7,", "chair,70,"));
    assert_eq!(sheet_rows(&app), ["chair", "lamp", "big lamp"]);
    assert!(csv_screen(&mut app).contains("Ø 60.833"));
    // in quotes where it has to be; a pasted line break is a space
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Enter));
    app.on_paste("red, \"old\"\n");
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(on_disk(), LAMPS.replace("chair,7,", "chair,70,\"red, \"\"old\"\"\""));
    // U, twice
    app.on_key(ch('U'));
    settle(&mut app);
    app.on_key(ch('U'));
    settle(&mut app);
    assert_eq!(on_disk(), LAMPS);
    assert!(matches!(&app.mode, Mode::Table(_)) && csv_screen(&mut app).contains("Ø 39.833"));
    // several lines: not here
    app.on_key(key(KeyCode::End));
    app.on_key(key(KeyCode::Enter));
    assert!(app.message.as_ref().unwrap().0.contains("several lines"));
    // the name of a column
    app.on_key(key(KeyCode::Home));
    app.on_key(key(KeyCode::Up));
    edit_cell(&mut app, "remark");
    assert_eq!(on_disk(), LAMPS.replace("note", "remark"));
    // changed meanwhile: nothing is written over it
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Enter));
    type_text(&mut app, "x");
    std::fs::write(&file, "other,file\n1,2\n").unwrap();
    app.on_key(key(KeyCode::Enter));
    settle(&mut app);
    assert_eq!(on_disk(), "other,file\n1,2\n");
    assert!(app.message.as_ref().unwrap().0.contains("changed on disk"));
    assert!(matches!(&app.mode, Mode::Table(s) if s.edit.is_some()), "what was typed is still there");
}

#[test]
fn a_file_too_big_or_not_utf_8_is_not_edited_by_cells() {
    let (d, mut app) = reading_csv(LAMPS, "commander");
    app.on_key(key(KeyCode::Right));
    app.cfg.edit_max_bytes = 10;
    app.on_key(key(KeyCode::Enter));
    assert!(app.message.as_ref().unwrap().0.contains("Too big to edit here"));
    // (with its byte order mark it stays as it was)
    app.cfg.edit_max_bytes = 1000;
    let (d2, mut app) = reading_csv("\u{feff}a,b\r\n1,2\r\n", "vim");
    app.on_key(key(KeyCode::Right));
    edit_cell(&mut app, "5");
    assert_eq!(std::fs::read_to_string(root(&d2).join("list.csv")).unwrap(), "\u{feff}a,b\r\n5,2\r\n");
    app.on_key(ch('u'));
    settle(&mut app);
    assert_eq!(std::fs::read_to_string(root(&d2).join("list.csv")).unwrap(), "\u{feff}a,b\r\n1,2\r\n");
    drop(d);
}

#[test]
fn enter_edits_a_value_in_a_table_of_json() {
    let text = "{\n  \"rows\": [\n    {\"id\": 1, \"name\": \"lamp\", \"on\": true, \"size\": {\"w\": 3}},\n    {\"id\": 2, \"name\": \"5\", \"on\": null, \"size\": {\"w\": 4.50}}\n  ], // all\n  \"z\": 1\n}\n";
    let (d, mut app) = reading_file("x.jsonc", text, "commander");
    let on_disk = || std::fs::read_to_string(root(&d).join("x.jsonc")).unwrap();
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Table(_)));
    // a number stays one
    edit_cell(&mut app, "12");
    assert_eq!(on_disk(), text.replace("\"id\": 1", "\"id\": 12"));
    app.on_key(key(KeyCode::Enter));
    type_text(&mut app, "1,5");
    app.on_key(key(KeyCode::Enter));
    assert!(app.message.as_ref().unwrap().0.contains("no number"), "{:?}", app.message);
    app.on_key(key(KeyCode::Esc));
    app.on_key(ch('U'));
    settle(&mut app);
    assert_eq!(on_disk(), text);
    // and a text, whatever is in it
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Right));
    edit_cell(&mut app, "7 \"x\"");
    assert_eq!(on_disk(), text.replace("\"5\"", r#""7 \"x\"""#));
    // null can become anything; inside an object, too
    app.on_key(key(KeyCode::Right));
    edit_cell(&mut app, "false");
    app.on_key(key(KeyCode::Right));
    edit_cell(&mut app, "9");
    let now = text.replace("\"5\"", r#""7 \"x\"""#).replace("null", "false").replace("4.50", "9");
    assert_eq!(on_disk(), now);
    // the tree it was opened from has it, too
    app.on_key(key(KeyCode::Esc));
    assert_eq!(tree_at(&app), ".rows");
    let s = csv_screen(&mut app);
    assert!(s.contains("7 \"x\"") && s.contains("false"), "{s}");
}

#[test]
fn a_click_sorts_by_a_column_or_goes_to_a_cell() {
    let (_d, mut app) = reading_csv(LAMPS, "commander");
    let click = |app: &mut App, what: OnClick| {
        csv_screen(app);
        let r = app.hits.areas.iter().find(|(_, c)| *c == what).unwrap_or_else(|| panic!("{what:?} can't be clicked")).0;
        app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x, row: r.y, modifiers: KeyModifiers::NONE });
    };
    click(&mut app, OnClick::Cell(Some(2), 1));
    let at = |app: &App| match &app.mode {
        Mode::Table(s) => (s.table_row(), s.col),
        _ => panic!("not in the table"),
    };
    assert_eq!(at(&app), (Some(2), 1));
    click(&mut app, OnClick::Cell(None, 0));
    assert_eq!(sheet_rows(&app), ["big lamp", "chair", "lamp"]);
    assert_eq!(at(&app), (Some(2), 0), "the same row under the cursor");
}

#[test]
fn inside_a_table_with_the_vim_keys() {
    let (_d, mut app) = reading_csv(LAMPS, "vim");
    for c in "llsG".chars() {
        app.on_key(ch(c));
    }
    assert_eq!(sheet_rows(&app), ["chair", "lamp", "big lamp"]);
    for c in "/chair".chars() {
        app.on_key(ch(c));
    }
    assert_eq!(sheet_rows(&app), ["chair"]);
    app.on_key(key(KeyCode::Enter));
    app.on_key(ch('c'));
    assert_eq!(app.edit_clip, "7");
}

#[test]
fn closed_columns_scrolling_and_quick_edit_of_a_table() {
    let mut csv = String::from("id,name\n");
    (0..25_000).for_each(|i| csv.push_str(&format!("{i},row {i}\n")));
    let (_d, mut app) = reading_csv(&csv, "commander");
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL));
    let s = csv_screen(&mut app);
    assert!(!s.contains("row 1 "), "{s}");
    // (on the Mac: Shift)
    app.mac_keys = true;
    app.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));
    app.on_key(key(KeyCode::End));
    let s = csv_screen(&mut app);
    assert!(s.contains("row 24999") && s.contains("name"), "{s}");
    // many rows: a worker filters them
    type_text(&mut app, "24998");
    let end = Instant::now() + Duration::from_secs(10);
    while matches!(&app.mode, Mode::Table(s) if s.working) {
        assert!(Instant::now() < end, "never done");
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.on_msg(m);
        }
    }
    assert_eq!(sheet_rows(&app), ["24998"]);
    app.on_key(key(KeyCode::F(4)));
    let Mode::Edit(ed) = &app.mode else { panic!("quick edit") };
    assert!(ed.lines.len() > 25_000);
}

#[test]
fn f_gives_the_file_the_whole_width_until_back_in_the_list() {
    let (_d, mut app) = reading_csv(LAMPS, "commander");
    let f = KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT);
    assert!(csv_screen(&mut app).contains("alpha.txt"));
    app.on_key(f);
    assert!(!csv_screen(&mut app).contains("alpha.txt"));
    app.on_key(key(KeyCode::Right));
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    assert!(!s.contains("alpha.txt") && s.contains("column 1 of 3") && s.contains("esc back"), "{s}");
    app.on_key(f);
    assert!(csv_screen(&mut app).contains("alpha.txt"), "the list beside it again");
    app.on_key(f);
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Esc));
    assert!(!app.full && csv_screen(&mut app).contains("alpha.txt"));
    // from the list at once; what is typed over the list shows it
    app.on_key(f);
    assert!(app.reading && !csv_screen(&mut app).contains("alpha.txt"));
    app.on_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
    assert!(csv_screen(&mut app).contains("alpha.txt"), "renaming is done in the list");
}

#[test]
fn selected_rows_of_a_table_are_compared_and_count_alone() {
    let (_d, mut app) = reading_csv("item,color,price\nlamp,blue,10\nchair,red,20\nsofa,blue,40\ntable,green,80\n", "commander");
    app.on_key(key(KeyCode::Right));
    let picked = |app: &App| match &app.mode {
        Mode::Table(s) => s.picked.clone(),
        _ => panic!("not in the table"),
    };
    // Space selects and goes on, also while filtering
    app.on_key(ch(' '));
    type_text(&mut app, "sofa");
    app.on_key(ch(' '));
    assert_eq!(picked(&app), [0, 2]);
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    assert!(s.contains("lamp") && !s.contains("chair") && s.contains("2 selected") && s.contains("Ø 25"), "{s}");
    // sorting sorts them, too; C copies them alone
    app.on_key(key(KeyCode::Esc));
    app.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
    let shift = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT);
    app.on_key(shift('S'));
    app.on_key(shift('S'));
    assert_eq!(picked(&app), [2, 0]);
    app.on_key(shift('C'));
    assert_eq!(app.edit_clip, "40\n10");
    // `&` between words
    type_text(&mut app, "blue&la");
    assert_eq!(sheet_rows(&app), ["lamp"]);
    app.on_key(key(KeyCode::Esc));
    // what is the same is faint, what differs isn't
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = term.backend().buffer();
    let color = |word: &str| {
        let i = (0..b.content.len()).find(|&i| (word.chars().enumerate()).all(|(k, c)| b.content.get(i + k).is_some_and(|x| x.symbol() == c.to_string()))).unwrap();
        b.content[i].fg
    };
    assert_eq!((color("blue"), color("sofa")), (crate::theme::OVERLAY0, crate::theme::GREEN));
    // (without the notice of the copying, which covers a corner)
    app.message = None;
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = term.backend().buffer();
    // the names, the rows and right after them what they come to; the cursor's row has no gaps
    let Mode::Table(t) = &app.mode else { panic!() };
    let (x, right) = (b.content.iter().position(|c| c.symbol() == "╮").unwrap() as u16 + 3, 126);
    let end = 2 + t.view.len() as u16;
    let average = (x..right).find(|&x| b[(x, end)].symbol() == "Ø").unwrap();
    assert_eq!((b[(x, 1)].fg, b[(x, 1)].bg), (b[(average, end)].fg, b[(x, end + 1)].bg));
    let y = 2 + t.row as u16;
    assert!((x..right).all(|x| b[(x, y)].bg != b[(x, end + 1)].bg), "a gap in the cursor's row");
    // Esc: the filter (above), the selection, out
    assert_eq!(picked(&app).len(), 2);
    app.on_key(key(KeyCode::Esc));
    assert!(picked(&app).is_empty());
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn selected_rows_stay_at_the_edge_they_scroll_out_by() {
    let text: String = (1..=60).map(|i| format!("row-{i:02},{i}\n")).collect();
    let (_d, mut app) = reading_csv(&format!("item,price\n{text}"), "commander");
    app.on_key(key(KeyCode::Right));
    app.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
    let times = |app: &mut App, code, n| (0..n).for_each(|_| app.on_key(key(code)));
    // the rows on screen, top to bottom
    let rows = |app: &mut App| -> Vec<u32> {
        let s = csv_screen(app);
        s.lines().filter_map(|l| l.split("row-").nth(1)?.get(..2)?.parse().ok()).collect()
    };
    app.on_key(ch(' ')); // 1
    times(&mut app, KeyCode::Down, 1);
    app.on_key(ch(' ')); // 3
    let (first, end) = (rows(&mut app), csv_screen(&mut app));
    assert!(first.windows(2).all(|w| w[1] == w[0] + 1 || w[1] == 4 || w[0] == *first.iter().max().unwrap()), "in view: not repeated {first:?}");
    assert_eq!(first[0], 1);
    assert!(end.lines().nth(21).unwrap().contains("││ text "), "many rows: at the bottom {end}");
    assert!(end.contains("2 selected · Σ 4 · Ø 2 · [1 – 3] · column 2 of 2"), "{end}");
    // out of view: on top, and the cursor always on screen, step by step
    for down in [true, false] {
        for _ in 0..60 {
            times(&mut app, if down { KeyCode::Down } else { KeyCode::Up }, 1);
            let seen = rows(&mut app);
            let Mode::Table(s) = &app.mode else { panic!() };
            let on = s.table_row().unwrap() as u32 + 1;
            // (the line below the table doesn't name the item: the cursor is in the price)
            assert!([1, 3, on].iter().all(|r| seen.iter().filter(|x| *x == r).count() == 1), "{on}: {seen:?}");
            assert!(seen.is_sorted(), "{seen:?}");
        }
        if down {
            assert_eq!(rows(&mut app)[..2], [1, 3]);
            assert_eq!(rows(&mut app).last(), Some(&60));
        }
    }
    // one further down: at the bottom when back on top
    app.on_key(key(KeyCode::End));
    app.on_key(ch(' '));
    if std::env::var_os("SHOW").is_some() {
        println!("{}", csv_screen(&mut app));
    }
    app.on_key(key(KeyCode::Home));
    let seen = rows(&mut app);
    assert!(seen[..3] == [1, 2, 3] && seen[seen.len() - 2] < 59 && seen.last() == Some(&60), "{seen:?}");
    if std::env::var_os("SHOW").is_some() {
        println!("{}", csv_screen(&mut app));
    }
    // many: at most half of the room, and how many more
    (0..40).for_each(|_| app.on_key(ch(' ')));
    let s = csv_screen(&mut app);
    assert!(s.contains("more selected"), "{s}");
    let seen = rows(&mut app);
    assert!(seen.contains(&40) && seen.contains(&60), "{seen:?}");
}

const PROJECT: &str = r#"{
  "version": 3,
  "settings": {"theme": "dark", "scale": 1.25, "window": {"place": {"x": 10, "y": 20}}},
  "items": [
    {"id": 1, "name": "lamp", "size": {"w": 3, "h": 4}, "tags": ["blue", "tall"]},
    {"id": 2, "name": "chair", "size": {"w": 5, "h": 6}},
    {"id": 3, "name": "sofa", "size": {"w": 20, "h": 8}}
  ]
}
"#;

/// The way to the value the cursor is on.
fn tree_at(app: &App) -> String {
    let Mode::Tree(t) = &app.mode else { panic!("not in the tree") };
    t.node().map(|n| t.json.path(n)).unwrap_or_default()
}

#[test]
fn a_json_file_is_a_tree_with_tables_in_it() {
    let (_d, mut app) = reading_file("project.json", PROJECT, "commander");
    let show = |s: &str| {
        if std::env::var_os("SHOW").is_some() {
            println!("{s}");
        }
    };
    let s = csv_screen(&mut app);
    show(&s);
    assert!(s.contains("object, 3 keys") && s.contains("▾ items") && s.contains("size.w") && s.contains("theme dark") && !s.contains("Ø"), "{s}");
    app.on_key(key(KeyCode::Right));
    assert_eq!(tree_at(&app), ".version");
    // ← closes, or goes to what it is in; → opens, or goes in
    (0..5).for_each(|_| app.on_key(key(KeyCode::Down)));
    assert_eq!(tree_at(&app), ".settings.window.place");
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Down));
    let s = csv_screen(&mut app);
    show(&s);
    assert_eq!(tree_at(&app), ".settings.window.place.y");
    assert!(s.contains("project.json  .settings.window.place.y  20 ─") && s.contains("─ 30 values · type to find"), "{s}");
    app.on_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
    assert_eq!(app.edit_clip, ".settings.window.place.y");
    (0..3).for_each(|_| app.on_key(key(KeyCode::Left)));
    assert_eq!(tree_at(&app), ".settings.window");
    // a list of similar objects: a table, and back
    app.on_key(key(KeyCode::End));
    assert_eq!(tree_at(&app), ".items[2]");
    let s = csv_screen(&mut app);
    show(&s);
    assert!(s.contains("enter into the table"), "{s}");
    // Enter: into it, onto this row; Esc: back; ←: to its start
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(&app.mode, Mode::Table(s) if s.row == 2));
    app.on_key(key(KeyCode::Left));
    assert!(matches!(app.mode, Mode::Table(_)), "← stays in it");
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Left));
    assert_eq!(tree_at(&app), ".items");
    app.on_key(key(KeyCode::Enter));
    app.on_key(key(KeyCode::Home));
    assert_eq!(sheet_rows(&app), ["1", "2", "3"]);
    let s = csv_screen(&mut app);
    show(&s);
    assert!(s.contains("size.w") && s.contains("Ø 9.3333") && s.contains("project.json  .items[0].id ") && s.contains("─ 3 rows"), "{s}");
    type_text(&mut app, "lamp");
    (0..4).for_each(|_| app.on_key(key(KeyCode::Right)));
    // Enter stays, as there are several values in the cell; T: its row in the tree; the table as
    // it was when gone into again
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Table(_)) && app.message.as_ref().unwrap().0.contains("T shows the row in the tree"));
    app.on_key(ch('T'));
    assert_eq!(tree_at(&app), ".items[0]");
    (0..3).for_each(|_| app.on_key(key(KeyCode::Left)));
    assert_eq!(tree_at(&app), ".items");
    app.on_key(key(KeyCode::Enter));
    assert_eq!(sheet_rows(&app), ["1"]);
    app.on_key(key(KeyCode::Esc));
    // Esc: the filter, then back
    app.on_key(key(KeyCode::Esc));
    assert_eq!(tree_at(&app), ".items");
    // → opens its first rows in the tree
    app.on_key(key(KeyCode::Left));
    assert!(csv_screen(&mut app).contains("items \u{e0b6}3×\u{e0b4} [id"));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    assert_eq!(tree_at(&app), ".items[0]");
    app.on_key(key(KeyCode::Esc));
    assert!(app.reading && matches!(app.mode, Mode::Normal));
    // as it was left
    app.on_key(key(KeyCode::Right));
    assert_eq!(tree_at(&app), ".items[0]");
}

#[test]
fn q_quits_from_inside_a_file() {
    for (keys, quit) in [("commander", 'Q'), ("vim", 'q'), ("vim", 'Q')] {
        for (name, text) in [("project.json", PROJECT), ("list.csv", LAMPS)] {
            let (_d, mut app) = reading_file(name, text, keys);
            app.on_key(key(KeyCode::Right));
            assert!(matches!(app.mode, Mode::Tree(_) | Mode::Table(_)));
            app.on_key(ch(quit));
            assert!(app.quit, "{keys} {name}");
        }
    }
    // (typed into the filter it is a letter; while something is copied it asks)
    let (_d, mut app) = reading_file("project.json", PROJECT, "vim");
    app.on_key(ch('/'));
    app.on_key(ch('q'));
    assert!(!app.quit);
    app.on_key(key(KeyCode::Esc));
    app.pending = 1;
    app.on_key(ch('q'));
    assert!(!app.quit && matches!(app.mode, Mode::QuitBusy));
}

#[test]
fn what_is_open_in_a_row_has_a_ground_of_its_own() {
    let long = (0..14).map(|i| format!(r#""key-{i}": {i}"#)).collect::<Vec<_>>().join(", ");
    let row = |i: usize| format!(r#"{{"id": "row-{i}", "first": {{{long}}}, "list": [{{"deep": 1}}, {{"deep": 2}}]}}"#);
    let (_d, mut app) = reading_file("x.json", &format!(r#"{{"rows": [{}, {}]}}"#, row(0), row(1)), "commander");
    (0..3).for_each(|_| app.on_key(key(KeyCode::Right)));
    assert_eq!(tree_at(&app), ".rows[0]");
    // (the cursor's bar out of the way)
    app.on_key(key(KeyCode::End));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = term.backend().buffer();
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    let at = |what: &str| (0..24).find(|&y| (44..130).map(|x| b[(x, y)].symbol()).collect::<String>().contains(what)).unwrap_or_else(|| panic!("{what}: {s}"));
    let (top, next) = (at("row-0"), at("row-1"));
    // brighter than the rows, right below them; the empty line after it is as they are
    assert_ne!(b[(120, top + 1)].bg, b[(120, next + 1)].bg);
    assert_eq!(b[(120, next - 1)].bg, crate::json::ground(1, 2));
    assert_eq!(b[(120, next - 2)].bg, crate::json::ground(2, 2));
    assert_eq!(b[(120, top + 1)].bg, crate::json::ground(2, 2));
    // both open cells are tabs on it, on the same ground
    let tabs: Vec<_> = (44..130).filter(|&x| b[(x, top)].symbol() == "▾").collect();
    assert_eq!(tabs.len(), 2, "{s}");
    assert!(tabs.iter().all(|&x| b[(x, top)].bg == crate::json::ground(2, 2) && b[(x - 1, top)].symbol() == "\u{1fb41}"), "{s}");
}

#[test]
fn a_closed_list_with_one_entry_has_no_count() {
    let (_d, mut app) = reading_file("x.json", r#"{"one": ["only"], "two": ["a", "b"], "row": [{"id": 1, "name": "x"}]}"#, "commander");
    app.on_key(key(KeyCode::Right));
    for _ in 0..3 {
        if matches!(&app.mode, Mode::Tree(t) if t.rows[t.row].open) {
            app.on_key(key(KeyCode::Left));
        }
        app.on_key(key(KeyCode::Down));
    }
    let s = csv_screen(&mut app);
    assert!(s.contains("one [only]") && s.contains("2×") && s.contains("row [id, name]") && !s.contains("1×"), "{s}");
}

#[test]
fn what_opens_at_the_bottom_of_the_tree_comes_on_screen() {
    let keys = |name: &str, n: usize| (0..n).map(|i| format!(r#""{name}{i}": {i}"#)).collect::<Vec<_>>().join(", ");
    let text = format!(r#"{{{}, "few": {{{}}}, "many": {{{}}}, {}}}"#, keys("a", 40), keys("f", 3), keys("m", 60), keys("z", 30));
    let (_d, mut app) = reading_file("x.json", &text, "commander");
    let at = |app: &App| if let Mode::Tree(t) = &app.mode { (t.row, t.top) } else { panic!("not in the tree") };
    app.on_key(key(KeyCode::Right));
    // all closed, and down to `few`, the last line on screen
    while tree_at(&app) != ".few" {
        app.on_key(key(KeyCode::Down));
    }
    if matches!(&app.mode, Mode::Tree(t) if t.rows[t.row].open) {
        app.on_key(key(KeyCode::Left));
    }
    csv_screen(&mut app);
    let (row, top) = at(&app);
    app.on_key(key(KeyCode::Right));
    let s = csv_screen(&mut app);
    assert!(s.contains("few") && s.contains("f2 2") && s.contains("▸ many") | s.contains("▾ many") && !s.contains("m0 0"), "as far as it takes to see it and the next line: {s}");
    assert_eq!(at(&app), (row, top + 4));
    // closed: nothing moves
    app.on_key(key(KeyCode::Left));
    csv_screen(&mut app);
    assert_eq!(at(&app), (row, top + 4));
    // more than fits: near the top, with a little of what is above
    app.on_key(key(KeyCode::Down));
    assert_eq!(tree_at(&app), ".many");
    if matches!(&app.mode, Mode::Tree(t) if t.rows[t.row].open) {
        app.on_key(key(KeyCode::Left));
    }
    app.on_key(key(KeyCode::Right));
    let s = csv_screen(&mut app);
    let (row, top) = at(&app);
    assert_eq!(row - top, 3, "{s}");
    // opened where there is room: nothing moves
    app.on_key(key(KeyCode::Left));
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Right));
    csv_screen(&mut app);
    assert_eq!(at(&app), (row - 1, top));
    // the scrollbar has the color of the frame it is on
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = term.backend().buffer();
    let bar = (0..24).map(|y| &b[(129, y)]).filter(|c| matches!(c.symbol(), "│" | "┃")).collect::<Vec<_>>();
    assert!(bar.iter().any(|c| c.symbol() == "┃") && bar.iter().all(|c| c.fg == crate::theme::LAVENDER), "{bar:?}");
}

#[test]
fn rows_of_a_table_in_the_tree_open_and_more_of_them_show() {
    let inner = |n: usize| (0..n).map(|i| format!(r#"{{"id": "in-{i}", "list": [{{"deep": {i}}}, {{"deep": 9}}]}}"#)).collect::<Vec<_>>().join(", ");
    let rows = (0..14).map(|i| format!(r#"{{"id": "row-{i}", "groups": [{}]}}"#, inner(i % 3))).collect::<Vec<_>>().join(", ");
    let text = format!(r#"{{"rows": [{rows}], "two": [{{"a": [{0}], "b": [{0}]}}, {{"a": [], "b": []}}]}}"#, inner(2));
    let (_d, mut app) = reading_file("x.json", &text, "commander");
    let show = |s: &str| {
        if std::env::var_os("SHOW").is_some() {
            println!("{s}");
        }
    };
    let press = |app: &mut App, c: KeyCode, n: usize| (0..n).for_each(|_| app.on_key(key(c)));
    press(&mut app, KeyCode::Right, 1);
    // the first row has nothing in it, the second one has
    press(&mut app, KeyCode::Down, 1);
    press(&mut app, KeyCode::Right, 1);
    assert_eq!(tree_at(&app), ".rows[0]");
    press(&mut app, KeyCode::Down, 2);
    press(&mut app, KeyCode::Right, 1);
    assert_eq!(tree_at(&app), ".rows[2]");
    let s = csv_screen(&mut app);
    assert!(s.contains("▾ 2× [id, list]") && s.contains("in-1") && s.contains("row-3"), "{s}");
    // and on into that
    press(&mut app, KeyCode::Right, 2);
    assert_eq!(tree_at(&app), ".rows[2].groups[0]");
    press(&mut app, KeyCode::Right, 1);
    assert_eq!(tree_at(&app), ".rows[2].groups[0].list[0]");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 24)).unwrap();
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = term.backend().buffer();
    // the names on the way to what is open are bold
    let bold: String = (0..24).flat_map(|y| (44..128).map(move |x| (x, y))).filter(|&p| b[p].modifier.contains(ratatui::style::Modifier::BOLD) && b[p].symbol().chars().all(char::is_alphabetic)).map(|p| b[p].symbol()).collect();
    assert!(bold.contains("rowsgroupsidlistlistdeep"), "{bold}");
    // names on the ground of their rows; three tables in each other: the steps are even, and the
    // innermost is as bright as with two
    use crate::json::ground;
    let at = |y: u16| b[(120, y)].bg;
    assert_eq!([at(2), at(3), at(6), at(12), at(8), at(10)], [1, 1, 2, 2, 3, 3].map(|l| ground(l, 3)));
    assert_eq!(ground(3, 3), ground(2, 2));
    // texts are muted in the outermost one only
    let color = |what: &str| (0..24).flat_map(|y| (44..120).map(move |x| (x, y))).find(|&(x, y)| what.chars().enumerate().all(|(k, c)| b[(x + k as u16, y)].symbol() == c.to_string())).map(|p| b[p].fg).unwrap();
    assert_eq!(color("in-1"), crate::theme::GREEN);
    assert_ne!(color("row-3"), crate::theme::GREEN);
    let last = (0..24).filter_map(|y| (b[(120, y)].bg != ratatui::style::Color::Reset).then_some(b[(120, y)].bg)).collect::<HashSet<_>>();
    assert!(last.len() >= 4, "three grounds and the cursor: {last:?}");
    let s = csv_screen(&mut app);
    show(&s);
    let corners = |s: &str| ['\u{1fb41}', '\u{1fb4c}', '\u{1fb52}', '\u{1fb5d}'].map(|c| s.matches(c).count());
    // (two tables in the first one, each with its tab; the other one is below the screen)
    assert_eq!(corners(&s), [5, 5, 3, 3], "{s}");
    // the cursor on a row with more in it: that in a capsule; open, a tab
    press(&mut app, KeyCode::Down, 2);
    assert_eq!(tree_at(&app), ".rows[2].groups[1]");
    assert!(csv_screen(&mut app).contains("\u{e0b6}▸ 2× [deep]\u{e0b4}"));
    // its text is brighter by as much as its ground
    term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let b = term.backend().buffer();
    let p = (0..24).flat_map(|y| (44..128).map(move |x| (x, y))).find(|&p| b[p].symbol() == "\u{e0b6}" && b[(p.0 + 1, p.1)].symbol() == "▸").unwrap();
    let rgb = |c| if let ratatui::style::Color::Rgb(r, g, b) = c { [r, g, b].map(i32::from) } else { panic!("{c:?}") };
    let cell = &b[(p.0 + 1, p.1)];
    let Mode::Tree(t) = &app.mode else { panic!() };
    let row = t.rows[t.row];
    let (fg, was, bg, ground) = (rgb(cell.fg), rgb(row.nested_color()), rgb(cell.bg), rgb(row.ground(row.level())));
    assert!((0..3).all(|k| fg[k] == (was[k] + bg[k] - ground[k]).min(255) && bg[k] - ground[k] > 30), "{fg:?} {was:?} {bg:?} {ground:?}");
    press(&mut app, KeyCode::Up, 2);
    // Enter: into the innermost one; Esc: back here
    press(&mut app, KeyCode::Enter, 1);
    assert_eq!(sheet_rows(&app), ["0", "9"]);
    press(&mut app, KeyCode::Esc, 1);
    assert_eq!(tree_at(&app), ".rows[2].groups[0].list[0]");
    // an empty line after each of them, in the table around it, which the cursor passes
    let levels = |app: &App| if let Mode::Tree(t) = &app.mode { t.rows.iter().filter(|r| r.part == crate::json::Part::Pad).map(|r| r.level()).collect() } else { Vec::new() };
    assert_eq!(levels(&app), [2, 1]);
    let pads = |app: &App| if let Mode::Tree(t) = &app.mode { t.rows.iter().filter(|r| r.part == crate::json::Part::Pad).count() } else { 0 };
    assert_eq!(pads(&app), 2);
    press(&mut app, KeyCode::Down, 2);
    assert_eq!(tree_at(&app), ".rows[2].groups[1]");
    press(&mut app, KeyCode::Right, 1);
    assert_eq!(pads(&app), 2, "one for both that end here");
    assert_eq!(levels(&app), [2, 1]);
    press(&mut app, KeyCode::Down, 3);
    assert_eq!(tree_at(&app), ".rows[3]");
    press(&mut app, KeyCode::Up, 1);
    assert_eq!(tree_at(&app), ".rows[2].groups[1].list[1]");
    press(&mut app, KeyCode::Left, 2);
    press(&mut app, KeyCode::Up, 2);
    // ←: up, and closed, level by level
    press(&mut app, KeyCode::Left, 1);
    assert_eq!(tree_at(&app), ".rows[2].groups[0]");
    press(&mut app, KeyCode::Left, 2);
    assert_eq!(tree_at(&app), ".rows[2]");
    press(&mut app, KeyCode::Left, 1);
    assert!(!csv_screen(&mut app).contains("in-1"));
    press(&mut app, KeyCode::Left, 1);
    assert_eq!(tree_at(&app), ".rows");
    // more rows, the cursor on the first new one; closed and opened: the first ten again
    press(&mut app, KeyCode::Down, 11);
    assert!(csv_screen(&mut app).contains("▸ show 4 more…"));
    press(&mut app, KeyCode::Right, 1);
    assert_eq!(tree_at(&app), ".rows[10]");
    let s = csv_screen(&mut app);
    assert!(s.contains("row-13") && !s.contains("more…"), "{s}");
    press(&mut app, KeyCode::Left, 2);
    press(&mut app, KeyCode::Right, 1);
    assert!(csv_screen(&mut app).contains("▸ show 4 more…"));
    // several lists in a row: a line each
    press(&mut app, KeyCode::End, 1);
    press(&mut app, KeyCode::Up, 1);
    press(&mut app, KeyCode::Right, 2);
    assert_eq!(tree_at(&app), ".two[0].a");
    let s = csv_screen(&mut app);
    show(&s);
    assert!(s.contains("▸ a \u{e0b6}") && s.contains("▸ b \u{e0b6}"), "{s}");
}

#[test]
fn a_value_its_line_cuts_off_shows_whole_below_the_tree() {
    let text = format!("{{\"short\": \"a\", \"long\": \"{} end\"}}", "word ".repeat(30));
    let (_d, mut app) = reading_file("x.json", &text, "commander");
    app.on_key(key(KeyCode::Right));
    assert!(!csv_screen(&mut app).contains("word end"));
    app.on_key(key(KeyCode::Down));
    let s = csv_screen(&mut app);
    assert!(s.contains("word  end"), "{s}");
}

#[test]
fn a_tree_is_filtered_by_keys_and_values() {
    let (_d, mut app) = reading_file("project.json", PROJECT, "vim");
    // `/` while reading: into it, typing
    app.on_key(ch('/'));
    type_text(&mut app, "items chair");
    let s = csv_screen(&mut app);
    assert_eq!(tree_at(&app), ".items[1].name");
    assert!(s.contains("1 found") && !s.contains("lamp") && !s.contains("settings"), "{s}");
    // done: there, and the rest again; lists of objects stay tables, the cursor on the row
    app.on_key(key(KeyCode::Enter));
    let s = csv_screen(&mut app);
    assert!(tree_at(&app) == ".items[1]" && s.contains("settings") && s.contains("size.w") && s.contains("lamp"), "{s}");
    app.on_key(ch('/'));
    type_text(&mut app, "nowhere");
    assert!(csv_screen(&mut app).contains("Not found"));
    app.on_key(key(KeyCode::Esc));
    // everything opened, everything closed
    app.on_key(ch('g'));
    app.on_key(ch('g'));
    app.on_key(ch('G'));
    let on = tree_at(&app);
    assert!(on.starts_with(".items"), "{on}");
    (0..4).for_each(|_| {
        if tree_at(&app) != ".items" {
            app.on_key(ch('h'));
        }
    });
    app.on_key(ch('E'));
    let s = csv_screen(&mut app);
    assert!(s.contains("name   size.w"), "{s}");
    app.on_key(ch('C'));
    let s = csv_screen(&mut app);
    assert!(s.contains("items \u{e0b6}3×\u{e0b4} [id"), "{s}");
}

#[test]
fn a_search_in_the_tree_jumps_completes_and_goes_there() {
    let keys = |n: usize| (0..n).map(|i| format!(r#"{{"time": {i}, "value": {i}.5}}"#)).collect::<Vec<_>>().join(", ");
    let rows = (0..40).map(|i| format!(r#"{{"id": {i}, "kind": "{}", "curve": [{}]}}"#, if i % 10 == 7 { "core.Animation" } else { "plain" }, keys(3))).collect::<Vec<_>>().join(", ");
    let (_d, mut app) = reading_file("x.json", &format!(r#"{{"rows": [{rows}], "after": {{"lastAnimator": "x", "other": 1}}}}"#), "commander");
    app.on_key(key(KeyCode::Right));
    type_text(&mut app, "anim");
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    // five matches, the rest of the word most of them have behind the cursor
    assert!(s.contains("5 found") && s.contains("animation") && s.contains("tab complete") && s.contains("enter go there"), "{s}");
    assert_eq!(tree_at(&app), ".rows[7].kind");
    // ↓ and ↑ from match to match, no further than the last one
    let mut seen = Vec::new();
    for c in [KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Up] {
        app.on_key(key(c));
        seen.push(tree_at(&app));
    }
    assert_eq!(seen, [".rows[17].kind", ".rows[27].kind", ".rows[37].kind", ".after.lastAnimator", ".after.lastAnimator", ".rows[37].kind"]);
    app.on_key(key(KeyCode::Tab));
    assert!(csv_screen(&mut app).contains("4 found"));
    assert_eq!(tree_at(&app), ".rows[37].kind", "stays where it is");
    app.on_key(key(KeyCode::Up));
    // Enter: all lines, the row in its table, in the middle, not gone into
    app.on_key(key(KeyCode::Enter));
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    let Mode::Tree(t) = &app.mode else { panic!("{s}") };
    assert!(t.found.is_none() && t.filter.text().is_empty());
    assert_eq!(tree_at(&app), ".rows[27]");
    assert!(!t.rows[t.row].open, "the match is in a cell: nothing to open");
    assert!((8..14).contains(&(t.row - t.top)), "{s}");
    // a match in a table in a row: that is opened, and the cursor on its row
    app.on_key(key(KeyCode::Home));
    type_text(&mut app, "rows time");
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(tree_at(&app), ".rows[0].curve[1]");
    // nothing found: Enter stays
    type_text(&mut app, "nowhere");
    app.on_key(key(KeyCode::Enter));
    assert!(csv_screen(&mut app).contains("Not found"));
}

#[test]
fn the_vim_keys_go_through_a_tree_by_its_levels() {
    let text = r#"{"a": {"x": 1, "y": {"deep": {"er": 1}}, "z": 3}, "b": {"lamp": 1}, "c": [{"id": 1, "lamp": "lamp", "in": [{"k": 1}, {"k": 2}]}, {"id": 2, "lamp": "sofa", "in": [{"k": 3}, {"k": 4}]}], "d": "lamp"}"#;
    let (_d, mut app) = reading_file("x.json", text, "vim");
    app.on_key(key(KeyCode::Right));
    let go = |app: &mut App, keys: &str| {
        keys.chars().for_each(|c| app.on_key(ch(c)));
        tree_at(app)
    };
    let opened = |app: &App| {
        let Mode::Tree(t) = &app.mode else { panic!("not in the tree") };
        t.rows.iter().filter(|r| r.open).map(|r| t.json.path(r.node)).collect::<Vec<_>>()
    };
    // all closed, with those beside it; the cursor stays
    assert_eq!(go(&mut app, "gCc"), ".a");
    assert_eq!(opened(&app), [""; 0]);
    assert_eq!((go(&mut app, "J"), go(&mut app, "$"), go(&mut app, "J"), go(&mut app, "K"), go(&mut app, "0")), (".b".into(), ".d".into(), ".d".into(), ".c".into(), ".a".into()));
    // into it, along its level, and out
    assert_eq!((go(&mut app, "L"), go(&mut app, "$"), go(&mut app, "J"), go(&mut app, "^"), go(&mut app, "H")), (".a.x".into(), ".a.z".into(), ".a.z".into(), ".a.x".into(), ".a".into()));
    assert_eq!(opened(&app), [".a"], "only left, not closed");
    // over what is open to the next one; the arrows with Shift do the same
    let shift = |c| KeyEvent::new(c, KeyModifiers::SHIFT);
    app.on_key(shift(KeyCode::Down));
    assert_eq!(tree_at(&app), ".b");
    app.on_key(shift(KeyCode::Up));
    app.on_key(shift(KeyCode::Right));
    assert_eq!(tree_at(&app), ".a.x");
    app.on_key(shift(KeyCode::Left));
    assert_eq!(tree_at(&app), ".a");
    // those beside it opened, not what is in them; all below; Space turns one
    go(&mut app, "e");
    assert_eq!(opened(&app), [".a", ".b", ".c"]);
    go(&mut app, "E");
    assert_eq!(opened(&app), [".a", ".a.y", ".a.y.deep", ".b", ".c"]);
    go(&mut app, "C ");
    assert_eq!(opened(&app), [".a", ".b", ".c"]);
    // rows of a table are a level, too
    assert_eq!((go(&mut app, "JJL"), go(&mut app, "J"), go(&mut app, "H")), (".c[0]".into(), ".c[1]".into(), ".c".into()));
    assert_eq!((go(&mut app, "LL"), go(&mut app, "J"), go(&mut app, "H")), (".c[0].in[0]".into(), ".c[0].in[1]".into(), ".c[0]".into()));
    // by half pages and pages, and by lines with Ctrl
    let ctrl = |app: &mut App, c| {
        app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        tree_at(app)
    };
    go(&mut app, "g");
    assert_eq!((ctrl(&mut app, 'n'), ctrl(&mut app, 'p')), (".a.x".into(), ".a".into()));
    // (the names of a table are no line to stop at: twice, to be back at the top)
    for (down, up) in [('d', 'u'), ('f', 'b')] {
        assert_ne!(ctrl(&mut app, down), ".a");
        ctrl(&mut app, up);
        assert_eq!(ctrl(&mut app, up), ".a");
    }
    // n and N: what was looked for last, round at the ends; a row of a table is one place
    go(&mut app, "n");
    assert!(app.message.as_ref().unwrap().0.contains("Nothing looked for yet"));
    app.on_key(ch('/'));
    type_text(&mut app, "lamp");
    app.on_key(key(KeyCode::Enter));
    let first = tree_at(&app);
    let mut seen = vec![first.clone()];
    while seen.len() < 9 {
        let at = go(&mut app, "n");
        if at == first {
            break;
        }
        seen.push(at);
    }
    assert_eq!(seen, [".b.lamp", ".c[0]", ".c[1]", ".d"]);
    assert_eq!((go(&mut app, "N"), go(&mut app, "N")), (".d".into(), ".c[1]".into()));
    go(&mut app, "y");
    assert_eq!(app.edit_clip, ".c[1]");
}

#[test]
fn the_commander_keys_go_through_a_tree_by_its_levels_too() {
    let text = r#"{"a": {"x": 1, "y": {"deep": 1}, "z": 3}, "b": {"lamp": 1}, "c": [{"id": 1, "name": "lamp"}, {"id": 2, "name": "sofa"}], "d": "lamp"}"#;
    let (_d, mut app) = reading_file("x.json", text, "commander");
    app.on_key(key(KeyCode::Right));
    let shift = |app: &mut App, c| {
        app.on_key(KeyEvent::new(c, KeyModifiers::SHIFT));
        tree_at(app)
    };
    let open = |app: &App| {
        let Mode::Tree(t) = &app.mode else { panic!("not in the tree") };
        t.rows.iter().filter(|r| r.open && t.json.parents(r.node).len() == 1).count()
    };
    // the whole level closed and opened; along it
    app.on_key(ch('L'));
    assert_eq!((open(&app), tree_at(&app)), (0, ".a".into()));
    app.on_key(ch('L'));
    assert_eq!(open(&app), 3);
    assert_eq!((shift(&mut app, KeyCode::Down), shift(&mut app, KeyCode::End), shift(&mut app, KeyCode::Up), shift(&mut app, KeyCode::Home)), (".b".into(), ".d".into(), ".c".into(), ".a".into()));
    // ← out of it; Space opens and closes
    app.on_key(key(KeyCode::Right));
    assert_eq!(tree_at(&app), ".a.x");
    app.on_key(key(KeyCode::Left));
    assert_eq!((open(&app), tree_at(&app)), (3, ".a".into()));
    app.on_key(ch(' '));
    assert_eq!(open(&app), 2);
    // while something is typed they are part of it
    type_text(&mut app, "b L");
    assert!(matches!(&app.mode, Mode::Tree(t) if t.filter.text() == "b L"));
    (0..3).for_each(|_| app.on_key(key(KeyCode::Backspace)));
    type_text(&mut app, "lamp");
    app.on_key(key(KeyCode::Enter));
    let first = tree_at(&app);
    assert!(csv_screen(&mut app).contains("next match"));
    app.on_key(key(KeyCode::F(3)));
    assert_ne!(tree_at(&app), first);
    assert!(app.message.as_ref().unwrap().0.starts_with("Match "));
    assert_eq!(shift(&mut app, KeyCode::F(3)), first);
}

#[test]
fn a_tree_starts_right_at_the_frame() {
    let (_d, mut app) = reading_file("x.json", r#"{"a": 1, "list": {"b": [1, 2], "c": 3}}"#, "commander");
    // (the same before going into it, where the column of the panel's frame is empty)
    app.on_key(key(KeyCode::Esc));
    let before = csv_screen(&mut app);
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    assert!(matches!(app.mode, Mode::Tree(_)));
    for (s, frame_drawn) in [(before, false), (csv_screen(&mut app), true)] {
        let line = s.lines().find(|l| l.contains("list")).unwrap();
        let at = |c: &str| line[..line.find(c).unwrap()].chars().count();
        let frame = line.chars().enumerate().filter(|(i, c)| *c == '│' && *i < at("list")).last().unwrap().0;
        // the frame, two columns of bar, the arrow
        assert_eq!(at("list") - 2, frame + if frame_drawn { 3 } else { 4 }, "{s}");
    }
}

#[test]
fn more_rows_of_a_table_in_the_tree_scroll_nothing() {
    let rows = (0..80).map(|i| format!(r#"{{"id": {i}, "name": "n{i}"}}"#)).collect::<Vec<_>>().join(", ");
    let (_d, mut app) = reading_file("x.json", &format!(r#"{{"a": 1, "rows": [{rows}], "z": 2}}"#), "commander");
    app.on_key(key(KeyCode::Right));
    while !matches!(&app.mode, Mode::Tree(t) if matches!(t.rows[t.row].part, crate::json::Part::More(_))) {
        app.on_key(key(KeyCode::Down));
    }
    csv_screen(&mut app);
    let at = |app: &App| if let Mode::Tree(t) = &app.mode { (t.row, t.top) } else { panic!("not in the tree") };
    let before = at(&app);
    app.on_key(key(KeyCode::Right));
    let s = csv_screen(&mut app);
    assert!(s.contains("n0 ") && s.contains("n10") && s.contains("n15"), "{s}");
    assert_eq!((at(&app), tree_at(&app)), (before, ".rows[10]".to_string()));
}

#[test]
fn scrolling_and_opening_in_the_tree_take_a_moment() {
    let few = |name: &str, n: usize| (0..n).map(|i| format!(r#""{name}{i}": {i}"#)).collect::<Vec<_>>().join(", ");
    let (_d, mut app) = reading_file("x.json", &format!(r#"{{"group": {{{}}}, {}}}"#, few("in", 8), few("z", 60)), "commander");
    app.on_key(key(KeyCode::Right));
    if matches!(&app.mode, Mode::Tree(t) if t.rows[t.row].open) {
        app.on_key(key(KeyCode::Left));
    }
    csv_screen(&mut app);
    // (so slow that it has only just begun)
    app.cfg.transitions = true;
    app.cfg.transition_ms = 1_000_000;
    let moving = |app: &App| matches!(&app.mode, Mode::Tree(t) if t.moving());
    let inside = |s: &str| (0..8).filter(|i| s.contains(&format!("in{i} {i}"))).count();
    app.on_key(key(KeyCode::Right));
    let s = csv_screen(&mut app);
    assert!(inside(&s) == 0 && s.contains("▾ group") && s.contains("z0 0") && moving(&app), "{s}");
    app.cfg.transition_ms = 0;
    assert!(inside(&csv_screen(&mut app)) == 8 && !moving(&app));
    // closing: still there at first
    app.cfg.transition_ms = 1_000_000;
    app.on_key(key(KeyCode::Left));
    let s = csv_screen(&mut app);
    assert!(inside(&s) == 8 && s.contains("▸ group") && s.contains("z0 0") && moving(&app), "{s}");
    // the next key: at once
    app.on_key(key(KeyCode::Down));
    assert!(inside(&csv_screen(&mut app)) == 0 && !moving(&app));
    // to the end: no further away than a screen, and on the way
    app.on_key(key(KeyCode::End));
    let s = csv_screen(&mut app);
    assert!(moving(&app) && !s.contains("z59 59"), "{s}");
    app.cfg.transition_ms = 0;
    assert!(csv_screen(&mut app).contains("z59 59") && !moving(&app));
}

#[test]
fn a_column_takes_a_moment_to_close_and_to_open() {
    let (_d, mut app) = reading_csv("item,about,price\nlamp,a rather long text,12\nchair,another long text,7\n", "commander");
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Right));
    csv_screen(&mut app);
    let ctrl = |app: &mut App, c| app.on_key(KeyEvent::new(c, KeyModifiers::CONTROL));
    let moving = |app: &App| matches!(&app.mode, Mode::Table(s) if s.moving());
    // (so slow that it has only just begun; then half way; then done)
    app.cfg.transitions = true;
    app.cfg.transition_ms = 1_000_000;
    ctrl(&mut app, KeyCode::Left);
    let s = csv_screen(&mut app);
    assert!(s.contains("lamp   a rather long text") && moving(&app) && app.animating(), "{s}");
    app.cfg.transition_ms = 300;
    std::thread::sleep(Duration::from_millis(60));
    let s = csv_screen(&mut app);
    assert!(moving(&app) || s.contains("│  "), "{s}");
    if moving(&app) {
        assert!(!s.contains("a rather long text  "), "narrower by now: {s}");
    }
    app.cfg.transition_ms = 0;
    let s = csv_screen(&mut app);
    assert!(s.contains("lamp   │ ") && s.matches("rather").count() == 1 && !moving(&app), "{s}");
    // open again: from there
    app.cfg.transition_ms = 1_000_000;
    ctrl(&mut app, KeyCode::Right);
    let s = csv_screen(&mut app);
    assert!(s.matches("rather").count() == 1 && moving(&app), "{s}");
    app.cfg.transition_ms = 0;
    assert_eq!(csv_screen(&mut app).matches("a rather long text").count(), 2, "in the frame and in its cell");
}

#[test]
fn a_json_list_of_objects_opens_as_a_table_and_a_broken_file_as_text() {
    let (_d, mut app) = reading_file("log.jsonl", "{\"at\": \"2026-01-02\", \"ms\": 12}\n{\"at\": \"2026-01-03\", \"ms\": 30, \"why\": {\"code\": 7}}\n", "commander");
    let s = csv_screen(&mut app);
    assert!(s.contains("Ø 21") && s.contains("why.code") && s.contains("2 rows × 3 columns"), "{s}");
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Down));
    app.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
    app.on_key(ch('T'));
    assert_eq!(tree_at(&app), ".[1].why.code");
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Table(_)));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(app.mode, Mode::Normal));
    let (_d, mut app) = reading_file("broken.json", "{\n  \"a\": 1\n  \"b\": 2\n}\n", "commander");
    let s = csv_screen(&mut app);
    assert!(s.contains("line 3: a comma expected") && s.contains("\"b\": 2"), "{s}");
}

#[test]
fn a_table_in_a_cell_shows_below_and_is_gone_into() {
    let keys = |n: usize| (0..n).map(|i| format!("{{\"time\": {i}, \"value\": {i}.5}}")).collect::<Vec<_>>().join(", ");
    let text = format!("{{\"curves\": [{{\"name\": \"rise\", \"keys\": [{}]}}, {{\"name\": \"fall\", \"keys\": [{}]}}], \"odd\": [1, 2]}}", keys(4), keys(2));
    let (_d, mut app) = reading_file("curves.json", &text, "commander");
    app.on_key(key(KeyCode::Right));
    csv_screen(&mut app);
    app.on_key(key(KeyCode::Enter));
    assert!(!csv_screen(&mut app).contains("├─"), "a name has no table");
    app.on_key(key(KeyCode::Right));
    let s = csv_screen(&mut app);
    if std::env::var_os("SHOW").is_some() {
        println!("{s}");
    }
    assert!(s.contains("4× [time, value]") && s.contains(".curves[0].keys  4 rows") && s.contains("Ø 1.5"), "{s}");
    // all of it is copied, not what the cell says
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(app.edit_clip.starts_with("[{\"time\": 0,"), "{}", app.edit_clip);
    // a click below goes in there
    let hit = app.hits.areas.iter().rev().find(|(_, c)| *c == OnClick::Below(Some(2), 1)).unwrap().0;
    app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: hit.x, row: hit.y, modifiers: KeyModifiers::NONE });
    assert_eq!(sheet_rows(&app), ["0", "1", "2", "3"]);
    let Mode::Table(s) = &app.mode else { panic!() };
    assert_eq!((s.row, s.col), (2, 1));
    // out with Esc: the table it is in, then the tree
    app.on_key(key(KeyCode::Esc));
    assert_eq!(sheet_rows(&app), ["rise", "fall"]);
    app.on_key(key(KeyCode::Esc));
    assert_eq!(tree_at(&app), ".curves");
    // a list with one entry is a table as well
    let (_d, mut one) = reading_file("one.json", r#"[{"name": "a", "keys": [{"time": 7}]}, {"name": "b", "keys": []}]"#, "commander");
    one.on_key(key(KeyCode::Right));
    one.on_key(key(KeyCode::Left));
    one.on_key(key(KeyCode::Enter));
    one.on_key(key(KeyCode::Right));
    let s = csv_screen(&mut one);
    assert!(s.contains("1× [time]") && s.contains(".[0].keys  1 row ─"), "{s}");
    // from deep inside to the tree at once
    app.on_key(key(KeyCode::Enter));
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Enter));
    app.on_key(key(KeyCode::Down));
    app.on_key(ch('T'));
    let s = csv_screen(&mut app);
    assert!(tree_at(&app) == ".curves[0].keys[1]" && s.contains("name  keys") && s.contains("time  value"), "tables stay tables: {s}");
}
