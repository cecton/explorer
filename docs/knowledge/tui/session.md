---
title: The session, saved per repository
summary: What is saved per repository, where, when it is written, and what is deliberately not saved.
refs: src/tui/session.rs, Session, PaneEntry, PaneRecord, load_session, src/tui/app/tick.rs, src/tui/panes/git_log/mod.rs
---

The session makes the next start continuous: the window stack with each window's size, whether it is `wide` (left out when not), and content (a file preview also saves its `view`, source or rendered, when the reader chose one), where the view started (see `tui/windows`), the file highlights (`highlight_ranges`: whole lines; `text_highlights`: text marks with their quote, re-anchored on restore and kept unplaced when their text is not found), symbol highlight identities, cargo features, theme, the tree's expanded forks and filter, prompt/reply highlights, todo highlights, MCP servers, aliases, the trust flag, the `:writes` limit, and the branch the worktree was detached from. Saved per repository as `<data_dir>/sessions/<16-hex repo hash>.json`, written atomically.

Saving is synchronous on the main thread, debounced by the 5 s `Housekeeping` pass, and happens on exit. A theme previewed in the picker is not saved: only `saved_theme`. Detaching the worktree writes at once. A separate instance (`--no-session`, or below another Explorer; `cli::is_separate_instance`) never saves: `save_session` returns early, as it would clobber the file of the session's own app.

`root` is written from `AppState::root` and never loaded into `AppState`; see `tui/session-picker`. A file without one loads as before.

`panes` and `view_start` are read **leniently, one record at a time** (`lenient_panes`, `lenient_view_start`): a record whose `kind` this build does not know is skipped with a `tracing::warn!` instead of failing the parse. A field added to a variant should carry `#[serde(default)]`.

`view_start` is saved as the `PaneEntry` of its window, not an index. Symbol highlight locations are never saved, only the origin identity. Reports and exited terminals are not saved. A `git_log` record saves source, query and scroll, a `commit_diff` its `DiffTarget`, with the commit ids in hex, a `discussion` its node, draft and todo item, a `todo` its item id. The panel's mode is not saved: `AppState::tree_mode` starts on the conversation tree.
