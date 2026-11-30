---
title: Modals: the pickers and the tree panel
summary: The four pickers, the frameless conversation panel, why a modal is not a window, and the rules their code follows.
refs: src/tui/modal/mod.rs, src/tui/modal/list.rs, src/tui/modal/window_picker.rs, src/tui/modal/theme_picker.rs, src/tui/modal/model_picker.rs, src/tui/modal/branch_picker.rs, src/tui/modal/conversation_tree/mod.rs, Modal, ModalLayout, Panel, ModalComponents, src/tui/widgets/input_box.rs
---

`src/tui/modal/` holds the four pickers, the padded surface they share and the conversation panel. The box itself is unframed: `ModalBox::render_frame` fills it with `Ui::overlay`, content is inset by `PAD_X`/`PAD_Y`. The only drawn frames are the theme and model pickers' queries: an `input_box` with rounded corners and a tag Tab changes. `Modal::layout` gives each picker a `ModalLayout`: window and branch pickers use `ModalLayout::LINE` (80 columns, one query row); the model picker is 80 wide and the theme picker 48, both with a three-row query. A modal is not a window: no `Window` variant, session entry or stack place.

`Modal::open` records the window that had the keyboard only when no modal was open, and drops the terminal grab, drag and leader state. `close` reverts an unconfirmed theme preview and gives the keyboard back to that window ungrabbed. Only one modal is open at a time; openers close it first.

`AppState::panes_have_keyboard` is false while a modal or the command line is up.

`list.rs` keeps `ModalComponents` across frames: a fuzzy picker owns a matcher of about 135 KB. The window picker lists windows until a query is typed, then files by path. The theme picker lists one side, dark or light, opening on the current theme's. The model picker lists each `endpoint/model` once; its effort is the tag (`model_picker_effort`, none for default), cycled by Tab and Shift+Tab and set on open from the current spec. It refuses while the window's turn runs.

`conversation_tree/` is the exception to the centred box: `Panel::place` covers one whole visible column, the last when the opener was in the first column, else the first. The box is `state.modal_area`, which the wheel and press checks read.

The panel closes on Tab, Esc when no filter is left, a press outside, and the leader chord that opened it: the leader arms it, then the next key closes it if `open-conversations`, else is swallowed. `conversation_tree::close` is the one close path.
