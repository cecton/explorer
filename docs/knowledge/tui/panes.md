---
title: The windows: one component per kind
summary: One component per kind of window, and the dispatcher that picks the one a slot holds.
refs: src/tui/panes/mod.rs, src/tui/panes/preview.rs, src/tui/panes/git_log/mod.rs, src/tui/panes/commit_diff_pane.rs, src/tui/panes/diff_view.rs, src/tui/panes/report_pane.rs, src/tui/panes/todo/mod.rs, src/tui/panes/markdown_view.rs, src/tui/pane_component.rs
---

`src/tui/panes/` holds one component per kind of window: `preview.rs` (a file), `terminal/` (a PTY), `git_log/` (a history and one commit's header, split by job into `list`, `header`, `actions` and `layout`), `commit_diff_pane.rs` (the diff of one commit or of several), `report_pane.rs`, `discussion/` (one node of the conversation tree) and `todo/` (one item of the personal todo list). `markdown_view.rs` is not a window: it is the rendered markdown a file preview, a report and a git log's commit body share (mouse-to-offset, word drag, painting with marks). `diff_view.rs` is not a window either: it is the row list, folds and painting of a diff, which the commit diff window shows. The conversation tree and its todo mode are not windows either: they are a modal panel, in `src/tui/modal/conversation_tree/` (see `tui/modals/conversation-tree`).

Each is an r3bl component that only renders and handles events; what it shows lives in `AppState`, keyed by the window. `pane_component.rs` owns one of each and hands an event to the one its slot currently holds, so a slot can switch between windows without losing their state.

A window's own letter keys are its own business, so a pane must check its search mode before taking one: a `/` query being typed is text, not a command.
