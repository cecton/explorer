---
title: Branches and worktrees in a commit turn
summary: Why a commit turn may switch branches in place but never make a worktree, and how its commits are found across branches by the tips it started from.
refs: src/git/mod.rs, TurnStart, turn_start, commits_made, src/agent/turn/close.rs, close_commit_turn, src/tui/app/mod.rs, stop_running_turns, src/agent/claude_code.rs, DENIED_TOOLS, prompts/commit.md, prompts/subagent.md
---

A commit turn may be told to work on another branch (a PR branch, a new one). When the prompt forbade switching branches, agents made git worktrees under `/tmp` instead, each building from cold into a `target/` of its own. So the rule is the other way round: `prompts/commit.md` lets the agent `git switch` (or `git switch -c`) in the repository root and commit there, and both `prompts/commit.md` and `prompts/subagent.md` forbid worktrees and clones. `/tmp` stays fine for scratch files. The Claude backend also denies `EnterWorktree` and `Bash(git worktree add:*)` (`DENIED_TOOLS`); the Bash rule is a speed bump, not a wall.

**Recording commits across branches.** A range from the old HEAD to the new one would be wrong once branches move. So when a commit turn is launched, `git::turn_start` snapshots a `TurnStart`: the sorted tips of every local and remote-tracking branch plus HEAD. Remote tips matter for a PR branch only fetched so far: a local branch made from it would otherwise bring its older commits along. The snapshot lives on the `TurnRequest` and the `TurnHandle`, which `stop_running_turns` reads at exit. At close, `git::commits_made` lists `git rev-list --reverse --branches <head> --not <tips>`: commits on any branch, never one that existed before. Commits the turn pushed are still recorded, since the remote tip it moved was not a starting one. If the tips could not be listed (`branches_listed` false, `tips` is HEAD alone), `--branches` is dropped and only commits reachable from HEAD count, which cannot over-count. If the listing at close fails, the new HEAD is used when it is not a starting tip. The title model is shown the same list.

**Markdown.** Explorer does not format or amend anything after a commit turn: an amend after the turn could only reach its newest commit, and would rewrite a branch the agent had already pushed. The prompt makes formatting the agent's last step for each commit, after its reviews and before the next commit or any push, with the `format_markdown` tool or `explorer fmt-md`.

Feedback turns get an empty `TurnStart`: they never move HEAD and record no commits.
