#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

pub const NAME: &str = "after-agents";

/// Whose turns `after-agents` waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every Explorer app of the user.
    All,
    /// This app only: `after-agents --here`.
    Here,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Self::All => "all sessions",
            Self::Here => "this session",
        }
    }
}

/// What `after-agents` keeps in `AppState`.
#[derive(Clone, Default)]
pub struct AfterAgentsState {
    /// The command, in memory only; replacing or clearing it kills a running one.
    pub command: Option<crate::tui::after_agents::AfterAgents>,
    pub grace: std::time::Duration,
    /// Other apps with turns running or queued, as of the last tick of a command that waits for them.
    pub other_busy_apps: usize,
    /// This app's turn count, published for the other apps' `after-agents`.
    pub turn_marker:
        Option<Arc<parking_lot::Mutex<crate::session_daemon::turn_marker::TurnMarker>>>,
    /// The number of the last command run, so an exit names the run it ends.
    pub next_run: u64,
}

/// The shell command typed with `after-agents`, run once every agent turn has ended.
#[derive(Clone)]
pub enum AfterAgents {
    /// Waiting for a turn to run, in its scope, and then for every turn to end.
    Pending {
        command: String,
        scope: Scope,
        seen_busy: bool,
    },
    /// The agents are done: any input but focus and resize cancels, the command runs at `deadline`.
    Countdown {
        command: String,
        scope: Scope,
        deadline: Instant,
    },
    Running {
        command: String,
        run: u64,
        _group: Arc<Group>,
    },
}

impl AfterAgents {
    fn command(&self) -> &str {
        match self {
            Self::Pending { command, .. }
            | Self::Countdown { command, .. }
            | Self::Running { command, .. } => command,
        }
    }

    fn scope(&self) -> Scope {
        match self {
            Self::Pending { scope, .. } | Self::Countdown { scope, .. } => *scope,
            Self::Running { .. } => Scope::Here,
        }
    }
}

/// The process group of a running command, killed when the last holder drops it.
pub struct Group {
    pid: Option<u32>,
    reaped: Arc<AtomicBool>,
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.pid
            && !self.reaped.load(Ordering::SeqCst)
        {
            crate::util::process::kill_group(pid, crate::util::process::KILL);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Tick {
    Nothing,
    /// A turn runs in the scope: the command now waits for the end of it.
    MarkBusy,
    Arm,
    Revert,
    Fire,
}

/// What the 1s tick does to `after`: `idle` means no turn runs and none is queued.
fn tick_action(after: &AfterAgents, idle: bool, now: Instant) -> Tick {
    match after {
        AfterAgents::Pending {
            seen_busy: false, ..
        } if !idle => Tick::MarkBusy,
        AfterAgents::Pending {
            seen_busy: true, ..
        } if idle => Tick::Arm,
        AfterAgents::Countdown { .. } if !idle => Tick::Revert,
        AfterAgents::Countdown { deadline, .. } if now >= *deadline => Tick::Fire,
        _ => Tick::Nothing,
    }
}

/// Whole seconds left before the command runs, rounded up.
fn seconds_left(deadline: Instant, now: Instant) -> u64 {
    deadline.saturating_duration_since(now).as_secs_f64().ceil() as u64
}

fn own_idle(state: &crate::tui::state::AppState) -> bool {
    state.running_turns.is_empty() && state.turn_queue.pending.is_empty()
}

fn is_idle(state: &crate::tui::state::AppState, scope: Scope) -> bool {
    own_idle(state) && (scope == Scope::Here || state.after_agents.other_busy_apps == 0)
}

/// How many apps have turns running or queued, this one included.
pub fn busy_apps(state: &crate::tui::state::AppState) -> usize {
    usize::from(!own_idle(state)) + state.after_agents.other_busy_apps
}

/// Records this app's turn count for the others, and reads theirs when the command waits for them.
fn refresh(state: &mut crate::tui::state::AppState) {
    if state.after_agents.turn_marker.is_none() {
        state.after_agents.turn_marker =
            crate::session_daemon::turn_marker::TurnMarker::new(&state.root)
                .map(|marker| Arc::new(parking_lot::Mutex::new(marker)));
    }
    let own = state.running_turns.len() + state.turn_queue.pending.len();
    let watches_all = state
        .after_agents
        .command
        .as_ref()
        .is_some_and(|after| after.scope() == Scope::All);
    let Some(marker) = state.after_agents.turn_marker.as_ref() else {
        return;
    };
    let mut marker = marker.lock();
    marker.record(own);
    state.after_agents.other_busy_apps = match marker.dir() {
        Some(dir) if watches_all => {
            crate::session_daemon::turn_marker::busy_others(dir, std::process::id())
        }
        _ => 0,
    };
}

/// A turn ended here, so the command has seen a busy scope: it starts its countdown once all is idle.
pub fn arm(state: &mut crate::tui::state::AppState, main_tx: crate::signal::MainTx) {
    if let Some(AfterAgents::Pending { seen_busy, .. }) = &mut state.after_agents.command {
        *seen_busy = true;
    }
    step(state, main_tx);
}

/// The 1s tick: publishes this app's count, reads the others', and moves the command on.
/// Returns whether the other apps' busy count changed, which the status bar shows.
pub fn tick(state: &mut crate::tui::state::AppState, main_tx: crate::signal::MainTx) -> bool {
    let others_before = state.after_agents.other_busy_apps;
    step(state, main_tx);
    others_before != state.after_agents.other_busy_apps
}

fn step(state: &mut crate::tui::state::AppState, main_tx: crate::signal::MainTx) {
    refresh(state);
    let Some(after) = state.after_agents.command.as_ref() else {
        return;
    };
    let idle = is_idle(state, after.scope());
    match tick_action(after, idle, Instant::now()) {
        Tick::Nothing => {}
        Tick::MarkBusy => {
            if let Some(AfterAgents::Pending { seen_busy, .. }) = &mut state.after_agents.command {
                *seen_busy = true;
            }
        }
        Tick::Arm => {
            let grace = state.after_agents.grace;
            if let Some(AfterAgents::Pending { command, scope, .. }) = &state.after_agents.command
                && let Some(deadline) = Instant::now().checked_add(grace)
            {
                state.after_agents.command = Some(AfterAgents::Countdown {
                    command: command.clone(),
                    scope: *scope,
                    deadline,
                });
            }
            // A zero grace fires on the same tick.
            if matches!(
                state.after_agents.command,
                Some(AfterAgents::Countdown { .. })
            ) {
                step(state, main_tx);
            }
        }
        Tick::Revert => {
            if let Some(AfterAgents::Countdown { command, scope, .. }) = &state.after_agents.command
            {
                state.after_agents.command = Some(AfterAgents::Pending {
                    command: command.clone(),
                    scope: *scope,
                    seen_busy: true,
                });
            }
        }
        Tick::Fire => {
            let command = after.command().to_string();
            state.after_agents.next_run += 1;
            let run = state.after_agents.next_run;
            state.after_agents.command = spawn(&command, run, &state.root, main_tx);
        }
    }
}

/// `None` when `sh` cannot start: the command is then gone, as a run that ended.
fn spawn(
    command: &str,
    run: u64,
    root: &camino::Utf8Path,
    main_tx: crate::signal::MainTx,
) -> Option<AfterAgents> {
    use crate::signal::AppSignal;
    let child = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            tracing::warn!("after-agents: failed to start sh: {e}");
            return None;
        }
    };
    let pid = child.id();
    let reaped = Arc::new(AtomicBool::new(false));
    let task_reaped = Arc::clone(&reaped);
    let task_command = command.to_string();
    tokio::spawn(async move {
        match child.wait().await {
            Ok(status) if status.success() => {
                tracing::info!("after-agents: `{task_command}` finished")
            }
            Ok(status) => tracing::warn!("after-agents: `{task_command}` failed: {status}"),
            Err(e) => tracing::warn!("after-agents: `{task_command}` could not be awaited: {e}"),
        }
        task_reaped.store(true, Ordering::SeqCst);
        crate::signal::send(&main_tx, AppSignal::AfterAgentsExited { run });
    });
    Some(AfterAgents::Running {
        command: command.to_string(),
        run,
        _group: Arc::new(Group { pid, reaped }),
    })
}

/// The command ended; a stale exit, of a command replaced meanwhile, changes nothing.
pub fn exited(state: &mut crate::tui::state::AppState, finished: u64) {
    if matches!(&state.after_agents.command, Some(AfterAgents::Running { run, .. }) if *run == finished)
    {
        state.after_agents.command = None;
    }
}

/// Presence of the user during the countdown cancels the command; true when the event is consumed.
pub fn cancel_on_input(state: &mut crate::tui::state::AppState, input_event: &InputEvent) -> bool {
    if !matches!(
        state.after_agents.command,
        Some(AfterAgents::Countdown { .. })
    ) {
        return false;
    }
    match input_event {
        InputEvent::Keyboard(_) | InputEvent::BracketedPaste(_) => {
            state.after_agents.command = None;
            true
        }
        InputEvent::Mouse(_) => {
            state.after_agents.command = None;
            false
        }
        _ => false,
    }
}

/// The status-bar entry: its text and whether it warrants the warning color.
pub fn status_text(after: &AfterAgents, now: Instant, busy: usize) -> (String, bool) {
    match after {
        AfterAgents::Pending {
            scope: Scope::All, ..
        } if busy > 0 => (format!("│ {NAME} ({busy}) "), false),
        AfterAgents::Pending { .. } => (format!("│ {NAME} "), false),
        AfterAgents::Countdown { deadline, .. } => {
            (format!("│ {NAME} {}s ", seconds_left(*deadline, now)), true)
        }
        AfterAgents::Running { .. } => (format!("│ {NAME} running "), false),
    }
}

/// The command line's placeholder once `after-agents` is typed.
pub fn hint(after: Option<&AfterAgents>) -> String {
    let first_line = |command: &str| {
        let line = command.lines().next().unwrap_or_default();
        let cut = crate::tui::widgets::text_layout::truncate(line, 60);
        if cut.len() < command.trim_end().len() {
            format!("{cut}…")
        } else {
            cut
        }
    };
    match after {
        None => "<shell command>".to_string(),
        Some(AfterAgents::Running { command, .. }) => {
            format!("running: {} · Enter kills", first_line(command))
        }
        Some(other) => format!(
            "<shell command: {}> · {} · Enter clears",
            first_line(other.command()),
            other.scope().label()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn countdown(deadline: Instant) -> AfterAgents {
        AfterAgents::Countdown {
            command: "git push".into(),
            scope: Scope::All,
            deadline,
        }
    }

    fn pending(scope: Scope, seen_busy: bool) -> AfterAgents {
        AfterAgents::Pending {
            command: "x".into(),
            scope,
            seen_busy,
        }
    }

    #[test]
    fn countdown_fires_at_its_deadline_when_idle() {
        let now = Instant::now();
        assert_eq!(
            tick_action(&countdown(now + Duration::from_secs(3)), true, now),
            Tick::Nothing
        );
        assert_eq!(
            tick_action(&countdown(now), true, now + Duration::from_secs(1)),
            Tick::Fire
        );
    }

    #[test]
    fn countdown_reverts_when_a_turn_starts() {
        let now = Instant::now();
        assert_eq!(tick_action(&countdown(now), false, now), Tick::Revert);
    }

    #[test]
    fn pending_and_running_do_nothing_on_a_tick() {
        let now = Instant::now();
        let pending = pending(Scope::All, false);
        assert_eq!(tick_action(&pending, true, now), Tick::Nothing);
        let running = AfterAgents::Running {
            command: "x".into(),
            run: 1,
            _group: Arc::new(Group {
                pid: None,
                reaped: Arc::default(),
            }),
        };
        assert_eq!(tick_action(&running, true, now), Tick::Nothing);
    }

    #[test]
    fn seconds_left_rounds_up() {
        let now = Instant::now();
        assert_eq!(seconds_left(now + Duration::from_millis(4200), now), 5);
        assert_eq!(seconds_left(now, now + Duration::from_secs(1)), 0);
    }

    #[test]
    fn user_input_during_the_countdown_cancels() {
        use crate::tui::state::AppState;
        let armed = || AppState {
            after_agents: crate::tui::after_agents::AfterAgentsState {
                command: Some(countdown(Instant::now())),
                ..crate::tui::after_agents::AfterAgentsState::default()
            },
            ..crate::tui::state::AppState::default()
        };
        let mouse = |kind| {
            InputEvent::Mouse(MouseInput {
                pos: vp_col(0) + vp_row(0),
                kind,
                maybe_modifier_keys: None,
            })
        };
        let key = InputEvent::Keyboard(KeyPress::Plain {
            key: Key::Character('a'),
        });

        let mut state = armed();
        assert!(cancel_on_input(&mut state, &key));
        assert!(state.after_agents.command.is_none());
        assert!(!cancel_on_input(&mut state, &key));

        let mut state = armed();
        assert!(cancel_on_input(
            &mut state,
            &InputEvent::BracketedPaste("x".into())
        ));
        assert!(state.after_agents.command.is_none());

        for kind in [
            MouseInputKind::MouseMove,
            MouseInputKind::MouseDown(Button::Left),
            MouseInputKind::ScrollDown,
        ] {
            let mut state = armed();
            assert!(!cancel_on_input(&mut state, &mouse(kind)));
            assert!(state.after_agents.command.is_none());
        }

        let mut state = armed();
        assert!(!cancel_on_input(
            &mut state,
            &InputEvent::Focus(FocusEvent::Gained)
        ));
        assert!(!cancel_on_input(
            &mut state,
            &InputEvent::Resize(VPSize::default())
        ));
        assert!(state.after_agents.command.is_some());
    }

    #[test]
    fn a_stale_exit_leaves_a_newer_run_alone() {
        use crate::tui::state::AppState;
        let mut state = AppState {
            after_agents: crate::tui::after_agents::AfterAgentsState {
                command: Some(AfterAgents::Running {
                    command: "x".into(),
                    run: 2,
                    _group: Arc::new(Group {
                        pid: None,
                        reaped: Arc::default(),
                    }),
                }),
                ..crate::tui::after_agents::AfterAgentsState::default()
            },
            ..crate::tui::state::AppState::default()
        };
        exited(&mut state, 1);
        assert!(state.after_agents.command.is_some());
        exited(&mut state, 2);
        assert!(state.after_agents.command.is_none());
    }

    #[test]
    fn arming_leaves_a_running_command_alone() {
        use crate::tui::state::AppState;
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        let mut state = AppState {
            after_agents: crate::tui::after_agents::AfterAgentsState {
                command: Some(AfterAgents::Running {
                    command: "x".into(),
                    run: 1,
                    _group: Arc::new(Group {
                        pid: None,
                        reaped: Arc::default(),
                    }),
                }),
                ..crate::tui::after_agents::AfterAgentsState::default()
            },
            ..crate::tui::state::AppState::default()
        };
        arm(&mut state, main_tx);
        assert!(matches!(
            state.after_agents.command,
            Some(AfterAgents::Running { run: 1, .. })
        ));
    }

    #[test]
    fn an_overflowing_grace_leaves_the_command_pending() {
        use crate::tui::state::AppState;
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        let mut state = AppState {
            after_agents: crate::tui::after_agents::AfterAgentsState {
                command: Some(pending(Scope::All, false)),
                grace: Duration::from_secs(u64::MAX),
                ..crate::tui::after_agents::AfterAgentsState::default()
            },
            ..crate::tui::state::AppState::default()
        };
        arm(&mut state, main_tx);
        assert!(matches!(
            state.after_agents.command,
            Some(AfterAgents::Pending { .. })
        ));
    }

    #[test]
    fn hint_names_the_command() {
        assert_eq!(hint(None), "<shell command>");
        let pending = AfterAgents::Pending {
            command: "git push\nmore".into(),
            scope: Scope::All,
            seen_busy: false,
        };
        assert_eq!(
            hint(Some(&pending)),
            "<shell command: git push…> · all sessions · Enter clears"
        );
        let here = AfterAgents::Pending {
            command: "x".into(),
            scope: Scope::Here,
            seen_busy: false,
        };
        assert_eq!(
            hint(Some(&here)),
            "<shell command: x> · this session · Enter clears"
        );
    }

    #[test]
    fn pending_waits_for_a_busy_scope_then_arms() {
        let now = Instant::now();
        assert_eq!(
            tick_action(&pending(Scope::All, false), true, now),
            Tick::Nothing
        );
        assert_eq!(
            tick_action(&pending(Scope::All, false), false, now),
            Tick::MarkBusy
        );
        assert_eq!(
            tick_action(&pending(Scope::All, true), false, now),
            Tick::Nothing
        );
        assert_eq!(
            tick_action(&pending(Scope::All, true), true, now),
            Tick::Arm
        );
    }

    #[test]
    fn another_app_going_idle_arms_the_countdown() {
        use crate::tui::state::AppState;
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        let mut state = AppState {
            after_agents: crate::tui::after_agents::AfterAgentsState {
                command: Some(pending(Scope::All, false)),
                other_busy_apps: 1,
                grace: Duration::from_secs(5),
                ..crate::tui::after_agents::AfterAgentsState::default()
            },
            ..AppState::default()
        };
        assert!(!is_idle(&state, Scope::All));
        assert!(is_idle(&state, Scope::Here));
        state.after_agents.other_busy_apps = 0;
        // No marker in this state, so the tick reads nothing and keeps the count set here.
        tick(&mut state, main_tx.clone());
        assert!(matches!(
            state.after_agents.command,
            Some(AfterAgents::Pending {
                seen_busy: false,
                ..
            })
        ));
        // Busy once, then idle.
        if let Some(AfterAgents::Pending { seen_busy, .. }) = &mut state.after_agents.command {
            *seen_busy = true;
        }
        tick(&mut state, main_tx);
        assert!(matches!(
            state.after_agents.command,
            Some(AfterAgents::Countdown {
                scope: Scope::All,
                ..
            })
        ));
    }

    #[test]
    fn here_ignores_other_apps() {
        use crate::tui::state::AppState;
        let state = AppState {
            after_agents: crate::tui::after_agents::AfterAgentsState {
                other_busy_apps: 2,
                ..crate::tui::after_agents::AfterAgentsState::default()
            },
            ..AppState::default()
        };
        assert!(is_idle(&state, Scope::Here));
        assert!(!is_idle(&state, Scope::All));
        assert_eq!(busy_apps(&state), 2);
    }

    #[test]
    fn the_status_shows_a_count_only_when_waiting_on_all_sessions() {
        let now = Instant::now();
        let text = |after: &AfterAgents, busy| status_text(after, now, busy).0;
        assert_eq!(text(&pending(Scope::All, true), 2), "│ after-agents (2) ");
        assert_eq!(text(&pending(Scope::All, false), 0), "│ after-agents ");
        assert_eq!(text(&pending(Scope::Here, true), 2), "│ after-agents ");
        assert_eq!(
            text(&countdown(now + Duration::from_secs(3)), 2),
            "│ after-agents 3s "
        );
    }
}
