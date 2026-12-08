---
title: Automatic todo summaries
summary: How a todo item's summary is kept true to its body by the summary model: staleness, requests, applying the answer.
refs: src/tui/panes/todo/summary.rs, refresh_summaries, request_summary, title_ready, title_todo, TodoTitleReady, stale_summaries, summary_stale, prompts/todo_title.md
---

The summary is hidden from the window and never typed by the user: `summary.rs` has the summary model write it. The store says which items need one (`Item::summary_stale`, see the todo store entry), whoever changed the body: the user's edit, an agent's `update` or a file edited while Explorer was closed.

`refresh_summaries` asks for every stale item, at most `IN_FLIGHT_MAX` at once (`AppState::todo_summaries` is the set in flight, which also stops a second request for the same item). It runs on `AppSignal::TodosChanged` (every agent write), once at startup from `background_services` right after the store is loaded, and after the user's edit ends. Without a summary model, or for an empty body, nothing is asked.

`request_summary` reads the body and spawns `title_todo` (`prompts/todo_title.md`), which always answers with `TodoTitleReady` carrying the hash of the body it read, and `None` when the call failed. `title_ready` frees the item, and applies the answer silently with `Changes::summary_of` only if the body still hashes to that; otherwise the item stays stale and the next refresh asks again. The title is replaced only for the item of a draft (`from_title` set, the title unchanged and the summary empty): no field says who wrote another title, so it is never overwritten. After an answer `refresh_summaries` runs again to take the next stale item; after a failure it does not, so a broken model is not retried in a loop.

An agent's `add` and `update` may give a summary: with a body in the same call the store records it as current and the model is not asked. `summary` is optional in the tool.
