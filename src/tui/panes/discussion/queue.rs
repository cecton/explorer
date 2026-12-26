/// Forgets the prompt queued by `window`, when it has one.
pub(crate) fn drop_queue_entry(state: &mut crate::tui::state::AppState, window: usize) {
    let head = state
        .queued_turns
        .first()
        .is_some_and(|entry| entry.window == window);
    let queued = state
        .queued_turns
        .iter()
        .any(|entry| entry.window == window);
    state.queued_turns.retain(|entry| entry.window != window);
    state.release_pending |= head;
    // The notice said the prompt waited in the queue; once taken back it is a draft again.
    if queued && let Some(discussion) = state.discussions.get_mut(&window) {
        discussion.notice = None;
    }
}

/// Queues the prompt of `window` under the node it shows, to start once the running
/// turns have ended, or at `hold_until` when the quota of its model is used up.
pub(crate) fn enqueue(
    state: &mut crate::tui::state::AppState,
    window: usize,
    hold_until: Option<i64>,
) {
    use crate::tui::state::PendingTurn;
    let Some(discussion) = state.discussions.get_mut(&window) else {
        return;
    };
    discussion.notice = None;
    let parent = discussion.node.clone();
    state.queued_turns.push(PendingTurn {
        window,
        parent,
        hold_until,
    });
}

/// Takes back the head-most prompt queued below `parent`, if any: it returns to the
/// draft of the window that queued it, and the queue moves up.
pub(crate) fn take_back(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    parent: &crate::conversation::NodeId,
) {
    let Some(entry) = state
        .queued_turns
        .iter()
        .find(|entry| entry.parent.as_ref() == Some(parent))
        .cloned()
    else {
        return;
    };
    drop_queue_entry(state, entry.window);
    crate::tui::panes::discussion::DiscussionComponent::release_queue(state, main_tx);
}

/// Takes back the prompt window `window` queued, if any. Its text stays the draft of
/// that window. A window on a new conversation queues with no parent, so its entry is
/// found by window, not by the node it will follow.
pub(crate) fn take_back_window(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    window: usize,
) {
    drop_queue_entry(state, window);
    crate::tui::panes::discussion::DiscussionComponent::release_queue(state, main_tx);
}

pub(crate) fn ordinal(rank: usize) -> String {
    let suffix = match (rank % 10, rank % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{rank}{suffix}")
}

/// Status line part of a window whose prompt is queued: its place and the keys that act
/// on it.
pub(crate) fn queue_hint(state: &crate::tui::state::AppState, window: usize) -> Option<String> {
    let index = state
        .queued_turns
        .iter()
        .position(|entry| entry.window == window)?;
    Some(format!(
        "queued · {} · Ctrl+Plus/Minus:Priority · Esc:Take back",
        ordinal(index + 1)
    ))
}

/// Why the prompt queued by `window` waits, while its quota hold lasts. Derived on every
/// frame so it cannot outlive the hold.
pub(crate) fn quota_hold(state: &crate::tui::state::AppState, window: usize) -> Option<String> {
    use crate::tui::panes::discussion::launch::Refusal;
    // Only the head waits on its hold: behind another prompt, the hold lifting starts nothing.
    let entry = state
        .queued_turns
        .first()
        .filter(|entry| entry.window == window)?;
    let until = entry
        .hold_until
        .filter(|until| *until > crate::util::time::now_secs())?;
    Some(Refusal::Quota { until }.into_reason())
}

/// Moves the prompt queued by `window` one place earlier or later.
pub(crate) fn move_queued(state: &mut crate::tui::state::AppState, window: usize, earlier: bool) {
    let queue = &mut state.queued_turns;
    let Some(index) = queue.iter().position(|entry| entry.window == window) else {
        return;
    };
    let target = if earlier {
        index.checked_sub(1)
    } else {
        Some(index + 1).filter(|next| *next < queue.len())
    };
    if let Some(target) = target {
        queue.swap(index, target);
        // A new head may have no hold of its own while the old one waited on a quota:
        // nothing else would start it before the next turn ends.
        state.release_pending |= index == 0 || target == 0;
    }
}

impl crate::tui::panes::discussion::DiscussionComponent {
    /// Gives the messages the user sent that the turn never read back to the windows
    /// showing `node`, under whatever they hold now.
    pub(crate) fn restore_injected(
        state: &mut crate::tui::state::AppState,
        node: &crate::conversation::NodeId,
        handle: &crate::agent::turn::TurnHandle,
    ) {
        let pending = handle.live.lock().take_injected();
        if pending.is_empty() {
            return;
        }
        let shown: Vec<usize> = state
            .discussions
            .iter()
            .filter(|(_, discussion)| discussion.node.as_ref() == Some(node))
            .map(|(id, _)| *id)
            .collect();
        let Some(&first) = shown.first() else {
            return;
        };
        if let Some(discussion) = state.discussions.get_mut(&first) {
            let mut text = discussion.draft.text().to_string();
            for content in &pending {
                if !text.trim().is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(content);
            }
            discussion.draft.set_text(text);
        }
        state.mark_session_dirty();
    }

    /// Starts the queued prompts in order, for as long as each is admitted and none
    /// waits on its quota.
    pub(crate) fn release_queue(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
    ) {
        use crate::tui::panes::discussion::launch::Refusal;
        loop {
            let Some(entry) = state.queued_turns.first().cloned() else {
                return;
            };
            if entry
                .hold_until
                .is_some_and(|until| until > crate::util::time::now_secs())
            {
                return;
            }
            let id = entry.window;
            let Some(discussion) = state.discussions.get_mut(&id) else {
                state.queued_turns.remove(0);
                continue;
            };
            if discussion.node != entry.parent {
                discussion.notice =
                    Some("this window moved on since the prompt was queued".to_string());
                state.queued_turns.remove(0);
                continue;
            }
            let refusal = match crate::tui::panes::discussion::launch::launch_window(
                state,
                main_tx.clone(),
                id,
            ) {
                None | Some(Ok(())) => {
                    state.queued_turns.remove(0);
                    if let Some(discussion) = state.discussions.get_mut(&id) {
                        discussion.notice = None;
                    }
                    continue;
                }
                Some(Err(refusal)) => refusal,
            };
            let busy = matches!(refusal, Refusal::Busy(_));
            let hold_until = match &refusal {
                Refusal::Quota { until } => Some(*until),
                Refusal::Busy(_)
                | Refusal::DirtyTree
                | Refusal::Untrusted
                | Refusal::Rejected(_) => None,
            };
            let held = matches!(
                refusal,
                Refusal::Busy(_) | Refusal::DirtyTree | Refusal::Quota { .. }
            );
            let reason = refusal.into_reason();
            if held {
                if let Some(head) = state.queued_turns.first_mut() {
                    head.hold_until = hold_until;
                }
            } else {
                state.queued_turns.remove(0);
            }
            if let Some(discussion) = state.discussions.get_mut(&id) {
                discussion.notice = match (held, hold_until) {
                    (false, _) => Some(reason),
                    // The status line derives the quota hold from the queue entry.
                    (true, Some(_)) => None,
                    // "queued" already says it, and the end of the blocking turn retries.
                    (true, None) if busy => None,
                    (true, None) => Some(format!("{reason} · Enter:Retry")),
                };
            }
            if held {
                return;
            }
        }
    }

    /// Settles the turn of `node` that ended with `outcome` and moves the queue on.
    pub(crate) fn turn_finished(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        node: &crate::conversation::NodeId,
        outcome: &crate::conversation::metadata::TurnOutcome,
    ) {
        use crate::conversation::NodeStatus;
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::git_log::GitLogPaneComponent;
        let finished = state.running_turns.remove(node);
        if let Some(handle) = &finished {
            let (reply, work_log) = {
                let live = handle.live.lock();
                (live.reply.clone(), live.work_log.clone())
            };
            for (id, discussion) in state.discussions.iter_mut() {
                if discussion.node.as_ref() == Some(node) {
                    discussion.show_finished_turn(&reply, &work_log);
                    if outcome.status == NodeStatus::Done {
                        discussion.thinking.clear();
                        state
                            .pane_manager
                            .set_window_scroll(&Window::Discussion(*id), 0);
                    }
                }
            }
        }
        let updated = state
            .conversations
            .write()
            .update_meta(node, |meta| meta.record_outcome(outcome));
        if let Err(e) = updated {
            tracing::warn!("failed to save the outcome of {}: {e}", node.as_str());
        }
        // A failed turn does not hand its prompt back: the input stays as the
        // user left it, and a message sent there resumes the turn.
        //
        // What the user sent that the turn never read goes back to the input
        // rather than vanishing with it.
        if let Some(handle) = &finished {
            Self::restore_injected(state, node, handle);
        }
        // A turn may have moved HEAD or discarded its work: refresh what shows git state.
        for (id, win) in &state.git_logs {
            GitLogPaneComponent::reload_log(state.repo.clone(), main_tx.clone(), *id, &win.source);
        }
        Self::release_queue(state, main_tx.clone());
        crate::tui::after_agents::arm(state, main_tx.clone());
        state.spawn_status_check(main_tx);
    }
}
