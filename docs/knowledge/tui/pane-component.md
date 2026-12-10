---
title: The pane slot and its scrollbar
summary: The front-end for a pane slot: what it delegates in which order, and how it drives the shared scrollbar widget over one span of rows.
refs: src/tui/pane_component.rs, PaneComponent, ScrollTarget, pane_id, pane_slot, text_padding, src/tui/widgets/scrollbar.rs, Scrollbar, Scroll, Track, window_scroll_state, scroll_metrics, GitLogWindowState, src/tui/widgets/padding.rs
---

`src/tui/pane_component.rs` dispatches one pane slot: it owns one component of every kind, holds a `Scrollbar` widget, and picks the live one from the window its slot holds. Window state lives in `AppState` keyed by the window, so a slot switches windows without losing it.

Event order: the window's text input (the Discussion's input), then the scrollbar, then the title-bar click (`FilePreview` only), then the pane's mouse, then r3bl's keyboard dispatch.

**The scrollbar is a widget.** `src/tui/widgets/scrollbar.rs` paints the bar, decides which pointer events it takes (`Scrollbar::takes`), and turns presses, drags and the wheel into a scroll target (`Scrollbar::handle`). It sees only a `Scroll` and a `Track`, so the conversation panel shares it. The pane keeps what the bar scrolls (`ScrollTarget`): a window's offset, read as a `Scroll` through `PaneManager::window_scroll_state` and `scroll_metrics`, which caps a commit diff to its content, and moved with `set_window_scroll` and `clamp_scroll`, or a git log's `GitLogWindowState::detail`, moved with `Scroll::scroll_to`.

**A bar is a span, not the whole pane.** After the child renders, the pane sets the `Track` over the rows the bar covers. A window that pads its prose puts the bar in the column inside its right padding and below its top padding (see `tui/pane-component/padding`); a source preview, a diff, a list or a terminal keeps the pane's last column. A Discussion's track is its body band alone (see `tui/panes/discussion/bands`). A git log's track starts under its header block and its gap, and targets `ScrollTarget::GitLogBody(id)`, the description the pane manager does not track; a click in the bar's column above the bar is the list's. A terminal on its alternate screen has an empty track.

`pane_id` and `pane_slot` translate between a slot number and the `FlexBoxId` r3bl routes by; `pane_slot` answers `None` past the maximum.

Children: tui/pane-component/mouse-drags, tui/pane-component/padding
