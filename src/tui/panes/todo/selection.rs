//! Mouse selection and highlights in a todo window, the counterpart of the conversation
//! window's: byte ranges into the source text of one part, never screen cells.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) enum DragKind {
    /// A plain drag: a selection, copied when the button is released.
    Select,
    /// A Shift or Ctrl drag: adds to or removes from the highlights `todo` had when the
    /// drag began.
    Highlight {
        modifier: crate::tui::selection::DragModifier,
        snapshot: Vec<(usize, usize)>,
    },
}

/// A mouse drag over the document, from the word under the first click.
pub(crate) struct Drag {
    pub(crate) window_id: usize,
    pub(crate) todo: crate::todo::TodoId,
    pub(crate) kind: DragKind,
    pub(crate) part: crate::tui::selection::TodoPart,
    /// Byte offset under the click.
    pub(crate) anchor: usize,
    /// The revision of the list when the drag began: any change to it may have rewritten
    /// the text the offsets name.
    pub(crate) revision: u64,
}

impl Drag {
    fn still_stands(&self, state: &crate::tui::state::AppState) -> bool {
        state.todos.read().revision() == self.revision
            && state.todo_windows.contains_key(&self.window_id)
    }
}

impl crate::tui::panes::todo::TodoComponent {
    /// Starts a drag on the word under the mouse: a selection, or with Shift or Ctrl a
    /// change to the highlights of the item shown. The block under the mouse becomes the
    /// block cursor either way.
    pub(crate) fn begin_drag(
        &mut self,
        state: &mut crate::tui::state::AppState,
        mouse: &MouseInput,
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        let Some(id) = self.window_id(state) else {
            return;
        };
        if let Some(block) = self.block_under(state, id, mouse.pos)
            && let Some(shown) = state.todo_windows.get_mut(&id)
        {
            shown.cursor = block;
        }
        let Some(shown) = state.todo_windows.get(&id) else {
            return;
        };
        let Some((part, anchor)) = self.locate(state, id, mouse.pos) else {
            return;
        };
        let todo = shown.todo.clone();
        let Some(text) = shown
            .layout
            .as_ref()
            .and_then(|layout| layout.text(part))
            .map(str::to_string)
        else {
            return;
        };
        let Some(word) = crate::tui::document::word_at(&text, anchor) else {
            return;
        };
        let kind = match crate::tui::selection::drag_modifier_from_mouse(mouse) {
            Some(modifier) => DragKind::Highlight {
                modifier,
                snapshot: state
                    .todo_highlights
                    .get(&todo)
                    .map(|highlights| highlights.part(part).to_vec())
                    .unwrap_or_default(),
            },
            None => {
                let point = |offset| SelPoint::Todo { part, offset };
                state.text_selection = Some(TextSelection {
                    window: Window::Todo(id),
                    start: point(word.0),
                    end: point(word.0),
                    click_anchor: Some(point(anchor)),
                    click_word: Some((point(word.0), point(word.1))),
                });
                DragKind::Select
            }
        };
        self.drag = Some(Drag {
            window_id: id,
            todo,
            kind,
            part,
            anchor,
            revision: state.todos.read().revision(),
        });
        state.mouse_drag_active = true;
    }

    /// Extends the drag to the word under the mouse. A drag never leaves the text it
    /// began in: past it, it reaches that text's start or end.
    pub(crate) fn update_drag(&mut self, state: &mut crate::tui::state::AppState, pos: VPPos) {
        use crate::tui::selection::SelPoint;
        let Some(drag) = &self.drag else {
            return;
        };
        if !drag.still_stands(state) {
            self.cancel_drag(state);
            return;
        }
        let (window_id, part, anchor) = (drag.window_id, drag.part, drag.anchor);
        let Some(text) = state
            .todo_windows
            .get(&window_id)
            .and_then(|shown| shown.layout.as_ref())
            .and_then(|layout| layout.text(part))
            .map(str::to_string)
        else {
            return;
        };
        let cursor = self.locate(state, window_id, pos);
        let Some((lo, hi)) = crate::tui::document::drag_span(&text, part, anchor, cursor) else {
            return;
        };
        let Some(drag) = &self.drag else {
            return;
        };
        match &drag.kind {
            DragKind::Select => {
                if let Some(selection) = &mut state.text_selection {
                    selection.start = SelPoint::Todo { part, offset: lo };
                    selection.end = SelPoint::Todo { part, offset: hi };
                }
            }
            DragKind::Highlight { modifier, snapshot } => {
                let ranges = crate::tui::document::dragged_ranges(*modifier, snapshot, lo, hi);
                let todo = drag.todo.clone();
                let highlights = state.todo_highlights.entry(todo.clone()).or_default();
                let changed = highlights.part(part) != ranges.as_slice();
                highlights.set(part, ranges, &text);
                if highlights.is_empty() {
                    state.todo_highlights.remove(&todo);
                }
                if changed {
                    state.mark_session_dirty();
                }
            }
        }
    }

    /// Ends the drag; the text a selection covers is copied to the clipboard.
    pub(crate) fn end_drag(&mut self, state: &mut crate::tui::state::AppState) {
        if let Some(selected) = self.selected_text(state) {
            crate::util::clipboard::copy(selected);
        }
        self.cancel_drag(state);
    }

    /// The text a plain drag covers, when it still stands.
    pub(crate) fn selected_text(&self, state: &crate::tui::state::AppState) -> Option<String> {
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        let drag = self.drag.as_ref()?;
        if !matches!(drag.kind, DragKind::Select) || !drag.still_stands(state) {
            return None;
        }
        let (lo, hi) = match state.text_selection.as_ref()? {
            TextSelection {
                start: SelPoint::Todo { offset: lo, .. },
                end: SelPoint::Todo { offset: hi, .. },
                ..
            } => (*lo, *hi),
            _ => return None,
        };
        let text = state
            .todo_windows
            .get(&drag.window_id)?
            .layout
            .as_ref()?
            .text(drag.part)?;
        crate::tui::document::slice_of(text, lo, hi)
    }
}
