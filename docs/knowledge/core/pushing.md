---
title: Pushing a commit
summary: One push in its own terminal: the upstream it moves, and the two rejections that earn a force.
refs: push_target, push_script, shell_quote, AppSignal::RunTransientCommand
---

One push, run in a terminal of its own that belongs to the action and nothing else (`AppSignal::RunTransientCommand`, see `tui/panes/terminal`): never saved with the session, gone when the command exits. Nothing fetches and nothing moves the local branch; a push is one operation.

The target is the upstream of the branch the log is of — `branch.<b>.remote` and `.merge`, read by `git::push_target` — or the branch the run detached from, or nothing when the log is of a commit. The row says where it would push, or why it cannot.

The script runs `git push --porcelain <remote> <sha>:refs/heads/<branch>` and reads its porcelain answer; git's own prompts for a credential or a passphrase go to the terminal. A rejection is the only thing that earns a question, and the two earn different kinds of force: `non-fast-forward` rewrites a tip this repository has (`--force-with-lease`), `fetch first` destroys commits it has never seen (`--force`). Any other failure asks nothing, and the script ends on `Press ENTER to close`.
