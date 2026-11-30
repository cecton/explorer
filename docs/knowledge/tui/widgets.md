---
title: Widgets: the drawing layer
summary: The drawing layer, what each widget is for, and how `Rendered`/`paint_rows`, `paint_row` and `text_row` share the painting of a row between panes.
refs: src/tui/widgets/mod.rs, src/tui/widgets/markdown.rs, Span, paint_row, row_pieces, Rendered, paint_rows, offset_at, src/tui/widgets/text_row.rs, src/tui/widgets/text_layout.rs, src/tui/widgets/input_line.rs, src/tui/widgets/fuzzy.rs, src/tui/widgets/title_row.rs, src/tui/widgets/contrast.rs, src/tui/widgets/scrollbar.rs
---

`src/tui/widgets/` is the drawing layer, and the only crate modules a widget may name are other widgets, `crate::tui::theme` and `util`. Nothing here knows about `AppState` or about a window: a widget is handed text, colors and a box and paints.

`markdown.rs` renders markdown into laid-out rows of styled spans, and each span keeps the byte offset it came from (`Span.src`), which is what lets a Discussion, a report or a commit's description map a click back to the text. `offset_at` is that map: the byte offset of the cell at a column, standing for the nearest cell of the text when the column is a marker or padding. Only strikethrough, task lists and tables are enabled.

`Rendered` is the layout cache and `paint_rows` the painter every markdown window shares. `Rendered::of` lays out again only when the width, the theme name or the `source` key moves; `source` names what the text came from, so a cache carried across a change of text is never reused. A Discussion keeps its own `DocCache` instead: four texts laid out separately, only the part a running turn changed re-wrapped.

`paint_row` is the row painter both the Discussion and `paint_rows` go through: the stripe behind the row, then each span at its column, stopping at the row's width. A marked range takes the mark's background, and `row_pieces` splits spans at those marks and only then. `text_row.rs` is the same for rows a pane spells itself: `paint_row` fills a row and paints its styled runs, `paint_runs` cuts them at a stop column.

`text_layout.rs` has the width, truncation and wrapping primitives. `input_line.rs` is the single-line editor. `fuzzy.rs` only paints matched runs. `title_row.rs` paints a title bar, `contrast.rs` keeps a repainted foreground readable, and `scrollbar.rs` is the bar of every window and of the conversation panel: it paints from a `Scroll` and a `Track`, and `takes` answers which events are its, a drag running to the next press when its release was lost.
