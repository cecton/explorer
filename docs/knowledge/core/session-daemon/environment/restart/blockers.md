---
title: What blocks a restart
summary: Why running agent turns and queued prompts refuse `:restart` and the automatic restart of `:trust`, and why terminal panes do not.
refs: src/tui/command_line/commands.rs, restart_blockers, run_restart, trust_outcome, flake_is_auto
---

A restart ends everything the app process held. Terminal panes come back, since the session reopens each in its directory, and only lose their scrollback, so they never block. Running agent turns are cut short (recorded as interrupted like any quit), and queued prompts (`state.queued_turns`) lose their place in the queue, their quota hold and their automatic send; their text survives, since `enqueue` leaves it in the window's draft, which the session file saves. So `:restart` refuses while `restart_blockers` finds either, naming both (`2 agent turns running, 1 prompt queued; :restart! to restart anyway`), and `:restart!` restarts regardless. Outside a session (`--no-session`) `:restart` refuses first: there is no daemon to start the app again.

`:trust` uses the same `restart_blockers`: it restarts on its own only when it would load a flake (`flake_is_auto`) and nothing blocks (`trust_outcome`), turns included, since one started before an `:untrust` still runs; with a turn running or a prompt queued it says `trusted; flake.nix loads after :restart`, or outside a session `trusted; flake.nix loads at the next session start`.
