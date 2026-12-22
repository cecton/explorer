---
title: Flake change notice
summary: How the app notices that flake.nix or flake.lock changed since it was started below the flake, and says once that `:restart` would load it.
refs: src/environment.rs, src/tui/app/signals.rs, src/tui/state.rs, FLAKE_FILES, FLAKE_CHANGED_NOTICE, flake_hash, flake_changed, announce_flake_change
---

The app runs below the devshell it was started under, so an edit to `flake.nix` or a `nix flake update` changes nothing until `:restart`. Nothing else would tell the user, so the app says so.

At each start below the flake, the app keeps a hash of `flake.nix` and `flake.lock` as the evaluation left them in `AppState::loaded_flake`: core/session-daemon/environment/restart/flake-change/baseline.

`flake_hash` hashes content rather than modification time, so a save or checkout that restores the same bytes is no change. On each `FilesChanged` batch that touches one of `FLAKE_FILES` at the root, `announce_flake_change` (`tui/app/signals.rs`) asks `environment::flake_changed`. If the content differs it shows `flake.nix changed; :restart to load it` and clears `loaded_flake`, so it says it once per app start; the next start hashes again.

A session that loaded no flake never shows it: no source, `:env none`, a command or the `fallback-command`, an untrusted flake, or a flake that failed and left the app with no source.
