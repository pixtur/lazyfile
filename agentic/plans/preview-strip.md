# Plan: the picture strip (going through pictures in the wide preview)

Goal: sorting pictures and clips should feel like Cover Flow without the 3D: wide preview,
a column of thumbnails on the right edge, the current one enlarged in its center, short
transitions. Decided with the user on 2026-12-24.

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
| Where | The strip on the right edge, the names stay on the left; on a narrow terminal the strip goes first | Left is "where" |
| Encoding | JPEG for opaque pictures whose PNG is over 256 KB, only in Konsole | Flat pictures and text are small as PNG, and stay exact |
| Focus transition | The thumbnail grows out of the strip into the preview at once; the sharp picture fades in over it | Hides the decoding |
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
- [x] 4. Transitions, with the setting that turns the others off. The thumbnail grows into
      the preview and is replaced by the sharp picture there, without a cross-fade (it would
      mean sending the large picture several times). Off-screen: 60 fps for a step, 40 to 60
      with the key held.
- [ ] 4b. The strip in searches and collections shown as one.
- [ ] 5. Selecting, trashing and moving while reading: the preview stays, the next picture
      slides in.
- [ ] Later: the focused clip plays, silently ([video-playback.md](video-playback.md)).

## Open questions

- Does growing in steps of whole cells look smooth enough within 150–200 ms? If not:
  thumbnails with a transparent margin, and the source rect (`x y w h`) for sizes between.
- Terminals with kitty's placeholders (kitty, Ghostty): the strip through direct placement
  too? Sixel, iTerm2 and half blocks: a strip that stands still, or none.
