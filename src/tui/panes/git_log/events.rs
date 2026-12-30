//! The keys and the mouse a git log window takes: a `/` query, the arrows and page keys over
//! the list and the body, and the letters that act on the selected commit. Every mouse
//! position is moved into the pane's own coordinates here, once, so a hit test below counts
//! rows and columns from the content's origin and nothing else.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

impl crate::tui::panes::git_log::GitLogPaneComponent {
    pub(crate) fn handle_input(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        input_event: InputEvent,
        _has_focus: &mut HasFocus,
    ) -> CommonResult<EventPropagation> {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let main_tx = global_data.main_thread_channel_sender.clone();
        let state = &mut global_data.state;
        let Some(window_id) = self.window_id(state) else {
            return Ok(EventPropagation::Propagate);
        };
        if !state.git_logs.contains_key(&window_id) {
            return Ok(EventPropagation::Propagate);
        }

        if let InputEvent::Mouse(mouse) = &input_event {
            // A body drag holds the mouse until the button comes up. A wheel in between
            // would move the description the open selection is read against.
            if self.view.dragging()
                && matches!(
                    mouse.kind,
                    MouseInputKind::ScrollUp | MouseInputKind::ScrollDown
                )
            {
                return Ok(EventPropagation::Consumed);
            }
            if self.body_mouse(state, window_id, mouse) {
                return Ok(EventPropagation::ConsumedRender);
            }
        }

        let AppState {
            git_logs,
            pane_manager,
            ..
        } = state;
        let Some(win) = git_logs.get_mut(&window_id) else {
            return Ok(EventPropagation::Propagate);
        };
        use crate::tui::panes::git_log::actions::LogAction;
        use crate::tui::panes::git_log::list::Follow;
        let mut run: Option<LogAction> = None;
        let mut before = false;
        // The field a click copied, or the ref run beside the hash it took a name from:
        // both worked out before the window is borrowed mutably.
        let mut copied = None;
        let mut copied_ref: Option<(usize, usize, String)> = None;
        // Every hit test below is in pane coordinates: the pointer is moved into them once,
        // and a pointer outside the pane is nothing at all.
        let pointer = match &input_event {
            InputEvent::Mouse(mouse) => self.local(mouse.pos),
            _ => None,
        };

        if let InputEvent::Keyboard(KeyPress::Plain {
            key: Key::Character('/'),
        }) = input_event
            && !win.search_active
        {
            win.search_active = true;
            if win.query.text().is_empty() {
                win.filtered = None;
            } else {
                crate::tui::panes::git_log::list::apply_filter(win, Follow::Commit);
            }
            return Ok(EventPropagation::ConsumedRender);
        }

        if let InputEvent::Keyboard(KeyPress::Plain {
            key: Key::Character('b'),
        }) = input_event
            && !win.search_active
        {
            crate::tui::modal::branch_picker::open(state, main_tx, window_id);
            return Ok(EventPropagation::ConsumedRender);
        }

        match &input_event {
            // The window's own keys are letters, so none of them may be taken from a `/`
            // query being typed.
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character(key),
            }) if !win.search_active => {
                run = LogAction::from_char(*key);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) if win.search_active => {
                win.query.clear();
                crate::tui::panes::git_log::list::apply_filter(win, Follow::Commit);
                win.search_active = false;
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) if win.help => {
                win.help = false;
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Backspace),
            }) if !win.search_active => {
                crate::tui::focus::send_to_back(state, Window::GitLog(window_id));
                return Ok(EventPropagation::ConsumedRender);
            }
            // Enter on a `/` query only closes it, so the same key cannot open a window
            // while the user is still typing a filter.
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }) if win.search_active => {
                win.search_active = false;
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }) => {
                run = Some(LogAction::Diff);
            }
            event if crate::tui::focus::is_shift_enter(event) && !win.search_active => {
                run = Some(LogAction::Diff);
                before = true;
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Up),
            }) if Self::move_selection(
                win,
                win.selected.saturating_sub(1),
                crate::tui::panes::git_log::list::visible_len(win),
            ) =>
            {
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Down),
            }) if Self::move_selection(
                win,
                win.selected + 1,
                crate::tui::panes::git_log::list::visible_len(win),
            ) =>
            {
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::PageUp),
            }) => {
                return Ok(
                    if Self::move_selection(
                        win,
                        win.selected.saturating_sub(self.list_rows.max(1)),
                        crate::tui::panes::git_log::list::visible_len(win),
                    ) {
                        EventPropagation::ConsumedRender
                    } else {
                        EventPropagation::Consumed
                    },
                );
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::PageUp),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => {
                win.detail
                    .scroll_to(win.detail.offset.saturating_sub(self.body_page().max(1)));
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::PageDown),
            }) => {
                return Ok(
                    if Self::move_selection(
                        win,
                        win.selected.saturating_add(self.list_rows.max(1)),
                        crate::tui::panes::git_log::list::visible_len(win),
                    ) {
                        EventPropagation::ConsumedRender
                    } else {
                        EventPropagation::Consumed
                    },
                );
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::PageDown),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => {
                win.detail
                    .scroll_to(win.detail.offset.saturating_add(self.body_page().max(1)));
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::Up),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => {
                win.detail.scroll_to(win.detail.offset.saturating_sub(1));
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::Down),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => {
                win.detail.scroll_to(win.detail.offset.saturating_add(1));
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Home),
            }) if Self::move_selection(
                win,
                0,
                crate::tui::panes::git_log::list::visible_len(win),
            ) =>
            {
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::End),
            }) if Self::move_selection(
                win,
                crate::tui::panes::git_log::list::visible_len(win).saturating_sub(1),
                crate::tui::panes::git_log::list::visible_len(win),
            ) =>
            {
                return Ok(EventPropagation::ConsumedRender);
            }
            // The wheel over the body scrolls the description; anywhere else in the pane it
            // walks the list, so a long body can be read without losing the commit under it.
            // Outside the pane it is nothing at all, as a click is.
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::ScrollUp,
                ..
            }) if pointer.is_some_and(|(row, _)| self.on_body_rows(row)) => {
                win.detail.scroll_to(
                    win.detail
                        .offset
                        .saturating_sub(crate::tui::pane_manager::WHEEL_STEP),
                );
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::ScrollDown,
                ..
            }) if pointer.is_some_and(|(row, _)| self.on_body_rows(row)) => {
                win.detail.scroll_to(
                    win.detail
                        .offset
                        .saturating_add(crate::tui::pane_manager::WHEEL_STEP),
                );
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::ScrollUp,
                ..
            }) if pointer.is_some() => {
                return Ok(
                    if Self::move_selection(
                        win,
                        win.selected.saturating_sub(1),
                        crate::tui::panes::git_log::list::visible_len(win),
                    ) {
                        EventPropagation::ConsumedRender
                    } else {
                        // At the first commit nothing moves, but the wheel landed on the
                        // pane and is its to consume: without a render, so nothing above
                        // the pane in the route acts on it as well.
                        EventPropagation::Consumed
                    },
                );
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::ScrollDown,
                ..
            }) if pointer.is_some() => {
                return Ok(
                    if Self::move_selection(
                        win,
                        win.selected + 1,
                        crate::tui::panes::git_log::list::visible_len(win),
                    ) {
                        EventPropagation::ConsumedRender
                    } else {
                        EventPropagation::Consumed
                    },
                );
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::MouseDown(Button::Left),
                ..
            }) => {
                let Some((row, col)) = pointer else {
                    return Ok(EventPropagation::Propagate);
                };
                if let Some((_, key)) = self.help_rows.iter().find(|(at, _)| *at == row) {
                    run = Some(*key);
                }
                if let Some((ref_run, name)) = self.ref_at(row, col) {
                    copied_ref = Some((row - self.block_origin_row, ref_run, name));
                } else if let Some(kind) = self.field_at(row) {
                    copied = Some((row - self.block_origin_row, kind));
                }
                if row < self.list_rows {
                    let scroll = pane_manager.scroll(&Window::GitLog(window_id)).offset;
                    if Self::move_selection(
                        win,
                        scroll + row,
                        crate::tui::panes::git_log::list::visible_len(win),
                    ) {
                        return Ok(EventPropagation::ConsumedRender);
                    }
                }
            }
            _ => {}
        }

        if win.search_active {
            // Only a key that changes the text ranks again: moving the cursor within the
            // query leaves the list as it is, so a match the reader walked down to stays
            // selected under their cursor keys.
            let before_typing = win.query.text().to_string();
            if win.query.handle_key(&input_event) {
                if win.query.text() != before_typing {
                    // Erasing the last character clears the query, which keeps the reader
                    // on the commit they picked; text that still matches takes the top.
                    let follow = if win.query.text().is_empty() {
                        Follow::Commit
                    } else {
                        Follow::Top
                    };
                    crate::tui::panes::git_log::list::apply_filter(win, follow);
                }
                return Ok(EventPropagation::ConsumedRender);
            }
        }

        // The commit a click landed on, read before the window's borrow goes: the flash of
        // the copy below names it.
        let click_commit = crate::tui::panes::git_log::list::selected_commit(win);

        if let Some((index, kind)) = copied {
            let value = click_commit
                .and_then(|id| crate::tui::panes::git_log::header::header_of(state, id))
                .and_then(|header| crate::tui::panes::git_log::header::field_value(&header, kind));
            if let (Some(commit), Some(value)) = (click_commit, value) {
                crate::util::clipboard::copy(value);
                if let Some(win) = state.git_logs.get_mut(&window_id) {
                    win.copied = Some(crate::tui::panes::git_log::state::CopyFlash {
                        commit,
                        row: index,
                        ref_run: None,
                        at: std::time::Instant::now(),
                    });
                }
                crate::tui::panes::git_log::header::spawn_flash_end(main_tx);
                return Ok(EventPropagation::ConsumedRender);
            }
        }

        if let Some((index, ref_run, name)) = copied_ref {
            crate::util::clipboard::copy(name);
            if let Some(commit) = click_commit
                && let Some(win) = state.git_logs.get_mut(&window_id)
            {
                win.copied = Some(crate::tui::panes::git_log::state::CopyFlash {
                    commit,
                    row: index,
                    ref_run: Some(ref_run),
                    at: std::time::Instant::now(),
                });
            }
            crate::tui::panes::git_log::header::spawn_flash_end(main_tx);
            return Ok(EventPropagation::ConsumedRender);
        }

        if let Some(action) = run {
            let selected = state
                .git_logs
                .get(&window_id)
                .and_then(crate::tui::panes::git_log::list::selected_commit);
            let source = state.git_logs.get(&window_id).map_or_else(
                crate::tui::panes::git_log::state::LogSource::default,
                |win| win.source.clone(),
            );
            let run_action = |state: &mut crate::tui::state::AppState| {
                crate::tui::panes::git_log::actions::run_action(
                    state,
                    main_tx.clone(),
                    action,
                    selected,
                    &source,
                    window_id,
                )
            };
            let notice = if before {
                crate::tui::focus::open_before(state, run_action)
            } else {
                run_action(state)
            };
            if let Some(win) = state.git_logs.get_mut(&window_id) {
                win.notice = notice.map(crate::tui::notice::Notice::new);
            }
            if state
                .git_logs
                .get(&window_id)
                .is_some_and(|win| win.notice.is_some())
            {
                crate::tui::notice::redraw_after(&main_tx, crate::tui::notice::SHOWN_FOR);
            }
            return Ok(EventPropagation::ConsumedRender);
        }

        Ok(EventPropagation::Propagate)
    }
}
