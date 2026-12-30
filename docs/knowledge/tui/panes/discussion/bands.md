---
title: The Discussion window's bands and padding
summary: How a Discussion splits its rows: the fixed prompt, the scrolling body with its own scrollbar, the wrapped status, the input, and the padding geometry.
refs: src/tui/panes/discussion/layout.rs, src/tui/panes/discussion/paint.rs, src/tui/panes/discussion/mod.rs, src/tui/widgets/padding.rs, src/tui/widgets/scrollbar.rs, src/tui/pane_component.rs, Bands, PartMarks, doc_row, scrollbar_track, body_start
---

A Discussion paints four bands, top to bottom: the **prompt**, fixed under the title bar; the **body** (thinking, work log, reply), the only band that scrolls; the **status line**; and the **input**. `layout.rs` computes them in `lay_out`, as a `Bands`, and `paint.rs` holds a painter for each of the first three (`paint_prompt`, `paint_body`, `paint_status`); the input's ground is one `text_row::fill_rows` in the render, which the draft paints over. The render mirrors a running turn's reply first (`refresh_from_turn`), lays the document out once and hands the same `Doc` and `PartMarks` (the selection in progress or the node's highlights, never both) to the painters.

**Padding.** `padding` in `config.kdl` (`AppState::padding`) is the number of rows in each gap: under the prompt, above and below the status, and under the input down to the window edge. There is no gap above the prompt. The side and the gap come from `widgets::padding` (`side`, `top`), shared with the other padded windows; a gap is capped against the rows left after the input, so a small pane loses its padding first.

**Allocation.** The input goes first, its height rule unchanged, measured at the band width. The status is wrapped and takes at least one row, up to half of what is left. The prompt takes up to half of the rest once its gap is taken out. The body gets the remainder, possibly zero. A band cut short ends its last row with `…` (`ellipsized`); the prompt's `…` has no source offset, so no highlight paints it. Without a prompt, its gap goes too and the body starts at the title bar.

**Columns.** Every band is `width` columns wide, inset by `side`. All text is wrapped at `width - 1`, because the band's last column is the body's scrollbar. `scrollbar_track` hands `PaneComponent` the body's top row, its rows, and `pane_width - side` as the track's `cols`, so the bar sits in that last column, exactly as tall as the body.

**Fixed prompt.** The prompt stays section 0 of the same `Doc`, with no blank line after it. `document::body_start` is where the body begins. Scroll offset, page size and scroll max all count body rows only: body row `k` is document row `body_start + scroll + k`. `Bands::doc_row` maps a pane row to the prompt's rows or, through the scroll, to the body's; `locate` uses it, so selection offsets are unchanged.
