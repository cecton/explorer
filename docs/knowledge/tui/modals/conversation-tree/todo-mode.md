---
title: The todo mode of the panel
summary: The todo list as the panel's second mode: the rows, their order, the running marker, the filter, and the keys that change an item.
refs: src/tui/modal/conversation_tree/todo/mod.rs, src/tui/modal/conversation_tree/todo/input.rs, src/tui/modal/conversation_tree/todo/render.rs, TodoRow, TodoPending, TodoViewState
---

The todo list as the panel's second mode, in `src/tui/modal/conversation_tree/todo/`, kept apart from the node layout because items fold per item, never into threads.

`mod.rs` builds the rows from `TodoStore` and `AppState::todo_view`: the hierarchy with rails and folds, siblings sorted by status group (in-progress, testing, todo, backlog, then done and closed), then priority, then age. Done and closed items are always listed: last among their siblings, and a non-root one stays under its parent. A row carries priority, status, title, `done/total` of its children (closed ones leave the total) and the marker of a running linked node, derived from `NodeStatus` every frame and never stored. `render.rs` paints them, and the summary of the selected row under it. `/` filters over title and summary with the tree's matching helpers but without its `FilterCache`.

`input.rs` is the keys: Enter closes the panel and opens the item's window, Shift+Enter does the same with the window opening before the focused one, `n` and `N` close it and open a draft window for a new top-level item, after or before the focused window (sub-items are written from their parent's window, never from whichever row the cursor is on), `i` closes it and opens a conversation window prefilled to investigate the item (`DiscussionState::investigates` links the node its first send creates), `s` and `p` set the status or the priority through a small picker and then an optional reason, Left and Right fold and climb to the parent. `d` twice deletes the item and its sub-items, never conversations: the first `d` sets `TodoViewState::armed_delete` (row painted in the error color, status bar says how many items), any other key or press, a mode switch or a reopening disarms it, the second calls `TodoStore::delete` and `todos_changed` closes their windows and drops their highlights. A user's reason is optional; the change is recorded as the user's, which keeps an agent from changing a priority they set and from reopening what they closed.

Esc ends the picker before anything else: with a status or priority being chosen, or its reason being typed, Esc cancels the change and the panel stays open.
