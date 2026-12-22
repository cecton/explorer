---
title: Session handshake, build id and refusals
summary: How a client and a session daemon agree to talk: frozen handshake frames, the build id check, refusals, and `--replace`.
refs: src/session_daemon/protocol.rs, src/session_daemon/mod.rs, src/session_daemon/client.rs, DaemonArgs, build_id
---

How a client and a session daemon agree to talk: frozen handshake frames, the build id check, refusals, and `--replace`.

- Protocol (`protocol.rs`): `Hello{cols, rows, build_id}` gets `Welcome` or `Refused{reason, message}`; then `Input`/`Resize` one way, `Output`/`Detached(Taken|Voluntary)`/`Exited{code, tail}` the other. `tail` is the app's last 8 KiB, sent for a non-zero code. The handshake frames never change layout, because two builds meet in them. An unreadable reply becomes an "incompatible build" error.
- `build_id` is the binary's path plus mtime, else a per-process `unknown:<pid>`. It is cached per process (`OnceLock`), so a rebuild landing mid-launch cannot split the starter's own reads. It must match, else `Refused(OtherBuild{pid})`, naming the pid file's pid.
- The starter passes its id to the daemon in argv (`DaemonArgs`, which owns both `to_args` and `parse`), so a daemon always welcomes its starter, even with `unknown:<pid>`. A later launch that cannot identify its build never matches.
- When the app exits for good the daemon removes the socket and refuses attaches (`Refusal::Ending`); the client retries once. An app below a source that exits before the source said `loaded` is restarted bare instead (core/session-daemon/environment/startup), so its socket stays.
- `--replace` (`end_running`, under the lock) removes the pid file, then SIGTERMs its pid whatever the build (the app's own once it said `ready`: core/session-daemon/environment/startup), waits for the socket to go, then starts a new session. The pid file is trusted only while the socket answers. It is the way out of an `OtherBuild` refusal.
