---
title: Startup and subcommand dispatch
summary: The subcommands and the order in which `main` and `run` do their work, from argv to the event loop.
refs: src/main.rs, src/cli.rs, print_ignoring_broken_pipe, parse_args, src/session_daemon/mod.rs
---

`main` reads `argv[1]` and dispatches `sandbox-exec`, `sandbox-child` and `session-daemon` before the tokio runtime exists: `unshare` into a user namespace refuses once a thread has been started, and the session daemon owns a pty and its own threads. Everything else runs inside the multi-thread runtime, in `run`.

`run` parses `src/cli.rs` arguments, installs the log file when `--log-file` is given, and dispatches the subcommands in the order that lets each fail clearly: `agent` (the own agent loop in a child process) needs nothing, `mcp-serve` resolves the repository root before `find_git_root` would panic on one, `--scan` prints a report, `fmt-md` formats markdown. Then it loads the config and applies its keybindings to the keymap, exiting 1 with the message when either fails. This comes before the attach on purpose: a session started on a broken config dies at startup, which costs a daemon and maybe a nix evaluation before the error shows, and a typo blocks reattaching too until it is fixed. The app the daemon starts goes through the same strict check, since a picker switch or `:restart` starts one with no client check. Then, unless `Args::standalone`, it attaches to the repository's background session (see core/session-daemon) and exits with its code; when there is no terminal it carries on standalone. Only then does it spawn a thread that runs the sandbox check and sweeps stale agent workspaces, build the theme, and load, in parallel and before anything is painted, every file of the repository (into an `ArcSwap`), the conversation tree and the todo store. It then builds the `AppState`, applies the saved session and hands over to `tui::app::run`, whose startup reconciles the restored windows with the loaded tree and todos, so no screen ever sees them empty.

`print_ignoring_broken_pipe` is why `explorer --scan | head` is not an error.
