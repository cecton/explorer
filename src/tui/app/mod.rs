#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, OnceLock};

mod init;
mod input;
mod render;
mod signals;
mod status_bar;
mod tick;
mod top_bar;

pub struct AppMain {
    files: Arc<arc_swap::ArcSwap<Vec<Arc<crate::loader::LoadedFile>>>>,
    root: camino::Utf8PathBuf,
    picker_results_tx: tokio::sync::mpsc::Sender<crate::tui::modal::window_picker::PickerResultMsg>,
    picker_results_rx:
        tokio::sync::mpsc::Receiver<crate::tui::modal::window_picker::PickerResultMsg>,
    picker_generation: Arc<AtomicU64>,
    exit_tx: Arc<OnceLock<crate::signal::MainTx>>,
    terminal_event_tx: tokio::sync::mpsc::UnboundedSender<(usize, PtyOutputEvent)>,
    terminal_event_rx: tokio::sync::mpsc::UnboundedReceiver<(usize, PtyOutputEvent)>,
    lsp_guard: Option<SubscriberGuard<crate::lsp::worker::LspWorker>>,
    lsp_last_gen: u8,
    /// Counts `Housekeeping` calls so the LSP health is logged only every few of them.
    lsp_health_skip: u32,
    watcher_guard: Option<SubscriberGuard<crate::loader::watcher::WatcherWorker>>,
    /// Local minute (since the epoch) the status-bar clock was last painted at.
    last_clock_minute: i64,
    /// The modals' components, kept across frames: the matchers and the tree's hit-test caches.
    modal_components: crate::tui::modal::list::ModalComponents,
}

impl AppMain {
    fn new_boxed(
        files: Arc<arc_swap::ArcSwap<Vec<Arc<crate::loader::LoadedFile>>>>,
        root: camino::Utf8PathBuf,
        exit_tx: Arc<OnceLock<crate::signal::MainTx>>,
    ) -> BoxedSafeApp<crate::tui::state::AppState, crate::signal::AppSignal> {
        use crate::tui::modal::list::ModalComponents;
        let (picker_results_tx, picker_results_rx) = tokio::sync::mpsc::channel(32);
        let (terminal_event_tx, terminal_event_rx) = tokio::sync::mpsc::unbounded_channel();
        Box::new(Self {
            files,
            root,
            picker_results_tx,
            picker_results_rx,
            picker_generation: Arc::new(AtomicU64::new(0)),
            exit_tx,
            terminal_event_tx,
            terminal_event_rx,
            lsp_guard: None,
            lsp_last_gen: 0,
            lsp_health_skip: 0,
            watcher_guard: None,
            last_clock_minute: crate::tui::app::tick::clock_minute(),
            modal_components: ModalComponents::new(),
        })
    }

    /// Logs the LSP worker's health: on a change of generation, and otherwise every
    /// [`crate::tui::app::tick::LSP_HEALTH_LOG_EVERY`] calls so a steady state does not fill
    /// the log.
    fn log_lsp_health(&mut self) {
        use crate::lsp::LspHealth;
        let health = crate::lsp::health_check();
        let generation = match &health {
            LspHealth::Running { generation, .. } => *generation,
            LspHealth::NotRunning => 0,
        };
        self.lsp_health_skip = self.lsp_health_skip.wrapping_add(1);
        if generation != self.lsp_last_gen {
            tracing::info!("LSP health: {:?}", health);
            self.lsp_last_gen = generation;
        }
        match &health {
            LspHealth::Running {
                input_receivers: 0, ..
            } if self
                .lsp_health_skip
                .is_multiple_of(crate::tui::app::tick::LSP_HEALTH_LOG_EVERY) =>
            {
                tracing::warn!("LSP health: {:?}", health);
            }
            LspHealth::NotRunning if crate::lsp::disabled() => {
                tracing::debug!("LSP health: disabled");
            }
            LspHealth::NotRunning => {
                tracing::warn!("LSP health: NotRunning");
            }
            _ if self
                .lsp_health_skip
                .is_multiple_of(crate::tui::app::tick::LSP_HEALTH_LOG_EVERY) =>
            {
                tracing::debug!("LSP health: {:?}", health);
            }
            _ => {}
        }
    }
}

impl App for AppMain {
    type S = crate::tui::state::AppState;
    type AS = crate::signal::AppSignal;

    fn app_init_components(
        &mut self,
        component_registry_map: &mut ComponentRegistryMap<Self::S, Self::AS>,
        has_focus: &mut HasFocus,
    ) {
        crate::tui::app::init::components(self, component_registry_map, has_focus);
    }

    fn app_start_background_services(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
    ) {
        crate::tui::app::init::background_services(self, global_data);
    }

    fn app_handle_input_event(
        &mut self,
        input_event: InputEvent,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        component_registry_map: &mut ComponentRegistryMap<
            crate::tui::state::AppState,
            crate::signal::AppSignal,
        >,
        has_focus: &mut HasFocus,
    ) -> CommonResult<EventPropagation> {
        crate::tui::app::input::handle(
            self,
            input_event,
            global_data,
            component_registry_map,
            has_focus,
        )
    }

    fn app_handle_signal(
        &mut self,
        action: &crate::signal::AppSignal,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        _component_registry_map: &mut ComponentRegistryMap<
            crate::tui::state::AppState,
            crate::signal::AppSignal,
        >,
        has_focus: &mut HasFocus,
    ) -> CommonResult<EventPropagation> {
        crate::tui::app::signals::handle(self, action, global_data, has_focus)
    }

    fn app_render(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        component_registry_map: &mut ComponentRegistryMap<
            crate::tui::state::AppState,
            crate::signal::AppSignal,
        >,
        has_focus: &mut HasFocus,
    ) -> CommonResult {
        crate::tui::app::render::render(self, global_data, component_registry_map, has_focus)
    }
}

#[cfg(test)]
mod scroll_tests {
    use crate::tui::keymap::Action;
    use crate::tui::pane_manager::PaneSize;
    use crate::tui::pane_manager::Window;
    use crate::tui::state::AppState;
    use r3bl_tui::*;

    /// The path a Tab takes in the running app: the event handler lays the panes out, then
    /// the keymap turns the key into the action that moves focus. Every window is reachable,
    /// the one focus lands on is drawn, and the ends of the stack stop it.
    #[test]
    fn tab_walks_the_whole_stack_and_scrolls_the_view() {
        use crate::tui::pane_manager::Side;
        use crate::tui::test_support::key;
        let mut state = AppState::blank_for_test();
        for id in 0..6 {
            state
                .pane_manager
                .push_window(Window::Terminal(id), Side::After);
            state
                .pane_manager
                .window_states
                .get_mut(&Window::Terminal(id))
                .unwrap()
                .pane_size = PaneSize::Full;
        }
        let surface = vp_width(200) + vp_height(24);
        let tab = key(Key::SpecialKey(SpecialKey::Tab));
        let back_tab = key(Key::SpecialKey(SpecialKey::BackTab));
        state
            .pane_manager
            .set_focus(state.pane_manager.window_stack[0]);
        state.pane_manager.relayout(surface);

        let mut seen = vec![state.pane_manager.focused_window()];
        for _ in 0..5 {
            let action = state.keymap.global_action(&match &tab {
                InputEvent::Keyboard(kp) => *kp,
                _ => unreachable!(),
            });
            assert_eq!(action, Some(Action::FocusNext));
            state.pane_manager.focus_along(1);
            let focused = state.pane_manager.focused_window();
            state.pane_manager.relayout(surface);
            seen.push(focused);
            assert!(
                state
                    .pane_manager
                    .visible()
                    .iter()
                    .any(|slot| Some(slot.window) == focused),
                "the window focus landed on is drawn: {focused:?}"
            );
        }
        assert_eq!(
            seen.last().copied().flatten(),
            state.pane_manager.window_stack.last().copied(),
            "five Tabs on six windows reached the last one"
        );
        let mut unique = seen.iter().flatten().copied().collect::<Vec<_>>();
        unique.sort_by_key(|w| match w {
            Window::Terminal(id) => *id,
            _ => 0,
        });
        unique.dedup();
        assert_eq!(
            unique.len(),
            6,
            "the windows Tab landed on plus the one it started from: {seen:?}"
        );

        state.pane_manager.focus_along(1);
        assert_eq!(
            state.pane_manager.focused_window(),
            state.pane_manager.window_stack.last().copied(),
            "a sixth Tab at the end of the stack does nothing"
        );

        let back = state.keymap.global_action(&match &back_tab {
            InputEvent::Keyboard(kp) => *kp,
            _ => unreachable!(),
        });
        assert_eq!(back, Some(Action::FocusPrev));
        state.pane_manager.focus_along(-1);
        assert_ne!(
            state.pane_manager.focused_window(),
            state.pane_manager.window_stack.last().copied(),
            "Shift+Tab steps back from the last window"
        );
    }
}

/// Points the focus at the pane slot of the focused window.
fn sync_has_focus(state: &crate::tui::state::AppState, has_focus: &mut HasFocus) {
    let slot = state.pane_manager.focused_slot().unwrap_or(0);
    has_focus.set_id(crate::tui::pane_component::pane_id(slot));
}

pub(crate) const TOP_BAR_ROWS: u16 = top_bar::HEIGHT;

/// What the panes get: the window without the top bar and the status bar.
fn surface_size(window_size: VPSize) -> VPSize {
    let col_count = window_size.col_width;
    let row_count = vp_height(
        window_size
            .row_height
            .as_u16()
            .saturating_sub(1 + top_bar::HEIGHT),
    );
    col_count + row_count
}

/// Stops the running turns, recording each as a turn that ends on its own would.
fn stop_running_turns(state: &crate::tui::state::AppState) {
    use crate::agent::Mode;
    let head_now = state.repo.as_ref().and_then(crate::git::log::head_id);
    for (node, handle) in &state.running_turns {
        handle.cancel();
        let reply = handle.live.lock().reply.clone();
        let commits = match handle.mode {
            Mode::Commit => {
                crate::git::commits_made(&state.root, &handle.start, head_now.as_deref())
            }
            Mode::Feedback => Vec::new(),
        };
        let mut tree = state.conversations.write();
        if let Err(e) = tree.mark_cut_short(node, &reply, &commits, head_now.as_deref()) {
            tracing::warn!(
                "failed to record the turn of {} cut short at exit: {e}",
                node.as_str()
            );
        }
    }
}

/// Exit code of a run that asks for its session's app to start again: the daemon starts a
/// new one on a fresh pty, the environment loaded again.
pub(crate) const RESTART_CODE: i32 = crate::session_daemon::RESTART_CODE;

pub async fn run(
    initial_state: crate::tui::state::AppState,
    files: Arc<arc_swap::ArcSwap<Vec<Arc<crate::loader::LoadedFile>>>>,
    root: camino::Utf8PathBuf,
) -> CommonResult<i32> {
    let exit_tx: Arc<OnceLock<crate::signal::MainTx>> = Arc::new(OnceLock::new());
    let exit_message: Arc<OnceLock<&'static str>> = Arc::new(OnceLock::new());

    // Send Exit to the TUI event loop on SIGTERM/SIGINT/SIGHUP so RawMode::end() runs cleanly.
    for (kind, message) in [
        (
            tokio::signal::unix::SignalKind::terminate(),
            "MUST TERMINATE ALL HUMANS",
        ),
        (
            tokio::signal::unix::SignalKind::interrupt(),
            "How DARE you interrupt me!",
        ),
        (
            tokio::signal::unix::SignalKind::hangup(),
            "HANG UP AND DRIVE",
        ),
    ] {
        let exit_tx_signal = Arc::clone(&exit_tx);
        let exit_message_signal = Arc::clone(&exit_message);
        tokio::spawn(async move {
            if tokio::signal::unix::signal(kind)
                .expect("failed to register signal handler")
                .recv()
                .await
                .is_some()
            {
                let _ = exit_message_signal.set(message);
                if let Some(tx) = exit_tx_signal.get() {
                    let _ = tx.send(TerminalWindowMainThreadSignal::Exit).await;
                }
            }
        });
    }

    // Nothing to restore means the first key of the run has no window to land on: the window
    // picker opens over the empty frame, as the panes it would list are none.
    let mut initial_state = initial_state;
    if initial_state.pane_manager.window_stack.is_empty() {
        crate::tui::modal::window_picker::open(&mut initial_state);
    }

    let app = AppMain::new_boxed(files, root, exit_tx);
    let exit_keys: &[InputEvent] = &[];
    let (global_data, _, _): (GlobalData<_, _>, _, _) =
        match TerminalWindow::main_event_loop(app, exit_keys, initial_state) {
            TuiAvailability::Available(future) => future.await?,
            it => return it.into_err(),
        };

    stop_running_turns(&global_data.state);

    // Kill all terminal children gracefully.
    for pane in global_data.state.terminal_panes.values() {
        let mut pane = pane.lock();
        if let Some(mut killer) = pane.child_killer.take() {
            let _ = killer.kill(); // Sends SIGHUP.
        }
        let _ = pane.pty_input_tx.try_send(PtyInputEvent::Close);
    }
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    if let Err(e) = crate::tui::session::save_session(&global_data.state) {
        tracing::warn!("Failed to save session on exit: {e}");
    }

    if let Some(msg) = exit_message.get() {
        eprintln!("{msg}");
    }
    ok!(if global_data.state.restart_requested {
        RESTART_CODE
    } else {
        0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_size_survives_a_one_row_window() {
        let surface = surface_size(vp_width(80) + vp_height(1));
        assert_eq!(surface.row_height.as_u16(), 0);
    }

    #[test]
    fn stopping_a_turn_at_exit_keeps_what_it_produced() {
        use crate::agent::Mode;
        use crate::agent::turn::TurnHandle;
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeStatus;
        use crate::conversation::files;
        use crate::conversation::metadata::Metadata;
        let tmp = tempfile::tempdir().unwrap();
        let root = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
        let mut tree = ConversationTree::load(&root);
        let node = tree
            .create_node(None, 86_401, Metadata::default(), "p", None)
            .unwrap();

        let mut state = crate::tui::state::AppState::for_test(root);
        *state.conversations.write() = tree;
        state.running_turns.insert(
            node.clone(),
            TurnHandle::for_test(Mode::Commit, "half an answer"),
        );

        stop_running_turns(&state);

        let tree = state.conversations.read();
        let cut_short = &tree.node(&node).unwrap().meta;
        assert_eq!(cut_short.status, Some(NodeStatus::Cancelled));
        assert_eq!(cut_short.commits, Vec::<String>::new());
        let dir = tree.node_dir(&node).unwrap();
        assert_eq!(files::read_reply(&dir), "half an answer");
    }
}
