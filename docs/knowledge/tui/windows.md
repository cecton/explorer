---
title: Windows, the stack and the tiling
summary: The window stack, the scrolling view over it, and the invariant everything rests on: a pane slot is its index in the view.
refs: src/tui/pane_manager.rs, Window, PaneManager, PaneSize, Side, MAX_PANES, relayout, reveal, drawn_range, slot_window, slot_box, focus_along, focused_slot, restore_view_start, push_window, remove_window, set_focus, column_grid, src/tui/app/render.rs, src/tui/app/input.rs
---

`src/tui/pane_manager.rs` keeps the windows in one stack and a `view_start`: the stack index of the window at the top of the leftmost visible column. The invariant: a pane slot is its index **in the view**, so slot `s` holds `window_stack[view_start + s]`. `slot_window` reads the stack (correct before any frame), `slot_box` reads the layout (only during a frame).

`relayout` is the only writer of the layout: once per event (`app/input.rs`) and per frame (`app/render.rs`). It reveals the focused window first.

`focus_along` moves focus one window along the stack, without wrapping, and `reveal` scrolls by whole columns onto it, trying each view start since `MAX_PANES` counts from there. `clamp_view_start` snaps the view to a column start.

Placement: `push_window(window, side)` puts a new window at the start of the column after the focused one (`Side::After`), or at the start of the focused one's own column, which moves right (`Side::Before`); with nothing focused it goes to `view_start` either way. It then reveals the opener and only then the new window, so opening before a window at the right edge slides the view one column and both stay on screen. The order follows what the user asks to see: an open window the view shows keeps its place and only takes focus; one off screen is placed like a new window, keeping its `window_states` (scroll, size). A window opened or brought from a focused pane remembers it in `return_focus`, and `remove_window` goes back there if it is closed still focused. Any other focus move, pushing a shown window, or removing or replacing the opener forgets it; `remove_window` then focuses the window that took the closed one's place.

The session saves the order and the view through `view_start`/`restore_view_start` (see `tui/session`), naming the window; `focus::focus_window` marks the session dirty since it may reorder the stack.

Every `Window` is unique: one `FilePreview` per file, one `CommitDiff` per `DiffTarget` (a commit, a range or two diverged commits, and its direction), the others by id. The conversation tree is a modal panel (see `tui/modals`); it reads `visible()` to pick its column.

Columns: `column_grid(surface width)`, the width over 100 rounded and split evenly. Panes stack by `PaneSize`, the last absorbing leftover rows. `MAX_PANES` is 16, whole columns only.
