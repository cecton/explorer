---
title: Where the panel sits
summary: Panel::place picks the column the panel covers: just right of the focused window's column, with a fallback for the last column.
refs: src/tui/modal/conversation_tree/mod.rs, Panel, Modal
---

`Panel::place(visible, origin, surface)` covers the column just right of the column holding `origin` (the window focused when the panel opened, saved in `modal_origin`), so the pane being worked in stays in view.

When `origin` is in the last column there is nothing to its right: the panel covers the column just left of it. When `origin` has no visible column, it covers the leftmost visible column. With one visible column, or no panes at all, it covers all of `surface`.

Its rows are the surface's height. A click only counts inside the columns the rows were painted in; a press outside the panel only closes it, without passing on to the pane underneath.
