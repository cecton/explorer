---
title: Session picker, top bar and compact paths
summary: Leader `s` modal switching the client to another project's session; the top bar and terminal title that show the compact root.
refs: src/tui/modal/session_picker.rs, src/tui/session.rs, src/util/path_style.rs, src/tui/app/top_bar.rs, src/tui/app/init.rs, src/main.rs, src/session_daemon/daemon.rs, src/session_daemon/mod.rs, PathStyle, ProjectPath
---

`<leader>s` (`Action::OpenSessionPicker`, slug `open-session-picker`) opens `Modal::SessionPicker`, like the branch picker. The list is built off the main thread (`session_picker::list`, `AppSignal::SessionsLoaded`) from: roots recorded in saved sessions (`session::saved_roots`, only when `repo_hash(root)` is the file's name and the directory exists), git repositories under the `projects` directory (a repository is a directory holding `.git`, not entered further, at most 3 levels, hidden directories skipped), and the current root.

Explorer started in the home directory itself (`PathStyle::is_home`: `ProjectPath::Home` with an empty path) is only a launcher for the picker, not a session. `main` skips the workspace warm/sweep, loads no files, conversations, todos or saved session; `background_services` opens the picker and returns before LSP, MCP, the watcher, timers and pane restore; `save_session` never writes it; the daemon's `app_command` runs the app with `EnvironmentOverride::None`, so no devshell delays it. A daemon still runs, because switching goes through it. `quit_launcher` exits the app on Esc and after a switch that went through, so the launcher's daemon goes too.

The saved `root` (`AppState::root`) is never loaded into `AppState`; a file without one loads as before and `main` marks the session dirty. A separate instance never saves (see `tui/session`).

A session is running when its socket accepts a connection (`session_daemon::state_of`, which only computes the file names with `session_daemon::names` and creates nothing, giving `SessionState::{Running, OtherBuild, Stopped}`); its `<hash>.build` tells whether it is this build, and another build's entry is shown "(other build)". Enter on an other-build entry only says to press Ctrl+X twice to end it. Enter on any other entry that is not the current one first re-reads its state with `state_of`, since the listing may be older than the key press; if another build now runs it, the same notice shows and the picker stays open. Ctrl+X on a running or other-build session other than the current one is two steps: the first press arms it (`AppState::session_armed`, notice "Ctrl+X again ends <name>"), any other key disarms, and a second press on the same row ends it (`session_daemon::end`, the pid-file SIGTERM `--replace` uses) off the main thread and lists again.

Order: running first, then `ProjectPath` order, then root. A typed query ranks by the displayed name (`Kind::Paths`); the selection starts on the first row that is not the current session. Enter on the current one only closes (the launcher quits).

Enter in a session, once the re-check above passes, sends `switch_sequence(root)` through `session_daemon::ask`, as `<leader>d` does with the detach sequence, and the client moves over (see `core/session-daemon/switch`); outside a session it shows the notice "not in a session" and the launcher stays.

Children: tui/session-picker/path-style, tui/session-picker/top-bar
