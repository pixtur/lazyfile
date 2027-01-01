# Plan: the film strip (what is inside a video or a PDF, as thumbnails below it)

Goal: see at a glance that the preview is a video, and what happens in it, without seeking;
the same for a document's pages. Decided with the user on 2026-12-29. The picture strip
([preview-strip.md](preview-strip.md)) shows the files *around*, this row what is *in* one.

## Decisions

| Topic | Decision | Why |
|---|---|---|
| Where | One row right below the picture, no space between; also in the search | User, 2026-12-29, after trying it (at first: at the bottom) |
| Beside the list | Eight smaller ones, no time, no keys; the highlight only once the wheel went somewhere | User, 2026-12-29 |
| Which terminals | Those where lazyfile places pictures itself (Konsole, Ghostty); others keep the seek bar in the facts | As the picture strip |
| Videos | 8 to 20 positions over the whole length, as many as fit; under 3 s the first and the last frame | User. Two frames say whether anything moves |
| PDFs | The pages around the current one, sliding; all of them when they fit; one page: no row | 300 pages don't fit |
| Look | Plain cells; pages have their numbers above. No line between facts and picture | User, 2026-12-29: the perforations and the line were too much |
| Time | Above the current thumbnail, instead of the seek bar in the facts; of each below, very faint (tenths where seconds would repeat) | User, 2026-12-29 |
| Keys | `Shift+↑↓` `PgUp` `PgDn` go by thumbnail; the wheel keeps the 50 fine steps | Else several presses until the highlight moves |
| When | Asked for once the large picture is there and you rest on the file (0.15 s) | Stepping through files stays as fast as before |
| Slow drives | One thumbnail at a time | |
| Kept | In memory only, the last 64 also larger, for the strip in its other width | Made quickly, and many per file |

## Stages

- [x] 1. The row with videos (`film.rs`: where things are; `ui/film_view.rs`: drawing;
      `Thumbs` makes parts of a file too).
- [x] 2. PDFs, sliding.

## Open

- A click on a thumbnail goes there.
- DICOM frames in the row.
