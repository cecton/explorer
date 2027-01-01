---
title: Editing todo items and drafts
summary: In-place edit of a todo block with the input line, comments, `d d` delete, and draft windows that create items.
refs: src/tui/panes/todo/edit.rs, TodoEdit, TodoDraft, TodoEditTarget, src/tui/app/input.rs, disarm_unfocused_todo_deletes, refresh_summaries
---

`edit.rs` changes an item from its window. `e` on the title, body or a comment, and `c` for a new comment, put a `TodoEdit` (an `InputLine`) in the window state. The summary is not editable: the summary model keeps it. The layout swaps that block's lines for as many blank rows as the input needs (`Layout::edit_at`) and `render` paints the input over them. Enter saves through the store as the user, Shift+Enter adds a line, Esc cancels; a refusal keeps the edit open and shows in the title row. A save or cancel ends with `refresh_summaries`.

A paste reaches the input as its own event, `InputEvent::BracketedPaste`, not as keys: `edit_event` and `draft_event` must forward it beside `InputEvent::Keyboard`, or it is dropped. Its line breaks go into the text and do not submit it.

`TodoEdit::original` is the text the edit started from. If the stored text differs at Enter (an agent updated it), the first Enter refuses with "changed since you started; Enter again to overwrite" (`warned`) and a second saves.

A selection and any drag end when an edit starts, and saving drops that part's highlights (stale byte offsets). `d` twice (`armed_delete`) deletes the comment under the cursor; a key or mouse action reaching the window disarms it (`take_armed_delete`, also called by the scrollbar), except a hover. Keys the window never sees disarm it in `src/tui/app/input.rs`: `disarm_unfocused_todo_deletes` clears windows not focused (all while a modal or the leader is active; a hover outside those does nothing), `disarm_all_todo_deletes` covers the after-agents cancel and global shortcuts. The status bar names the pending delete. Events cannot be edited or deleted.

`n` and `N` open a draft of a sub-item of the window's item, after or before the window (the panel's todo mode opens top-level drafts with the same keys): `AppState::todo_drafts`, no `todo_windows` entry, never saved. Enter on a blank draft does nothing; otherwise it creates the item as `todo` titled by the body's first line, then asks for a summary with that line as `from_title` (see the summary entry). Esc creates nothing.
