---
title: Per-repository directory, temp dir and devshell roots
summary: Where a session keeps nix's scratch directories and the flake devshell's GC roots (profile and inputs), on the build disk, and how that directory is chosen.
refs: src/build_dir.rs, for_root, env_target_dir_in, config_target_dir, cargo_target_dir, local_unusable
---

`build_dir::for_root` picks Explorer's per-repository directory, on the disk builds go to, and makes it:

- A redirected cargo target directory: `CARGO_TARGET_DIR`, then `CARGO_BUILD_TARGET_DIR` (`env_target_dir_in`, relative to the root), then the first `build.target-dir` of the cargo configs (`config_target_dir`): the `.cargo/` of the root and of each directory above it, nearest first, then `$CARGO_HOME` (`~/.cargo`). A relative value is resolved against the directory holding its `.cargo/`. In each directory the legacy `config` is the config when it exists, and cargo then ignores `config.toml` there. Such a directory is often shared, so it is `<target>/explorer/<repo_hash>`, the session daemon's hash. Git must ignore it only when it lies inside the repository.
- Otherwise `<root>/target/explorer`, under the sandbox's rule (`local_unusable`: `target/` a real directory, `target/explorer` not a link, `git check-ignore` true), or when `target/` is missing but the root has a `Cargo.toml` and git ignores the path.
- Otherwise none, with the reason in the daemon log.

This is a guess made before the devshell loads, not cargo's answer: what it misses and why, core/session-daemon/environment/build-dir/guess.

What it holds:

- `tmp/`, the environment source's `TMPDIR`: core/session-daemon/environment/build-dir/tmp.
- `devshell` and `devshell-inputs/`, the GC roots that spare the next start a download: core/session-daemon/environment/build-dir/gc-roots.

It goes with `cargo clean` when it is under `target/`.
