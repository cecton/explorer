---
title: Configuration and tokens
summary: config.kdl and auth.kdl: the blocks, their defaults, and which duplicates fail startup.
refs: src/config.rs, Config, load_auth, parse, EnvironmentSettings, describe_kdl_error
---

Config and tokens live in two files, both optional. `~/.config/explorer/config.kdl` is read by `Config::load` and parsed by a hand-written walk over the KDL document; `~/.local/share/explorer/auth.kdl` holds one `name "token"` node per endpoint (`config::load_auth`), and a `claude-code` endpoint needs no token. An auth file that cannot be read or parsed is logged and treated as empty, so a broken token file leaves no endpoint usable rather than failing startup.

Blocks: `theme` (a fallback only, since the session carries the chosen theme), `keybindings { action "key" }`, `alias name "command"`, `after-agents { grace-seconds N }` (default 5), `padding N` (top-level, default 1: the rows a reading window leaves above or between its parts, its sides taking twice as many columns; see `tui/pane-component/padding`), `projects "<dir>"` (top-level, optional, `~` expanded: the directory the session picker scans and strips from paths), `environment { fallback-command "<cmd>" }` (`EnvironmentSettings`: the command a session runs Explorer under when a repository has no `flake.nix` or is not trusted; a prefix, so Explorer's own command line follows it; see `core/session-daemon/environment`), and one `agent { … }` block with the endpoints, `summary-model`, `subagent-model`, `review-rounds`, `repeat-limit` and `parallel-copies` (default 4).

A second `agent` block, a second endpoint of one name, or a duplicate alias fails startup and names what is wrong, rather than silently keeping the last one. An endpoint name may not contain `/`, because `endpoint/model/effort` is how a model is named everywhere else. An endpoint's `kind` defaults to `openai`; only `opencode-go` and `openrouter` have a default `url`, and any other HTTP kind without one is an error. A `claude-code` endpoint's `models` default to opus, sonnet and haiku.

A KDL syntax error is described from `KdlError::diagnostics` (`describe_kdl_error`): `line L, column C: message (help)` per diagnostic, because the error's `Display` is only "Failed to parse KDL document". The spans are byte offsets, whatever kdl's doc comment says, and the column is counted in chars. `Config::load` prefixes every parse error with the file's path. `run` checks the config before attaching to a session (see overview/startup).
