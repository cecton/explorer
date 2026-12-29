#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// A backward key's `open_side` lasts for its event, or until the picker it opened closes:
/// left set, it would open the next unrelated window (a diff, an agent's report) on the left.
pub(super) fn handle(
    app: &mut crate::tui::app::AppMain,
    input_event: InputEvent,
    global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
    component_registry_map: &mut ComponentRegistryMap<
        crate::tui::state::AppState,
        crate::signal::AppSignal,
    >,
    has_focus: &mut HasFocus,
) -> CommonResult<EventPropagation> {
    let result = handle_event(
        app,
        input_event,
        global_data,
        component_registry_map,
        has_focus,
    );
    if global_data.state.modal.is_none() {
        use crate::tui::pane_manager::Side;
        global_data.state.open_side = Side::After;
    }
    result
}

fn handle_event(
    app: &mut crate::tui::app::AppMain,
    input_event: InputEvent,
    global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
    component_registry_map: &mut ComponentRegistryMap<
        crate::tui::state::AppState,
        crate::signal::AppSignal,
    >,
    has_focus: &mut HasFocus,
) -> CommonResult<EventPropagation> {
    use crate::tui::command_line::CommandLine;
    use crate::tui::keymap::Action;
    use crate::tui::modal::conversation_tree::state::TreeMode;
    use crate::tui::modal::model_picker::ModelPickerPurpose;
    use crate::tui::pane_manager::Window;
    use crate::tui::panes::git_log::GitLogPaneComponent;
    let surface_size = crate::tui::app::surface_size(global_data.window_size);
    global_data.state.pane_manager.relayout(surface_size);
    // After the layout, which can move the view: the focused window's slot is read from it.
    crate::tui::app::sync_has_focus(&global_data.state, has_focus);
    if let InputEvent::Resize(_) = input_event {
        crate::tui::app::top_bar::set_title(&global_data.state);
    }
    disarm_unfocused_todo_deletes(&mut global_data.state, &input_event);

    // A modal is in front of every pane and of every shortcut: it takes the event, and no
    // other path below this line runs. A resize still asks for the frame it moved.
    if global_data.state.modal.is_some() {
        if let InputEvent::Resize(_) = input_event {
            return Ok(EventPropagation::ConsumedRender);
        }
        let senders = crate::tui::modal::window_picker::Senders {
            generation: &app.picker_generation,
            results_tx: &app.picker_results_tx,
        };
        let main_tx = global_data.main_thread_channel_sender.clone();
        crate::tui::modal::dispatch(
            &mut global_data.state,
            input_event,
            senders,
            &mut app.modal_components.tree,
            main_tx,
        );
        return Ok(EventPropagation::ConsumedRender);
    }

    if crate::tui::after_agents::cancel_on_input(&mut global_data.state, &input_event) {
        disarm_all_todo_deletes(&mut global_data.state);
        return Ok(EventPropagation::ConsumedRender);
    }

    if global_data.state.command_line.is_some()
        && CommandLine::handle_event(&input_event, global_data)
    {
        return Ok(EventPropagation::ConsumedRender);
    }

    // The single KeyPress driving all top-level (leader + global) shortcuts, resolved
    // against the configurable keymap below.
    let keyboard = match input_event {
        InputEvent::Keyboard(kp) => Some(kp),
        _ => None,
    };

    // A notice outside the panel is the answer to the last key, so the next one clears it.
    if keyboard.is_some() {
        global_data.state.tree_view.notice = None;
    }

    // Leader key activation.
    if let Some(kp) = keyboard
        && kp == global_data.state.keymap.leader_key
        && !global_data.state.mouse_drag_active
        && !global_data.state.leader_active
    {
        global_data.state.leader_active = true;
        global_data.state.terminal_grabbed = false;
        return Ok(EventPropagation::ConsumedRender);
    }

    // Leader key dispatch.
    if global_data.state.leader_active && !global_data.state.mouse_drag_active {
        global_data.state.leader_active = false;
        let action = keyboard.and_then(|kp| global_data.state.keymap.leader_action(&kp));
        if matches!(
            action,
            Some(
                Action::OpenTerminalBefore
                    | Action::OpenGitLogBefore
                    | Action::OpenConversationsBefore
                    | Action::OpenTodoBefore
            )
        ) {
            use crate::tui::pane_manager::Side;
            global_data.state.open_side = Side::Before;
        }
        match action {
            Some(Action::GrabTerminal) => {
                // Pressing the leader key again grabs the focused terminal. Unlike the
                // other arms this deliberately does not return: the event still falls
                // through to the focused component (matching the original behavior).
                if matches!(
                    global_data.state.pane_manager.focused_window(),
                    Some(Window::Terminal(_))
                ) {
                    global_data.state.terminal_grabbed = true;
                }
            }
            Some(Action::OpenWindowPicker) => {
                crate::tui::modal::window_picker::open(&mut global_data.state);
                return Ok(EventPropagation::ConsumedRender);
            }
            Some(Action::OpenSessionPicker) => {
                let main_tx = global_data.main_thread_channel_sender.clone();
                crate::tui::modal::session_picker::open(&mut global_data.state, main_tx);
                return Ok(EventPropagation::ConsumedRender);
            }
            Some(Action::OpenTerminal | Action::OpenTerminalBefore) => {
                return crate::tui::panes::terminal::spawn::open(
                    global_data,
                    crate::tui::panes::terminal::spawn::Request {
                        cmd: None,
                        cwd: None,
                        pane_size: None,
                        id: None,
                        replace_window: None,
                        transient: false,
                        event_tx: &app.terminal_event_tx,
                    },
                );
            }
            Some(Action::OpenCommandLine) => {
                let state = &mut global_data.state;
                state.command_line = Some(CommandLine::new(state.pane_manager.focused_window()));
                return Ok(EventPropagation::ConsumedRender);
            }
            Some(Action::OpenGitLog | Action::OpenGitLogBefore) => {
                let main_tx = global_data.main_thread_channel_sender.clone();
                GitLogPaneComponent::open_head(&mut global_data.state, main_tx);
                return Ok(EventPropagation::ConsumedRender);
            }
            Some(Action::OpenConversations | Action::OpenConversationsBefore) => {
                crate::tui::modal::conversation_tree::open(
                    &mut global_data.state,
                    TreeMode::Conversations,
                );
                return Ok(EventPropagation::ConsumedRender);
            }
            Some(Action::OpenTodo | Action::OpenTodoBefore) => {
                crate::tui::modal::conversation_tree::open(&mut global_data.state, TreeMode::Todo);
                return Ok(EventPropagation::ConsumedRender);
            }
            Some(Action::ToggleFavorite) => {
                let state = &mut global_data.state;
                if let Some(Window::Discussion(id)) = state.pane_manager.focused_window()
                    && let Some(node) = state
                        .discussions
                        .get(&id)
                        .and_then(|discussion| discussion.node.clone())
                    && let Err(e) = state.conversations.write().toggle_favorite(&node)
                {
                    tracing::warn!("failed to save favorite: {e}");
                    if let Some(discussion) = state.discussions.get_mut(&id) {
                        discussion.notice = Some(format!("favorite not saved: {e}"));
                    }
                }
                return Ok(EventPropagation::ConsumedRender);
            }
            Some(Action::OpenModelPicker) => {
                if let Some(Window::Discussion(id)) =
                    global_data.state.pane_manager.focused_window()
                    && global_data.state.discussions.contains_key(&id)
                {
                    let main_tx = global_data.main_thread_channel_sender.clone();
                    let purpose = ModelPickerPurpose::Window(id);
                    crate::tui::modal::model_picker::open(&mut global_data.state, main_tx, purpose);
                }
                return Ok(EventPropagation::ConsumedRender);
            }
            Some(action) => {
                if let Some(propagation) = crate::tui::app::input::apply_action(action, global_data)
                {
                    return Ok(propagation);
                }
            }
            _ => {}
        }
    }

    // Global shortcuts: Tab/BackTab moves focus; Ctrl+Up/Down resize; Ctrl+Left/Right reorder.
    // Skipped for Terminal panes so Tab reaches the PTY (e.g. shell completion).
    // When a terminal is ungrabbed Tab moves focus.
    let shortcuts_reach_here = (!matches!(
        global_data.state.pane_manager.focused_window(),
        Some(Window::Terminal(_))
    ) || !global_data.state.terminal_grabbed)
        && !global_data.state.mouse_drag_active;
    if shortcuts_reach_here
        && let Some(action) = keyboard.and_then(|kp| global_data.state.keymap.global_action(&kp))
        && let Some(propagation) = crate::tui::app::input::apply_action(action, global_data)
    {
        disarm_all_todo_deletes(&mut global_data.state);
        return Ok(propagation);
    }

    // Focus follows mouse: hovering over a pane makes it the focused window.
    if let InputEvent::Mouse(MouseInput {
        kind: MouseInputKind::MouseMove,
        maybe_modifier_keys: None,
        pos,
    }) = &input_event
        && !global_data.state.mouse_drag_active
    {
        let layout = global_data.state.pane_manager.visible();
        for slot in layout {
            let ox = slot.box_.style_adjusted_bounds.origin_pos.col_index;
            let oy = slot.box_.style_adjusted_bounds.origin_pos.row_index;
            let w = slot.box_.style_adjusted_bounds.bounds_size.col_width;
            let h = slot.box_.style_adjusted_bounds.bounds_size.row_height;
            if pos.col_index >= ox
                && pos.col_index < ox + w
                && pos.row_index >= oy
                && pos.row_index < oy + h
            {
                let window = slot.window;
                if global_data.state.pane_manager.focused_window() != Some(window) {
                    let old = global_data.state.pane_manager.focused_window();
                    global_data.state.pane_manager.set_focus(window);
                    crate::tui::focus::focus_pointer(&mut global_data.state, old);
                    return Ok(EventPropagation::ConsumedRender);
                }
                break;
            }
        }
    }

    ComponentRegistry::route_event_to_focused_component(
        global_data,
        input_event,
        component_registry_map,
        has_focus,
    )
}

/// Runs the shortcuts that mean the same thing in both keymap contexts, so the leader and
/// global tables share one body. Returns the propagation when it acted, `None` when the
/// action is one only the context that resolved it may handle. `Quit` and `Detach` are
/// bound in the leader table alone, so the global path never reaches them.
fn apply_action(
    action: crate::tui::keymap::Action,
    global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
) -> Option<EventPropagation> {
    use crate::tui::keymap::Action;
    use crate::tui::pane_manager::ResizeDelta;
    let state = &mut global_data.state;
    match action {
        Action::FocusNext | Action::FocusPrev => {
            let old = state.pane_manager.focused_window();
            let direction = if action == Action::FocusNext { 1 } else { -1 };
            state.pane_manager.focus_along(direction);
            crate::tui::focus::refocus(state, old);
        }
        Action::ResizeGrow | Action::ResizeShrink => {
            let delta = if action == Action::ResizeGrow {
                ResizeDelta::Grow
            } else {
                ResizeDelta::Shrink
            };
            state.pane_manager.resize_focused(delta);
            state.mark_session_dirty();
        }
        Action::MovePaneForward | Action::MovePaneBackward => {
            let Some(focused) = state.pane_manager.focused_window() else {
                return Some(EventPropagation::ConsumedRender);
            };
            if action == Action::MovePaneForward {
                state.pane_manager.move_forward(&focused);
            } else {
                state.pane_manager.move_backward(&focused);
            }
            state.mark_session_dirty();
        }
        Action::ClosePane => {
            let Some(old) = state.pane_manager.focused_window() else {
                return Some(EventPropagation::ConsumedRender);
            };
            crate::tui::focus::close_window(state, old);
        }
        Action::SendToBack => {
            let Some(focused) = state.pane_manager.focused_window() else {
                return Some(EventPropagation::ConsumedRender);
            };
            crate::tui::focus::send_to_back(state, focused);
        }
        // Only the leader table binds this, so the global path can never reach it.
        Action::Quit => return Some(EventPropagation::ExitMainEventLoop),
        Action::Detach => {
            if !crate::session_daemon::ask(crate::session_daemon::DETACH_SEQUENCE) {
                state.tree_view.notice = Some("not in a session".to_string());
            }
        }
        Action::DismissLeader => {}
        // The rest needs the context that resolved it: opening a window, or grabbing.
        Action::GrabTerminal
        | Action::OpenWindowPicker
        | Action::OpenTerminal
        | Action::OpenTerminalBefore
        | Action::OpenCommandLine
        | Action::OpenGitLog
        | Action::OpenGitLogBefore
        | Action::OpenConversations
        | Action::OpenConversationsBefore
        | Action::OpenTodo
        | Action::OpenTodoBefore
        | Action::ToggleFavorite
        | Action::OpenModelPicker
        | Action::OpenSessionPicker => return None,
    }
    Some(EventPropagation::ConsumedRender)
}

/// Keys that other paths take never reach the window, so its pending `d d` ends with focus.
/// A hover is no action, so outside a modal or the leader it leaves the arms alone.
fn disarm_unfocused_todo_deletes(
    state: &mut crate::tui::state::AppState,
    input_event: &InputEvent,
) {
    use crate::tui::pane_manager::Window;
    let hover = matches!(
        input_event,
        InputEvent::Mouse(MouseInput {
            kind: MouseInputKind::MouseMove,
            ..
        })
    );
    if hover && state.modal.is_none() && !state.leader_active {
        return;
    }
    let keep = match state.pane_manager.focused_window() {
        Some(Window::Todo(id)) if state.modal.is_none() && !state.leader_active => Some(id),
        _ => None,
    };
    for (id, shown) in state.todo_windows.iter_mut() {
        if Some(*id) != keep {
            shown.armed_delete = None;
        }
    }
}

/// Ends the pending `d d` of every todo window, for a key that another path took.
fn disarm_all_todo_deletes(state: &mut crate::tui::state::AppState) {
    for shown in state.todo_windows.values_mut() {
        shown.armed_delete = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pane_manager::Window;

    fn key() -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::Character('x'),
        })
    }

    fn state_with_armed_windows() -> crate::tui::state::AppState {
        let mut state = crate::tui::state::AppState::default();
        for id in [1, 2] {
            let mut shown = crate::tui::panes::todo::state::TodoWindowState::new(
                crate::todo::TodoId::new("item"),
            );
            shown.armed_delete = Some(3);
            state.todo_windows.insert(id, shown);
        }
        state.pane_manager.set_focus(Window::Todo(1));
        state
    }

    fn hover() -> InputEvent {
        InputEvent::Mouse(MouseInput {
            kind: MouseInputKind::MouseMove,
            pos: vp_col(0) + vp_row(0),
            maybe_modifier_keys: None,
        })
    }

    #[test]
    fn only_the_focused_todo_window_keeps_its_armed_delete() {
        let mut state = state_with_armed_windows();
        disarm_unfocused_todo_deletes(&mut state, &key());
        assert_eq!(state.todo_windows[&1].armed_delete, Some(3));
        assert_eq!(state.todo_windows[&2].armed_delete, None);
    }

    #[test]
    fn a_hover_outside_a_modal_or_the_leader_disarms_nothing() {
        let mut state = state_with_armed_windows();
        state.pane_manager.set_focus(Window::Todo(2));
        disarm_unfocused_todo_deletes(&mut state, &hover());
        assert_eq!(state.todo_windows[&1].armed_delete, Some(3));
        assert_eq!(state.todo_windows[&2].armed_delete, Some(3));
    }

    #[test]
    fn a_leader_chord_disarms_the_focused_todo_window_too() {
        let mut state = state_with_armed_windows();
        state.leader_active = true;
        disarm_unfocused_todo_deletes(&mut state, &key());
        assert_eq!(state.todo_windows[&1].armed_delete, None);
    }
}
