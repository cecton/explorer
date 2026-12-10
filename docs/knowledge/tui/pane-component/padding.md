---
title: Which windows are padded, and how
summary: The one padding setting: which windows inset their text by it, where each one's scrollbar then sits, and which windows keep every column.
refs: src/tui/widgets/padding.rs, src/tui/pane_component.rs, text_padding, src/tui/panes/git_log/render.rs, split_detail, body_side, src/tui/panes/todo/mod.rs, text_columns, src/tui/panes/discussion/layout.rs
---

The one `padding` setting in `config.kdl` (`AppState::padding`) insets the text that is read as prose. `widgets::padding` turns it into space: `top` is the setting in rows, capped at a fifth of the rows, and `side` is twice it in columns, capped at a quarter of the width, so a small pane gives its padding up first. Every padded window uses these two functions.

- **Rendered markdown preview and report.** `PaneComponent` hands them a smaller box (`text_padding`): `top` rows down, `side` columns in at both sides, less the bar's column. Their `MarkdownView` geometry, page size and wrap width follow without the windows knowing about padding. Their bar starts at `top`, in the column inside the right padding. There is no bottom padding, so a line cut at the edge says there is more. A preview toggled to source keeps every column.
- **Discussion.** Pads its own bands (`tui/panes/discussion/bands`).
- **Git log.** Only the description is inset, by `side` (`body_side`), with a `top` gap above it (`split_detail`, dropped when the body would get no row). The header block and the help page stay full width, so the ref hit boxes of the `commit` row are measured from the pane edge; the body's columns are measured from `body_side`, and the wheel scrolls the description over its padding too. The list stays edge to edge.
- **Todo.** The cursor's two-column gutter sits in the left padding, or widens it when the padding is narrower (`text_columns`), so the text keeps the same space at both sides; the draft input takes the same columns. No top gap.

The source preview, commit diff, terminals, pickers and the conversation panel keep every column: code, dense lists and a PTY need them.
