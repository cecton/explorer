---
title: Modals: the pickers and the tree panel
summary: The four pickers, the frameless conversation panel and the column it covers, why a modal is not a window, and their code's rules.
refs: src/tui/modal/mod.rs, src/tui/modal/list.rs, src/tui/modal/window_picker.rs, src/tui/modal/theme_picker.rs, src/tui/modal/model_picker.rs, src/tui/modal/branch_picker.rs, src/tui/modal/conversation_tree/mod.rs, Modal, ModalLayout, Panel, ModalComponents, src/tui/widgets/input_box.rs
---

`src/tui/modal/` holds the four pickers, the padded surface they share and the conversation panel. The box is unframed: `ModalBox::render_frame` fills it with `Ui::overlay`, content is inset by `PAD_X`/`PAD_Y`. Only the theme and model pickers' queries are drawn frames (`input_box`); `Modal::layout` gives each picker a `ModalLayout`. A modal is not a window: no `Window` variant, session entry or stack place.

A picker is centred on the whole surface, except the model picker of a window (`ModelPickerPurpose::Window(id)`): `anchor_of` hands `ModalBox::for_modal_in` the pane of `Window::Discussion(id)` when visible, found by the id, not `modal_origin`.

`Modal::open` records the window that had the keyboard only when no modal was open, and drops the terminal grab, drag and leader state. `close` reverts an unconfirmed theme preview and gives the keyboard back to that window ungrabbed. Only one modal is open at a time. `AppState::panes_have_keyboard` is false while a modal or the command line is up.

`list.rs` keeps `ModalComponents` across frames: a fuzzy picker owns a matcher of about 135 KB. The window picker lists windows until a query is typed, then files by path. The model picker lists each `endpoint/model` once, its effort the tag Tab cycles, and refuses while the window's turn runs.

`conversation_tree/` is the exception to the centred box: `Panel::place` covers one whole visible column, the one just right of the column holding `modal_origin`, or just left of it when that is the last, and the whole surface for one column or none. An origin in no visible column leaves the first covered.

It shows the tree on `open-conversations` and the todos on `open-todo`; Tab and Shift+Tab switch between them rather than closing it. Esc closes it once nothing is left to end, as does a press outside; each opener toggles to its own list, so the chord of the mode in front is the close. `conversation_tree::close` is the one close path.
