---
title: The app's ready handover and the source's loaded marker
summary: How the app reports its own pid with a `ready` command, and how the wrapper's `loaded` marker tells a failed environment from an app that crashed.
refs: src/session_daemon/daemon.rs, src/session_daemon/mod.rs, src/session_daemon/client.rs, src/environment.rs, src/main.rs, ready_sequence, parse_ready, LOADED_WRAPPER, LOADED_COMMAND, NOTICE_VAR
---

The daemon spawns the source, not the app: `nix develop --command`, or `sh -c '<line> "$@"'` for a command. Most of them exec down to the app, but a compound fallback line (`cd x && nix develop ...`) leaves `sh` as the pty's child. So the app says who it is: once `run` has set up its log file, `main` sends the private OSC `ready;<pid>` (`session_daemon::ready_sequence`, its own `std::process::id()`) when `cli::in_session`. `CommandScanner` cuts it out as `Piece::Ready` (`parse_ready` takes decimal digits only, never `0`), and the pump writes that pid to the pid file and to `Pane::pid`. SIGWINCH on attach, the `OtherBuild` refusal's pid and `--replace` then reach the app through any wrapper. Until `ready`, they use the spawned pid.

`environment::wrap` puts `LOADED_WRAPPER` (`sh -c 'printf <OSC loaded>; exec "$@"'`) between the source and the `env` that runs the app. A source runs what follows it only once it has succeeded, so the OSC `loaded` (`session_daemon::LOADED_COMMAND`, cut out as `Piece::Loaded`) means the environment is in place. From then on an exit belongs to the app, even one before `ready`, such as a crash during startup. `ready` alone could not tell that crash from a failed source.

Each start has a `Life` shared by its pump and its waiter thread: `loaded`, `exited`, and `ended`. A `ready` read after the exit (the pump lags the waiter) writes no pid file for a dead process. The waiter clears `Pane::pid` under the same lock when it records the exit, so SIGWINCH never reaches a reused pid.

What `loaded` decides when the source fails, and when an end was asked for, is core/session-daemon/environment/startup/failure.
