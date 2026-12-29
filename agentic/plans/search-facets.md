# Plan: search filters to tick

**Goal:** find files by what they are ("short, small, low-resolution videos"), inside `Ctrl+F`.

## Decisions
- A third part of the search, not a mode of its own: hits, selection and commands stay as they are.
- `Tab` goes name → containing → filters. `:search_filters` opens it from the list (`:filter` is the quick filter).
- No `Ctrl+Shift+F`: Konsole uses it for its own Find by default.
- Ticks in one group are OR, groups are AND.
- Each row shows its count; a group counts as if its own ticks weren't set.
- Fixed buckets for size, duration and resolution; dates adapt (years, then months in one year).
- Files without a value get an "unknown" row, so nothing disappears silently.
- In the filters: `↑↓` move, `Space` ticks, `Backspace` clears all, `Esc` goes back to the name.
- A click on a row still ticks it.

## Stage 1: what is known without opening files
- [x] Several ticks per group: extension, size, modified date
- [x] Keyboard focus in the sidebar, checkboxes, counts
- [x] `:search_filters`, footer hints, docs, changelog, tests
- [x] Date rows with four thin bars (quarters, weeks), like the sizes
- [x] A calendar bar in a folder's preview: years, months or days; a click searches those files

## Stage 2: photos and videos
- [x] Background scan, only of photos and videos, only once the filters are opened
- [x] Duration, resolution, aspect, orientation; MP4/MOV read directly, `ffprobe` for the rest
- [x] Cache by path, size and date; counts fill in, progress is shown

## Stage 3: the rest
- [ ] Camera, lens, ISO, place, date taken
- [ ] Typed ranges (`<5M`, `2024-06..2024-08`)
- [ ] Last filters with `↑`, named presets

## Open
- Codec, frame rate, audio: left out until missed.

## Notes from building stage 1

- `search::Filters` holds the ticks, `search::facet` narrows and counts; a new group is a
  set there, a `Facet`, its rows in `Search::filter_rows` and lines in `ui/stats.rs`.
- A year or some of its months, never both: a year ticked with one of its months as OR
  would make the month do nothing.
- The listing reads the dates with the sizes (one stat); a drive's index has them
  too.
- The calendar bar was in the search first: it said the same as the date rows below it. So
  the rows got its resolution, and it went to the folder preview (`sizes::Stats::days`),
  where nothing showed dates. Its scale isn't bent for outliers: one photo dated 1980
  stretches it.
- Commands for files are off in the filters: the hit they'd act on isn't where the keys are.

## Notes from building stage 2

- `media::read` takes length and size from the headers; `image` would read a whole JPEG for
  its size, so there is a small reader of its own. HEIC: the largest `ispe` is the picture
  (the others are tiles, a thumbnail, the depth), `irot` turns it.
- `media::Reader`: four workers, the name query's hits only; a changed query replaces what
  waits. Answers come in batches, the hits are counted again at most four times a second (less
  often when that takes long).
- Only what the ticked extensions, sizes and dates leave is read (no photos while a length is
  ticked). The rows of what is left out then count an upper limit, shown as `≤12`: 0 would be
  wrong and hide the row, and reading everything for those counts is what this avoids.
- What isn't read yet doesn't pass a ticked group and isn't counted; *unknown* is only what
  couldn't be read. It isn't cached, so installing ffprobe helps at once.
- A group's counts: a file counts where no other group leaves it out (`facet`).
