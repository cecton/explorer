---
title: The conversation tree panel
summary: The tree as a modal side panel: where the code lives, the column it covers, row layout, the filter cache, its keys, and the retitle it decides.
refs: src/tui/modal/conversation_tree/mod.rs, src/tui/modal/conversation_tree/layout.rs, src/tui/modal/conversation_tree/filter.rs, FilterCache, src/tui/modal/conversation_tree/input.rs, src/tui/modal/conversation_tree/render.rs, src/tui/modal/conversation_tree/todo/mod.rs, TreeMode, TodoViewState, Scroll
---

`src/tui/modal/conversation_tree/` draws every conversation of the repository as a tree with rails, folds and branches, and, on `Tab`, the personal todo list instead. It is a modal, not a window: `Modal::ConversationTree` shows it and `ConversationTreeComponent` is a plain struct, kept in `ModalComponents::tree`, that caches what its last frame showed for the clicks and owns the panel's `Scrollbar`.

`layout.rs` turns the tree into rows; `filter.rs` keeps the nodes whose title or summary matches a query and reports the matched byte ranges; `render.rs` paints the rows over `Ui::overlay`; `input.rs` is the keys: arrows, page keys, `/`, `n` new root, `m` other model, `e` edit, `c` commits, `f` favorite, `d d` delete, `u` take back a queued turn, Enter or double-click to open. A click only counts inside the columns the rows were painted in.

**Two modes.** `AppState::tree_mode` (`TreeMode::Conversations` or `Todo`) says which list the panel shows. `open(state, mode)` forces the one the key that opened it asked for — `open-conversations` or `open-todo` — and Tab and Shift+Tab then flip it, unless the mode in front is mid-way through something typed or chosen. The two leader chords do not flip: the chord of the mode in front closes the panel, the other brings its own list forward, and it stays put while a mode is busy, as Tab does. Each mode keeps its own view state: `tree_view` for the nodes, `todo_view` for the items.

Esc ends what is in the way first — the `/` input, the applied filter, or a todo change under way — and only then closes the panel. `close` ends an open `/` input and keeps its query applied; any action opening a window or modal closes the panel first.

`Panel::place` picks the column: the one just right of the column the window in focus is in, or the one just left of it from the last column.

`mod.rs` retitles a node the cursor rests on only when it is untitled, finished, has a reply and has no retitle running. Its title says `(untrusted)` until trusted.
