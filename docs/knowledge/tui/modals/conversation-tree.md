---
title: The conversation tree panel
summary: The tree as a modal side panel: where the code lives, row layout, the filter cache, the keys it takes, scroll state in tree_view, and the retitle it decides.
refs: src/tui/modal/conversation_tree/mod.rs, src/tui/modal/conversation_tree/layout.rs, src/tui/modal/conversation_tree/filter.rs, FilterCache, src/tui/modal/conversation_tree/input.rs, src/tui/modal/conversation_tree/render.rs, src/conversation/mod.rs, revision, TreeViewState, Scroll, ModalComponents
---

`src/tui/modal/conversation_tree/` draws every conversation of the repository as a tree with rails, folds and branches. It is a modal, not a window: `Modal::ConversationTree` shows it (see `tui/modals`), and `ConversationTreeComponent` is a plain struct, kept in `ModalComponents::tree`, that caches what its last frame showed for the clicks and owns the panel's `Scrollbar` (see `tui/pane-component`). `mod.rs` holds the component and the panel itself (`Panel::place`, `open`, `close`, `handle`, `render`). Scroll lives in `AppState::tree_view.scroll`, a `Scroll` (`scroll_to`, `clamp`, `at_end`), the same type the pane manager keeps per window.

`layout.rs` turns the tree and the set of expanded forks into rows; `filter.rs` keeps the nodes whose title or summary matches a query and reports the matched byte ranges; `render.rs` paints the rows over a surface color it is given (`Ui::overlay`) and returns the ops; `input.rs` is the keys: arrows, page keys, `/` to filter, `n` new root, `m` other model, `e` edit, `c` commits, `f` favorite, `d d` delete, `u` take back a queued turn, Enter or double-click to open. A click only counts inside the columns the rows were painted in (`content_width`): the scrollbar and the blank padding are not rows.

Esc clears the filter, open or applied, and only then closes the panel. `close` ends an open `/` input and keeps its query applied, so the next opening shows the tree. Every action that opens a window or another modal closes the panel first, so focus lands on what it opened.

The filter is the expensive part, so `FilterCache` is keyed by the query and `ConversationTree::revision()`, which is process-wide. It ranks with `Kind::Substring`: every word must be held by the text, in any order.

`mod.rs` retitles a node the cursor rests on only when it is untitled, finished, has a reply to describe and has no retitle running. The title carries `(untrusted)` while the repository is not trusted.
