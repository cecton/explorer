---
title: The keymap
summary: Actions and bindings: the two tables, the config override by action slug, and the two actions that cannot be rebound.
refs: src/tui/keymap.rs, Action, Keymap, apply_overrides, focus_along, src/tui/app/input.rs
---

`src/tui/keymap.rs` binds keys to `Action`s — what a key does, not which key does it — in two tables: the leader table and the global one. `config.kdl`'s `keybindings` block rebinds by the action's slug (`open-git-log`, `send-to-back`, …), so the dispatch in `src/tui/app/input.rs` resolves a key to an action and no shortcut is hardcoded at a call site. Rebinding replaces that action's key in every table the action appears in (most actions are only in the leader table), and the special slug `leader` sets the leader key itself.

`open-conversations` is bound in the leader table only (`c`): it opens the conversation panel, and the same chord closes it again. The panel takes every event while it is open, so the chord cannot be resolved by the dispatch: `conversation_tree::handle` resolves the leader key itself (`leader_chord`), closes on the `open-conversations` action and swallows every other key of a chord. Tab, Esc once no filter is left, and a press outside close it too.

`focus-next` and `focus-prev` (Tab and Shift+Tab by default) are the exception to "no call site is hardcoded": `PaneManager::focus_along` walks the whole window stack, not only the panes on screen, and scrolls the view by columns onto where focus landed, stopping at either end rather than wrapping. `apply_action` in `src/tui/app/input.rs` is their one body, shared by the leader and the global tables.

The leader key defaults to Alt+backtick. Pressing it again while a terminal is focused grabs that terminal, so `GrabTerminal` and `DismissLeader` are deliberately not rebindable and have no slug. An unknown slug or an unparsable key fails startup rather than being ignored.

The tables are `Vec<(KeyPress, Action)>` scanned linearly, because `KeyPress` does not implement `Hash`. `hint` renders a key the way the status bar spells it.
