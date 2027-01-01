---
title: Opening the panel on what the focused window shows
summary: Opening selects and centres the focused window's node or todo item: the reveal in each mode, the filter it clears, the one-shot centring flag.
refs: src/tui/modal/conversation_tree/mod.rs, src/tui/modal/conversation_tree/render.rs, src/tui/modal/conversation_tree/state.rs, src/tui/modal/conversation_tree/todo/input.rs, src/tui/modal/conversation_tree/todo/render.rs, reveal_focused_conversation, reveal_focused_todo, reveal_todo, center_selection, PanelList, anchor, folds_on_the_way
---

`open` reveals what the focused window shows, when that window belongs to the mode being opened:

- Conversations mode calls `reveal_focused_conversation` for a `Window::Discussion` whose `node` is set. A discussion with no node yet (a prompt not sent) leaves the view as it was.
- Todo mode calls `reveal_focused_todo` for a `Window::Todo` found in `AppState::todo_windows`. A draft window (`todo_drafts`) has no item yet and leaves the list as it was.

Any other window leaves the list alone, and so does switching lists while the panel is up (Tab or the other chord): only `open` reveals.

A reveal does three things, in this order:

- clears a held `/` query, because matches are listed flat and the target might not appear in them (closing the panel keeps the query, so without this the feature would silently do nothing);
- opens the folds that hide the target and selects it: `ConversationTreeComponent::reveal` unfolds the forks and thread heads on the node's lineage (`folds_on_the_way`, `src/conversation/mod.rs`), `reveal_todo` takes the item's ancestors out of `TodoViewState::collapsed`;
- sets `PanelList::center_selection`.

The flag exists because the scroll otherwise re-anchors only when the selection changes: a target already selected but scrolled away would stay off screen. Both renderers (`render.rs`, `todo/render.rs`) consume it through `PanelList::anchor`, on the first paint that has rows: it puts the midpoint of the selected span at the middle of the viewport, clamps the offset to the scroll range (so near the top or bottom of the list it does not truly centre), records the selection in `PanelList::shown` and clears the flag. Without the flag, `anchor` scrolls a changed selection into view, moving as little as it takes. A paint without rows, or of the status or priority picker, leaves the flag set.

Following the bottom of a growing list is not part of `anchor`: only the conversation renderer does it, when `anchor` did not scroll.

The tree and the todo store are loaded before the first paint, so a reveal never runs against an empty list. A node missing from the tree falls back to the last root row, a todo item missing from the rows to the first row, and that row is the one centred.

A conversation reveal marks the session dirty so the cleared filter and unfolded folds are saved. A todo reveal does not: `todo_view` is not in the session.

The `s` and `p` keys of a todo window rely on this too: `TodoComponent::open_picker` opens the panel, which selects the window's item, then sets the picker.
