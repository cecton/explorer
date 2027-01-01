---
title: The document and its offset helpers
summary: The wrapped texts of a window and the helpers that map a screen position to a byte offset in one of them, shared by the Discussion, the todo window and the markdown views.
refs: src/tui/document.rs, Doc, DocLine, locate, locate_in, drag_span, add_range, remove_range, push_wrapped, push_typed
---

`src/tui/document.rs` is the wrapped text of a window that shows several texts, and the helpers that turn a screen position into a byte offset in one of them. It is generic over `P`, the type that names which text a line belongs to, so each window picks its own: `DocPart` for a Discussion, `TodoPart` for a todo item. A markdown view (`panes/markdown_view.rs`) holds one text as plain `MdLine`s, not a `Doc`, and finds its offsets through `locate_in`, the row-without-text rule `locate` is built on.

A `Doc` is a list of sections, each laid out on its own, in the order the window shows them. Each section is the lines of one text, and `refresh` recounts the row each starts at after a section was rewritten. A window re-wraps in a section what changed and leaves the rest alone. The Discussion keeps the cache that decides this (`DocCache` in `panes/discussion/document.rs`); it names its four sections by index.

A `DocLine` carries `part`, the text the line shows a piece of, and spans whose `src` is a byte offset in that text, not a screen cell. A row without text — the blank line between two texts, a heading — has no part of its own.

A tab of text shown as typed (`push_wrapped`, and the code blocks and block HTML of `widgets/markdown.rs`) becomes a span of spaces up to its 4-column stop, made by `push_typed`. That span has no `src`, as the source does not hold those spaces, so the text around it keeps its offsets and a copy still holds the tab. A click on a tab lands on the character before it, or after it when it starts the row, and a selection is painted over it only when the text on both sides of it in the row is selected.

`locate` maps a row and a column to the part and offset under it; a row without text stands for the end of the text above it, or else the start of the one below. `drag_span` keeps a drag inside the text it began in, reaching that text's start or end when the mouse leaves it. `word_at` and `slice_of` back the click and the copy. `dragged_ranges` picks `add_range` or `remove_range` for a Shift or Ctrl highlight drag, and both merge or split the ranges they are given; `add_range` also merges a file's text marks when they are re-anchored (`src/tui/file_highlights.rs`).

The file knows nothing of selection state or of which window is asking: `src/tui/selection.rs` holds the selected points, and each window's own module holds the drag.
