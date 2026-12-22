---
title: The workspace of a feedback turn
summary: The reflink copy a feedback turn works in, when it is skipped, what the walk refuses, and the in-place sandbox of every turn without a copy.
refs: src/agent/workspace.rs, src/agent/turn/mod.rs, src/agent/context.rs, plan, Plan, Workspace, in_place_reason, Sandbox, warm, redirected_builds, FEEDBACK_NOTE, SANDBOX_NOTE
---

A feedback turn works in a copy of the repository when it is worth it: `.git` and `target/` included, made with reflinks so it costs metadata rather than the gigabytes of a build cache. The copy lives under `<root>/target/explorer` and the agent runs in it through `explorer sandbox-exec`, which shows it at the repository's own path, so an accidental write cannot reach the repository and a build in it finds every artifact fresh. How the copy is made, and what the walk refuses: agent/workspace/copy.

Copying is skipped — the turn runs in place (`Plan::InPlace`, with `in_place_reason` on the node) — when there is no build cache yet, when builds do not go to `<root>/target` (cargo's answer, cached by `warm`: agent/workspace/target-dir), when `target/` is a link or not a directory, when a `core.worktree` points outside the copy, when the host has no user namespaces, or when a previous copy failed: that failure is remembered and the next turn runs in place. A filesystem without reflinks is not known until the first clone, and that failure fails that turn rather than falling back, since another turn may already be copying.

Only the copy depends on the plan, never the sandbox: a commit turn and a feedback turn planned in place both run in `Sandbox::in_place` (`Workspace::sandbox` gives it to `Workspace::InPlace`), which works in the repository itself and mounts nothing read-only. Where the host has no namespaces, such a turn runs unprotected, with a log line. Every sandbox may get a private `/tmp` (core/sandbox/private-tmp). The feedback note follows the copy, not the sandbox: a turn in place is told its changes are reset in the repository (`FEEDBACK_NOTE`), one in a copy that it works in a copy (`SANDBOX_NOTE`).
