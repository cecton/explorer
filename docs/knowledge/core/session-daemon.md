---
title: One background session per repository
summary: The pty relay: a daemon runs the app, a plain `explorer` attaches to it over a unix socket, and a new attach steals the session.
refs: src/session_daemon/mod.rs, src/session_daemon/daemon.rs, src/session_daemon/client.rs, src/util/socket.rs, src/cli.rs
---

- A new client steals the session: the old one gets `Detached(Taken)`. The daemon sets the pty size and always sends SIGWINCH at once, so the app repaints. The pty is drained while nobody is attached.
- The app's private OSC commands (detach, switch to another session) and the client's switching loop are in core/session-daemon/switch.
- The client enables the terminal modes of r3bl's `setup_full_screen_tui` (`enter_screen`) and undoes them on exit (`leave_screen`); it also leaves them while a slow environment loads (core/session-daemon/environment/startup/loading-screen). `Terminal::enter` also pushes the terminal's title stack (`CSI 22;0 t`) and `Drop` pops it; the app sets the title itself.
- Arguments apply only to the launch that starts the session; `--log-file` is made absolute (`cli::forwarded_args`). The client prints "kept its arguments" unless `<hash>.args` equals its own (an unreadable record counts as different), and not after a switch.
- Nesting guard: every Explorer process records `EXPLORER_NESTED`, then sets it (`cli::mark_nested`), so panes, agents and sandboxes run standalone, as do `--no-session`, `--inner` and no tty.
- The daemon runs the app inside the repository's own environment (a flake's devshell, or a command) rather than passing its own: see core/session-daemon/environment. The app restarting itself in place (`:restart`, exit code `RESTART_CODE`) is core/session-daemon/environment/restart; `--replace` is how the whole session is reloaded.
