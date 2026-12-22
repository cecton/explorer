#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(super) fn handle(
    app: &mut crate::tui::app::AppMain,
    action: &crate::signal::AppSignal,
    global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
    has_focus: &mut HasFocus,
) -> CommonResult<EventPropagation> {
    use crate::agent::mcp::McpStatus;
    use crate::signal::AppSignal;
    use crate::tui::after_agents::AfterAgents;
    use crate::tui::modal::Modal;
    use crate::tui::modal::window_picker;
    use crate::tui::pane_manager::Window;
    use crate::tui::panes::discussion::DiscussionComponent;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    crate::tui::app::sync_has_focus(&global_data.state, has_focus);

    throws_with_return!({
        // These arms never touch `state`, so they may hand the whole `global_data` on.
        let state = &mut global_data.state;
        let mut propagation = EventPropagation::ConsumedRender;
        match action {
            AppSignal::OpenTerminal { cmd, cwd } => {
                return crate::tui::panes::terminal::spawn::open(
                    global_data,
                    crate::tui::panes::terminal::spawn::Request {
                        cmd: cmd.clone(),
                        cwd: Some(cwd.clone()),
                        pane_size: None,
                        id: None,
                        replace_window: None,
                        transient: false,
                        event_tx: &app.terminal_event_tx,
                    },
                );
            }
            AppSignal::RunTransientCommand { cmd, cwd } => {
                return crate::tui::panes::terminal::spawn::open(
                    global_data,
                    crate::tui::panes::terminal::spawn::Request {
                        cmd: Some(cmd.clone()),
                        cwd: Some(cwd.clone()),
                        pane_size: None,
                        id: None,
                        replace_window: None,
                        transient: true,
                        event_tx: &app.terminal_event_tx,
                    },
                );
            }
            AppSignal::OpenEditor { cmd, cwd, file_key } => {
                return crate::tui::panes::terminal::spawn::open(
                    global_data,
                    crate::tui::panes::terminal::spawn::Request {
                        cmd: Some(cmd.clone()),
                        cwd: Some(cwd.clone()),
                        pane_size: None,
                        id: None,
                        replace_window: Some(Window::FilePreview(*file_key)),
                        transient: false,
                        event_tx: &app.terminal_event_tx,
                    },
                );
            }
            AppSignal::SetCargoFeatures(selection) => {
                state.cargo_features = selection.clone();
                state.mark_session_dirty();
                crate::lsp::set_cargo_features(selection.clone());
                // The restart drops the colors of every file, and the new server holds none of
                // them open: each preview of the window stack asks again, queued behind the
                // restart it must follow, and the warmup colors the rest.
                for window in state.pane_manager.window_stack.iter() {
                    if let Window::FilePreview(key) = window {
                        crate::lsp::send_file_request(key.0);
                    }
                }
            }
            AppSignal::FilesChanged(changes) => {
                // The reads already happened on the watcher thread; this is the one turn that
                // publishes them, and it invalidates the offsets they make stale right after.
                let touched = crate::loader::watch::swap_in(&app.files, changes);
                tracing::info!(
                    "FilesChanged: {} modified, {} created, {} removed",
                    touched.modified.len(),
                    touched.created.len(),
                    touched.removed.len()
                );
                if matches!(state.modal, Some(Modal::WindowPicker))
                    && !state.window_picker.query.text().is_empty()
                {
                    window_picker::spawn_match(
                        &*state,
                        Arc::clone(&app.picker_generation),
                        app.picker_results_tx.clone(),
                        global_data.main_thread_channel_sender.clone(),
                    );
                }
                crate::tui::symbols::files_changed(state, &touched);
                crate::tui::file_highlights::files_changed(state, &touched);
                announce_flake_change(state, &touched);
            }
            AppSignal::SymbolHighlight(answer) => {
                tracing::debug!(
                    "AppSignal::SymbolHighlight: qn={:?} group_id={:?} origin_locs={} ref_locs={}",
                    answer.qualified_name,
                    answer.group_id,
                    answer.origin_locations.len(),
                    answer.reference_locations.len(),
                );
                crate::tui::symbols::answered(state, answer);
            }
            AppSignal::GitLogLoaded { id, result } => {
                crate::tui::panes::git_log::list::log_loaded(state, *id, result);
            }
            AppSignal::GitLogIndexLoaded { id, walk, result } => {
                crate::tui::panes::git_log::list::index_loaded(state, *id, *walk, result);
            }
            AppSignal::GitHistoryChanged => {
                crate::tui::panes::git_log::list::history_changed(
                    state,
                    global_data.main_thread_channel_sender.clone(),
                );
            }
            AppSignal::SessionsLoaded(entries) => {
                crate::tui::modal::session_picker::loaded(state, entries);
            }
            AppSignal::GitRefsLoaded(result) => {
                crate::tui::panes::git_log::list::refs_loaded(state, result);
            }
            AppSignal::CommitDiffLoaded { id, result } => {
                state.commit_diffs.finish(*id, result.clone());
                // A diff that lands after its window closed is re-added by `finish`: prune it.
                crate::tui::panes::git_log::list::prune_commit_caches(state);
            }
            AppSignal::CommitHeaderLoaded { id, result } => {
                state.commit_headers.finish(*id, result.clone());
                crate::tui::panes::git_log::list::prune_commit_caches(state);
            }
            AppSignal::UiQuery {
                window,
                node,
                reply,
            } => {
                reply.send(crate::tui::ui_tool::snapshot(
                    state,
                    window.as_deref(),
                    node,
                ));
                propagation = EventPropagation::Consumed;
            }
            AppSignal::TodosChanged => {
                crate::tui::panes::todo::TodoComponent::todos_changed(state);
                crate::tui::panes::todo::TodoComponent::refresh_summaries(
                    state,
                    &global_data.main_thread_channel_sender,
                );
            }
            AppSignal::TodoTitleReady {
                todo,
                from_title,
                body_hash,
                answer,
            } => crate::tui::panes::todo::TodoComponent::title_ready(
                state,
                &global_data.main_thread_channel_sender,
                todo,
                from_title.as_deref(),
                body_hash,
                answer.as_ref(),
            ),
            AppSignal::NodeContentLoaded {
                window_id,
                node,
                prompt,
                reply,
                work_log,
            } => {
                crate::tui::panes::discussion::content_loaded(
                    state, *window_id, node, prompt, reply, work_log,
                );
            }
            AppSignal::ModelsFetched { endpoint, result } => {
                if let Err(e) = result {
                    tracing::warn!("model list of '{endpoint}' failed: {e}");
                }
                let agent = Arc::clone(&state.agent);
                state.models.set_list(&agent, endpoint, result.clone());
                if matches!(state.modal, Some(Modal::ModelPicker(_))) {
                    let query = state.model_picker.query.text().to_string();
                    state.model_picker.results =
                        crate::tui::modal::model_picker::run_model_match(&query, state);
                }
            }
            AppSignal::UsageFetched { endpoint, usage } => {
                state.usage.insert(endpoint.clone(), usage.clone());
                crate::usage::save(&state.usage);
            }
            AppSignal::TurnTick => {
                state.spinner_tick =
                    (state.spinner_tick + 1) % crate::agent::turn::SPINNER.len() as u8;
                let tree_open = state.modal == Some(Modal::ConversationTree);
                let visible = state.pane_manager.visible();
                if !tick_repaints(!state.running_turns.is_empty(), tree_open, visible) {
                    propagation = EventPropagation::Consumed;
                }
            }
            AppSignal::McpStatus { name } => {
                let reported = match state.mcp.status(name) {
                    Some(McpStatus::Starting) | None => None,
                    Some(McpStatus::Failed(reason)) => Some(format!("{name}: failed: {reason}")),
                    Some(ready) => Some(format!("{name}: {}", ready.label())),
                };
                if let Some(notice) = reported
                    && state.tree_view.announced_starts.remove(name)
                {
                    state.tree_view.notice = Some(notice);
                }
            }
            AppSignal::TurnFinished { node, outcome } => {
                DiscussionComponent::turn_finished(
                    state,
                    global_data.main_thread_channel_sender.clone(),
                    node,
                    outcome,
                );
            }
            AppSignal::TurnCopyMade => {
                DiscussionComponent::release_queue(
                    state,
                    global_data.main_thread_channel_sender.clone(),
                );
            }
            AppSignal::NodeTitleReady { node, title } => {
                state.conversations.write().set_title(node, title.clone());
            }
            AppSignal::NodeRetitleEnded { node } => {
                state.tree_view.retitling.remove(node);
            }
            AppSignal::NodeSummaryReady { node, summary } => {
                state
                    .conversations
                    .write()
                    .set_summary(node, summary.clone());
            }
            AppSignal::RepoStatusLoaded(result) => {
                // Errors are transient (e.g. a momentary git-lock during a commit);
                // leave the previous value rather than surfacing them.
                match result {
                    Ok(status) if state.repo_status != *status => state.repo_status = *status,
                    // Unchanged, or an error that leaves the flags as they were: no repaint.
                    _ => propagation = EventPropagation::Consumed,
                }
            }
            AppSignal::AfterAgentsExited { run } => crate::tui::after_agents::exited(state, *run),
            AppSignal::Redraw | AppSignal::TerminalOutput => {}
            AppSignal::Tick => {
                let released = std::mem::take(&mut state.release_pending);
                // Only the head's hold gates the queue, so a later entry's expiring
                // hold is nothing to release or repaint for.
                let hold_lifted = state.queued_turns.first().is_some_and(|entry| {
                    entry
                        .hold_until
                        .is_some_and(|until| until <= crate::util::time::now_secs())
                });
                if released || hold_lifted {
                    DiscussionComponent::release_queue(
                        state,
                        global_data.main_thread_channel_sender.clone(),
                    );
                }
                // Countdown seconds, a firing or reverting one, a change in the other
                // apps' busy count, and a released queue or lifted hold repaint.
                let countdown = matches!(state.after_agents, Some(AfterAgents::Countdown { .. }));
                let others_before = state.other_busy_apps;
                crate::tui::after_agents::tick(
                    state,
                    global_data.main_thread_channel_sender.clone(),
                );
                let others_changed = others_before != state.other_busy_apps;
                let minute = crate::tui::app::tick::clock_minute();
                let minute_changed =
                    std::mem::replace(&mut app.last_clock_minute, minute) != minute;
                // Panes whose output no signal announced: swap each flag, no
                // short-circuit, so every flag is cleared.
                let flushed = state.terminal_panes.values().fold(false, |any, pane| {
                    let pending = pane.lock().flush_pending.swap(false, Ordering::Relaxed);
                    any | pending
                });
                if !(countdown
                    || others_changed
                    || minute_changed
                    || flushed
                    || released
                    || hold_lifted)
                {
                    propagation = EventPropagation::Consumed;
                }
            }
            AppSignal::Housekeeping => {
                crate::tui::app::tick::maybe_save_session(state);
                state.spawn_status_check(global_data.main_thread_channel_sender.clone());
                app.log_lsp_health();
                propagation = EventPropagation::Consumed;
            }
            AppSignal::UsagePollDue => {
                // Their counters settle seconds after the requests that spent them.
                crate::tui::app::status_bar::poll_openrouter_usage(
                    state,
                    global_data.main_thread_channel_sender.clone(),
                );
                propagation = EventPropagation::Consumed;
            }
        }

        propagation
    });
}

/// Says once that the flake on disk is not the one the app was started under, since nothing
/// else would until `:restart` loads it.
fn announce_flake_change(
    state: &mut crate::tui::state::AppState,
    touched: &crate::signal::FilesChanged,
) {
    let Some(loaded) = &state.loaded_flake else {
        return;
    };
    let files = state.files.load();
    let flake_touched = touched
        .modified
        .iter()
        .chain(&touched.created)
        .chain(&touched.removed)
        .filter_map(|key| crate::loader::path_for_file_key(&files, *key))
        .any(|path| {
            crate::environment::FLAKE_FILES
                .iter()
                .any(|name| path == state.root.join(name))
        });
    if flake_touched && crate::environment::flake_changed(&state.root, loaded) {
        state.loaded_flake = None;
        // Joined: the notice still showing may be the nix shell's, which this one must not hide.
        let notice = state.tree_view.notice.take();
        state.tree_view.notice = Some(crate::environment::join_notice(
            notice,
            crate::environment::FLAKE_CHANGED_NOTICE,
        ));
    }
}

/// Whether a `TurnTick` changes anything on screen: only a running turn animates, and
/// only the conversation tree panel and a Discussion show it.
fn tick_repaints(
    turn_running: bool,
    tree_open: bool,
    visible: &[crate::tui::pane_manager::PaneSlot],
) -> bool {
    use crate::tui::pane_manager::Window;
    turn_running
        && (tree_open
            || visible
                .iter()
                .any(|slot| matches!(slot.window, Window::Discussion(_))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pane_manager::{PaneSlot, Window};

    fn slot(window: Window) -> PaneSlot {
        PaneSlot {
            slot: 0,
            window,
            box_: FlexBox::default(),
        }
    }

    #[test]
    fn a_tick_repaints_only_for_a_running_turn_shown_by_the_tree_or_a_discussion() {
        assert!(tick_repaints(true, false, &[slot(Window::Discussion(1))]));
        assert!(tick_repaints(true, true, &[slot(Window::GitLog(1))]));
        assert!(!tick_repaints(
            true,
            false,
            &[slot(Window::GitLog(1)), slot(Window::Terminal(2))]
        ));
        assert!(!tick_repaints(true, false, &[]));
        assert!(!tick_repaints(false, true, &[]));
        assert!(!tick_repaints(false, false, &[slot(Window::Discussion(1))]));
    }

    fn flake_state() -> (tempfile::TempDir, crate::tui::state::AppState) {
        let dir = tempfile::tempdir().unwrap();
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();
        std::fs::write(root.join("flake.nix"), "{ }").unwrap();
        std::fs::write(root.join("other.rs"), "").unwrap();
        let files = ["flake.nix", "other.rs"]
            .iter()
            .map(|name| crate::loader::LoadedFile::load(root.join(name).into_std_path_buf()))
            .collect::<Option<Vec<_>>>()
            .unwrap();
        let mut state = crate::tui::state::AppState::for_test_with_files(files, root.clone());
        state.loaded_flake = crate::environment::flake_hash(&root);
        (dir, state)
    }

    fn modified(key: usize) -> crate::signal::FilesChanged {
        crate::signal::FilesChanged {
            modified: vec![crate::loader::FileKey(key)],
            ..Default::default()
        }
    }

    #[test]
    fn a_changed_flake_is_announced_once() {
        let (_dir, mut state) = flake_state();
        std::fs::write(state.root.join("flake.nix"), "{ x = 1; }").unwrap();
        announce_flake_change(&mut state, &modified(0));
        assert_eq!(
            state.tree_view.notice.as_deref(),
            Some(crate::environment::FLAKE_CHANGED_NOTICE)
        );
        state.tree_view.notice = None;
        std::fs::write(state.root.join("flake.nix"), "{ x = 2; }").unwrap();
        announce_flake_change(&mut state, &modified(0));
        assert_eq!(state.tree_view.notice, None);
    }

    #[test]
    fn a_flake_rewritten_unchanged_or_another_file_is_silent() {
        let (_dir, mut state) = flake_state();
        std::fs::write(state.root.join("flake.nix"), "{ }").unwrap();
        announce_flake_change(&mut state, &modified(0));
        assert_eq!(state.tree_view.notice, None);
        std::fs::write(state.root.join("flake.nix"), "{ x = 1; }").unwrap();
        announce_flake_change(&mut state, &modified(1));
        assert_eq!(state.tree_view.notice, None);
    }

    #[test]
    fn a_session_that_loaded_no_flake_is_silent() {
        let (_dir, mut state) = flake_state();
        state.loaded_flake = None;
        std::fs::write(state.root.join("flake.nix"), "{ x = 1; }").unwrap();
        announce_flake_change(&mut state, &modified(0));
        assert_eq!(state.tree_view.notice, None);
    }
}
