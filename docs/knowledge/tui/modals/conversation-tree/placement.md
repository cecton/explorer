---
title: Where the panel sits
summary: Panel::place stands in one column of the surface's grid, preferring a column holding no pane.
refs: src/tui/modal/conversation_tree/mod.rs, src/tui/pane_manager.rs, Panel, Modal, column_grid
---

`Panel::place(visible, origin, surface)` stands in exactly one column of `column_grid(surface.col_width)`, the same grid `PaneManager::layout` fills, so it knows columns the windows have not reached.

Order of preference:

1. A one-column grid, or no panes at all: the whole surface.
2. The first grid column holding no pane (the unallocated one). Columns fill from the left, so free ones are a run at the right. Blank screen goes before work: with one window on a 200-wide surface the panel takes the second column, and with two on 300 it takes the third even when the focused one is in the first.
3. Every column occupied: the column just right of the one holding `origin` (the window focused when the panel opened, saved in `modal_origin`), so the pane being worked in stays in view; just left of it when `origin` is in the last column; the first column when `origin` has no visible column.

Its rows are the surface's height. A click only counts inside the columns the rows were painted in; a press outside the panel only closes it, without passing on to the pane underneath.
