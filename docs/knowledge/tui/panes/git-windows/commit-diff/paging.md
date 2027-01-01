---
title: How the commit diff wraps its rows and measures a page
summary: How the commit diff wraps lines and headers, and how it counts its page.
refs: src/tui/panes/commit_diff_pane.rs, src/tui/panes/diff_view.rs, wrap_indented, wrap_runs, paint_diff, CommitDiffPaneComponent
---

The diff window paints wrapped rows and measures its page in logical rows rather than screen rows. `wrap_indented` wraps a line (indent 1); `wrap_runs` wraps a header as one string (indent 2), cutting its styled runs per row. Side by side each half wraps to its own width and the pair, one logical row, is as tall as the taller (`pair_rows`). Each screen row records its `DiffRow` in `hits`, so any header row toggles it. A page is the rows `paint_diff` painted, minus a cut last one unless alone, plus the blank rows under the list's end, so it is the pane wherever the list ends; `shown` counts the cut one too.
