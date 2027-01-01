---
title: The conversation tree panel
summary: The tree as a modal side panel: where the code lives, row layout, the filter cache and its match ranges, its keys, and the retitle it decides.
refs: src/tui/modal/conversation_tree/mod.rs, src/tui/modal/conversation_tree/layout.rs, src/tui/modal/conversation_tree/filter.rs, FilterCache, matched_ranges, rank, PanelList, src/tui/modal/conversation_tree/state.rs, src/tui/modal/conversation_tree/input.rs, src/tui/modal/conversation_tree/render.rs, src/tui/modal/conversation_tree/todo/mod.rs, TreeMode, TodoViewState, Scroll, reveal_focused_conversation, reveal_focused_todo, center_selection
---

`src/tui/modal/conversation_tree/` draws every conversation of the repository as a tree with rails, folds and branches, and, on `Tab`, the personal todo list instead. It is a modal, not a window: `Modal::ConversationTree` shows it and `ConversationTreeComponent` is a plain struct, kept in `ModalComponents::tree`, that caches what its last frame showed for the clicks and owns the panel's `Scrollbar`.

`layout.rs` turns the tree into rows. `filter.rs` keeps the nodes whose title or summary matches a query and reports the matches as byte ranges of the title and of the summary (`matched_ranges`), which the renderer highlights; `FilterCache` avoids refiltering unchanged input. `filter::rank` is the ranking itself, which the todo mode uses too. The two modes keep their selection, query, `/` input and scroll in one `PanelList` each (`TreeViewState::list`, `TodoViewState::list`). `render.rs` paints the rows over `Ui::overlay`. `input.rs` is the keys: arrows, page keys, `/`, `n` new root, `m` other model, `e` edit, `c` commits, `f` favorite, `d d` delete, `u` take back a queued turn, Enter or double-click to open.

`mod.rs` retitles a node the cursor rests on only when it is untitled, finished, has a reply and has no retitle running. Its title says `(untrusted)` until trusted.

Children: opening-on-focus (select and centre the focused window's conversation or todo item), placement (which column it covers), modes-and-closing (chords, Tab, Esc), todo-mode (the todo list as second mode).
