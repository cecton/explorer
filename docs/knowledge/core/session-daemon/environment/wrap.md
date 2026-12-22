---
title: What the app inherits from its source
summary: How `environment::wrap` clears a devshell's temp variables and picks the login shell before the app runs below a source.
refs: src/environment.rs, src/tui/panes/terminal/spawn.rs, wrap, LOADED_WRAPPER, login_shell, shell_command, with_nix_shell_notice, launched_from_nix_shell
---

`environment::wrap` puts `LOADED_WRAPPER` (`sh -c 'printf <OSC loaded>; exec "$@"' sh`, the marker core/session-daemon/environment/startup reads) and then `env -u TMP -u TEMP -u TEMPDIR -u NIX_BUILD_TOP -u TMPDIR SHELL=<shell>` before the app, inside whatever source runs it:

- A devshell's temp variables name a scratch directory of nix's own run, which the sandbox's private `/tmp` would hide. All are cleared, `TMPDIR` too, so what the app starts on the host (terminal panes, `:!` commands, rust-analyzer) uses `/tmp`, which a `cargo clean` cannot delete under it. Sandboxed agent turns get their own `/tmp` from the sandbox's mount, kept under `target/explorer/`. The daemon's `<dir>/tmp` is for the source alone (core/session-daemon/environment/build-dir).
- stdenv sets `SHELL` to its non-interactive bash, which terminal panes (`shell_command`) would open. Unsetting it is not enough: panes then fall back to the first `bash` on `PATH`, the same one. `login_shell` reads the daemon's own `SHELL` before any source runs, or the passwd entry's (`getpwuid_r`) when it is unset or empty, or when `IN_NIX_SHELL` is set: the launcher then ran inside a devshell and its `SHELL` is that devshell's bash.

A `TMPDIR` the user set in the launcher is cleared with the rest: the app cannot tell it from a devshell's.

Nothing else of a launcher's devshell is undone: `nix develop` keeps the environment it is given, and with no source it is the session's whole environment. When the daemon's own environment has `IN_NIX_SHELL` (`launched_from_nix_shell`), `with_nix_shell_notice` appends a notice saying so to any other one, failure notices included, telling the user to start Explorer from a plain shell.
