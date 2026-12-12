---
title: The markdown formatter
summary: The single markdown formatter and its three callers: fmt-md, the agent tool and the knowledge store.
refs: src/markdown_format.rs, format_markdown, format_paths
---

`src/markdown_format.rs` is the one markdown formatter of the repository: `dprint_plugin_markdown` with `TextWrap::Maintain` (the author's line breaks are kept) and `NewLineKind::Auto` (CRLF stays CRLF). Only `.md` files are touched, and `vendor`, `target` and `tests/fixtures` are excluded.

A listed path that is not a file is skipped rather than failing the whole batch: the agent passes the `.md` files a commit changed, and those include files the commit deleted. Any other read error writes nothing.

It is used three ways: the `fmt-md` subcommand, the `format_markdown` agent tool, and the knowledge store, which runs every entry body through it before writing. That last use is why a knowledge entry is written in the formatter's layout; one an agent changed by the shell is read all the same, since only `check` names a layout that drifted from the formatter's output, and a `write` with only its `id` lays it out again.

Nothing formats a commit turn's markdown after the turn: the agent formats each commit itself before moving on or pushing (see `agent/commit-turn-branches`).
