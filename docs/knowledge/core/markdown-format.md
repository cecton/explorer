---
title: The markdown formatter
summary: The single markdown formatter and its four callers: fmt-md, the agent tool, commit turns and the knowledge store.
refs: src/markdown_format.rs, format_markdown, format_paths, format_committed
---

`src/markdown_format.rs` is the one markdown formatter of the repository: `dprint_plugin_markdown` with `TextWrap::Maintain` (the author's line breaks are kept) and `NewLineKind::Auto` (CRLF stays CRLF). Only `.md` files are touched, and `vendor`, `target` and `tests/fixtures` are excluded.

It is used four ways: the `fmt-md` subcommand, the `format_markdown` agent tool, the end of a commit turn (`format_committed`: formats the files the turn committed, then re-amends the commit keeping its message), and the knowledge store, which runs every entry body through it before writing. That last use is why a knowledge entry is written in the formatter's layout; one an agent changed by the shell is read all the same, since only `check` names a layout that drifted from the formatter's output, and a `write` with only its `id` lays it out again.

`format_committed` does nothing when the tree is dirty or HEAD did not move, and it re-amends rather than adding a second commit, so a commit turn leaves one clean commit per change. It also leaves HEAD alone, with a warning, when the turn ended on another branch than the one it started on, or when a remote-tracking branch already contains HEAD: amending a pushed commit would make the branch diverge from its remote.
