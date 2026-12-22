---
title: Where a feedback turn's builds go
summary: How the workspace learns cargo's target directory (cargo metadata in warm, cached per root) and the guess plan falls back to on the UI thread.
refs: src/agent/workspace.rs, src/build_dir.rs, redirected_builds, is_root_target, warm, cargo_target_dir, config_target_dir
---

A copy only pays when builds go to `<root>/target`, which the copy carries; otherwise the turn runs in place with the reason `cargo builds into <dir>, not target/` (`redirected_builds`).

- `warm`, on a startup thread, runs `cargo metadata --no-deps --offline` (`build_dir::cargo_target_dir`) in the app's environment (the devshell's, for a repository with a flake.nix) and caches the target directory per root. It is cargo's own answer: environment variables, every cargo config level and an outer workspace are all accounted for. The comparison with `<root>/target` canonicalizes the root, not `target/`, since cargo works from its physical directory and `target/` may not exist yet (`is_root_target`).
- `plan` runs on the UI thread and never runs cargo. Until that answer is in, or without cargo or a `Cargo.toml`, it falls back to the guess `build_dir` makes for the daemon: a target-directory variable set, or `build.target-dir` in a config of the root, a parent directory or `$CARGO_HOME`.
- A config edited mid-session is seen at the next `:restart`.
