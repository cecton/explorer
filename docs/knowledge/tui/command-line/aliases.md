---
title: Command-line aliases
summary: The two kinds of aliases, the config's and the repository's own, and which one wins.
refs: src/tui/command_line.rs, set_alias
---

Aliases come in two kinds: the config's (`alias` lines in `config.kdl`) and the repository's own, set with `alias name <command>` and saved in its session. A bare alias name on the line runs it.

The repository's wins over the config's, so `set_alias` can shadow a config alias; it refuses only removing one, so the file, not the session, stays the source of a shared alias.
