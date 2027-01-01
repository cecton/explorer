---
title: Loading a diff: files, sides and binary lines
summary: How load_diff turns the commits a DiffTarget names into classified lines plus one DiffFile per path, sums them up, reads each side by its mode, pairs modified lines, and words binary files.
refs: src/git/diff.rs, src/git/diff/words.rs, mark_changes, DiffLine, DiffTarget, load_diff, parent_of, base_revision, count_commits, diff_trees, Sides, DiffFile, CommitChanges, CommitDiff, GitHunks, binary_line, classify_diff, expand_tabs
---

**A diff is a tree-to-tree diff.** `load_diff` takes a `DiffTarget`, which names commits and never the parent git needs. A `Range` goes from the tree of `first`'s first parent (the empty tree for a root commit) to the tree of `last`, or back when `reversed`; a single commit is the range where both are the same. A `Compare` goes from one commit's tree to the other's, like `git diff from to`. `diff_trees(repo, from, to)` does the work and knows nothing of commits. `base_revision` words the same start for a `git diff` command line, the one the `ui` tool suggests: `<first>^`, or the empty tree's id for a root commit, whose `^` git refuses. How targets are joined and reversed: `tui/panes/git-windows/commit-diff/joining`.

`CommitDiff` is what a diff window holds: a summary that completes its title, plus the lines and files. The summary of a commit is its subject, read here when the caller has none (a restored session, `r`). The summary of a longer range is `N commits`, counted along the first parents of `last`; it is `None` when they do not reach `first` (a range starting on a merged side branch) or cannot be read, never failing the diff. A `Compare` has none.

**Files come from the tree diff, not the text.** `diff_trees` returns `CommitChanges`: the lines `classify_diff` classified and one `DiffFile` per changed path (path, status, its `lines` range with the `diff --git` line first, added/removed counts, binary). The files are built while the diff is written, from the tree diff, because a path holding ` b/` would split a `diff --git` line wrongly if it were parsed back. Only `diff --git` is a `FileHeader`.

**Tabs become spaces here** (`expand_tabs`, called by `classify_diff`), to stops of 4 columns counted after the `+`, `-` or space sign. A terminal moves over a tab without painting the cells it skips, so the previous frame would show through. Every width, wrap point and search range downstream is therefore one of the expanded text, and a search for a tab finds nothing in a diff.

**Modified lines find their partner here** (`mark_changes` in `words.rs`), off the UI thread. In each run of removed lines followed by added ones, the in-order matching of the highest total similarity wins, and both lines of a pair get the other's index in `DiffLine::partner`. Similarity is twice the bytes of the words both lines hold, over the bytes of all the words of both lines, white space left out, so identical lines score 1; under 0.5 two lines are not partners. Two limits bound the work, 2500 line combinations and 100,000,000 word combinations per run, the second because a pair of minified files is only two lines. Past either, no line of the run has a partner.

**The words that differ between partners** are `DiffLine::changed`, byte ranges of the expanded text with its sign. Ranges with only white space between them are joined. Changed white space is marked only when nothing else differs, as in a re-indented line, since the two lines would look the same otherwise; a change of line endings marks nothing, because `classify_diff` drops the `\r` first.

**Files come in path order.** gix walks the trees breadth-first, listing a tree's own files before any of its subdirectories, so the changes are sorted by full path, byte by byte, before the loop: the order of `git diff` and `git show --stat`, uppercase before lowercase. The sort happens on the changes, not on the built files, because each file's `lines` range follows the one before it.

**Each side is read by its own mode** (`Sides::read`): the old side by `previous_entry_mode` or `source_entry_mode`, the new one by `entry_mode`. A blob, an executable or a symlink gives its content (a symlink its target); a submodule gives the made-up text `Subproject commit <hex>`; a directory gives nothing. A change with nothing on either side is skipped. A file turned into a symlink, or a submodule into a file, is one modification, not a deletion and an addition: two `DiffFile`s with one path would confuse the folds, which are kept by file index.

**Hunk headers are written by `GitHunks`**, not by gix, so that they read as git's: an empty side is numbered from 0 (`-0,0`) and a count of 1 is left out (`+1`), where gix writes `1,0` and `1,1`.

**Binary files** have one context line with blob ids and sizes (`binary_line`):

- `Binary files differ: old7 -> new7 (a -> b)`
- `Binary file (new) id (size)`
- `Binary file (deleted) id (size)`

A submodule side says `submodule` where a size would go, since the size of its made-up text means nothing.
