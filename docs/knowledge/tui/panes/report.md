---
title: The report window
summary: The read-only markdown window that holds a generated report, saves nothing, and re-wraps only when the width or the theme moves.
refs: src/tui/panes/report_pane.rs, ReportComponent
---

`src/tui/panes/report_pane.rs` is a window that shows markdown to read and nothing else: no input, no model, nothing saved. A report is not part of the conversation, so it lives in no node and leaves nothing behind when it closes — which is what lets the command line's `scan` show its findings without them becoming a document.

The laid-out lines are a `widgets::markdown::Rendered` kept with the window, so a window moved to another pane slot is not laid out again and a frame at the same width with the same theme does not render it again. A new report starts with no cache, since its text replaced the old one; a resize or a theme change throws the cache away, and the cache counts its own renders so a test can show it is not laid out again per frame.
