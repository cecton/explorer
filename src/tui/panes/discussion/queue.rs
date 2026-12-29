/// Prompts waiting for their turn, next to start first. Never saved with the session.
#[derive(Clone, Debug, Default)]
pub struct TurnQueue {
    pub pending: Vec<crate::tui::panes::discussion::state::PendingTurn>,
    /// The head of the queue left it without a turn finishing: the next tick starts what follows.
    pub release: bool,
}

/// Forgets the prompt queued by `window`, when it has one.
pub(crate) fn drop_queue_entry(state: &mut crate::tui::state::AppState, window: usize) {
    let head = state
        .turn_queue
        .pending
        .first()
        .is_some_and(|entry| entry.window == window);
    let queued = state
        .turn_queue
        .pending
        .iter()
        .any(|entry| entry.window == window);
    state
        .turn_queue
        .pending
        .retain(|entry| entry.window != window);
    state.turn_queue.release |= head;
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
    use crate::tui::panes::discussion::state::PendingTurn;
    let Some(discussion) = state.discussions.get_mut(&window) else {
        return;
    };
    discussion.notice = None;
    let parent = discussion.node.clone();
    state.turn_queue.pending.push(PendingTurn {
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
        .turn_queue
        .pending
        .iter()
        .find(|entry| entry.parent.as_ref() == Some(parent))
        .cloned()
    else {
        return;
    };
    drop_queue_entry(state, entry.window);
    crate::tui::panes::discussion::queue::release(state, main_tx);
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
    crate::tui::panes::discussion::queue::release(state, main_tx);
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
        .turn_queue
        .pending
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
        .turn_queue
        .pending
        .first()
        .filter(|entry| entry.window == window)?;
    let until = entry
        .hold_until
        .filter(|until| *until > crate::util::time::now_secs())?;
    Some(Refusal::Quota { until }.into_reason())
}

/// Moves the prompt queued by `window` one place earlier or later.
pub(crate) fn move_queued(state: &mut crate::tui::state::AppState, window: usize, earlier: bool) {
    let queue = &mut state.turn_queue.pending;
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
        state.turn_queue.release |= index == 0 || target == 0;
    }
}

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
pub(crate) fn release(state: &mut crate::tui::state::AppState, main_tx: crate::signal::MainTx) {
    use crate::tui::panes::discussion::launch::Refusal;
    loop {
        let Some(entry) = state.turn_queue.pending.first().cloned() else {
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
            state.turn_queue.pending.remove(0);
            continue;
        };
        if discussion.node != entry.parent {
            discussion.notice =
                Some("this window moved on since the prompt was queued".to_string());
            state.turn_queue.pending.remove(0);
            continue;
        }
        let refusal = match crate::tui::panes::discussion::launch::launch_window(
            state,
            main_tx.clone(),
            id,
        ) {
            None | Some(Ok(())) => {
                state.turn_queue.pending.remove(0);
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
            Refusal::Busy(_) | Refusal::DirtyTree | Refusal::Untrusted | Refusal::Rejected(_) => {
                None
            }
        };
        let held = matches!(
            refusal,
            Refusal::Busy(_) | Refusal::DirtyTree | Refusal::Quota { .. }
        );
        let reason = refusal.into_reason();
        if held {
            if let Some(head) = state.turn_queue.pending.first_mut() {
                head.hold_until = hold_until;
            }
        } else {
            state.turn_queue.pending.remove(0);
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

#[cfg(test)]
mod tests {

    use crate::tui::panes::discussion::launch::Launch;
    use crate::tui::panes::discussion::launch::Refusal;
    use crate::tui::panes::discussion::launch::TurnKind;

    use crate::tui::panes::discussion::launch::start_turn;
    use crate::tui::panes::discussion::queue::drop_queue_entry;
    use crate::tui::panes::discussion::queue::move_queued;
    use crate::tui::panes::discussion::queue::ordinal;
    use crate::tui::panes::discussion::queue::queue_hint;
    use crate::tui::panes::discussion::queue::quota_hold;
    use crate::tui::panes::discussion::queue::take_back;

    #[tokio::test]
    async fn a_message_the_turn_never_read_goes_back_to_the_input() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        let node = start_turn(
            &mut state,
            main_tx.clone(),
            crate::tui::panes::discussion::test_support::feedback_launch(),
        )
        .unwrap();
        let handle = state.running_turns.get(&node).unwrap().clone();
        handle
            .live
            .lock()
            .injected
            .push_back("never read".to_string());

        // The window has something newer typed in it; the message lands under it.
        state.discussions.get_mut(&0).unwrap().node = Some(node.clone());
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("typed later");
        crate::tui::panes::discussion::queue::restore_injected(&mut state, &node, &handle);
        assert_eq!(
            state.discussions[&0].draft.text(),
            "typed later\nnever read"
        );

        // An empty input takes the message as is.
        state.discussions.get_mut(&0).unwrap().draft.clear();
        handle.live.lock().injected.push_back("again".to_string());
        crate::tui::panes::discussion::queue::restore_injected(&mut state, &node, &handle);
        assert_eq!(state.discussions[&0].draft.text(), "again");
    }

    #[test]
    fn ordinal_names_a_place_in_the_queue() {
        let places: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 101, 111]
            .into_iter()
            .map(ordinal)
            .collect();
        assert_eq!(
            places,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "101st",
                "111th"
            ]
        );
    }

    #[test]
    fn a_queued_prompt_moves_one_place_at_a_time_and_stops_at_the_ends() {
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        crate::tui::panes::discussion::test_support::queue(&mut state, &[7, 8, 9]);

        move_queued(&mut state, 9, true);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [7, 9, 8]
        );
        move_queued(&mut state, 9, true);
        move_queued(&mut state, 9, true);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [9, 7, 8]
        );
        move_queued(&mut state, 7, false);
        move_queued(&mut state, 7, false);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [9, 8, 7]
        );
        move_queued(&mut state, 4, true);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [9, 8, 7]
        );

        drop_queue_entry(&mut state, 8);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [9, 7]
        );
        assert!(
            queue_hint(&state, 7)
                .unwrap()
                .starts_with("queued · 2nd · ")
        );
        assert!(queue_hint(&state, 8).is_none());
    }

    #[test]
    fn take_back_takes_the_head_most_prompt_below_the_node() {
        use crate::conversation::NodeId;
        use crate::tui::panes::discussion::state::DiscussionState;
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        state.turn_queue.pending = vec![
            PendingTurn {
                window: 1,
                parent: Some(NodeId::new("a1")),
                hold_until: None,
            },
            PendingTurn {
                window: 2,
                parent: Some(NodeId::new("a1")),
                hold_until: None,
            },
        ];
        state.discussions.insert(
            2,
            DiscussionState {
                node: Some(NodeId::new("a1")),
                ..Default::default()
            },
        );
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("queued text");

        take_back(
            &mut state,
            tokio::sync::mpsc::channel(1).0,
            &NodeId::new("a3"),
        );
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [1, 2]
        );

        // The head-most entry leaves the queue and its text stays its window's draft;
        // release then drops the other window's entry, whose draft is empty.
        take_back(&mut state, main_tx, &NodeId::new("a1"));
        assert!(state.turn_queue.pending.is_empty());
        assert_eq!(state.discussions[&1].draft.text(), "queued text");
    }

    #[tokio::test]
    async fn a_copy_still_being_made_holds_the_repository_and_the_queue_in_order() {
        use crate::agent::Mode;
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(false));

        // A copy still being walked reads the tree: the commit waits for the walk to end.
        let commit = Launch {
            kind: TurnKind::Prompt(Mode::Commit),
            ..crate::tui::panes::discussion::test_support::feedback_launch()
        };
        let Err(Refusal::Busy(reason)) = start_turn(&mut state, main_tx.clone(), commit) else {
            panic!("a commit started while a copy was being made");
        };
        assert!(
            reason.contains("1 feedback turn is still copying"),
            "{reason}"
        );

        // The commit is first in the queue: a feedback prompt behind it does not jump ahead.
        for (window, text) in [(0, "/commit"), (1, "look at x")] {
            state
                .discussions
                .get_mut(&window)
                .unwrap()
                .draft
                .set_text(text);
        }
        let parent = state.discussions[&0].node.clone();
        state.turn_queue.pending = vec![
            PendingTurn {
                window: 0,
                parent,
                hold_until: None,
            },
            PendingTurn {
                window: 1,
                parent: Some(NodeId::new("a2")),
                hold_until: None,
            },
        ];
        crate::tui::panes::discussion::queue::release(&mut state, main_tx.clone());
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [0, 1]
        );
        assert_eq!(state.running_turns.len(), 1);
        assert_eq!(state.discussions[&0].notice, None);
        assert_eq!(state.discussions[&1].notice, None);

        // The copy is made: the commit starts without waiting for the turn made in it.
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(true));
        crate::tui::panes::discussion::queue::release(&mut state, main_tx);
        assert_eq!(state.running_turns.len(), 2);
        assert!(!crate::tui::panes::discussion::test_support::queued_windows(&state).contains(&0));
    }

    #[test]
    fn dropping_the_head_of_the_queue_asks_for_a_release() {
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.turn_queue.pending = vec![
            PendingTurn {
                window: 0,
                parent: None,
                hold_until: None,
            },
            PendingTurn {
                window: 1,
                parent: None,
                hold_until: None,
            },
        ];
        crate::tui::panes::discussion::queue::drop_queue_entry(&mut state, 1);
        assert!(!state.turn_queue.release);
        crate::tui::panes::discussion::queue::drop_queue_entry(&mut state, 0);
        assert!(state.turn_queue.release);
    }

    #[test]
    fn moving_a_prompt_past_a_quota_held_head_asks_for_a_release() {
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.turn_queue.pending = vec![
            PendingTurn {
                window: 0,
                parent: None,
                hold_until: Some(crate::util::time::now_secs() + 3600),
            },
            PendingTurn {
                window: 1,
                parent: None,
                hold_until: None,
            },
        ];
        crate::tui::panes::discussion::queue::move_queued(&mut state, 1, true);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [1, 0]
        );
        assert!(state.turn_queue.release);
    }

    #[test]
    fn taking_back_a_queued_prompt_clears_the_held_notice() {
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.turn_queue.pending = vec![PendingTurn {
            window: 1,
            parent: None,
            hold_until: None,
        }];
        state.discussions.get_mut(&1).unwrap().notice =
            Some("the working tree has uncommitted changes · Enter:Retry".to_string());
        crate::tui::panes::discussion::queue::drop_queue_entry(&mut state, 1);
        assert_eq!(state.discussions[&1].notice, None);
    }

    #[tokio::test]
    async fn a_prompt_sent_behind_a_held_commit_queues_behind_it() {
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(false));
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/commit");
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/compact");
        let parent = state.discussions[&0].node.clone();
        state.turn_queue.pending = vec![PendingTurn {
            window: 0,
            parent,
            hold_until: None,
        }];

        // A compact turn would be admitted beside the copy, but the commit ahead of it waits.
        crate::tui::panes::discussion::launch::send(&mut state, main_tx, 1);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [0, 1]
        );
        assert_eq!(state.running_turns.len(), 1);
    }

    #[test]
    fn a_queued_prompt_that_cannot_be_sent_leaves_the_queue() {
        use crate::conversation::NodeId;
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        state.discussions.get_mut(&0).unwrap().draft.set_text("go");
        state.discussions.get_mut(&1).unwrap().draft.set_text("   ");
        state.turn_queue.pending = vec![
            PendingTurn {
                window: 5,
                parent: None,
                hold_until: None,
            },
            PendingTurn {
                window: 1,
                parent: Some(NodeId::new("a2")),
                hold_until: None,
            },
            PendingTurn {
                window: 0,
                parent: None,
                hold_until: None,
            },
        ];

        crate::tui::panes::discussion::queue::release(&mut state, main_tx);

        assert!(state.turn_queue.pending.is_empty());
        assert!(state.running_turns.is_empty());
        assert!(state.discussions[&1].notice.is_none());
        assert_eq!(
            state.discussions[&0].notice.as_deref(),
            Some("this window moved on since the prompt was queued")
        );
        assert_eq!(state.discussions[&0].draft.text(), "go");
    }

    #[test]
    fn a_hold_that_lifts_into_a_still_used_up_quota_is_held_again() {
        use crate::conversation::NodeId;
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        state.discussions.get_mut(&0).unwrap().draft.set_text("go");
        let resets_at = crate::util::time::now_secs() + 3600;
        state.usage.insert(
            "mock".to_string(),
            crate::usage::Usage::used_up(Some(resets_at)),
        );
        state.turn_queue.pending = vec![PendingTurn {
            window: 0,
            parent: Some(NodeId::new("a1")),
            hold_until: Some(crate::util::time::now_secs() - 1),
        }];

        crate::tui::panes::discussion::queue::release(&mut state, main_tx);

        // The quota is still used up: the prompt waits for the new reset, not a failure.
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [0]
        );
        assert_eq!(state.turn_queue.pending[0].hold_until, Some(resets_at));
        assert_eq!(state.discussions[&0].notice, None);
        let hold = quota_hold(&state, 0).unwrap();
        assert!(hold.starts_with("the quota is used up"), "{hold}");
    }
}
