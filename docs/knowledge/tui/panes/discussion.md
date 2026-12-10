---
title: The Discussion window
summary: A node open as a window: the texts it lays out and their cache key, what Enter and Esc mean, the queue, and why a launch is refused.
refs: src/tui/panes/discussion/mod.rs, src/tui/panes/discussion/document.rs, DocCache, src/tui/panes/discussion/launch.rs, TurnKind, Refusal, src/tui/panes/discussion/queue.rs, src/tui/panes/discussion/status.rs, src/tui/panes/discussion/selection.rs
---

`src/tui/panes/discussion/` is one node of the tree, open as a window: the prompt, the thinking, the work log and the reply, then a status line and an input for the next prompt. How its rows are shared between them is in `tui/panes/discussion/bands`.

`document.rs` lays the four texts out, each in a section of its own of the shared `Doc` (see `tui/document`), so a running turn re-wraps only the text that changed. `DocCache` remembers the width and lengths of the four texts and the **theme name**: every span carries its render color, so keying only on width and lengths left an open window painting the old theme. `mod.rs` maps a screen position to a part and offset through `document::locate`; `selection.rs` keeps the drag and decides whether it still stands — a replaced text, another work log entry, or a text that left the screen all leave offsets naming text the user never saw. `launch.rs` decides what sending means: a `TurnKind` (`Prompt` in a mode, `NoSystemPrompt`, `Compact`, `Continue`, `Update`), a replay, and whether a node resumes rather than starting a child. `queue.rs` holds the prompts that had to wait; one whose quota is used up waits until the reset, released by the tick. `status.rs` is the status line.

Enter sends the draft; an empty one sends nothing. A plain message to a `Failed` or `Cancelled` node (never a compact node) resumes that turn instead of starting a child, because the reasoning on disk is what the message builds on; `/continue` does the same with nothing to add. A slash command keeps its own meaning. Esc takes back a queued prompt, or cancels the running turn (a first Esc only takes back a message the turn has not read yet).

A launch can be refused, and `Refusal` says why: the repository is not trusted yet, the working tree is dirty, the parent node is still running or is not complete enough to build on, another turn holds the repository, the model's quota is used up, or the endpoint has no token. A refused window is left as it was.
