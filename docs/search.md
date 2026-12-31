# Search

Finds files and folders anywhere below the shown folder, as you type.

`Ctrl+F` starts it (commander scheme: `/`). The list fills in the background; you can
type at once.

## What you type

| Mode | Key | Matches |
|---|---|---|
| Text (default) | | every word appears in the path; hits in the name come first |
| Fuzzy | `Ctrl+F` | the letters in order, gaps allowed: `lzcfg` finds `lazyfile/config.toml` |
| Regex | `Ctrl+R` | a regular expression (`project.*\.cs$`), any case |

**Only this folder:** `Ctrl+S` leaves out everything in subfolders, `Ctrl+S` again brings it
back. Both this and the regex mode are boxes at the right of the search line, to click
(`□ regex  ■ subfolders`). A new search always starts with the subfolders.

Words with `*` or `?` are patterns, written as in `.gitignore`:

| Pattern | Finds |
|---|---|
| `*.obj` | names ending in `.obj`, at any depth |
| `project*.cs` | names starting with `project`, ending in `.cs` |
| `assets/**/*.obj` | `.obj` files anywhere below an `assets` folder |
| `/*.obj` | only directly in the searched folder |
| `build/` | folders only |

A pattern is the whole name, not a part of it. The search line shows what that means,
faded: `^` where a name must start (`^abc*`), and at the end how the pattern could go on.
`abc*` suggests `.ext`. `a*r` suggests `.*`: alone it finds only names that end in `r`;
`a*r.*` finds `alphar.txt`. Then `|exclude`: see [Hiding](#hiding). All of it is only
shown: it isn't part of what you typed.
Characters with a meaning are colored, in regex and fuzzy mode too.

Patterns and plain words mix: `*.obj tree`.

## Hiding

Words after `|` hide what they match: `*.obj | build/ bin/` lists `.obj` files, but
none inside `build` or `bin`. A plain word hides whatever has it anywhere in its path, just
as a plain word before the `|` finds it: `cat*.jpg | docu` leaves out everything in
`Documents/`. To hide only what has exactly that name, write a folder with `/` (`| bin/`) or
use a wildcard (`| *.tmp`). Entries of `search_hide` in the config are names: `bin` is only
what is named `bin`.

The bottom border counts what's hidden (`· 1234 hidden ▴`). Click it for a list with
one row per word; click a row to show those hits again.

## Inside files

`Tab` goes to the second field, **containing**: text to look for inside the files
the name query matches. Each hit shows its first matching line (`notes.txt:232  the line with the
text`, the text marked), and the preview starts there, the text marked wherever it shows; a tick in the preview's scrollbar marks each
line with it in the whole file. Reading the hit (`→`), `/` finds in it. Binary files
and files over 32 MB are skipped.

## Narrowing down

While searching, the sidebar sums up the hits: count, total size, file extensions, and
histograms of their sizes and of when they were modified. The rows are filters with a
box to tick: click them, or press `Tab` twice and use the keys (`:search_filters` goes
straight there, also from the list).

- Several ticks in one group add up (`.jpg` or `.png`); the groups all apply
  (`.jpg` or `.png`, *and* 1M–10M, *and* from 2024). Folders drop out.
- A group's counts leave out its own ticks: they say what ticking another row adds.
- A size or length row is named by where it ends: `<10M` is what lies between the row above
  (`<1M`) and 10 MB. The last one has no end: `≥1G`.
- Dates are years. A ticked year opens its months; ticking one narrows to it. With only
  one year among the hits, the months show at once. *unknown*: no date.
- Each date row has four thin bars, the newest on top: the quarters of a year, about the
  weeks of a month.
- **Photos, videos and sound files** have groups of their own: *length* (videos and sound),
  *resolution*, *aspect*, *orientation* (photos and videos).
  They are read in the background once you go to the filters (or click *read media
  details*); the counts fill in, and the top says how many are left. What was read is
  kept in `~/.cache/lazyfile/media`, so the next time is quick.
  - Only files that the ticked extensions, sizes and dates leave are read. In a big folder,
    tick those first (`.mov`, below 1 MB). Then a count like `≤12` in another row means that
    its files weren't read: at most that many. Tick the row to read them.
  - Resolutions go by either side, so an upright 1080p video is 1080p too. In between counts
    as the smaller one: *720p* is all from 720p to below 1080p.
  - An aspect is upright or not: *4:3* has 1440×1080 and 1080×1440. *wider*: than 16:9.
  - *unknown*: couldn't be read. JPEG, HEIC, MP4, MOV, MP3, WAV, FLAC, OGG, Opus and
    M4A need no tool; other videos (MKV, WebM, AVI) and sound (AAC, WMA) need `ffprobe`.
- To keep a few and drop the rest: `Space` on those to keep, then `:invert_selection` selects
  the other hits instead (only hits: what the filters leave out stays), then `D`.
- The bottom border says what is ticked.

| Key (in the filters) | |
|---|---|
| `↑` `↓` | move between the rows |
| `Space` `Enter` | tick, untick |
| `Backspace` | untick all; with nothing ticked, back to the name |
| `Tab` `Esc` | back to the name, the ticks kept |

Commands for files (`D`, `M`, …) do nothing while the keys are in the filters.

## Keys

| Key | |
|---|---|
| `Tab` `Shift+Tab` | the name, inside files, the filters |
| `↑` `↓` | move between hits |
| `Space` | select (hits from many folders, then move them at once; copying or moving asks whether to keep their folders) |
| `Enter` | open the file with its app, or enter the folder |
| `Esc` | close the search at the hit's folder, the hit focused |
| `Backspace` (nothing typed) | untick the filters, then leave the search |
| `A` | select all hits |
| `S` | order: best match, name, date, size, extension |
| `H` | show or hide hidden files |
| `R` | rename the hit or the selection, then come back |
| `Ctrl+Z` `Ctrl+Y` | undo, redo (`U` and `Y` are typed) |
| `Ctrl+G` | drag the selected hits (or the focused one) into other apps; the search stays |
| `Ctrl+C` | the selected hits (or the focused one) on the clipboard, to paste into any app |
| `P` | their paths as text on the clipboard |

The query ignores case, so capitals stay commands. Other commands (`D`, `M`, …) go to
the hit first, then act on it.

## Settings

```toml
# always hidden, but counted and shown again with a click
search_hide = ["obj/", "~/.cache/"]

# never read at all (replaces the default)
search_skip = [".git", "node_modules", "target/"]

# stop listing after this many entries
search_max_entries = 2000000
```

- A name (`obj/`) applies everywhere. A place (`~/…`, `/…`, `C:\…`) applies only
  there, and not when you search inside it.
- Hidden folders are still read: that's how they're counted. Use `search_skip` for
  folders too big to be worth reading.
- On a drive with an [index](../README.md#folder-sizes), the list appears at once and
  is corrected as the drive is read.
