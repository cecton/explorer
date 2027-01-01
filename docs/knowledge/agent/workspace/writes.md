---
title: Limiting where a turn can write
summary: `:writes`: the per-repository limit on where agent turns can write, when it is resolved, what stays writable, and what refuses a turn.
refs: src/write_scope.rs, WriteScope, src/agent/workspace.rs, writable, check_writes, tool_dirs, src/tui/panes/discussion/launch.rs, start_turn, writable_note, set_writes, src/config.rs, config_writable
---

`:writes` sets `AppState::writes`, a `WriteScope` saved in the session: `anywhere` (the default, no limit), `repository [dir...]` or `projects [dir...]`. It is a guard against mistakes and separate from trust (agent/trust), which decides whether a turn may run at all.

`projects` is saved as that choice, never as a path. `start_turn` resolves it with `WriteScope::directories` through `PathStyle::projects`, so a session follows a changed `config.kdl` at the next start of the app, while a listed directory stays the path the user typed. The `writable "<dir>"...` nodes of `config.kdl` (`AppState::config_writable`, kept as written) are added to every limited scope and never saved in the session. The command and the turn run the same check: `projects` must be configured, and every directory, listed or configured, absolute, present and outside `/tmp`, which a turn's private `/tmp` would hide. A missing one refuses rather than being skipped, which would hide a typo.

`workspace::writable` adds to those directories the git directory when it lies outside the root (a linked worktree could not commit otherwise) and `tool_dirs`: `~/.cargo/registry` and `~/.cargo/git` for downloads, and `~/.claude`, without which Claude Code runs but silently saves no session, so the next turn cannot resume it. That list is `TurnRequest::writable`, and `writable_note` names it to the agent and to the own loop's sub-agents. `prepare` then adds two paths the note leaves out: the node's directory, where background commands write their output, and the log file. `Sandbox::command` passes them all as `--rw` (core/sandbox), always with the root, since no `--rw` at all would mean no limit.

A limited turn never runs unprotected: `check_writes` refuses it before its node is made when the sandbox does not work here, and `Sandbox::in_place` returns an error in the same case. A compact turn has no tools and is not limited.

The MCP servers a turn starts run inside its sandbox and are limited with it; those Explorer starts for itself, and the terminals, are not.
