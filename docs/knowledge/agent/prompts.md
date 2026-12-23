---
title: Prompts, notes and replay
summary: What a model is told: the compiled prompts, the system prompt's composition, the notes a turn carries, and the ones a compact turn omits.
refs: src/agent/context.rs, system_prompt_with, claude_system_prompt, subagent_system_prompt, environment_note, replay, Notes, Feedback, linked_todos, src/agent/turn/mod.rs, message_to_send, prompts/feedback.md, prompts/commit.md, prompts/todo_tool.md, open_investigation
---

`src/agent/context.rs` builds everything a model is told; the prompts are `prompts/*.md`, compiled in with `include_str!`, so editing one changes agent behavior.

The Explorer backend's system prompt (`system_prompt_with`) is the mode's prompt (`feedback.md` or `commit.md`, absent with `system-prompt: off`), the conversation, knowledge and todo tool prompts, `AGENTS.md`, and the user's fragments last so they win. The Claude Code backend builds a shorter one in `claude_system_prompt` (knowledge and todo prompts, no `AGENTS.md`); sub-agents use `subagent_system_prompt`. None holds anything that changes between turns (no HEAD or date), to keep the endpoint's prefix cache; that state travels in the first message as an environment note.

The todo list reaches the mode prompts: in `commit.md` the commit agent, never a reviewer, folds older defects in changed code into its commit, files the rest as deduplicated backlog items, files and links an item for its own instruction when none is linked, keeps a linked item's status true and writes no todo id in a commit. `feedback.md` allows todo writes (the list is outside the repo); an investigation moves a `backlog` item to `todo` or `closed`, changes any other item's status only if its findings call for it, and never sets `in-progress`. The turn whose reply ends with a closing instruction files and links the item for that work. The investigation prompt `i` prefills (`open_investigation`) says the same, by the item's status.

The rest is the notes a turn carries: the replay of ancestors' transcripts (missing tool results repaired), a handover preamble for a session that cannot replay, the feedback note about what is discarded, a repository-moved note, the compaction note, and the compact, continue and update requests. A compact turn gets no feedback note: it has no tools and nothing is discarded.

A todo note names the items linked to the turn's node or any ancestor (`linked_todos`, through the store's reverse index): id, status, priority, title, the item's summary on its own line, and its open children (id, status, title) under a "Open parts" line. It rides in the message like the other notes, so the own loop records it with the message. A compact turn gets none.
