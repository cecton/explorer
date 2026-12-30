---
title: The git log and commit diff windows
summary: The git log and commit diff windows: the 100-commit list with a full-history filter, the header on its own stripe, the selectable description with the only scrollbar.
refs: src/tui/panes/git_log/mod.rs, src/tui/panes/git_log/list.rs, src/tui/panes/git_log/header.rs, src/tui/panes/git_log/actions.rs, src/tui/panes/git_log/events.rs, src/tui/panes/git_log/render.rs, GitLogPaneComponent, LogSource, LOG_LIST_LIMIT, LogAction, Notice, src/tui/notice.rs, src/tui/panes/commit_diff_pane.rs, CommitDiffPaneComponent, SearchBar, src/tui/search_bar.rs, SearchDirection, src/tui/widgets/text_row.rs
---

`git_log/mod.rs` shows a first-parent history and, below it, the header of the selected commit. Rows split 40/60, the list stops at `LOG_LIST_LIMIT` (100) commits, and a window too short for three list rows shows the list alone. A log opens on the branch HEAD is on; a detached HEAD has no branch, so that log follows HEAD.

The module is split by job: `list.rs` (rows, ref labels, the filter and the walk it ranks), `header.rs` (the fixed block, the copy flash, the body's paint), `actions.rs` (`LogAction`, detach, return, push, help), `layout.rs` (the row split), `events.rs` and `render.rs`.

**Hit tests work in pane coordinates.** `render_pane` stores the content's origin and size, and `local` moves a mouse position into that frame once per event. Mouse events reach the focused pane wherever the pointer stands, so `local` bounds every hit test.

The fixed block is painted full width on `ui.prompt` and cut from the bottom when short: `commit <hash>` with refs right-aligned, `Author:`, `Committer:` when it differs, the trailers, and `Subject:`. A click on a field row copies its value, painted on `ui.selection`; a click on a ref beside the hash copies that ref's name and marks that run alone. The ref hit boxes are the spans `Labels::ref_spans` derives from the runs the labels paint, so they cannot drift. `state::CopyFlash` carries the commit the copy came from, the block row and the ref run the flash is on; the mark goes when the selection names another commit, so it never marks an uncopied value. Under the block, after a padding gap, the body as markdown through `Rendered`, inset at the sides (`tui/pane-component/padding`), scrolled by visual row and selectable through `MarkdownView` (see `tui/panes/report`): a word-precise `SelPoint::Markdown` drag over the commit's body, whose revision is the commit id, so a drag ends once the selection names another commit.

**Plain keys move the list, Shift scrolls the description.** Up/Down, PageUp/PageDown (by the list rows visible) and Home/End move the selection, also while a `/` query is typed; Shift+Up/Down and Shift+PageUp/PageDown scroll the description. Some terminals keep Shift+PageUp/PageDown for their own scrollback; Shift+Up/Down and the wheel remain.

**The keys are a `LogAction`**: Enter opens the diff, `d` detaches, `D` returns, `P` pushes, `?` opens help, only while no `/` query is active. A refusal's reason goes in the title bar as a `Notice` (`tui/notice.rs`), for `notice::SHOWN_FOR`, the time the preview's and the diff's search errors stay up too.

Children: tui/panes/git-windows/commit-diff, tui/panes/git-windows/log-list
