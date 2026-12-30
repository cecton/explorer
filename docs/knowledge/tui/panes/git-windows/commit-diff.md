---
title: The commit diff window: stat block, files and folds
summary: How the commit diff window cuts a diff into files, shows a git diff --stat block, folds files, and scrolls a list of visible rows rather than diff lines.
refs: src/tui/panes/commit_diff_pane.rs, src/tui/panes/diff_view.rs, DiffRow, diff_rows, diff_extent, DiffView, StatLayout, DiffViewState, folded_by_default, diff_matches, fold_target, folds_apply
---

Files, their lines and counts come from the loader: `core/git/diff-loading`.

**The window and the view.** `commit_diff_pane.rs` is the window: its keys, its search, and the folds it keeps per commit in `AppState`. `diff_view.rs` is the view of a diff, knowing nothing of the app's state: the row list, the fold set (`DiffViewState`), the stat block and `paint_diff`. A diff shown elsewhere can go through the same view.

**A list of rows, not diff lines.** `diff_rows` builds `DiffRow`s: `Stat(file)` per file, `Total`, `Blank`, then per file a `Header` and, unless folded, its `Line`s. Scroll, page size, extent and search jumps index that list. `diff_matches` skips `FileHeader` lines, never painted as themselves. `diff_extent` lets every header reach the top, even in a diff that fits the pane. The bar shows the content alone, not that room.

**Folds in `AppState::diff_views`**, apart from `diff_searches` because Esc drops a search whole. `DiffViewState` holds the folded set and the rows, rebuilt only by `set_folded`. Seeded on first view from `folded_by_default` (any `Cargo.lock`, `docs/knowledge/`, deleted files; binary files stay open). Dropped with the window and on prune, not saved in the session. A fold change keeps the top row (or its file's header) and sets the extent at once. `reveal` unfolds a file and scrolls a row to the top, for stat-row clicks, Enter and search jumps.

**Keys.** Up/Down step between stat rows and headers; Down past the last header scrolls a row; Shift+Up/Down scroll a row. A stat row on top is highlighted: Enter on it, or a click on any stat row, opens its file and jumps to it. Left folds, Right opens, Space toggles `fold_target`: the stat row's file on top, else the last header at or above it, painted full width on `ui.selection`; the total and blank rows have none, and the status bar (`folds_apply`) and the title follow. The title names it once a frame has seeded `diff_views`. `n`/`N` open a folded file holding the match, and go on from the current match only while it is among the rows the last frame showed, else from the view.
