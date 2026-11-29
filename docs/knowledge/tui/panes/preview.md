---
title: The file preview
summary: The read-only file view: search, highlights, selection, click counting, and the once-per-line overlays the paint loop rests on.
refs: src/tui/panes/preview.rs, FilePreviewComponent, ClickTracker, line_overlays, overlay_interval, segment_end, paint_line_segment, TextSearch
---

`src/tui/panes/preview.rs` is the file reader: a file's text with a gutter of line numbers, read-only, wrapped at the pane width. It carries the marks that make reading work — `/` and `?` search by regular expression with `n`/`N` between matches, line highlights, symbol highlight overlays and text selection.

The search is not the preview's alone: `TextSearch` (`tui/state`) holds the pattern, the regex, the direction and the current match, and its `step` picks the next one out of a `(line, start, end)` list, wrapping around. Both the preview and a commit's diff keep one, so `n` and `N` behave the same in both; only where each finds its matches differs.

`Shift`-drag adds a highlight range, `Ctrl`-drag removes one, a plain drag selects text. A click on the title bar scrolls to the highlight range under it without selecting it; a single click selects the word, a triple click the line, and a double click toggles a symbol highlight. Clicks are counted per cell with a 300 ms window: the component keeps a `ClickTracker` rather than asking the terminal.

The paint loop has one shape worth keeping. Symbols are gathered once per frame, and a line's overlays are built once per line in `line_overlays`, in priority order — symbols, then search matches, then the selection — because `overlay_interval` lets a later one win on the same bytes. The sub-rows of a wrapped line are then walked with a byte cursor (`segment_end`: a byte count on an ASCII line, `fit_end` on any other), never by re-running the search over each sub-row: that was the quadratic case. `paint_line_segment` takes line-local byte ranges and clamps them onto character boundaries before slicing, since a highlight made before an external edit can name the middle of a character.

Closing the window drops its search, its input and its error, and keeps the highlights: notes the user left, saved with the session. The content is followed by `page_size - 1` blank rows, so `End` brings the last line to the top.
