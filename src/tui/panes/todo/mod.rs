#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) mod document;
pub(crate) mod edit;
pub(crate) mod selection;
pub(crate) mod state;
pub(crate) mod summary;

/// Columns the block cursor's marker takes left of the document: inside the left padding
/// when it is that wide, so the text keeps the same space at both sides.
const GUTTER: usize = 2;
const CURSOR_BAR: &str = "│";

pub struct TodoComponent {
    id: FlexBoxId,
    /// Screen row and column of the text area at last render, and its size, used for mouse
    /// event handling.
    doc_origin: (usize, usize),
    doc_rows: usize,
    doc_width: usize,
    drag: Option<crate::tui::panes::todo::selection::Drag>,
}

impl TodoComponent {
    pub fn new(id: FlexBoxId) -> Self {
        Self {
            id,
            doc_origin: (0, 0),
            doc_rows: 0,
            doc_width: 0,
            drag: None,
        }
    }

    /// The todo window this pane slot shows, read from the window stack.
    fn window_id(&self, state: &crate::tui::state::AppState) -> Option<usize> {
        use crate::tui::pane_manager::Window;
        let slot = crate::tui::pane_component::pane_slot(self.id)?;
        match state.pane_manager.slot_window(slot)? {
            Window::Todo(id) => Some(id),
            _ => None,
        }
    }

    /// Drops the drag in progress, if any, and its selection.
    pub(crate) fn cancel_drag(&mut self, state: &mut crate::tui::state::AppState) {
        if let Some(drag) = self.drag.take() {
            drag.kind.cancel(state);
        }
    }

    /// A hover is no action of the user's, so it alone keeps a pending `d d` armed.
    pub(crate) fn take_armed_delete(
        state: &mut crate::tui::state::AppState,
        id: usize,
        input_event: &InputEvent,
    ) -> Option<u32> {
        match (input_event, state.todo_windows.get_mut(&id)) {
            (
                InputEvent::Mouse(MouseInput {
                    kind: MouseInputKind::MouseMove,
                    ..
                }),
                _,
            ) => None,
            (InputEvent::Keyboard(_) | InputEvent::Mouse(_), Some(shown)) => {
                shown.armed_delete.take()
            }
            _ => None,
        }
    }

    fn copy_field(
        &self,
        state: &mut crate::tui::state::AppState,
        id: usize,
        mouse: &MouseInput,
        main_tx: crate::signal::MainTx,
    ) -> bool {
        let col = mouse
            .pos
            .col_index
            .as_usize()
            .saturating_sub(self.doc_origin.1);
        let row = self.doc_row(state, id, mouse.pos);
        let Some(shown) = state.todo_windows.get_mut(&id) else {
            return false;
        };
        let Some(layout) = shown.layout.as_ref() else {
            return false;
        };
        let Some(index) = layout.field_at(row, col) else {
            return false;
        };
        crate::util::clipboard::copy(layout.fields[index].value.clone());
        shown.copied = Some((index, std::time::Instant::now()));
        crate::tui::panes::git_log::header::spawn_flash_end(main_tx);
        true
    }

    fn in_doc(&self, pos: VPPos) -> bool {
        let (origin_row, origin_col) = self.doc_origin;
        let row = pos.row_index.as_usize();
        let col = pos.col_index.as_usize();
        (origin_row..origin_row + self.doc_rows).contains(&row)
            && (origin_col..origin_col + self.doc_width).contains(&col)
    }

    /// The document row under a screen position, clamped to the text area.
    fn doc_row(&self, state: &crate::tui::state::AppState, id: usize, pos: VPPos) -> usize {
        use crate::tui::pane_manager::Window;
        let row = pos
            .row_index
            .as_usize()
            .saturating_sub(self.doc_origin.0)
            .min(self.doc_rows.saturating_sub(1));
        state.pane_manager.scroll(&Window::Todo(id)).offset + row
    }

    /// The text and source offset under a screen position, clamped to the text area.
    fn locate(
        &self,
        state: &crate::tui::state::AppState,
        id: usize,
        pos: VPPos,
    ) -> Option<(crate::tui::selection::TodoPart, usize)> {
        let layout = state.todo_windows.get(&id)?.layout.as_ref()?;
        let col = pos.col_index.as_usize().saturating_sub(self.doc_origin.1);
        layout.locate(self.doc_row(state, id, pos), col)
    }

    fn block_under(
        &self,
        state: &crate::tui::state::AppState,
        id: usize,
        pos: VPPos,
    ) -> Option<document::Block> {
        state
            .todo_windows
            .get(&id)?
            .layout
            .as_ref()?
            .block_at(self.doc_row(state, id, pos))
    }

    /// `i`, `s` and `p` on the window's item: the keys the list has too.
    fn item_shortcut(state: &mut crate::tui::state::AppState, id: usize, key: char) {
        let Some(todo) = state.todo_windows.get(&id).map(|shown| shown.todo.clone()) else {
            return;
        };
        match key {
            'i' => crate::tui::panes::discussion::window::open_investigation(state, &todo),
            's' => Self::open_picker(state, &todo, true),
            _ => Self::open_picker(state, &todo, false),
        }
    }

    /// Opens the panel on the todo list, which selects the focused window's item, with the
    /// status or priority picker already open, so the window reuses the list's picker and
    /// reason line.
    fn open_picker(
        state: &mut crate::tui::state::AppState,
        todo: &crate::todo::TodoId,
        status: bool,
    ) {
        use crate::tui::modal::conversation_tree::state::TodoPending;
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let pending = state
            .todos
            .read()
            .item(todo)
            .and_then(|item| TodoPending::for_item(item, status));
        let Some(pending) = pending else {
            return;
        };
        crate::tui::modal::conversation_tree::open(state, TreeMode::Todo);
        state.todo_view.pending = Some(pending);
    }

    /// Focuses the window showing `todo`, or opens one on it.
    pub(crate) fn open(
        state: &mut crate::tui::state::AppState,
        todo: crate::todo::TodoId,
    ) -> usize {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::todo::state::TodoWindowState;
        let existing = state
            .todo_windows
            .iter()
            .find(|(_, shown)| shown.todo == todo)
            .map(|(id, _)| *id);
        let id = existing.unwrap_or_else(|| {
            let id = state.next_id();
            state.todo_windows.insert(id, TodoWindowState::new(todo));
            id
        });
        crate::tui::focus::focus_window(state, Window::Todo(id));
        id
    }

    /// Closes the windows of items the list does not hold: ones restored from a session
    /// after the item's directory went away, and ones whose item was just deleted. A list
    /// that lacks one will not gain it back.
    pub(crate) fn todos_changed(state: &mut crate::tui::state::AppState) {
        use crate::tui::pane_manager::Window;
        let missing: Vec<usize> = {
            let store = state.todos.read();
            state
                .todo_windows
                .iter()
                .filter(|(_, shown)| store.item(&shown.todo).is_none())
                .map(|(id, _)| *id)
                .collect()
        };
        for id in missing {
            crate::tui::focus::close_window(state, Window::Todo(id));
        }
        Self::prune_highlights(state);
    }

    /// Drops the highlights of texts that changed behind them, whoever changed them: the
    /// user's own edit, an agent's `update`, or a session restored over another run.
    fn prune_highlights(state: &mut crate::tui::state::AppState) {
        use crate::tui::selection::TodoPart;
        let mut dropped = false;
        {
            let store = state.todos.read();
            for (todo, highlights) in &mut state.todo_highlights {
                let item = store.item(todo);
                let body = (!highlights.body.ranges.is_empty()).then(|| store.body(todo));
                let log = if highlights.log.is_empty() {
                    Vec::new()
                } else {
                    store.log(todo)
                };
                dropped |= highlights.prune(|part| match part {
                    TodoPart::Title => item.map(|item| item.title.clone()),
                    TodoPart::Body => item.and(body.clone()),
                    TodoPart::Log(seq) => log
                        .iter()
                        .find(|entry| entry.seq == seq)
                        .map(|entry| entry.text.clone()),
                });
            }
        }
        state
            .todo_highlights
            .retain(|_, highlights| !highlights.is_empty());
        if dropped {
            state.mark_session_dirty();
        }
    }

    pub(crate) fn title(state: &crate::tui::state::AppState, id: usize) -> String {
        if let Some(draft) = state.todo_drafts.get(&id) {
            return match &draft.parent {
                Some(parent) => {
                    let title = state
                        .todos
                        .read()
                        .item(parent)
                        .map_or_else(|| parent.to_string(), |item| item.title.clone());
                    format!("new todo under {title}")
                }
                None => "new todo".to_string(),
            };
        }
        let Some(shown) = state.todo_windows.get(&id) else {
            return "todo".to_string();
        };
        let store = state.todos.read();
        store
            .item(&shown.todo)
            .map_or_else(|| "todo (missing)".to_string(), |item| item.title.clone())
    }

    pub(crate) fn render_title_row(
        &self,
        ops: &mut RenderOpIRVec,
        pane_box: &FlexBox,
        focused: bool,
        state: &mut crate::tui::state::AppState,
    ) -> usize {
        let Some(id) = self.window_id(state) else {
            return 0;
        };
        let mut title = Self::title(state, id);
        let error = state
            .todo_drafts
            .get(&id)
            .and_then(|draft| draft.error.as_ref())
            .or_else(|| {
                let edit = state.todo_windows.get(&id)?.edit.as_ref();
                edit?.error.as_ref()
            });
        if let Some(error) = error {
            title = format!("{title} — {error}");
        }
        crate::tui::widgets::title_row::render_pane_title(
            ops,
            pane_box,
            &title,
            None,
            false,
            &state.theme,
            focused,
        );
        1
    }

    /// Lays the window's document out again when the list, the conversations, the width, the
    /// theme or the edit under way moved since the last frame.
    fn refresh_layout(state: &mut crate::tui::state::AppState, id: usize, width: usize) {
        use crate::tui::pane_manager::Window;
        let page = state
            .pane_manager
            .scroll(&Window::Todo(id))
            .page_size
            .max(1);
        let Some(mut shown) = state.todo_windows.remove(&id) else {
            return;
        };
        let editing = shown.edit.as_ref().map(|edit| document::Editing {
            target: edit.target,
            rows: edit.input.height(None, "", width as u16, page),
        });
        {
            let store = state.todos.read();
            let tree = state.conversations.read();
            let current = shown
                .layout
                .as_ref()
                .is_some_and(|layout| layout.shows(&store, &tree, width, &state.theme, editing));
            if !current {
                shown.layout =
                    document::build(&store, &tree, &shown.todo, &state.theme, width, editing);
            }
        }
        state.todo_windows.insert(id, shown);
    }

    /// Moves the block cursor by `step` blocks and scrolls it into view.
    fn move_cursor(state: &mut crate::tui::state::AppState, id: usize, step: isize) {
        use crate::tui::pane_manager::Window;
        let Some(shown) = state.todo_windows.get_mut(&id) else {
            return;
        };
        let Some(layout) = &shown.layout else {
            return;
        };
        let at = layout
            .blocks
            .iter()
            .position(|placed| placed.block == shown.cursor)
            .unwrap_or(0);
        let to = at
            .saturating_add_signed(step)
            .min(layout.blocks.len().saturating_sub(1));
        let Some(crate::tui::panes::todo::document::Placed {
            block, first, rows, ..
        }) = layout.blocks.get(to).cloned()
        else {
            return;
        };
        shown.cursor = block;
        let window = Window::Todo(id);
        let page = state.pane_manager.scroll(&window).page_size.max(1);
        let scroll = state.pane_manager.scroll(&window).offset;
        let target = crate::tui::widgets::scrollbar::into_view(scroll, first, rows, page);
        state.pane_manager.scroll_mut(&window).scroll_to(target);
    }

    /// Opens what the block cursor is on: a child's window or a linked conversation.
    fn open_block(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: usize,
    ) {
        let Some(shown) = state.todo_windows.get(&id) else {
            return;
        };
        match shown.cursor.clone() {
            document::Block::Child(child) => {
                Self::open(state, child);
            }
            document::Block::Node(node) => {
                // A conversation deleted since the item was linked shows as missing: there is
                // nothing to open.
                if state.conversations.read().node(&node).is_some() {
                    crate::tui::panes::discussion::window::open(state, main_tx, node);
                }
            }
            document::Block::Title
            | document::Block::Body
            | document::Block::Log(_)
            | document::Block::NewComment => {}
        }
    }
}

impl Component<crate::tui::state::AppState, crate::signal::AppSignal> for TodoComponent {
    fn reset(&mut self) {}

    fn get_id(&self) -> FlexBoxId {
        self.id
    }

    fn handle_event(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        input_event: InputEvent,
        _has_focus: &mut HasFocus,
    ) -> CommonResult<EventPropagation> {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::todo::state::TodoEditTarget;
        throws_with_return!({
            let main_tx = global_data.main_thread_channel_sender.clone();
            let Some(id) = self.window_id(&global_data.state) else {
                return Ok(EventPropagation::Propagate);
            };
            let window = Window::Todo(id);
            let state = &mut global_data.state;
            if self.drag.as_ref().is_some_and(|drag| drag.window_id != id) {
                self.cancel_drag(state);
            }
            if Self::draft_event(state, &main_tx, id, &input_event) {
                return Ok(EventPropagation::ConsumedRender);
            }
            let was_editing = state
                .todo_windows
                .get(&id)
                .is_some_and(|shown| shown.edit.is_some());
            if Self::edit_event(state, id, &input_event) {
                let still_editing = state
                    .todo_windows
                    .get(&id)
                    .is_some_and(|shown| shown.edit.is_some());
                if was_editing && !still_editing {
                    Self::refresh_summaries(state, &main_tx);
                }
                return Ok(EventPropagation::ConsumedRender);
            }
            let editing = state
                .todo_windows
                .get(&id)
                .is_some_and(|shown| shown.edit.is_some());
            let armed = Self::take_armed_delete(state, id, &input_event);
            match input_event {
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character('e'),
                }) => {
                    self.cancel_drag(state);
                    Self::edit_cursor_block(state, id);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character('c'),
                }) => {
                    self.cancel_drag(state);
                    Self::begin_edit(state, id, TodoEditTarget::NewComment);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character('d'),
                }) => {
                    Self::delete_cursor_comment(state, id, armed);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character(key @ ('i' | 's' | 'p')),
                }) => {
                    Self::item_shortcut(state, id, key);
                    return Ok(EventPropagation::ConsumedRender);
                }
                // New top-level items are written from the panel: here the shown item is the
                // parent, so both keys write a sub-item, after or before this window.
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character('n'),
                }) => {
                    if let Some(parent) =
                        state.todo_windows.get(&id).map(|shown| shown.todo.clone())
                    {
                        Self::open_draft(state, Some(parent));
                    }
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character('N'),
                }) => {
                    if let Some(parent) =
                        state.todo_windows.get(&id).map(|shown| shown.todo.clone())
                    {
                        crate::tui::focus::open_before(state, |state| {
                            Self::open_draft(state, Some(parent))
                        });
                    }
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::SpecialKey(SpecialKey::Backspace),
                }) => {
                    crate::tui::focus::send_to_back(state, window);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(
                    KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::Down),
                    }
                    | KeyPress::Plain {
                        key: Key::Character('j'),
                    },
                ) => {
                    Self::move_cursor(state, id, 1);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(
                    KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::Up),
                    }
                    | KeyPress::Plain {
                        key: Key::Character('k'),
                    },
                ) => {
                    Self::move_cursor(state, id, -1);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::SpecialKey(SpecialKey::Enter),
                }) => {
                    Self::open_block(state, main_tx, id);
                    return Ok(EventPropagation::ConsumedRender);
                }
                event if crate::tui::focus::is_shift_enter(&event) => {
                    crate::tui::focus::open_before(state, |state| {
                        Self::open_block(state, main_tx, id);
                    });
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Mouse(
                    mouse @ MouseInput {
                        kind: MouseInputKind::MouseDown(Button::Left),
                        ..
                    },
                ) if !editing && self.in_doc(mouse.pos) => {
                    if self.copy_field(state, id, &mouse, main_tx) {
                        return Ok(EventPropagation::ConsumedRender);
                    }
                    self.begin_drag(state, &mouse);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Mouse(MouseInput {
                    kind: MouseInputKind::MouseDrag(Button::Left),
                    pos,
                    ..
                }) if self.drag.is_some() => {
                    self.update_drag(state, pos);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Mouse(MouseInput {
                    kind: MouseInputKind::MouseUp(Button::Left),
                    ..
                }) if self.drag.is_some() => {
                    self.end_drag(state);
                    return Ok(EventPropagation::ConsumedRender);
                }
                _ => {}
            }
            if state.pane_manager.scroll_for_input(&window, &input_event) {
                return Ok(EventPropagation::ConsumedRender);
            }
            EventPropagation::Propagate
        });
    }

    fn render(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        current_box: FlexBox,
        _surface_bounds: VPBoundingBox,
        _has_focus: &mut HasFocus,
    ) -> CommonResult {
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        use crate::tui::selection::TodoPart;
        throws!({
            let origin = current_box.style_adjusted_bounds.origin_pos;
            let bounds = current_box.style_adjusted_bounds.bounds_size;
            let rows = bounds.row_height.as_usize();
            let pane_width = bounds.col_width.as_usize();
            let Some(id) = self.window_id(&global_data.state) else {
                return Ok(());
            };
            let state = &mut global_data.state;
            let side = crate::tui::widgets::padding::side(state.padding, pane_width);
            let (left, text_width) = text_columns(side, pane_width);
            if rows == 0 || text_width == 0 {
                return Ok(());
            }
            if let Some(draft) = state.todo_drafts.get_mut(&id) {
                let theme = &state.theme;
                let mut ops = RenderOpIRVec::new();
                // The input lays the hint out right after the typed text, so it must go once there is any.
                let hint = draft.input.text().is_empty().then_some((
                    "Write the todo: Enter creates it, Shift+Enter adds a line, Esc discards",
                    theme.ui.dim,
                ));
                draft.input.render(
                    &mut ops,
                    hint,
                    "",
                    origin + vp_width(left as u16),
                    text_width as u16,
                    rows,
                    true,
                    (theme.ui.background, theme.ui.text, theme.ui.selection),
                );
                global_data.pipeline.push(ZOrder::Normal, ops);
                return Ok(());
            }
            Self::refresh_layout(state, id, text_width);
            let window = Window::Todo(id);
            let Some(shown) = state.todo_windows.get(&id) else {
                return Ok(());
            };
            let Some(layout) = shown.layout.as_ref() else {
                let style = state.theme.ui.dim.on(state.theme.ui.background);
                let mut ops = RenderOpIRVec::new();
                ops += RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(0) + vp_row(0));
                ops += RenderOpCommon::ApplyColors(Some(style));
                ops += RenderOpIR::PaintTextWithAttributes("item not found".into(), Some(style));
                global_data.pipeline.push(ZOrder::Normal, ops);
                return Ok(());
            };
            let cursor_rows = layout.bar_of(shown.cursor.clone());
            let line_count = layout.doc.len();
            let edit_at = layout.edit_at;

            self.doc_origin = (
                origin.row_index.as_usize(),
                origin.col_index.as_usize() + left,
            );
            self.doc_rows = rows;
            self.doc_width = text_width;

            let mut scroll = state.pane_manager.fit_scroll(&window, rows, line_count);
            if let Some((first, count)) = edit_at {
                let target = crate::tui::widgets::scrollbar::into_view(scroll, first, count, rows);
                state.pane_manager.scroll_mut(&window).scroll_to(target);
                scroll = state.pane_manager.scroll(&window).offset;
            }

            let theme = &state.theme;
            let pane_bg = theme.ui.background;
            let text_fg = theme.ui.text;
            let selection_bg = theme.ui.selection;
            let marker = crate::tui::theme::marker_bg(theme);
            let cursor_style = theme.ui.cursor.on(pane_bg);

            // As in the file preview, a selection in progress hides the highlights.
            let selection = match &state.text_selection {
                Some(TextSelection {
                    window: selected,
                    start:
                        SelPoint::Todo {
                            part,
                            offset: start,
                        },
                    end: SelPoint::Todo { offset: end, .. },
                    ..
                }) if *selected == window => Some((*part, (*start.min(end), *start.max(end)))),
                _ => None,
            };
            let highlights = state
                .todo_windows
                .get(&id)
                .and_then(|shown| state.todo_highlights.get(&shown.todo));
            let marks_of = |part: Option<TodoPart>| -> crate::tui::widgets::text_row::Marks<'_> {
                use crate::tui::widgets::text_row::Marks;
                match (part, selection.as_ref(), highlights) {
                    (Some(part), Some((selected, range)), _) if *selected == part => Marks {
                        ranges: std::slice::from_ref(range),
                        bg: selection_bg,
                        keep_fg: false,
                    },
                    (Some(part), None, Some(highlights)) => Marks {
                        ranges: highlights.part(part),
                        bg: marker,
                        keep_fg: true,
                    },
                    _ => Marks::none(pane_bg),
                }
            };

            let text_origin = origin + vp_width(left as u16);
            let mut ops = RenderOpIRVec::new();
            for row_offset in 0..rows {
                let row = scroll + row_offset;
                let (spans, part, bg) = match layout.doc.line(row) {
                    Some(line) => (&line.spans[..], line.part, line.bg.unwrap_or(pane_bg)),
                    None => (&[][..], None, pane_bg),
                };
                crate::tui::widgets::text_row::paint_spans(
                    &mut ops,
                    text_origin,
                    row_offset,
                    spans,
                    &crate::tui::widgets::text_row::RowColors { fg: text_fg, bg },
                    &marks_of(part),
                    text_width,
                );
                let mark = match cursor_rows {
                    Some((first, count)) if row >= first && row < first + count => Some(CURSOR_BAR),
                    _ => None,
                };
                let gutter = " ".repeat(GUTTER);
                ops += RenderOpCommon::MoveCursorPositionRelTo(
                    origin,
                    vp_col(left - GUTTER) + vp_row(row_offset as u16),
                );
                ops += RenderOpCommon::ApplyColors(Some(cursor_style));
                ops += RenderOpIR::PaintTextWithAttributes(
                    mark.map_or(gutter, |mark| format!("{mark} ")).into(),
                    Some(cursor_style),
                );
            }
            if let Some((field, _)) = shown
                .copied
                .filter(|(_, at)| at.elapsed() < crate::tui::panes::git_log::COPIED_FLASH)
                && let Some(field) = layout.fields.get(field)
            {
                let style = crate::tui::widgets::contrast::ensure_readable_fg(
                    theme.ui.text,
                    theme.ui.selection,
                )
                .on(theme.ui.selection);
                for (at, col, text) in &field.pieces {
                    if *at < scroll || *at >= scroll + rows {
                        continue;
                    }
                    ops += RenderOpCommon::MoveCursorPositionRelTo(
                        text_origin,
                        vp_col(*col as u16) + vp_row((*at - scroll) as u16),
                    );
                    ops += RenderOpCommon::ApplyColors(Some(style));
                    ops += RenderOpIR::PaintTextWithAttributes(text.clone().into(), Some(style));
                }
            }
            if let Some((first, count)) = edit_at
                && let Some(edit) = state
                    .todo_windows
                    .get_mut(&id)
                    .and_then(|shown| shown.edit.as_mut())
            {
                let at = text_origin + vp_height(first.saturating_sub(scroll) as u16);
                edit.input.render(
                    &mut ops,
                    None,
                    "",
                    at,
                    text_width as u16,
                    count,
                    true,
                    (pane_bg, text_fg, selection_bg),
                );
            }
            global_data.pipeline.push(ZOrder::Normal, ops);
        })
    }
}

/// Where the document starts and how wide it is, in a window `pane_width` wide without its
/// scrollbar: the cursor's gutter sits in the left padding, or widens it when narrower.
fn text_columns(side: usize, pane_width: usize) -> (usize, usize) {
    let left = side.max(GUTTER);
    (left, pane_width.saturating_sub(left + side))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::panes::todo::document::Block;
    use crate::tui::selection::TodoPart;

    const NOW: i64 = 1_700_000_000;

    #[test]
    fn the_cursor_gutter_sits_in_the_left_padding_and_the_text_is_inset_evenly() {
        let side = crate::tui::widgets::padding::side(1, 60);
        assert_eq!(text_columns(side, 59), (2, 55), "2 columns at both sides");
        assert_eq!(
            text_columns(0, 59),
            (GUTTER, 57),
            "without padding the gutter stays, the text runs to the bar"
        );
        assert_eq!(text_columns(6, 59), (6, 47));
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        state: crate::tui::state::AppState,
        parent: crate::todo::TodoId,
        child: crate::todo::TodoId,
    }

    fn fixture() -> Fixture {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        let (dir, root) = crate::util::test_support::temp_root();
        let mut store = crate::todo::TodoStore::load(&root.join("todos"));
        let new = |parent, title, body| NewItem {
            parent,
            title,
            summary: "a summary",
            body,
            priority: Priority::P2,
            priority_reason: None,
        };
        let parent = store
            .create(
                NOW,
                &new(None, "Parent item", "The **body** of it"),
                &Origin::user(),
            )
            .unwrap();
        let child = store
            .create(
                NOW + 120,
                &new(Some(&parent), "Child item", "child body"),
                &Origin::user(),
            )
            .unwrap();
        store
            .add_comment(&parent, "a *comment* here", &Origin::user(), NOW + 240)
            .unwrap();
        let state = crate::tui::state::AppState::for_test(root);
        *state.todos.write() = store;
        Fixture {
            _dir: dir,
            state,
            parent,
            child,
        }
    }

    fn laid_out(f: &mut Fixture, todo: &crate::todo::TodoId) -> usize {
        let id = TodoComponent::open(&mut f.state, todo.clone());
        TodoComponent::refresh_layout(&mut f.state, id, 60);
        id
    }

    fn layout(f: &Fixture, id: usize) -> &document::Layout {
        f.state.todo_windows[&id].layout.as_ref().unwrap()
    }

    #[test]
    fn the_document_lists_the_fields_then_children_then_the_log() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let blocks: Vec<_> = layout(&f, id)
            .blocks
            .iter()
            .map(|placed| placed.block.clone())
            .collect();
        assert_eq!(
            blocks.into_iter().take(4).collect::<Vec<_>>(),
            [
                Block::Title,
                Block::Body,
                Block::Child(f.child.clone()),
                Block::Log(1)
            ]
        );
    }

    /// The children are listed in the order the panel shows them: by status, then priority.
    #[test]
    fn the_children_are_listed_as_the_panel_sorts_them() {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        use crate::todo::Status;
        let mut f = fixture();
        let parent = f.parent.clone();
        let started = {
            let mut store = f.state.todos.write();
            let started = store
                .create(
                    NOW + 180,
                    &NewItem {
                        parent: Some(&parent),
                        title: "Started child",
                        summary: "",
                        body: "",
                        priority: Priority::P3,
                        priority_reason: None,
                    },
                    &Origin::user(),
                )
                .unwrap();
            store
                .set_status(
                    &started,
                    Status::InProgress,
                    None,
                    &Origin::user(),
                    NOW + 200,
                )
                .unwrap();
            started
        };
        let id = laid_out(&mut f, &parent);
        let children: Vec<_> = layout(&f, id)
            .blocks
            .iter()
            .filter_map(|placed| match &placed.block {
                Block::Child(child) => Some(child.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(children, [started, f.child.clone()]);
    }

    #[test]
    fn the_body_and_comments_are_rendered_as_markdown_and_the_title_inline() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let layout = layout(&f, id);
        let bold = |part: TodoPart| {
            (0..layout.doc.len())
                .filter_map(|row| layout.doc.line(row))
                .filter(|line| line.part == Some(part))
                .flat_map(|line| line.spans.iter())
                .any(|span| span.style.bold && span.text == "body")
        };
        assert!(bold(TodoPart::Body));
        let comment = layout
            .blocks
            .iter()
            .find_map(|placed| match &placed.block {
                Block::Log(seq) if layout.text(TodoPart::Log(*seq)) == Some("a *comment* here") => {
                    Some(TodoPart::Log(*seq))
                }
                _ => None,
            })
            .expect("the comment is laid out");
        let italic = (0..layout.doc.len())
            .filter_map(|row| layout.doc.line(row))
            .filter(|line| line.part == Some(comment))
            .flat_map(|line| line.spans.iter())
            .any(|span| span.style.italic && span.text == "comment");
        assert!(italic);
        assert_eq!(layout.text(TodoPart::Title), Some("Parent item"));
    }

    #[test]
    fn a_title_with_inline_code_is_laid_out_without_its_backticks_and_selects_from_the_source() {
        let mut f = fixture();
        let parent = f.parent.clone();
        f.state
            .todos
            .write()
            .set_title(
                &parent,
                "Fix `x_y` now",
                &crate::todo::Origin::user(),
                NOW + 500,
            )
            .unwrap();
        let id = laid_out(&mut f, &parent);
        let layout = layout(&f, id);
        let row = (0..layout.doc.len())
            .find(|row| {
                layout
                    .doc
                    .line(*row)
                    .is_some_and(|line| line.part == Some(TodoPart::Title))
            })
            .unwrap();
        let shown: String = layout
            .doc
            .line(row)
            .unwrap()
            .spans
            .iter()
            .map(|span| span.text.as_str())
            .collect();
        assert_eq!(shown, "Fix x_y now");
        assert_eq!(layout.locate(row, 5), Some((TodoPart::Title, 6)));
    }

    #[test]
    fn opening_an_item_already_shown_focuses_its_window() {
        use crate::tui::pane_manager::Window;
        let mut f = fixture();
        let parent = f.parent.clone();
        let first = TodoComponent::open(&mut f.state, parent.clone());
        let child = f.child.clone();
        let other = TodoComponent::open(&mut f.state, child);
        assert_ne!(first, other);
        assert_eq!(TodoComponent::open(&mut f.state, parent), first);
        assert_eq!(
            f.state.pane_manager.focused_window(),
            Some(Window::Todo(first))
        );
        assert_eq!(f.state.todo_windows.len(), 2);
    }

    fn click(row: usize, col: usize, modifier: Option<ModifierKeysMask>) -> MouseInput {
        MouseInput {
            kind: MouseInputKind::MouseDown(Button::Left),
            pos: pos(row, col),
            maybe_modifier_keys: modifier,
        }
    }

    fn pos(row: usize, col: usize) -> VPPos {
        vp_col(col as u16) + vp_row(row as u16)
    }

    fn component_over(f: &Fixture, id: usize) -> TodoComponent {
        let mut component = TodoComponent::new(FlexBoxId::new(2));
        component.doc_origin = (0, GUTTER);
        component.doc_rows = layout(f, id).doc.len();
        component.doc_width = 60;
        component
    }

    fn row_of(f: &Fixture, id: usize, part: TodoPart) -> usize {
        let layout = layout(f, id);
        (0..layout.doc.len())
            .find(|row| {
                layout
                    .doc
                    .line(*row)
                    .is_some_and(|line| line.part == Some(part))
            })
            .unwrap()
    }

    #[test]
    fn a_drag_in_the_body_selects_its_source_text_and_moves_the_block_cursor() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let mut component = component_over(&f, id);
        let row = row_of(&f, id, TodoPart::Body);
        component.begin_drag(&mut f.state, &click(row, GUTTER + 1, None));
        assert_eq!(f.state.todo_windows[&id].cursor, Block::Body);
        component.update_drag(&mut f.state, pos(row, GUTTER + 2));
        assert_eq!(component.selected_text(&f.state).as_deref(), Some("The"));
        component.update_drag(&mut f.state, pos(row, GUTTER + 5));
        assert_eq!(
            component.selected_text(&f.state).as_deref(),
            Some("The **body")
        );
    }

    #[test]
    fn a_shift_drag_highlights_and_the_highlight_survives_the_session() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let mut component = component_over(&f, id);
        let row = row_of(&f, id, TodoPart::Title);
        let shift = ModifierKeysMask {
            shift_key_state: KeyState::Pressed,
            ctrl_key_state: KeyState::NotPressed,
            alt_key_state: KeyState::NotPressed,
        };
        component.begin_drag(&mut f.state, &click(row, GUTTER + 1, Some(shift)));
        component.update_drag(&mut f.state, pos(row, GUTTER + 1));
        let ranges = f.state.todo_highlights[&parent]
            .part(TodoPart::Title)
            .to_vec();
        assert_eq!(ranges, [(0, 6)]);

        let json =
            serde_json::to_string(&crate::tui::session::Session::from_state(&f.state)).unwrap();
        let session: crate::tui::session::Session = serde_json::from_str(&json).unwrap();
        let mut fresh = crate::tui::state::AppState::blank_for_test();
        session.apply(&mut fresh);
        assert_eq!(
            fresh.todo_highlights[&parent].part(TodoPart::Title),
            ranges.as_slice()
        );
    }

    #[test]
    fn a_todo_window_is_restored_with_the_session() {
        use crate::tui::pane_manager::Window;
        let mut f = fixture();
        let parent = f.parent.clone();
        TodoComponent::open(&mut f.state, parent.clone());
        let session = crate::tui::session::Session::from_state(&f.state);
        let mut fresh = crate::tui::state::AppState::blank_for_test();
        session.apply(&mut fresh);
        let restored = fresh
            .pane_manager
            .window_stack
            .iter()
            .find_map(|window| match window {
                Window::Todo(id) => Some(*id),
                _ => None,
            })
            .expect("the window is restored");
        assert_eq!(fresh.todo_windows[&restored].todo, parent);
    }

    #[test]
    fn an_agent_rewriting_a_text_drops_its_highlights_and_leaves_the_others() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let mut component = component_over(&f, id);
        for part in [TodoPart::Title, TodoPart::Body] {
            let row = row_of(&f, id, part);
            component.begin_drag(&mut f.state, &click(row, GUTTER + 1, Some(shift())));
            component.update_drag(&mut f.state, pos(row, GUTTER + 1));
            component.end_drag(&mut f.state);
        }
        assert!(
            !f.state.todo_highlights[&parent]
                .part(TodoPart::Title)
                .is_empty()
        );
        assert!(
            !f.state.todo_highlights[&parent]
                .part(TodoPart::Body)
                .is_empty()
        );

        f.state
            .todos
            .write()
            .set_title(
                &parent,
                "Another title",
                &crate::todo::Origin::agent(None),
                NOW + 600,
            )
            .unwrap();
        TodoComponent::todos_changed(&mut f.state);
        let highlights = &f.state.todo_highlights[&parent];
        assert!(highlights.part(TodoPart::Title).is_empty());
        assert!(!highlights.part(TodoPart::Body).is_empty());
    }

    #[test]
    fn highlights_restored_over_a_changed_text_are_dropped_by_todos_changed() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let mut component = component_over(&f, id);
        let row = row_of(&f, id, TodoPart::Title);
        component.begin_drag(&mut f.state, &click(row, GUTTER + 1, Some(shift())));
        component.update_drag(&mut f.state, pos(row, GUTTER + 1));
        component.end_drag(&mut f.state);
        let json =
            serde_json::to_string(&crate::tui::session::Session::from_state(&f.state)).unwrap();
        f.state
            .todos
            .write()
            .set_title(&parent, "Other", &crate::todo::Origin::user(), NOW + 600)
            .unwrap();
        let session: crate::tui::session::Session = serde_json::from_str(&json).unwrap();
        session.apply(&mut f.state);
        TodoComponent::todos_changed(&mut f.state);
        assert!(!f.state.todo_highlights.contains_key(&parent));
    }

    #[test]
    fn enter_on_a_child_opens_its_window() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        f.state.todo_windows.get_mut(&id).unwrap().cursor = Block::Child(f.child.clone());
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        TodoComponent::open_block(&mut f.state, tx, id);
        let child = f.child.clone();
        assert!(
            f.state
                .todo_windows
                .values()
                .any(|shown| shown.todo == child)
        );
    }

    #[test]
    fn the_cursor_stops_on_each_block_in_turn_and_stays_inside_the_document() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        TodoComponent::move_cursor(&mut f.state, id, 1);
        assert_eq!(f.state.todo_windows[&id].cursor, Block::Body);
        TodoComponent::move_cursor(&mut f.state, id, -5);
        assert_eq!(f.state.todo_windows[&id].cursor, Block::Title);
        TodoComponent::move_cursor(&mut f.state, id, 100);
        let last = layout(&f, id).blocks.last().unwrap().block.clone();
        assert_eq!(f.state.todo_windows[&id].cursor, last);
    }

    fn shift() -> ModifierKeysMask {
        ModifierKeysMask {
            shift_key_state: KeyState::Pressed,
            ctrl_key_state: KeyState::NotPressed,
            alt_key_state: KeyState::NotPressed,
        }
    }

    fn ctrl() -> ModifierKeysMask {
        ModifierKeysMask {
            shift_key_state: KeyState::NotPressed,
            ctrl_key_state: KeyState::Pressed,
            alt_key_state: KeyState::NotPressed,
        }
    }

    #[test]
    fn a_ctrl_drag_removes_what_a_shift_drag_highlighted() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let mut component = component_over(&f, id);
        let row = row_of(&f, id, TodoPart::Title);
        component.begin_drag(&mut f.state, &click(row, GUTTER + 1, Some(shift())));
        component.update_drag(&mut f.state, pos(row, GUTTER + 1));
        component.end_drag(&mut f.state);
        assert_eq!(
            f.state.todo_highlights[&parent].part(TodoPart::Title),
            [(0, 6)]
        );
        component.begin_drag(&mut f.state, &click(row, GUTTER + 1, Some(ctrl())));
        component.update_drag(&mut f.state, pos(row, GUTTER + 1));
        component.end_drag(&mut f.state);
        assert!(!f.state.todo_highlights.contains_key(&parent));
    }

    fn comment_part(f: &Fixture, id: usize) -> TodoPart {
        layout(f, id)
            .blocks
            .iter()
            .find_map(|placed| match &placed.block {
                Block::Log(seq) => Some(TodoPart::Log(*seq)),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn a_log_highlight_survives_the_session() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let mut component = component_over(&f, id);
        let part = comment_part(&f, id);
        let row = row_of(&f, id, part);
        component.begin_drag(&mut f.state, &click(row, GUTTER + 3, Some(shift())));
        component.update_drag(&mut f.state, pos(row, GUTTER + 3));
        component.end_drag(&mut f.state);
        let ranges = f.state.todo_highlights[&parent].part(part).to_vec();
        assert!(!ranges.is_empty());
        let json =
            serde_json::to_string(&crate::tui::session::Session::from_state(&f.state)).unwrap();
        let session: crate::tui::session::Session = serde_json::from_str(&json).unwrap();
        let mut fresh = crate::tui::state::AppState::blank_for_test();
        session.apply(&mut fresh);
        assert_eq!(fresh.todo_highlights[&parent].part(part), ranges.as_slice());
    }

    #[test]
    fn the_cursor_bar_stops_before_the_spacer_after_a_block() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let layout = layout(&f, id);
        let (first, rows) = layout.rows_of(Block::Body).unwrap();
        let (bar_first, bar_rows) = layout.bar_of(Block::Body).unwrap();
        assert_eq!(bar_first, first);
        assert_eq!(bar_rows + 1, rows);
        let seq = match comment_part(&f, id) {
            TodoPart::Log(seq) => seq,
            _ => unreachable!(),
        };
        let (_, rows) = layout.rows_of(Block::Log(seq)).unwrap();
        assert_eq!(layout.bar_of(Block::Log(seq)).unwrap().1 + 1, rows);
    }

    #[test]
    fn a_heading_belongs_to_the_block_below_and_a_log_header_to_its_entry() {
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        let layout = layout(&f, id);
        let (child_first, _) = layout.rows_of(Block::Child(f.child.clone())).unwrap();
        assert_eq!(
            layout.block_at(child_first - 1),
            Some(Block::Child(f.child.clone()))
        );
        let seq = match comment_part(&f, id) {
            TodoPart::Log(seq) => seq,
            _ => unreachable!(),
        };
        let (log_first, _) = layout.rows_of(Block::Log(seq)).unwrap();
        assert_eq!(layout.block_at(log_first - 1), Some(Block::Log(seq)));
        assert_eq!(layout.block_at(log_first), Some(Block::Log(seq)));
        assert_eq!(layout.locate(log_first, 5), Some((TodoPart::Log(seq), 0)));
        assert_eq!(
            layout.locate(log_first + 1, 0).map(|(part, _)| part),
            Some(TodoPart::Log(seq))
        );
        assert_eq!(
            layout.block_at(10_000),
            layout.blocks.last().map(|placed| placed.block.clone())
        );
    }

    #[test]
    fn the_cursor_stays_on_its_child_when_a_sibling_appears_before_it() {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        let mut f = fixture();
        let parent = f.parent.clone();
        let id = laid_out(&mut f, &parent);
        f.state.todo_windows.get_mut(&id).unwrap().cursor = Block::Child(f.child.clone());
        f.state
            .todos
            .write()
            .create(
                NOW + 60,
                &NewItem {
                    parent: Some(&parent),
                    title: "Earlier child",
                    summary: "",
                    body: "",
                    priority: Priority::P2,
                    priority_reason: None,
                },
                &Origin::user(),
            )
            .unwrap();
        TodoComponent::refresh_layout(&mut f.state, id, 60);
        let shown = &f.state.todo_windows[&id];
        assert!(
            shown
                .layout
                .as_ref()
                .unwrap()
                .rows_of(shown.cursor.clone())
                .is_some()
        );
        TodoComponent::move_cursor(&mut f.state, id, -1);
        assert_eq!(
            f.state.todo_windows[&id].cursor,
            Block::Child(f.state.todos.read().item(&parent).unwrap().children[0].clone())
        );
    }

    #[tokio::test]
    async fn enter_on_a_linked_conversation_opens_it() {
        use crate::conversation::ConversationTree;
        use crate::conversation::metadata::Metadata;
        let mut f = fixture();
        let parent = f.parent.clone();
        let node = {
            let root = f.state.root.clone();
            let mut tree = f.state.conversations.write();
            *tree = ConversationTree::load(&root.join("conversations"));
            tree.create_node(None, NOW, Metadata::default(), "p", None)
                .unwrap()
        };
        f.state
            .todos
            .write()
            .link_node(&parent, &node, &crate::todo::Origin::user(), NOW)
            .unwrap();
        let id = laid_out(&mut f, &parent);
        f.state.todo_windows.get_mut(&id).unwrap().cursor = Block::Node(node.clone());
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        TodoComponent::open_block(&mut f.state, tx, id);
        assert!(
            f.state
                .discussions
                .values()
                .any(|discussion| discussion.node.as_ref() == Some(&node))
        );
    }

    #[test]
    fn the_list_closes_the_windows_of_missing_items() {
        use crate::tui::pane_manager::Window;
        let mut f = fixture();
        let ghost = crate::todo::TodoId::new("todo-1999-01-01-00-00");
        let parent = f.parent.clone();
        let kept = TodoComponent::open(&mut f.state, parent);
        let lost = TodoComponent::open(&mut f.state, ghost);
        TodoComponent::todos_changed(&mut f.state);
        assert!(f.state.todo_windows.contains_key(&kept));
        assert!(!f.state.todo_windows.contains_key(&lost));
        assert!(
            !f.state
                .pane_manager
                .window_stack
                .contains(&Window::Todo(lost))
        );
    }
}

#[cfg(test)]
mod edit_tests {
    use super::*;
    use crate::tui::panes::todo::document::Block;
    use crate::tui::panes::todo::state::TodoEditTarget;
    use crate::tui::selection::TodoPart;

    const NOW: i64 = 1_700_000_000;

    fn key(key: Key) -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain { key })
    }

    fn enter() -> InputEvent {
        key(Key::SpecialKey(SpecialKey::Enter))
    }

    fn esc() -> InputEvent {
        key(Key::SpecialKey(SpecialKey::Esc))
    }

    fn type_text(state: &mut crate::tui::state::AppState, id: usize, text: &str) {
        for c in text.chars() {
            assert!(TodoComponent::edit_event(
                state,
                id,
                &key(Key::Character(c))
            ));
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        state: crate::tui::state::AppState,
        todo: crate::todo::TodoId,
        id: usize,
    }

    fn fixture() -> Fixture {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        let (dir, root) = crate::util::test_support::temp_root();
        let mut store = crate::todo::TodoStore::load(&root.join("todos"));
        let todo = store
            .create(
                NOW,
                &NewItem {
                    parent: None,
                    title: "Old title",
                    summary: "old summary",
                    body: "old body",
                    priority: Priority::P2,
                    priority_reason: None,
                },
                &Origin::user(),
            )
            .unwrap();
        store
            .add_comment(&todo, "first comment", &Origin::user(), NOW + 60)
            .unwrap();
        let state = crate::tui::state::AppState::for_test(root);
        *state.todos.write() = store;
        let mut f = Fixture {
            _dir: dir,
            state,
            todo: todo.clone(),
            id: 0,
        };
        f.id = TodoComponent::open(&mut f.state, todo);
        TodoComponent::refresh_layout(&mut f.state, f.id, 60);
        f
    }

    fn comment_seq(f: &Fixture) -> u32 {
        use crate::todo::log::EntryKind;
        f.state
            .todos
            .read()
            .log(&f.todo)
            .iter()
            .find(|entry| entry.kind == EntryKind::Comment)
            .unwrap()
            .seq
    }

    #[test]
    fn editing_the_body_replaces_it_and_records_an_event() {
        let mut f = fixture();
        f.state.todo_windows.get_mut(&f.id).unwrap().cursor = Block::Body;
        TodoComponent::edit_cursor_block(&mut f.state, f.id);
        type_text(&mut f.state, f.id, "!");
        assert!(TodoComponent::edit_event(&mut f.state, f.id, &enter()));
        let store = f.state.todos.read();
        assert_eq!(store.body(&f.todo), "old body!");
        assert!(
            store
                .log(&f.todo)
                .iter()
                .any(|entry| entry.text == "body edited")
        );
        assert!(f.state.todo_windows[&f.id].edit.is_none());
        assert_eq!(f.state.todo_windows[&f.id].cursor, Block::Body);
    }

    #[test]
    fn escape_cancels_an_edit_and_leaves_the_item_unchanged() {
        let mut f = fixture();
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Title);
        type_text(&mut f.state, f.id, "zzz");
        assert!(TodoComponent::edit_event(&mut f.state, f.id, &esc()));
        assert!(f.state.todo_windows[&f.id].edit.is_none());
        assert_eq!(
            f.state.todos.read().item(&f.todo).unwrap().title,
            "Old title"
        );
    }

    #[test]
    fn a_refused_edit_stays_open_with_the_reason() {
        let mut f = fixture();
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Title);
        f.state
            .todo_windows
            .get_mut(&f.id)
            .unwrap()
            .edit
            .as_mut()
            .unwrap()
            .input
            .clear();
        assert!(TodoComponent::edit_event(&mut f.state, f.id, &enter()));
        let edit = f.state.todo_windows[&f.id].edit.as_ref().unwrap();
        assert!(edit.error.is_some());
        assert_eq!(
            f.state.todos.read().item(&f.todo).unwrap().title,
            "Old title"
        );
    }

    #[test]
    fn an_edit_over_text_another_writer_changed_asks_for_a_second_enter() {
        let mut f = fixture();
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Body);
        f.state
            .todos
            .write()
            .set_body(
                &f.todo,
                "the agent's body",
                &crate::todo::Origin::agent(None),
                NOW + 600,
            )
            .unwrap();
        type_text(&mut f.state, f.id, "!");
        assert!(TodoComponent::edit_event(&mut f.state, f.id, &enter()));
        let edit = f.state.todo_windows[&f.id].edit.as_ref().unwrap();
        assert_eq!(
            edit.error.as_deref(),
            Some("changed since you started; Enter again to overwrite")
        );
        assert_eq!(f.state.todos.read().body(&f.todo), "the agent's body");

        assert!(TodoComponent::edit_event(&mut f.state, f.id, &enter()));
        assert!(f.state.todo_windows[&f.id].edit.is_none());
        assert_eq!(f.state.todos.read().body(&f.todo), "old body!");
    }

    #[test]
    fn typing_after_the_warning_asks_again_and_an_untouched_text_saves_at_once() {
        let mut f = fixture();
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Body);
        f.state
            .todos
            .write()
            .set_body(
                &f.todo,
                "agent body",
                &crate::todo::Origin::agent(None),
                NOW + 600,
            )
            .unwrap();
        TodoComponent::edit_event(&mut f.state, f.id, &enter());
        type_text(&mut f.state, f.id, "?");
        TodoComponent::edit_event(&mut f.state, f.id, &enter());
        assert!(f.state.todo_windows[&f.id].edit.is_some(), "asked again");

        TodoComponent::edit_event(&mut f.state, f.id, &esc());
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Title);
        type_text(&mut f.state, f.id, "!");
        TodoComponent::edit_event(&mut f.state, f.id, &enter());
        assert!(f.state.todo_windows[&f.id].edit.is_none());
        assert_eq!(
            f.state.todos.read().item(&f.todo).unwrap().title,
            "Old title!"
        );
    }

    #[test]
    fn the_input_takes_the_rows_the_edited_block_had_and_grows_with_its_text() {
        let mut f = fixture();
        use crate::tui::pane_manager::Window;
        f.state
            .pane_manager
            .scroll_mut(&Window::Todo(f.id))
            .page_size = 20;
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Body);
        TodoComponent::refresh_layout(&mut f.state, f.id, 60);
        let layout = f.state.todo_windows[&f.id].layout.as_ref().unwrap();
        let (first, rows) = layout.edit_at.unwrap();
        assert_eq!(layout.rows_of(Block::Body).unwrap().0, first);
        assert_eq!(rows, 1);
        let two_lines = TodoComponent::edit_event(
            &mut f.state,
            f.id,
            &InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::Enter),
                mask: ModifierKeysMask {
                    shift_key_state: KeyState::Pressed,
                    ctrl_key_state: KeyState::NotPressed,
                    alt_key_state: KeyState::NotPressed,
                },
            }),
        );
        assert!(two_lines);
        type_text(&mut f.state, f.id, "x");
        TodoComponent::refresh_layout(&mut f.state, f.id, 60);
        let layout = f.state.todo_windows[&f.id].layout.as_ref().unwrap();
        assert_eq!(layout.edit_at.unwrap().1, 2);
    }

    #[test]
    fn a_selection_is_dropped_when_an_edit_starts_and_highlights_when_it_validates() {
        let mut f = fixture();
        f.state
            .todo_highlights
            .entry(f.todo.clone())
            .or_default()
            .set(TodoPart::Body, vec![(0, 3)], "old body");
        f.state.todo_highlights.get_mut(&f.todo).unwrap().set(
            TodoPart::Title,
            vec![(0, 3)],
            "Old title",
        );
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Body);
        type_text(&mut f.state, f.id, "!");
        TodoComponent::edit_event(&mut f.state, f.id, &enter());
        let highlights = &f.state.todo_highlights[&f.todo];
        assert!(highlights.part(TodoPart::Body).is_empty());
        assert_eq!(highlights.part(TodoPart::Title), [(0, 3)]);
    }

    #[test]
    fn a_comment_is_added_edited_and_deleted_with_a_second_d() {
        use crate::todo::log::EntryKind;
        let mut f = fixture();
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::NewComment);
        type_text(&mut f.state, f.id, "second");
        TodoComponent::edit_event(&mut f.state, f.id, &enter());
        let comments: Vec<_> = f
            .state
            .todos
            .read()
            .log(&f.todo)
            .into_iter()
            .filter(|entry| entry.kind == EntryKind::Comment)
            .collect();
        assert_eq!(comments.len(), 2);
        let added = comments[1].seq;
        assert_eq!(f.state.todo_windows[&f.id].cursor, Block::Log(added));

        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Comment(added));
        type_text(&mut f.state, f.id, "!");
        TodoComponent::edit_event(&mut f.state, f.id, &enter());
        assert!(
            f.state
                .todos
                .read()
                .log(&f.todo)
                .iter()
                .any(|entry| entry.seq == added
                    && entry.text == "second!"
                    && entry.edited.is_some())
        );

        TodoComponent::delete_cursor_comment(&mut f.state, f.id, None);
        assert_eq!(f.state.todo_windows[&f.id].armed_delete, Some(added));
        assert!(
            f.state
                .todos
                .read()
                .log(&f.todo)
                .iter()
                .any(|entry| entry.seq == added)
        );
        TodoComponent::delete_cursor_comment(&mut f.state, f.id, Some(added));
        assert!(
            !f.state
                .todos
                .read()
                .log(&f.todo)
                .iter()
                .any(|entry| entry.seq == added)
        );
    }

    #[test]
    fn a_paste_goes_into_a_new_comment_with_its_line_breaks() {
        let mut f = fixture();
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::NewComment);
        assert!(TodoComponent::edit_event(
            &mut f.state,
            f.id,
            &InputEvent::BracketedPaste("one\ntwo".to_string())
        ));
        assert!(
            f.state.todo_windows[&f.id].edit.is_some(),
            "a pasted line break does not submit"
        );
        TodoComponent::edit_event(&mut f.state, f.id, &enter());
        assert!(
            f.state
                .todos
                .read()
                .log(&f.todo)
                .iter()
                .any(|entry| entry.text == "one\ntwo")
        );
    }

    #[test]
    fn events_cannot_be_edited_or_deleted() {
        use crate::todo::log::EntryKind;
        let mut f = fixture();
        f.state
            .todos
            .write()
            .set_body(&f.todo, "changed", &crate::todo::Origin::user(), NOW + 90)
            .unwrap();
        let event = f
            .state
            .todos
            .read()
            .log(&f.todo)
            .iter()
            .find(|entry| entry.kind == EntryKind::Event)
            .unwrap()
            .seq;
        f.state.todo_windows.get_mut(&f.id).unwrap().cursor = Block::Log(event);
        TodoComponent::edit_cursor_block(&mut f.state, f.id);
        assert!(f.state.todo_windows[&f.id].edit.is_none());
        TodoComponent::delete_cursor_comment(&mut f.state, f.id, Some(event));
        assert!(
            f.state
                .todos
                .read()
                .log(&f.todo)
                .iter()
                .any(|entry| entry.seq == event)
        );
        assert!(comment_seq(&f) != event);
    }

    #[tokio::test]
    async fn a_draft_creates_an_item_with_the_first_line_as_title_and_discard_creates_none() {
        use crate::todo::Status;
        use crate::tui::pane_manager::Window;
        let mut f = fixture();
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let before = f.state.todos.read().items().count();
        let draft = TodoComponent::open_draft(&mut f.state, Some(f.todo.clone()));
        assert!(TodoComponent::draft_event(
            &mut f.state,
            &tx,
            draft,
            &enter()
        ));
        assert!(f.state.todo_drafts[&draft].error.is_none());
        assert_eq!(f.state.todos.read().items().count(), before);
        for c in "Fix it\nlater".chars() {
            let event = match c {
                '\n' => InputEvent::Keyboard(KeyPress::WithModifiers {
                    key: Key::SpecialKey(SpecialKey::Enter),
                    mask: ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
                }),
                c => key(Key::Character(c)),
            };
            TodoComponent::draft_event(&mut f.state, &tx, draft, &event);
        }
        TodoComponent::draft_event(&mut f.state, &tx, draft, &enter());
        assert!(!f.state.todo_drafts.contains_key(&draft));
        assert!(
            !f.state
                .pane_manager
                .window_stack
                .contains(&Window::Todo(draft))
        );
        let store = f.state.todos.read();
        let created = store
            .item(&f.todo)
            .unwrap()
            .children
            .first()
            .cloned()
            .expect("a child was created");
        let item = store.item(&created).unwrap();
        assert_eq!(item.title, "Fix it");
        assert_eq!(item.status, Status::Todo);
        assert_eq!(store.body(&created), "Fix it\nlater");
        drop(store);

        let count = f.state.todos.read().items().count();
        let discarded = TodoComponent::open_draft(&mut f.state, None);
        TodoComponent::draft_event(&mut f.state, &tx, discarded, &key(Key::Character('x')));
        TodoComponent::draft_event(&mut f.state, &tx, discarded, &esc());
        assert!(!f.state.todo_drafts.contains_key(&discarded));
        assert_eq!(f.state.todos.read().items().count(), count);
    }

    #[tokio::test]
    async fn a_paste_goes_into_a_draft_with_its_line_breaks() {
        let mut f = fixture();
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let draft = TodoComponent::open_draft(&mut f.state, Some(f.todo.clone()));
        TodoComponent::draft_event(
            &mut f.state,
            &tx,
            draft,
            &InputEvent::BracketedPaste("Fix it\nlater".to_string()),
        );
        assert!(
            f.state.todo_drafts.contains_key(&draft),
            "a pasted line break does not submit"
        );
        TodoComponent::draft_event(&mut f.state, &tx, draft, &enter());
        let store = f.state.todos.read();
        let created = store.item(&f.todo).unwrap().children[0].clone();
        assert_eq!(store.item(&created).unwrap().title, "Fix it");
        assert_eq!(store.body(&created), "Fix it\nlater");
    }

    #[tokio::test]
    async fn the_model_summary_is_kept_for_the_body_it_read_and_the_title_only_for_a_new_item() {
        let mut f = fixture();
        let todo = f.todo.clone();
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        f.state
            .todos
            .write()
            .set_body(&todo, "a newer body", &crate::todo::Origin::user(), NOW + 5)
            .unwrap();
        let hash = crate::todo::body_hash("a newer body");
        let answer = ("New".to_string(), "Sum".to_string());
        let state_of = |f: &Fixture| {
            let store = f.state.todos.read();
            let item = store.item(&todo).unwrap();
            (
                item.title.clone(),
                item.summary.clone(),
                item.summary_stale(),
            )
        };
        assert!(state_of(&f).2, "the body moved since the summary");

        TodoComponent::title_ready(
            &mut f.state,
            &tx,
            &todo,
            None,
            "another body",
            Some(&answer),
        );
        assert_eq!(
            state_of(&f),
            ("Old title".into(), "old summary".into(), true)
        );

        TodoComponent::title_ready(&mut f.state, &tx, &todo, None, &hash, Some(&answer));
        assert_eq!(state_of(&f), ("Old title".into(), "Sum".into(), false));

        let events = |f: &Fixture| -> Vec<String> {
            f.state
                .todos
                .read()
                .log(&todo)
                .into_iter()
                .map(|e| e.text)
                .collect()
        };
        assert!(
            !events(&f)
                .iter()
                .any(|e| e == "summary edited" || e == "title edited"),
            "silent"
        );

        f.state
            .todos
            .write()
            .set_summary(&todo, "", &crate::todo::Origin::user(), NOW + 100)
            .unwrap();
        TodoComponent::title_ready(
            &mut f.state,
            &tx,
            &todo,
            Some("Other"),
            &hash,
            Some(&answer),
        );
        assert_eq!(state_of(&f).0, "Old title");
        f.state
            .todos
            .write()
            .set_summary(&todo, "", &crate::todo::Origin::user(), NOW + 200)
            .unwrap();
        TodoComponent::title_ready(
            &mut f.state,
            &tx,
            &todo,
            Some("Old title"),
            &hash,
            Some(&answer),
        );
        assert_eq!(state_of(&f), ("New".into(), "Sum".into(), false));
    }

    #[tokio::test]
    async fn a_failed_model_call_frees_the_item_for_the_next_refresh() {
        let mut f = fixture();
        let todo = f.todo.clone();
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        f.state.todo_summaries.insert(todo.clone());
        TodoComponent::title_ready(&mut f.state, &tx, &todo, None, "x", None);
        assert!(f.state.todo_summaries.is_empty());
    }

    #[test]
    fn a_body_edited_by_the_user_makes_the_summary_stale() {
        let mut f = fixture();
        let todo = f.todo.clone();
        let hash = crate::todo::body_hash(&f.state.todos.read().body(&todo));
        f.state
            .todos
            .write()
            .apply(
                &todo,
                &crate::todo::Changes {
                    summary: Some("kept"),
                    summary_of: Some(&hash),
                    silent: true,
                    ..crate::todo::Changes::default()
                },
                &crate::todo::Origin::agent(None),
                NOW + 10,
            )
            .unwrap();
        assert!(f.state.todos.read().stale_summaries().is_empty());
        TodoComponent::begin_edit(&mut f.state, f.id, TodoEditTarget::Body);
        type_text(&mut f.state, f.id, " more");
        assert!(TodoComponent::edit_event(&mut f.state, f.id, &enter()));
        assert_eq!(f.state.todos.read().stale_summaries(), [todo]);
    }

    #[test]
    fn the_fallback_title_is_the_first_non_empty_line_capped() {
        use crate::agent::turn::title::fallback_todo_title;
        assert_eq!(
            fallback_todo_title("\n  \n  Do the thing \nmore"),
            "Do the thing"
        );
        assert_eq!(fallback_todo_title(&"x".repeat(300)).chars().count(), 100);
        assert_eq!(fallback_todo_title("  \n"), "");
    }

    #[test]
    fn s_and_p_open_the_panel_on_the_todo_list_with_the_picker_for_this_item() {
        use crate::tui::modal::Modal;
        use crate::tui::modal::conversation_tree::state::TodoPending;
        use crate::tui::modal::conversation_tree::state::TreeMode;
        for key in ['s', 'p'] {
            let mut f = fixture();
            f.state.tree_mode = TreeMode::Conversations;
            TodoComponent::item_shortcut(&mut f.state, f.id, key);
            assert_eq!(f.state.modal, Some(Modal::ConversationTree));
            assert_eq!(f.state.tree_mode, TreeMode::Todo);
            assert_eq!(f.state.todo_view.list.selected.as_ref(), Some(&f.todo));
            // The fixture item is Todo, the second of Status::ALL, and P2, the third of
            // Priority::ALL: the picker must start on the item's current value.
            let at = match (key, &f.state.todo_view.pending) {
                ('s', Some(TodoPending::Status(at))) => *at,
                ('p', Some(TodoPending::Priority(at))) => *at,
                _ => panic!("{key} did not open its picker"),
            };
            assert_eq!(at, if key == 's' { 1 } else { 2 }, "{key}");
        }
    }

    #[test]
    fn s_opens_the_picker_on_an_item_under_a_collapsed_parent() {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        use crate::tui::modal::conversation_tree::ConversationTreeComponent;
        let mut f = fixture();
        let child = f
            .state
            .todos
            .write()
            .create(
                NOW + 60,
                &NewItem {
                    parent: Some(&f.todo),
                    title: "Child item",
                    summary: "",
                    body: "",
                    priority: Priority::P2,
                    priority_reason: None,
                },
                &Origin::user(),
            )
            .unwrap();
        f.state.todo_view.collapsed.insert(f.todo.clone());
        let id = TodoComponent::open(&mut f.state, child.clone());
        TodoComponent::item_shortcut(&mut f.state, id, 's');
        assert!(!f.state.todo_view.collapsed.contains(&f.todo));
        assert!(
            ConversationTreeComponent::todo_rows(&f.state)
                .iter()
                .any(|row| row.id == child)
        );
        assert_eq!(f.state.todo_view.list.selected.as_ref(), Some(&child));
    }

    #[test]
    fn i_opens_an_investigation_of_the_window_item() {
        let mut f = fixture();
        TodoComponent::item_shortcut(&mut f.state, f.id, 'i');
        assert!(
            f.state
                .discussions
                .values()
                .any(|d| { d.investigates.as_ref() == Some(&f.todo) && d.node.is_none() })
        );
    }

    /// The directory is returned so that it lives as long as the store that reads from it.
    fn handled(
        f: Fixture,
    ) -> (
        tempfile::TempDir,
        TodoComponent,
        crate::tui::test_support::GlobalDataForTests,
    ) {
        let mut component = TodoComponent::new(crate::tui::pane_component::pane_id(0));
        component.doc_origin = (0, GUTTER);
        component.doc_rows = f.state.todo_windows[&f.id]
            .layout
            .as_ref()
            .unwrap()
            .doc
            .len();
        component.doc_width = 60;
        let global_data = crate::tui::test_support::global_data(f.state);
        (f._dir, component, global_data)
    }

    fn send(
        component: &mut TodoComponent,
        global_data: &mut crate::tui::test_support::GlobalDataForTests,
        event: InputEvent,
    ) {
        component
            .handle_event(global_data, event, &mut HasFocus::default())
            .unwrap();
    }

    fn mouse(kind: MouseInputKind, row: usize, modifier: Option<ModifierKeysMask>) -> InputEvent {
        InputEvent::Mouse(MouseInput {
            kind,
            pos: vp_col((GUTTER + 1) as u16) + vp_row(row as u16),
            maybe_modifier_keys: modifier,
        })
    }

    #[tokio::test]
    async fn esc_on_a_todo_window_neither_closes_it_nor_is_swallowed() {
        let f = fixture();
        let id = f.id;
        let (_dir, mut component, mut global_data) = handled(f);
        let propagation = component
            .handle_event(&mut global_data, esc(), &mut HasFocus::default())
            .unwrap();
        assert_eq!(propagation, EventPropagation::Propagate);
        assert!(global_data.state.todo_windows.contains_key(&id));
    }

    #[tokio::test]
    async fn a_click_on_a_header_field_copies_it_and_flashes_it_but_not_the_title() {
        let f = fixture();
        let (todo, id) = (f.todo.clone(), f.id);
        let (id_at, title_row) = {
            let layout = f.state.todo_windows[&id].layout.as_ref().unwrap();
            let field = layout
                .fields
                .iter()
                .find(|field| field.value == todo.to_string())
                .expect("the id is a field");
            let (row, col, text) = field.pieces[0].clone();
            assert_eq!(
                col + text.len(),
                60,
                "the id is flush with the right edge of the card"
            );
            (
                (row, col),
                (0..layout.doc.len())
                    .find(|row| {
                        layout
                            .doc
                            .line(*row)
                            .is_some_and(|line| line.part == Some(TodoPart::Title))
                    })
                    .unwrap(),
            )
        };
        let (_dir, mut component, mut global_data) = handled(f);
        let click = |row: usize, col: usize| {
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::MouseDown(Button::Left),
                pos: vp_col((GUTTER + col) as u16) + vp_row(row as u16),
                maybe_modifier_keys: None,
            })
        };
        crate::util::clipboard::last();
        send(&mut component, &mut global_data, click(title_row, 1));
        assert_eq!(crate::util::clipboard::last(), None);
        assert!(component.drag.is_some(), "the title still starts a drag");
        component.cancel_drag(&mut global_data.state);
        send(
            &mut component,
            &mut global_data,
            click(id_at.0, id_at.1 + 2),
        );
        assert_eq!(crate::util::clipboard::last(), Some(todo.to_string()));
        assert!(global_data.state.todo_windows[&id].copied.is_some());
        assert!(component.drag.is_none());
    }

    #[test]
    fn the_header_card_holds_the_dates_the_id_and_the_status() {
        let f = fixture();
        let layout = f.state.todo_windows[&f.id].layout.as_ref().unwrap();
        let status = f.state.todos.read().item(&f.todo).unwrap().status;
        let values: Vec<&str> = layout
            .fields
            .iter()
            .map(|field| field.value.as_str())
            .collect();
        assert_eq!(
            values.len(),
            4,
            "created, updated, id and status: {values:?}"
        );
        assert!(values.contains(&status.as_str()), "{values:?}");
        let first = layout.fields[0].pieces[0].0;
        assert!(
            layout.doc.line(first).unwrap().bg.is_some(),
            "the card has its own background"
        );
    }

    #[test]
    fn starting_an_edit_ends_a_shift_drag_under_way() {
        let f = fixture();
        let (todo, id) = (f.todo.clone(), f.id);
        let title_row = {
            let layout = f.state.todo_windows[&id].layout.as_ref().unwrap();
            (0..layout.doc.len())
                .find(|row| {
                    layout
                        .doc
                        .line(*row)
                        .is_some_and(|line| line.part == Some(TodoPart::Title))
                })
                .unwrap()
        };
        let (_dir, mut component, mut global_data) = handled(f);
        let shift = ModifierKeysMask {
            shift_key_state: KeyState::Pressed,
            ctrl_key_state: KeyState::NotPressed,
            alt_key_state: KeyState::NotPressed,
        };
        send(
            &mut component,
            &mut global_data,
            mouse(
                MouseInputKind::MouseDown(Button::Left),
                title_row,
                Some(shift),
            ),
        );
        send(&mut component, &mut global_data, key(Key::Character('e')));
        assert!(global_data.state.todo_windows[&id].edit.is_some());
        assert!(!global_data.state.drag.active);
        let before = global_data
            .state
            .todo_highlights
            .get(&todo)
            .map(|highlights| highlights.part(TodoPart::Title).to_vec());
        send(
            &mut component,
            &mut global_data,
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::MouseDrag(Button::Left),
                pos: vp_col((GUTTER + 8) as u16) + vp_row(title_row as u16),
                maybe_modifier_keys: Some(shift),
            }),
        );
        let after = global_data
            .state
            .todo_highlights
            .get(&todo)
            .map(|highlights| highlights.part(TodoPart::Title).to_vec());
        assert_eq!(before, after);
    }

    #[test]
    fn n_and_capital_n_write_a_sub_item_after_and_before_the_window() {
        use crate::tui::pane_manager::Window;
        let f = fixture();
        let (todo, id) = (f.todo.clone(), f.id);
        let (_dir, mut component, mut global_data) = handled(f);
        let draft_beside = |global_data: &crate::tui::test_support::GlobalDataForTests| {
            let stack = &global_data.state.pane_manager.window_stack;
            let at = |window| stack.iter().position(|w| *w == window);
            let Some(Window::Todo(draft)) = global_data.state.pane_manager.focused_window() else {
                panic!("a draft window is focused");
            };
            assert_eq!(
                global_data.state.todo_drafts[&draft].parent.as_ref(),
                Some(&todo)
            );
            at(Window::Todo(draft)) > at(Window::Todo(id))
        };

        // The component finds its window by the slot it is drawn in.
        let surface = vp_width(200) + vp_height(24);
        global_data.state.pane_manager.relayout(surface);
        send(&mut component, &mut global_data, key(Key::Character('n')));
        assert!(draft_beside(&global_data), "n writes it after the window");

        global_data.state.pane_manager.set_focus(Window::Todo(id));
        global_data.state.pane_manager.relayout(surface);
        send(&mut component, &mut global_data, key(Key::Character('N')));
        assert!(!draft_beside(&global_data), "N writes it before the window");
    }

    #[test]
    fn a_click_between_the_two_ds_disarms_the_delete_and_a_hover_does_not() {
        let f = fixture();
        let seq = comment_seq(&f);
        let (todo, id) = (f.todo.clone(), f.id);
        let (_dir, mut component, mut global_data) = handled(f);
        global_data.state.todo_windows.get_mut(&id).unwrap().cursor = Block::Log(seq);
        let comment_there = |global_data: &crate::tui::test_support::GlobalDataForTests| {
            global_data
                .state
                .todos
                .read()
                .log(&todo)
                .iter()
                .any(|entry| entry.seq == seq)
        };

        send(&mut component, &mut global_data, key(Key::Character('d')));
        for kind in [
            MouseInputKind::MouseDown(Button::Left),
            MouseInputKind::MouseUp(Button::Left),
        ] {
            send(&mut component, &mut global_data, mouse(kind, 0, None));
        }
        global_data.state.todo_windows.get_mut(&id).unwrap().cursor = Block::Log(seq);
        send(&mut component, &mut global_data, key(Key::Character('d')));
        assert!(comment_there(&global_data));

        send(
            &mut component,
            &mut global_data,
            mouse(MouseInputKind::MouseMove, 0, None),
        );
        send(&mut component, &mut global_data, key(Key::Character('d')));
        assert!(!comment_there(&global_data));
    }
}
