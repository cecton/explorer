---
title: The keymap
summary: Actions and bindings: the two tables, the config override by action slug, the two panel openers, and the actions that cannot be rebound.
refs: src/tui/keymap.rs, Action, Keymap, apply_overrides, focus_along, src/tui/app/input.rs, src/tui/command_line/mod.rs
---

`src/tui/keymap.rs` binds keys to `Action`s — what a key does, not which key does it — in two tables: the leader table and the global one. `config.kdl`'s `keybindings` block rebinds by the action's slug (`open-git-log`, `send-to-back`, …), so the dispatch in `src/tui/app/input.rs` resolves a key to an action and no shortcut is hardcoded at a call site. Rebinding replaces that action's key in every table it appears in (most actions are only in the leader table), and the special slug `leader` sets the leader key itself. An unknown slug or an unparsable key fails startup rather than being ignored.

Each leader key that opens a window has a `Before` twin that opens it before the focused column (see `tui/focus`): `open-git-log`/`open-git-log-before` (`g`/`G`), `open-conversations`/`-before` (`c`/`C`), `open-todo`/`-before` (`t`/`T`) and `open-terminal`/`-before` (Enter/Shift+Enter). A shifted letter arrives as the capital with no modifier, so `G` is a plain key; Shift+Enter carries the shift modifier. The dispatch sets `open_side` for a twin and then runs its forward twin's arm. The theme picker has no key: the `:theme` command opens it.

The panel has two openers, one per list: `open-conversations` (`c`, the Chat key) and `open-todo` (`t`). Each passes its `TreeMode` to `conversation_tree::open`, so a key always shows its own list whatever was shown last. The panel takes every event while it is open, so the chord cannot be resolved by the dispatch: `leader_chord` resolves the leader key itself and answers which of the four actions (the openers and their twins) it found, and `take_chord` closes the panel when the chord belongs to the mode in front and switches to the other list otherwise, leaving a mode busy with a `/` input or a todo picker alone, as Tab does; only a chord that closes or switches sets the side from it, so a no-op chord leaves the open panel's side alone. Every other key is swallowed.

`focus-next` and `focus-prev` (Tab and Shift+Tab) are the exception to "no call site is hardcoded": `PaneManager::focus_along` walks the whole window stack, on screen or not, and scrolls onto where focus landed, stopping at either end rather than wrapping. `apply_action` is their one body, shared by both tables.

The leader key defaults to Alt+backtick. Pressing it again while a terminal is focused grabs it, so `GrabTerminal` and `DismissLeader` are not rebindable and have no slug.

The tables are `Vec<(KeyPress, Action)>` scanned linearly, because `KeyPress` does not implement `Hash`. `hint` renders a key the way the status bar spells it, and `leader_pair` a key and its twin together (`g/G`).
