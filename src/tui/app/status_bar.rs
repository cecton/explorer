#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::borrow::Cow;
use std::time::Instant;
pub(super) fn render_status_bar(
    pipeline: &mut RenderPipeline,
    size: VPSize,
    state: &crate::tui::state::AppState,
) {
    let theme = &state.theme;
    let color_bg = theme.ui.statusline_bg;
    let color_fg = theme.ui.statusline_fg;

    let leader_style = color_fg.on_bold(color_bg);
    let normal_style = color_fg.on(color_bg);

    let (leader_text, rest_text) = hints(state);

    let row_idx = size.row_height.convert_to_index();
    let mut render_ops = RenderOpIRVec::new();
    render_ops += RenderOpCommon::MoveCursorPositionAbs(vp_col(0) + row_idx);
    render_ops += RenderOpCommon::ApplyColors(Some(normal_style));
    render_ops += RenderOpIR::PaintTextWithAttributes(
        " ".repeat(size.col_width.as_usize()).into(),
        Some(normal_style),
    );
    render_ops += RenderOpCommon::MoveCursorPositionAbs(vp_col(0) + row_idx);
    for (text, style) in [
        (leader_text.as_str(), leader_style),
        (&rest_text, normal_style),
    ] {
        render_ops += RenderOpCommon::ApplyColors(Some(style));
        render_ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
        render_ops += RenderOpCommon::ResetColor;
    }

    // Right-aligned flags for the state of the worktree (uncommitted changes, a HEAD
    // with no branch over it), shown in a bright error-like theme color, followed by the
    // usage of the spending behind the focused conversation's endpoint.
    let dirty_style = theme.ui.error.on_bold(color_bg);
    let warning_style = theme.ui.warning.on(color_bg);
    let error_style = theme.ui.error.on(color_bg);
    let mut flags: Vec<(&str, &str)> = Vec::new();
    if state.repo_status.detached {
        flags.push(("│ ", "detached "));
    }
    if state.repo_status.dirty {
        flags.push(("│ ", "dirty "));
    }
    let usage = focused_usage(state);
    let after_agents = state.after_agents.command.as_ref().map(|after| {
        crate::tui::after_agents::status_text(
            after,
            Instant::now(),
            crate::tui::after_agents::busy_apps(state),
        )
    });
    let clock = {
        let now = crate::util::time::now_secs();
        clock_text(now, crate::util::time::local_offset_secs(now))
    };
    let width_of = crate::tui::widgets::text_layout::display_width;
    let flags_width: usize = flags
        .iter()
        .map(|(bar, label)| width_of(bar) + width_of(label))
        .sum();
    let usage_width: usize = usage.iter().map(|(text, _)| width_of(text)).sum();
    let after_width = after_agents.as_ref().map_or(0, |(text, _)| width_of(text));
    let clock_width = width_of(&clock);
    let total_width = size.col_width.as_usize();
    // Usage goes first, then after-agents: a narrow terminal keeps the flag and the clock.
    let base_width = flags_width + clock_width;
    let usage_fits = total_width > base_width + after_width + usage_width + 2;
    let after_fits = total_width > base_width + after_width + 2;
    let combined_width = base_width
        + if after_fits { after_width } else { 0 }
        + if usage_fits { usage_width } else { 0 };
    // Only draw when it fits alongside the left hints (leave a small gap), so narrow
    // terminals keep the shortcut hints rather than being overwritten.
    if combined_width > 0 && total_width > combined_width + 2 {
        let start_col = total_width - combined_width - 1;
        render_ops += RenderOpCommon::MoveCursorPositionAbs(vp_col(start_col as u16) + row_idx);
        render_ops += RenderOpCommon::ApplyColors(Some(normal_style));
        render_ops += RenderOpIR::PaintTextWithAttributes(" ".into(), Some(normal_style));
        for (bar, label) in flags {
            render_ops += RenderOpCommon::ApplyColors(Some(normal_style));
            render_ops += RenderOpIR::PaintTextWithAttributes(bar.into(), Some(normal_style));
            render_ops += RenderOpCommon::ApplyColors(Some(dirty_style));
            render_ops += RenderOpIR::PaintTextWithAttributes(label.into(), Some(dirty_style));
        }
        if after_fits && let Some((text, counting_down)) = after_agents {
            let style = if counting_down {
                warning_style
            } else {
                normal_style
            };
            render_ops += RenderOpCommon::ApplyColors(Some(style));
            render_ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
        }
        if usage_fits {
            use crate::usage::Alert;
            for (text, alert) in usage {
                let style = match alert {
                    Alert::Error => error_style,
                    Alert::Warning => warning_style,
                    Alert::Normal => normal_style,
                };
                render_ops += RenderOpCommon::ApplyColors(Some(style));
                render_ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
            }
        }
        render_ops += RenderOpCommon::ApplyColors(Some(normal_style));
        render_ops += RenderOpIR::PaintTextWithAttributes(clock.into(), Some(normal_style));
    }

    pipeline.push(ZOrder::Normal, render_ops);
}

/// Hints come from the live keymap, so a rebinding in config.kdl shows in them rather than
/// the letter this code was written with.
fn leader_label(state: &crate::tui::state::AppState, action: crate::tui::keymap::Action) -> String {
    state
        .keymap
        .leader_key_for(action)
        .map(|k| crate::tui::keymap::hint(&k))
        .unwrap_or_default()
}

/// What the bar says on its left: the title of the segment in front, then the hints.
fn hints(state: &crate::tui::state::AppState) -> (String, Cow<'static, str>) {
    use crate::tui::keymap::Action;
    use crate::tui::modal::Modal;
    use crate::tui::modal::conversation_tree::state::TodoPending;
    use crate::tui::modal::conversation_tree::state::TreeMode;
    use crate::tui::pane_manager::Window;
    // Two global keys sharing a modifier read as one chord: `Ctrl+↑/↓`, not `Ctrl+↑/Ctrl+↓`.
    let global_pair = |a: Action, b: Action| state.keymap.global_pair(a, b);

    if let Some(modal) = state.modal.as_ref() {
        // A modal takes every key there is: the bar says what it takes, and nothing else.
        let hint = match modal {
            Modal::ConversationTree => conversation_tree_alert(state).map(Cow::Owned),
            _ => None,
        };
        let (title, keys) = match modal {
            Modal::ConversationTree if state.tree_mode == TreeMode::Todo => {
                match state.todo_view.pending {
                    None => ("Todo", Modal::TODO_HINT),
                    Some(TodoPending::Reason { .. }) => ("Todo", Modal::TODO_REASON_HINT),
                    Some(TodoPending::Status(_) | TodoPending::Priority(_)) => {
                        ("Todo", Modal::TODO_CHOICE_HINT)
                    }
                }
            }
            _ => (modal.title(), modal.hint()),
        };
        (format!(" {title} "), hint.unwrap_or(Cow::Borrowed(keys)))
    } else if state.leader_active {
        (
            " Leader ".to_string(),
            Cow::Owned(format!(
                "{}:Picker  {}:Session  {}:Term  {}:Cmd  {}:Git  {}:Chat  {}:Todo  {}:Favorite  {}:Model  {}:To back  {}:Close  {}:Detach  {}:Quit  {}:Next/Prev  {}:Cancel",
                leader_label(state, Action::OpenWindowPicker),
                leader_label(state, Action::OpenSessionPicker),
                state
                    .keymap
                    .leader_pair(Action::OpenTerminal, Action::OpenTerminalBefore),
                leader_label(state, Action::OpenCommandLine),
                state
                    .keymap
                    .leader_pair(Action::OpenGitLog, Action::OpenGitLogBefore),
                state
                    .keymap
                    .leader_pair(Action::OpenConversations, Action::OpenConversationsBefore),
                state
                    .keymap
                    .leader_pair(Action::OpenTodo, Action::OpenTodoBefore),
                leader_label(state, Action::ToggleFavorite),
                leader_label(state, Action::OpenModelPicker),
                leader_label(state, Action::SendToBack),
                leader_label(state, Action::ClosePane),
                leader_label(state, Action::Detach),
                leader_label(state, Action::Quit),
                state
                    .keymap
                    .leader_pair(Action::FocusNext, Action::FocusPrev),
                leader_label(state, Action::DismissLeader),
            )),
        )
    } else {
        let pane = {
            let rest: &'static str = match state.pane_manager.focused_window().as_ref() {
                Some(Window::FilePreview(key)) if state.is_markdown(*key) => {
                    "e:Edit  m:Rendered/Source  Bksp:Send to back  ::Command"
                }
                Some(Window::FilePreview(_)) => "e:Edit  Bksp:Send to back  ::Command",
                Some(Window::GitLog(_)) => {
                    "Bksp:Send to back  Enter:Diff  Shift+Enter:Diff before  /:Search  b:Branch  ?:Help  Esc:Clear search"
                }
                Some(Window::CommitDiff(id)) => {
                    use crate::tui::panes::commit_diff_pane::CommitDiffPaneComponent;
                    match (
                        CommitDiffPaneComponent::enter_opens(state, *id),
                        CommitDiffPaneComponent::folds_apply(state, *id),
                    ) {
                        (true, _) => {
                            "Up/Down:File  Enter:Open  Left/Right,Space:Fold  /,?:Search  n,N:Next/Prev  <,>:Join  r:Reverse  l,L:Log  Bksp:Send to back  Esc:Clear search"
                        }
                        (false, true) => {
                            "Up/Down:File  Left/Right,Space:Fold  /,?:Search  n,N:Next/Prev  <,>:Join  r:Reverse  l,L:Log  Bksp:Send to back  Esc:Clear search"
                        }
                        (false, false) => {
                            "Up/Down:File  /,?:Search  n,N:Next/Prev  <,>:Join  r:Reverse  l,L:Log  Bksp:Send to back  Esc:Clear search"
                        }
                    }
                }
                Some(Window::Discussion(_)) => "Enter:Send  Shift+Enter:New line",
                Some(Window::Report(_)) => "Bksp:Send to back",
                Some(Window::Todo(id)) if state.todo_drafts.contains_key(id) => {
                    "Enter:Create  Shift+Enter:New line  Esc:Discard"
                }
                Some(Window::Todo(id))
                    if state
                        .todo_windows
                        .get(id)
                        .is_some_and(|shown| shown.edit.is_some()) =>
                {
                    "Enter:Save  Shift+Enter:New line  Esc:Cancel"
                }
                Some(Window::Todo(id))
                    if state
                        .todo_windows
                        .get(id)
                        .is_some_and(|shown| shown.armed_delete.is_some()) =>
                {
                    "d:Delete the comment  any other key:Cancel"
                }
                Some(Window::Todo(_)) => {
                    "Bksp:Send to back  Up/Down:Block  Enter:Open  Shift+Enter:Open before  e:Edit  c:Comment  d d:Delete  n,N:New sub-item"
                }
                Some(Window::Terminal(_)) if !state.terminal_grabbed => {
                    "Bksp:Send to back  Enter:grab"
                }
                Some(Window::Terminal(_)) | None => "",
            };
            // Global shortcuts.
            if (!matches!(
                state.pane_manager.focused_window(),
                Some(Window::Terminal(_))
            ) || !state.terminal_grabbed)
                && !state.drag.active
            {
                Cow::Owned(format!(
                    "{}:Next/Prev  {}:Resize  {}:Move  {rest}",
                    global_pair(Action::FocusNext, Action::FocusPrev),
                    global_pair(Action::ResizeShrink, Action::ResizeGrow),
                    global_pair(Action::MovePaneForward, Action::MovePaneBackward),
                ))
            } else {
                Cow::Borrowed(rest)
            }
        };
        // A notice is the answer to the last key, which outside the panel only this bar shows.
        let pane = match &state.notice {
            Some(notice) => Cow::Owned(notice.clone()),
            None => pane,
        };
        (
            format!(
                " {}: Leader ",
                crate::tui::keymap::hint(&state.keymap.leader_key)
            ),
            pane,
        )
    }
}

/// The status-bar clock: local time of day, 24h, as a `│ HH:MM ` segment.
fn clock_text(now: i64, offset_secs: i32) -> String {
    format!("│ {} ", crate::util::time::local_hhmm(now, offset_secs))
}

/// The endpoint the spending on screen belongs to: the picker, window or tree row in focus.
fn focused_endpoint(state: &crate::tui::state::AppState) -> Option<String> {
    use crate::tui::modal::Modal;
    use crate::tui::modal::conversation_tree::state::RowTarget;
    use crate::tui::modal::conversation_tree::state::TreeMode;
    use crate::tui::pane_manager::Window;
    let window_endpoint =
        |id: &usize| Some(state.discussions.get(id)?.model.as_ref()?.endpoint.clone());
    if let Some(Modal::ModelPicker(_)) = state.modal {
        let picker = &state.model_picker;
        let selected = picker
            .selected
            .or_else(|| picker.results.first().copied())?;
        return Some(state.models.specs.get(selected)?.endpoint.clone());
    }
    if let Some(Modal::ConversationTree) = state.modal {
        if state.tree_mode == TreeMode::Todo {
            return None;
        }
        return match state.tree_view.list.selected.as_ref()? {
            RowTarget::Node(node) => state.conversations.read().node(node)?.meta.endpoint.clone(),
            RowTarget::Queued { window, .. } => window_endpoint(window),
        };
    }
    match state.pane_manager.focused_window().as_ref()? {
        Window::Discussion(id) => window_endpoint(id),
        _ => None,
    }
}

/// The status-bar entry for the spending behind the focused window's endpoint;
/// empty when that endpoint reports no usage or its usage is not known yet.
fn focused_usage(state: &crate::tui::state::AppState) -> Vec<(String, crate::usage::Alert)> {
    let entry = || {
        let endpoint = focused_endpoint(state)?;
        let kind = &state.agent.endpoint(&endpoint)?.kind;
        let label = kind.usage_label()?;
        let usage = state.usage.get(&endpoint)?;
        Some(usage.entry(
            kind.provider(),
            label,
            crate::util::time::now_secs(),
            crate::util::time::local_offset_secs,
        ))
    };
    entry().unwrap_or_default()
}

/// Asks what each OpenRouter key of the configuration has spent. Its counter settles
/// seconds after the requests that spent it, so the display is polled at startup and
/// between turns, not only when a turn ends.
pub(super) fn poll_openrouter_usage(
    state: &crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
) {
    use crate::endpoint::EndpointKind;
    for endpoint in &state.agent.endpoints {
        let EndpointKind::Http { provider, .. } = &endpoint.kind else {
            continue;
        };
        if crate::usage::polls_the_key(*provider) {
            crate::agent::turn::report_usage(endpoint.clone(), None, main_tx.clone());
        }
    }
}

/// A message that must not be cut off by the regular hints: the leader armed in the panel,
/// a failure, or a pending delete confirmation.
fn conversation_tree_alert(state: &crate::tui::state::AppState) -> Option<String> {
    use crate::tui::modal::conversation_tree::state::TreeMode;
    if state.leader_active {
        use crate::tui::keymap::Action;
        let chat = state
            .keymap
            .leader_pair(Action::OpenConversations, Action::OpenConversationsBefore);
        let todo = state
            .keymap
            .leader_pair(Action::OpenTodo, Action::OpenTodoBefore);
        // Each chord toggles its own list, so the one of the mode in front is the close.
        return Some(match state.tree_mode {
            TreeMode::Conversations => {
                format!("{chat}:Close  {todo}:Todo  any other key:Cancel")
            }
            TreeMode::Todo => format!("{chat}:Chat  {todo}:Close  any other key:Cancel"),
        });
    }
    if let Some(notice) = &state.notice {
        return Some(notice.clone());
    }
    if state.tree_mode == TreeMode::Todo {
        let id = state.todo_view.armed_delete.as_ref()?;
        let count = state.todos.read().subtree(id).len();
        return Some(format!(
            "d again: delete {count} item(s)  any other key: Cancel"
        ));
    }
    let id = state.tree_view.armed_delete.as_ref()?;
    let count = state.conversations.read().subtree_len(id);
    Some(format!(
        "d again: delete {count} node(s)  any other key: Cancel"
    ))
}

#[cfg(test)]
mod tests {
    use super::{clock_text, conversation_tree_alert};

    #[test]
    fn a_notice_outside_the_panel_replaces_the_hints() {
        let state = crate::tui::state::AppState {
            notice: Some("not in a session".to_string()),
            ..crate::tui::state::AppState::default()
        };
        assert_eq!(super::hints(&state).1, "not in a session");
    }

    #[test]
    fn clock_text_is_local_24h() {
        assert_eq!(clock_text(0, 0), "│ 00:00 ");
        assert_eq!(clock_text(86_399, 0), "│ 23:59 ");
        assert_eq!(clock_text(0, 7_200), "│ 02:00 ");
        assert_eq!(clock_text(0, -3_600), "│ 23:00 ");
    }

    #[test]
    fn an_armed_leader_in_the_panel_says_what_the_next_key_does() {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let mut state = crate::tui::state::AppState::default();
        assert_eq!(conversation_tree_alert(&state), None);
        state.leader_active = true;
        assert_eq!(
            conversation_tree_alert(&state),
            Some("c/C:Close  t/T:Todo  any other key:Cancel".to_string())
        );
        state.tree_mode = TreeMode::Todo;
        assert_eq!(
            conversation_tree_alert(&state),
            Some("c/C:Chat  t/T:Close  any other key:Cancel".to_string())
        );
    }

    #[test]
    fn a_todo_window_with_an_armed_delete_says_what_the_next_key_does() {
        use crate::tui::pane_manager::Window;
        let mut state = crate::tui::state::AppState::default();
        state.pane_manager.set_focus(Window::Todo(7));
        let mut shown =
            crate::tui::panes::todo::state::TodoWindowState::new(crate::todo::TodoId::new("item"));
        state.todo_windows.insert(7, shown.clone());
        assert!(!super::hints(&state).1.contains("Cancel"));
        shown.armed_delete = Some(1);
        state.todo_windows.insert(7, shown);
        assert!(super::hints(&state).1.contains("d:Delete the comment"));
    }

    /// The bar promises `Enter:Open` only on a stat row, and the fold keys only where a file
    /// is their target.
    #[test]
    fn the_diff_hint_names_only_the_keys_that_act_on_the_top_row() {
        use crate::git::diff::CommitDiff;
        use crate::git::diff::DiffTarget;
        use crate::git::diff::{DiffFile, DiffKind, DiffLine, FileStatus};
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::diff_view::DiffRow;
        use crate::tui::panes::diff_view::DiffViewState;
        use crate::tui::state::AppState;
        let id = DiffTarget::commit([7u8; 20]);
        let window = Window::CommitDiff(id);
        let mut state = AppState::blank_for_test();
        state.pane_manager.set_focus(window);
        let line = || DiffLine {
            kind: DiffKind::Context,
            text: "one".to_string(),
        };
        let diff = std::sync::Arc::new(CommitDiff {
            summary: None,
            lines: std::sync::Arc::new(vec![line(), line()]),
            files: vec![
                DiffFile {
                    path: "a".to_string(),
                    status: FileStatus::Modified,
                    lines: 0..1,
                    added: 1,
                    removed: 1,
                    binary: false,
                },
                DiffFile {
                    path: "b".to_string(),
                    status: FileStatus::Modified,
                    lines: 1..2,
                    added: 1,
                    removed: 1,
                    binary: false,
                },
            ],
        });
        state
            .diff_views
            .insert(id, DiffViewState::new(&diff, Some(FileStatus::Deleted)));
        assert!(!super::hints(&state).1.contains("Enter:Open"));
        state
            .commit_diffs
            .finish(id, Ok(std::sync::Arc::clone(&diff)));
        let header = state.diff_views[&id]
            .rows()
            .iter()
            .position(|row| *row == DiffRow::Header(0))
            .expect("a header row");
        assert!(super::hints(&state).1.contains("Enter:Open"));
        assert!(super::hints(&state).1.contains("Space:Fold"));
        state.pane_manager.scroll_mut(&window).offset = header;
        assert!(!super::hints(&state).1.contains("Enter:Open"));
        assert!(super::hints(&state).1.contains("Space:Fold"));
        let total = state.diff_views[&id]
            .rows()
            .iter()
            .position(|row| *row == DiffRow::Total)
            .expect("a total row");
        state.pane_manager.scroll_mut(&window).offset = total;
        assert!(!super::hints(&state).1.contains("Space:Fold"));
    }

    #[test]
    fn an_armed_todo_row_says_how_many_items_the_next_d_deletes() {
        use crate::todo::Priority;
        use crate::todo::Status;
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (_tmp, store, ids) = crate::tui::modal::conversation_tree::test_support::todos_with(&[
            ("parent", None, Status::Todo, Priority::P2),
            ("child", Some(0), Status::Todo, Priority::P2),
        ]);
        let mut state = crate::tui::state::AppState::blank_for_test();
        *state.todos.write() = store;
        state.tree_mode = TreeMode::Todo;
        assert_eq!(conversation_tree_alert(&state), None);
        state.todo_view.armed_delete = Some(ids[0].clone());
        assert_eq!(
            conversation_tree_alert(&state).as_deref(),
            Some("d again: delete 2 item(s)  any other key: Cancel")
        );
    }
}
