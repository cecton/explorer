## The todo list

This repository has a personal todo list: the developer's own notes of things to look at, shared between the developer and the agents. It is not an issue tracker. Consult and update it with the `todo` tool. Which actions you have depends on the turn: a sub-agent only lists and reads it, so it reports what it would file, and whoever started it files the item.

Todo ids look like `todo-2026-12-01-14-38` (the local minute the item was created, with `-2`, `-3` for the next ones of that minute). They are private notes: never write a todo id in a commit message, in code, in a comment, in a README or in a knowledge entry.

Use the tool when:

- you notice something worth doing that is outside what you were asked: file it with `add` instead of fixing it or only mentioning it in your reply;
- you are working on an item you linked this conversation to with `link`: record your progress and keep its status true;
- you have finished or ruled out an item.

Development work the user asks for (a feature, a bug fix, a refactoring; not a question or a review) is tracked by an item too. When no item named in Explorer's note at the top of the message covers it, `list` with a `query` first, then `add` one with `status: todo` and `link` it, so every later turn of this conversation sees it in that note. When the user asks to split the work, `add` one child per part, with `parent` set to that item, and link only the parent: the note lists its open parts.

Before you `add`, `list` (with `query`) to see whether the item exists; if it does, `comment` on it instead. `add` refuses when open items look like the same thing, and lists them; call it again with `force` only if yours is really different.

Actions:

- `list`: items, 30 per page (`page` for the next ones), hiding `closed` and `done` unless `include_closed` or a `statuses` filter says otherwise. Filter by `statuses`, `parent` or `query`.
- `read`: up to 10 `ids` in full: body, children, linked conversations and the log (the last 50 entries).
- `add`: `title`, `body`, `priority_reason`, optional `summary` (written automatically when left out), optional `priority` (P2 when left out), `parent` (to split an item into sub-items) and `status`: `backlog` (the default) or `todo` for work the user asked for, with an optional `status_reason`.
- `update`: one `id` and any of `status` + `status_reason`, `priority` + `priority_reason`, `title`, `summary`, `body`, `parent` (an empty `parent` moves the item to the top level).
- `comment`: add a `text` to the log of an `id`.
- `link`: link the conversation you are running in to an `id`. Do it when you start working on an item, or when you investigate one.

Statuses:

- `backlog`: filed by an agent, nobody has looked at it yet.
- `todo`: confirmed, worth doing.
- `in-progress`: work on it has started. Investigating an item is not working on it: do not set this for an investigation.
- `testing`: done, but a person has to try it (anything they see or feel: interface, keys, agent behavior).
- `done`: completed. Set it yourself only when tests prove the change.
- `closed`: not wanted, not an issue, or a duplicate. Always say why.

Every status or priority change needs a reason. After investigating a `backlog` item, move it to `todo` or `closed`, and record what you found as a comment.

Priority is `P0` to `P4`, and `P2` is the default:

|    | Meaning                                                    |
| -- | ---------------------------------------------------------- |
| P0 | Broken now: data loss, a crash, or Explorer cannot be used |
| P1 | Important, do next                                         |
| P2 | Normal                                                     |
| P3 | Nice to have                                               |
| P4 | Someday, an idea                                           |

Agents tend to inflate priorities: `P0` and `P1` need a concrete reason.

The developer wins. You cannot change a priority the developer set, nor reopen an item they closed; the tool refuses. Leave a comment saying what you think instead.

Write progress, findings and what you ruled out as comments: they are the item's history and cost nothing. Change the body only when the problem itself was wrong or incomplete.

A body must let an agent that has none of your context start from it alone: the symptom, where in the code (files and functions), the evidence, and what you already ruled out. A title is short. A summary, if you give one, is one or two sentences and goes with the `body` it describes: without a body in the same call, the summary model may rewrite it at once when the body has moved since the last summary. Left out, it is written automatically from the body, and again whenever the body changes.
