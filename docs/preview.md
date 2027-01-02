# Preview

The right side shows the focused item. Moving through a folder of pictures, or
the hits of a search, doesn't flash: the next three files the way you go are prepared ahead.

## What it shows

| Kind | Shown as | Needs |
|---|---|---|
| Text and code | syntax highlighted, the first 5000 lines | |
| CSV, TSV | a [table](#tables) | |
| Markdown, HTML | a page: headings, lists, links, tables, code | |
| Documents | Word, OpenDocument, PowerPoint, Excel, EPUB, RTF read like a page | |
| Images | the terminal's own graphics, turned upright, with EXIF facts and where they were taken | |
| HEIC/HEIF | as images | `heif-dec` or ImageMagick |
| JPEG 2000 | as images | |
| PDF | a page, read wide with [those around it](#the-film-strip) below; the wheel turns pages | `pdftoppm` (`pdfinfo` for the title) |
| Video | a frame, read wide with [thumbnails](#the-film-strip) or a seek bar; the wheel scrubs | `ffmpeg` (`ffprobe` for the facts) |
| DICOM | the picture in the file's own window, modality, body part, study, series, bit depth, compression; several frames turn like pages (patient names and IDs are never shown) | |
| Archives | contents, sizes, how much is packed; `→` goes into one ([Archives](../README.md#archives)) | |
| Folders | total size, file count, when the files were modified (a calendar bar: years, months or the days of one month, whichever fits), extensions and a size histogram (click any of them to search for those files) | |
| Binary | a hex dump of the first 1 KB, 16 bytes a row where the pane is wide enough (else 8) | |

### Tables

A `.csv` or `.tsv` file shows as a table. The names of the columns stay above the rows; the line
after them (at the bottom when they fill the panel) says what the numbers of each come to (`Ø` the average, see `A` below) or its type (date or text, in JSON also list or object) and,
where there is room, how many cells are empty. A table with a single row has no such line. Numbers stand right, in the colors of the JSON tree (pale pink), as texts and dates; peach is what you look for. Columns
are as wide as they need to be; when that is too much, the widest are cut with `…`, and when there
are too many, `+12 ›` says how many are left out (`→` widens the preview, a click goes on to them).
A list in a JSON table has its values in their colors, its brackets and quotes are faint.

- Numbers with many decimals are rounded to about five digits, as many as mean something for most
  numbers of the column: 0.1235, 12.346; tiny ones as 5.626e-17. Two decimals always stay. Inside the table the line below
  has the whole number; copying and sorting use it, and a column made wide shows it.
- The separator (`,` `;` tab `|`) is found from the first rows, and so is whether the first row has
  the names; without names the columns are numbered.
- Files that aren't UTF-8 are read as UTF-16 or Windows-1252, as Excel writes them.
- Rows with more or fewer cells than the first are shown, and counted under **Uneven**.
- Files over 50 MB show as text (`table_max_bytes` in the [config](config.md)), on sticks,
  external disks and network drives those over 4 MB; so do files that can't be read as a table.
  The preview says so.

`/` finds in all rows while reading. `V` (vim: `v`) shows the file as it is written, and the table
again; the files after it, too. [JSON](#json), Markdown and HTML files have both views as well.

`→` once more goes into the table, onto a cell. The top line of the frame has its whole
text, however much the column cuts off; a long one stands below the table.

| Key | |
|---|---|
| `↑` `↓` `←` `→` (vim: `h` `j` `k` `l`) | to another cell; `PgUp` `PgDn` a page, `Home` `End` the first and last row, `Ctrl+Home` `End` the first and last column |
| typing (vim: `/` first) | only the rows with this; several words with `&` between them (`blue&lamp`), in any column and order. When what was found is in a column out of view, the cursor goes there. A word that only names of columns have leads to that column and hides no rows; `lamp&price` goes to the price of the lamp. `price:123` finds the value in columns with that name alone; parts are enough (`pri:12`), a space after the colon is fine, and `price:` finds all rows that have one. Closed columns with something found are open meanwhile. `Esc` shows all again |
| `Tab` `Shift+Tab` (vim: also `n` `N` after `Enter`) | the next cell or name of a column with this, or the one before, round at the ends |
| `Enter` | edit the cell: `Enter` saves, `Esc` leaves it as it was ([below](#editing-a-cell)). In JSON, a cell with a table in it opens that instead |
| `U` `Y` (vim: `u` `Y`) | undo and redo, as in the list |
| `Space` `Insert` | select the row (or not) and go on. Selected rows that scroll out of view stay at the top or bottom edge, those the filter hides on top. They are compared: what is the same in all of them is faint. `C` and the line after the rows are of these rows alone then, and the frame has the sum `Σ`, the average `Ø` and the range `[1 – 3]` of the cursor's column. `Esc` (after the filter) drops the selection |
| `S` (vim: `s`) | sort by this column: up, down, as in the file. Numbers and dates by value, empty cells last |
| `A` (vim: `a`) | at the end of number columns: the average `Ø`, the sum `Σ`, the smallest and largest number. Of the rows shown: filter, and it is the sum of those |
| `Ctrl+←` `→` (macOS: `Shift+←` `→`; vim: `H` `L`) | the column wider (as wide as its cells) or narrower: a widened one as it was, then down to a mark |
| `Ctrl+C` | copy the cell |
| `↑` on the first row | onto the names of the columns. `Enter` closes or opens this one and goes on to the next, `E` (vim: `e`) closes all but the selected ones, or opens them all again: then typing shows just the columns with what you look for. `R` renames a column (CSV). `Space` selects columns there, `C` copies them as CSV with their names (the selected rows, else those shown), `Ctrl+←` closes the selected ones or this one (widened ones get their usual width first) and `Ctrl+→` opens them. `Ctrl+C` copies the name, or the selected columns; `↓` goes back to the rows |
| `C` (vim: `c`) | copy the column: the selected rows, else those shown, a line each |
| `F` (vim: `f`) | the whole width for the table, without the list |
| `V` (vim: `v`) | the file as it is written |
| `F4` | quick edit |
| `T` (vim: `t`) | JSON: show this row in the tree, with the tables it is in |
| `Q` (vim: `q`) | quit lazyfile |
| `Esc` `Backspace` | back to reading, or to the table or tree it was opened from; sorting and widths are still there when you go in again. While something is typed, `Backspace` deletes from it first |

#### Editing a cell

All of the text is selected at first: typing replaces it, an arrow goes into it. Saving changes this
cell in the file and nothing else: quotes, spaces, comments and line ends stay as they are. `U` takes it back.
The rows stay where they are, also when they are sorted by this column.

- In JSON a text stays a text and a number a number (or becomes `null`); `null` can become anything.
- If the file changed on disk meanwhile, nothing is written.
- Up to 1 MB (`edit_max_bytes` in the [config](config.md), as for quick edit), and only UTF-8. Cells with
  several lines, rows and columns are for `F4`.

A closed column is only a `›` in the line of the names and a faint line below it, several stand side by side; with the cursor there, the frame has its name.

A click on a cell goes there, one on a column's name sorts by it, one on the `‹` after it closes the
column, one on `›` opens it again, one on the average shows the sum.

### JSON

A `.json`, `.jsonl`, `.ndjson`, `.jsonc` or `.geojson` file shows as a tree: the outer levels open,
closed objects as `{theme, scale, tags[4], …3 more}` (4 entries in `tags`), closed lists as
`3× [1, 2, 3]`, those with a single entry without the count. The bar on the left says how much of the file is behind each line and not to be seen:
where the data is. Opening an entry passes its bar on to the lines in it. The bars grow with the
square root, so that small parts show: a quarter of the file is half a bar.
Comments, commas too many and keys without quotes (`{Name: "Light"}`) are let pass.

A list of similar objects is a table, and its columns stand in the brackets: `74× [id, name, size]`.
So are lists of lists of the same length and objects of similar objects, by an id for instance;
entries that are `null` are empty rows. A list with only one object in it is a table of one row, unless
that has more than 16 columns. Open, a table stands in the tree with its first 10 rows, on
a darker ground, and `Enter` goes into all of it. Objects in the rows become columns of their own
(`size.w`); a longer list in a cell shows as what is in it, after a `▸`, and when that is a table too, it shows
in the lower part while the cursor is on it. A file that is such a list as a whole, as most `.jsonl`
are, shows [as a table](#tables) at once. When most of its rows have
tables in them (not in `.jsonl`), it stands in the tree, and these open in place; `Enter` on a closed row goes into all of it.

A file with a mistake in it shows as text, and the preview says in which line. The sizes are those
of tables (50 MB, on slow drives 4 MB). `V` (vim: `v`) shows the file as it is written.

`→` once more (or `/`) goes into the tree. The top line of the frame has the way to the value under
the cursor, as `jq` writes it, and the value, the bottom line how many values there are and the filter. A value too
long for that shows whole below the tree.

| Key | |
|---|---|
| `→` (vim: `l`) | open, a table with its first rows (near the bottom, the view scrolls to show what opened and the line after it); an open one: on to its first line. On a row of a table with a `▸` (in a capsule where the cursor is): what is in it, right there on a brighter ground and in brighter colors, and so on inside that: the more there are in each other, the smaller the steps between their grounds. On `▸ show 8 more…`: these rows, 200 at a time |
| `←` (vim: `h`) | close; then to what the line is in |
| `Enter` | while searching: done, all lines again, on this match, in the middle. Else into the table, onto the row the cursor is on, or into the one that is open in this row; `Esc` comes back. On anything else: open and close |
| `Ctrl+→` `←` (macOS: `Shift+→` `←`; vim: `E` `C`) | open or close everything below |
| typing (vim: `/` first) | only the values with these words in them or in the keys on the way there: `items lamp`. `price:123` finds the value under such a key alone, also in a list there; parts are enough (`pri:12`). `↑` `↓` go from match to match, `Tab` completes the word as shown behind the cursor. `Esc` shows all again, the cursor staying where it is |
| `Ctrl+C` | copy the value |
| `C` (vim: `y`) | copy the way to it: `.items[3].name` |
| `F` `V` `F4` `Q` `Esc` `Backspace` | as in a table |

A tree can also be gone through by its levels. The vim keys are much as in `jless`. In the commander
scheme, where letters are looked for, `L` and `Space` do this only while nothing is typed:

| commander | vim | |
|---|---|---|
| `Shift+↓` `↑` | `J` `K` (`Shift+↓` `↑`) | the next and previous line at the same level |
| `Shift+Home` `End` | `0` `^`, `$` | the first and last line at this level |
| | `H` (`Shift+←`) | to what the line is in, leaving it open |
| `→` | `L` (`Shift+→`) | to the first line inside (`L` opens it first, `→` once more goes there) |
| `L` | `e` `c` | open or close this one and all beside it (`L` by turns) |
| `Ctrl+→` `←` (macOS: `Shift`) | `E` `C` | open or close this one and everything below it |
| `Space` | `Space` | open or close. So does `Enter`, except on a table, which it goes into, and on a single value, which it edits |
| `Enter` | `Enter` | on a single value: edit it, as [a cell](#editing-a-cell) |
| `U` `Y` | `u` `Y` | undo and redo, as in the list |
| `F3` `Shift+F3` | `n` `N` (`F3` `Shift+F3`) | after a search ended with `Enter`: the next and previous match, round at the ends |
| `Home` `End` | `g` `G` | the first and last line of all |
| `Alt+←` `→` | `Alt+h` `l` | back and forward: see below |
| `PgDn` `PgUp` | `Ctrl+F` `Ctrl+B`, half: `Ctrl+D` `Ctrl+U` | a page down and up |

`Alt+←` goes back the way you came through the tables and the tree, `Alt+→` forward again: into a
table and out of it, to a match, with `T` from a table to the tree. Each is as you left it: the cursor, the
filter, the sorting, the widths of the columns, what was open, and where `Esc` leads from there. In the
app and terminals of macOS `Alt` is `Option`, where the terminal passes it on.

`Ctrl+N` `Ctrl+P` work as `↓` `↑`, with either scheme.

### Sharp pictures

Images use kitty graphics, sixel or iTerm2, Konsole's directly, otherwise half blocks:
coarse, as in the Terminal app of macOS, which shows no pictures. iTerm2, Ghostty, kitty and
WezTerm show them sharp.
`image_protocol` in the config overrides the detection. Small pictures are enlarged to
fill the preview, smoothly and at most 4× (a 512 px scan on a big screen; an icon stays
small). `preview_enlarge` sets how far: `8` for small scans, `0` as far as the preview goes,
`1` keeps them at their own size.

Facts above the preview include the size, the date, the [mode](../README.md#permissions)
and, for media, camera, exposure, duration and resolution.

DICOM files (`.dcm`, or any file with `DICM` at byte 128, as scanners write them without
an extension) need no outside program: JPEG, JPEG lossless, JPEG 2000, RLE and deflate
are built in (not JPEG-LS), so going through a series is as quick as through photos.

## Copies of the focused file

- **Where it is too:** every row that holds its content gets a teal dot after its icon,
  in both lists: its copies, and the folders they are in. A list that scrolls also shows
  them as teal dots left of its frame, at their place in the whole list, so a copy out
  of sight can be found (the selection the same way, in yellow). With two panels the files of
  both folders are made known to the duplicate index (in the background), so a copy on
  the other side shows even if you never looked at it.
- **Also in:** when its content is in another folder too, a section at the bottom of the
  preview lists each copy's folder and name (five at most, then how many more). Copies on
  an external drive are left out unless the file is on that drive too; its row in the
  list gets a `≡` while it is focused (only then: after a backup every file has one). `:collect_copies` makes the file and its copies the collection, to
  sort out which to keep.
- lazyfile knows the files you previewed, copied or moved: their sizes and hashes (xxh3)
  are kept in the state folder (`hashes.txt`), checked in the background (size first,
  then the first and last 64 KB, then everything), never over a network. Hard links and
  links are never copies. `duplicates = false` turns it off.
- `:find_duplicates` checks every file in the focused folder (or this one) in the
  background and shows the groups of copies as command output: each group's size, how
  many, and where they are.

## Reading a file

`→` (vim: `l`) on a file widens the preview: the list keeps only the names.

| Key | |
|---|---|
| `↑` `↓` (vim: `k` `j`) | the previous / next file, still reading, whatever kind it is |
| `Shift+↑` `Shift+↓` (vim: `K` `J`) `PgUp` `PgDn` `Home` `End` | move within the file: scroll (PDF: pages; video: positions). On a picture or a video `PgUp` `PgDn` go a page of files back or on; on a picture `Home` `End` go to the first and last file |
| `Space` `Insert` | select it (or not) and go on to the next file |
| `D` `Del` (`Shift+Del`) | to the trash (for good, asked first), and on with the next file |
| `M` `C` (`F6` `F5`) | move, copy: pick where in the jump list (or type a bookmark's number), then on with the next file; with two panels straight to the other one. `C` with nothing selected asks for a new name beside it first (`Tab`: elsewhere) |
| `R` (`F2`) | rename it: the name is typed in its row, the picture stays; several selected: the rename dialog, then back to reading |
| `N` (`F7`) | a new folder with what is selected moved into it (nothing selected: an empty one); the name is typed over the list, the picture stays |
| `U` `Y` (`Ctrl+Z` `Ctrl+Y`) | undo, redo |
| `ctrl-d` `ctrl-u` | half a page (vim), as `PgDn` `PgUp` |
| `Alt+Z` (vim: `w`) | wrap long lines or not |
| `F` (vim: `f`) | the whole width for the file, without the list; again: beside it. From the list: reads the file so at once |
| `/` | find in the text as you type, from the top line shown; `↓` `↑` next / previous, `Enter` done, then `n` `N` (`F3` `Shift+F3`) step, `Esc` closes; each match is a tick in the scrollbar |
| `→` | edit it (quick edit); into a [table](#tables) |
| `Ctrl+G` `Ctrl+C` `P` `O` `E` | drag it, onto the clipboard, its path, its app, the editor: still reading |
| `Enter` | open it with its app, still reading (a folder or an archive: into it) |
| `←` `Esc` | back to the list |

As in the list, what is selected goes, if anything is; else the file you see. Any other key
leaves reading and does what it does in the list.

### The picture strip

While you read a picture, a video or a PDF, the files around it show as thumbnails in a
column of square cells left of the preview, in the list's order, the current one
highlighted in the middle. Files without a picture are a card with their name; a yellow bar
marks what is selected. `↑` `↓` slide the strip. Hold the key and only the strip runs
along; the large picture follows when you stop.

- It needs a terminal where lazyfile places pictures itself: Konsole, Ghostty, or another with
  kitty graphics and `image_protocol = "kitty-direct"` (not tried yet). It shows from 100
  columns on, in a folder's list, not in a search or an archive.
- Thumbnails are read in the background, the nearest first: 10 files back and 20 ahead (on
  a phone or a network drive only the next few). They are kept in
  `~/.cache/lazyfile/thumbs`, 200 MB at most, the oldest go first. Nothing is kept of files
  on sticks, phones and network drives. The folder can be deleted at any time.
- `picture_strip = false` turns it off. With `transitions = false` it shows without moving.

### The film strip

A row of thumbnails right below a video shows what happens in it, and that it is a
video: 8 to 20 positions from start to end, as many as fit; under 3 seconds the first
and the last frame. The current one is highlighted, its time above it; the time of each is faint below. `Shift+↑`
`Shift+↓` go from thumbnail to thumbnail, the wheel in finer steps, `Home` `End` to the
ends. It shows in the search, too.

Beside the list (not read wide) there are eight smaller ones, only to look at.

A PDF of several pages has its pages there, with their numbers: those around the current one,
which slide by as you turn pages.

- Terminals as for the picture strip; in the others, a seek bar among the facts says where
  you are.
- The thumbnails are made once you rest on a file for a moment, after the large picture
  (on sticks, phones and network drives one at a time), and are kept in memory only.
- `film_strip = false` turns it off: the seek bar is back.

## Quick edit

`→` while reading edits small text files in place (up to 1 MB, UTF-8). `E` opens your
own editor instead; `editor = "external"` makes `→` do that too.

| Key | |
|---|---|
| `Ctrl+S` | save, keep editing |
| `Esc` | done; with unsaved changes: `y` save, `n` discard |
| `Ctrl+Z` `Ctrl+Y` | undo, redo |
| `Ctrl+C` `Ctrl+X` `Ctrl+V` | copy, cut, paste (nothing selected: the line) |
| `Shift+↑↓`, `Alt+Shift+←→`, `Ctrl+L`, `Ctrl+A` | select: lines, characters, the line, everything |
| `Ctrl+←` `Ctrl+→`, `Ctrl+Home` `Ctrl+End` | by word, to start or end |
| `Alt+↑` `Alt+↓` | move the line or selection |
| `Tab` `Shift+Tab` | indent, outdent |
| `Ctrl+F`, `F3` | find as you type, next |
| mouse | click, drag to select, double-click a word, wheel |

A bar beside the line numbers marks changed (peach), added (green) and removed (red)
lines: bright until they are saved, muted for what you saved since you opened the file.
`↓` on the last line goes to its end, to go on writing there.

Opened again, a file has its cursor where you left it, until you quit lazyfile. If you
scrolled the preview somewhere else first, editing starts there.

Saving is safe: it refuses if the file changed on disk since, keeps line endings and a
BOM as they were, writes a new file and renames it over, and keeps the old content so
`u` undoes the save.

## Previewers of your own

Programs named in the config preview what lazyfile doesn't know. They run before the
built-in previews (the built-in DICOM one too); if one fails or isn't installed, the
built-in preview shows, with a line saying why.

```toml
[[previewers]]
name = "RAW"                            # shown in the facts: "via RAW"
match = ["*.cr3", "*.nef", "*.arw"]     # names, or bytes at an offset
command = ["exiftool", "-b", "-PreviewImage", "{path}"]
output = "image-stdout"                 # picture bytes on stdout

[[previewers]]
name = "3D"
match = ["*.stl", "*.obj", "*.glb"]
command = ["f3d", "--output", "{out}.png", "{path}"]
output = "image"                        # a picture written at {out}

[[previewers]]
name = "media info"
match = ["*.mkv"]
command = ["mediainfo", "{path}"]
output = "text"                         # text on stdout
```

- Placeholders: `{path}`, `{out}`, `{width}` `{height}` (pixels), `{page}`.
- Bytes: `magic:TEXT@OFFSET` or `magic:hex:89504e47@0`.
- No shell runs the command, so a file name is always one argument. A program gets 10
  seconds; its output is kept, so going back doesn't run it again.
- Mistakes in an entry are reported at start.
