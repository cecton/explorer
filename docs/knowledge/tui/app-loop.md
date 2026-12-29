---
title: The app loop, file by file
summary: The frame loop by file, and which signals repaint: the spinner only over a running turn the conversation panel or a Discussion shows.
refs: src/tui/app/mod.rs, src/tui/app/init.rs, src/tui/app/input.rs, src/tui/app/signals.rs, tick_repaints, src/tui/app/render.rs, src/tui/app/status_bar.rs, src/tui/app/tick.rs, AppMain
---

The frame loop by file, and which signals repaint.

`src/tui/app/` is the frame loop, split by what each kind of event is:

`init.rs` registers one `PaneComponent` per slot, publishes the main-thread sender, starts the LSP worker, the MCP servers, the file watcher and the four timers, then restores terminals, git logs and commit diffs, loads the conversation tree and fetches the model lists. `input.rs` routes one event: an open modal first, then the after-agents cancel, the command line, the leader key, global shortcuts, focus-follows-mouse, and finally the focused component. `signals.rs` is the `AppSignal` match — the one place where what another thread reported becomes a change in `AppState`. `render.rs` drains the picker generation and terminal exits, relayouts, paints the panes, then the command line or the status bar, then the modal. `status_bar.rs` paints the one bottom row: the hints on the left, and on the right the `detached` and `dirty` flags, the countdown, the usage and the clock. An `AppState::notice` replaces the hints outside the conversation panel until the next key (`input::handle` clears it). `tick.rs` holds the timers and `maybe_save_session`.

The two flags come from git: `detached` and `dirty` are gix's answer, refreshed by a background `git::repo_status` check that `Housekeeping` runs and that the detach keys run themselves.

Which signals repaint is a rule, not an accident. `Tick` (1 s) repaints for the countdown, a changed clock minute, a terminal with unannounced output, a queue it released, the quota hold on the queue's head lifting, or a change in how many other apps' turns an after-agents command waits for; `TurnTick` (100 ms) advances the spinner but repaints only while a turn runs **and** the conversation panel or a Discussion is visible; `Housekeeping` (5 s) never repaints — its results arrive as their own signals. A short-lived visual state ends on a task that sends `AppSignal::Redraw` when its moment passes, rather than waiting for the next `Tick`.

`AppMain` owns what is not UI state: the picker channels, the LSP and watcher guards and the cached modal components. The file `ArcSwap` lives in `AppState`, which `signals.rs` and `init.rs` read.
