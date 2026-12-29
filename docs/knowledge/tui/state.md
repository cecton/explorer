---
title: AppState: the one place UI state lives
summary: AppState, the single place UI state lives: what it holds by area and the invariants (append-only keys, revision-bumped texts) a change must keep.
refs: src/tui/state.rs, AppState, src/tui/panes/discussion/state.rs, src/tui/panes/todo/state.rs, src/tui/panes/git_log/state.rs, src/tui/panes/terminal/state.rs, src/tui/modal/conversation_tree/state.rs, DiscussionState
---

`src/tui/state.rs` holds every piece of UI state in one `AppState`: the repository and its `ArcSwap` of files, the pane manager and focus, the theme and keymap, one map per kind of window (previews by `FileKey`, terminals, git logs, commit diffs, reports, discussions, `todo_windows` by window id), the modal and its pickers, the conversation tree with its view state and running turns, the personal todo list (`todos`, read at startup and shared with the agents that change it) with `todo_view` and `todo_highlights`, the mode the conversation panel shows (`tree_mode`), the agent config and MCP servers, aliases, trust, the after-agents command, and the dirty flag.

It is one struct because the rules that span panes are the interesting ones — a highlight survives a preview closing, a theme preview is not saved, a project alias wins over a config one — and each is a field here rather than a copy in a component. The types of those fields live beside the code that uses them: a pane's state in its own module (`panes/discussion/state.rs`, `panes/todo/state.rs`, `panes/git_log/state.rs`, `panes/terminal/state.rs`, `modal/conversation_tree/state.rs`, and in the single-file panes and pickers themselves), while `state.rs` keeps `AppState` and what several panes share (the commit caches, `TextSearch`, `SearchDirection`).

Three facts are worth knowing before adding to it. `DiscussionState::mirror` appends only what is new, because the texts grow and work-log entries are never rewritten; `content_revision` is bumped whenever a text is replaced as a whole, which no length tells apart. A `FileKey` is only valid because the file vector is append-only. And a todo window's `layout` is a cache keyed on the store's revision, which is why every change to the list has to move it.

A session is applied only to a fresh `AppState`: `apply` does not clear what is already there.
