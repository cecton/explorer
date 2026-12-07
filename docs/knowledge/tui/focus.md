---
title: Focus and the terminal grab rule
summary: Who has the keyboard: the grab rule for terminals, why focus arrival never grabs, and what closing a window tears down.
refs: src/tui/focus.rs, focus_window, refocus, close_window, close_terminal, focus_along, push_window, replace_window, set_focus, send_to_back, src/tui/pane_manager.rs
---

`src/tui/focus.rs` decides which window has the keyboard, and it is where the grab rule lives. `focus_window` places a new window after the focused column (at `view_start` with nothing focused) or scrolls to one already open (`PaneManager::push_window`, see `tui/windows`), focuses it through `set_focus`, notifies terminals of focus loss or gain, and grabs a terminal unless it is scrolled back. A terminal is also grabbed by pointing at it, `Enter` or `q` in a scrolled-back one, the grab action, the window picker, scrolling back to the bottom, and when just spawned.

`PaneManager`'s focused window is private: read it with `focused_window()`; outside code changes it through `set_focus` or the stack operations, so the return-on-close target never outlives a focus move or its pane.

`refocus` is the focus half of a stack change the caller already made, and in it the keyboard is only ever given back, never taken. So Tab can land on a terminal and Tab again leave it, and one terminal cannot inherit another's grab. `focus::send_to_back` wraps it for Backspace in every pane and the send-to-back action. `Tab`/`Shift+Tab` reach every window of the stack, on screen or not, and stop at either end; the view scrolls to show where focus landed, as after a close or a send to the back.

`AppState::panes_have_keyboard` says whether the panes take a key at all: while a modal or the command line is up they do not, and panes paint unfocused though `has_focus` still names them. Closing the modal gives the keyboard back to the window that had it.

`close_window` delegates to `close_terminal` for a terminal: a terminal spawned over a file preview gives the preview back in its place (`replace_window`), the focus escape sequence goes out before the pane is dropped, and a background close leaves the focused terminal as it was. Closing the focused window returns to the pane it was opened from when focus never left it since; otherwise to the window that took its place.
