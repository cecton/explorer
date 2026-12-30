---
title: Opening the panel on the focused conversation
summary: Opening in Conversations mode selects and centres the focused discussion's node: the reveal, the filter it clears, the one-shot centring flag.
refs: src/tui/modal/conversation_tree/mod.rs, src/tui/modal/conversation_tree/render.rs, src/tui/modal/conversation_tree/state.rs, reveal_focused_conversation, center_selection, TreeViewState, folds_on_the_way
---

In Conversations mode, `open` calls `reveal_focused_conversation` when the focused window is a `Window::Discussion` whose `node` is set. A discussion with no node yet (a prompt not sent) leaves the view as it was, and so does any other window.

The reveal does three things, in this order:

- clears a held `/` query, because matches are listed flat and the node might not appear in them (closing the panel keeps the query, so without this the feature would silently do nothing);
- unfolds the forks and thread heads on the node's lineage (`folds_on_the_way`, `src/conversation/mod.rs`) and selects it, through `ConversationTreeComponent::reveal`;
- sets `TreeViewState::center_selection`.

`render.rs` consumes the flag on the first paint that has rows: it puts the midpoint of the selected span at the middle of the viewport, clamps the offset to the scroll range (so near the top or bottom of the list it does not truly centre), records the selection in `PanelList::shown` and clears the flag. A paint without rows leaves the flag set.

The tree and the todo store are loaded before the first paint, so the reveal never runs against an empty tree. A node missing from the tree falls back to the last root row, and that row is the one centred.

A reveal marks the session dirty so the cleared filter and unfolded folds are saved.
