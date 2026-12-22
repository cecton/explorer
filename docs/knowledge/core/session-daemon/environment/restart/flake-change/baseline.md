---
title: The flake baseline of an app start
summary: How the daemon hashes flake.nix before nix evaluates it and the app turns that into the baseline later changes are compared with.
refs: src/environment.rs, src/session_daemon/daemon.rs, src/session_daemon/mod.rs, src/main.rs, FLAKE_HASH_VAR, flake_nix_hash, take_flake_hash, loaded_flake, LoadedFlake, FLAKE_CHANGED_NOTICE
---

- **Hash at start.** When `app_command` starts the app below the flake source (`Resolved::source` is `Some(Source::Flake)`), it hashes `flake.nix` alone as it is before nix evaluates it: `environment::flake_nix_hash`. `flake.lock` is left out because nix creates it (a lockless flake with inputs) or rewrites it (`flake.nix` gained an input) during the evaluation.
- **Handover.** The daemon passes it in `FLAKE_HASH_VAR` (`EXPLORER_FLAKE_HASH`). `main` always takes and removes it like `NOTICE_VAR` (`session_daemon::take_flake_hash`), so nothing the app starts inherits it; only an app inside a session turns it into a baseline.
- **Baseline after the evaluation.** `main` calls `environment::loaded_flake`, which reads `flake.nix` once. If it still has the evaluated hash, the result is `LoadedFlake::Loaded` with `flake_hash` of those bytes followed by `flake.lock` as nix left it, kept in `AppState::loaded_flake`: whatever nix wrote into the lock belongs to the devshell that loaded and is never announced. Otherwise (edited or removed) it is `EditedDuringEvaluation`: the devshell is stale from the start, so `main` shows `FLAKE_CHANGED_NOTICE` at once, joined after the environment notice when one is set (a launch from a nix shell always sets one), and leaves `loaded_flake` at `None`.

A user's own change to `flake.lock` during the evaluation is taken in unannounced: a missed notice, never a false one.
