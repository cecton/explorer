---
title: Windows, the stack and the tiling
summary: The window stack, the scrolling view over it, and the invariant everything rests on: a pane slot is its index in the view.
refs: src/tui/pane_manager.rs, Window, PaneManager, PaneSize, MAX_PANES, relayout, slot_window, slot_box, focus_along, focused_slot, restore_view_start, push_window, remove_window, set_focus, column_grid, src/tui/app/render.rs, src/tui/app/input.rs
---

`src/tui/pane_manager.rs` keeps the windows in one stack and a `view_start`: the stack index of the window at the top of the leftmost visible column. The invariant: a pane slot is its index **in the view**, so slot `s` holds `window_stack[view_start + s]`. `slot_window` reads the stack (correct before any frame), `slot_box` reads the layout (only asked during a frame).

`relayout` is the only writer of the layout: once per event (`app/input.rs`) and once per frame (`app/render.rs`). It reveals the focused window first.

`focus_along` moves focus one window along the whole stack and calls `reveal` to scroll by whole columns onto it; it does **not** wrap. `clamp_view_start` snaps the view to a column start.

Placement follows niri: `push_window` puts a new window at the start of the column after the focused one (`view_start` with nothing focused) and reveals it. A window already open keeps its place and the view scrolls to it; pushing the focused window does nothing. A window newly opened from a focused pane remembers it in `return_focus`, and `remove_window` goes back there if it is closed while still focused. Any other `set_focus`, pushing an open window, sending the focused one to the back, or removing or replacing the opener forgets it; then `remove_window` refocuses the window that took the closed one's place. Outside code changes focus only through `set_focus` or the stack operations.

The session saves the view through `view_start`/`restore_view_start` (see `tui/session`), naming the window rather than its index.

Every `Window` is unique: one `FilePreview` per file, one `CommitDiff` per commit id, the others by id. The conversation tree is a modal panel, not a window (see `tui/modals`); it reads `visible()` to choose the column it covers.

Columns: `column_grid(surface width)`, the width over 100 rounded and split evenly, shared by `layout` and the panel. Panes stack by `PaneSize`, the last absorbing leftover rows. `MAX_PANES` is 16, whole columns only.
