---
title: The report window
summary: The read-only markdown window that holds a generated report, saves nothing, and re-wraps only when the width or the theme moves.
refs: src/tui/panes/report_pane.rs, src/tui/panes/markdown_view.rs, ReportComponent, MarkdownView, MouseOutcome
---

`src/tui/panes/report_pane.rs` is a window that shows markdown to read and copy, and nothing else: no input, no model, nothing saved. A report lives in no node and leaves nothing behind when it closes, which is what lets the command line's `scan` show its findings without them becoming a document.

The laid-out lines are a `widgets::markdown::Rendered` kept with the window, so a window moved to another pane slot is not laid out again, and a frame at the same width and theme does not render it again. A new report starts with no cache; a resize or a theme change throws it away, and the cache counts its renders so a test can show it is not laid out again per frame.

Selection, copy and painting come from `MarkdownView` (`src/tui/panes/markdown_view.rs`), shared with the rendered view of a markdown file in the preview and the commit body of a git log. Its `mouse` takes a press, drag or release and answers a `MouseOutcome` — whether it took the event, the ranges a highlight drag makes, the text to copy — so a window only stores the edited highlights and copies. A plain drag selects word by word as a `SelPoint::Markdown` offset into the markdown source and copies it on release, so the copy is the source (`**bold**` keeps its asterisks). A report has no highlights (`marks` is `None`): Shift and Ctrl select like a plain drag.
