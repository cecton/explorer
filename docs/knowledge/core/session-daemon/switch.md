---
title: Private commands, detach and switching sessions
summary: The OSC commands the app sends the daemon, and how the client moves to another session without exiting.
refs: src/session_daemon/mod.rs, src/session_daemon/daemon.rs, src/session_daemon/client.rs, parse_switch, relay_sessions, CommandScanner
---

The app talks to the daemon with private OSC commands (`COMMAND_PREFIX` ... BEL), only when `cli::in_session()` (started with `--inner`). `CommandScanner` in the output pump removes them from the stream, copes with a read splitting one, and passes unknown or over-long (`MAX_COMMAND`) ones through. The keys cannot live in the client: it sees kitty-encoded keys, not the leader chord. Outside a session the keys only show a notice.

- `detach` (leader `d`) sends `Detached(Voluntary)`.
- `switch;<hex root>` (`switch_sequence`, from the session picker) sends `Detached(Switch(root))`. `parse_switch` accepts only ASCII hex digit pairs, so a sign such as `+1` is refused.
- `ready;<pid>` (`ready_sequence`, sent once at startup) is not a detach: the pump records the app's pid. See core/session-daemon/environment/startup.
- `loaded` (`LOADED_COMMAND`) is printed by the source's wrapper (`LOADED_WRAPPER`), not by the app, and is not a detach either: the pump marks the environment as loaded. See core/session-daemon/environment/startup.

On `Switch` the client does not exit: `relay_sessions` hands the same raw `Terminal`, signal streams and one stdin reader (`Writer`, swapped per session) to the next `handshake`, started with no forwarded args. If that fails it re-attaches to the session it left, and only a failure of both ends the client. A fallback is recorded as `could not switch to <root>: <error>` and rings the BEL at once; `attach` prints the recorded messages to stderr after `Terminal` is dropped. The messages go out through a `failures` parameter, so they print also when the relay itself returns an error. `relay_sessions` consumes every `Switch`, so `attach` never sees one.
