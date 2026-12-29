use std::time::Instant;
/// One-line description of the outcome of a node. A failure comes last, as one line, with
/// the byte range it takes in the text, for the error color.
pub(crate) fn status_text(
    meta: &crate::conversation::metadata::Metadata,
) -> (String, Option<std::ops::Range<usize>>) {
    use crate::conversation::NodeStatus;
    use crate::conversation::NodeType;
    let kind = match meta.node_type {
        Some(NodeType::Compact) => "compact",
        _ => "",
    };
    let mut text = match meta.status {
        Some(NodeStatus::Cancelled) => "cancelled".to_string(),
        Some(NodeStatus::Running) => "running".to_string(),
        Some(NodeStatus::Done) => "done".to_string(),
        Some(NodeStatus::Failed) | None => String::new(),
    };
    fn push(text: &mut String, part: &str) {
        if !part.is_empty() {
            if !text.is_empty() {
                text.push_str(" · ");
            }
            text.push_str(part);
        }
    }
    push(&mut text, kind);
    let hashes: Vec<String> = meta
        .commits
        .iter()
        .map(|hash| hash.chars().take(7).collect())
        .collect();
    push(&mut text, &hashes.join(" "));
    if let Some(model) = meta.model_label() {
        push(&mut text, &model);
    }
    if let Some(tokens) = meta.tokens_in {
        push(&mut text, &fmt_tokens(tokens));
    }
    if let Some(cached) = meta.cached_in {
        push(&mut text, &format!("{} cached", fmt_tokens(cached)));
    }
    if let Some(secs) = meta.secs {
        push(&mut text, &fmt_elapsed(secs));
    }
    if meta.status != Some(NodeStatus::Failed) {
        return (text, None);
    }
    // Provider errors can be a JSON blob over many lines: the first one says enough.
    let error = meta.error.as_deref().unwrap_or("unknown error");
    let error = error.lines().next().unwrap_or_default();
    let start = text.len() + if text.is_empty() { 0 } else { " · ".len() };
    push(&mut text, &format!("failed: {error}"));
    let end = text.len();
    (text, Some(start..end))
}

/// Size of the context of a turn: `962`, `96k`, `1.2M`.
pub(crate) fn fmt_tokens(tokens: u64) -> String {
    match tokens {
        0..1000 => tokens.to_string(),
        1000..1_000_000 => format!("{}k", tokens / 1000),
        _ => format!("{}.{}M", tokens / 1_000_000, tokens % 1_000_000 / 100_000),
    }
}

/// How long a turn ran or has been running: `5s`, `2m 5s`, `1h 0m 5s`.
pub(crate) fn fmt_elapsed(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s}s"),
        _ => format!("{h}h {m}m {s}s"),
    }
}

/// Whether the work log of the node shown is displayed: only until the node is done and
/// has a reply.
pub(crate) fn work_log_shown(
    tree: &crate::conversation::ConversationTree,
    discussion: &crate::tui::panes::discussion::state::DiscussionState,
) -> bool {
    use crate::conversation::NodeStatus;
    let done = crate::tui::panes::discussion::launch::shown_meta(tree, discussion)
        .is_some_and(|meta| meta.status == Some(NodeStatus::Done));
    !done || discussion.reply.trim().is_empty()
}

/// Hint of the input of a window whose node's turn stopped: sending a message there
/// resumes the turn, the way `/continue` does.
pub(crate) fn resume_hint(
    state: &crate::tui::state::AppState,
    discussion: &crate::tui::panes::discussion::state::DiscussionState,
) -> Option<String> {
    if !discussion.draft.text().trim().is_empty() {
        return None;
    }
    crate::tui::panes::discussion::launch::resumes_on_message(state, discussion)
        .then(|| "sending a message resumes the interrupted turn".to_string())
}

/// Status line of window `id`: the progress of a running turn, the place of its prompt in
/// the queue, or the outcome of the node shown, followed by what needs attention: the
/// window's notice and a quota hold on its prompt. The range is that part of the text, for
/// the error color; it always runs to the end of the text.
pub(crate) fn status_line(
    state: &crate::tui::state::AppState,
    id: usize,
    discussion: &crate::tui::panes::discussion::state::DiscussionState,
) -> (String, Option<std::ops::Range<usize>>) {
    if !discussion.loaded {
        return ("Loading…".to_string(), None);
    }
    let (mut text, mut alert) = base_status(state, id, discussion);
    let hold = crate::tui::panes::discussion::queue::quota_hold(state, id);
    let appended = discussion.notice.iter().chain(hold.iter());
    for part in appended {
        if !text.is_empty() {
            text.push_str(" · ");
        }
        let start = alert.as_ref().map_or(text.len(), |alert| alert.start);
        text.push_str(part);
        alert = Some(start..text.len());
    }
    (text, alert)
}

fn base_status(
    state: &crate::tui::state::AppState,
    id: usize,
    discussion: &crate::tui::panes::discussion::state::DiscussionState,
) -> (String, Option<std::ops::Range<usize>>) {
    let queued = crate::tui::panes::discussion::queue::queue_hint(state, id);
    let Some(node) = &discussion.node else {
        let help = "Enter:Send  Shift+Enter:New line";
        return (queued.unwrap_or_else(|| help.to_string()), None);
    };
    if let Some(handle) = state.running_turns.get(node) {
        let mut text = progress_text(&handle.live.lock(), handle.started, state.spinner_tick);
        text.push_str(" · ");
        text.push_str(queued.as_deref().unwrap_or("Esc:Cancel"));
        return (text, None);
    }
    if let Some(queued) = queued {
        return (queued, None);
    }
    crate::tui::panes::discussion::launch::shown_meta(&state.conversations.read(), discussion)
        .map(status_text)
        .unwrap_or_default()
}

/// Where the red part of a wrapped status row begins, as a byte of `line`, which starts at
/// byte `offset` of the text; `None` when the row has none of it.
pub(crate) fn alert_split(
    alert: Option<&std::ops::Range<usize>>,
    offset: usize,
    line: &str,
) -> Option<usize> {
    let split = alert?.start.saturating_sub(offset);
    (split < line.len()).then_some(split)
}

/// The progress of a turn started at `started`: spinner, time, activity and context size.
fn progress_text(
    live: &crate::agent::turn::live::LiveTurn,
    started: Instant,
    spinner_tick: u8,
) -> String {
    let elapsed = started.elapsed();
    let spinner = crate::agent::turn::spinner_char(spinner_tick);
    let time = fmt_elapsed(elapsed.as_secs());
    let mut text = match (&live.activity, live.reply.is_empty()) {
        (Some(activity), _) => format!("{spinner} running {time} · {activity}"),
        (None, true) => format!("{spinner} thinking {time}"),
        (None, false) => format!("{spinner} running {time}"),
    };
    if let Some(tokens) = live.tokens_in {
        text.push_str(&format!(" · {}", fmt_tokens(tokens)));
    }
    if let Some(cached) = live.cached_in {
        text.push_str(&format!(" · {} cached", fmt_tokens(cached)));
    }
    text
}

pub(crate) fn model_picker_chord(keymap: &crate::tui::keymap::Keymap) -> String {
    use crate::tui::keymap::Action;
    let key = keymap
        .leader_key_for(Action::OpenModelPicker)
        .map(|key| crate::tui::keymap::hint(&key))
        .unwrap_or_default();
    format!("{} {key}", crate::tui::keymap::hint(&keymap.leader_key))
}

#[cfg(test)]
mod tests {

    use crate::tui::panes::discussion::queue::queue_hint;
    use crate::tui::panes::discussion::queue::quota_hold;

    use crate::tui::panes::discussion::status::fmt_elapsed;
    use crate::tui::panes::discussion::status::fmt_tokens;
    use crate::tui::panes::discussion::status::resume_hint;
    use crate::tui::panes::discussion::status::status_line;
    use crate::tui::panes::discussion::status::status_text;

    #[test]
    fn token_counts_are_abbreviated() {
        assert_eq!(fmt_tokens(0), "0");
        assert_eq!(fmt_tokens(999), "999");
        assert_eq!(fmt_tokens(1000), "1k");
        assert_eq!(fmt_tokens(1200), "1k");
        assert_eq!(fmt_tokens(28937), "28k");
        assert_eq!(fmt_tokens(1_000_000), "1.0M");
        assert_eq!(fmt_tokens(1_234_567), "1.2M");
    }

    #[test]
    fn status_text_names_the_compact_type() {
        let (_tmp, tree, id) = crate::tui::panes::discussion::test_support::node_with_metadata(
            "type: compact\nstatus: done\ntokens-in: 1200\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "done · compact · 1k");
        assert_eq!(alert, None);
    }

    #[test]
    fn status_text_does_not_repeat_a_commit_mode() {
        let (_tmp, tree, id) = crate::tui::panes::discussion::test_support::node_with_metadata(
            "type: commit\nstatus: done\ncommits: 0123456789abcdef 89abcdef01234567\ntokens-in: 1200\ncached-in: 1152\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "done · 0123456 89abcde · 1k · 1k cached");
        assert_eq!(alert, None);
    }

    #[test]
    fn status_text_shows_the_cache_hits_of_the_context() {
        let (_tmp, tree, id) = crate::tui::panes::discussion::test_support::node_with_metadata(
            "type: feedback\nstatus: done\ntokens-in: 28937\ncached-in: 28416\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "done · 28k · 28k cached");
        assert_eq!(alert, None);
    }

    #[test]
    fn status_text_does_not_repeat_the_feedback_mode() {
        let (_tmp, tree, id) = crate::tui::panes::discussion::test_support::node_with_metadata(
            "type: feedback\nstatus: done\ntokens-in: 28937\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "done · 28k");
        assert_eq!(alert, None);
    }

    #[test]
    fn status_text_reports_the_error_of_a_failed_node() {
        let (_tmp, tree, id) = crate::tui::panes::discussion::test_support::node_with_metadata(
            "type: feedback\nstatus: failed\nerror: rate limited\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "failed: rate limited");
        assert_eq!(alert, Some(0..text.len()));
    }

    #[test]
    fn the_red_part_of_a_failed_node_is_its_error_alone() {
        let (_tmp, tree, id) = crate::tui::panes::discussion::test_support::node_with_metadata(
            "type: feedback\nstatus: failed\nerror: rate limited\n{\"detail\": 1}\ntokens-in: 1200\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "1k · failed: rate limited");
        assert_eq!(&text[alert.unwrap()], "failed: rate limited");
    }

    #[test]
    fn elapsed_time_drops_the_leading_zero_units_only() {
        assert_eq!(fmt_elapsed(0), "0s");
        assert_eq!(fmt_elapsed(59), "59s");
        assert_eq!(fmt_elapsed(60), "1m 0s");
        assert_eq!(fmt_elapsed(125), "2m 5s");
        assert_eq!(fmt_elapsed(3605), "1h 0m 5s");
        assert_eq!(fmt_elapsed(3725), "1h 2m 5s");
    }

    #[test]
    fn status_line_shows_the_place_of_a_queued_prompt() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        let (idle, _) = status_line(&state, 0, &state.discussions[&0]);
        assert!(!idle.contains("queued"));

        crate::tui::panes::discussion::test_support::queue(&mut state, &[1, 0]);
        let (status, alert) = status_line(&state, 0, &state.discussions[&0]);
        assert!(status.starts_with("queued · 2nd · "));
        assert!(status.ends_with("Esc:Take back"));
        assert_eq!(alert, None);
    }

    #[test]
    fn a_quota_hold_shows_only_on_the_head_of_the_queue() {
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        let until = crate::util::time::now_secs() + 3600;
        state.turn_queue.pending = vec![
            PendingTurn {
                window: 1,
                parent: None,
                hold_until: None,
            },
            PendingTurn {
                window: 0,
                parent: None,
                hold_until: Some(until),
            },
        ];
        let hint = queue_hint(&state, 0).unwrap();
        assert!(hint.starts_with("queued · 2nd · "), "{hint}");

        state.turn_queue.pending.swap(0, 1);
        let hint = queue_hint(&state, 0).unwrap();
        assert!(hint.starts_with("queued · 1st · "), "{hint}");
        assert!(quota_hold(&state, 0).is_some());
    }

    #[test]
    fn a_notice_is_the_red_end_of_the_status_line() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        crate::tui::panes::discussion::test_support::queue(&mut state, &[0]);
        state.discussions.get_mut(&0).unwrap().notice = Some("nope".to_string());
        let (status, alert) = status_line(&state, 0, &state.discussions[&0]);
        assert!(status.starts_with("queued · 1st · "), "{status}");
        assert_eq!(&status[alert.unwrap()], "nope");
    }

    #[test]
    fn the_quota_hold_ends_with_its_time() {
        use crate::tui::panes::discussion::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.turn_queue.pending = vec![PendingTurn {
            window: 0,
            parent: None,
            hold_until: Some(crate::util::time::now_secs() + 3600),
        }];
        let (status, alert) = status_line(&state, 0, &state.discussions[&0]);
        assert!(status.starts_with("queued · 1st · "), "{status}");
        assert!(
            status[alert.unwrap()].starts_with("the quota is used up"),
            "{status}"
        );

        state.turn_queue.pending[0].hold_until = Some(crate::util::time::now_secs() - 1);
        assert_eq!(status_line(&state, 0, &state.discussions[&0]).1, None);
    }

    #[test]
    fn the_empty_input_of_an_interrupted_node_says_a_message_resumes_it() {
        let (_tmp, state) = crate::tui::panes::discussion::test_support::state_with_failed_child();
        // Window 1 shows the failed a2; window 0 shows the done a1.
        assert_eq!(
            resume_hint(&state, &state.discussions[&1]).as_deref(),
            Some("sending a message resumes the interrupted turn")
        );
        assert!(resume_hint(&state, &state.discussions[&0]).is_none());
    }
}
