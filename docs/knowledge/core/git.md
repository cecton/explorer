---
title: Reading and rewriting the repository's history
summary: The main module for git: gix for in-memory reads, `git` for writes and file listings, and the rules that look like bugs.
refs: src/git/mod.rs, src/git/log.rs, src/git/message.rs, src/git/diff.rs, load_log, LogEntry, head_branch, head_commit_id, head_is_detached, load_commit_header, split_message, discard_worktree, commits_made, is_dirty, status_short, classify_diff, files_under, exit_code
---

`src/git/` is where the crate talks to git; `src/knowledge.rs` runs its own `git grep`, and the agent's workspace and pin modules open it. Reads that fit in memory go through `gix` on a `ThreadSafeRepository` the UI opens at startup; anything that writes, or needs git's own listing, shells out through `git_output`, or `exit_code` for a command that answers yes or no with its exit code (`git config --get`, `check-ignore`, `merge-base --is-ancestor`). `gix` gives a fast in-memory walk while writes and pathspec rules are easier to get right by asking git.

The module is cut by topic: `mod.rs` holds the `git` command line (status, the turn's commits, the write commands), `log.rs` the history, refs and a commit's header, `diff.rs` a commit's diff (see `core/git/diff-loading`), and `message.rs` the cutting of a message into summary, body and trailers.

The log is first-parent history of HEAD or a chosen ref. `load_log` takes the number of commits to read: a log window asks for 100, and only a `/` filter walking the whole history asks for `MAX_LOG_ENTRIES` (10 000, with a `truncated` flag). An unborn HEAD gives an empty log. `LogEntry` carries its date preformatted: the log redraws every visible row on every frame. `LogHistory.head` is the commit HEAD points at, wherever the walk started, so a log of a branch still marks where the worktree sits; `head_branch` names that branch, `None` on a detached or an unborn HEAD.

`load_commit_header` gives a commit's author and committer as `Signature`s with their dates formatted, and its message whole; `split_message` cuts that into summary, body and the trailer block at its end — its last paragraph, and only when every line of it is `Token: value`, the colon followed by a space. The space keeps a bare URL, whose `//` follows the colon, from reading as a `https` trailer.

The writing half is for the agent: `discard_worktree` resets and cleans what a turn left, and `commits_made` lists what a commit turn produced, counted from the branch tips it started on (see `agent/commit-turn-branches`).

Two details are easy to get wrong. `is_dirty` (gix, untracked files do not count) is a different question from `status_short` (`--untracked-files=all`), both asked deliberately. `classify_diff` reads `---` and `+++` as file lines only before the first `@@` of a file: inside a hunk they are changes.
