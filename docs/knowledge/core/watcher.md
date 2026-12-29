---
title: Keeping the repository in memory current
summary: The file watcher and its debounce, the two halves that read off-thread and publish on the main thread, and how two overlapping batches stay correct.
refs: src/loader/watcher.rs, src/loader/watch.rs, reconcile_into, read, swap_in, resolve_key, src/lsp/mod.rs, send_file_request, src/loader/visible.rs, changes_rules, is_under_git_dir
---

`src/loader/watcher.rs` runs a `notify::RecommendedWatcher` on a thread of its own, with r3bl's RRT, and debounces 50 ms before reading anything. It translates what notify reports into created/modified/removed entries: a rename is one removal and one creation, a created directory expands into the files git sees under it (`visible::walk_dir`), and a create plus a remove in the same window, in either order, collapses into a modification — an atomic replace. A directory whose walk fails sets a rescan, so its files are not lost.

Each created or modified path goes through the watcher's `visible::Filter`, which keeps exactly what the startup walk would list (see core/in-memory-repository) and drops everything under `.git`. A created directory git ignores is dropped before it is walked, unless it holds a tracked file, so a build filling `target/` costs no walk. A removal only drops paths under `.git`: a file the list holds may no longer be one git sees (`git rm --cached` on an ignored file), and removing a path the list does not hold changes nothing.

Two checks run ahead of the filter, since it would drop their paths. Git's own history files (`.git/HEAD`, `packed-refs`, `refs`) raise one `GitHistoryChanged` signal, which is what reloads an open git log. And `visible::changes_rules` names the paths that can change what git ignores: any `.gitignore`, `.git/info/exclude`, and `.git/HEAD`, which a checkout or a switch rewrites and a commit does not. At the next flush the filter is rebuilt and a rescan is set. The global excludes file lives outside the repository and is not watched: an edit to it applies at the next rescan or restart.

A rescan (`loader::watch::reconcile_into`) re-walks the tree and diffs against the in-memory list: files git now sees become created, active files it no longer sees, gone or newly ignored, become removed. An event-queue overflow sets one too, along with `pending_git`. A walk that fails skips the rescan rather than removing every file.

Applying a batch takes two halves. `loader::watch::read` runs on the watcher thread and does all the I/O. `loader::watch::swap_in` runs on the main thread and publishes the result, in one turn with the invalidation of everything computed against the old content — a frame must never paint new content while the offsets naming into it still point at the old one. An edit of a file the list never held is appended like a created one: the filter passed it, so git sees it, which happens after `git add -f`, since an index change alone triggers no rescan.

The two halves exist for a second reason: a batch can be read while an earlier one waits to be published, and then the list grows under it. So the `FileKey`s `read` found are only a hint. It carries each path and the list's length at the read (`read_len`), and `swap_in` resolves every path again through `resolve_key` — the read's key when there was one, since the list is append-only, else the first match among the files appended since `read_len`. Without that, an overlapping batch loses an edit, leaves a deleted file behind or appends one path twice.

`loader/watch.rs` is also the one place outside the UI that asks the LSP for colors: each key it touches gets an `lsp::send_file_request`.
