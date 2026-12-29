---
title: The shared helpers
summary: The bottom layer: files and directories, text handling, time, fuzzy matching, one HTTP call and the child processes both agent backends run.
refs: src/util/text.rs, word_bounds, url_start, drag_range, single_line, split_metadata, key_values, write_key_values, page, next_free_id, truncate_middle, src/util/fs.rs, read_optional, load_or_default, repo_data_dir, src/util/revision.rs, src/util/fuzzy.rs, src/util/socket.rs, src/util/process.rs, ChildGuard, spawn_piped, stderr_reason
---

`src/util/` is the shared helpers, and it may import nothing else from the crate. `fs.rs` has the atomic write, the data and config directories, the repository hash that names the per-repository directories (`repo_data_dir` for `<data_dir>/<kind>/<hash>`), the join that refuses to leave the root, and the optional reads: `read_optional` (no file is `None`) and `load_or_default` (no file is the default, a bad one the default with a warning). `text.rs` has the word bounds, the drag range, the single-line flattening, the metadata block splitter with `key_values` and its writer `write_key_values`, the paging of the agent's listings (`page`), the `-2`, `-3` suffixes of ids taken in the same second or minute (`next_free_id`), and the middle truncation that everything from work logs to commit summaries uses. `time.rs` has the UTC stamps of node ids, the local offset and the `HH:MM` of the clock. `revision.rs` hands out the revisions of the stores and of live turns process-wide, so a store loaded anew or a resumed turn never reuses the number of the one before.

`fuzzy.rs` wraps nucleo with one pattern and matcher reused per query and three kinds of match (plain, path, substring); see core/fuzzy for what each kind reads. `http.rs` is one bearer-token GET with a 20 s timeout, one number for every non-model request. `socket.rs` is the unix socket path limit and the choice of the directory a socket goes in, shared by the turn's tool socket and the session socket.

`process.rs` is `killpg` and the group guard that kills a command's whole group on drop, and `ChildGuard`, the process of one run that both agent backends share: `spawn_piped` starts it in its own group with its three streams piped, `stop` sends SIGTERM and then SIGKILL to the group, and a guard dropped without a stop kills the group. `stderr_reason` is the first stderr line that says why a process failed, skipping the `thread '...'` header of a panic.

The one rule in `text.rs` that looks like an optimisation and is not: `word_bounds` finds the URL case through `url_start`, which tries at most one candidate per scheme class for each `:` of a whitespace-free run. Parsing per character instead makes a click quadratic, and a minified line or a base64 blob freezes the UI on every mouse move of a drag.

`test_support.rs` builds temporary repositories and commits for the tests of every layer, and each layer's own test module has its own builders beside it.
