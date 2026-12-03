---
title: Selection and contrast
summary: The single app-wide text selection, the drag modifiers, how a copy reaches the clipboard, and why a repainted foreground may have to give way.
refs: src/tui/selection.rs, TextSelection, SelPoint, DocPart, TodoPart, DragModifier, src/tui/widgets/contrast.rs, ensure_readable_fg, src/util/clipboard.rs
---

There is one text selection in the application, in `src/tui/selection.rs`, shared by the file preview, the terminal, the Discussion, the todo window and the body of a commit in the git log. A point is spelled per kind of window — a line and a byte offset in a preview, a viewport row and column in a terminal, a `DocPart` and an offset in a Discussion, a `TodoPart` and an offset in a todo — so the copy and the highlight code handle one type instead of several.

The commit body's drag is the one place that keeps its own points rather than a `SelPoint`: its range is copied straight out of the body at the moment of the release, and the only question asked of the state is whether the selection is still on the commit the drag began in.

**Every copy, from a selection or a click, goes through `crate::util::clipboard::copy`.** On X11 the clipboard provider forks a process that outlives the copy; a fork inside a test binary inherits the runner's output pipe and holds it open, so `cargo test` waits on a run that already ended with no CPU in use, which reads as a slow test. Under `cfg(test)` the helper records the text and `last` reads it back.

A drag modifier is a separate thing: exactly one of `Shift` (add a highlight) or `Ctrl` (remove one), never `Alt`.

`src/tui/widgets/contrast.rs` exists for the same reason a selection needs care: text repainted over a marker color or a symbol color was picked against the pane background, so the foreground has to give way when the new background is close in brightness. It leaves the foreground alone when either side is a palette color or the default, since the terminal decides those, and it only ever swaps to near-black or near-white rather than inventing a tint.

A Discussion's highlights are keyed by node and a todo's by item, both in `AppState` and both saved in the session (see `tui/session`). Neither window keeps its own copy of the selection.
