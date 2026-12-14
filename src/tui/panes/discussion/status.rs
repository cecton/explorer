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
    discussion: &crate::tui::state::DiscussionState,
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
    discussion: &crate::tui::state::DiscussionState,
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
    discussion: &crate::tui::state::DiscussionState,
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
    discussion: &crate::tui::state::DiscussionState,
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
