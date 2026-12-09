---
title: The git log and commit diff windows
summary: The git log and commit diff windows: the 50-commit list with a full-history filter, the header on its own stripe, the selectable description with the only scrollbar.
refs: src/tui/panes/git_log/mod.rs, src/tui/panes/git_log/list.rs, src/tui/panes/git_log/header.rs, src/tui/panes/git_log/actions.rs, src/tui/panes/git_log/events.rs, src/tui/panes/git_log/render.rs, GitLogPaneComponent, LogSource, LOG_LIST_LIMIT, LogAction, NOTICE_SHOWN_FOR, src/tui/panes/commit_diff_pane.rs, CommitDiffPaneComponent, DiffSearchState, SearchDirection, src/tui/widgets/text_row.rs
---

`git_log/mod.rs` shows a first-parent history and, below it, the header of the selected commit. Rows split 40/60, the list stops at `LOG_LIST_LIMIT` (50) commits, and a window too short for three list rows shows only the list. A log opens on the branch HEAD is on; a detached HEAD has no branch, so that log follows HEAD.

The module is split by job: `list.rs` (rows, ref labels, the filter and the walk it ranks), `header.rs` (the fixed block, the copy flash, the body selection), `actions.rs` (`LogAction`, detach, return, push, help), `layout.rs` (the row split), `events.rs` and `render.rs`.

**Hit tests work in pane coordinates.** `render_pane` stores the content's origin and size, and `local` moves a mouse position into that frame once per event. Outside that rect there is nothing to hit: mouse events reach the focused pane wherever the pointer stands, so `local` bounds every hit test.

**The list holds the newest 50; `/` reaches the rest.** The first typed `/` walks the whole history into `index` (up to `git::MAX_LOG_ENTRIES`), which `apply_filter` ranks and cuts back to 50; `index` is dropped on every reload and change of source.

**The selection follows a `Follow`, decided by the text.** A key that changes the query ranks again and passes `Top`: a short query matches many commits, so the best match wins over the row the selection was on. A key that only moves the cursor ranks nothing, so the match the reader walked down to stays. Clearing the query, a reload and the session restore pass `Commit`.

The fixed block is painted on `ui.prompt` and cut from the bottom when short: `commit <hash>` with refs right-aligned, `Author:`, `Committer:` when it differs, the trailers, and `Subject:`. A click on a field row copies its value, painted on `ui.selection`; a click on a ref beside the hash copies that ref's name and marks that run alone. The ref hit boxes are the spans `Labels::ref_spans` derives from the very runs the labels paint, so they cannot drift from what is on screen. `state::CopyFlash` carries the commit the copy came from, the block row and the ref run the flash is on; the mark goes when the selection names another commit, so it never sits on a value nothing was copied from. Under the block, the body as markdown through `Rendered`, scrolled by visual row and selectable through `offset_at`.

**The keys are a `LogAction`**: Enter opens the diff, `d` detaches, `D` returns, `P` pushes, `?` opens help, only while no `/` query is active. A refusal's reason goes in the title bar for `NOTICE_SHOWN_FOR`.

Children: tui/panes/git-windows/commit-diff, tui/panes/git-windows/log-list
