---
title: Modals: the pickers and the tree panel
summary: The four pickers, the frameless conversation panel, why a modal is not a window, and the rules their code follows.
refs: src/tui/modal/mod.rs, src/tui/modal/list.rs, src/tui/modal/window_picker.rs, src/tui/modal/theme_picker.rs, src/tui/modal/model_picker.rs, src/tui/modal/branch_picker.rs, src/tui/modal/conversation_tree/mod.rs, Modal, ModalLayout, Panel, ModalComponents, src/tui/widgets/input_box.rs
---

`src/tui/modal/` holds the four pickers, the padded surface they share and the conversation panel. The box itself is unframed: `ModalBox::render_frame` fills it with `Ui::overlay`, content is inset by `PAD_X`/`PAD_Y` (2 columns, 1 row for the panel). The one drawn frame is the theme picker's query, an `input_box` with rounded corners. `Modal::layout` gives each picker a `ModalLayout`: most use `ModalLayout::LINE` (80 columns, one query row); the theme picker is 48 wide with a three-row query labelled "Theme", and Tab flips its Dark/Light tag. A modal is not a window: no `Window` variant, session entry or stack place.

`Modal::open` records the window that had the keyboard only when no modal was open, and drops the terminal grab, drag and leader state. `close` reverts an unconfirmed theme preview and gives the keyboard back to that window ungrabbed. Only one modal is open at a time; openers close it first.

`AppState::panes_have_keyboard` is false while a modal or the command line is up, so no pane paints itself focused.

`list.rs` keeps `ModalComponents` across frames: a fuzzy picker owns a matcher of about 135 KB, and the tree its hit-test caches. The window picker lists windows until a query is typed, then files by path. The theme picker lists one side, dark or light, opening on the current theme's. The model picker refuses while the window's turn runs.

`conversation_tree/` is the exception to the centred box (see `tui/modals/conversation-tree`): `Panel::place` covers one whole visible column, the last when the opener was in the first column, else the first. `Panel::content` insets the tree by the padding. The box is `state.modal_area` (a picker's list box): the wheel and the press check read it.

The panel closes on Tab, Esc when no filter is left, a press outside, and the leader chord that opened it: the leader arms it, then the next key closes it if `open-conversations`, else is swallowed. `conversation_tree::close` is the one close path.
