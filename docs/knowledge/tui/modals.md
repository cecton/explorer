---
title: Modals: the pickers and the tree panel
summary: The pickers, how their box is placed and sized, the frameless conversation panel and the column it covers, why a modal is not a window, and their code's rules.
refs: src/tui/modal/mod.rs, src/tui/modal/list.rs, src/tui/modal/window_picker.rs, src/tui/modal/theme_picker.rs, src/tui/modal/model_picker.rs, src/tui/modal/branch_picker.rs, src/tui/modal/diff_file_picker.rs, src/tui/modal/session_picker.rs, src/tui/modal/conversation_tree/mod.rs, Modal, ModalLayout, MIN_LIST_ROWS, Panel, ModalComponents, PickerRow, src/tui/widgets/input_box.rs
---

`src/tui/modal/` holds the pickers (windows, themes, models, branches, sessions, the files of a diff), the padded surface they share and the conversation panel. The box is unframed: `ModalBox::render_frame` fills it with `Ui::overlay`, content is inset by `PAD_X`/`PAD_Y`. Only the theme and model pickers' queries are drawn frames (`input_box`); `Modal::layout` gives each picker a `ModalLayout`. A modal is not a window: no `Window` variant, session entry or stack place.

A picker is centred on the whole surface, except the two that belong to a window: `anchor_of` hands `ModalBox::for_modal_in` the pane of `Window::Discussion(id)` for `ModelPickerPurpose::Window(id)`, and of `Window::CommitDiff(target)` for `DiffFilePicker(target)`, when visible, found by the window, not `modal_origin`.

The box takes at most half of what it is centred on, but `MIN_LIST_ROWS` list rows where the surface has them: half of a short pane would hold the padding and the query and no list. A layout may have a footer, a fixed line under the list; `ModalLayout::fitted` drops it before the list goes under that minimum, so box, list and footer must all be placed with the fitted layout.

`Modal::open` records the window that had the keyboard only when no modal was open, and drops the terminal grab, drag and leader state. `close` reverts an unconfirmed theme preview and gives the keyboard back to that window ungrabbed. Only one modal is open at a time. `AppState::panes_have_keyboard` is false while a modal or the command line is up.

`list.rs` keeps `ModalComponents` across frames: a fuzzy picker owns a matcher of about 135 KB. The window picker lists windows until a query is typed, then files by path. The model picker lists each `endpoint/model` once, its effort the tag Tab cycles, and refuses while the window's turn runs. The diff file picker ranks on the full path but paints one cut from the left, so a match in the cut part shows no highlight; its counts are the `tail` of a `PickerRow`, which the text is cut short of. It indexes the diff's files, so it lists nothing once the diff is dropped behind it.

`conversation_tree/` is the exception to the centred box: `Panel::place` covers the first column of `column_grid` with no visible pane, or the whole surface for a one-column grid or no panes. It reads every column a pane covers, not the one it starts in. With every column occupied it covers the column just right of the last one `modal_origin`'s window covers (left of its first when that reaches the last column, the last column when the window covers the whole grid, as a wide window does on two columns), the first column when there is none.

It shows the tree on `open-conversations` and the todos on `open-todo`; Tab and Shift+Tab switch between them rather than closing it. Esc closes it once nothing is left to end, as does a press outside; each opener toggles to its own list, so the chord of the mode in front is the close. `conversation_tree::close` is the one close path.
