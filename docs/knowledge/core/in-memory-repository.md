---
title: The repository in memory
summary: The append-only file list behind the whole app: why a `FileKey` never moves, what counts as a text file, and how content is read.
refs: src/loader.rs, FileKey, LoadedFile, load_repo, FileData, src/loader/visible.rs, Filter
---

The whole repository is held in memory as an append-only `Vec<Arc<LoadedFile>>`, behind an `arc_swap::ArcSwap`. The watcher publishes into it, and `src/tui/session.rs` also stores stubs for missing paths before the watcher is subscribed. A `FileKey(usize)` is an index into that vector and stays valid for the life of the `AppState`: files are never removed or reordered, only flagged `removed`. Preview, search and the symbol groups name files by key, which is why the vector may not be rebuilt.

`LoadedFile` holds the content behind an `RwLock` along with its line offsets and the colored spans rust-analyzer returned for it. A file counts as text when the whole file is valid UTF-8 (the first 1024 bytes are sniffed first as a cheap check); a NUL does not disqualify it, since a Rust test fixture legitimately holds one. `find_git_root` only requires that `.git` exists, so a linked worktree (where it is a file) works.

## Which files: what git sees

`src/loader/visible.rs` decides which files are loaded: exactly what `git ls-files --cached --others --exclude-standard` lists, regular files only. That is tracked files plus untracked ones that no exclude source ignores: every `.gitignore`, `.git/info/exclude` and `core.excludesFile`. Names decide nothing: a tracked dot-file such as `.github/` or `.cargo/config.toml` is loaded, and an ignored build output is not, hidden or not. A nested repository or a submodule is not entered. A gitignored file, such as `.env`, cannot be opened from the pickers.

`visible::walk` is a gix dirwalk, single-threaded, used at startup, by the watcher's rescan, and by the agent's `glob` and `grep` tools. `walk_dir` is the same walk restricted to one directory by a literal pathspec. `visible::Filter` answers the same question for one path at a time, for the watcher's events, from the same index and exclude stack; it takes the index again on every call, since `git add` changes what is tracked without touching a rule. The tests check that the walk and the filter agree.

The feedback-turn copy (`agent/workspace.rs`) and `--scan` keep using `jwalk`: they deliberately see every file on disk.
