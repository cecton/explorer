---
title: Branches and worktrees in a commit turn
summary: Why a commit turn may switch branches in place but never make a worktree, and how its commits are found across branches by the tips it started from.
refs: src/git.rs, TurnStart, turn_start, commits_made, is_pushed, src/agent/turn/close.rs, close_commit_turn, src/tui/app/mod.rs, stop_running_turns, src/markdown_format.rs, format_committed, src/agent/claude_code.rs, DENIED_TOOLS, prompts/commit.md, prompts/subagent.md
---

A commit turn may be told to work on another branch (a PR branch, a new one). When the prompt forbade switching branches, agents made git worktrees under `/tmp` instead, each building from cold into a `target/` of its own. So the rule is the other way round: `prompts/commit.md` lets the agent `git switch` (or `git switch -c`) in the repository root and asks it to switch back to the branch it started on before it finishes, and both `prompts/commit.md` and `prompts/subagent.md` forbid worktrees and clones. `/tmp` stays fine for scratch files. The Claude backend also denies `EnterWorktree` and `Bash(git worktree add:*)` (`DENIED_TOOLS`); the Bash rule is a speed bump, not a wall.

**Recording commits across branches.** A range from the old HEAD to the new one would be wrong once branches move. So when a commit turn is launched, `git::turn_start` snapshots a `TurnStart`: the current branch (an unborn one included) and the sorted tips of every local branch plus HEAD. It lives on the `TurnRequest` and the `TurnHandle`, which `stop_running_turns` reads at exit. At close, `git::commits_made` lists `git rev-list --reverse --branches <head> --not <tips>`: commits on any branch, never one that existed before. Pushed commits are still recorded. If the listing fails, the new HEAD is used when it is not a starting tip. The title model is shown the same list.

**The markdown amend.** `format_committed` skips its amend, with a warning, when HEAD is no longer on the starting branch or a remote-tracking branch already contains it (`git::is_pushed`). The markdown then stays as the agent committed it; the prompt asks the agent to format it with `format_markdown` before committing, when it has that tool.

Feedback turns get an empty `TurnStart`: they never move HEAD and record no commits.
