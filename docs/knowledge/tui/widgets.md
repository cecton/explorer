---
title: Widgets: the drawing layer
summary: The drawing layer, what each widget is for, and how `Rendered`, `paint_row` and `text_row` share the painting of a row between panes.
refs: src/tui/widgets/mod.rs, src/tui/widgets/markdown.rs, Span, paint_row, row_pieces, Rendered, offset_at, src/tui/panes/markdown_view.rs, src/tui/widgets/text_row.rs, src/tui/widgets/text_layout.rs, src/tui/widgets/input_line.rs, src/tui/widgets/input_box.rs, src/tui/widgets/fuzzy.rs, src/tui/widgets/title_row.rs, src/tui/widgets/contrast.rs, src/tui/widgets/scrollbar.rs, src/tui/widgets/padding.rs
---

`src/tui/widgets/` is the drawing layer: a widget may name only other widgets, `crate::tui::theme` and `util`, never `AppState` or a window. It is handed text, colors and a box and paints.

`markdown.rs` renders markdown into rows of styled spans, each keeping the byte offset it came from (`Span.src`), so a click maps back to the text. `offset_at` is that map, standing for the nearest text cell when the column is a marker or padding. Only strikethrough, task lists and tables are enabled. `render_inline` is for a one-run text such as a todo title: it keeps only inline events, and text that parses as a block is shown as typed.

`Rendered` is the layout cache markdown windows share; `Rendered::of` lays out again only when the width, the theme name or the `source` key moves. A window showing one text (a report, a rendered markdown file) paints it through `MarkdownView` (`src/tui/panes/markdown_view.rs`, a pane module since it holds the drag). A Discussion keeps its own `DocCache`: four texts laid out separately, only the part a running turn changed re-wrapped.

`paint_row` paints one row for the Discussion, the todo window, a commit's header and `MarkdownView`: the stripe, then each span at its column, stopping at the row's width; `row_pieces` splits spans at marked ranges. `text_row.rs` does the same for rows a pane spells itself.

`text_layout.rs` has width, truncation and wrapping. `input_line.rs` is the single-line editor, `input_box.rs` the labelled box around one, `fuzzy.rs` paints matched runs, `title_row.rs` a title bar, and `contrast.rs` keeps a repainted foreground readable. `padding.rs` turns the `padding` setting into a reading window's insets (`tui/pane-component/padding`). `scrollbar.rs` is the bar of every window and of the conversation panel: it paints from a `Scroll` and a `Track`, and `takes` answers which events are its. `Scroll` is the app's one scroll type; `max_offset` is the furthest offset, which `scroll_to`, `clamp` and `at_end` measure against.
