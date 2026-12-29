---
title: Restarting a session's app
summary: How `:restart` starts the app again with its environment loaded again, on the same terminal, and what a restart costs.
refs: src/session_daemon/daemon.rs, src/session_daemon/mod.rs, src/tui/app/mod.rs, src/tui/command_line/commands.rs, restart, RESTART_CODE, restart_requested, start_app, DRAIN_GRACE
---

The environment is loaded once per app start, so a change to it (a `:trust`, an `:env`, an edit to the flake) needs a new app. `:restart` (`run_restart`) asks for one without leaving the terminal. A flake edited since the start is announced once (core/session-daemon/environment/restart/flake-change). What refuses a restart, and when `:trust` restarts on its own, is core/session-daemon/environment/restart/blockers.

`restart` sets `AppState::restart_requested` and sends the main loop's `Exit`, the same signal a signal handler sends. `tui::app::run` saves the session on its way out and returns `RESTART_CODE` (75, `session_daemon::RESTART_CODE`) when that flag is set; `main` turns a non-zero code into `process::exit`.

In `daemon::serve` the exit code decides: any other code ends the session (`end_session` removes the socket, sends `Exited` and returns the code), except an app below a source that exits non-zero before the source said `loaded`, which starts again with no source and a notice (core/session-daemon/environment/startup/failure). `RESTART_CODE` keeps the listening socket and attached client, drops the dead `Pane` and old output tail from `Shared`, and calls `start_app` again, which reads the session file afresh (`app_command`) and opens a new pty at the size the client last asked for (`Shared::size`, since a client that attaches while no app runs has nothing to resize yet). A client that attaches or resizes while that pty is being opened finds no pane either, so `start_app` reads `Shared::size` again under the pane lock that stores the pane and resizes the pty if it changed.

**The old pump.** `serve` waits at most `DRAIN_GRACE` (500 ms) for the old app's pump to reach the end of its pty. A child that survives the app's hangup (`nohup`, `setsid`, a trapped `HUP`) keeps that pty open, and its pump with it. So a restart bumps `Shared::generation` before it drops the pane: each pump keeps the generation it was started under and, once it has moved on, keeps reading (so the child never blocks) but drops everything, output, tail, detach and switch alike. Per-app state added to `Shared` later belongs behind the same check. A piece checked just before the bump can still go out just after it: at most one read.

`explorer --replace` starts a whole new session instead, which re-execs the daemon; that is why `:restart` exists beside it.
