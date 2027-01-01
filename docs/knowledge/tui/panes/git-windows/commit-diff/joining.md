---
title: Diffs of several commits: `<`, `>` and `r`
summary: How a diff window is named by the commits it covers, swallows its neighbour into one diff covering both, reverses with `r`, when a join is refused, and what the window keeps.
refs: src/git/diff.rs, DiffTarget, parent_of, DIVERGED, src/tui/panes/commit_diff_pane.rs, swallow, retarget, diff_notices, prune_commit_caches
---

A diff window is keyed by a `DiffTarget`, which names the commits the reader picked, never a parent they did not: `Range { first, last, reversed }` is `first^..last`, both included, and a single commit is the range where both are the same. `Compare { from, to }` is `from..to`, for two commits on diverged branches, where `from^..to` would leave out what `from` changed.

**The title** is `commit <c> <subject>`, `diff <a>^..<b> (N commits)` or `diff <x>..<y>`. A reversed range says so: `commit <c> (reversed) <subject>`, `diff <a>^..<b> (N commits, reversed)`. `r` only flips that flag, or swaps the two commits of a `Compare`, so it needs no git and cannot fail.

**A join covers everything both diffs showed**, whichever side each window was on, and is never reversed, even when one of the diffs was. `DiffTarget::join` takes the newer `last`, then the `first` whose parent is the older one, a root commit being the oldest. It orders the parents and not the commits because of merges: a merge descends from every commit of the branch it merged, so starting from a later one of them would silently lose those before it. The ordering is `git::is_ancestor`, which runs `git` on the UI thread, a few milliseconds per call.

**Diverged history has no such range.** Two single commits on diverged branches become a `Compare`, left to right. Everything else refuses with `DIVERGED`, and so does any join with a `Compare`: with a common ancestor it would lose the changes of its `from` side. An error from git (a shallow clone, a missing object) is shown as it is, not taken for a divergence.

**The window changes key in place** (`retarget`): `replace_window`, then `prune_commit_caches`, because `r`, and a join whose result is the neighbour itself, close no window that would prune. The scroll restarts at the top, unless the new diff already had a window: that one moves into the slot with its own scroll, but takes the height and width (`pane_size`, `wide`) of the window it replaces, so the pane being read does not resize. `swallow` then closes the neighbour, except when the neighbour is the window that moved.

Refusals are `Notice`s in `AppState::diff_notices`, shown in the title; of a refusal and a search error, the last to come wins.
