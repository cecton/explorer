---
title: Selection and contrast
summary: The single app-wide text selection, the drag modifiers, how a copy reaches the clipboard, and why a repainted foreground may have to give way.
refs: src/tui/selection.rs, TextSelection, SelPoint, DocPart, TodoPart, DragModifier, src/tui/widgets/contrast.rs, ensure_readable_fg, src/util/clipboard.rs, src/tui/panes/markdown_view.rs
---

There is one text selection in the application, in `src/tui/selection.rs`, shared by the file preview, the terminal, the Discussion, the todo window, rendered markdown and the body of a commit in the git log. A point is spelled per kind of window — a line and byte offset in a source preview, a viewport row and column in a terminal, a `DocPart` and offset in a Discussion, a `TodoPart` and offset in a todo, a bare source offset (`SelPoint::Markdown`) in a report or a rendered markdown file — so copy and highlight code handle one type.

The commit body's drag keeps its own points rather than a `SelPoint`: its range is copied at the moment of the release.

**Every copy goes through `crate::util::clipboard::copy`.** On X11 the provider forks a process that outlives the copy; a fork inside a test binary holds the runner's output pipe open, so `cargo test` waits on a run that already ended. Under `cfg(test)` the helper records the text and `last` reads it back.

A drag modifier is exactly one of `Shift` (add a highlight) or `Ctrl` (remove one), never `Alt`.

`src/tui/widgets/contrast.rs` exists because text repainted over a marker or symbol color was picked against the pane background, so the foreground has to give way when the new background is close in brightness. It leaves palette and default colors alone, and only swaps to near-black or near-white.

A Discussion's highlights are keyed by node and a todo's by item, both in `AppState` and saved in the session (see `tui/session`). A file's are in `PreviewState`. No window keeps its own copy of the selection.
