---
title: Host sockets under a private /tmp
summary: Which host sockets and files under `/tmp` the sandbox binds back into the private one (X11, ICE, ssh-agent, D-Bus, X auth, Explorer's tool socket), and why abstract sockets need nothing.
refs: src/sandbox.rs, private_tmp, kept_in_tmp, src/agent/workspace.rs, Sandbox, src/util/socket.rs
---

The private `/tmp` is mounted before the workspace is bound over the root, since `<dir>` lives under the root and the copy leaves `target/explorer` out. Before covering `/tmp`, `kept_in_tmp` names what is bound back into `<dir>` when it exists: `.X11-unix`, `.ICE-unix`, and the first `/tmp` component of `SSH_AUTH_SOCK`, of `XAUTHORITY` (some display managers keep the X cookie in `/tmp`), of each `unix:path=` in `DBUS_SESSION_BUS_ADDRESS`, and of each `--keep` path. A directory binds onto a directory, a file or a bare socket onto an empty file, and a socket stays a socket.

`--keep` carries Explorer's own tool socket: `Sandbox::command` takes the turn's privileged socket path and passes it. The socket normally lives under `$XDG_RUNTIME_DIR`, but `util::socket::base` falls back to `/tmp` (never `$TMPDIR`, which a session points into `target/explorer`) when that variable is unset, is not a directory or is too long for the 107-byte socket path limit. Without `--keep`, the `mcp-serve` and `explorer agent` running inside the sandbox could not reach it, and the conversation, todo, ui and knowledge-write tools would fail. A path outside `/tmp` adds nothing.

Abstract sockets (`@/tmp/.X11-unix/X0`, which libxcb tries first, and `unix:abstract=` D-Bus) need nothing: they belong to the network namespace, which the sandbox does not unshare. Wayland, PipeWire and Xwayland's `XAUTHORITY` on a typical desktop live under `$XDG_RUNTIME_DIR` and are untouched.
