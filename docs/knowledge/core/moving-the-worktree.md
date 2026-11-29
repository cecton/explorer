---
title: Moving the worktree
summary: Detaching, switching back, and the three questions the status bar and the refusals ask.
refs: repo_status, detach, switch_to, is_ancestor, head_is_detached, RepoStatus, discard_worktree
---

Detaching and switching back, and the questions the refusals ask.

`detach` checks a commit out with no branch over it, `switch_to` goes back to a branch by name, and `is_ancestor` says whether a commit is already in one. `discard_worktree` is `reset --hard` plus `clean -fd`, so it deletes untracked files the user created, not only edits: it is what coming back from a detach runs, and it runs _before_ the switch, because a switch with changes in it fails.

`repo_status` is what the status bar's flags and the periodic check read: `dirty` and `detached` from gix, `changes` from `git status --short` so untracked files count. It opens the repository itself rather than taking the one the UI keeps, because it is asked right after the worktree moved and must not answer with what it was.

`head_is_detached` asks the worktree's own HEAD (`git symbolic-ref --quiet HEAD`), for the keys that must not act on a status the UI refreshed up to five seconds ago. Use it, not `repo_status`, wherever a stale answer would move the worktree wrongly.

The branch a detach goes back to is `AppState::detached_from`, saved in the session at the moment of detaching. Detaching again while already detached keeps the first origin. A detach made in a terminal has no origin, so the keys refuse rather than guess one; and when HEAD is already on a branch, the origin is stale and is only forgotten.
