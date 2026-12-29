---
title: The knowledge base
summary: The repository's knowledge base: the store layout under docs/knowledge/, the entry shape, and the page limits of the tool.
refs: src/knowledge.rs, src/agent/knowledge_tool.rs, Store, Entry, Request, Fields, spec, run
---

`src/knowledge.rs` is the knowledge base of a repository: short markdown entries about its code, under `docs/knowledge/`, served to the agents through the `knowledge` tool in bounded pages, the way the `conversation` tool serves the tree. Entry `x.md` holds its children in a directory `x/`, so an id is a `/`-joined path and the store is a tree.

The store and the tool are two layers. `src/knowledge.rs` (core) takes a typed `Request` (`Toc`, `Read`, `Search`, `Check`, `Create`, `Update`, `Delete`, `Move`, `Rename`; a write's `Fields` are each `None` when left out) and holds every rule: names, one-line titles and summaries, ref and body limits, parents that can hold entries. `src/agent/knowledge_tool.rs` is the JSON side: the tool's `spec`, `is_mutation` on raw arguments, and the reading of arguments into a `Request`, where a JSON null counts as no value and a field of the wrong type is refused.

The files are the store: nothing is cached between calls, so an entry written by one turn is read by the next. An entry is a `---` metadata block (title, summary, refs) plus a body, and the body is run through `markdown_format` before writing. An entry is read by its metadata whatever else its file holds, since an agent may have changed one by the shell: only `check` reports a file whose layout drifted from what the formatter writes, and a `write` with only its `id` lays it out again, so the layout and the formatter stay one fixed point without the store refusing to read a file.

A limit per page keeps an agent from reading the whole base: `toc` lists 30 entries, `read` takes 10 ids, `search` returns 20 hits, `check` lists 40 problems.

The tool's full description is stated in its own spec (`crate::agent::knowledge_tool::spec`); this entry only says what the store is. The tool's end-to-end tests live beside it, and share their fixtures with the store's through `src/knowledge/test_support.rs`.
