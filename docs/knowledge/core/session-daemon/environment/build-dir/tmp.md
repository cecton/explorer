---
title: The source's temp directory
summary: Why the per-repository `tmp/` is TMPDIR for the environment source only, how it is emptied, and why sockets never follow TMPDIR.
refs: src/session_daemon/daemon.rs, src/session_daemon/mod.rs, src/agent/privileged.rs, renew_tmp, AppCommand, runtime_dir, PrivilegedSocket
---

`daemon::app_command` asks for the per-repository directory at every app start (`per_repository_dir`). Its `tmp/` is `TMPDIR` for the source alone (`AppCommand::tmp`, set only when the app runs below one): nix makes its `nix-shell.*` scratch directories under it and never removes them with `--command`.

`environment::wrap` clears `TMPDIR` for the app, and an app run with no source (including a failed source's bare restart) never gets it, so host processes use `/tmp` and a `cargo clean` mid-session breaks nothing.

The first start of a daemon empties it (`Shared::stale_tmp`, `renew_tmp`: renamed to `.tmp-stale-<pid>` and deleted in the background); the flag is cleared only once that succeeded, so a failed rename is tried again at the next start. If it cannot be made, the session has no directory at all.

Session sockets (`runtime_dir`) and the turn's tool socket (`PrivilegedSocket`) use a literal `/tmp`, never `TMPDIR`, so every process finds them at the same path.
