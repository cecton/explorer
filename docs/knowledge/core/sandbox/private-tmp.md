---
title: The private /tmp of a sandboxed turn
summary: Why `--tmp` mounts a directory over `/tmp` instead of setting `TMPDIR`, and when Explorer makes one.
refs: src/sandbox.rs, src/agent/workspace.rs, Sandbox, src/git.rs, is_ignored
---

`sandbox-exec --tmp <dir>` shows `<dir>` at `/tmp` inside the namespace, so what an agent leaves in `/tmp` stays out of the user's own and is deleted with the turn. Explorer passes `<root>/target/explorer/<pid>-<node>.tmp`, a sibling of the copy for a feedback turn and the same name for a commit turn; `Sandbox::release` deletes it in the background and `sweep` removes the leftovers of dead processes, like copies.

It is made only where `target/` is already a real directory and `git check-ignore` says `target/explorer/` is ignored, so a commit turn's `git status` never shows it; otherwise, or when git cannot answer, the agent uses the host's `/tmp` with one log line. Explorer never edits the repository's ignore rules. Making it runs git, so `Workspace::sandbox` and `Sandbox::commit` run on a blocking thread. It is never made for a repository under `/tmp`, and `sandbox-exec` refuses a root, a workspace or a `--ro` path under `/tmp` beside `--tmp`: the mount, made before them, would hide them.

**A mount, not a `TMPDIR` override.** Agents write the literal `/tmp/foo` whatever the variable says, and a socket under `<repo>/target/explorer/<id>/tmp/` would overrun the 108 bytes of a Unix socket address (tmux, ssh `ControlPath`, gpg-agent, Python `multiprocessing`). With a mount, paths stay `/tmp/...`. `TMPDIR` is still forced to `/tmp`: an inherited one, such as a nix shell's `/tmp/nix-shell.*`, names a directory the mount hides, and `mktemp`, `env::temp_dir()`, cargo and rustc would fail.

The host sockets bound back in are in core/sandbox/private-tmp/sockets. Files an agent dropped in `/tmp` are under the `.tmp` directory only while its turn runs.
