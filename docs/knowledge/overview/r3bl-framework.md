---
title: The TUI framework dependency
summary: The r3bl TUI framework: a git dependency on a fork, and the rules for touching it.
refs: Cargo.toml, src/tui/app/mod.rs, src/lsp/worker.rs, src/loader/watcher.rs
---

The TUI framework is r3bl's `tui` crate, a git dependency on the `main` branch of the `cecton/r3bl-open-core` fork, locked in `Cargo.lock`. Everything Explorer draws or routes goes through it: `TerminalWindow` runs the event loop, `App` is the trait `AppMain` implements, `RRT` drives the worker threads (the LSP worker and the file watcher), and `OfsBufVT100` is the terminal emulator.

Work on it only when asked, through a `[patch]` pointing at a clone outside this repository that is never committed. `use r3bl_tui::*;` is the one wildcard import allowed at module level, and it brings Fx-hashed `HashMap`/`HashSet`, so std's must be imported explicitly where they are wanted.
