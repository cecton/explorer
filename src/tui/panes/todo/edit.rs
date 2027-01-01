//! Changing a todo item from its window: the input line replaces the block under the cursor
//! where it was drawn, and a draft window writes a new item before it exists.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

impl crate::tui::panes::todo::TodoComponent {
    pub(crate) fn begin_edit(
        state: &mut crate::tui::state::AppState,
        id: usize,
        target: crate::tui::panes::todo::state::TodoEditTarget,
    ) {
        use crate::tui::panes::todo::document::Block;
        use crate::tui::panes::todo::state::TodoEditTarget;
        let Some(todo) = state.todo_windows.get(&id).map(|shown| shown.todo.clone()) else {
            return;
        };
        let Some(text) = Self::stored_text(state, &todo, target) else {
            return;
        };
        // What is selected names text that the edit is about to replace.
        state.text_selection = None;
        let Some(shown) = state.todo_windows.get_mut(&id) else {
            return;
        };
        let previous = shown.cursor.clone();
        shown.cursor = match target {
            TodoEditTarget::Title => Block::Title,
            TodoEditTarget::Body => Block::Body,
            TodoEditTarget::Comment(seq) => Block::Log(seq),
            TodoEditTarget::NewComment => Block::NewComment,
        };
        shown.edit = Some(crate::tui::panes::todo::state::TodoEdit {
            target,
            input: crate::tui::widgets::input_line::InputLine::with_text(text.clone()),
            original: text,
            warned: false,
            error: None,
            previous,
        });
    }

    /// The text `target` holds in the store now; `None` when the item is gone.
    fn stored_text(
        state: &crate::tui::state::AppState,
        todo: &crate::todo::TodoId,
        target: crate::tui::panes::todo::state::TodoEditTarget,
    ) -> Option<String> {
        use crate::tui::panes::todo::state::TodoEditTarget;
        let store = state.todos.read();
        let item = store.item(todo)?;
        Some(match target {
            TodoEditTarget::Title => item.title.clone(),
            TodoEditTarget::Body => store.body(todo),
            TodoEditTarget::Comment(seq) => store
                .log(todo)
                .into_iter()
                .find(|entry| entry.seq == seq)
                .map(|entry| entry.text)
                .unwrap_or_default(),
            TodoEditTarget::NewComment => String::new(),
        })
    }

    pub(crate) fn edit_cursor_block(state: &mut crate::tui::state::AppState, id: usize) {
        use crate::tui::panes::todo::document::Block;
        use crate::tui::panes::todo::state::TodoEditTarget;
        let Some(shown) = state.todo_windows.get(&id) else {
            return;
        };
        let target = match shown.cursor {
            Block::Title => Some(TodoEditTarget::Title),
            Block::Body => Some(TodoEditTarget::Body),
            Block::Log(seq) => {
                Self::is_comment(state, &shown.todo, seq).then_some(TodoEditTarget::Comment(seq))
            }
            Block::Child(_) | Block::Node(_) | Block::NewComment => None,
        };
        if let Some(target) = target {
            Self::begin_edit(state, id, target);
        }
    }

    fn is_comment(
        state: &crate::tui::state::AppState,
        todo: &crate::todo::TodoId,
        seq: u32,
    ) -> bool {
        use crate::todo::log::EntryKind;
        state
            .todos
            .read()
            .log(todo)
            .iter()
            .any(|entry| entry.seq == seq && entry.kind == EntryKind::Comment)
    }

    /// Takes the event of an edit under way. Returns false for the events that are not the
    /// edit's, such as the wheel, which scrolls the document as usual.
    pub(crate) fn edit_event(
        state: &mut crate::tui::state::AppState,
        id: usize,
        input_event: &InputEvent,
    ) -> bool {
        let Some(edit) = state
            .todo_windows
            .get_mut(&id)
            .and_then(|shown| shown.edit.as_mut())
        else {
            return false;
        };
        match input_event {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) => Self::cancel_edit(state, id),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }) => Self::submit_edit(state, id),
            InputEvent::Keyboard(_) | InputEvent::BracketedPaste(_) => {
                edit.error = None;
                edit.warned = false;
                edit.input.handle_key(input_event);
            }
            InputEvent::Mouse(mouse) => return edit.input.handle_mouse(mouse),
            _ => return false,
        }
        true
    }

    fn cancel_edit(state: &mut crate::tui::state::AppState, id: usize) {
        if let Some(shown) = state.todo_windows.get_mut(&id)
            && let Some(edit) = shown.edit.take()
        {
            shown.cursor = edit.previous;
        }
    }

    fn submit_edit(state: &mut crate::tui::state::AppState, id: usize) {
        use crate::tui::panes::todo::document::Block;
        use crate::tui::panes::todo::state::TodoEditTarget;
        use crate::tui::selection::TodoPart;
        let Some((todo, target, text, original, warned)) =
            state.todo_windows.get(&id).and_then(|shown| {
                let edit = shown.edit.as_ref()?;
                Some((
                    shown.todo.clone(),
                    edit.target,
                    edit.input.text().to_string(),
                    edit.original.clone(),
                    edit.warned,
                ))
            })
        else {
            return;
        };
        if !warned
            && target != TodoEditTarget::NewComment
            && Self::stored_text(state, &todo, target).is_some_and(|stored| stored != original)
        {
            if let Some(edit) = state
                .todo_windows
                .get_mut(&id)
                .and_then(|shown| shown.edit.as_mut())
            {
                edit.warned = true;
                edit.error = Some("changed since you started; Enter again to overwrite".into());
            }
            return;
        }
        let origin = crate::todo::Origin::user();
        let now = crate::util::time::now_secs();
        let outcome = {
            let mut store = state.todos.write();
            match target {
                TodoEditTarget::Title => store.set_title(&todo, &text, &origin, now).map(|()| None),
                TodoEditTarget::Body => store.set_body(&todo, &text, &origin, now).map(|()| None),
                TodoEditTarget::Comment(seq) => store
                    .edit_comment(&todo, seq, &text, &origin, now)
                    .map(|()| None),
                TodoEditTarget::NewComment => {
                    store.add_comment(&todo, &text, &origin, now).map(Some)
                }
            }
        };
        let Some(shown) = state.todo_windows.get_mut(&id) else {
            return;
        };
        let added = match outcome {
            Ok(added) => added,
            Err(e) => {
                if let Some(edit) = shown.edit.as_mut() {
                    edit.error = Some(e.to_string());
                }
                return;
            }
        };
        let edit = shown.edit.take();
        shown.cursor = match (added, &edit) {
            (Some(seq), _) => Block::Log(seq),
            (None, Some(edit)) => edit.previous.clone(),
            (None, None) => shown.cursor.clone(),
        };
        // Highlights are byte ranges into the text that was just replaced.
        let part = match target {
            TodoEditTarget::Title => Some(TodoPart::Title),
            TodoEditTarget::Body => Some(TodoPart::Body),
            TodoEditTarget::Comment(seq) => Some(TodoPart::Log(seq)),
            TodoEditTarget::NewComment => None,
        };
        if let Some(part) = part {
            Self::drop_highlights(state, &todo, part);
        }
    }

    pub(crate) fn drop_highlights(
        state: &mut crate::tui::state::AppState,
        todo: &crate::todo::TodoId,
        part: crate::tui::selection::TodoPart,
    ) {
        let Some(highlights) = state.todo_highlights.get_mut(todo) else {
            return;
        };
        highlights.clear(part);
        if highlights.is_empty() {
            state.todo_highlights.remove(todo);
        }
        state.mark_session_dirty();
    }

    /// `d`: the first press arms the deletion of the comment under the cursor, a second one
    /// on the same comment deletes it. Events cannot be deleted.
    pub(crate) fn delete_cursor_comment(
        state: &mut crate::tui::state::AppState,
        id: usize,
        armed: Option<u32>,
    ) {
        use crate::tui::panes::todo::document::Block;
        use crate::tui::selection::TodoPart;
        let Some(shown) = state.todo_windows.get(&id) else {
            return;
        };
        let Block::Log(seq) = shown.cursor else {
            return;
        };
        let todo = shown.todo.clone();
        if !Self::is_comment(state, &todo, seq) {
            return;
        }
        if armed != Some(seq) {
            if let Some(shown) = state.todo_windows.get_mut(&id) {
                shown.armed_delete = Some(seq);
            }
            return;
        }
        let before = shown.layout.as_ref().and_then(|layout| {
            let at = layout
                .blocks
                .iter()
                .position(|placed| placed.block == Block::Log(seq))?;
            layout
                .blocks
                .get(at.checked_sub(1)?)
                .map(|placed| placed.block.clone())
        });
        let deleted = state.todos.write().delete_comment(
            &todo,
            seq,
            &crate::todo::Origin::user(),
            crate::util::time::now_secs(),
        );
        match deleted {
            Ok(()) => {
                if let Some(shown) = state.todo_windows.get_mut(&id) {
                    shown.cursor = before.unwrap_or(Block::Title);
                }
                Self::drop_highlights(state, &todo, TodoPart::Log(seq));
            }
            Err(e) => tracing::warn!("failed to delete comment {seq} of {todo}: {e}"),
        }
    }

    pub(crate) fn open_draft(
        state: &mut crate::tui::state::AppState,
        parent: Option<crate::todo::TodoId>,
    ) -> usize {
        use crate::tui::pane_manager::Window;
        let id = state.next_id();
        state.todo_drafts.insert(
            id,
            crate::tui::panes::todo::state::TodoDraft {
                parent,
                input: crate::tui::widgets::input_line::InputLine::new(),
                error: None,
            },
        );
        crate::tui::focus::focus_window(state, Window::Todo(id));
        id
    }

    pub(crate) fn draft_event(
        state: &mut crate::tui::state::AppState,
        main_tx: &crate::signal::MainTx,
        id: usize,
        input_event: &InputEvent,
    ) -> bool {
        use crate::tui::pane_manager::Window;
        let Some(draft) = state.todo_drafts.get_mut(&id) else {
            return false;
        };
        match input_event {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) => crate::tui::focus::close_window(state, Window::Todo(id)),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }) => Self::submit_draft(state, main_tx, id),
            InputEvent::Keyboard(_) | InputEvent::BracketedPaste(_) => {
                draft.error = None;
                draft.input.handle_key(input_event);
            }
            InputEvent::Mouse(mouse) => {
                draft.input.handle_mouse(mouse);
            }
            _ => {}
        }
        true
    }

    fn submit_draft(
        state: &mut crate::tui::state::AppState,
        main_tx: &crate::signal::MainTx,
        id: usize,
    ) {
        use crate::todo::Priority;
        use crate::tui::pane_manager::Window;
        let Some(draft) = state.todo_drafts.get(&id) else {
            return;
        };
        let body = draft.input.text().trim_end().to_string();
        if body.trim().is_empty() {
            return;
        }
        let parent = draft.parent.clone();
        let title = crate::agent::turn::title::fallback_todo_title(&body);
        let created = state.todos.write().create(
            crate::util::time::now_secs(),
            &crate::todo::NewItem {
                parent: parent.as_ref(),
                title: &title,
                summary: "",
                body: &body,
                priority: Priority::P2,
                priority_reason: None,
            },
            &crate::todo::Origin::user(),
        );
        let todo = match created {
            Ok(todo) => todo,
            Err(e) => {
                if let Some(draft) = state.todo_drafts.get_mut(&id) {
                    draft.error = Some(e.to_string());
                }
                return;
            }
        };
        crate::tui::focus::close_window(state, Window::Todo(id));
        Self::open(state, todo.clone());
        Self::request_summary(state, main_tx, &todo, Some(title));
    }
}
