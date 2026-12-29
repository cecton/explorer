---
title: `after-agents`
summary: The one-shot command that runs when the agents are done: its three states, the countdown that cancels it, and how it is replaced or killed.
refs: src/tui/after_agents.rs, src/session_daemon/turn_marker.rs, AfterAgents, Scope, TurnMarker, cancel_on_input, Group
---

`src/tui/after_agents.rs` is the command that runs once the agents are done: `after-agents <command>` keeps one for later, and when a turn has run and, in every Explorer app, nothing runs or is queued, it runs in the background, with no terminal and no focus change, so it cannot ask for input.

It has three states: pending, counting down (a deadline of `grace-seconds`, 5 by default, during which a key press or paste is consumed and cancels it, and a mouse event only cancels), and running. A turn starting or being queued during the countdown reverts the command to pending, so it is armed again when the queue next empties. The command is one-shot and kept in memory only: a new `after-agents` replaces the pending one, a bare `after-agents` clears it, and a running command is killed when it is replaced or cleared, or when Explorer exits.

The command runs in its own process group through `sh -c`, and the group guard kills the whole group on drop, so a replaced command leaves no children behind. `%` placeholders are filled in when Enter is pressed, as in `!`, and an alias stands for a command with what is typed after it appended.

Scope: by default it waits for every app (`Scope::All`); `after-agents --here <command>` waits for this one (`Scope::Here`). Each app publishes its running plus queued turn count in `<runtime dir>/explorer-<uid>/<repo-hash>-<pid>.turns` (`src/session_daemon/turn_marker.rs`), refreshed on the 1s tick and removed on drop. `busy_others` counts the other markers with a count above 0, ignores unreadable ones and deletes those of dead pids; it is only read while an `All` command is set, cached in `AfterAgentsState::other_busy_apps`. A pending command arms once it has seen a busy scope (`seen_busy`) and the scope turns idle, so a turn ending in another session also arms it. It runs in the session that holds it, and only input there cancels. The status bar shows `after-agents (n)` while pending on `All` with n busy apps; the command-line hint names the scope.
