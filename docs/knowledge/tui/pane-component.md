---
title: The pane slot and its scrollbar
summary: The front-end for a pane slot: what it delegates in which order, and the scrollbar it paints over one span of rows.
refs: src/tui/pane_component.rs, PaneComponent, ScrollbarSpan, ScrollTarget, pane_id, pane_slot
---

`src/tui/pane_component.rs` is the dispatcher for one pane slot: it owns one component of every kind, keeps the scrollbar state, and picks the live one from the window its slot holds in the stack. A slot therefore switches windows without losing the state of the ones it left, because that state lives in `AppState` keyed by the window.

An event reaches the pane in a fixed order: the window's own text input first (such as the Discussion prompt), then the scrollbar (thumb drag, track click, wheel), then the title-bar click, which exists for `FilePreview` only, then the pane's own mouse handling, and only then r3bl's keyboard dispatch.

**A scrollbar is a span, not the whole pane.** After the child renders, the pane builds a `ScrollbarSpan { first_row, rows, target }` and paints the bar over those rows only. Most windows give `first_row: 0` and the full content height; the Discussion keeps its input out of the column, and a git log has no bar over its list: its span starts at the row under the list and its `target` is `ScrollTarget::GitLogBody(id)`, which reads and writes `detail_scroll` on the window instead of the pane manager's scroll. Mouse hit-testing reads the same span, so a click in the last column above the bar is the window's, not the track's, and a drag keeps the row it started at. The bar is drawn with half-block characters for double vertical resolution; a terminal on its alternate screen has none, because there is nothing to scroll.

`pane_id` and `pane_slot` translate between a slot number and the `FlexBoxId` r3bl routes by, and `pane_slot` answers `None` past the maximum.
