---
title: Why a mount and not a TMPDIR override
summary: Why the private /tmp is a mount, why TMPDIR is still forced to /tmp inside it, and which processes use the host's /tmp instead.
refs: src/sandbox.rs, src/build_dir.rs, for_root, local_unusable
---

Agents write the literal `/tmp/foo` whatever the variable says, and a socket under `<repo>/target/explorer/<id>/tmp/` would overrun the 108 bytes of a Unix socket address (tmux, ssh `ControlPath`, gpg-agent, Python `multiprocessing`). With a mount, paths stay `/tmp/...`.

`TMPDIR` is still forced to `/tmp`: an inherited one, such as a nix shell's `/tmp/nix-shell.*`, names a directory the mount hides, and `mktemp`, `env::temp_dir()`, cargo and rustc would fail. A turn's temp files land under `target/` through the mount.

Processes that are not turns (terminal panes, `:!`, rust-analyzer) use the host's `/tmp`: the session clears `TMPDIR` for its app (core/session-daemon/environment/wrap), so a `cargo clean` cannot delete a directory under them. The per-repository directory comes from `build_dir::for_root`, which shares `build_dir::local_unusable` with `private_tmp_allowed` but may also make `target/explorer/` for a Rust repository, which the sandbox then finds.
