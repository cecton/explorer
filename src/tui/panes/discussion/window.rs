pub(crate) fn show(state: &mut crate::tui::state::AppState, id: usize) {
    use crate::tui::pane_manager::Window;
    crate::tui::focus::focus_window(state, Window::Discussion(id));
}

/// Runs the prompt of `node` again as a new sibling, with the model `spec`, and
/// opens it. A refusal is reported in the tree.
pub(crate) fn duplicate(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    node: &crate::conversation::NodeId,
    spec: crate::model_spec::ModelSpec,
) {
    // Prompts queued ahead of this one start first, so it cannot overtake them.
    crate::tui::panes::discussion::queue::release(state, main_tx.clone());
    if !state.turn_queue.pending.is_empty() {
        state.notice = Some("prompts are queued ahead of this one".to_string());
        return;
    }
    let launch = {
        let tree = state.conversations.read();
        let dir = tree.node_dir(node);
        let prompt = dir
            .as_ref()
            .map(|dir| crate::conversation::files::read_prompt_and_reply(dir).0)
            .unwrap_or_default();
        let input = dir.and_then(|dir| crate::conversation::files::read_typed_input(&dir));
        crate::tui::panes::discussion::launch::Launch::replay(&tree, node, prompt, spec)
            .map(|launch| crate::tui::panes::discussion::launch::Launch { input, ..launch })
    };
    let Some(launch) = launch else {
        return;
    };
    match crate::tui::panes::discussion::launch::start_turn(state, main_tx.clone(), launch) {
        Ok(sibling) => crate::tui::panes::discussion::window::open(state, main_tx, sibling),
        Err(refusal) => state.notice = Some(refusal.into_reason()),
    }
}

/// Opens a window on the parent of `node` with the input prefilled with the node's
/// prompt as it was typed, so that an edited version can be sent as a new sibling.
pub(crate) fn open_edit(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    node: &crate::conversation::NodeId,
) {
    use crate::tui::panes::discussion::state::DiscussionState;
    use crate::tui::widgets::input_line::InputLine;
    let (parent, draft, model) = {
        let tree = state.conversations.read();
        let Some(source) = tree.node(node) else {
            return;
        };
        let draft = tree
            .node_dir(node)
            .map(|dir| crate::conversation::files::read_input(&dir))
            .unwrap_or_default();
        (source.parent.clone(), draft, source.meta.model_spec())
    };
    let id = state.next_id();
    state.discussions.insert(
        id,
        DiscussionState {
            loaded: parent.is_none(),
            node: parent,
            draft: InputLine::with_text(draft),
            model,
            ..Default::default()
        },
    );
    crate::tui::panes::discussion::window::load_content(state, main_tx, id);
    crate::tui::panes::discussion::window::show(state, id);
}

/// Focuses the window showing `node`, or opens one with the model that ran it.
pub(crate) fn open(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    node: crate::conversation::NodeId,
) {
    use crate::tui::panes::discussion::state::DiscussionState;
    let existing = state
        .discussions
        .iter()
        .find(|(_, discussion)| discussion.node.as_ref() == Some(&node))
        .map(|(id, _)| *id);
    let id = existing.unwrap_or_else(|| {
        let id = state.next_id();
        let mut discussion = DiscussionState {
            node: Some(node),
            ..Default::default()
        };
        discussion.model = crate::tui::panes::discussion::launch::shown_meta(
            &state.conversations.read(),
            &discussion,
        )
        .and_then(|meta| meta.model_spec());
        state.discussions.insert(id, discussion);
        crate::tui::panes::discussion::window::load_content(state, main_tx, id);
        id
    });
    crate::tui::panes::discussion::window::show(state, id);
}

/// Opens a window for a new conversation, offering the model last picked.
pub(crate) fn open_new_root(state: &mut crate::tui::state::AppState) {
    crate::tui::panes::discussion::window::show_new(
        state,
        crate::tui::panes::discussion::state::DiscussionState::default(),
    );
}

/// Shows `discussion` as a new window, offering the model last picked.
fn show_new(
    state: &mut crate::tui::state::AppState,
    discussion: crate::tui::panes::discussion::state::DiscussionState,
) {
    let id = state.next_id();
    state.discussions.insert(
        id,
        crate::tui::panes::discussion::state::DiscussionState {
            loaded: true,
            model: state.last_picked_model.clone(),
            ..discussion
        },
    );
    crate::tui::panes::discussion::window::show(state, id);
}

/// Opens a window for a new conversation whose prompt asks to investigate `todo`, unless
/// the list lacks it.
pub(crate) fn open_investigation(
    state: &mut crate::tui::state::AppState,
    todo: &crate::todo::TodoId,
) {
    use crate::todo::Status;
    use crate::tui::panes::discussion::state::DiscussionState;
    use crate::tui::widgets::input_line::InputLine;
    let Some((title, status)) = state
        .todos
        .read()
        .item(todo)
        .map(|item| (item.title.clone(), item.status))
    else {
        return;
    };
    let ending = if status == Status::Backlog {
        "and reclassify it (todo or closed, with a reason)."
    } else {
        "and change its status only if your findings call for it, with a reason."
    };
    let prompt = format!(
        "Investigate todo {todo} \u{2014} {title}. Read it with the todo tool, find out \
         whether it is real and what it would take, record your findings as a comment, \
         {ending}"
    );
    crate::tui::panes::discussion::window::show_new(
        state,
        DiscussionState {
            draft: InputLine::with_text(prompt),
            investigates: Some(todo.clone()),
            ..Default::default()
        },
    );
}

/// Reads the prompt and reply of window `id`'s node off the UI thread.
pub(crate) fn load_content(
    state: &crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    id: usize,
) {
    use crate::signal::AppSignal;
    let Some(discussion) = state.discussions.get(&id) else {
        return;
    };
    let Some(node) = discussion.node.clone() else {
        return;
    };
    let dir = state.conversations.read().node_dir(&node);
    let Some(dir) = dir else {
        return;
    };
    tokio::task::spawn_blocking(move || {
        let (prompt, reply) = crate::conversation::files::read_prompt_and_reply(&dir);
        let work_log = crate::conversation::files::read_work_log(&dir);
        crate::signal::send(
            &main_tx,
            AppSignal::NodeContentLoaded {
                window_id: id,
                node,
                prompt,
                reply,
                work_log,
            },
        );
    });
}

/// Shows loaded content unless the window has moved to another node since.
pub(crate) fn content_loaded(
    state: &mut crate::tui::state::AppState,
    window_id: usize,
    node: &crate::conversation::NodeId,
    prompt: &str,
    reply: &str,
    work_log: &[String],
) {
    let Some(discussion) = state.discussions.get_mut(&window_id) else {
        return;
    };
    if discussion.node.as_ref() != Some(node) {
        return;
    }
    discussion.show_content(prompt.to_string(), reply.to_string(), work_log.to_vec());
    discussion.loaded = true;
    if discussion.model.is_none() {
        discussion.model = crate::tui::panes::discussion::launch::shown_meta(
            &state.conversations.read(),
            discussion,
        )
        .and_then(|meta| meta.model_spec());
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
                        .scroll_mut(&Window::Discussion(*id))
                        .offset = 0;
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
        crate::tui::panes::discussion::queue::restore_injected(state, node, handle);
    }
    // A turn may have moved HEAD or discarded its work: refresh what shows git state.
    for (id, win) in &state.git_logs {
        GitLogPaneComponent::reload_log(state.repo.clone(), main_tx.clone(), *id, &win.source);
    }
    crate::tui::panes::discussion::queue::release(state, main_tx.clone());
    crate::tui::after_agents::arm(state, main_tx.clone());
    state.spawn_status_check(main_tx);
}

#[cfg(test)]
mod tests {

    use camino::Utf8PathBuf;

    #[tokio::test]
    async fn an_investigation_is_prefilled_and_links_the_node_it_starts_even_when_edited() {
        use crate::model_spec::ModelSpec;
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        let (tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        let store_dir = Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        let todo = {
            let mut store = crate::todo::TodoStore::load(&store_dir);
            let todo = store
                .create(
                    1_700_000_000,
                    &NewItem {
                        parent: None,
                        title: "Flaky scroll",
                        summary: "",
                        body: "b",
                        priority: Priority::P2,
                        priority_reason: None,
                    },
                    &Origin::user(),
                )
                .unwrap();
            *state.todos.write() = store;
            todo
        };
        crate::tui::panes::discussion::window::open_investigation(&mut state, &todo);
        let id = state.next_id() - 1;
        let discussion = state.discussions.get_mut(&id).unwrap();
        let prompt = discussion.draft.text().to_string();
        assert!(prompt.contains(todo.as_str()) && prompt.contains("Flaky scroll"));
        discussion.draft = crate::tui::widgets::input_line::InputLine::with_text("look at it");
        discussion.model = Some(ModelSpec::parse("mock/m/low").unwrap());
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        let launched =
            crate::tui::panes::discussion::launch::launch_window(&mut state, main_tx, id);
        assert!(matches!(launched, Some(Ok(()))), "{launched:?}");
        let node = state.discussions[&id].node.clone().unwrap();
        assert_eq!(
            state.todos.read().linked_to(&node),
            std::slice::from_ref(&todo)
        );
        assert_eq!(state.discussions[&id].investigates, None);
    }

    fn investigation_prompt(status: crate::todo::Status) -> String {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        let (tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        let mut store = crate::todo::TodoStore::load(
            &Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap(),
        );
        let todo = store
            .create(
                1_700_000_000,
                &NewItem {
                    parent: None,
                    title: "Flaky scroll",
                    summary: "",
                    body: "b",
                    priority: Priority::P2,
                    priority_reason: None,
                },
                &Origin::user(),
            )
            .unwrap();
        store
            .set_status(&todo, status, None, &Origin::user(), 1_700_000_100)
            .unwrap();
        *state.todos.write() = store;
        let first = state.next_id() + 1;
        crate::tui::panes::discussion::window::open_investigation(&mut state, &todo);
        state.discussions[&first].draft.text().to_string()
    }

    #[test]
    fn a_backlog_investigation_asks_for_a_reclassification() {
        use crate::todo::Status;
        let prompt = investigation_prompt(Status::Backlog);
        assert!(prompt.contains("reclassify it (todo or closed, with a reason)"));
    }

    #[test]
    fn an_investigation_of_a_started_item_does_not_ask_to_demote_it() {
        use crate::todo::Status;
        let prompt = investigation_prompt(Status::InProgress);
        assert!(prompt.contains("only if your findings call for it"));
        assert!(!prompt.contains("reclassify"));
    }

    #[test]
    fn investigating_a_missing_item_opens_nothing() {
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        let first = state.next_id();
        let missing = crate::todo::TodoId::new("todo-2000-01-01-00-00");
        crate::tui::panes::discussion::window::open_investigation(&mut state, &missing);
        assert_eq!(state.next_id(), first + 1, "no window id was taken");
    }

    #[tokio::test]
    async fn opening_a_node_starts_nothing_and_keeps_what_the_attempt_left() {
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        use crate::tui::state::AppState;
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
        let dir = root.join("a1").join("a2");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            root.join("a1").join(crate::conversation::files::METADATA),
            "status: done\n",
        )
        .unwrap();
        // No endpoint, model or effort: opening must not need them.
        let metadata = "status: failed\nerror: boom\n";
        std::fs::write(dir.join(crate::conversation::files::METADATA), metadata).unwrap();
        std::fs::write(dir.join(crate::conversation::files::PROMPT), "do it").unwrap();
        std::fs::write(dir.join(crate::conversation::files::REPLY), "partial").unwrap();
        std::fs::write(
            dir.join(crate::conversation::files::ACTIVITY),
            "- shell ls\n",
        )
        .unwrap();
        std::fs::write(dir.join(crate::conversation::files::TRANSCRIPT), "{}\n").unwrap();
        std::fs::create_dir_all(dir.join(crate::conversation::files::AGENTS_DIR).join("1"))
            .unwrap();
        std::fs::create_dir_all(dir.join(crate::conversation::files::PROCESSES_DIR)).unwrap();

        let mut state = AppState::blank_for_test();
        *state.conversations.write() = ConversationTree::load(&root);
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        crate::tui::panes::discussion::window::open(&mut state, main_tx, NodeId::new("a2"));

        assert_eq!(state.discussions.len(), 1);
        let discussion = state.discussions.values().next().unwrap();
        assert_eq!(discussion.node, Some(NodeId::new("a2")));
        assert!(discussion.draft.text().is_empty());
        assert!(discussion.notice.is_none());
        assert!(state.running_turns.is_empty());
        for name in [
            crate::conversation::files::REPLY,
            crate::conversation::files::ACTIVITY,
            crate::conversation::files::TRANSCRIPT,
        ] {
            assert!(dir.join(name).exists(), "{name} was deleted");
        }
        for name in [
            crate::conversation::files::AGENTS_DIR,
            crate::conversation::files::PROCESSES_DIR,
        ] {
            assert!(dir.join(name).exists(), "{name}/ was deleted");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join(crate::conversation::files::METADATA)).unwrap(),
            metadata
        );
    }
}
