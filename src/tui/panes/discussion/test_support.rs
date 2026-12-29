use std::sync::Arc;

pub(crate) fn node_with_metadata(
    metadata: &str,
) -> (
    tempfile::TempDir,
    crate::conversation::ConversationTree,
    crate::conversation::NodeId,
) {
    use crate::conversation::ConversationTree;
    use crate::conversation::NodeId;
    use crate::conversation::test_support::write_node;
    use crate::util::test_support::temp_root;
    let (tmp, root) = temp_root();
    let id = NodeId::new("2026-10-05T14-32-07Z");
    write_node(
        &root.join(id.as_str()),
        &[(crate::conversation::files::METADATA, metadata)],
    );
    (tmp, ConversationTree::load(&root), id)
}

/// A state over a done root `a1` and its failed child `a2`, which was sent with the
/// `review` command; window 0 shows `a1` and window 1 shows `a2`.
pub(crate) fn state_with_failed_child() -> (tempfile::TempDir, crate::tui::state::AppState) {
    use crate::agent::AgentConfig;
    use crate::agent::commands::Command;
    use crate::conversation::ConversationTree;
    use crate::conversation::NodeId;
    use crate::model_spec::ModelSpec;
    use crate::tui::panes::discussion::state::DiscussionState;
    use crate::tui::state::AppState;
    let tmp = tempfile::tempdir().unwrap();
    let root = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
    let parent = root.join("a1");
    let child = parent.join("a2");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(
        parent.join(crate::conversation::files::METADATA),
        "status: done\n",
    )
    .unwrap();
    std::fs::write(
        child.join(crate::conversation::files::METADATA),
        "status: failed\n",
    )
    .unwrap();
    std::fs::write(
        child.join(crate::conversation::files::PROMPT),
        "Review it.\n\nfoo",
    )
    .unwrap();
    std::fs::write(child.join(crate::conversation::files::INPUT), "/review foo").unwrap();

    let mut state = AppState::blank_for_test();
    *state.conversations.write() = ConversationTree::load(&root);
    state.agent = Arc::new(AgentConfig {
        commands: vec![
            Command::parse("review", "Review it.").unwrap(),
            Command::parse("squash", "---\nsystem-prompt: off\n---\nSquash since:").unwrap(),
        ],
        ..Default::default()
    });
    for (id, node) in [(0, "a1"), (1, "a2")] {
        state.discussions.insert(
            id,
            DiscussionState {
                node: Some(NodeId::new(node)),
                model: ModelSpec::parse("mock/m/low"),
                loaded: true,
                ..Default::default()
            },
        );
    }
    (tmp, state)
}

pub(crate) fn feedback_launch() -> crate::tui::panes::discussion::launch::Launch {
    use crate::agent::Mode;
    use crate::model_spec::ModelSpec;
    use crate::tui::panes::discussion::launch::Launch;
    use crate::tui::panes::discussion::launch::TurnKind;
    Launch {
        parent: None,
        prompt: "hello".to_string(),
        input: None,
        kind: TurnKind::Prompt(Mode::Feedback),
        command: None,
        spec: ModelSpec::parse("mock/m/low").unwrap(),
        investigates: None,
    }
}

/// A configured endpoint, so that a refusal is the trust gate and not a missing token.
pub(crate) fn agent_with_endpoint() -> Arc<crate::agent::AgentConfig> {
    use crate::agent::AgentConfig;
    use crate::endpoint::Endpoint;
    use crate::endpoint::EndpointKind;
    use crate::endpoint::Provider;
    Arc::new(AgentConfig {
        endpoints: vec![Endpoint {
            name: "mock".to_string(),
            kind: EndpointKind::Http {
                url: "http://localhost:1".to_string(),
                token: "t".to_string(),
                provider: Provider::OpenAi,
            },
        }],
        ..Default::default()
    })
}

pub(crate) fn queue(state: &mut crate::tui::state::AppState, windows: &[usize]) {
    use crate::tui::panes::discussion::state::PendingTurn;
    state.turn_queue.pending = windows
        .iter()
        .map(|window| PendingTurn {
            window: *window,
            parent: None,
            hold_until: None,
        })
        .collect();
}

pub(crate) fn queued_windows(state: &crate::tui::state::AppState) -> Vec<usize> {
    state
        .turn_queue
        .pending
        .iter()
        .map(|entry| entry.window)
        .collect()
}
