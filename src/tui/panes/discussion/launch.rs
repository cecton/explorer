use std::sync::Arc;
/// What a turn is asked to do.
pub(crate) enum TurnKind {
    /// A prompt run in a mode: feedback, or commit for the built-in `/commit`.
    Prompt(crate::agent::Mode),
    /// A custom command sent without the mode's system prompt: nothing tells its turn
    /// that the tree is a lab, so its work is kept and closed like a commit turn.
    NoSystemPrompt,
    /// The built-in `/compact`: summarize the branch so far.
    Compact { instructions: String },
    /// The built-in `/continue`: resume the turn of an interrupted node in the mode it
    /// ran, replaying its transcript and adding a note of how it ended. `system_prompt`
    /// is whether that turn ran under the mode's system prompt.
    Continue {
        mode: crate::agent::Mode,
        system_prompt: bool,
    },
    /// The built-in `/update`: a commit turn that verifies the knowledge base, never nudged.
    Update,
}

/// A turn to start: a new node under `parent`, or a new root.
pub(crate) struct Launch {
    pub parent: Option<crate::conversation::NodeId>,
    /// Text stored as the node's `prompt.md`.
    pub prompt: String,
    /// The prompt as typed, when a slash command expanded it into `prompt`.
    pub input: Option<String>,
    pub kind: TurnKind,
    /// Slash command the prompt was expanded from: a custom one, or `/update`.
    pub command: Option<String>,
    pub spec: crate::model_spec::ModelSpec,
    /// Item the new node is linked to before its turn starts, so the turn's context
    /// already names it.
    pub investigates: Option<crate::todo::TodoId>,
}

impl Launch {
    /// The turn of an existing node, to run again as it was sent: same prompt, mode and
    /// command. `prompt` is the node's `prompt.md`.
    pub(crate) fn replay(
        tree: &crate::conversation::ConversationTree,
        node: &crate::conversation::NodeId,
        prompt: String,
        spec: crate::model_spec::ModelSpec,
    ) -> Option<Self> {
        use crate::agent::commands::Expansion;
        use crate::conversation::NodeType;
        let source = tree.node(node)?;
        let kind = match source.meta.node_type {
            Some(NodeType::Compact) => match crate::agent::commands::expand(&prompt, &[]) {
                Expansion::Compact { instructions } => TurnKind::Compact { instructions },
                Expansion::Prompt { .. }
                | Expansion::Commit { .. }
                | Expansion::Continue { .. }
                | Expansion::Update { .. } => TurnKind::Compact {
                    instructions: String::new(),
                },
            },
            // The update command leaves no trace but its name, which says what the turn was.
            Some(NodeType::Commit)
                if source.meta.command.as_deref() == Some(crate::agent::commands::UPDATE) =>
            {
                TurnKind::Update
            }
            _ if source.meta.no_system_prompt => TurnKind::NoSystemPrompt,
            _ => TurnKind::Prompt(node_mode(source)),
        };
        Some(Self {
            parent: source.parent.clone(),
            prompt,
            input: None,
            kind,
            command: source.meta.command.clone(),
            spec,
            investigates: None,
        })
    }
}

/// Why a turn did not start.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Running turns keep the prompt waiting: it can start once they have ended.
    Busy(String),
    /// The quota of the model is used up: the prompt waits until `until`, epoch seconds.
    Quota {
        until: i64,
    },
    /// The working tree has uncommitted changes.
    DirtyTree,
    /// The repository is not trusted yet: no agent runs in it before the user says so.
    Untrusted,
    Rejected(String),
}

impl Refusal {
    pub(crate) fn into_reason(self) -> String {
        match self {
            Self::Busy(reason) => reason,
            Self::Quota { until } => format!(
                "the quota is used up until {}",
                crate::util::time::local_clock(until)
            ),
            Self::DirtyTree => {
                "the working tree has uncommitted changes; commit or stash them first".to_string()
            }
            Self::Untrusted => {
                "this repository is not trusted yet: run scan, read its report, then \
                 trust on the command line to allow agents here"
                    .to_string()
            }
            Self::Rejected(reason) => reason,
        }
    }
}

/// Composes the draft of window `id`, starts its turn and points the window at the new
/// node: `None` when there is nothing to send, `Ok(())` once the turn runs, the refusal
/// when it cannot. A refused window is left as it was.
pub(crate) fn launch_window(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    id: usize,
) -> Option<Result<(), Refusal>> {
    let launch = match compose_launch(state, id)? {
        Ok(launch) => launch,
        Err(refusal) => return Some(Err(refusal)),
    };
    let prompt = launch.prompt.clone();
    match start_turn(state, main_tx, launch) {
        Ok(node) => {
            if let Some(discussion) = state.discussions.get_mut(&id) {
                discussion.investigates = None;
            }
            crate::tui::panes::discussion::launch::apply_sent(state, id, node, prompt);
            Some(Ok(()))
        }
        Err(refusal) => Some(Err(refusal)),
    }
}

/// Sends the draft of window `id`. A turn running on the node it shows takes it
/// directly: it joins the loop at its next round and the draft is cleared. A prompt
/// for any other turn is queued, and stays in the input until its turn starts. A
/// refused send keeps the draft and explains itself in the window's notice.
pub(crate) fn send(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    id: usize,
) {
    use crate::tui::modal::model_picker;
    use crate::tui::modal::model_picker::ModelPickerPurpose;
    use crate::tui::panes::discussion::launch::Refusal;
    if crate::tui::panes::discussion::launch::inject(state, id) {
        return;
    }
    let has_model = {
        let Some(discussion) = state.discussions.get(&id) else {
            return;
        };
        if discussion.draft.text().trim().is_empty() {
            return;
        }
        discussion.model.is_some()
    };
    // A queue held back goes first, so that this prompt cannot overtake it.
    crate::tui::panes::discussion::queue::release(state, main_tx.clone());
    if state
        .turn_queue
        .pending
        .iter()
        .any(|entry| entry.window == id)
    {
        return;
    }
    if !has_model {
        model_picker::open(state, main_tx, ModelPickerPurpose::Window(id));
        return;
    }
    let launched = if state.turn_queue.pending.is_empty() {
        crate::tui::panes::discussion::launch::launch_window(state, main_tx, id)
    } else {
        Some(Err(Refusal::Busy(
            "prompts are queued ahead of this one".to_string(),
        )))
    };
    match launched {
        None | Some(Ok(())) => {}
        Some(Err(Refusal::Busy(_))) => {
            crate::tui::panes::discussion::queue::enqueue(state, id, None);
        }
        Some(Err(Refusal::Quota { until })) => {
            crate::tui::panes::discussion::queue::enqueue(state, id, Some(until));
        }
        Some(Err(refusal)) => {
            if let Some(discussion) = state.discussions.get_mut(&id) {
                discussion.notice = Some(refusal.into_reason());
            }
        }
    }
}

/// Hands the draft of window `id` to the turn running on the node it shows, when
/// there is one: it joins the loop at its next round and the draft is cleared.
/// Returns whether it did.
fn inject(state: &mut crate::tui::state::AppState, id: usize) -> bool {
    let Some(discussion) = state.discussions.get_mut(&id) else {
        return false;
    };
    let typed = discussion.draft.text().trim().to_string();
    if typed.is_empty() {
        return false;
    }
    let running = discussion
        .node
        .clone()
        .and_then(|node| state.running_turns.get(&node));
    let Some(handle) = running else {
        return false;
    };
    {
        let mut live = handle.live.lock();
        if live.closed {
            return false;
        }
        live.injected.push_back(typed);
    }
    discussion.draft.clear();
    discussion.notice = None;
    state.mark_session_dirty();
    true
}

/// Makes window `id` show `node`, the node its draft was just sent as.
fn apply_sent(
    state: &mut crate::tui::state::AppState,
    id: usize,
    node: crate::conversation::NodeId,
    prompt: String,
) {
    let Some(discussion) = state.discussions.get_mut(&id) else {
        return;
    };
    discussion.node = Some(node);
    discussion.prompt = prompt;
    discussion.reply.clear();
    discussion.work_log.clear();
    discussion.log_start = 0;
    discussion.thinking.clear();
    discussion.draft.clear();
    discussion.loaded = true;
    discussion.notice = None;
    discussion.content_revision += 1;
    crate::tui::panes::discussion::document::start_view(state, id);
}

/// Whether the node shown by Discussion window `id` has a turn running.
pub(crate) fn window_is_running(state: &crate::tui::state::AppState, id: usize) -> bool {
    state
        .discussions
        .get(&id)
        .and_then(|discussion| discussion.node.as_ref())
        .is_some_and(|node| state.running_turns.contains_key(node))
}

/// What the turn of the node window `discussion` shows has produced so far, while it runs.
pub(crate) fn running_output(
    state: &crate::tui::state::AppState,
    discussion: &crate::tui::panes::discussion::state::DiscussionState,
) -> Option<Arc<parking_lot::Mutex<crate::agent::turn::live::LiveTurn>>> {
    let handle = state.running_turns.get(discussion.node.as_ref()?)?;
    Some(Arc::clone(&handle.live))
}

/// Metadata of the node window `discussion` shows.
pub(crate) fn shown_meta<'a>(
    tree: &'a crate::conversation::ConversationTree,
    discussion: &crate::tui::panes::discussion::state::DiscussionState,
) -> Option<&'a crate::conversation::metadata::Metadata> {
    tree.node(discussion.node.as_ref()?).map(|node| &node.meta)
}

/// The mode a node was run in; a compact node counts as feedback.
pub(crate) fn node_mode(node: &crate::conversation::Node) -> crate::agent::Mode {
    use crate::agent::Mode;
    use crate::conversation::NodeType;
    match node.meta.node_type {
        Some(NodeType::Commit) => Mode::Commit,
        _ => Mode::Feedback,
    }
}

/// How the turn of `node` ended, for the note a resume sends: `None` when it ran to
/// completion, since nothing was interrupted then.
fn interrupted_of(node: &crate::conversation::Node) -> Option<String> {
    use crate::conversation::NodeStatus;
    match node.meta.status {
        Some(NodeStatus::Failed) => Some(
            node.meta
                .error
                .clone()
                .unwrap_or_else(|| "the turn ended without an error message".to_string()),
        ),
        Some(NodeStatus::Cancelled) => Some(crate::conversation::CANCELLED_ERROR.to_string()),
        _ => None,
    }
}

/// Whether a plain message on the node window `id` shows resumes it, the way
/// `/continue` does: its turn stopped without finishing, so the reasoning on disk is
/// what the message builds on. A compact node is left out — it has no work to resume,
/// and a resume would replay the summary request and read a summary that is not there.
pub(crate) fn resumes_on_message(
    state: &crate::tui::state::AppState,
    discussion: &crate::tui::panes::discussion::state::DiscussionState,
) -> bool {
    use crate::conversation::NodeStatus;
    use crate::conversation::NodeType;
    discussion.node.as_ref().is_some_and(|node| {
        state.conversations.read().node(node).is_some_and(|node| {
            matches!(
                node.meta.status,
                Some(NodeStatus::Failed | NodeStatus::Cancelled)
            ) && node.meta.node_type != Some(NodeType::Compact)
        })
    })
}

/// The turn the draft of window `id` asks for, as the window stands now: a new node
/// below the node shown, or a sibling of it when its turn failed. A cancelled node
/// cut short with something to show, so follow-ups build on it. `None` without a
/// draft or a model; a refusal when the draft cannot make a turn.
pub(crate) fn compose_launch(
    state: &crate::tui::state::AppState,
    id: usize,
) -> Option<Result<Launch, Refusal>> {
    use crate::agent::Mode;
    use crate::agent::commands::Command;
    use crate::agent::commands::Expansion;
    use crate::conversation::Node;
    use crate::conversation::NodeStatus;
    use crate::conversation::NodeType;
    use crate::conversation::metadata::Metadata;
    let discussion = state.discussions.get(&id)?;
    let typed = discussion.draft.text().trim().to_string();
    if typed.is_empty() {
        return None;
    }
    let expansion = crate::agent::commands::expand(&typed, &state.agent.commands);
    // A message sent to a node whose turn stopped for any reason resumes that turn, the
    // way `/continue` does, rather than starting a sibling that knows nothing of it: the
    // reasoning is on disk, and this is what builds on it. A slash command keeps its own
    // meaning, since it says what to run rather than that the turn goes on.
    let expansion = match expansion {
        Expansion::Prompt { command: None, .. } if resumes_on_message(state, discussion) => {
            Expansion::Continue {
                instructions: typed.clone(),
            }
        }
        other => other,
    };
    let spec = discussion.model.clone()?;
    let continue_on_node = expansion.matches_command(crate::agent::commands::CONTINUE);
    let parent = {
        let tree = state.conversations.read();
        match discussion.node.as_ref().and_then(|node| tree.node(node)) {
            Some(Node {
                parent,
                meta:
                    Metadata {
                        status: Some(NodeStatus::Failed),
                        ..
                    },
                ..
            }) if !continue_on_node => parent.clone(),
            _ => discussion.node.clone(),
        }
    };
    let (prompt, input, kind, command) = match expansion {
        Expansion::Compact { instructions } => {
            (typed, None, TurnKind::Compact { instructions }, None)
        }
        Expansion::Continue { instructions } => {
            let Some(node) = &discussion.node else {
                return Some(Err(Refusal::Rejected(
                    "/continue has nothing to resume in a new conversation".to_string(),
                )));
            };
            let (interrupted, mode, system_prompt, discarded, resumed_command) = {
                let tree = state.conversations.read();
                let Some(resumed) = tree.node(node) else {
                    return Some(Err(Refusal::Rejected(
                        "the node to resume is gone".to_string(),
                    )));
                };
                if resumed.meta.node_type == Some(NodeType::Compact) {
                    return Some(Err(Refusal::Rejected(
                        "a compact turn has no work to resume; send the message again".to_string(),
                    )));
                }
                (
                    interrupted_of(resumed),
                    node_mode(resumed),
                    !resumed.meta.no_system_prompt,
                    resumed.meta.scratch_reset,
                    resumed.meta.command.clone(),
                )
            };
            // Resuming an update keeps it an update: it is never nudged to commit.
            let command = resumed_command.filter(|name| name == crate::agent::commands::UPDATE);
            (
                crate::agent::context::continue_request(
                    interrupted.as_deref(),
                    discarded,
                    &instructions,
                ),
                Some(typed),
                TurnKind::Continue {
                    mode,
                    system_prompt,
                },
                command,
            )
        }
        Expansion::Commit { instructions } if instructions.is_empty() && parent.is_none() => {
            return Some(Err(Refusal::Rejected(
                "/commit has nothing to go ahead with in a new conversation".to_string(),
            )));
        }
        Expansion::Commit { instructions } => (
            crate::agent::commands::commit_prompt(&instructions),
            Some(typed),
            TurnKind::Prompt(Mode::Commit),
            None,
        ),
        Expansion::Update { instructions } => (
            crate::agent::commands::update_prompt(&instructions),
            Some(typed),
            TurnKind::Update,
            Some(crate::agent::commands::UPDATE.to_string()),
        ),
        Expansion::Prompt { text, command } => {
            let kind = match command {
                Some(Command {
                    system_prompt: false,
                    ..
                }) => TurnKind::NoSystemPrompt,
                _ => TurnKind::Prompt(Mode::Feedback),
            };
            let input = command.is_some().then_some(typed);
            (text, input, kind, command.map(|c| c.name.clone()))
        }
    };
    Some(Ok(Launch {
        parent,
        prompt,
        input,
        kind,
        command,
        spec,
        investigates: discussion.investigates.clone(),
    }))
}

/// Checks the guards, creates the node and starts its turn; a refusal creates nothing.
pub(crate) fn start_turn(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    launch: Launch,
) -> Result<crate::conversation::NodeId, Refusal> {
    use crate::agent::Mode;
    use crate::agent::turn::Claim;
    use crate::agent::turn::TurnRequest;
    use crate::conversation::NodeStatus;
    use crate::conversation::NodeType;
    use crate::conversation::metadata::Metadata;
    use crate::tui::modal::conversation_tree::state::RowTarget;
    let Launch {
        parent,
        prompt,
        input,
        kind,
        command,
        spec,
        investigates,
    } = launch;
    // A resume runs under the system prompt of the turn it resumes: a commit turn's rules
    // live there and not in the transcript, which the agent would otherwise resume without.
    let no_system_prompt = matches!(
        kind,
        TurnKind::NoSystemPrompt
            | TurnKind::Update
            | TurnKind::Continue {
                system_prompt: false,
                ..
            }
    );
    let continuing = matches!(kind, TurnKind::Continue { .. });
    let update = command.as_deref() == Some(crate::agent::commands::UPDATE);
    // Nothing an agent says or does runs in a repository the user has not allowed it in,
    // and the scan is how they come to know whether they should.
    if !state.trusted {
        return Err(Refusal::Untrusted);
    }
    // A compact turn changes nothing, so it runs as feedback.
    let (mode, node_type, compact) = match kind {
        TurnKind::Prompt(Mode::Feedback)
        | TurnKind::Continue {
            mode: Mode::Feedback,
            ..
        } => (Mode::Feedback, NodeType::Feedback, None),
        TurnKind::Prompt(Mode::Commit)
        | TurnKind::Update
        | TurnKind::NoSystemPrompt
        | TurnKind::Continue {
            mode: Mode::Commit, ..
        } => (Mode::Commit, NodeType::Commit, None),
        TurnKind::Compact { instructions } => {
            (Mode::Feedback, NodeType::Compact, Some(instructions))
        }
    };
    let Some((endpoint, backend)) = state.agent.target(&spec) else {
        return Err(Refusal::Rejected(format!(
            "endpoint '{}' is not configured or has no token",
            spec.endpoint
        )));
    };
    let (parent_status, parent_has_children) = {
        let tree = state.conversations.read();
        let parent = parent.as_ref().and_then(|parent| tree.node(parent));
        (
            parent.and_then(|node| node.meta.status),
            parent.is_some_and(|node| !node.children.is_empty()),
        )
    };
    if parent_status == Some(NodeStatus::Running) {
        return Err(Refusal::Busy("this node is still running".to_string()));
    }
    // A continue turn replays the interrupted node's transcript: it is the one prompt
    // that may build on an incomplete node. A cancelled node cut short with something to
    // show is complete like a done one, so it takes children, and it takes a resume
    // whatever it already has — a resume forks the node's session, so the branches stay
    // independent. A failed node is only built on by a resume, never by a fresh child.
    let allowed = match parent_status {
        None | Some(NodeStatus::Done) => !continuing || !parent_has_children,
        Some(NodeStatus::Failed) => continuing,
        Some(NodeStatus::Cancelled) => true,
        Some(NodeStatus::Running) => false,
    };
    if !allowed {
        return Err(Refusal::Rejected(if continuing {
            "this node already has follow-ups; continue from its last reply".to_string()
        } else {
            "this node is not complete; continue from its parent".to_string()
        }));
    }
    // Looked up here, not when the setting was made, so `projects` follows the configuration.
    let writable = match compact {
        Some(_) => None,
        None => state
            .writes
            .directories(&state.path_style, &state.config_writable)
            .map_err(Refusal::Rejected)?
            .map(|chosen| {
                crate::agent::workspace::writable(&state.root, state.repo.as_ref(), chosen)
            }),
    };
    crate::agent::workspace::check_writes(&state.root, writable.as_deref())
        .map_err(Refusal::Rejected)?;
    // A feedback turn with tools plans a copy; a compact turn touches nothing.
    let workspace = (mode == Mode::Feedback && compact.is_none())
        .then(|| crate::agent::workspace::plan(&state.root));
    let claim = Claim::of(workspace.as_ref(), compact.is_some());
    crate::agent::turn::admit(
        state.running_turns.values().map(|handle| handle.claim()),
        claim,
        state.agent.parallel_copies,
    )
    .map_err(Refusal::Busy)?;
    if crate::git::status_short(&state.root).is_ok_and(|status| !status.trim().is_empty()) {
        return Err(Refusal::DirtyTree);
    }
    if let Some(until) = state
        .usage
        .get(&endpoint.name)
        .and_then(|usage| usage.blocked_until(crate::util::time::now_secs()))
    {
        return Err(Refusal::Quota { until });
    }

    let head = state.repo.as_ref().and_then(crate::git::log::head_id);
    let start = match mode {
        Mode::Commit => crate::git::turn_start(&state.root, head.as_deref()),
        Mode::Feedback => crate::git::TurnStart::default(),
    };
    let now = crate::util::time::now_secs();
    let meta = Metadata {
        node_type: Some(node_type),
        endpoint: Some(spec.endpoint.clone()),
        kind: Some(endpoint.kind.label().to_string()),
        model: Some(spec.model.clone()),
        effort: Some(spec.effort.as_str().to_string()),
        status: Some(NodeStatus::Running),
        command,
        no_system_prompt,
        ..Default::default()
    };
    let (node, lineage, folds, context) = {
        let mut tree = state.conversations.write();
        let node = tree
            .create_node(parent.as_ref(), now, meta, &prompt, input.as_deref())
            .map_err(|e| Refusal::Rejected(format!("could not create the node: {e}")))?;
        let context = tree
            .turn_context(&node)
            .ok_or_else(|| Refusal::Rejected("the new node has no directory".to_string()))?;
        let folds = tree.folds_on_the_way(&node);
        (node.clone(), tree.lineage(&node), folds, context)
    };
    if let Some(todo) = &investigates {
        let linked = state
            .todos
            .write()
            .link_node(todo, &node, &crate::todo::Origin::user(), now);
        if let Err(e) = linked {
            tracing::warn!("linking the new node to its todo failed: {e}");
        }
    }
    let session = lineage.first().unwrap_or(&node).as_str().to_string();
    state.tree_view.expanded.extend(folds);
    state.tree_view.list.selected = Some(RowTarget::Node(node.clone()));
    // The new node has no title yet: no filter would list it.
    state.tree_view.list.query.clear();

    let summary_backend = state
        .agent
        .summary_model
        .as_ref()
        .and_then(|summary| state.agent.backend(summary));
    // Spends the failure this plan was made around; the copy runs in the spawned turn.
    if let Some(plan) = &workspace {
        crate::agent::workspace::started(plan);
    }
    let request = TurnRequest {
        spec,
        agent: Arc::clone(&state.agent),
        mode,
        system_prompt: !no_system_prompt,
        node: node.clone(),
        node_dir: context.node_dir.clone(),
        ancestor_dirs: context.ancestor_dirs,
        parent_head: context.parent_head,
        head,
        start,
        root: state.root.clone(),
        workspace,
        writable,
        repo: state.repo.clone(),
        prompt: prompt.clone(),
        date: crate::util::time::utc_date(now),
        backend,
        endpoint,
        summary_backend,
        session,
        parent_session: context.parent_session.clone(),
        // A continue turn on a claude-code node resumes the node's own session, which
        // turn_context reports as the parent's.
        continue_session: continuing.then_some(context.parent_session).flatten(),
        compact,
        compacted_parent: context.compacted_parent,
        update,
        todos: crate::agent::todo_tool::TodoHandle {
            store: Arc::clone(&state.todos),
            ..Default::default()
        },
        ui: crate::tui::ui_tool::handle(main_tx.clone(), node.clone()),
        tree: Arc::clone(&state.conversations),
        mcp: Arc::clone(&state.mcp),
    };
    let handle = crate::agent::turn::spawn(request, main_tx.clone());
    state.running_turns.insert(node.clone(), handle);
    state.mark_session_dirty();
    Ok(node)
}

#[cfg(test)]
mod tests {

    use crate::tui::panes::discussion::launch::Launch;
    use crate::tui::panes::discussion::launch::Refusal;
    use crate::tui::panes::discussion::launch::TurnKind;
    use crate::tui::panes::discussion::launch::compose_launch;
    use crate::tui::panes::discussion::launch::node_mode;
    use crate::tui::panes::discussion::launch::start_turn;

    use crate::tui::panes::discussion::queue::queue_hint;
    use crate::tui::panes::discussion::queue::quota_hold;

    use camino::Utf8PathBuf;

    #[test]
    fn model_spec_needs_endpoint_model_and_a_known_effort() {
        let (_tmp, tree, id) = crate::tui::panes::discussion::test_support::node_with_metadata(
            "endpoint: router\nmodel: org/model-x\neffort: high\n",
        );
        let spec = tree.node(&id).unwrap().meta.model_spec().unwrap();
        assert_eq!(spec.to_string(), "router/org/model-x/high");

        let (_tmp, tree, id) = crate::tui::panes::discussion::test_support::node_with_metadata(
            "endpoint: router\nmodel: m\n",
        );
        assert!(tree.node(&id).unwrap().meta.model_spec().is_none());
    }

    #[test]
    fn node_mode_follows_the_node_type() {
        use crate::agent::Mode;
        let (_tmp, tree, id) =
            crate::tui::panes::discussion::test_support::node_with_metadata("type: commit\n");
        assert_eq!(node_mode(tree.node(&id).unwrap()), Mode::Commit);
        let (_tmp, tree, id) =
            crate::tui::panes::discussion::test_support::node_with_metadata("type: compact\n");
        assert_eq!(node_mode(tree.node(&id).unwrap()), Mode::Feedback);
    }

    #[tokio::test]
    async fn no_turn_runs_in_a_repository_the_user_has_not_trusted() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = false;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        let refused = start_turn(
            &mut state,
            main_tx.clone(),
            crate::tui::panes::discussion::test_support::feedback_launch(),
        );
        assert_eq!(refused, Err(Refusal::Untrusted));
        assert!(
            Refusal::Untrusted
                .into_reason()
                .contains("trust on the command line")
        );

        state.trusted = true;
        let started = start_turn(
            &mut state,
            main_tx,
            crate::tui::panes::discussion::test_support::feedback_launch(),
        );
        assert!(started.is_ok(), "{started:?}");
    }

    #[tokio::test]
    async fn a_limited_turn_is_refused_while_a_directory_it_may_write_is_missing() {
        use crate::write_scope::WriteScope;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        for (writes, reason) in [
            (
                WriteScope::Repository(vec!["/nonexistent".into()]),
                "/nonexistent",
            ),
            (WriteScope::Projects(Vec::new()), "no `projects` directory"),
        ] {
            state.writes = writes;
            let refused = start_turn(
                &mut state,
                main_tx.clone(),
                crate::tui::panes::discussion::test_support::feedback_launch(),
            );
            assert!(
                matches!(&refused, Err(Refusal::Rejected(why)) if why.contains(reason)),
                "{refused:?}"
            );
        }
        assert!(state.running_turns.is_empty());
    }

    #[tokio::test]
    async fn a_message_sent_while_the_turn_runs_reaches_the_turn_instead_of_the_queue() {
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
        state.discussions.get_mut(&0).unwrap().node = Some(node.clone());
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("also handle the parser");

        crate::tui::panes::discussion::launch::send(&mut state, main_tx, 0);

        let handle = state.running_turns.get(&node).unwrap();
        assert_eq!(
            handle.live.lock().take_injected(),
            ["also handle the parser"]
        );
        assert!(state.discussions[&0].draft.text().is_empty());
        assert!(state.turn_queue.pending.is_empty());
    }

    #[tokio::test]
    async fn a_message_for_a_closed_turn_is_queued_instead() {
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
        state.discussions.get_mut(&0).unwrap().node = Some(node.clone());
        state.running_turns.get(&node).unwrap().live.lock().closed = true;
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("too late");

        assert!(!crate::tui::panes::discussion::launch::inject(
            &mut state, 0
        ));
        let handle = state.running_turns.get(&node).unwrap();
        assert!(handle.live.lock().injected.is_empty());
        assert_eq!(state.discussions[&0].draft.text(), "too late");

        // Sent, it queues on the running turn rather than reaching it.
        crate::tui::panes::discussion::launch::send(&mut state, main_tx, 0);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [0]
        );
        assert!(
            state
                .running_turns
                .get(&node)
                .unwrap()
                .live
                .lock()
                .injected
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_resume_is_allowed_on_an_interrupted_node_that_already_has_children() {
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        // a2 already has a child, and its own turn failed.
        let root = state
            .conversations
            .read()
            .node_dir(&NodeId::new("a1"))
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let dir = root.join("a1").join("a2");
        std::fs::create_dir_all(dir.join("a3")).unwrap();
        std::fs::write(
            dir.join("a3").join(crate::conversation::files::METADATA),
            "status: done\n",
        )
        .unwrap();
        *state.conversations.write() = ConversationTree::load(&root);
        assert!(
            !state
                .conversations
                .read()
                .node(&NodeId::new("a2"))
                .unwrap()
                .children
                .is_empty()
        );

        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("go on");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(matches!(launch.kind, TurnKind::Continue { .. }));
        assert!(
            start_turn(&mut state, main_tx, launch).is_ok(),
            "a resume of an interrupted node with children must be allowed"
        );
    }

    #[tokio::test]
    async fn the_model_of_a_window_whose_turn_runs_cannot_be_changed() {
        use crate::tui::modal::Modal;
        use crate::tui::modal::model_picker;
        use crate::tui::modal::model_picker::ModelPickerPurpose;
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
        state.discussions.get_mut(&0).unwrap().node = Some(node);

        model_picker::open(&mut state, main_tx, ModelPickerPurpose::Window(0));

        assert!(
            !matches!(state.modal, Some(Modal::ModelPicker(_))),
            "the picker of a running turn never opens"
        );
        assert_eq!(
            state.discussions[&0].notice.as_deref(),
            Some("this turn is running: its model is fixed until it ends")
        );
    }

    #[test]
    fn a_draft_is_composed_below_a_done_node_and_beside_a_failed_one() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        assert!(compose_launch(&state, 0).is_none());

        for discussion in state.discussions.values_mut() {
            discussion.draft.set_text("/review bar");
        }
        let below = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(below.parent, Some(NodeId::new("a1")));
        assert_eq!(below.prompt, "Review it.\n\nbar");
        assert_eq!(below.input.as_deref(), Some("/review bar"));
        assert_eq!(below.command.as_deref(), Some("review"));
        assert!(matches!(below.kind, TurnKind::Prompt(Mode::Feedback)));

        let beside = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(beside.parent, Some(NodeId::new("a1")));

        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/squash main");
        let squash = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(squash.prompt, "Squash since:\n\nmain");
        assert_eq!(squash.input.as_deref(), Some("/squash main"));
        assert_eq!(squash.command.as_deref(), Some("squash"));
        assert!(matches!(squash.kind, TurnKind::NoSystemPrompt));

        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("as typed");
        let typed = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(typed.prompt, "as typed");
        assert!(typed.input.is_none());
        assert!(typed.command.is_none());

        state.discussions.get_mut(&0).unwrap().model = None;
        assert!(compose_launch(&state, 0).is_none());
    }

    #[test]
    fn a_whitespace_padded_draft_is_trimmed_and_the_draft_keeps_its_text() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("\n  review the parser  \n");
        let launch = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(launch.prompt, "review the parser");
        assert!(launch.input.is_none());
        assert_eq!(
            state.discussions[&0].draft.text(),
            "\n  review the parser  \n"
        );
    }

    #[test]
    fn continue_composes_a_child_of_the_node_shown() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        use crate::conversation::NodeType;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/continue");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a2")));
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Feedback,
                ..
            }
        ));
        assert!(launch.command.is_none());

        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.node_type = Some(NodeType::Commit);
            })
            .unwrap();
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Commit,
                system_prompt: true
            }
        ));
        assert!(launch.command.is_none());
        // Resuming an interrupted update keeps it an update, so it is never nudged to commit.
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.command = Some("update".to_string());
                meta.no_system_prompt = true;
            })
            .unwrap();
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Commit,
                system_prompt: false
            }
        ));
        assert_eq!(launch.command.as_deref(), Some("update"));
        // The note carries the recorded error and the prompt as typed.
        assert!(launch.prompt.contains("was interrupted"));
        assert!(launch.prompt.contains("[Note from Explorer:"));
        assert!(launch.input.as_deref() == Some("/continue"));

        // Bare, in a new conversation: nothing to resume.
        state.discussions.get_mut(&0).unwrap().node = None;
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/continue");
        assert!(matches!(
            compose_launch(&state, 0),
            Some(Err(Refusal::Rejected(reason))) if reason.contains("nothing to resume")
        ));
    }

    #[test]
    fn continue_note_carries_the_error_and_says_the_work_was_discarded() {
        use crate::conversation::NodeId;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.error = Some("rate limited".into());
                meta.scratch_reset = true;
            })
            .unwrap();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/continue finish it");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(launch.prompt.contains("was interrupted: rate limited"));
        assert!(launch.prompt.contains("discarded"));
        assert!(!launch.prompt.contains("stash"));
        assert!(
            launch
                .prompt
                .ends_with("Additional instructions from the user: finish it")
        );
    }

    #[test]
    fn continue_note_does_not_claim_a_discard_when_the_turn_left_nothing() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/continue");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(!launch.prompt.contains("discarded"));
        assert!(launch.prompt.contains("nothing was lost"));
    }

    #[test]
    fn commit_command_composes_a_go_ahead_in_commit_mode() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/commit");
        let bare = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(bare.parent, Some(NodeId::new("a1")));
        assert_eq!(bare.prompt, "OK, go ahead.");
        assert_eq!(bare.input.as_deref(), Some("/commit"));
        assert!(bare.command.is_none());
        assert!(matches!(bare.kind, TurnKind::Prompt(Mode::Commit)));

        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/commit keep the name");
        let detailed = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(
            detailed.prompt,
            "OK, go ahead.\n\nAdditional instructions:\n\nkeep the name"
        );
        assert_eq!(detailed.input.as_deref(), Some("/commit keep the name"));

        let root = state.discussions.get_mut(&0).unwrap();
        root.node = None;
        assert!(matches!(
            compose_launch(&state, 0),
            Some(Ok(Launch { parent: None, .. }))
        ));
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/commit ");
        assert!(matches!(
            compose_launch(&state, 0),
            Some(Err(Refusal::Rejected(_)))
        ));
    }

    #[test]
    fn a_plain_message_on_a_failed_node_resumes_it() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("keep going, use the other parser");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a2")));
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Feedback,
                ..
            }
        ));
        assert!(launch.prompt.contains("was interrupted"));
        assert_eq!(
            launch.input.as_deref(),
            Some("keep going, use the other parser")
        );
        assert!(launch.command.is_none());

        // A slash command keeps its meaning: it runs as a sibling of the failed node.
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/review bar");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a1")));
        assert!(matches!(launch.kind, TurnKind::Prompt(Mode::Feedback)));

        // A done node takes a child as before.
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("and now this");
        let launch = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a1")));
        assert!(matches!(launch.kind, TurnKind::Prompt(Mode::Feedback)));
    }

    #[test]
    fn update_command_composes_its_task_as_a_commit_turn() {
        use crate::conversation::NodeId;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        for (typed, expected) in [
            ("/update", crate::agent::commands::update_prompt("")),
            (
                "/update docs/ only",
                crate::agent::commands::update_prompt("docs/ only"),
            ),
        ] {
            state.discussions.get_mut(&0).unwrap().draft.set_text(typed);
            let launch = compose_launch(&state, 0).unwrap().unwrap();
            assert_eq!(launch.parent, Some(NodeId::new("a1")));
            assert_eq!(launch.prompt, expected);
            assert_eq!(launch.input.as_deref(), Some(typed));
            assert_eq!(launch.command.as_deref(), Some("update"));
            assert!(matches!(launch.kind, TurnKind::Update));
        }

        // Unlike `/commit`, an update needs no node to go with: it runs in a new conversation too.
        let root = state.discussions.get_mut(&0).unwrap();
        root.node = None;
        root.draft.set_text("/update ");
        assert!(matches!(
            compose_launch(&state, 0),
            Some(Ok(Launch { parent: None, .. }))
        ));
    }

    #[test]
    fn an_update_node_replays_as_an_update_turn() {
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        use crate::model_spec::ModelSpec;
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
        let update = root.join("a1");
        std::fs::create_dir_all(&update).unwrap();
        std::fs::write(
            update.join(crate::conversation::files::METADATA),
            "type: commit\ncommand: update\nsystem-prompt: off\n",
        )
        .unwrap();
        let tree = ConversationTree::load(&root);
        let spec = ModelSpec::parse("mock/m/low").unwrap();
        let launch = Launch::replay(&tree, &NodeId::new("a1"), "go".to_string(), spec).unwrap();
        assert!(matches!(launch.kind, TurnKind::Update));
        assert_eq!(launch.command.as_deref(), Some("update"));
    }

    #[test]
    fn a_message_on_a_cancelled_node_resumes_it() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        use crate::conversation::NodeStatus;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.status = Some(NodeStatus::Cancelled);
            })
            .unwrap();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("go on");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a2")));
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Feedback,
                ..
            }
        ));
        assert!(launch.prompt.contains(crate::conversation::CANCELLED_ERROR));
    }

    #[test]
    fn a_failed_commit_node_resumes_in_commit_mode() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        use crate::conversation::NodeType;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.node_type = Some(NodeType::Commit);
            })
            .unwrap();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("go on");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Commit,
                ..
            }
        ));
    }

    #[test]
    fn a_message_on_a_failed_compact_node_does_not_resume_it() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        use crate::conversation::NodeType;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.node_type = Some(NodeType::Compact);
            })
            .unwrap();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("try again");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a1")));
        assert!(matches!(launch.kind, TurnKind::Prompt(Mode::Feedback)));

        // And `/continue` there is refused rather than building on nothing.
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/continue");
        assert!(matches!(
            compose_launch(&state, 1),
            Some(Err(Refusal::Rejected(reason))) if reason.contains("no work to resume")
        ));
    }

    #[tokio::test]
    async fn a_feedback_turn_in_place_starts_beside_copies() {
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(true));

        // The repository of the test has no build, so the turn is planned in place.
        let started = start_turn(
            &mut state,
            main_tx,
            crate::tui::panes::discussion::test_support::feedback_launch(),
        );
        assert!(started.is_ok(), "{started:?}");
        assert_eq!(state.running_turns.len(), 2);
    }

    #[tokio::test]
    async fn two_turns_of_the_repository_still_exclude_each_other() {
        use crate::agent::Mode;
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(true));
        let commit = Launch {
            kind: TurnKind::Prompt(Mode::Commit),
            ..crate::tui::panes::discussion::test_support::feedback_launch()
        };
        assert!(start_turn(&mut state, main_tx.clone(), commit).is_ok());

        // The commit now works the repository itself: nothing else may join it.
        let other = Launch {
            kind: TurnKind::Prompt(Mode::Commit),
            ..crate::tui::panes::discussion::test_support::feedback_launch()
        };
        let Err(Refusal::Busy(reason)) = start_turn(&mut state, main_tx.clone(), other) else {
            panic!("a second repository turn started");
        };
        assert!(reason.contains("repository itself"), "{reason}");
        let Err(Refusal::Busy(reason)) = start_turn(
            &mut state,
            main_tx.clone(),
            crate::tui::panes::discussion::test_support::feedback_launch(),
        ) else {
            panic!("a feedback turn started beside a commit");
        };
        assert!(reason.contains("repository itself"), "{reason}");
    }

    #[tokio::test]
    async fn a_used_up_quota_refuses_a_turn_until_the_reset() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        let resets_at = crate::util::time::now_secs() + 3600;
        state.usage.insert(
            "mock".to_string(),
            crate::usage::Usage::used_up(Some(resets_at)),
        );

        let refused = start_turn(
            &mut state,
            main_tx.clone(),
            crate::tui::panes::discussion::test_support::feedback_launch(),
        );
        assert_eq!(refused, Err(Refusal::Quota { until: resets_at }));
        assert!(
            Refusal::Quota { until: resets_at }
                .into_reason()
                .contains("used up until")
        );

        // The window has started over: the turn runs.
        state.usage.get_mut("mock").unwrap().windows[0].resets_at =
            Some(crate::util::time::now_secs() - 1);
        let started = start_turn(
            &mut state,
            main_tx,
            crate::tui::panes::discussion::test_support::feedback_launch(),
        );
        assert!(started.is_ok(), "{started:?}");
    }

    #[tokio::test]
    async fn a_prompt_sent_with_the_quota_used_up_is_queued_until_the_reset() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state.discussions.get_mut(&0).unwrap().draft.set_text("go");
        let resets_at = crate::util::time::now_secs() + 3600;
        state.usage.insert(
            "mock".to_string(),
            crate::usage::Usage::used_up(Some(resets_at)),
        );

        // The prompt is accepted and queued rather than sent into the used-up quota.
        crate::tui::panes::discussion::launch::send(&mut state, main_tx.clone(), 0);
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [0]
        );
        assert!(state.running_turns.is_empty());
        assert_eq!(state.turn_queue.pending[0].hold_until, Some(resets_at));
        assert!(
            queue_hint(&state, 0)
                .unwrap()
                .starts_with("queued · 1st · ")
        );
        assert!(quota_hold(&state, 0).is_some());

        // Nothing tries the prompt again before the reset passes.
        crate::tui::panes::discussion::queue::release(&mut state, main_tx.clone());
        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&state),
            [0]
        );
        assert_eq!(state.discussions[&0].notice, None);

        // The hold lifts and the window has started over: the prompt starts on its own.
        state.turn_queue.pending[0].hold_until = Some(crate::util::time::now_secs() - 1);
        state.usage.insert(
            "mock".to_string(),
            crate::usage::Usage::used_up(Some(resets_at - 7200)),
        );
        crate::tui::panes::discussion::queue::release(&mut state, main_tx);
        assert!(state.turn_queue.pending.is_empty());
        assert_eq!(state.running_turns.len(), 1);
    }

    #[test]
    fn replay_keeps_parent_mode_and_command_of_the_node() {
        use crate::agent::Mode;
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        use crate::model_spec::ModelSpec;
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
        let parent = root.join("a1");
        let commit = parent.join("a2");
        let compact = parent.join("a3");
        let squash = parent.join("a4");
        for (dir, metadata) in [
            (&parent, "type: feedback\n"),
            (&commit, "type: commit\ncommand: review\n"),
            (&compact, "type: compact\n"),
            (
                &squash,
                "type: commit\ncommand: squash\nsystem-prompt: off\n",
            ),
        ] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(crate::conversation::files::METADATA), metadata).unwrap();
        }
        let tree = ConversationTree::load(&root);
        let spec = ModelSpec::parse("mock/m/low").unwrap();

        let launch =
            Launch::replay(&tree, &NodeId::new("a2"), "do it".to_string(), spec.clone()).unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a1")));
        assert_eq!(launch.prompt, "do it");
        assert!(matches!(launch.kind, TurnKind::Prompt(Mode::Commit)));
        assert_eq!(launch.command.as_deref(), Some("review"));

        let typed = "/compact keep names".to_string();
        let launch = Launch::replay(&tree, &NodeId::new("a3"), typed, spec.clone()).unwrap();
        assert!(
            matches!(launch.kind, TurnKind::Compact { ref instructions } if instructions == "keep names")
        );

        let launch =
            Launch::replay(&tree, &NodeId::new("a4"), "x".to_string(), spec.clone()).unwrap();
        assert!(matches!(launch.kind, TurnKind::NoSystemPrompt));
        assert_eq!(launch.command.as_deref(), Some("squash"));

        let root_launch =
            Launch::replay(&tree, &NodeId::new("a1"), "hi".to_string(), spec).unwrap();
        assert_eq!(root_launch.parent, None);
        assert!(matches!(root_launch.kind, TurnKind::Prompt(Mode::Feedback)));
    }
}
