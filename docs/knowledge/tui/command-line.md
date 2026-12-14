---
title: The command line
summary: The `:` line: its ten commands and the palette they feed, `!`, the aliases, and the `%` forms of a shell command.
refs: src/tui/command_line.rs, COMMANDS, run_command_line, set_alias
---

`src/tui/command_line.rs` is the `:` line over the status bar. Its commands are a table of ten — `after-agents`, `alias`, `all-features`, `default-features`, `features`, `highlight`, `mcp`, `scan`, `trust`, `untrust` — plus `!<command>` to open a terminal running one, and a bare alias name to run an alias. The table is also the palette: the line completes command names and shows each one's argument and description as a hint.

Tab/Shift+Tab walk the palette, Enter takes the highlighted entry and a second Enter runs the line. Enter runs the line straight away when the text already holds the entry, so a name typed whole is never rewritten. Only the keys that walk or take the palette look the entries up: a mouse move over the line repaints it, and matching every command and alias for that is work a frame does not need.

The `%` forms of a shell command have a palette of their own, alongside the commands: `tui/command-line/forms`.

Aliases come in two kinds: the config's (`alias` lines in `config.kdl`) and the repository's own, set with `alias name <command>` and saved in its session. The repository's wins over the config's, so `set_alias` can shadow a config alias; it refuses only removing one, so the file, not the session, stays the source of a shared alias.

`trust` and `untrust` are the one gate on the agent: a repository is untrusted until the user allows turns in it, and the scan report is what they read before deciding.
