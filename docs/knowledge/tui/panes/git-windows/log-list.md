---
title: The git log's list and the filter that reaches the rest
summary: Which commits the log list shows, how `/` reaches the rest, and what the selection follows.
refs: src/tui/panes/git_log/list.rs, apply_filter, Follow, LOG_LIST_LIMIT, MAX_LOG_ENTRIES
---

The top rows of the log window are one per commit: `list.rs` paints them, derives the ref labels, and runs the filter and the walk it ranks.

**The list holds the newest 100; `/` reaches the rest.** The first typed `/` walks the whole history into `index` (up to `git::log::MAX_LOG_ENTRIES`), which `apply_filter` ranks and cuts back to 100; `index` is dropped on every reload and change of source.

**The selection follows a `Follow`, decided by the text.** A key that changes the query ranks again and passes `Top`: a short query matches many commits, so the best match wins over the row the selection was on. A key that only moves the cursor ranks nothing, so the match the reader walked down to stays. Clearing the query, a reload and the session restore pass `Commit`.
