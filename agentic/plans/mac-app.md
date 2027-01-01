# Plan: lazyfile.app for macOS

Written 2027-01-01. Stage 1 built; part of every release build since.

## Goal

Sharp previews, full colors and icons on a Mac without setting up a terminal first. The
Terminal app shows no pictures, had 256 colors before macOS 26, needs a font installed and
set, and takes some of the keys.

## Decisions

- **Pack a terminal, don't write one.** [Trolley](https://github.com/weedonandscott/trolley)
  (MIT) puts a terminal program and a window built on Ghostty's core into an app. Its Mac part
  is about 5 MB, it brings a font along, and it can sign and notarize.
- **Pinned and checked.** Trolley calls itself pre-alpha: one version, by checksum.
- **The app's own settings are in one script**, `start.sh`: it starts in the home folder
  (apps start inside themselves) and adds Homebrew to `PATH` (apps get a short one).
- **No terminal is installed for the user.** `:setup` in the Terminal app links to the list of
  terminals that show pictures.
- **The command-line version stays**, for those with a terminal they like.

## Stages

- [x] 1. Prototype, for Apple Silicon: the release workflow builds it beside the two
      command-line versions.
- [ ] 2. Tried on a Mac: pictures, videos, PDFs; icons without an installed font; Cmd and Option
      with the arrows, `§`, the mouse; startup time and size; external drives; ffmpeg and
      poppler from Homebrew; the trash and its undo.
- [x] 3. Decided: keep it.
- [ ] 4. Release: asking before it quits while it works; an icon; signing and notarizing
      (written, not run yet: it needs the secrets and a tag); a Homebrew cask.

## Open questions

- Cmd+Q and closing the window end lazyfile at once, also while it copies. Before a release:
  it has to ask, as `Shift+Q` does.
- More than one window; a folder dropped on the icon while it runs (Trolley refuses it).
- How long Trolley is maintained; the interface of Ghostty's core isn't stable yet.
