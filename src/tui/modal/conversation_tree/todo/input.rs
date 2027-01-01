#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::time::Instant;

fn plain(key: SpecialKey) -> InputEvent {
    InputEvent::Keyboard(KeyPress::Plain {
        key: Key::SpecialKey(key),
    })
}

impl crate::tui::modal::conversation_tree::ConversationTreeComponent {
    pub(crate) fn todo_title(state: &crate::tui::state::AppState) -> String {
        use crate::tui::modal::conversation_tree::state::TodoPending;
        let view = &state.todo_view;
        let name = match &view.pending {
            Some(TodoPending::Status(_)) => "Todo: set the status".to_string(),
            Some(TodoPending::Priority(_)) => "Todo: set the priority".to_string(),
            Some(TodoPending::Reason { .. }) => "Todo: reason".to_string(),
            None => "Todo".to_string(),
        };
        if view.list.filtering() {
            format!("{name} — {}", view.list.query.text().trim())
        } else {
            name
        }
    }

    pub(crate) fn todo_rows(
        state: &crate::tui::state::AppState,
    ) -> Vec<crate::tui::modal::conversation_tree::todo::TodoRow> {
        crate::tui::modal::conversation_tree::todo::rows(&state.todos.read(), &state.todo_view).0
    }

    pub(crate) fn handle_todo(
        &mut self,
        state: &mut crate::tui::state::AppState,
        input_event: InputEvent,
    ) -> EventPropagation {
        let rows = Self::todo_rows(state);
        let index = crate::tui::modal::conversation_tree::todo::selected_index(
            &rows,
            state.todo_view.list.selected.as_ref(),
        );
        state.todo_view.list.selected = rows.get(index).map(|row| row.id.clone());
        let armed = if matches!(
            input_event,
            InputEvent::Keyboard(_)
                | InputEvent::Mouse(MouseInput {
                    kind: MouseInputKind::MouseDown(_),
                    ..
                })
        ) {
            state.todo_view.armed_delete.take()
        } else {
            state.todo_view.armed_delete.clone()
        };
        if state.todo_view.pending.is_some() {
            Self::handle_pending(state, &input_event);
            return EventPropagation::ConsumedRender;
        }
        let page = state
            .todo_view
            .list
            .scroll
            .page_size
            .saturating_sub(1)
            .max(1);
        if matches!(input_event, InputEvent::Keyboard(_)) {
            state.notice = None;
        }

        let delta = match &input_event {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Up),
            }) => Some(-1),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Down),
            }) => Some(1),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::PageUp),
            }) => Some(-(page as isize)),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::PageDown),
            }) => Some(page as isize),
            _ => None,
        };
        if let Some(delta) = delta {
            Self::select_todo(state, &rows, index.saturating_add_signed(delta));
            return EventPropagation::ConsumedRender;
        }
        let clears_filter =
            input_event == plain(SpecialKey::Esc) && state.todo_view.list.filtering();
        if (state.todo_view.list.search_active || clears_filter)
            && matches!(
                input_event,
                InputEvent::Keyboard(_) | InputEvent::BracketedPaste(_)
            )
        {
            Self::handle_todo_search(state, &input_event);
            return EventPropagation::ConsumedRender;
        }
        match &input_event {
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::MouseDown(Button::Left),
                pos,
                ..
            }) => self.handle_todo_click(state, *pos, &rows),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('d'),
            }) => {
                if let Some(row) = rows.get(index) {
                    Self::delete_todo(state, &rows, index, armed.as_ref() == Some(&row.id));
                }
                EventPropagation::ConsumedRender
            }
            _ => self.handle_todo_key(state, &rows, index, &input_event),
        }
    }

    /// The first `d` arms the row; the second one removes it with its sub-items, never
    /// the conversations they link to.
    fn delete_todo(
        state: &mut crate::tui::state::AppState,
        rows: &[crate::tui::modal::conversation_tree::todo::TodoRow],
        index: usize,
        armed: bool,
    ) {
        let id = rows[index].id.clone();
        if !armed {
            state.todo_view.armed_delete = Some(id);
            return;
        }
        let removed = state
            .todos
            .write()
            .delete(&id, &crate::todo::Origin::user());
        match removed {
            Ok(removed) => {
                for gone in &removed {
                    state.todo_view.collapsed.remove(gone);
                }
                state.todo_view.list.selected = None;
                crate::tui::panes::todo::TodoComponent::todos_changed(state);
                let rows = Self::todo_rows(state);
                Self::select_todo(state, &rows, index);
            }
            Err(error) => state.notice = Some(error.to_string()),
        }
    }

    fn select_todo(
        state: &mut crate::tui::state::AppState,
        rows: &[crate::tui::modal::conversation_tree::todo::TodoRow],
        index: usize,
    ) {
        if let Some(row) = rows.get(index.min(rows.len().saturating_sub(1))) {
            state.todo_view.list.selected = Some(row.id.clone());
        }
    }

    /// Selects `id`, opening the folds that hide it.
    pub(crate) fn reveal_todo(state: &mut crate::tui::state::AppState, id: crate::todo::TodoId) {
        let store = state.todos.read();
        let mut ancestor = store.item(&id).and_then(|item| item.parent.clone());
        while let Some(current) = ancestor {
            state.todo_view.collapsed.remove(&current);
            ancestor = store.item(&current).and_then(|item| item.parent.clone());
        }
        drop(store);
        state.todo_view.list.selected = Some(id);
    }

    fn handle_todo_search(state: &mut crate::tui::state::AppState, input_event: &InputEvent) {
        if *input_event == plain(SpecialKey::Enter) {
            state.todo_view.list.end_search();
        } else if *input_event == plain(SpecialKey::Esc) {
            if state.todo_view.list.filtering() {
                let kept = Self::todo_rows(state)
                    .iter()
                    .find(|row| Some(&row.id) == state.todo_view.list.selected.as_ref())
                    .map(|row| row.id.clone())
                    .or_else(|| state.todo_view.list.before_search.take());
                if let Some(id) = kept {
                    Self::reveal_todo(state, id);
                }
            }
            state.todo_view.list.query.clear();
            state.todo_view.list.end_search();
        } else {
            let before = state.todo_view.list.query.text().to_string();
            state.todo_view.list.query.handle_key(input_event);
            if state.todo_view.list.query.text() != before {
                state.todo_view.list.selected = if state.todo_view.list.filtering() {
                    Self::todo_rows(state).first().map(|row| row.id.clone())
                } else {
                    state.todo_view.list.before_search.clone()
                };
            }
        }
    }

    fn handle_todo_key(
        &mut self,
        state: &mut crate::tui::state::AppState,
        rows: &[crate::tui::modal::conversation_tree::todo::TodoRow],
        index: usize,
        input_event: &InputEvent,
    ) -> EventPropagation {
        use crate::tui::modal::conversation_tree::layout::Fold;
        use crate::tui::modal::conversation_tree::state::TodoPending;
        let current = rows.get(index);
        match input_event {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('/'),
            }) => {
                state.todo_view.list.search_active = true;
                state.todo_view.list.before_search = current.map(|row| row.id.clone());
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Home),
            }) => Self::select_todo(state, rows, 0),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::End),
            }) => Self::select_todo(state, rows, rows.len().saturating_sub(1)),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Right),
            }) => {
                if let Some(row) = current.filter(|row| row.fold == Fold::Collapsed) {
                    state.todo_view.collapsed.remove(&row.id);
                }
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Left),
            }) => {
                let Some(row) = current else {
                    return EventPropagation::ConsumedRender;
                };
                if row.fold == Fold::Expanded {
                    state.todo_view.collapsed.insert(row.id.clone());
                } else {
                    let parent = state
                        .todos
                        .read()
                        .item(&row.id)
                        .and_then(|item| item.parent.clone());
                    if let Some(position) =
                        parent.and_then(|parent| rows.iter().position(|shown| shown.id == parent))
                    {
                        Self::select_todo(state, rows, position);
                    }
                }
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }) => {
                if let Some(row) = current {
                    Self::open_todo(state, row.id.clone());
                }
            }
            event if crate::tui::focus::is_shift_enter(event) => {
                if let Some(row) = current {
                    crate::tui::focus::open_before(state, |state| {
                        Self::open_todo(state, row.id.clone());
                    });
                }
            }
            // Sub-items are written from the parent's own window, where the parent is the item
            // shown rather than whichever row the cursor happens to be on.
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('n'),
            }) => Self::new_todo(state),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('N'),
            }) => crate::tui::focus::open_before(state, Self::new_todo),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('i'),
            }) => {
                if let Some(row) = current {
                    crate::tui::modal::conversation_tree::close(state);
                    crate::tui::panes::discussion::window::open_investigation(state, &row.id);
                }
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character(key @ ('s' | 'p')),
            }) => {
                let pending = current.and_then(|row| {
                    TodoPending::for_item(state.todos.read().item(&row.id)?, *key == 's')
                });
                if pending.is_some() {
                    state.todo_view.pending = pending;
                }
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::ScrollUp,
                ..
            }) => {
                let scroll = state.todo_view.list.scroll.offset;
                state
                    .todo_view
                    .list
                    .scroll
                    .scroll_to(scroll.saturating_sub(crate::tui::pane_manager::WHEEL_STEP));
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::ScrollDown,
                ..
            }) => {
                let scroll = state.todo_view.list.scroll.offset;
                state
                    .todo_view
                    .list
                    .scroll
                    .scroll_to(scroll + crate::tui::pane_manager::WHEEL_STEP);
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(key @ (SpecialKey::Up | SpecialKey::Down)),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => {
                let scroll = state.todo_view.list.scroll.offset;
                let target = match key {
                    SpecialKey::Up => scroll.saturating_sub(1),
                    _ => scroll + 1,
                };
                state.todo_view.list.scroll.scroll_to(target);
            }
            _ => return EventPropagation::Propagate,
        }
        EventPropagation::ConsumedRender
    }

    fn handle_todo_click(
        &mut self,
        state: &mut crate::tui::state::AppState,
        pos: VPPos,
        rows: &[crate::tui::modal::conversation_tree::todo::TodoRow],
    ) -> EventPropagation {
        let line = pos
            .row_index
            .as_usize()
            .checked_sub(self.content_origin_row);
        let column = pos
            .col_index
            .as_usize()
            .checked_sub(self.content_origin_col);
        let row = column
            .filter(|column| *column < self.content_width)
            .and(line)
            .and_then(|line| self.line_rows.get(line))
            .copied();
        let Some(row) = row.and_then(|row| rows.get(row).map(|shown| (row, shown))) else {
            return EventPropagation::ConsumedRender;
        };
        let (position, shown) = row;
        Self::select_todo(state, rows, position);
        if self.last_click.press(position, Instant::now()) == 2 {
            self.last_click.clear();
            Self::open_todo(state, shown.id.clone());
        }
        EventPropagation::ConsumedRender
    }

    fn new_todo(state: &mut crate::tui::state::AppState) {
        crate::tui::modal::conversation_tree::close(state);
        crate::tui::panes::todo::TodoComponent::open_draft(state, None);
    }

    fn open_todo(state: &mut crate::tui::state::AppState, id: crate::todo::TodoId) {
        crate::tui::modal::conversation_tree::close(state);
        crate::tui::panes::todo::TodoComponent::open(state, id);
    }

    /// The keys of a status or priority change under way: the choice, then its reason.
    fn handle_pending(state: &mut crate::tui::state::AppState, input_event: &InputEvent) {
        use crate::tui::modal::conversation_tree::state::TodoChange;
        use crate::tui::modal::conversation_tree::state::TodoPending;
        let Some(pending) = state.todo_view.pending.take() else {
            return;
        };
        if *input_event == plain(SpecialKey::Esc) {
            return;
        }
        let key = match input_event {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(key),
            }) => Some(*key),
            _ => None,
        };
        state.todo_view.pending = match pending {
            TodoPending::Status(cursor) => {
                let last = crate::todo::Status::ALL.len() - 1;
                match key {
                    Some(SpecialKey::Enter) => Some(TodoPending::Reason {
                        change: TodoChange::Status(crate::todo::Status::ALL[cursor]),
                        input: crate::tui::widgets::input_line::InputLine::new(),
                    }),
                    _ => Some(TodoPending::Status(moved(cursor, last, key))),
                }
            }
            TodoPending::Priority(cursor) => {
                let last = crate::todo::Priority::ALL.len() - 1;
                match key {
                    Some(SpecialKey::Enter) => Some(TodoPending::Reason {
                        change: TodoChange::Priority(crate::todo::Priority::ALL[cursor]),
                        input: crate::tui::widgets::input_line::InputLine::new(),
                    }),
                    _ => Some(TodoPending::Priority(moved(cursor, last, key))),
                }
            }
            TodoPending::Reason { change, mut input } => {
                if key == Some(SpecialKey::Enter) {
                    Self::apply_change(state, change, input.text());
                    return;
                }
                input.handle_key(input_event);
                Some(TodoPending::Reason { change, input })
            }
        };
    }

    /// Records the user's change of the selected item; a refusal is reported in the status
    /// bar.
    fn apply_change(
        state: &mut crate::tui::state::AppState,
        change: crate::tui::modal::conversation_tree::state::TodoChange,
        reason: &str,
    ) {
        use crate::tui::modal::conversation_tree::state::TodoChange;
        let Some(id) = state.todo_view.list.selected.clone() else {
            return;
        };
        let reason = Some(reason.trim()).filter(|reason| !reason.is_empty());
        let origin = crate::todo::Origin::user();
        let now = crate::util::time::now_secs();
        let mut store = state.todos.write();
        let changes = match change {
            TodoChange::Status(status) => crate::todo::Changes {
                status: Some(status),
                status_reason: reason,
                ..crate::todo::Changes::default()
            },
            TodoChange::Priority(priority) => crate::todo::Changes {
                priority: Some(priority),
                priority_reason: reason,
                ..crate::todo::Changes::default()
            },
        };
        let result = store.apply(&id, &changes, &origin, now);
        drop(store);
        if let Err(e) = result {
            tracing::warn!("failed to change a todo item: {e}");
            state.notice = Some(e.to_string());
        }
    }
}

fn moved(cursor: usize, last: usize, key: Option<SpecialKey>) -> usize {
    match key {
        Some(SpecialKey::Up) => cursor.saturating_sub(1),
        Some(SpecialKey::Down) => (cursor + 1).min(last),
        Some(SpecialKey::Home) => 0,
        Some(SpecialKey::End) => last,
        _ => cursor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::Priority;
    use crate::todo::Status;
    use crate::tui::modal::conversation_tree::ConversationTreeComponent;
    use crate::tui::modal::conversation_tree::test_support::todos_with;
    use crate::tui::state::AppState;

    fn panel(
        items: &[(&str, Option<usize>, Status, Priority)],
    ) -> (
        tempfile::TempDir,
        AppState,
        ConversationTreeComponent,
        Vec<crate::todo::TodoId>,
    ) {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (tmp, store, ids) = todos_with(items);
        let mut state = AppState::blank_for_test();
        *state.todos.write() = store;
        state.tree_mode = TreeMode::Todo;
        state.todo_view.list.scroll.page_size = 10;
        (tmp, state, ConversationTreeComponent::new(), ids)
    }

    fn send(
        state: &mut AppState,
        component: &mut ConversationTreeComponent,
        event: InputEvent,
    ) -> EventPropagation {
        component.handle_todo(state, event)
    }

    fn special(key: SpecialKey) -> InputEvent {
        plain(key)
    }

    /// Opens the panel on the list these tests work in.
    fn open_panel(state: &mut AppState) {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        crate::tui::modal::conversation_tree::open(state, TreeMode::Todo);
    }

    fn character(key: char) -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::Character(key),
        })
    }

    fn log_texts(state: &AppState, id: &crate::todo::TodoId) -> Vec<String> {
        state
            .todos
            .read()
            .log(id)
            .into_iter()
            .map(|entry| entry.text)
            .collect()
    }

    #[test]
    fn the_arrows_move_the_selection_and_it_starts_on_the_first_row() {
        let (_tmp, mut state, mut component, ids) = panel(&[
            ("first", None, Status::InProgress, Priority::P2),
            ("second", None, Status::Todo, Priority::P2),
        ]);
        send(&mut state, &mut component, special(SpecialKey::Down));
        assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[1]));
        send(&mut state, &mut component, special(SpecialKey::Down));
        assert_eq!(
            state.todo_view.list.selected.as_ref(),
            Some(&ids[1]),
            "stops at the end"
        );
        send(&mut state, &mut component, special(SpecialKey::Home));
        assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[0]));
    }

    #[test]
    fn s_picks_a_status_then_a_reason_and_records_the_change_by_the_user() {
        use crate::todo::Actor;
        use crate::tui::modal::conversation_tree::state::TodoPending;
        let (_tmp, mut state, mut component, ids) =
            panel(&[("item", None, Status::Todo, Priority::P2)]);
        state.todo_view.list.selected = Some(ids[0].clone());
        send(&mut state, &mut component, character('s'));
        assert!(matches!(
            state.todo_view.pending,
            Some(TodoPending::Status(1))
        ));
        send(&mut state, &mut component, special(SpecialKey::Down));
        send(&mut state, &mut component, special(SpecialKey::Down));
        send(&mut state, &mut component, special(SpecialKey::Enter));
        for key in "tried it".chars() {
            send(&mut state, &mut component, character(key));
        }
        send(&mut state, &mut component, special(SpecialKey::Enter));
        assert!(state.todo_view.pending.is_none());
        let store = state.todos.read();
        let item = store.item(&ids[0]).unwrap();
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.status_set_by, Actor::User);
        drop(store);
        let texts = log_texts(&state, &ids[0]);
        assert!(
            texts.iter().any(|text| text.contains("tried it")),
            "{texts:?}"
        );
    }

    #[test]
    fn p_changes_the_priority_without_a_reason_and_esc_cancels() {
        use crate::todo::Actor;
        let (_tmp, mut state, mut component, ids) =
            panel(&[("item", None, Status::Todo, Priority::P2)]);
        send(&mut state, &mut component, character('p'));
        send(&mut state, &mut component, special(SpecialKey::Esc));
        assert!(state.todo_view.pending.is_none());
        assert_eq!(
            state.todos.read().item(&ids[0]).unwrap().priority,
            Priority::P2
        );

        send(&mut state, &mut component, character('p'));
        send(&mut state, &mut component, special(SpecialKey::Up));
        send(&mut state, &mut component, special(SpecialKey::Up));
        send(&mut state, &mut component, special(SpecialKey::Enter));
        send(&mut state, &mut component, special(SpecialKey::Enter));
        let store = state.todos.read();
        let item = store.item(&ids[0]).unwrap();
        assert_eq!(item.priority, Priority::P0);
        assert_eq!(item.priority_set_by, Actor::User);
    }

    #[test]
    fn n_and_capital_n_open_a_top_level_draft_after_and_before_the_focused_window() {
        use crate::tui::pane_manager::Window;
        let (_tmp, mut state, mut component, _ids) =
            panel(&[("item", None, Status::Todo, Priority::P2)]);
        open_panel(&mut state);
        send(&mut state, &mut component, character('n'));
        assert_eq!(state.modal, None);
        let Some(Window::Todo(after)) = state.pane_manager.focused_window() else {
            panic!("a draft window is focused");
        };
        assert_eq!(state.todo_drafts[&after].parent, None);

        open_panel(&mut state);
        send(&mut state, &mut component, character('N'));
        let Some(Window::Todo(before)) = state.pane_manager.focused_window() else {
            panic!("a draft window is focused");
        };
        assert_eq!(
            state.todo_drafts[&before].parent, None,
            "the selected row is not taken as a parent"
        );
        let stack = &state.pane_manager.window_stack;
        let at = |id| stack.iter().position(|w| *w == Window::Todo(id));
        assert!(
            at(before) < at(after),
            "N opens before the focused window: {stack:?}"
        );
    }

    #[test]
    fn i_opens_an_investigation_of_the_selected_item() {
        let (_tmp, mut state, mut component, ids) =
            panel(&[("item", None, Status::Todo, Priority::P2)]);
        open_panel(&mut state);
        send(&mut state, &mut component, character('i'));
        assert_eq!(state.modal, None);
        assert!(
            state
                .discussions
                .values()
                .any(|d| d.investigates.as_ref() == Some(&ids[0]) && d.node.is_none())
        );
    }

    #[test]
    fn left_and_right_fold_an_item_and_left_climbs_to_the_parent() {
        let (_tmp, mut state, mut component, ids) = panel(&[
            ("parent", None, Status::Todo, Priority::P2),
            ("child", Some(0), Status::Todo, Priority::P2),
        ]);
        send(&mut state, &mut component, special(SpecialKey::Left));
        assert!(state.todo_view.collapsed.contains(&ids[0]));
        assert_eq!(ConversationTreeComponent::todo_rows(&state).len(), 1);
        send(&mut state, &mut component, special(SpecialKey::Right));
        assert!(state.todo_view.collapsed.is_empty());
        send(&mut state, &mut component, special(SpecialKey::Down));
        send(&mut state, &mut component, special(SpecialKey::Left));
        assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[0]));
    }

    #[test]
    fn the_search_filters_and_esc_keeps_the_selected_match() {
        let (_tmp, mut state, mut component, ids) = panel(&[
            ("alpha", None, Status::Todo, Priority::P2),
            ("beta", None, Status::Todo, Priority::P2),
        ]);
        send(&mut state, &mut component, character('/'));
        assert!(state.todo_view.list.search_active);
        for key in "beta".chars() {
            send(&mut state, &mut component, character(key));
        }
        assert_eq!(ConversationTreeComponent::todo_rows(&state).len(), 1);
        assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[1]));
        send(&mut state, &mut component, special(SpecialKey::Enter));
        assert!(!state.todo_view.list.search_active && state.todo_view.list.filtering());
        send(&mut state, &mut component, special(SpecialKey::Esc));
        assert!(!state.todo_view.list.filtering());
        assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[1]));
        assert_eq!(ConversationTreeComponent::todo_rows(&state).len(), 2);
    }

    #[test]
    fn a_paste_in_the_search_filters_the_items() {
        let (_tmp, mut state, mut component, ids) = panel(&[
            ("alpha", None, Status::Todo, Priority::P2),
            ("beta", None, Status::Todo, Priority::P2),
        ]);
        send(&mut state, &mut component, character('/'));
        send(
            &mut state,
            &mut component,
            InputEvent::BracketedPaste("beta".to_string()),
        );
        assert_eq!(state.todo_view.list.query.text(), "beta");
        assert_eq!(ConversationTreeComponent::todo_rows(&state).len(), 1);
        assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[1]));
    }

    #[test]
    fn a_second_d_deletes_the_item_with_its_subitems_and_closes_their_windows() {
        let (_tmp, mut state, mut component, ids) = panel(&[
            ("first", None, Status::Todo, Priority::P2),
            ("parent", None, Status::Todo, Priority::P3),
            ("child", Some(1), Status::Todo, Priority::P3),
            ("last", None, Status::Todo, Priority::P4),
        ]);
        crate::tui::panes::todo::TodoComponent::open(&mut state, ids[2].clone());
        assert_eq!(state.todo_windows.len(), 1);
        send(&mut state, &mut component, special(SpecialKey::Down));
        state.todo_view.collapsed.insert(ids[1].clone());
        send(&mut state, &mut component, character('d'));
        assert_eq!(state.todo_view.armed_delete.as_ref(), Some(&ids[1]));
        send(&mut state, &mut component, character('d'));
        assert!(state.todo_view.armed_delete.is_none());
        let store = state.todos.read();
        assert!(store.item(&ids[1]).is_none() && store.item(&ids[2]).is_none());
        assert!(store.item(&ids[0]).is_some() && store.item(&ids[3]).is_some());
        drop(store);
        assert!(state.todo_windows.is_empty(), "the child's window closed");
        assert!(state.todo_view.collapsed.is_empty());
        assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[3]));
    }

    #[test]
    fn any_other_key_disarms_the_delete_and_reopening_does_too() {
        let (_tmp, mut state, mut component, ids) = panel(&[
            ("parent", None, Status::Todo, Priority::P2),
            ("child", Some(0), Status::Todo, Priority::P2),
        ]);
        send(&mut state, &mut component, character('d'));
        send(&mut state, &mut component, special(SpecialKey::Down));
        assert!(state.todo_view.armed_delete.is_none());
        send(&mut state, &mut component, character('d'));
        send(&mut state, &mut component, character('d'));
        assert!(state.todos.read().item(&ids[1]).is_none());
        assert!(state.todos.read().item(&ids[0]).is_some());

        let (_tmp, mut state, mut component, _ids) =
            panel(&[("item", None, Status::Todo, Priority::P2)]);
        send(&mut state, &mut component, character('d'));
        open_panel(&mut state);
        assert!(state.todo_view.armed_delete.is_none(), "reopening disarms");
        send(&mut state, &mut component, character('d'));
        send(&mut state, &mut component, character('x'));
        send(&mut state, &mut component, character('d'));
        assert!(
            state.todo_view.armed_delete.is_some(),
            "one d after a key only arms"
        );
    }

    #[test]
    fn enter_closes_the_panel_and_opens_the_item_window() {
        use crate::tui::pane_manager::Window;
        let (_tmp, mut state, mut component, ids) =
            panel(&[("item", None, Status::Todo, Priority::P2)]);
        open_panel(&mut state);
        send(&mut state, &mut component, special(SpecialKey::Enter));
        assert_eq!(state.modal, None);
        let window = state
            .todo_windows
            .iter()
            .find(|(_, shown)| shown.todo == ids[0])
            .map(|(id, _)| *id)
            .unwrap();
        assert_eq!(
            state.pane_manager.focused_window(),
            Some(Window::Todo(window))
        );
    }

    #[test]
    fn opening_from_a_todo_window_selects_and_centres_its_item() {
        let mut items = vec![("item", None, Status::Todo, Priority::P2); 40];
        items[21].1 = Some(20);
        let (_tmp, mut state, mut component, ids) = panel(&items);
        crate::tui::panes::todo::TodoComponent::open(&mut state, ids[21].clone());
        state.todo_view.collapsed.insert(ids[20].clone());
        state.todo_view.list.query.set_text("zzz");

        let open_and_paint = |state: &mut AppState, component: &mut ConversationTreeComponent| {
            open_panel(state);
            crate::tui::modal::conversation_tree::render(
                state,
                component,
                vp_width(40) + vp_height(12),
            );
        };
        open_and_paint(&mut state, &mut component);
        assert!(!state.todo_view.list.filtering());
        assert!(!state.todo_view.collapsed.contains(&ids[20]));
        assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[21]));
        assert!(!state.todo_view.list.center_selection);
        let row = ConversationTreeComponent::todo_rows(&state)
            .iter()
            .position(|row| row.id == ids[21])
            .unwrap();
        let centred = state.todo_view.list.scroll.offset;
        assert_eq!(centred + state.todo_view.list.scroll.page_size / 2, row);

        crate::tui::modal::conversation_tree::close(&mut state);
        state.todo_view.list.scroll.offset = 0;
        open_and_paint(&mut state, &mut component);
        assert_eq!(
            state.todo_view.list.scroll.offset, centred,
            "an item already selected is centred again"
        );
    }

    #[test]
    fn opening_without_an_item_in_focus_leaves_the_selection_alone() {
        let (_tmp, mut state, _component, ids) = panel(&[
            ("first", None, Status::Todo, Priority::P2),
            ("second", None, Status::Todo, Priority::P2),
        ]);
        state.todo_view.list.selected = Some(ids[1].clone());
        state.todo_view.list.query.set_text("second");
        let assert_untouched = |state: &AppState| {
            assert_eq!(state.todo_view.list.selected.as_ref(), Some(&ids[1]));
            assert!(state.todo_view.list.filtering());
            assert!(!state.todo_view.list.center_selection);
        };
        open_panel(&mut state);
        assert_untouched(&state);
        crate::tui::modal::conversation_tree::close(&mut state);

        crate::tui::panes::todo::TodoComponent::open_draft(&mut state, Some(ids[0].clone()));
        open_panel(&mut state);
        assert_untouched(&state);
    }
}
