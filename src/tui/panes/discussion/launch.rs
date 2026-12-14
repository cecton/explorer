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
            crate::tui::panes::discussion::DiscussionComponent::apply_sent(state, id, node, prompt);
            Some(Ok(()))
        }
        Err(refusal) => Some(Err(refusal)),
    }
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
    discussion: &crate::tui::state::DiscussionState,
) -> Option<Arc<parking_lot::Mutex<crate::agent::turn::live::LiveTurn>>> {
    let handle = state.running_turns.get(discussion.node.as_ref()?)?;
    Some(Arc::clone(&handle.live))
}

/// Metadata of the node window `discussion` shows.
pub(crate) fn shown_meta<'a>(
    tree: &'a crate::conversation::ConversationTree,
    discussion: &crate::tui::state::DiscussionState,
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
    discussion: &crate::tui::state::DiscussionState,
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
    use crate::tui::state::RowTarget;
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

    let head = state.repo.as_ref().and_then(crate::git::head_id);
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
    state.tree_view.selected = Some(RowTarget::Node(node.clone()));
    // The new node has no title yet: no filter would list it.
    state.tree_view.query.clear();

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
