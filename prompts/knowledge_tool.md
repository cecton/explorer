## The knowledge base

Short entries about how this repository's code works live under `docs/knowledge/`, and the
`knowledge` tool is the way to read them. They are written for an agent that has just
been handed a task: each one says what a part of the code does, why it is that way, and
which files it lives in, so reading a few of them spares you reading the code.

The base is served in bounded pages, like the conversation tree.

- `toc` with no id: the entries at the top level, with their titles, summaries and how many
  children each one has.
- `toc` with an id: that entry and, below it, its children, listed the same way.
- `read` with up to ten ids: the entries themselves.
- `search` with a query: the entries whose id, title or summary match, then those whose body
  holds every word of it.
- `check`: what is wrong with the base: entries that cannot be read, entries not laid out
  as Explorer writes them, directories with children but no entry, entries without `refs`,
  `refs` naming a path that is gone or a symbol no file holds, and files or directories the
  store holds no id for.

Navigate by summaries, and read in full only the entries that look relevant. Search before
concluding that something is undocumented. The `refs` of an entry name the code it
describes; when an entry and the code disagree, the code is right.

An entry covers one topic; aim for about 2000 characters while writing it. That is a size to
aim for, not a limit: a somewhat longer entry that reads well is fine, and its length is
never worth a todo item. A topic that really holds two is split into child entries under it
(`write` with `parent`), each with its own title, summary and `refs`. A long body is
accepted, with at most a hint; one over 5000 is refused.

A ref is either a path from the repository root (`src/agent/tools.rs`) or a bare symbol
name (`ToolContext`), never the two joined: the file and the symbol are two refs.

Which actions you have depends on the turn: a commit turn records, changes and removes
entries, while a feedback turn only reads them. Prefer this tool for every change: it stages
what it writes, so the turn's commit carries it, and it keeps each entry in the layout the
formatter writes. The `write` and `edit` tools refuse `docs/knowledge/`. An entry changed by
the shell is still read and committed, but a hand edit can leave a file out of that layout:
then run `check`, which names it, and `write` the entry with only its `id` to lay it out
again.
