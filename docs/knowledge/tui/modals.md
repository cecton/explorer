---
title: Modals: the pickers and the tree panel
summary: The four pickers, the frameless conversation panel, why a modal is not a window, and the rules their code follows.
refs: src/tui/modal/mod.rs, src/tui/modal/list.rs, src/tui/modal/window_picker.rs, src/tui/modal/theme_picker.rs, src/tui/modal/model_picker.rs, src/tui/modal/branch_picker.rs, src/tui/modal/conversation_tree/mod.rs, Modal, Panel, ModalComponents, src/tui/widgets/scrollbar.rs, Scrollbar
---

`src/tui/modal/` holds the four pickers, the frame they share and the conversation panel. A modal is not a window: no `Window` variant, no session entry, no place in the window stack. It paints above every pane and takes every event while open.

`Modal::open` records the window that had the keyboard only when no modal was open, and drops the terminal grab, any drag and the leader state. `close` reverts an unconfirmed theme preview and gives the keyboard back to that window, ungrabbed. Only one modal is open at a time, so code that opens a window or another modal from inside one closes it first.

`AppState::panes_have_keyboard` is false while a modal or the command line is up: no pane takes a key then, so no pane paints itself focused, and the only focused-looking bar on screen is the modal's.

`list.rs` keeps `ModalComponents` across frames: a fuzzy picker owns a matcher of about 135 KB, and the tree its hit-test caches. The window picker lists open windows until a query is typed, then files by fuzzy path. The model picker refuses while the window's turn runs.

`conversation_tree/` is the exception to the centred frame (see `tui/modals/conversation-tree`). `Panel::place` covers one whole visible column each frame: the last column when the opening window was in the first visible column, otherwise the first. It paints no frame: `Ui::panel` fills the column and a `│` rule marks the side facing the panes. The box is stored in `state.modal_area` (for a picker, its list's box): the wheel is hit-tested against it, and the panel's press check reads it.

The panel closes on Tab, Esc when no filter is left, a press outside, and the leader chord that opened it. A modal takes every key, so the panel resolves that chord itself: the leader key arms it, then the next key closes the panel if it is the `open-conversations` action and is swallowed otherwise. `conversation_tree::close` is the one close path: it ends an open `/` input, keeping the query, then calls `Modal::close`.
