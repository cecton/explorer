---
title: The pane slot and its scrollbar
summary: The front-end for a pane slot: what it delegates in which order, and how it drives the shared scrollbar widget over one span of rows.
refs: src/tui/pane_component.rs, PaneComponent, ScrollTarget, pane_id, pane_slot, src/tui/widgets/scrollbar.rs, Scrollbar, Scroll, Track, window_scroll_state, GitLogWindowState
---

`src/tui/pane_component.rs` dispatches one pane slot: it owns one component of every kind, holds a `Scrollbar` widget, and picks the live one from the window its slot holds. Window state lives in `AppState` keyed by the window, so a slot switches windows without losing it.

Event order: the window's own text input (such as the Discussion prompt), then the scrollbar, then the title-bar click (`FilePreview` only), then the pane's mouse handling, then r3bl's keyboard dispatch.

**The scrollbar is a widget.** `src/tui/widgets/scrollbar.rs` paints the bar, decides which pointer events it takes (`Scrollbar::takes`), and turns presses, drags and the wheel into a scroll target (`Scrollbar::handle`). It sees only a `Scroll` and a `Track`, so the conversation panel shares it. The pane keeps what the bar scrolls (`ScrollTarget`): a window's offset, read as a `Scroll` through `PaneManager::window_scroll_state` and moved with `set_window_scroll` and `clamp_scroll`, or a git log's `GitLogWindowState::detail`, moved with `Scroll::scroll_to`.

**A bar is a span, not the whole pane.** After the child renders, the pane sets the `Track` over the rows the bar covers. The Discussion keeps its input out. A git log's track starts under its header block and targets `ScrollTarget::GitLogBody(id)`, the description the pane manager does not track; a click in the bar's column above the bar is the list's. A terminal on its alternate screen has an empty track.

**A drag outlives the event that started it.** A release goes to whatever the pointer is over, so a drag released over the pane next door never ends here. `takes` drops a drag on the next press, since a held button cannot be pressed again, and judges the press by where it landed. A drag still on takes every pointer event; only a resting bar is bound to its column and rows.

`pane_id` and `pane_slot` translate between a slot number and the `FlexBoxId` r3bl routes by; `pane_slot` answers `None` past the maximum.
