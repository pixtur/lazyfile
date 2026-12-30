# Never wait on the disk: folders show at once, deleting runs in the background

**Goal:** entering or reloading a folder never stalls the keys or leaves an unexplained empty list, even on a slow exFAT drive.

## What the code does today
- The main list already reads in a worker, but shows nothing until the whole folder is read, sizes and dates included.
- The second panel reads on the UI thread, also after every file operation. This is a real freeze.
- `load_dir` and `reload` also ask the disk directly whether a folder exists.
- A folder you leave is still read to the end, slowing down the next one.
- The drive index already stores each file's name, size and date.
- `:delete` already runs in a worker, but its rows stay until the end (only a search hides them at once), and it reports no progress. Ctrl-C can't stop it inside a folder.
- Creating or deleting one empty file stalls 1–3 s, only with two panels. After each operation the second panel is read in full on the UI thread, whether or not it changed, and again about 0.15 s later when the folder watcher reports the same change.
- For the trash, the UI thread also runs the check for files inside each folder, before the question.

## Stage 1: background reading (first)
- [x] First commit, on its own: the second panel is read in a worker and keeps its old list meanwhile. It is read again only if the operation touched its folder, and once instead of twice.
- [x] The list's reader sends items in batches, complete with size and date (names first would show rows without them; it can come with stage 3). The other list shows when it's read whole.
- [x] Leaving a folder cancels its read; late batches are dropped.
- [x] Rows appear as they arrive, and the cursor stays on its item. The frame says `reading… 812`.
- [x] A reload keeps the old list until the new one is complete, so nothing flickers or flashes as new.
- [x] Restoring the cursor, edit-after-create and the slide transition wait for their item or the end.
- [x] Size scan and empty-folder checks pause while a folder on that drive is read.
- [ ] Existence checks move into the reader (done for the other list; the main one still asks `is_dir`).

## Stage 2: delete and trash without waiting
- [x] After the yes, the rows leave both panels and the selection at once. The cursor moves to the next row.
- [x] A reload during the job keeps them hidden. If one fails or is stopped, whatever is still on disk shows again, with the error.
- [x] The status bar shows `Delete 3 items`, a bar and the current file. The total comes from known folder sizes or the drive index; without one it counts up: `1,204 deleted`. No counting pass first, as that is slow on this drive.
- [x] Deleting goes file by file, so Ctrl-C stops it inside a folder too. The message says how many are already gone for good.
- [x] The trash moves a folder as one item, so its progress counts the selected items.
- [x] The check for files inside folders leaves the UI thread; the question appears at once.

## Stage 3: show the index version
- [x] If reading takes over 0.2 s, show the indexed rows dimmed: `from the index, checking… 812/1866`.
- [x] A row turns normal once its name is found. Size and date follow.
- [x] Rows not found disappear only after a complete read. The cursor moves to the next row.
- [x] If the folder can't be read, its rows go and the error shows: guesses must not look like its content.
- [ ] Look at it on a real slow drive.

## Stage 4: enter guessed folders
- [x] Enter opens the indexed contents. If the folder is gone: back to the parent, row removed, `"2009" is no longer there`.

## Stage 5: a trash that stays fast on exFAT (built)
- Measured: trashing one file took under 5 ms with a nearly empty trash; in one job it went from 20 ms to over 100 ms per file as the trash grew from some 1,000 to 5,000 items. Looking up a name there is still quick (0.5 ms), so it is adding entries that gets slow; not proven in isolation yet.
- Idea: on exFAT each job goes into folders of its own inside the trash, a few hundred files in each (one folder per job would only fill up again within a big job).
- The trash format (freedesktop) knows items, not jobs: such a folder is one item for other file managers. They show and restore it as one folder, not file by file. Undo in lazyfile puts each file back where it was.
- Decided: only on exFAT and FAT; that other file managers can't restore single files from it doesn't matter.
- [x] After the first 10 items of a batch, a job folder: 500 items in each folder inside, and a list of where each came from, written before the item moves.
- [x] Undo compares with the standard trash by time: the same path may be in both, and the later one is what was undone.
- [x] Measured on an exFAT image (fast disk, so the absolute times are small): standard trash 0.1 ms per item when empty, 0.6 ms with 3,000 items in it; job folder 0.1 ms with the same full trash. Again with `LAZYFILE_EXFAT=<mount point> cargo test --profile fast timed -- --ignored --nocapture`.
- [ ] Look at the speed on a real USB drive.

## File safety
- Every item is checked on disk before an operation is journaled (trashing skips those gone, the others do nothing at all).
- While rows are hidden but not gone yet, undo is refused: it would take back the operation before.
- Hiding a row is only display: the journal is still written before each delete, and links are removed, never followed.
- "Select all" covers the rows listed so far, and the question says the list is incomplete.

- Until the cursor is moved, a folder still being read has no focused item for commands: rows sort in around it, and one could hit another file.

## Checks
- Tests use a fake slow reader: cancel, reload, cursor, undo, both panels, missing folder, read error halfway, a delete that fails or is stopped halfway.
- Time to first rows and longest key delay on the USB drive, before and after, reading only.
- One commit per stage, with changelog and docs. On start, this plan also goes to `agentic/plans/`.

## Decided
- While reading, rows sort in as they arrive.

## Keeping the lists right
- An operation drops a reading under way: it may have begun before, and would show what was just deleted.
- Each change is stamped with its time; one from before the current reading began is already in it.
- A list isn't read again only while its folder is watched; an unwatched one is read after every operation.
- While a folder keeps changing, reading it takes a fifth of the time at most.
