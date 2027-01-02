# Plan: CSV as a table, JSON as a tree

Written 2027-01-01. Stages 1 to 3 built.

## Goal

Look into a `.csv` or `.json` in the preview without opening another program: see its columns
and its shape, find a row or a key, copy a value.

## Decisions

- **A viewer**, but for single cells: no formulas, no jq language, no adding of rows or columns.
- **`Enter` edits a cell** (user, 2027-01-02: feature creep, but contained). The text is spliced into the file
  as it is, read again to check that nothing else changed, and written as by quick edit (journal, undo, the same
  size limit, as each save keeps the old file). JSON keeps the type of a value. Showing it in the tree
  moved to `T`, where tables stay tables (user, 2027-01-02: landing in lists rolled out was confusing).
- **Up to 50 MB** (user, 2027-01-01: bigger ones are super rare). A file is read whole into
  memory, in the preview worker. So row counts, column types, sorting and filtering always
  cover the whole file, and nothing has to be read piece by piece. A setting,
  `table_max_bytes`, as `preview_max_bytes` (256 KB) is far below it.
- **Bigger files show as text, as now**, and the facts say why: `Table: over 50 MB, shown as
  text`.
- **Only the shown rows are laid out.** Column widths come from a sample of the rows.
- **Big files are read only once they are under the cursor**: prepared ahead are those up to 2 MB.
  On slow drives tables go up to 4 MB, as a file being read holds up the previews after it there.
- **The text stays as it is in memory**, with 8 bytes per row; cells are split when drawn. The
  preview cache keeps 64 MB of tables.
- **Broken files show as text** with the line of the error; a CSV row with too few or too many
  cells is shown and counted.
- **One table for both**: a JSON list of similar objects uses the CSV one.
- **A click on a header sorts.** Copying a column has its own key: a click must not replace the
  clipboard by accident.

- **The way in**: the first `→` reads the file, as any; the second goes into the table or tree
  instead of quick edit, which is on `F4` there. `E` opens the editor as always.
- **Leaving keeps the view**: sorting, filter and widths are there when the same file is gone into
  again. Outside, the preview always shows the file as it is.

- **Rounded for the eye only** (user, 2027-01-01): about five digits, by the size of nine in ten
  numbers of the column, never below two decimals (money). The cell line, copying, sorting and a
  column made wide have the number as written. A tiny one shows as `1.2e-7`, never as 0.
- **Below the names stands a measure, not "number"** (user, 2027-01-01): `Ø` (`μ` wasn't understood), `Σ` or the range, of
  the rows shown. One that doesn't fit is shortened (`6.18M`) or left out, never cut.
- **`V`: raw or rendered**, one switch for all files that have both (CSV, Markdown, HTML); it stays
  until switched back, and the facts say so.

- **Selected rows stay in sight** (user, 2027-01-01): where they are while in view, else at the edge
  they left by, those filtered out on top; at most half the room. The selection comes
  first as everywhere: sums and copying are of it. `Space` selects as in the list, also while
  filtering (pick one, filter for the next), so words are joined with `&`.

- **The names of the columns are a row, too** (user, 2027-01-02): `↑` from the first one. What is done there is
  done with columns: `Space` selects, `C` copies the selected as CSV, `Ctrl+←` closes at once.
  Closed ones stay as a `›`, can be selected, and the frame has the name. The `‹` stands in the gap after
  a name, so it takes no width. A click on a name still sorts.

## Stages

- [x] 1. CSV and TSV as a table: separator found (`,` `;` tab), quoted cells, header kept in
      view, long cells cut with `…`, numbers to the right. Facts: rows × columns, separator,
      type and empty cells per column.
- [x] 2. Going into the table: a cell cursor, the whole cell in a line below, `Shift+←` `→`
      collapse and expand a column, typing filters rows, sorting, copying a cell or a column.
- JSON in practice (user, 2027-01-01): mostly deep structures that become arrays of data, tables,
  further down. So the tree comes first, and `→` on a list of similar objects (or an object of
  them, keyed by id) opens it as a table, `Esc` goes back to the tree.
- [x] 3. JSON as a tree: `→` `←` expand and collapse, typing filters keys and values, copying
      the path of an entry as jq writes it (`.items[3].name`). Lists of similar objects as a table.
      Also `.jsonl`.

## Later

- A tiny histogram of the cursor's number column, in the blank line above the names (user,
  2027-01-01: an idea, maybe too noisy).
- Row numbers, shaded, left of the table where there is room (full width) (user, 2027-01-01).

## Measured (2027-01-01)

54 MB of JSON with 5.2 million values: read in 60 ms, 133 MB in memory (the text and 16 bytes per
value), searched in 80 ms, its list of 520,000 objects made a table in 0.4 s. Over 10 million values
a file shows as text.

## JSON

- **The text stays**, with the place of each value noted; nothing is parsed into objects.
- **A table made of JSON is the CSV table**: its rows are written as such, so all keys work.
- **What is a table**: two objects or more that fill at least half of their common columns; by id,
  three that fill 60 %; lists of the same length with plain values. `→` opens it in the
  tree as anything else.
- **Tables stand in the tree with 10 rows** (user, 2027-01-01), without averages, on a darker ground;
  `→` jumping into one was jarring. `Enter` goes into it. A table in a cell shows in the lower part;
  the view with the cursor is always on top.
- **`→` opens rows in place** (user, 2027-01-01), a brighter ground for each table in a
  table, its cell on it as a tab; corners are rounded where the terminal has the signs for it. A row with
  one table in it shows that at once, one with several a line for each.
- **One ground for a whole group** (user, 2027-01-02): names, rows and tab alike; brighter names
  were tried. From the outermost to the innermost table it is always the same difference, in even
  steps, so a table gets other grounds as more opens in it. Texts are muted in the outermost only.
- **Searching in the tree** (user, 2027-01-02): `↑` `↓` from match to match, `Enter` ends the search
  there, in the middle of the screen, without going into the table. Tables stay tables then.
- **Scrolling, opening and closing in the tree move** (user, 2027-01-02), as long as going
  into a folder (`transition_ms`; half as long again was too slow). The next key ends an opening at once.
  `Alt+←` `→`: a history of places (`places.rs`), whole copies of the table or tree with what it was
  opened from; cheap, as rows and values are shared. Renewed for an edited file when gone to.
  A file that is a list with tables in its rows stands in the tree (`Json::nests`), not as a table with
  the one under the cursor below. Not built: telling rows that can't be compared by their keys
  (user, 2027-01-02: hesitant; the nested view solves it without guessing).
  Columns of a table glide to their new width in the same time.
- **The vim keys of a tree are those of `jless`** (a tester, 2027-01-02), so `c` `C` close and copying the
  path is on `y`. Only `Enter` on a table differs: it goes into it, `Space` opens and closes.
  The commander scheme has the same where letters go into the search (user, 2027-01-02): `Shift` with
  `↑` `↓` `Home` `End` stays on the level, `L` turns all of it, `F3` as when finding in a text.
- **Only `Esc` leaves a table** (user, 2027-01-01): `←` in the first column did too for a while.
- **The frame says what the file is** (user, 2027-01-01), as the list's does: name and way in the top
  rule, counts and filter in the bottom one. The lines go to the data.
- **Values right behind their keys** (user, 2027-01-01), at 70 % of their color, without colon and
  quotes: the color tells a text from a number. One column for all of them was tried: too far away from short keys.
- **The bar counts values**, not bytes, as a share of the whole file (user, 2027-01-01: "find the
  data"), at 30 % of its color. Of what is behind a line and not
  shown by others, so open entries have none and rows of a table their own; by the square root, or
  nearly all would be hairlines.
