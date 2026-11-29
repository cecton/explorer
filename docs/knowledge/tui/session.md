---
title: The session, saved per repository
summary: What is saved per repository, where, when it is written, and what is deliberately not saved.
refs: src/tui/session.rs, Session, PaneEntry, PaneRecord, load_session, src/tui/app/tick.rs, src/tui/panes/git_log/mod.rs
---

The session is what makes the next start continuous: the window stack with each window's size and what it shows, where the view started (see `tui/windows`), the file highlights, the symbol highlight identities, the cargo features, the theme, the tree's expanded forks and filter, the highlights in prompts and replies, the repository's MCP servers, its aliases, its trust flag, and the branch its worktree was detached from. It is saved per repository as `<data_dir>/sessions/<16-hex repo hash>.json`, written atomically.

Saving is synchronous on the main thread, debounced by the 5 s `Housekeeping` pass, and happens on exit. A theme previewed in the picker is not saved: only `saved_theme` is. Detaching the worktree is the exception: it writes at once, so a crash between two passes still knows the branch to go back to.

`panes` and `view_start` are read **leniently, one record at a time** (`lenient_panes`, `lenient_view_start`): a record whose `kind` this build does not know is skipped with a `tracing::warn!` instead of failing the parse, which would drop the trust flag, the aliases and every window with it. A field added to a variant should carry `#[serde(default)]`: one this build cannot read costs that window, not the session.

`view_start` is saved as the `PaneEntry` of the window the view started at, not as an index, and restore looks that entry up among the windows that came back; records are saved in stack order, so a restored stack keeps its shape.

Symbol highlight locations are never saved: they would be stale the moment a file changed, so only the origin identity is kept. Reports and exited terminals are not saved, and an editor terminal is saved as the preview it replaced. A `git_log` record saves its source, query and scroll, a `commit_diff` record only its commit. Neither saves a search: a `git_log` filter is re-run against a freshly walked history, and a diff's `/` search goes with its window.
