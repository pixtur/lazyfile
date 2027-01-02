# lazyfile

A fast, keyboard-driven, single-panel file manager for the terminal, in the spirit of
[lazyissue](https://github.com/pixtur/lazyissue) and lazygit.

For people who want the speed of Total Commander or ranger in a terminal, without a
long learning curve: Total Commander's type-to-filter (or vim keys), single-letter
commands, and undo for everything.

*An independent project, not affiliated with lazygit, Total Commander or Double Commander.*

**▶ [Watch the tutorial video](https://www.youtube.com/watch?v=U7pVplIAyNc)** for a quick tour (in
lazyfile: `:tutorial`).

**Status: early.** It works day to day on Linux, and is used on macOS. The Windows version passes the
same tests but has seen little use.

![Every folder's total size, the jump list with bookmarks and recent folders on the left, file types, dates and sizes of the focused folder on the right](docs/screenshots/folders.png)

## Highlights

- **Fast. Very.** Folders open instantly, even big ones; slow work (sizes, previews,
  copies) runs in the background and the UI never waits on the disk.
- **Instant folder stats.** Every subfolder's total size, live as it's counted, plus
  file types, dates and a size histogram for the focused folder.
- **File actions with undo.** Move, copy, rename, trash: all journaled, all undoable
  with `U`, even after a restart.
- **Integrated preview** for images, videos (with seek bar), PDFs, Markdown, source code
  with syntax highlighting, archives and folders.
- **Integrated text editor.** Fix a config line in the preview pane without leaving.
- **Intuitive.** Total Commander's type-to-filter or vim keys, the keys you need always
  shown at the bottom. And it tries to be nice to look at.

![Markdown preview](docs/screenshots/preview.png)

![Searching for text in Markdown files below a folder, with the hit in the preview](docs/screenshots/search-text.png)

![Editing a search hit in place](docs/screenshots/search-edit.png)

![Photos below a folder, filtered by type and resolution, with the focused one in the preview](docs/screenshots/search-names.png)

![Two panels, the other list on the left, with an image preview](docs/screenshots/panels.png)

---

## Contents

- [Highlights](#highlights)
- [Install & run](#install--run)
  - [On macOS](#on-macos)
  - [On Windows](#on-windows)
  - [Staying in the folder you left](#staying-in-the-folder-you-left)
- [Layout](#layout)
- [Concepts](#concepts)
  - [Keys: vim or commander](#keys-vim-or-commander)
  - [Selection across folders](#selection-across-folders)
  - [Moving and copying with one panel](#moving-and-copying-with-one-panel)
  - [Jump list](#jump-list)
  - [Drives](#drives)
  - [Archives](#archives)
  - [Collections](#collections)
  - [Two panels](#two-panels)
  - [Comparing folders](#comparing-folders)
  - [Snapshots](#snapshots)
  - [Zipping](#zipping)
  - [Undo](#undo)
  - [Folder sizes](#folder-sizes)
  - [Sizes and dates](#sizes-and-dates)
  - [Permissions](#permissions)
- [Keyboard shortcuts](#keyboard-shortcuts)
  - [Renaming many files](#renaming-many-files)
  - [Search](#search)
  - [Key bindings](#key-bindings)
  - [Command line](#command-line)
- [Mouse](#mouse)
- [Preview](#preview)
- [Files & configuration](#files--configuration)
- [Development](#development)

The manual, by topic: [keys](docs/keys.md), [search](docs/search.md),
[renaming](docs/renaming.md), [preview](docs/preview.md),
[two panels, comparing, snapshots](docs/panels.md), [configuration](docs/config.md).

---

## Install & run

From source, with a Rust toolchain (edition 2024):

```sh
cargo build --release
./target/release/lazyfile            # the current folder
./target/release/lazyfile ~/Pictures # another folder
```

With Nix:

```sh
nix run github:pixtur/lazyfile
```

On Arch, `packaging/aur/lazyfile-git` builds the latest commit (`makepkg -si` there).
Ready-made binaries for Linux, macOS and Windows are on the
[releases page](https://github.com/pixtur/lazyfile/releases); see also
[packaging](packaging/README.md).

A [Nerd Font](https://www.nerdfonts.com/) gives the file icons. The first start asks whether
they show, and offers emoji, none, or to set them up; `:icons` asks again (or set `icons` in the
config, or `LF_NO_ICONS=1`).

Optional tools make the preview richer: `ffmpeg`/`ffprobe` (video frames and facts),
`pdftoppm`/`pdfinfo` from poppler (PDF pages), `ripdrag` or `dragon-drop` (drag and drop
into other apps; on Windows it needs nothing extra).

**`:setup`** shows which of ffmpeg, poppler and a Nerd Font are missing and the command that
installs them, with Homebrew on macOS and pacman on Arch. `Enter` runs it in the terminal;
elsewhere it has the links. Then it says where your terminal has its font setting.

### On macOS

There are two ways, both on the [releases page](https://github.com/pixtur/lazyfile/releases):

| | Download | For |
|---|---|---|
| **lazyfile.app** | `lazyfile-macos-arm64-app.zip` | Apple Silicon, macOS 13 or later; nothing to set up |
| **In your terminal** | `lazyfile-macos-arm64.tar.gz` (Apple Silicon), `lazyfile-macos-x86_64.tar.gz` (Intel) | iTerm2, Ghostty, kitty, WezTerm, Terminal |

**lazyfile.app**: unzip it and move it to **Applications**. It has a terminal of its own, built
on [Ghostty](https://ghostty.org): pictures, videos and PDFs are sharp, and the icons and colors
are right from the start.

- `Cmd` with the arrows is `Ctrl` with the arrows (which macOS keeps for its desktops), `Cmd`
  with `+` `-` `0` changes the font size, the left `Option` key is `Alt`.
- It opens one window. Don't quit it with `Cmd+Q` or close the window while it copies: that
  stops the copy at once. `Shift+Q` asks first.
- Videos and PDFs need ffmpeg and poppler, as in a terminal: `:setup` installs them with
  [Homebrew](https://brew.sh).

**In your terminal**:

```sh
cd ~/Downloads
tar -xzf lazyfile-macos-arm64.tar.gz
sudo mkdir -p /usr/local/bin
sudo mv lazyfile /usr/local/bin/
lazyfile
```

- **Pictures**: the Terminal app shows them only as coarse blocks;
  [these terminals](docs/preview.md#sharp-pictures) show them sharp.
- **Icons**: if they show as `?` in a box, the terminal's font lacks them. `:setup` installs one
  and says where to set it; or choose emoji with `:icons`.
- **Colors**: the Terminal app before macOS 26 has only 256; lazyfile notices and uses the nearest
  ones. If the colors look wrong elsewhere (over SSH, say), set `colors = "256"`.

**Keys.** Back and forward are `Shift+←` `→` (elsewhere `Alt+←` `→`). `§`, above `Tab` on European
Mac keyboards, opens the jump list, as `` ` `` does. In a terminal macOS keeps `Ctrl` with the
arrows for switching desktops: `Tab` opens the second list, or turn those shortcuts off in **System
Settings** → **Keyboard** → **Keyboard Shortcuts** → **Mission Control**.

**Questions about folders.** macOS asks once for each of Desktop, Documents, Downloads and some
others before a program may read them. lazyfile reads below your home folder on its own, to count
sizes and to find folders by name, so these come soon after the first start. To answer them all at
once, add lazyfile (or your terminal) in **System Settings** → **Privacy & Security** → **Full Disk
Access** and start it again. `folder_sizes = false` and `folder_index = false` in the
[config](docs/config.md) stop that reading.

### On Windows

**The preview tools**, with winget (open a new terminal afterwards, so the new `PATH`
counts):

```powershell
winget install Gyan.FFmpeg
winget install -e --id oschwartz10612.Poppler
```

**A Nerd Font for the icons.** *CaskaydiaCove Nerd Font* is Cascadia Code, Windows
Terminal's own font, with the icons added; *JetBrainsMono Nerd Font* is another good
one.

1. Download it from [nerdfonts.com/font-downloads](https://www.nerdfonts.com/font-downloads)
   and unpack the zip.
2. Select the `.ttf` files, right-click, **Install** (or **Install for all users**).
3. In Windows Terminal: **Settings** (`Ctrl+,`) → **Profiles: Defaults** → **Appearance**
   → **Font face**: pick *CaskaydiaCove Nerd Font* (or the one you installed), **Save**.

Other terminals have the font in their own settings. Without a Nerd Font, set
`icons = "emoji"` in the config.

### Staying in the folder you left

A program can't change its shell's folder, so lazyfile writes its last folder to a file
when you quit (`--cwd-file FILE`), and a small shell function goes there. Add one to
your shell's startup file and start lazyfile with `lzf` (any name will do).

Started without a folder, lazyfile opens where you left it last time (`start_in =
"last"`, the default); `start_in = "here"` opens the shell's current folder instead. A
folder given on the command line always wins (`lzf .` for the current one).

```sh
# bash, zsh (~/.bashrc, ~/.zshrc)
lzf() {
    local tmp dir
    tmp="$(mktemp -t lazyfile-cwd.XXXXXX)"
    command lazyfile --cwd-file "$tmp" "$@"
    dir="$(cat -- "$tmp")"
    rm -f -- "$tmp"
    [ -n "$dir" ] && [ -d "$dir" ] && [ "$dir" != "$PWD" ] && cd -- "$dir"
}
```

```fish
# fish (~/.config/fish/functions/lzf.fish)
function lzf
    set tmp (mktemp -t lazyfile-cwd.XXXXXX)
    command lazyfile --cwd-file $tmp $argv
    set dir (cat -- $tmp)
    rm -f -- $tmp
    if test -n "$dir" -a -d "$dir" -a "$dir" != "$PWD"
        cd -- $dir
    end
end
```

## Layout

```
╭ project ▸ car ────────────────────────────────────────╮╭──────────────────────────────╮
│  src/                          2148903  10:31         ││  Cargo.toml                  │
│  target/                   ~1903217664  4m ago        ││                              │
│  Cargo.toml                        942  10:12         ││ Size      942 bytes          │
│  README.md (faded)                2104  2024-03-02    ││ Modified  2026-12-12 10:12   │
╰─ 212G free ──────────────── 3 selected in 2 folders ──╯│ [package]                    │
╭ Selection ──────────────────────────── 3 items · 1.2M ╮│ name = "project"             │
│ IMG_0412.jpg                          ~/Pictures/2024 ││ …                            │
│ IMG_0413.jpg                          ~/Pictures/2024 ││                              │
│ notes.md                                    ~/project ││                              │
╰───────────────────────────────────────────────────────╯╰──────────────────────────────╯
 m move here  c copy here  p copy paths  spc select  esc clear selection  ? help
```

- **Center:** the folder: folders first, then files, with icon, size and date.
  The frame turns yellow while anything is selected. Bottom left: the free space of
  the drive the folder is on (also the system drive), orange and then red when it runs
  low (`drive_low_free`), or `read-only` when it is mounted so; bottom right: the order, hidden files, the count. Below it,
  while something selected is elsewhere, the [selection box](#selection-across-folders).
- **Right:** the [preview](#preview) of the focused item.
- **Footer:** the keys that matter right now, and the last undoable action or the
  progress of a running copy: a bar filling dot by dot (the one worked on blinks; with a
  large file on the way, the bottom row of dots is that file's own), the item being copied
  (after a few seconds the time left instead, `~20min left`), how fast it goes (`~3.2MB/s`,
  over the last 5 s; from 100 columns on), and `ctrl-c stop` (press it or click it; `Esc`
  never stops a copy). A snapshot, the search for duplicates or missing files, ejecting and
  indexing a drive show there too, when nothing is copied; quitting stops them. With several jobs queued it numbers them (`Job 2/4: …`). Quitting while something runs asks first:
  wait until it's done and then quit, stop it and quit, or keep working. New folders and files, renames, and moves on
  the same drive don't wait for a running copy, unless they touch what it touches (its
  sources, or the names it is making): those wait their turn.
- **Marks in the lists** while something runs: a quiet dot `·` before the icon of what still
  waits, a spinner on what is worked on, nothing on what is done. Inside a folder being
  copied too (copies go by name, depth first).

## Concepts

### Keys: vim or commander

Two key schemes (and a variant); `keys` in the config picks one. The arrows, `Enter`, `Space`, the Ctrl
keys and Total Commander's F2/F5/F6/F7/F8 work in both. The footer and the command panel
(`:`, also `?` and `F1`) show the keys of the scheme in use.

**`commander`** (the default), as in Total Commander: plain keys go into the
quick filter at once, and **commands are Shift+letter** (the filter ignores case, so
capitals are free): `R` rename, `D` trash, `M` move, … `G` goes to a path, `H` shows
hidden files, `Shift+1`…`9` go to a [bookmark](#jump-list).

**`vim`** (`keys = "vim"`):

- `j` `k` down and up, `h` up a folder, `l` into a folder (or read the file; `l` again
  edits it), `gg` and `G` to the first and last row, `J` `K` extend the selection;
  `H` `L` back and forward through the folders visited (as in ranger); `` ` `` opens the [jump list](#jump-list).
- `/` starts the **quick filter**: type; `↑↓` (or `Ctrl+N` `Ctrl+P`) move between the
  matches meanwhile, `Enter` (or `→`) opens the match (into the folder, as `/name` and
  `Enter` in vim jump there), `Esc` clears it. Search below the folder is `Ctrl+F`.
  `Ctrl+N` `Ctrl+P` work as `↓` `↑` wherever you type into a list of matches: the
  search, the command line, `/` in a file being read (in the jump list `Ctrl+N` makes a
  folder).
- Commands are single letters: `s` sort, `a` select all, `p` copy the paths, `e` edit,
  `o` open, `u` undo, … (`Shift` plus the letter works too). **What changes files is on
  Shift**: `D` trash, `M` move, `C` copy, `R` rename, `N` new folder, `T` new file. A
  plain `d` slips in too easily, even for practiced hands; alone it only says that it
  needs Shift. `keys = "vim-direct"` puts these on plain letters too (`d` trashes, `m`
  moves, …), for those who want them there. `.` shows hidden files; go to a
  path is `Ctrl+L`; `Shift+1`…`9` go to a [bookmark](#jump-list) (digits alone do nothing),
  `-` back to the folder before (and again back, as `cd -`). `!` is `Shift+1` on many
  keyboards, so a shell command is `:!`.

The quick filter, in both: rows that don't match stay in place but fade to about 20 %,
and the cursor only stops on matches. `*` joins parts (`c*toml`), `^` anchors at the
start. `Esc` clears the filter; `Backspace` deletes from it (and, in the commander
scheme, goes up a folder when it is empty).

**Keyboard guard.** Mashed keys or a cat on the keyboard shouldn't empty a folder.
When two *different* weighty commands (trash, delete, move, copy, undo, redo) come
within half a second, the second is held back with a note ("Cat on the keyboard?
Skipped the move, too fast after the trash").
The first one ran as usual and undo (`U`, vim: `u`) takes it back. The same command twice (`D` `D`) is
fine, and nothing waits: there's no delay on any key. `keyboard_guard_ms` sets the
time (0: off). It works the same in both key schemes.

### Selection across folders

`Space` (or `Insert`) selects. The selection is a set of paths and **stays when you
change folders**: select a few files here, a few there, then act on all of them. Folders
that hold selected items get a yellow dot in the list; the bottom of the list says "N selected in M folders". When a list scrolls, yellow dots left of its frame show where its selected rows are in the whole list. Inside a selected folder, every row gets a faint yellow dot before its icon and the frame says `inside selected <folder>/`: whatever you do to the folder takes them along. Selecting something there says so too. Trash then asks ("… all of <folder> goes"); copy, move and zip refuse until you unselect one of the two. `Esc` clears the filter first, then
the selection. Actions use the selection, or the focused item when nothing is selected.

While something selected is **out of sight** (in a folder no list on screen shows), the
**selection box** sits below the active list: `Selection`, the count and the total size in
its frame, then each item with its folder, or, when they don't all fit, each folder with
how many are selected in it (8 rows at most, a third of the column). Click a row to go
there (on an item: its folder, the cursor on it). Where you selected, the list is the
selection, so the box stays away.

### What is missing on the other side, or there twice

With two panels, **`:select_missing`** selects the files below this folder whose content is
nowhere below the other one. The yellow dots lead to them; `:` lists them; `:collect` puts
them in the [collection](#collections). Only the content counts: a file that was renamed,
moved or has another date over there is not missing.

**`:select_doubles`** is the counterpart: it selects the files whose content is over there
too, under any name or date. Its result is often deleted next, so it always compares the
contents (which takes longer), and a folder reached through a link never doubles itself.

What is selected can go on to be the collection (`:collect`: a list of paths, kept until
dropped), or a `:snapshot` (a file with names, sizes and checksums, to keep or send).

- A selection limits its side, here or over there (as in `:compare`).
- **Either side can be a [snapshot](#snapshots)**: in an old one, it selects what is nowhere
  in the other folder any more.
- To be quick, for `:select_missing` a file with the same size and the same date over there counts as there without
  being read. The same size with another date is read to decide.
- What lies in a trash over there doesn't count, nor the folders in `search_skip` and
  `compare_skip`. Empty files aren't looked for.

**Copying or moving a selection from several folders** asks first: `f` keeps their
folders, `Enter` puts everything into the one folder, `Esc` cancels. The dialog shows
where the first item would go either way. Keeping the folders starts at the deepest
folder the items share, and that folder is made too:

```text
selected:  Reviews/a 2001/rating.txt   Reviews/b 2002/rating.txt
f:         backup/Reviews/a 2001/rating.txt   backup/Reviews/b 2002/rating.txt
Enter:     backup/rating.txt   backup/rating.txt  (a clash: asked about)
```

Folders are made as needed, and folders there already are used. One undo takes back the
copies and the folders made for them. Search hits are the usual case: search for the
file name, `A` selects all hits, then `C`.

### Moving and copying with one panel

You don't need a second panel:

- **A new version:** `C` on the focused item copies it under a new name beside it. A version
  number at the end of the name is counted up (`script-v02.md`: `script-v03.md`, the next free
  one), any other name gets a number (`notes (2).md`); the new part is selected, so typing
  replaces it. `Tab` there copies elsewhere instead, as below. `Alt+D` (`:duplicate`) does the
  same with two panels open, where `C` copies to the other list.
- **Pick where:** `C` (copy) on the selection or `M` (move) on it, or else on the focused item,
  opens the [jump list](#jump-list) titled "Copy 3 items to" (or "Move photo-001.jpg
  to"). Type a few letters of the folder's name: the bookmarks, the folders you visited
  and folders found in the folder index match. `Enter` moves or copies there, a bookmark's
  digit sends it to that bookmark at once, `Esc` cancels. The list stays where it is.
- **Bring it here:** select what you want, go to the target folder, and `M` moves the
  selection here, `C` copies it here (a selection made in another folder always comes
  here).

Or, with two lists side by side: open [two panels](#two-panels) (`Tab`), go to the target in the
other list, and `M` or `C` there. Copying into the folder the files are in makes
duplicates (`name (2).ext`).

When names exist already, a dialog asks. Folders are always **merged**: what's missing is
added, files of the same size and date stay, and so does what is only in the target. The
question is what happens to files that differ:

- `Enter` or `o`: **overwrite**. The old files go to the trash, so `U` brings them back.
- `k`: **keep both**, the new one as `name (2).ext`.
- `s`: **sync**: nothing is copied yet; the two sides open in the
  [comparison](docs/panels.md), where you choose file
  by file. Not offered for items from several folders or from an archive.

A move works the same way; an original that is in the target already goes to the trash.

A copy stopped part way (`Ctrl+C`, or an error) keeps what it copied whole and asks
whether to keep it (`Enter`) or move it to the trash (`t`); to go on, copy
again and choose overwrite (`Enter`): only what's missing is copied.

### Jump list

`` ` `` (the key above `Tab`, left of `1`) or `Alt+↓` opens the **jump list** in a column on the left;
the lists move right, one or both of two panels, and the preview stays while there is room (on other layouts the key above `Tab`: `^` with `keyboard_layout = "de"`, `§` with
`"ch"`, `²` with `"fr"`; on macOS `§` opens it too, as European Mac keyboards have it above `Tab`; on US-International, where `` ` `` is a dead key, press it twice or
`` ` `` then Space: the doubled one counts once): your **bookmarks**
(in your order), the **drives**, and the **recent** folders (the history, newest first; folders you just made lead). It acts on
the active list. No row is focused when it opens: the list still shows where you are.

- **Type to filter** (the name shown and the path); `↑↓` show each folder in the list at
  once, `Enter` stays there, `Esc` (or `` ` `` again) goes back where you were. A folder
  picked here starts on its top row (`Esc` comes back to the row you were on).
- **Folders you never visited** show too, under "found": the best matches by name from the
  [folder index](#files--configuration) (folders below your home and bookmarks, walked in
  the background), ranked by how well the name matches, how near home or a bookmark the
  folder is, and whether you were there lately.
- **`1`…`9`** (with `Shift` too, as in the list) go to the bookmark with that number, always
  its own folder (as `Enter` on its row does): bookmarks are starting points.
  Digits filter only inside a folder you went into.
- **Drives** are places you work in: a drive's row goes back to where you last were on it,
  on the row you were on, and says where (`Backup  → …/texts/demo reviews/`). Picked again
  while you're on it, it goes to its root.
- **`→` goes into** the folder under the cursor (the focused row says how many folders it
  holds, except for drives): the folder becomes the heading, with its subfolders
  hanging from it (typing filters them), the cursor on the first one, while the list beside
  shows what's in the one under the cursor. `→` again goes deeper, `←` back out (the filter
  as it was). `↑` onto the heading, then `Enter`, goes to (or moves into) the folder itself.
- **`F7`** (or `Ctrl+N`) makes a folder in the one under the cursor, and goes into it:
  the place to sort into often doesn't exist yet.
- **`Ctrl+→`** opens the folder under the cursor as the other list
  ([two panels](#two-panels)); yours stays where it was.
- **Bookmarks** change only when you change them. The first time, your home folder (`~`) and
  the desktop are there, as `1` and `2`; removed, they stay away. Nothing else is added by
  itself, and nothing is replaced:
  - the faint row **Add …** below them offers the folder you're in, while it isn't a
    bookmark: `Enter` or a click adds it;
  - `Insert` bookmarks the folder under the cursor (a recent folder, a drive, where you
    are), at the end, with the lowest free number (none once all nine are taken);
  - `Alt+1`…`9` gives the row that number (a folder that isn't a bookmark yet becomes
    one); a bookmark that had the number loses it. A number changes only when you change it;
    its own number again takes it off (the bookmark stays);
  - `Shift+↑↓` moves a bookmark up or down (its number goes along);
  - `F2` gives it a name of its own (empty: the folder's name again);
  - the star at the right of a row: outlined on a recent or found folder, a click bookmarks it;
    filled on a bookmark, a click removes it (as `Del` does; only the bookmark, the folder
    stays). `Ctrl+Z` brings it back, also after the jump list is closed (there it undoes what
    you did last, a bookmark removed or a file operation).
- **The `×`** at its top right closes it, back where you opened it (as `Esc`).
- **A click beside it**, on a row of the list, a folder of its path or in the preview, closes
  the jump list and goes there; the wheel scrolls the list and leaves it open.
- **`Ctrl+E` on a drive** ejects it (see [Drives](#drives)). `Del` never does. `Ctrl+X` gives it an
  index.
- **`Ctrl+F`** closes the jump list and searches in the folder the list beside shows.
- Capital letters don't filter (the filter ignores case); `Shift+Q` quits lazyfile.
- `W` in the list bookmarks the focused folder (on a file: the one shown) in the same way.
  `W` on a bookmarked folder removes the bookmark, and once more brings it back as it was.

**A typed path.** Text that starts with `.`, `~` or `/`, or holds a `/`, is a path from the
folder you're in: `..` up one, `../archive` beside it, `sub/dir` below it, `~/Pictures` or
`/mnt/x` anywhere. The first row shows where that is, the rows below the folders it could
go on to; `Tab` completes the name (the row under the cursor, or as much as they share),
`Enter` goes there, `Ctrl+→` opens it as the other list. In a path, digits are just digits.

Bookmarks are kept in `bookmarks.json` in lazyfile's state folder. The first time, it is
made from the spaces of earlier versions (`spaces.json`): pinned ones become bookmarks with
their numbers, the others go into the history.

### Drives

USB sticks, SD cards and external disks that your desktop mounts show up by themselves
in the **drives** section of the [jump list](#jump-list), and leave it when they're
unmounted; a message says when one is plugged in. Each shows its name and its free
space; the free space turns peach when less than 15 % is left and red below 5 %
(`drive_low_free`), in the jump list as on the bottom of the list's frame (for the
drive you're on). An external drive also says whether it has an [index](#folder-sizes): `(indexed)`,
`(indexing…)`, or `(add index)`, which a click or `Ctrl+X` does (`(finish index)`: one stopped
halfway). While something is written to it, it says so instead, with the time left:
`(writing… ~30s left)`; for a lazyfile copy on every system, on Linux also for what other programs
wrote and the system still has in memory (at most that long: other drives' share counts too).
A drive you use often can be a bookmark with a number like any folder.

On Linux and macOS, what is copied, moved or unpacked to a stick, a card or an external disk is
written out as it goes:
the bar shows what has arrived there, not what waits in the computer's memory, and the
copy is done when all of it is on the drive. So a stick's real speed shows. Eject it
before pulling it out all the same.

Before copying onto another disk, lazyfile checks, and refuses before writing anything:
- that it fits in the free space;
- on FAT32 (most small sticks): that no file is over 4 GB;
- on FAT32 and exFAT: that every name is allowed there (no `: ? * " < > | \` or control
  characters, no trailing dot or space).

The message names the first files in the way; deselect them, rename them (`R`) or
pack them, and send again. For names the drive can't hold, it asks instead, listing
their paths (what can't be seen shown: a Mac folder's custom icon file is `Icon\r`):
`s` copies the rest without them, `r` copies them with `_` for what the drive can't
hold, `l` also puts them in the collection to look at later, `Esc` copies nothing. A
move only offers collecting (its originals would go): copy instead.

**Eject:** `Ctrl+E` on the drive in the [jump list](#jump-list), or a click on the eject icon at
the end of its row. The same icon stands before a drive's name in the path above both lists. While it waits for a copy the icon is a dot, then a spinner until the
drive is gone. lazyfile waits until running copies are
done, leaves the drive if you're on it, writes out what's still cached (after a big copy
by another program this can take minutes: on Linux the time left is shown; wait for the
message), unmounts it and powers the stick off, through `udisksctl` when installed (else `gio` or
`umount`; on macOS `diskutil`). The message tells you when it's safe to pull out. The jump list stays open.
If another program still has a folder or file open on the drive, the message names it
(`in use by doublecmd: close it there, then eject again`).

lazyfile looks for disks mounted below `/run/media/$USER`, `/media/$USER`, `/media` and
`/mnt`, on macOS below `/Volumes` (set `drive_roots` to change that). Network mounts
aren't drives.

**Windows:** the drive letters are the drives: built-in disks (`C: Windows`, `D:`) as
well as sticks and card readers with a card in, each with its label (built-in disks
without the stick's icon). A disk connected over USB counts as external; one over
Thunderbolt looks built-in to lazyfile. Built-in disks are never ejected. Ejecting an
external disk turns the whole disk off, with all its drive letters, as Safely Remove
Hardware does; a stick or card is only unmounted, and its empty letter may stay in
Explorer. Network drives aren't listed (`drive_roots` has no effect).

**iPhone and iPad:** plugged in over USB, unlocked and trusted, a phone shows up as a
drive under its name, with the folders a desktop file manager shows (`DCIM` for photos,
`Downloads`, …; not each app's own documents). lazyfile mounts it with `ifuse`
(libimobiledevice: `ifuse`, `idevice_id`, `idevicename`) in a folder of its own below
`$XDG_RUNTIME_DIR/lazyfile/phones`, and unmounts it when it's unplugged. Eject unmounts it
until it's plugged in again. A phone that isn't trusted yet says so: unlock it, tap
"Trust", and it comes up a few seconds later. Phones mounted with `ifuse` by hand are
listed too. This works on Linux: on macOS, `ifuse` isn't available without a kernel
extension, and the phone the Finder shows isn't a folder other programs can open. Its folders get sizes like a stick's (counting goes slower over the phone's
link). `mount_phones = false` turns this off; without the tools nothing happens.
Mounting a phone by hand, use `ifuse -s`: without `-s`, ifuse 1.2 can hand out damaged
files without an error ([ifuse#107](https://github.com/libimobiledevice/ifuse/issues/107)).
lazyfile's own mounts use it.

A drive mounted read-only says `read-only` instead of its free space (at the bottom left
of either list's frame, the narrow one too), and lazyfile
refuses to change anything on it right away, with a message (Linux mounts Mac drives
formatted with journaled HFS+ read-only). Copying from it works as usual.

### Archives

`Enter` or `→` on a zip, tar or tar.gz goes into it like into a folder (also `.jar`,
`.nupkg`, `.whl`, `.apk` and other zips). Many programs' own files are zips too (`.deck`,
`.sketch`, …): where the preview lists what's packed in one, `→` goes into it and `Enter` opens
it with its app. Inside, the list frame is orange and the title starts with an archive icon. Going
up (`←`) at its top comes back out, onto the archive. The list, the quick filter, the
sorting, the selection and the history work as in any folder; a folder's size is what
its files take unpacked. The preview shows files inside (unpacked to a temporary file
for that, up to 512 MB), and `Enter` opens one with its app the same way.

**Copying out:** select items inside (folders too, also from several folders of the
archive) and copy them like any files: `C` in a real folder, into the other of
[two panels](#two-panels) (always a copy from an archive).
They are unpacked there, the archive stays as it is. Before anything is written, every
name is checked (names with `..`, absolute paths or drive letters are refused) and the
unpacked size must fit on the drive; each file must come out at the size the archive
says it has (and for zips with the right checksum), otherwise it stops and removes what
it wrote. Dates are kept. Links inside an archive aren't made: the message counts them.
`U` undoes it (the unpacked items go to the trash, if unchanged).

**Unpacking:** `:extract` (or `:unpack`) unpacks an archive (or each selected one) beside
itself. It asks first: `Enter` keeps the archive, `t` moves it to the trash once
everything is out (the way back from [`:zip_each`](#zipping)).

An archive that holds one folder (`photos.zip` with `photos/`, as `:zip_each` makes them)
gives that folder; one with several items gives a folder named after it
(`pack.tar.gz` → `pack/`), so nothing spills out. When that name is taken, nothing is
unpacked. `U` undoes it: what came out goes to the trash (and a trashed archive comes
back).

Nothing inside an archive can be changed yet, and moving out isn't possible (it says
so; copy instead). The search (`/`) doesn't go into archives. Encrypted zip entries
aren't unpacked. Both writing into zips and search come later (see
`agentic/plans/archives.md`).

### Collections

The collection is a set of real files and folders from anywhere: a selection across folders, a
search's hits, a command's results. There is one. It lasts:
leaving it and quitting keep it, until you drop it or collect something new.

It opens like a folder, with the filter, preview and keys of one. The title says which
folder all its rows are below.

**By folder:** a line for each folder, the files collected from it below, with their size and
date (`▾ Jazz/Blue/  11 files`). On a folder line:

- `Space` selects its files (again: none) and goes on to the next folder; `3 of 11 selected`
  says when it's only some, also while it is collapsed;
- `←` collapses it, `→` opens it (`Enter` or a click on the arrow: either). On a file, `←`
  goes to its folder line. With everything selected (`Shift+A`), `←` collapses all and `→`
  opens all;
- `X`, `C`, `M` and `D` take its files: those collected, never the folder itself with what
  else is in it. `D` always asks.

The filter finds folders too, with all their files. Sorted another way (`S`: date, size, type)
it is a plain list.

What you do to a row you do to the real
file: copy, rename, trash (journaled and undoable as always). `M` moves the real files out
of their folders, and their rows out of the collection (undo brings both back). Moved any
other way (renamed, or from a folder list), a file stays in the collection under its new
path. One that is gone (deleted behind lazyfile's back, or trashed) shows as "gone" until
you take it out.

A file collected inside a [snapshot](#snapshots) is only a record: the row says `in a
snapshot` and shows the size and date from then. It doesn't stand for the real file, even
where that still exists.

- **`Alt+C`** (`:collect`) makes a new collection: of the selection; without one, of a search's hits
  (`:collect` in the search, which you stay in); else of the paths in the command output shown
  (`:!find . -name "*.jpg"`, or `:find_duplicates`, whose groups it collects). What it held
  before is replaced; `U` brings that back. You stay where you are.
- **`Alt+Shift+C`** (`:collect_add`) adds them to it instead. Paths it has stay once.
- **`:collection`** opens it. So does its row below the bookmarks in the [jump list](#jump-list),
  which says how many paths it holds; `M` / `C` onto that row add the files to it
  (nothing moves).
- **`X`** (`:uncollect`) takes the selection (or the focused row) out of it. The files stay
  where they are: taking out of the collection and trashing are never the same key.
- **New photos from a phone:** `:select_missing` ([above](#what-is-missing-on-the-other-side-or-there-twice)),
  `:collect`, then `:collection`, `A`, and `C` into an inbox folder over there. **Copied out
  of the collection, its rows become the copies**, so what came in stays at hand to rename
  and sort (`U` undoes the copy, and the rows are the originals again).
- **`:drop_collection`**, or the `×` of its row in the jump list, empties it, after a question. Its file goes to the trash, so `U`
  brings it back; the files in it stay.
- `Esc` leaves it, after clearing a filter and the selection (`Backspace` does at once; `←`
  never): back to the folder you opened it from, on the row focused if it is
  there.
- `… | lazyfile` adds the paths piped in, and starts in the collection.
- The collection is a small text file, `collection.collection` (a header line, then one
  path per line) in the state folder (`collections/`); to keep a set of paths, copy it
  under another name. Any collection file opens like a folder, wherever it is.

### Two panels

`Tab` (or `Ctrl+←` / `Ctrl+→` on a folder) opens a second list beside the one you're in:
`Tab` switches, `M`/`C` move and copy to the other list, `Ctrl+X` swaps the sides.
`Ctrl+←` / `Ctrl+→` send a folder the way the arrow points: toward the other list, the
focused folder (or the one you're in) opens there; toward yours, the other list's folder
opens here.

### Comparing folders

With two files selected, `:compare` shows [what differs in them](docs/panels.md#comparing-two-files).

`:compare` compares the two panels' folders all the way down, by content or by size and
date, links files that moved or were renamed, shows what differs inside two files, and
syncs chosen rows as one undoable batch.

![Comparing two builds: new, newer and different files on each side, the bytes that differ in the preview](docs/screenshots/compare.png)

### Snapshots

`:snapshot` records a folder's names, sizes, dates and checksums in one file (ncdu's
format) that opens and compares like a folder later; with a selection, one file of the
selected items.

All keys and details: **[docs/panels.md](docs/panels.md)**.

### Previewers

Outside programs named in the config (`[[previewers]]`) preview what lazyfile doesn't
know, such as camera RAW files or 3D models; see
**[docs/preview.md](docs/preview.md#previewers-of-your-own)**.

### Zipping

Two commands make zips. Both ask whether the originals stay; `Enter` always keeps them,
so nothing goes to the trash by habit.

**`:zip_each`** packs the focused folder (or each selected one) into its own zip beside
it (`photos/` → `photos.zip`), for old projects and package folders that are thousands
of files nobody opens: one file instead of many makes a drive quicker to count and
search. It asks: `Enter` keeps the folders, `t` moves them to the trash once their zips
are checked. The zip holds the folder itself, so unpacking it (`:extract`) brings the
folder back. Photos,
videos and archives are stored as they are, the rest is compressed; symlinks are kept
as links, empty folders, dates and permissions are kept.

The zip is written as `photos.zip.part`, then **read back in full and checked against
the original** (every file, its size and checksum). Only then is it renamed (and, if
you chose so, the folder moved to the trash). Anything wrong on the way and the folder
stays untouched. `U` undoes it (the zip to the trash, a trashed folder back).

**`:zip`** puts the selection (or the focused item), files and folders together, into
**one new zip**. It asks where, with the whole path in the field and the name selected:
one item offers its own name (`photo-001.zip`), several the folder they are in
(`project.zip`). Typing replaces the name and keeps the folder; `→` (or `←`, `Home`,
`End`) drops the selection to edit the path, `Tab` completes folders, and a path without
`/` at the start counts from the folder shown (`./old/project.zip`). `.zip` is added when
you leave it out. The folder offered is where `C` would copy (the other list with two
panels, else the folder shown); when that one is read-only, it's the folder shown, and
the prompt says why. The prompt's title checks the path as you type (no such folder,
read-only, the name taken). `Enter` keeps the originals, `Ctrl+T` moves them to the
trash once the zip is checked. It is written and checked the same way; `U` undoes it. Two items with the same name (from a collection) can't go into one zip.

On an exFAT or FAT drive, a job of more than a few items gets a folder of its own in the
trash (Linux): adding to one big folder gets slow there. Undo puts every file back as always;
other file managers show such a job as one folder, `lazyfile-<date>-<time>`.

On an external drive, the trash is on that drive: the space comes back when the trash
is emptied.

### Undo

Every operation can be undone with `U` (and redone with `Y`), **also after a restart**: a
step from an earlier session is shown with its age first, and undone only after `y`.
A popup shows the end of the queue while you do: the next step marked, each with its age,
what was just undone struck out below. It goes after a moment, or with any other key. A click
on the undo hint in the footer opens it to look, until `Esc`. A step that can't be undone (a
file changed, a drive isn't there) says why and stays in the queue: `U` tries again,
`Backspace` drops it from the queue, to get at those before it.
Deleting means moving to the system trash; undo takes the items back out. Before
undoing, lazyfile checks that nothing changed since: a copy that was edited afterwards
isn't removed, a file isn't moved back over a new file of the same name. Every step is
written to a journal before it runs. **`:journal`** reads it back: what lazyfile did, operation
by operation, every path from → to (an undo too: "restored ~/Pictures/photo-001.jpg (from the
trash)"), and how each ended, a failed step and why included.

Moving a single file in view to the trash asks nothing (undo is one key away). A folder,
several items, or items in other folders (a selection) ask first. The question for a
folder offers `a`: yes, and don't ask again for folders. That writes one line,
`confirm_trash = "multiple"`, at the top of your `config.toml` (nothing else there
changes); set it back to `"folders"` to be asked again, or to `"always"` to be asked for
every item.

`Shift+Del` deletes for good, after a question; that can't be undone. Neither can what
a command from the [command line](#command-line) does.

### Folder sizes

Folder sizes are counted in the background, the visible folders first, and cached.
`~1.2G` marks a total from an earlier run that is being recounted (a folder's date
doesn't change when a file deep inside grows, so old totals are only estimates). `…`
means still counting. Symlinks aren't followed, other file systems and network mounts
aren't entered, hard links count once. Sort by size (`S`) re-sorts as totals arrive.
A folder still being counted shows what is known so far (`~421.9G`).

**Big, slow drives.** Some drives take minutes to count (an exFAT backup drive with a
few hundred thousand files). Give them an index: on the drive, run `:index_drive`, or
list them in the config:

```toml
index = ["Backup*"]             # drive names; or mount points: "/run/media/*/Backup"
```

A slow folder on an indexed drive shows at once, as the index remembers it: its rows are
dimmed until they are found on the drive (`from the index, checking… 812/1866`), and what
is gone leaves the list at the end. You can go on into the folders meanwhile; one that is
gone leads back, and says so. Nothing is done to an item that isn't there any more.

Copying from an indexed drive starts at once: the index says how much there is, and each
folder is checked as the copy gets to it (`~33%`: still an estimate). If something it
didn't know turns up (a name the target can't hold, too little room), the copy stops there,
keeps what it has copied and asks; copying again (`Enter` when asked) goes on. Moves to another drive are counted first.

`:index_drive` also counts the whole drive in the background, after the folders you
look at (moving around pauses it; it goes on from where it got), so the index is
complete. A folder goes into the index once everything below it is counted, so quitting
before the end leaves the folders being counted unfinished; the next time, lazyfile
fills in just those gaps by itself (the folders the index has, unchanged, aren't read
again). Counting also waits while files on the drive go to the trash, and on a slow drive (USB, a
spinning disk, the network, exFAT) while anything is copied from or to it: the list says
`sizes paused`. Other drives are counted meanwhile. The preview of any
folder on the drive says how far the index is: `Index
complete · saved 2h ago`, `unfinished, filling in the gaps…`, or `unfinished`. A drive
indexed once keeps its index whenever it's plugged in; to stop, delete its file in
`~/.cache/lazyfile/index/`.

lazyfile then keeps a list of every folder and file on that drive (names, sizes,
dates), on this computer, not on the drive (in `~/.cache/lazyfile/index/`, one file per
drive, found again wherever the drive is mounted). The next time the drive is plugged
in, folder sizes and the stats beside them show at once, marked `~` with the index's
age (`· index 3d ago`), while counting confirms them in the background and keeps the
index up to date. Saved when the drive goes away and on quit.

### Sizes and dates

Names are gray with a faint hint of the kind's color (folders bold and plain gray);
extensions are a little dimmer. Sizes have one decimal and a unit (`942`,
`12.3k`, `1.2M`, `110.0M`, `4.4G`, powers of 1000; the decimal points line up), colored by magnitude as in eza: bytes
dim, kilobytes gray, megabytes bright, gigabytes and terabytes warm. Folder sizes are
in parentheses, `(12.3G)`; the parentheses don't shift the numbers. Empty folders say so: `old/  (empty)`; folders with only
folders below, no files, too (`shell/  (no files)`, once their size is counted).

Unusual **permissions** are said the same way, for you: `(read-only)`, `(no access)`,
`(executable)`, and in peach `(set-uid)`, `(set-gid)`, `(writable by all)`; joined with
the rest (`photos/  (empty, read-only)`). A file you can read and write says nothing.
On a drive mounted read-only, the items aren't marked read-only or writable by all one
by one (the permissions don't decide there); the frame says `read-only` once.
On FAT, exFAT and NTFS drives, where every file looks executable, only read-only and no
access are said. The preview shows the whole mode (`Mode  rwxr-xr-x (755)`, with the
owner when it isn't you). `permission_marks = false` turns the words off.

### Permissions

`:chmod` changes the permissions of the selection (or the focused item), written as
`chmod` takes them: `:chmod 644`, `:chmod +x`, `:chmod g-w,o-r`. `-R` changes everything
inside folders too; with `X`, execute goes only to folders and to files someone can run
already, so `:chmod -R a+rX` is safe on a mixed tree.

- Undoable, like everything: `u` puts each item's old permissions back, and leaves any
  that changed since alone.
- Links are left alone (a link's permissions are its target's).
- It asks first with `-R`, and before it takes your own access away (your read
  permission, or entering a folder).
- On Windows only the read-only flag of files: `-w` (or `444`) sets it, `+w` clears it;
  `+x` and the like say Windows has no such thing. Folders show no `(read-only)` there
  (Explorer uses that flag for customized folders like Documents).

It has no key; bind one in `[bindings]` (`chmod = "ctrl-p"`), and the key opens the
command line with `chmod ` typed.

A faint **bar** right of each size shows it against the biggest item in the folder (five
columns, in eighths of a column; folders blue), so where the space goes shows at a glance; folders
get theirs once counted. It needs room: a narrow list leaves it out. `size_bars = false`
turns it off.

In a **git repository**, a mark beside each size says what changed: `M` (or `D`, `T`)
changed and not staged (peach), a letter in green for what's staged (`A` added, `M`, `R`
renamed), `+` untracked (teal), `!` a merge conflict (red). A folder with changes below
it gets a `•` in the color of what matters most there. Ignored files and folders
say `(ignored)` behind the name (files inside an ignored folder don't: the title
does), and where the ignoring starts they're dimmed too (less than hidden ones, the
icon too). Inside an ignored folder nothing is dimmed (it
would be everything); the title says `· ignored`.

Safe in a repository from anywhere (a download, a stick): lazyfile runs `git status`
so that nothing the repository's own config names is run (its `core.fsmonitor`
command, its filters). Submodules aren't looked into. The right end of the list's top line shows the branch, how far it is ahead or
behind its upstream, and how many files changed (`⎇ main ↑1 · 3 changed`). It's one
`git status` per repository, run in the background each time the folder is read
(`Ctrl+R` reads it again); git never takes a lock for it. Without git, or with
`git = false`, nothing shows.

`size_format = "bytes"` shows exact bytes instead, without separators: brightness groups
the digits (in each group of three the hundreds digit brightest, groups brighter towards
the front), and the hundreds digits are underlined (`size_underline = false` turns that
off); folder sizes are half as bright.

Dates are dimmer and read `2026-12-30 12:12`; changes of the last ten minutes read `3m ago`. Dates fade
with age, per folder: its newest date is the brightest, its oldest the dimmest, and minutes or
hours apart differ more than years apart, so what just arrived stands out.

New or changed files **flash** green for a moment, also when another program writes them.

Going into a folder, its list slides in from the right while the old one fades out
(going up: from the left, at full brightness at once). Sizes and dates stay where they are: what changes there
fades. When panels come, go or change size (a second list, Tab, the jump list, reading a
file, the selection box), they ease into their new places instead of jumping: a new panel
grows out of the edge beside it. When a path is too long for the title, going into or out
of a folder slides the shown part of it, so you see which part stays. `transitions = false`
turns all of this off (the default on macOS, whose own Terminal draws it unevenly);
`transition_ms` sets how long going into a folder takes (100 ms); panels take half again
as long.

## Keyboard shortcuts

`?` (or `:`, `F1`) shows every key in the app, for the scheme in use. The ones used most:

| commander | vim | |
|---|---|---|
| arrows | `j` `k` `h` `l` | move, parent folder, into a folder (or read a file) |
| *type* | `/` | quick filter |
| `/` `Ctrl+F` | `Ctrl+F` | search below this folder |
| `Space` | `Space` | select |
| `M` `C` `F6` `F5` | `M` `C` | move, copy: pick where in the jump list (two panels: to the other list); `C` on one item: a copy beside it under a new name, `Tab`: elsewhere |
| `R` `F2` | `R` | rename (several: the rename dialog) |
| `D` `F8` | `D` | to the trash |
| `U` `Y` | `u` `y` | undo, redo |
| `N` `T` `F7` | `N` `T` | new folder (with a selection: the items moved into it), new file |
| `` ` `` `Alt+↓` | `` ` `` `Alt+j` | the jump list: bookmarks, drives, recent folders |
| `Shift+1`…`9` | `Shift+1`…`9` | go to a bookmark |
| `Tab` | `Tab` | two panels; with two: switch lists |
| `:` | `:` | command line |
| `Q` `F10` | `q` | quit |

`keys = "vim-direct"` puts `d` `m` `c` `r` `n` `t` on plain letters too.

Every key and action, your own bindings, the command line and the mouse:
**[docs/keys.md](docs/keys.md)**.

### Renaming many files

`R` (`r`) with several items selected opens the rename dialog in the list's place: match
(text or regex), new name with the current name, numbers, when (`$T`) and where (`$P`) a
photo was taken, plain letters; every new name shown live. `↑↓` go from field to field,
`Ctrl+↑` (or `Shift+↑`) brings back earlier renames and presets, `Ctrl+E` edits the names in `$EDITOR`.

All fields, placeholders and presets: **[docs/renaming.md](docs/renaming.md)**.

### Search

`Ctrl+F` (commander: `/`) finds files and folders anywhere below the shown folder, as
you type: plain text, fuzzy or regex, with `.gitignore`-style patterns (`*.jpg`,
`build/`). Words after `|` hide what they match, `Tab` searches inside files, and the
sidebar filters the hits by extension or size.

All keys, patterns and settings: **[docs/search.md](docs/search.md)**.

### Key bindings

Any action can get keys of your own in the config (`[bindings]`, `unbind`); see
[docs/keys.md](docs/keys.md#your-own-keys).

### Command line

`:` runs lazyfile's commands (every action is one: `:trash`, `:chmod +x`, `:sort date`),
listed as you type, with the keys of each: the command panel is also the help, and
says which version this is (at the bottom left). `:!cmd` runs shell commands in the shown folder. See [docs/keys.md](docs/keys.md#command-line).

## Mouse

Wheel scrolls, click focuses, double click opens, Ctrl+click or right click selects,
Shift+click selects a range (where the terminal passes it on: most keep Shift+click for
selecting text); a click on the narrow list of two panels switches to it. Every
scrollbar can be dragged; a click on one jumps there. The cursor stays where it was.

What a click acts on **lights up** under the mouse: a slightly lighter ground, reddish for
what removes or stops something. Hovering does nothing else, and a key puts it out until
the mouse moves again. Besides the rows of the lists:

- **the folders in the path** above the list: goes there, onto the folder you came from; the
  `…` of a path that doesn't fit opens the [jump list](#jump-list);
- **the folders of a path in the preview** (*Also in*, the folder of a search hit, where a link
  leads): goes there; the name of a copy: onto it;
- **what is in a folder**, in its preview: into a folder, onto a file;
- **the key hints** at the bottom, and the answers to a question there: as pressing the key.
  Deleting for good is the exception: that takes the key.

## Preview

Text and code highlighted, Markdown and documents (Word, OpenDocument, PowerPoint,
Excel, EPUB, HTML) read like a page, images in the terminal's own graphics with their
EXIF facts, DICOM images, PDF pages, video frames with a seek bar, archives and folders
with what's inside, and where else the focused file's content is (its copies).
`pdftoppm`, `ffmpeg` and `heif-dec` add PDF, video and HEIC; nothing else is needed.

### Reading a file

`→` on a file widens the preview to read it (`/` finds in the text); `→` again edits it.
Pictures get a strip of thumbnails beside them; `↑↓` go through the files.

### Quick edit

Small text files edit in place, with undo, find and safe saving; `u` undoes a save.

All kinds, keys and the editor: **[docs/preview.md](docs/preview.md)**.

## Files & configuration

The settings live in `~/.config/lazyfile/config.toml`, all optional: `:config` opens it,
made with every default and a comment each. Undo, the journal, bookmarks, the session
and the indexes are kept in `~/.local/state/lazyfile/`, folder sizes in
`~/.cache/lazyfile/`.

Every setting and file: **[docs/config.md](docs/config.md)**.

## Development

```sh
cargo build --release
cargo test --release
cargo build --profile dist   # as published: fat LTO, about 8 MB, slower to build
```

| File | Role |
|---|---|
| `src/main.rs` | Arguments, terminal setup, event loop, `$EDITOR` |
| `build.rs` | Puts the syntax set together at build time (syntect's and `src/syntaxes/`) |
| `src/app/mod.rs` | State, keys, modes, selection, wiring of the workers |
| `src/app/folder.rs` | Listing a folder, reloading, watching it, moving between folders |
| `src/app/messages.rs` | What the workers send back, the tick |
| `src/app/operations.rs` | File operations, asking first where it matters |
| `src/app/keys.rs` | Keys: the two schemes, each mode's keys, the keyboard guard |
| `src/app/history.rs` | The folder history (Alt+← →) and the jump list (`` ` ``) |
| `src/app/panels.rs` | Two panels |
| `src/app/places.rs` | Back and forward through the tables and the tree of a JSON file |
| `src/app/mouse.rs` | Clicks, the wheel, drags |
| `src/app/tests.rs` | The app's tests |
| `src/ui/mod.rs` | Rendering: the layout, the frame, shared helpers |
| `src/ui/list.rs` | The list: rows, names, sizes, size bars, the folder transition |
| `src/ui/preview_view.rs`, `stats.rs` | The preview; extension and size charts |
| `src/ui/sidebar.rs`, `panels.rs` | The selection beside a search; the other list, the jump list |
| `src/ui/compare_view.rs`, `search_view.rs`, `editor_view.rs` | Compare, search, quick edit |
| `src/ui/footer.rs`, `command_line.rs`, `dialogs.rs` | The footer and inputs; the command line; dialogs, toasts, help |
| `src/ops.rs` | File operations, journal, undo (the trash behind a trait) |
| `src/listing.rs` | Reading and sorting a folder |
| `src/filter.rs` | The quick filter |
| `src/search.rs` | Recursive search |
| `src/rename.rs` | Multi-rename rules |
| `src/bookmarks.rs` | Bookmarks: your order, your numbers, your names |
| `src/sizes.rs` | Folder size scanner and cache |
| `src/preview.rs` | Preview worker |
| `src/previewers.rs` | Previewers: outside programs from the config |
| `src/kitty.rs` | Images placed directly with kitty graphics (Konsole) |
| `src/strip.rs`, `src/thumbs.rs` | The picture strip: where things are; its thumbnails |
| `src/dates.rs` | Date text and fading |
| `src/input.rs` | One-line text field |
| `src/config.rs` | Config file |
| `src/theme.rs` | Colors (Catppuccin Mocha on darker grounds) and icons |

Tests run in temporary folders and use a folder in place of the system trash; they
never touch your files.

`lazyfile --dump=120x30 [FOLDER] --keys "…"` renders one frame as text (for checking
layouts without a terminal).

## License

[MIT](LICENSE)

The place names for renaming by place come from [GeoNames](https://www.geonames.org/)
(CC BY 4.0): cities over 15 000 people, their regions and countries, in
`data/places.tsv.gz`, made by `tools/places.py`.
