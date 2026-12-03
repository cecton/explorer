---
title: The personal todo list store
summary: Per-repository developer todo list outside the repo: id shape, on-disk layout, and the rules the store enforces itself.
refs: src/todo.rs, src/todo/log.rs, TodoStore, Changes, todos_dir, local_stamp
---

Personal developer notes, not issues. Stored in `<data_dir>/todos/<repo-hash>/<id>/` (`todos_dir`), held in `AppState::todos`.

- **Id**: `todo-YYYY-MM-DD-HH-MM` in local time (`local_stamp`), `-2`, `-3` for the same minute. `resolve` accepts it with or without `todo-`, returns candidates for a partial minute, and says so when given a node id. Todo ids never go in commits, code or docs.
- **Files**: `metadata.md` (parent, status, priority, set-by, stamps, linked nodes, `summarized-body`), `title.md`, `summary.md`, `body.md`, `log/NNNN.md`. Title, summary and a hash of the body stay in memory; body and log are read on demand.
- **Stale summary**: `summarized-body` is the `body_hash` (sha256) the summary was written for; `Item::summary_stale` compares it with the current body's hash, `stale_summaries` lists the items. `create` sets it when given a summary; `apply` sets it when a change carries body and summary together, or `Changes::summary_of`. A body-only change leaves it behind.
- **Rules live in the store**: agents close items, only the user deletes (`delete`: the item and its sub-items, directories deepest first so a cut-short delete still loads; linked conversations stay); an agent needs a reason for status and priority, cannot change a user-set priority, cannot reopen what the user closed; user items start `todo`, agent items `backlog`.
- **Log**: comments (user edits and deletes, agents only add) and events (store-written, immutable).
- **Writes**: `apply(id, Changes, origin, now)` changes several fields together, every part checked first so a refusal changes nothing. `save` writes events, then text files, then `metadata.md` last, and only then the item is swapped into memory. `Changes::silent` logs no event. A new item is built in a staging directory and renamed into place.
- `revision()` is process-wide like the conversation tree's, and every change moves it.
