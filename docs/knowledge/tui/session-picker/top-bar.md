---
title: Top bar, surface origin and terminal title
summary: The one-row top bar, why the pane surface starts at row 1, and when the terminal title is sent.
refs: src/tui/app/top_bar.rs, src/tui/pane_manager.rs, src/tui/app/mod.rs
---

The top bar (`app/top_bar.rs`, one row in statusline colors) shows the compact root (see `tui/session-picker/path-style`) centred, with one cell of margin on each side, cut on the left with an ellipsis so the repository name survives.

The pane surface starts at row `PaneManager::surface_top` (set once in `main`). `surface_size` removes the bar's row and the status bar's, with a saturating subtraction so a window of one or two rows does not underflow. The layout, the background fill, `render_panes` and the modals' anchor all add the origin.

The terminal title (OSC 2) is sent in a session only (the client restores the shell's title), at startup and on every `Resize`: a client that attached after a switch has the previous session's title, and the daemon always sends SIGWINCH on attach.
