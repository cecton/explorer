---
title: Loading a commit diff: files, sides and binary lines
summary: How load_commit_diff turns a commit into classified lines plus one DiffFile per path, reads each side by its mode, and words binary files.
refs: src/git.rs, load_commit_diff, Sides, DiffFile, CommitChanges, binary_line
---

**Files come from the tree diff, not the text.** `load_commit_diff` returns `CommitChanges`: the lines `classify_diff` classified and one `DiffFile` per changed path (path, status, its `lines` range with the `diff --git` line first, added/removed counts, binary). The files are built while the diff is written, from the tree diff, because a path holding ` b/` would split a `diff --git` line wrongly if it were parsed back. Only `diff --git` is a `FileHeader`.

**Files come in path order.** gix walks the trees breadth-first, listing a tree's own files before any of its subdirectories, so the changes are sorted by full path, byte by byte, before the loop: the order of `git diff` and `git show --stat`, uppercase before lowercase. The sort happens on the changes, not on the built files, because each file's `lines` range follows the one before it.

**Each side is read by its own mode** (`Sides::read`): the old side by `previous_entry_mode` or `source_entry_mode`, the new one by `entry_mode`. A blob, an executable or a symlink gives its content (a symlink its target); a submodule gives the made-up text `Subproject commit <hex>`; a directory gives nothing. A change with nothing on either side is skipped. A file turned into a symlink, or a submodule into a file, is one modification, not a deletion and an addition: two `DiffFile`s with one path would confuse the folds, which are kept by file index.

**Binary files** have one context line with blob ids and sizes (`binary_line`):

- `Binary files differ: old7 -> new7 (a -> b)`
- `Binary file (new) id (size)`
- `Binary file (deleted) id (size)`

A submodule side says `submodule` where a size would go, since the size of its made-up text means nothing.
