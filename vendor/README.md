# Patched libraries

## crossterm 0.29.0

[crossterm](https://github.com/crossterm-rs/crossterm) (MIT) as published on crates.io, without
its examples and dev-dependencies, and with these changes, in `crossterm-cut-off-input.patch`:

- An escape sequence that was cut off ends when something comes that can't belong to it.
  Before, a mouse report without its end took in every key and focus event up to the next
  `m`.
- While a sequence is unfinished, `poll` keeps its timeout. Before, it went on in a blocking
  read: the app stood still, drawing nothing, until more input came.
- A bracketed paste whose end doesn't come is over after a second without input.

`Cargo.toml` uses it through `[patch.crates-io]`. `tests/cut_input.rs` checks it. Once a
released crossterm has the fix, remove this folder and the patch entry.
