---
title: One background session per repository
summary: A pty relay: a daemon runs the app on a pty, the plain `explorer` attaches to it over a unix socket; a new attach steals the session.
refs: src/session_daemon/mod.rs, src/session_daemon/daemon.rs, src/session_daemon/client.rs, src/util/socket.rs, src/cli.rs
---

`explorer` with no subcommand is a client (`client::attach`). Under a `flock` on `<hash>.lock` it connects to `<hash>.sock` in `explorer-<uid>/` under `$XDG_RUNTIME_DIR`, or starts `explorer session-daemon <root> <cols> <rows> <build_id> [args]`, whose stderr is `<hash>.log`. The daemon (`daemon::serve`) runs `explorer <args> --inner` on a `portable-pty` and relays bytes: the app sees a normal terminal. It writes the app's pid to `<hash>.pid` and its arguments to `<hash>.args` (`encode_args`), both removed with the socket. The handshake, build id and refusals are in the child entry.

- A new client steals the session: the old one gets `Detached(Taken)`. The daemon sets the pty size and always sends SIGWINCH at once, so the app repaints. The pty is drained while nobody is attached.
- Leader `d` (`Action::Detach`) leaves the session running: the app, only when `cli::in_session()` (it was started with `--inner`), prints `DETACH_SEQUENCE`, a private OSC. The daemon's output pump (`DetachScanner`, which copes with a read splitting it) removes it from the stream and sends `Detached(Voluntary)`. Outside a session the key only shows a notice. The key cannot live in the client: it sees kitty-encoded keys, not the leader chord.
- The client enables the terminal modes of r3bl's `setup_full_screen_tui` and undoes them on exit.
- Arguments apply only to the launch that starts the session; `--log-file` is made absolute (`cli::forwarded_args`). The client prints "kept its arguments" unless `<hash>.args` equals its own (an unreadable record counts as different).
- Nesting guard: every Explorer process records `EXPLORER_NESTED`, then sets it (`cli::mark_nested`), so panes, agents and sandboxes run standalone, as do `--no-session`, `--inner` and no tty.
- The daemon keeps the first launcher's environment (display, `SSH_AUTH_SOCK`, `TERM`); `--replace` is the remedy.
