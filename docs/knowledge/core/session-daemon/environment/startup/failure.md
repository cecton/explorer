---
title: A failed environment and an end that was asked for
summary: How the daemon restarts the app with no source when its environment fails before the `loaded` marker, and why `--replace` during an evaluation is not read as a failure.
refs: src/session_daemon/daemon.rs, src/session_daemon/client.rs, failure_notice, app_command, end_running, connect_or_start, PID_TIMEOUT, RESTART_CODE
---

**A failed environment.** In `daemon::serve`, after the pump drained, an app that ran below a source (`Started::sourced`) and exited non-zero before the source said `loaded` (`Life::loaded`) is a source that failed, unless the code is `RESTART_CODE`. The daemon does not end the session: it starts the app again with no source (`app_command` with `failed`), and the notice built by `failure_notice` carries the exit code and the last three lines of the tail, without escapes and with only what a carriage return left showing. An app that crashes after `loaded` ends the session with its own code and tail, even before `ready`.

The socket and the attached client stay, so a picker switch to a broken flake, a first start and a `:restart` all land in Explorer, in that repository, with the error. A Ctrl-C during a slow evaluation lands there too, which skips the devshell. A failed source never falls through to the `fallback-command`: the wrong toolchain loaded quietly is worse than none with a notice. An app that fails again without a source ends the session as before.

**An end that was asked for.** nix exits 1 on SIGTERM while it evaluates, which would read as a failure. `end_running` removes the pid file before its signal, and the waiter records `ended` when the file is gone at the exit, so `--replace` during a slow first evaluation ends the session.

**No pid file yet.** The socket answers before the app's pid is written: `serve` binds it before `start_app`, which runs `app_command` (session file, `build_dir::for_root`) before the spawn, and a restart or a failed source leaves the same gap between one app's exit and the next one's spawn. `end_running` therefore polls for the pid file every 20 ms for up to `PID_TIMEOUT` (2 s) while the socket still answers, and only then gives up; a socket that stops answering meanwhile is a session already gone. A dead daemon's pid file is removed along with its socket in `connect_or_start`, so the wait never finds a stale pid.
