---
title: The todo tool
summary: The `todo` tool: its actions, why every call goes through the turn's socket, who may write, and where its contract text lives.
refs: src/agent/todo_tool.rs, prompts/todo_tool.md, TodoHandle, src/agent/privileged.rs, src/agent/serve.rs, src/agent/child.rs, src/agent/context.rs, linked_todos
---

Actions: `list`, `read`, `add`, `update`, `comment`, `link`. The store's rules (what an agent may not override, required reasons) are enforced by `src/todo.rs`; the tool only maps arguments and reports refusals.

- **Socket**: `privileged::serves` sends every `todo` call through the turn's socket, so Explorer's main process, which owns the store held by `AppState`, is the only writer. `TodoHandle` (in `ToolContext`) carries the store, the `Access` and a `changed` callback that `turn::spawn` fills to send `AppSignal::TodosChanged`.
- **`mcp-serve`** lists the tool too. Without a socket it reloads the list from disk per call and records node `None`; `link` is refused there, since the client has no conversation.
- **Access**: a sub-agent gets a second context with `Access::ReadOnly` (built in `child.rs`), and `check_access` refuses its writes before the call is sent anywhere. Compact turns have no tools.
- **`add`** files an agent's item as `backlog`, or as `todo` when given `status: todo` (work the user asked for); any other status is refused before anything is created. The `todo` status is applied right after `create` through `TodoStore::apply`, with `status_reason` or a default reason, so the log shows the change. It refuses, listing them, when open items hold at least half of the new title's words longer than three letters (at least two of them; one for a one-word title); `force` overrides.
- **`update`** reads every argument, builds one `Changes` and hands it to `TodoStore::apply`: all or nothing, and the reply names the fields that really changed.
- **`link`** takes only the id: the node is the turn's own. Every later turn below that node is told of the item, with its summary and its open children, by the note `linked_todos` and `todo_note` (`src/agent/context.rs`) put at the top of the message, so linking the parent of split work is enough.
- **Contract text** is `prompts/todo_tool.md`, appended to the system prompt beside the conversation and knowledge prompts (statuses, the P0-P4 table, human wins, progress goes in comments, ids never leave the list, development work the user asks for gets an item that is linked). The tool's own description only states limits.
