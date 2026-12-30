//! The one text selection of the application: which window it is in and the points it
//! spans, shared by the file preview, the terminal, the Discussion and the rendered markdown
//! windows.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// One of the texts a Discussion window shows, in the order it shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocPart {
    Prompt,
    WorkLog,
    Thinking,
    Reply,
}

/// One of the texts a Todo window shows: the item's own fields, or one entry of its log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TodoPart {
    Title,
    Body,
    Log(u32),
}

/// A point in a window's content used as a text-selection anchor or endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelPoint {
    /// Point inside a file preview.
    Preview {
        /// Byte offset in the file's content.
        offset: usize,
    },
    /// Point inside a terminal pane viewport.
    Terminal {
        /// Zero-based row within the visible terminal viewport.
        viewport_row: usize,
        /// Zero-based column within that row.
        col: usize,
    },
    /// Point inside a Discussion window.
    Discussion {
        /// Text the point lies in.
        part: DocPart,
        /// Byte offset within that text.
        offset: usize,
    },
    /// Point inside a rendered markdown text: a report, or a markdown file's rendered view.
    Markdown {
        /// Byte offset in the markdown source.
        offset: usize,
    },
    /// Point inside a Todo window.
    Todo {
        /// Text the point lies in.
        part: TodoPart,
        /// Byte offset within that text.
        offset: usize,
    },
}

/// Active text selection within a single window.
#[derive(Clone, Debug)]
pub struct TextSelection {
    /// Window that owns this selection.
    pub window: crate::tui::pane_manager::Window,
    /// Selection start point.
    pub start: SelPoint,
    /// Selection end point.
    pub end: SelPoint,
    /// Point where the current click/drag sequence began.
    pub click_anchor: Option<SelPoint>,
    /// Word boundary pair detected from a single click.
    pub click_word: Option<(SelPoint, SelPoint)>,
}

impl TextSelection {
    /// Returns false where words do not apply, and the caller then extends by character.
    pub(crate) fn extend_word_drag(
        &mut self,
        word_under: impl FnOnce(SelPoint) -> Option<(bool, (SelPoint, SelPoint))>,
    ) -> bool {
        let (Some(anchor), Some((word_start, word_end))) = (self.click_anchor, self.click_word)
        else {
            return false;
        };
        let Some((forward, (start, end))) = word_under(anchor) else {
            return false;
        };
        (self.start, self.end) = if forward {
            (word_start, end)
        } else {
            (start, word_end)
        };
        true
    }
}

/// A drag that moves a highlight range rather than selecting text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragModifier {
    /// Adds the dragged range to the highlights.
    Shift,
    /// Removes the dragged range from the highlights.
    Ctrl,
}

/// What a drag over a document does: select its words, or change the highlights `owner` (the
/// node or the todo item shown) had when the drag began.
pub(crate) enum DragKind<K> {
    /// A plain drag: a selection, copied when the button is released.
    Select,
    /// A Shift or Ctrl drag: adds to or removes from `snapshot`.
    Highlight {
        modifier: DragModifier,
        owner: K,
        snapshot: Vec<(usize, usize)>,
    },
}

impl<K> DragKind<K> {
    /// Ends the drag; a selection goes with it, highlights already changed stay.
    pub(crate) fn cancel(&self, state: &mut crate::tui::state::AppState) {
        if matches!(self, Self::Select) {
            state.text_selection = None;
        }
        state.drag.active = false;
    }
}

/// The modifier a mouse event carries, when it carries exactly one of the two that mark.
pub(crate) fn drag_modifier_from_mouse(mouse: &MouseInput) -> Option<DragModifier> {
    let mask = mouse.maybe_modifier_keys?;
    let shift = mask.shift_key_state == KeyState::Pressed;
    let ctrl = mask.ctrl_key_state == KeyState::Pressed;
    let alt = mask.alt_key_state == KeyState::Pressed;
    if alt {
        return None;
    }
    match (shift, ctrl) {
        (true, false) => Some(DragModifier::Shift),
        (false, true) => Some(DragModifier::Ctrl),
        _ => None,
    }
}

/// The text a selection covers in a window other than a terminal.
pub(crate) fn text_of(
    state: &crate::tui::state::AppState,
    selection: &crate::tui::selection::TextSelection,
) -> Option<String> {
    use crate::tui::pane_manager::Window;
    let ordered = |a: usize, b: usize| (a.min(b), a.max(b));
    match (selection.window, selection.start, selection.end) {
        (
            Window::FilePreview(key),
            SelPoint::Preview { offset: start },
            SelPoint::Preview { offset: end },
        ) => state.files.load().get(key.0).and_then(|file| {
            let data = file.data.read();
            let (lo, hi) = ordered(start, end);
            let (first, last) = (data.line_of(lo), data.line_of(hi));
            // A drag across lines selects them whole, as the preview paints it.
            let (lo, hi) = match first == last {
                true => (lo, hi),
                false => (data.line_bounds(first).0, data.line_bounds(last).1),
            };
            data.extract_text(lo, hi)
        }),
        (
            Window::FilePreview(key),
            SelPoint::Markdown { offset: start },
            SelPoint::Markdown { offset: end },
        ) => state
            .files
            .load()
            .get(key.0)
            .and_then(|file| file.data.read().extract_text(start, end)),
        (
            Window::Report(id),
            SelPoint::Markdown { offset: start },
            SelPoint::Markdown { offset: end },
        ) => state.reports.get(&id).and_then(|report| {
            let (lo, hi) = ordered(start, end);
            crate::tui::document::slice_of(&report.markdown, lo, hi)
        }),
        (
            Window::GitLog(id),
            SelPoint::Markdown { offset: start },
            SelPoint::Markdown { offset: end },
        ) => crate::tui::panes::git_log::GitLogPaneComponent::selected_body(state, id).and_then(
            |(_, body)| {
                let (lo, hi) = ordered(start, end);
                crate::tui::document::slice_of(&body, lo, hi)
            },
        ),
        (
            Window::Discussion(id),
            SelPoint::Discussion {
                part,
                offset: start,
            },
            SelPoint::Discussion {
                part: end_part,
                offset: end,
            },
        ) if part == end_part => state.discussions.get(&id).and_then(|discussion| {
            let (lo, hi) = ordered(start, end);
            let text = crate::tui::panes::discussion::document::part_text(discussion, part);
            crate::tui::document::slice_of(&text, lo, hi)
        }),
        (
            Window::Todo(id),
            SelPoint::Todo {
                part,
                offset: start,
            },
            SelPoint::Todo {
                part: end_part,
                offset: end,
            },
        ) if part == end_part => state
            .todo_windows
            .get(&id)
            .and_then(|window| window.layout.as_ref())
            .and_then(|layout| layout.text(part))
            .and_then(|text| {
                let (lo, hi) = ordered(start, end);
                crate::tui::document::slice_of(text, lo, hi)
            }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview_selection(content: &str, start: usize, end: usize) -> Option<String> {
        use crate::loader::FileKey;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, content).unwrap();
        let file =
            crate::loader::LoadedFile::load(camino::Utf8PathBuf::from_path_buf(path).unwrap())
                .unwrap();
        let state =
            AppState::for_test_with_files(vec![file], camino::Utf8PathBuf::from("/tmp/nowhere"));
        text_of(
            &state,
            &TextSelection {
                window: Window::FilePreview(FileKey(0)),
                start: SelPoint::Preview { offset: start },
                end: SelPoint::Preview { offset: end },
                click_anchor: None,
                click_word: None,
            },
        )
    }

    #[test]
    fn a_preview_selection_past_the_first_line_reads_its_own_bytes() {
        let content = "alpha\nbeta\ngamma delta\n";
        let gamma = content.find("gamma").unwrap();
        assert_eq!(
            preview_selection(content, gamma + 5, gamma).as_deref(),
            Some("gamma")
        );
    }

    #[test]
    fn a_preview_selection_across_lines_reads_them_whole() {
        let content = "alpha\nbeta\ngamma delta\nomega\n";
        let delta = content.find("delta").unwrap();
        assert_eq!(
            preview_selection(content, 8, delta).as_deref(),
            Some("beta\ngamma delta")
        );
    }

    #[test]
    fn a_drag_marks_with_exactly_one_modifier() {
        let with = |shift: KeyState, ctrl: KeyState, alt: KeyState| MouseInput {
            kind: r3bl_tui::MouseInputKind::MouseDrag(r3bl_tui::Button::Left),
            pos: r3bl_tui::VPPos::default(),
            maybe_modifier_keys: Some(ModifierKeysMask {
                shift_key_state: shift,
                ctrl_key_state: ctrl,
                alt_key_state: alt,
            }),
        };
        let (on, off) = (KeyState::Pressed, KeyState::NotPressed);
        assert_eq!(
            drag_modifier_from_mouse(&with(on, off, off)),
            Some(DragModifier::Shift)
        );
        assert_eq!(
            drag_modifier_from_mouse(&with(off, on, off)),
            Some(DragModifier::Ctrl)
        );
        assert_eq!(drag_modifier_from_mouse(&with(on, on, off)), None);
        assert_eq!(drag_modifier_from_mouse(&with(on, off, on)), None);
        assert_eq!(drag_modifier_from_mouse(&with(off, off, off)), None);
        assert_eq!(
            drag_modifier_from_mouse(&MouseInput {
                kind: r3bl_tui::MouseInputKind::MouseDrag(r3bl_tui::Button::Left),
                pos: r3bl_tui::VPPos::default(),
                maybe_modifier_keys: None,
            }),
            None
        );
    }
}
