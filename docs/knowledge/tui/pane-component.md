---
title: The pane slot and its scrollbar
summary: The front-end for a pane slot: what it delegates in which order, and how it drives the shared scrollbar widget over one span of rows.
refs: src/tui/pane_component.rs, PaneComponent, ScrollTarget, pane_id, pane_slot, src/tui/widgets/scrollbar.rs, Scrollbar, Scroll, Track
---

`src/tui/pane_component.rs` is the dispatcher for one pane slot: it owns one component of every kind, holds a `Scrollbar` widget, and picks the live one from the window its slot holds. A slot switches windows without losing their state, which lives in `AppState` keyed by the window.

An event reaches the pane in a fixed order: the window's own text input first (such as the Discussion prompt), then the scrollbar (thumb drag, track click, wheel), then the title-bar click (`FilePreview` only), then the pane's own mouse handling, and only then r3bl's keyboard dispatch.

**The scrollbar is a widget.** `src/tui/widgets/scrollbar.rs` paints the bar, decides which pointer events it takes (`Scrollbar::takes`), and turns presses, drags and the wheel into a scroll target (`Scrollbar::handle`). It sees only a `Scroll` and a `Track`, so the conversation panel shares it. The pane keeps which window the bar scrolls (`ScrollTarget`) and how that is applied.

**A bar is a span, not the whole pane.** After the child renders, the pane sets the `Track` over the rows the bar covers. Most windows span from row 0; the Discussion keeps its input out. A git log's track starts under its header block and targets `ScrollTarget::GitLogBody(id)`, and its description leaves the last column for the bar, so a click in that column above the bar is the window's. A terminal on its alternate screen has an empty track.

**A drag outlives the event that started it.** A release goes to whatever the pointer is over, so a drag released over the pane next door never ends here. `takes` drops a drag on the next press: a held button cannot be pressed again, so the release was lost, and the press is judged by where it landed. A drag still on takes every pointer event, wherever it lands; only a resting bar is bound to its own column and rows.

`pane_id` and `pane_slot` translate between a slot number and the `FlexBoxId` r3bl routes by; `pane_slot` answers `None` past the maximum.
