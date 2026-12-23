---
title: Session handshake, build id and refusals
summary: How a client and a session daemon agree to talk: frozen handshake frames, the build id check, refusals, and `--replace`.
refs: src/session_daemon/protocol.rs, src/session_daemon/mod.rs, src/session_daemon/client.rs, src/session_daemon/daemon.rs, DaemonArgs, build_id, startup_failure
---

How a client and a session daemon agree to talk: frozen handshake frames, the build id check, refusals, and `--replace`.

- Protocol (`protocol.rs`): `Hello{cols, rows, build_id}` gets `Welcome` or `Refused{reason, message}`; then `Input`/`Resize` one way, `Output`/`Detached(Taken|Voluntary)`/`Exited{code, tail}`/`Loading`/`Loaded` the other (`Loading` and `Loaded` are the slow-environment frames, core/session-daemon/environment/startup/loading-screen). `tail` is the app's last 8 KiB, sent for a non-zero code. The handshake frames never change layout, because two builds meet in them. An unreadable reply becomes an "incompatible build" error.
- `build_id` is the binary's path plus mtime, else a per-process `unknown:<pid>`. It is cached per process (`OnceLock`), so a rebuild landing mid-launch cannot split the starter's own reads. It must match, else `Refused(OtherBuild{pid})`, naming the app's pid as the daemon knows it (the pid file mirrors it), or none between a restart and its spawn.
- The starter passes its id to the daemon in argv (`DaemonArgs`, which owns both `to_args` and `parse`), so a daemon always welcomes its starter, even with `unknown:<pid>`. A later launch that cannot identify its build never matches.
- A daemon can end before its starter ever connects: an app that exits at once takes the socket with it within the 20 ms between connect attempts. `start_daemon` then reports `startup_failure`: the last 10 non-empty lines of the daemon's log (its stderr, where the app's error lands) and the log's path, since no `Exited{tail}` can reach a client that never connected.
- When the app exits for good the daemon removes the socket and refuses attaches (`Refusal::Ending`); the client retries once. An app below a source that exits before the source said `loaded` is restarted bare instead (core/session-daemon/environment/startup), so its socket stays.
- `--replace` (`end_running`, under the lock) removes the pid file, then SIGTERMs its pid whatever the build (the app's own once it said `ready`: core/session-daemon/environment/startup), waits for the socket to go, then starts a new session. The pid file is trusted only while the socket answers. It is the way out of an `OtherBuild` refusal.
