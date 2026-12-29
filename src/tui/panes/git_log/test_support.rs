//! The fixtures the git log's tests share: a log of summaries, its header, and a
//! window whose selection is on one commit.

pub(crate) fn entry_with_summary(summary: &str) -> crate::git::log::LogEntry {
    use crate::git::log::LogEntry;
    LogEntry {
        id: [0u8; 20],
        summary: summary.to_string(),
        date: crate::util::time::format_log_time(0, 0),
    }
}

pub(crate) fn window_with_source(
    source: crate::tui::panes::git_log::state::LogSource,
) -> crate::tui::panes::git_log::state::GitLogWindowState {
    use crate::tui::panes::git_log::state::GitLogWindowState;
    GitLogWindowState {
        source,
        ..Default::default()
    }
}

pub(crate) fn git_ref(kind: crate::git::log::RefKind, name: &str) -> crate::git::log::GitRef {
    use crate::git::log::GitRef;
    GitRef {
        kind,
        name: name.to_string(),
    }
}

pub(crate) fn signature(name: &str, email: &str, when: (i64, i32)) -> crate::git::log::Signature {
    crate::git::log::Signature {
        name: name.to_string(),
        email: email.to_string(),
        date: crate::util::time::format_log_time(when.0, when.1),
        when,
    }
}

pub(crate) fn header_with(
    author: crate::git::log::Signature,
    message: &str,
) -> crate::git::log::CommitHeader {
    crate::git::log::CommitHeader {
        id: [7u8; 20],
        committer: author.clone(),
        author,
        message: message.to_string(),
    }
}

/// A window whose list and whole history are both `summaries`: a filter over it needs
/// no walk of its own.
pub(crate) fn window_of(
    summaries: &[&str],
) -> crate::tui::panes::git_log::state::GitLogWindowState {
    use crate::tui::state::CommitLoad;
    let history = std::sync::Arc::new(crate::git::log::LogHistory {
        entries: summaries
            .iter()
            .map(|summary| entry_with_summary(summary))
            .collect(),
        truncated: false,
        refs: std::collections::HashMap::new(),
        head: None,
    });
    crate::tui::panes::git_log::state::GitLogWindowState {
        list: Some(std::sync::Arc::clone(&history)),
        index: Some(CommitLoad::Ready(history)),
        ..crate::tui::panes::git_log::state::GitLogWindowState::default()
    }
}

/// A window whose two commits have ids of their own, since that is what a selection is kept
/// by: the fixtures give every commit the same id, which no repository has.
pub(crate) fn two_named_commits() -> crate::tui::panes::git_log::state::GitLogWindowState {
    use crate::tui::state::CommitLoad;
    let history = std::sync::Arc::new(crate::git::log::LogHistory {
        entries: [("docs: one", [1u8; 20]), ("feat: two", [2u8; 20])]
            .into_iter()
            .map(|(summary, id)| crate::git::log::LogEntry {
                id,
                summary: summary.to_string(),
                date: crate::util::time::format_log_time(0, 0),
            })
            .collect(),
        truncated: false,
        refs: std::collections::HashMap::new(),
        head: None,
    });
    crate::tui::panes::git_log::state::GitLogWindowState {
        list: Some(std::sync::Arc::clone(&history)),
        index: Some(CommitLoad::Ready(history)),
        ..crate::tui::panes::git_log::state::GitLogWindowState::default()
    }
}

/// A test fixture: a log window in slot 0 with `hash` selected, and the header of that
/// commit already loaded.
pub(crate) fn log_in_a_frame() -> (
    crate::tui::test_support::GlobalDataForTests,
    crate::tui::panes::git_log::GitLogPaneComponent,
    [u8; 20],
) {
    log_with_refs_in_a_frame(&[])
}

/// `log_in_a_frame`, with `refs` on the commit's history: the labels the `commit` row shows.
pub(crate) fn log_with_refs_in_a_frame(
    refs: &[crate::git::log::GitRef],
) -> (
    crate::tui::test_support::GlobalDataForTests,
    crate::tui::panes::git_log::GitLogPaneComponent,
    [u8; 20],
) {
    use crate::tui::pane_manager::Side;
    use crate::tui::pane_manager::Window;
    use crate::tui::panes::git_log::state::GitLogWindowState;
    use crate::tui::state::AppState;
    use std::sync::Arc;
    let id = [7u8; 20];
    let mut state = AppState::blank_for_test();
    state
        .pane_manager
        .push_window(Window::GitLog(0), Side::After);
    state.pane_manager.set_focus(Window::GitLog(0));
    let mut refs_of = std::collections::HashMap::new();
    refs_of.insert(id, refs.to_vec());
    state.git_logs.insert(
        0,
        GitLogWindowState {
            list: Some(Arc::new(crate::git::log::LogHistory {
                entries: vec![crate::git::log::LogEntry {
                    id,
                    summary: "feat: one".to_string(),
                    date: crate::util::time::format_log_time(0, 0),
                }],
                truncated: false,
                refs: refs_of,
                head: None,
            })),
            ..Default::default()
        },
    );
    state.commit_headers.finish(
        id,
        Ok(Arc::new(header_with(
            signature("Test", "test@example.com", (0, 0)),
            "feat: one\n\nThe body of it.\n\nSigned-off-by: A\n",
        ))),
    );
    let global = crate::tui::test_support::global_data(state);
    (
        global,
        crate::tui::panes::git_log::GitLogPaneComponent::new(crate::tui::pane_component::pane_id(
            0,
        )),
        id,
    )
}

pub(crate) fn message_with(trailers: usize) -> crate::git::message::CommitMessage {
    crate::git::message::CommitMessage {
        summary: "feat: one".to_string(),
        body: "Body.".to_string(),
        trailers: (0..trailers)
            .map(|i| ("Signed-off-by".to_string(), format!("A{i}")))
            .collect(),
    }
}
/// A log window over a repository that exists and has a change in its worktree, so an
/// action that asks git something answers for real.
pub(crate) fn log_in_a_dirty_repo() -> (
    crate::tui::test_support::GlobalDataForTests,
    crate::tui::panes::git_log::GitLogPaneComponent,
    tempfile::TempDir,
) {
    use crate::tui::pane_manager::Side;
    use crate::tui::pane_manager::Window;
    use crate::tui::state::AppState;
    let (tmp, root) = crate::util::test_support::temp_repo();
    crate::util::test_support::commit(&root, "a.txt", "one\n", "feat: one");
    std::fs::write(root.join("a.txt"), "two\n").expect("the change");
    let mut state = AppState::for_test(root);
    state
        .pane_manager
        .push_window(Window::GitLog(0), Side::After);
    state.pane_manager.set_focus(Window::GitLog(0));
    state.git_logs.insert(0, window_of(&["feat: one"]));
    let global = crate::tui::test_support::global_data(state);
    (
        global,
        crate::tui::panes::git_log::GitLogPaneComponent::new(crate::tui::pane_component::pane_id(
            0,
        )),
        tmp,
    )
}
