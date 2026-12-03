---
title: Widgets: the drawing layer
summary: The drawing layer, what each widget is for, and how `Rendered`/`paint_rows`, `paint_row` and `text_row` share the painting of a row between panes.
refs: src/tui/widgets/mod.rs, src/tui/widgets/markdown.rs, Span, paint_row, row_pieces, Rendered, paint_rows, offset_at, src/tui/widgets/text_row.rs, src/tui/widgets/text_layout.rs, src/tui/widgets/input_line.rs, src/tui/widgets/input_box.rs, src/tui/widgets/fuzzy.rs, src/tui/widgets/title_row.rs, src/tui/widgets/contrast.rs, src/tui/widgets/scrollbar.rs
---

`src/tui/widgets/` is the drawing layer: a widget may name only other widgets, `crate::tui::theme` and `util`, never `AppState` or a window. It is handed text, colors and a box and paints.

`markdown.rs` renders markdown into rows of styled spans, each keeping the byte offset it came from (`Span.src`), so a Discussion, a report or a commit's description can map a click back to the text. `offset_at` is that map, standing for the nearest text cell when the column is a marker or padding. Only strikethrough, task lists and tables are enabled. `render_inline` is for a one-run text such as a todo title: it keeps only inline events, and text that parses as a block (list, heading, quote, several paragraphs) is shown as typed.

`Rendered` is the layout cache and `paint_rows` the painter markdown windows share. `Rendered::of` lays out again only when the width, the theme name or the `source` key moves. A Discussion keeps its own `DocCache`: four texts laid out separately, only the part a running turn changed re-wrapped.

`paint_row` paints one row for the Discussion and `paint_rows`: the stripe, then each span at its column, stopping at the row's width; `row_pieces` splits spans at marked ranges. `text_row.rs` does the same for rows a pane spells itself (`paint_row`, `paint_runs`).

`text_layout.rs` has width, truncation and wrapping. `input_line.rs` is the single-line editor, `input_box.rs` the labelled box with rounded corners around one that may carry a tag at its right (the theme and model pickers' queries), `fuzzy.rs` paints matched runs, `title_row.rs` a title bar, and `contrast.rs` keeps a repainted foreground readable. `scrollbar.rs` is the bar of every window and of the conversation panel: it paints from a `Scroll` and a `Track`, and `takes` answers which events are its. `Scroll` is the app's one scroll type (windows, the panel, a git log's description); `max_offset` is the furthest offset, which `scroll_to`, `clamp` and `at_end` measure against.
