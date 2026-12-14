#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) enum DragKind {
    /// A plain drag: a selection, copied when the button is released.
    Select,
    /// A Shift or Ctrl drag: adds to or removes from the highlights `node` had when the
    /// drag began.
    Highlight {
        modifier: crate::tui::selection::DragModifier,
        node: crate::conversation::NodeId,
        snapshot: Vec<(usize, usize)>,
    },
}

/// Whether `part` has lines in the document the window shows. The work log leaves it
/// without a byte of its text changing, once the node is done with its reply or a round
/// of it is dropped, and the offsets of a drag then name cells that are not painted.
pub(crate) fn part_is_on_screen(
    state: &crate::tui::state::AppState,
    discussion: &crate::tui::state::DiscussionState,
    part: crate::tui::selection::DocPart,
) -> bool {
    use crate::tui::selection::DocPart;
    match part {
        DocPart::WorkLog => {
            !discussion.shown_work_log().is_empty()
                && crate::tui::panes::discussion::status::work_log_shown(
                    &state.conversations.read(),
                    discussion,
                )
        }
        DocPart::Thinking => !discussion.thinking.is_empty(),
        DocPart::Prompt | DocPart::Reply => true,
    }
}

impl crate::tui::panes::discussion::DiscussionComponent {
    /// Starts a drag on the word under the mouse: a selection, or with Shift or Ctrl a
    /// change to the highlights of the node shown.
    pub(crate) fn begin_drag(
        &mut self,
        state: &mut crate::tui::state::AppState,
        mouse: &MouseInput,
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::DocPart;
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        let Some(id) = self.window_id(state) else {
            return;
        };
        let Some(discussion) = state.discussions.get(&id) else {
            return;
        };
        let Some((part, anchor)) = self.locate(state, discussion, id, mouse.pos) else {
            return;
        };
        let text = crate::tui::panes::discussion::document::part_text(discussion, part);
        let Some(word) = crate::tui::document::word_at(&text, anchor) else {
            return;
        };
        let (content_revision, shown_log_start) =
            (discussion.content_revision, discussion.shown_log_start());
        let laid_out = part_is_on_screen(state, discussion, part);
        let highlighted = discussion.node.as_ref();
        let kind = match (
            crate::tui::selection::drag_modifier_from_mouse(mouse),
            highlighted,
        ) {
            (Some(modifier), Some(node)) => {
                let refusal = if part == DocPart::WorkLog {
                    Some("the work log cannot be highlighted")
                } else if state.running_turns.contains_key(node) {
                    Some("highlights are available once the turn is done")
                } else {
                    None
                };
                if let Some(reason) = refusal {
                    if let Some(discussion) = state.discussions.get_mut(&id) {
                        discussion.notice = Some(reason.to_string());
                    }
                    return;
                }
                DragKind::Highlight {
                    modifier,
                    node: node.clone(),
                    snapshot: state
                        .discussion_highlights
                        .get(node)
                        .map(|highlights| highlights.part(part).to_vec())
                        .unwrap_or_default(),
                }
            }
            _ => {
                let point = |offset| SelPoint::Discussion { part, offset };
                state.text_selection = Some(TextSelection {
                    window: Window::Discussion(id),
                    start: point(word.0),
                    end: point(word.0),
                    click_anchor: Some(point(anchor)),
                    click_word: Some((point(word.0), point(word.1))),
                });
                DragKind::Select
            }
        };
        self.drag = Some(crate::tui::panes::discussion::Drag {
            window_id: id,
            kind,
            part,
            anchor,
            content_revision,
            shown_log_start,
            laid_out,
        });
        state.mouse_drag_active = true;
    }

    /// Ends the drag when the text it began in is no longer the one under it.
    fn drag_stands(&mut self, state: &mut crate::tui::state::AppState) -> bool {
        let unchanged = self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.still_stands(state));
        if !unchanged {
            self.cancel_drag(state);
        }
        unchanged
    }

    /// Extends the drag to the word under the mouse. A drag never leaves the text it
    /// began in: past it, it reaches that text's start or end.
    pub(crate) fn update_drag(&mut self, state: &mut crate::tui::state::AppState, pos: VPPos) {
        use crate::tui::selection::SelPoint;
        if !self.drag_stands(state) {
            return;
        }
        let Some(drag) = &self.drag else {
            return;
        };
        let (window_id, part, anchor) = (drag.window_id, drag.part, drag.anchor);
        let Some(discussion) = state.discussions.get(&window_id) else {
            return;
        };
        let text = crate::tui::panes::discussion::document::part_text(discussion, part);
        let cursor = self.locate(state, discussion, window_id, pos);
        let Some((lo, hi)) = crate::tui::document::drag_span(&text, part, anchor, cursor) else {
            return;
        };
        let Some(drag) = &self.drag else {
            return;
        };
        match &drag.kind {
            DragKind::Select => {
                if let Some(selection) = &mut state.text_selection {
                    selection.start = SelPoint::Discussion { part, offset: lo };
                    selection.end = SelPoint::Discussion { part, offset: hi };
                }
            }
            DragKind::Highlight {
                modifier,
                node,
                snapshot,
            } => {
                let ranges = crate::tui::document::dragged_ranges(*modifier, snapshot, lo, hi);
                let highlights = state.discussion_highlights.entry(node.clone()).or_default();
                let changed = highlights
                    .part_mut(part)
                    .filter(|current| **current != ranges)
                    .map(|current| *current = ranges)
                    .is_some();
                if highlights.is_empty() {
                    state.discussion_highlights.remove(node);
                }
                if changed {
                    state.mark_session_dirty();
                }
            }
        }
    }

    /// Ends the drag; the text a selection covers is copied to the clipboard, unless the
    /// text changed under it.
    pub(crate) fn end_drag(&mut self, state: &mut crate::tui::state::AppState) {
        if let Some(selected) = self.selected_text(state) {
            crate::util::clipboard::copy(selected);
        }
        self.cancel_drag(state);
    }

    /// The text a plain drag covers, when it still stands: the source text between its
    /// offsets, in the text the drag began in.
    pub(crate) fn selected_text(&self, state: &crate::tui::state::AppState) -> Option<String> {
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        let drag = self.drag.as_ref()?;
        if !matches!(drag.kind, DragKind::Select) || !drag.still_stands(state) {
            return None;
        }
        let (lo, hi) = match state.text_selection.as_ref()? {
            TextSelection {
                start: SelPoint::Discussion { offset: lo, .. },
                end: SelPoint::Discussion { offset: hi, .. },
                ..
            } => (*lo, *hi),
            _ => return None,
        };
        let text = crate::tui::panes::discussion::document::part_text(
            state.discussions.get(&drag.window_id)?,
            drag.part,
        );
        crate::tui::document::slice_of(&text, lo, hi)
    }
}
