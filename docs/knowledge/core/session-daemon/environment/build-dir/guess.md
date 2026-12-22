---
title: Why the daemon guesses the target directory
summary: The daemon picks Explorer's directory before the devshell, without cargo, so it guesses; what the guess misses and why a probe nix develop was rejected.
refs: src/build_dir.rs, for_root, config_target_dir, cargo_target_dir
---

The daemon picks the directory before the devshell loads, since the devshell's profile lives in it, and cargo usually comes from the devshell, so `for_root` guesses instead of asking cargo.

- It reads the launch's environment: a `CARGO_TARGET_DIR` from the devshell's `shellHook` is missed, while one the launcher had is seen, a devshell's included (started from repository A's devshell, B's directory lands in A's target directory).
- An outer cargo workspace, which moves `target/` to its root, is not guessed.
- Running a throwaway `nix develop` first to ask cargo was rejected: about 1.1 s per start, the `shellHook` runs twice, nix's scratch directories land in `/tmp`, and a broken flake fails twice.

`agent/workspace.rs` runs inside the devshell and asks cargo itself (`cargo_target_dir`): agent/workspace/target-dir. Where the two disagree, builds still go where cargo sends them and only Explorer's directory is off.
