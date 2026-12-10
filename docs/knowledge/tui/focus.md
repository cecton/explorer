---
title: Focus and the terminal grab rule
summary: Who has the keyboard: the grab rule for terminals, why focus arrival never grabs, and what closing a window tears down.
refs: src/tui/focus.rs, focus_window, refocus, close_window, close_terminal, focus_along, push_window, replace_window, set_focus, send_to_back, src/tui/pane_manager.rs
---

`src/tui/focus.rs` decides which window has the keyboard; the grab rule lives here. `focus_window` places a new window after the focused column, or brings an open one there when the view does not show it (`PaneManager::push_window`, see `tui/windows`), focuses it through `set_focus`, notifies terminals of focus loss or gain, grabs a terminal unless scrolled back, and marks the session dirty. A terminal is also grabbed by pointing at it, `Enter` or `q` when scrolled back, the grab action, the window picker, scrolling back to the bottom, and when just spawned.

`PaneManager`'s focused window is private: read it with `focused_window()`, change it through `set_focus` or the stack operations, so the return-on-close target never outlives a focus move or its pane.

`refocus` is the focus half of a stack change the caller already made; in it the keyboard is only given back, never taken. So Tab can land on a terminal and Tab again leave it, and one terminal cannot inherit another's grab. `focus::send_to_back` wraps it for Backspace and the send-to-back action. `Tab`/`Shift+Tab` reach every window, on screen or not, and stop at either end; the view scrolls to where focus landed, as after a close or a send to the back.

`AppState::panes_have_keyboard` says whether panes take a key: not while a modal or the command line is up, and panes then paint unfocused though `has_focus` still names them. Closing the modal gives the keyboard back.

`close_window` delegates to `close_terminal` for a terminal: one spawned over a file preview gives the preview back in its place (`replace_window`), the focus escape sequence goes out before the pane is dropped, and a background close leaves the focused terminal as it was. Closing the focused window returns to the pane it was opened or brought from if focus never left it since; otherwise to the window that took its place.
