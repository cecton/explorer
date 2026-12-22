---
title: How a feedback turn's copy is made
summary: The copy's timestamps, its atomic rename and sweep, and what the walk refuses so the copy never shares git's data with the repository.
refs: src/agent/workspace.rs, walk, sweep, names_a_copied_git_dir, shared_git_data
---

Every file keeps its own mtime to the nanosecond: cargo takes a build for fresh by comparing them, and a file that lost its timestamp would rebuild the world. A copy is built under a `.building-<pid>-<node>` name and renamed into place, so no turn ever reads a partial one, and `sweep` removes the copies of dead processes at startup.

The walk refuses anything that would leave the copy sharing git's data: a `.git` naming a directory outside the copy; a symlink resolving outside it under a git directory or on the way to one; and an `alternates` or `commondir` file, judged by name alone. Symlinks are judged second, once every `gitdir:` file is read.
