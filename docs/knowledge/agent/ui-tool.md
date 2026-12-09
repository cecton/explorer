---
title: The ui tool
summary: The `ui` tool: how an agent reads the Explorer window that started its turn, why the main loop only snapshots, and the limits of terminal text.
refs: src/agent/ui_tool.rs, src/tui/ui_tool/mod.rs, src/tui/ui_tool/terminal.rs, UiHandle, Snapshot, src/signal.rs, src/tui/panes/discussion/launch.rs
---

Actions: `windows` (the window stack in order, each with an id like `terminal:3`, `file:<path>`, `log:1`, `commit:<short hash>`, `discussion:2`, `report:1` or `todo:4`, whether it is visible or focused, and a line on what it shows; plus any open modal and the selection being dragged), `read` (a terminal's `screen` as the user sees it, scrolled back if they scrolled, or numbered `lines` over scrollback plus screen, the last ones by default; a report's markdown) and `grep` (regex over one terminal, or every terminal in stack order). Other windows are refused, pointing at their tool.

- **Path of a call**: `privileged::serves` sends every `ui` call through the turn's socket. `UiHandle` (in `ToolContext` and `TurnRequest`) holds a callback that only the TUI fills, in `launch.rs`, with `tui::ui_tool::handle`; the agent layer never names a TUI type. Without it (a plain `mcp-serve`) the call is refused.
- **Main loop**: the callback checks the arguments, then sends `AppSignal::UiQuery`; the handler answers through a one-shot `Reply` with a `Snapshot`: ids, descriptions, the named report's markdown, and `Arc`s of the terminal panes. No terminal text is read there. The call gives up after 2 s.
- **Own conversation**: the handle captures the turn's node and `UiQuery` carries it, so a discussion window showing that node is marked `<- this turn` and one showing an ancestor `<- your branch`, the `conversation` tool's toc wording; the mark follows the node shown, not the window.
- **Terminal text** (`terminal.rs`) is read off the main loop, holding the pane's lock briefly because the PTY reader takes the same lock: a grep copies 1000 lines per lock and matches outside it. Line _n_ is found by scrolling back so it is the top row. Trailing blank rows are not counted, and `Void` cells (a wide character's second column) are skipped.
- **Styled mode** re-encodes each cell's style as a full SGR sequence (reset first), emitted when the style changes. OSC and cursor movement are not kept: the emulator keeps no raw bytes.
- **Limits**: soft wraps are not recorded, so a match across a wrapped row is missed. A selection exists only mid-drag, since releasing the button clears it. The caps are constants in `src/agent/ui_tool.rs`, stated in the description.
