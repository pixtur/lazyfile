# Plan: the picture strip (going through pictures in the wide preview)

Goal: sorting pictures and clips should feel like Cover Flow without the 3D: wide preview,
a column of thumbnails beside it, sliding, the current one highlighted in the middle.
Decided with the user on 2026-12-24, reworked after trying it on 2026-12-29.

## What the terminal can do

Measured on 2026-12-22 in an off-screen Konsole 26.12 with synthetic pictures. What it
looks like on a real screen is still to be judged.

| | |
|---|---|
| Sending 1000×667 | PNG 50 ms, JPEG 6 ms, or 11 ms at the quality used (Konsole takes JPEG as `f=100`; not in the protocol) |
| Sending 480×320 | PNG 12 ms, JPEG 1.5 ms |
| Pictures it already holds | placing 40 anew each frame: 59 fps, half a core |
| A sliding column of 9 | 60 fps, 12 % of a core |
| Position | to the pixel (`X=`, `Y=`) |
| Size | whole cells only (`c=`, `r=`) |
| Transparency, stacking (`z=`) | work |
| Files, shared memory (`t=f/t/s`) | refused |
| Animation (`a=f`) | no answer |

A new 24 MP JPEG takes about 230 ms: decode 77, shrink 84, fit 16, PNG 3, send 50.

## Decisions

| Topic | Decision | Why |
|---|---|---|
| Keys | `↑↓` change the file, `Shift+↑↓` move within it (scroll, pages, seek), for every kind of file; `:compare` likewise | One rule. With exceptions by kind, `↓` through a mixed folder gets stuck at a PDF or a text |
| Where | The strip left of the preview, beside the names (at first: the right edge) | User, 2026-12-29. Left is "where" |
| Cells | Squares of one size, about 60 % of what the enlarged one was, 5 px apart; the current one's background highlighted, fixed in the middle | User, 2026-12-29. Pictures are made at their exact size and placed without `c=` `r=`: scaling to whole text cells would distort them at this size |
| `Space` | Selects and goes on, still reading, for every kind of file (it scrolled a page before) | User, 2026-12-29. As in the list; `PgDn` scrolls |
| Encoding | JPEG for opaque pictures whose PNG is over 256 KB, only in Konsole | Flat pictures and text are small as PNG, and stay exact |
| Focus transition | None: the large picture is replaced at once. (Built first as the thumbnail growing out of the strip, dropped after trying it, 2026-12-29) | Only the strip's scrolling is worth moving |
| Holding `↓` | Only the strip slides; the large picture follows when the keys rest | Transitions must not queue up |
| Reading transition | An empty placeholder, the thumbnail fading in once read | |
| Fading | Tiles in the background's color, half transparent in a few steps, placed over the thumbnail | Sent once; no picture is sent again for a fade |
| When | Only while the focused file has a picture (picture, video, PDF) | A text keeps the whole width; a rule that can be seen |
| Privacy | Thumbnails on disk only for files on the computer's own disks, folder readable by the user alone | What is on a stick leaves nothing behind |
| Thumbnails | 10 before, 20 after, nearest first, in a pool of their own, kept on disk | The preview worker makes one thing at a time |

## Stages

- [x] 1. JPEG for photos in Konsole (`preview::encode`).
- [x] 2. The keys.
- [x] 3. Thumbnail workers and their cache (`thumbs.rs`); the strip (`strip.rs`: where
      things are, `ui/strip_view.rs`: drawing). `kitty.rs` holds many pictures and places
      them by id (`Pictures`).
- [x] 4. Transitions, with the setting that turns the others off. The strip slides,
      thumbnails fade in once read. Off-screen: 60 fps for a step, 40 to 60
      with the key held.
- [ ] 4b. The strip in searches and collections shown as one.
- [x] 5. Selecting, trashing and moving while reading: the preview stays, the next picture
      slides in (`App::sorts`, `App::go_on_reading`). While the place to move to is picked the
      list shows it, so the wide preview gives way for that moment (as `M` in the list).
- [ ] Later: the focused clip plays, silently ([video-playback.md](video-playback.md)).

## Open questions

- Terminals with kitty's placeholders (kitty, Ghostty): the strip through direct placement
  too? Sixel, iTerm2 and half blocks: a strip that stands still, or none.
