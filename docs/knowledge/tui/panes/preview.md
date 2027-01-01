---
title: The file preview
summary: The read-only file view: search, highlights, selection, click counting, and the once-per-line overlays the paint loop rests on.
refs: src/tui/panes/preview.rs, src/tui/file_highlights.rs, src/tui/panes/markdown_view.rs, FilePreviewComponent, PreviewView, MultiClick, line_overlays, overlay_interval, segment_end, paint_line_segment, expand_tabs, width_at, TextSearch, SearchBar, match_colors, FileHighlights, TextMark, LineRange, marker_bg
---

`src/tui/panes/preview.rs` is the file reader: line-number gutter, wrapped at the pane width, `/` `?` regex search (`n`/`N`), highlights, symbol overlays and text selection. The search is a `SearchBar` (`tui/search_bar.rs`), shared with a commit's diff: the input, the committed `TextSearch` and its error. Esc while typing closes the input and keeps the committed search, Ctrl+C clears the input, Ctrl+D closes an empty one, and `match_colors` gives both windows the theme's `ui.cursor.match` for a match and its selection color for the current one.

**Two views, one window.** `PreviewState::view` (`PreviewView`, saved in the pane record) is `Source` or `Rendered`, set only when not the file's default (`.md`/`.markdown` open `Rendered`). `m` toggles it, keeping the same text on top. Rendered is `render_markdown`/`markdown_mouse` over `MarkdownView` (see `tui/panes/report`), cached in `PreviewState::rendered` keyed on `path@FileData::revision`. Search keys switch to source first. Rendered has no gutter, symbol overlays or double-click.

**Two kinds of highlight** (`FileHighlights`): `lines` (`LineRange`, 1-indexed inclusive, never moved by an edit) and `text` (`TextMark`: optional byte range `at` plus quote). Source drags and `:highlight` edit only `lines`; rendered drags are word-precise and edit only `text`. Both views paint both on `marker_bg` (`rendered_marks` maps lines to bytes). The title lists line ranges (a click scrolls to one); rendered, it also counts marks, unplaced as lost: `[3-5 · 2 marks, 1 lost]`.

On a modified or created file and on restore, `file_highlights::reanchor` keeps a mark whose slice equals its quote, else moves it to the occurrence nearest its old start (the first, if unplaced), else leaves it unplaced (`at: None`): a branch switch or a missing file loses nothing. Overlapping or touching placed marks merge. Unplaced marks are not painted and no drag reaches them; `text_after_drag` carries them over.

`line_overlays` builds a line's overlays once, in priority order. `paint_line_segment` clamps byte ranges onto character boundaries.

**Tabs** are painted as spaces up to 4-column stops counted from the start of the screen row, because a terminal moves over a raw tab without painting the cells it skips. The file's text keeps them: selections, matches and highlights are byte offsets into it. Since a tab's width depends on its column, `paint_line_segment` takes the column it starts at and returns the one it ends at, and the row cutting (`segment_end`) and the click mapping measure with `width_at`, never `display_width`.

Closing the window drops its search bar and its layout. Source content is followed by `page_size - 1` blank rows, so `End` brings the last line to the top; a rendered file ends at its last row.
