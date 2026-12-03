---
title: The todo window
summary: The todo window: the blocks it lays out, the block cursor, markdown for the body and comments, selection and highlights, and how it is saved.
refs: src/tui/panes/todo/mod.rs, src/tui/panes/todo/document.rs, src/tui/panes/todo/selection.rs, TodoPart, TodoComponent, TodoWindowState, PaneEntry, TodoHighlights, TextPrint, prune_highlights
---

`src/tui/panes/todo/` shows one item of the personal todo list as a window (`Window::Todo(id)`, the item in `AppState::todo_windows`). Opening an item already shown focuses its window; the window is saved with the session (`PaneEntry::Todo`) and closed by `todos_changed` once a loaded list no longer holds its item (a deleted one). `i` opens a conversation prefilled to investigate the item; `s` and `p` open the panel in todo mode with its status or priority picker open (`TodoComponent::open_picker`). Editing and new items are in the editing entry, the summary model in the summary entry.

`document.rs` builds the `Layout`: the title (bold inline markdown, `render_inline`) and a header card on `theme.ui.prompt` (dates with the id flush right in the accent color, status and priority with its reason, the parent if any), the body as markdown, a row per child and per linked conversation, then the log oldest first. The summary is not shown. The card's values are `Layout::fields`: a click copies one (`TodoComponent::copy_field`). The cache key is the store's and tree's revision, the width, the theme name and the edit under way.

Blocks (title, body, each child, node and log entry, `NewComment`) are named by id so the cursor stays put when lists change. `Up`/`Down` and `j`/`k` move it, a press moves it to the block under it, `Enter` opens a child or linked conversation. `GUTTER` columns carry a `CURSOR_BAR` (`│`, the frame's line) in `theme.ui.cursor` on the cursor block's own rows (`Layout::bar_of`), not on the blank spacer after it that `Layout::blocks` counts for clicks and scrolling.

`selection.rs` mirrors the conversation window on `TodoPart` (title, body, log entry) and `SelPoint::Todo`: a plain drag selects and copies on release, Shift and Ctrl drags add and remove highlights. Highlights (`AppState::todo_highlights`, in the session) keep a `TextPrint` of each part; `todos_changed` prunes parts whose text changed.
