---
title: The command line
summary: The `:` line over the status bar: its commands, its palette, `!`, the aliases and the `%` forms of a shell command.
refs: src/tui/command_line.rs, COMMANDS, run_command_line, trust_outcome, find_command, restart_blockers
---

`src/tui/command_line.rs` is the `:` line over the status bar. Its commands are a table of thirteen — `after-agents`, `alias`, `all-features`, `default-features`, `env`, `features`, `highlight`, `mcp`, `restart`, `scan`, `theme`, `trust`, `untrust` — plus `!<command>` to open a terminal running one, and a bare alias name to run an alias (tui/command-line/aliases). A trailing `!` on a name (`restart!`) sets `CommandRun::force` (`find_command`), which only a command marked `forceable` accepts: `run_command_line` refuses it for any other, so a typo does not pass silently. The table is also the palette: the line completes command names and shows each one's argument and description as a hint.

Tab/Shift+Tab walk the palette, Enter takes the highlighted entry and a second Enter runs the line. Enter runs the line straight away when the text already holds the entry, so a name typed whole is never rewritten. Only the keys that walk or take the palette look the entries up: a mouse move over the line repaints it, and matching every command and alias for that is work a frame does not need.

The `%` forms of a shell command have a palette of their own, alongside the commands: `tui/command-line/forms`.

`trust` and `untrust` are the one gate on the agent: a repository is untrusted until the user allows turns in it. Trust also decides whether the session loads its `flake.nix`, so `trust` restarts the app in place when that would now load one and nothing `restart_blockers` names is pending, no agent turn running and no prompt queued (`trust_outcome`): a turn started before an `untrust` still runs.

`env` shows or sets how the session loads the repository's environment; `restart` starts the app again with it loaded again, and refuses while an agent turn runs or a prompt is queued, unless `restart!` forces it: `core/session-daemon/environment`. `theme` opens the theme picker, the one way to reach it since `<leader>T` became the todo list's twin.

Children: tui/command-line/aliases, tui/command-line/forms
