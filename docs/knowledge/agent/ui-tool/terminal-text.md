---
title: Reading terminal text
summary: How the ui tool reads and greps a terminal's text off the main loop, how styled mode encodes cells, and what the text cannot show.
refs: src/tui/ui_tool/terminal.rs, src/agent/ui_tool.rs
---

- **Terminal text** (`terminal.rs`) is read off the main loop, holding the pane's lock briefly because the PTY reader takes the same lock: a grep copies 1000 lines per lock and matches outside it. Line _n_ is found by scrolling back so it is the top row. Trailing blank rows are not counted, and `Void` cells (a wide character's second column) are skipped.
- **Styled mode** re-encodes each cell's style as a full SGR sequence (reset first), emitted when the style changes. OSC and cursor movement are not kept: the emulator keeps no raw bytes.
- **Limits**: soft wraps are not recorded, so a match across a wrapped row is missed. A selection exists only mid-drag, since releasing the button clears it. The caps are constants in `src/agent/ui_tool.rs`, stated in the description.
