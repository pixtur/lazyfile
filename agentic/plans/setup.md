# Plan: `:setup` (programs and the icon font)

Written 2027-01-01. Stage 1 built.

## Goal

A new user gets video and PDF previews and the icons without reading the README: `:setup`
shows what is missing, installs it with the system's package manager, and says where the
terminal has its font setting.

## Decisions

- **Show, then ask.** The exact command is on screen before Enter runs it. Only missing
  parts are in it. lazyfile never installs a package manager.
- **In the terminal itself**, not in the output panel: password prompts and progress work.
  It waits for Enter at the end, so errors can be read; then lazyfile looks again.
- **The system's own packages.** Arch: `pacman` has all three, so no AUR helper. Never
  `-Sy` (a partial upgrade): an outdated package list fails, and pacman says so.
- **The font setting is explained, not changed.** Each terminal keeps it elsewhere, and it
  is the user's. Then the icons question (`:icons`) tells whether it worked: lazyfile can't.
- **A font is found by its file name** ("Nerd Font"), any one counts. That it's installed
  doesn't say the terminal uses it.
- **Over SSH** the font belongs on the computer in front of you: not installed, but said.

## Stages

- [x] 1. macOS (Homebrew) and Arch (pacman); links elsewhere. Reached from `:setup`, the
      icons question and the previews that lack a program.
- [ ] 2. Windows (winget; is there a Nerd Font in it?).
- [ ] 3. Debian/Ubuntu (apt), Fedora (dnf): the programs; the font by link.

## Open questions

- kitty, WezTerm and ghostty may bring the icons themselves: then the font step is only a
  matter of taste. Check, and say so.
