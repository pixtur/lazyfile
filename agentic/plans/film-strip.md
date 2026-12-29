# Plan: the film strip (what is inside a video or a PDF, as thumbnails below it)

Goal: see at a glance that the preview is a video, and what happens in it, without seeking;
the same for a document's pages. Decided with the user on 2026-12-29. The picture strip
([preview-strip.md](preview-strip.md)) shows the files *around*, this row what is *in* one.

## Decisions

| Topic | Decision | Why |
|---|---|---|
| Where | One row at the bottom of the wide preview, also in the search | Clips are sorted there. The narrow preview has no height to spare |
| Which terminals | Those where lazyfile places pictures itself (Konsole); others keep the seek bar in the facts | As the picture strip |
| Videos | 8 to 20 positions over the whole length, as many as fit; under 3 s the first and the last frame | User. Two frames say whether anything moves |
| PDFs | The pages around the current one, sliding; all of them when they fit; one page: no row | 300 pages don't fit |
| Look | Videos have perforations, drawn as text, there before any thumbnail; pages have numbers instead | The first thumbnail alone looks like the picture above it |
| Time | Above the current thumbnail, instead of the seek bar in the facts | |
| Keys | `Shift+↑↓` `PgUp` `PgDn` go by thumbnail; the wheel keeps the 50 fine steps | Else several presses until the highlight moves |
| When | Asked for once the large picture is there and you rest on the file (0.15 s) | Stepping through files stays as fast as before |
| Slow drives | One thumbnail at a time | |
| Kept | In memory only | Made quickly, and many per file |

## Stages

- [x] 1. The row with videos (`film.rs`: where things are; `ui/film_view.rs`: drawing;
      `Thumbs` makes parts of a file too).
- [x] 2. PDFs, sliding.

## Open

- A click on a thumbnail goes there.
- DICOM frames in the row.
