---
title: Widgets: the drawing layer
summary: The drawing layer, what each widget is for, and how `Rendered`/`paint_rows` and `paint_row` share a laid-out markdown row between panes.
refs: src/tui/widgets/mod.rs, src/tui/widgets/markdown.rs, Span, paint_row, row_pieces, Rendered, paint_rows, src/tui/widgets/text_layout.rs, src/tui/widgets/input_line.rs, src/tui/widgets/fuzzy.rs, src/tui/widgets/fuzzy_picker.rs, src/tui/widgets/title_row.rs, src/tui/widgets/contrast.rs
---

`src/tui/widgets/` is the drawing layer, and the only crate modules a widget may name are other widgets, `crate::tui::theme` and `util`. Nothing here knows about `AppState` or about a window: a widget is handed text, colors and a box and paints.

`markdown.rs` renders markdown into laid-out rows of styled spans, and each span keeps the byte offset it came from (`Span.src`), which is what lets a Discussion or a report map a click back to the text. Only strikethrough, task lists and tables are enabled.

`Rendered` is the layout cache and `paint_rows` the painter every markdown window shares: the report window and a commit header hold a `Rendered` and repaint through `paint_rows`. `Rendered::of` lays out again only when the width, the theme name or the `source` key moves; `source` names what the text came from, so a cache carried across a change of text is never reused. A Discussion is not one of the callers: it lays out four texts separately, re-wraps only the part a running turn changed, and tags every line with its `DocPart`, so it keeps its own `DocCache` and calls `render` and `paint_row` directly.

`paint_row` is the row painter both the Discussion and `paint_rows` go through: the stripe behind the row, then each span at its column, stopping at the row's width. A marked range takes the mark's background, and `row_pieces` splits spans at those marks and only then.

`text_layout.rs` has the width, truncation and wrapping primitives everything else uses, and it is where a wide character is counted once. `input_line.rs` is the single-line editor with a cursor, scrolling, its own mouse selection and a double click. `fuzzy.rs` only paints matched runs; the ranking itself is `core/fuzzy`. `title_row.rs` paints a window's title bar or its input title, and `contrast.rs` keeps a repainted foreground readable.
