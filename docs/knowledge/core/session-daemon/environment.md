---
title: Per-repository environment of a session
summary: How the daemon runs a session's app inside the repository's environment (flake devshell, session override, config fallback), and what a failed one does.
refs: src/environment.rs, src/session_daemon/daemon.rs, src/session_daemon/mod.rs, src/tui/session.rs, src/config.rs, src/tui/command_line/commands.rs, EnvironmentOverride, SessionEnvironment, session_environment, resolve, choose, EnvironmentSettings
---

A session's app must run inside its repository's devshell whatever started the daemon: a picker switch (`<leader>s`) or a restart after the daemon died has no shell inside that devshell to inherit from. So the daemon runs the app _inside_ the environment command rather than copying variables out of it: a process cannot enter a devshell after it started.

`environment::resolve` returns the app's command line, `environment::choose` picking what to run (first match wins):

1. The session file's `environment` (`EnvironmentOverride`, `serde(default)`): `none` runs the app as it is, `{"command": "..."}` is a prefix. Set from the command line with `:env auto|none|<command>` (`set_environment`).
2. `auto` and a `flake.nix` in the root: `nix develop --command` (with `--profile <dir>/devshell` when there is a per-repository directory), but only when the session is `trusted`, since the flake's evaluation and `shellHook` are code from the repository. An untrusted flake is skipped with a notice.
3. `environment { fallback-command "..." }` in `config.kdl` (`EnvironmentSettings`). The block refuses unknown keys, since a misspelled one would silently load nothing.
4. Nothing: the daemon's own environment.

A command is a prefix, not a whole command line: `Source::prefix` runs it through `sh -c '<line> "$@"' sh` so its quoting and its own `$@` work, and the app's program and arguments follow it. What the app inherits through it (temp variables cleared, `SHELL` set to the login shell) is core/session-daemon/environment/wrap.

nix's messages show on the pty while it evaluates. Which pid the daemon signals, and what it does when the source fails (it never falls through to the next rule), is core/session-daemon/environment/startup. Notices reach the app as `environment::NOTICE_VAR`.
