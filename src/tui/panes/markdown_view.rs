//! What a window that shows one rendered markdown text shares: the mouse-to-offset lookup, a
//! word-precise drag that selects or edits highlights, and painting rows with their marks.
//! Offsets are bytes of the markdown source, never screen cells, so a selection and a
//! highlight outlive a resize and copy back as the markdown that was written.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) struct Source<'a> {
    pub(crate) window: crate::tui::pane_manager::Window,
    pub(crate) lines: &'a [crate::tui::widgets::markdown::MdLine],
    pub(crate) text: &'a str,
    pub(crate) scroll: usize,
    /// Changes whenever `text` does: a drag begun on an older one names offsets that may be
    /// wrong now.
    pub(crate) revision: u64,
}

enum DragKind {
    Select,
    Highlight {
        modifier: crate::tui::selection::DragModifier,
        snapshot: Vec<(usize, usize)>,
    },
}

struct Drag {
    kind: DragKind,
    anchor: usize,
    window: crate::tui::pane_manager::Window,
    revision: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct MouseOutcome {
    pub(crate) taken: bool,
    pub(crate) edited: Option<Vec<(usize, usize)>>,
    pub(crate) copied: Option<String>,
}

#[derive(Default)]
pub(crate) struct MarkdownView {
    origin: (usize, usize),
    rows: usize,
    width: usize,
    drag: Option<Drag>,
}

impl MarkdownView {
    pub(crate) fn set_geometry(&mut self, origin: VPPos, rows: usize, width: usize) {
        self.origin = (origin.row_index.as_usize(), origin.col_index.as_usize());
        self.rows = rows;
        self.width = width;
    }

    fn contains(&self, pos: VPPos) -> bool {
        let (row, col) = (pos.row_index.as_usize(), pos.col_index.as_usize());
        row >= self.origin.0
            && row < self.origin.0 + self.rows
            && col >= self.origin.1
            && col < self.origin.1 + self.width
    }

    pub(crate) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The source offset under `pos`. A row without text stands for the end of the text above
    /// it, or else the start of the text below; past the last row it is the end of the text.
    fn offset_at(&self, source: &Source<'_>, pos: VPPos) -> Option<usize> {
        let row = source.scroll + pos.row_index.as_usize().saturating_sub(self.origin.0);
        let col = pos.col_index.as_usize().saturating_sub(self.origin.1);
        let last = source.lines.len().checked_sub(1)?;
        let (row, col) = if row > last {
            (last, usize::MAX)
        } else {
            (row, col)
        };
        let has_text = |line: &&crate::tui::widgets::markdown::MdLine| {
            line.spans.iter().any(|span| span.src.is_some())
        };
        crate::tui::widgets::markdown::offset_at(&source.lines[row].spans, col)
            .or_else(|| {
                source.lines[..row]
                    .iter()
                    .rev()
                    .find(has_text)
                    .and_then(|line| {
                        crate::tui::widgets::markdown::offset_at(&line.spans, usize::MAX)
                    })
            })
            .or_else(|| {
                source.lines[row + 1..]
                    .iter()
                    .find(has_text)
                    .and_then(|line| crate::tui::widgets::markdown::offset_at(&line.spans, 0))
            })
    }

    /// `marks` are the highlights a Shift or Ctrl drag edits, `None` in a window without
    /// highlights.
    pub(crate) fn mouse(
        &mut self,
        selection: &mut Option<crate::tui::selection::TextSelection>,
        source: &Source<'_>,
        mouse: &MouseInput,
        marks: Option<&[(usize, usize)]>,
    ) -> MouseOutcome {
        match mouse.kind {
            MouseInputKind::MouseDown(Button::Left) if self.contains(mouse.pos) => MouseOutcome {
                taken: self.press(selection, source, mouse, marks),
                ..MouseOutcome::default()
            },
            MouseInputKind::MouseDrag(Button::Left) if self.dragging() => MouseOutcome {
                taken: true,
                edited: self.drag(selection, source, mouse.pos),
                copied: None,
            },
            MouseInputKind::MouseUp(Button::Left) if self.dragging() => MouseOutcome {
                taken: true,
                edited: None,
                copied: self.release(selection, source),
            },
            _ => MouseOutcome::default(),
        }
    }

    fn press(
        &mut self,
        selection: &mut Option<crate::tui::selection::TextSelection>,
        source: &Source<'_>,
        mouse: &MouseInput,
        marks: Option<&[(usize, usize)]>,
    ) -> bool {
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        let Some(anchor) = self.offset_at(source, mouse.pos) else {
            return false;
        };
        let Some(word) = crate::tui::document::word_at(source.text, anchor) else {
            return false;
        };
        let modifier = crate::tui::selection::drag_modifier_from_mouse(mouse);
        let kind = match (modifier, marks) {
            (Some(modifier), Some(marks)) => DragKind::Highlight {
                modifier,
                snapshot: marks.to_vec(),
            },
            _ => {
                let point = |offset| SelPoint::Markdown { offset };
                *selection = Some(TextSelection {
                    window: source.window,
                    start: point(word.0),
                    end: point(word.0),
                    click_anchor: None,
                    click_word: None,
                });
                DragKind::Select
            }
        };
        self.drag = Some(Drag {
            kind,
            anchor,
            window: source.window,
            revision: source.revision,
        });
        true
    }

    fn drag(
        &mut self,
        selection: &mut Option<crate::tui::selection::TextSelection>,
        source: &Source<'_>,
        pos: VPPos,
    ) -> Option<Vec<(usize, usize)>> {
        use crate::tui::selection::SelPoint;
        let drag = self.drag.as_ref()?;
        if drag.window != source.window || drag.revision != source.revision {
            self.cancel(selection);
            return None;
        }
        let cursor = self.offset_at(source, pos).map(|offset| ((), offset));
        let (lo, hi) = crate::tui::document::drag_span(source.text, (), drag.anchor, cursor)?;
        match &drag.kind {
            DragKind::Select => {
                if let Some(selection) = selection {
                    selection.start = SelPoint::Markdown { offset: lo };
                    selection.end = SelPoint::Markdown { offset: hi };
                }
                None
            }
            DragKind::Highlight { modifier, snapshot } => Some(
                crate::tui::document::dragged_ranges(*modifier, snapshot, lo, hi),
            ),
        }
    }

    fn release(
        &mut self,
        selection: &mut Option<crate::tui::selection::TextSelection>,
        source: &Source<'_>,
    ) -> Option<String> {
        let drag = self.drag.take()?;
        let selected = Self::selected(selection, source)
            .filter(|_| matches!(drag.kind, DragKind::Select) && drag.revision == source.revision)
            .and_then(|(lo, hi)| crate::tui::document::slice_of(source.text, lo, hi));
        *selection = None;
        selected
    }

    pub(crate) fn cancel(&mut self, selection: &mut Option<crate::tui::selection::TextSelection>) {
        if self.drag.take().is_some() {
            *selection = None;
        }
    }

    pub(crate) fn selected(
        selection: &Option<crate::tui::selection::TextSelection>,
        source: &Source<'_>,
    ) -> Option<(usize, usize)> {
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        match selection {
            Some(TextSelection {
                window,
                start: SelPoint::Markdown { offset: start },
                end: SelPoint::Markdown { offset: end },
                ..
            }) if *window == source.window => Some((*start.min(end), *start.max(end))),
            _ => None,
        }
    }
}

pub(crate) struct Paint<'a> {
    pub(crate) origin: VPPos,
    pub(crate) rows: usize,
    pub(crate) width: usize,
    pub(crate) scroll: usize,
    pub(crate) lines: &'a [crate::tui::widgets::markdown::MdLine],
    pub(crate) fg: crate::tui::theme::Color,
    pub(crate) bg: crate::tui::theme::Color,
    pub(crate) selection: Option<(usize, usize)>,
    pub(crate) selection_bg: crate::tui::theme::Color,
    pub(crate) highlights: &'a [(usize, usize)],
    pub(crate) highlight_bg: crate::tui::theme::Color,
}

pub(crate) fn paint(ops: &mut RenderOpIRVec, paint: &Paint<'_>) {
    use crate::tui::widgets::markdown::Marks;
    // A selection in progress hides the highlights, as it does in the source view.
    let marks = match &paint.selection {
        Some(range) => Marks {
            ranges: std::slice::from_ref(range),
            bg: paint.selection_bg,
            keep_fg: false,
        },
        None => Marks {
            ranges: paint.highlights,
            bg: paint.highlight_bg,
            keep_fg: true,
        },
    };
    for row in 0..paint.rows {
        let line = paint.lines.get(paint.scroll + row);
        crate::tui::widgets::markdown::paint_row(
            ops,
            paint.origin,
            row,
            line.map_or(&[][..], |line| &line.spans),
            &crate::tui::widgets::markdown::RowColors {
                fg: paint.fg,
                bg: line.and_then(|line| line.bg).unwrap_or(paint.bg),
            },
            &marks,
            paint.width,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(row: u16, col: u16) -> VPPos {
        vp_col(col) + vp_row(row)
    }

    fn mouse(kind: MouseInputKind, row: u16, col: u16, shift: bool) -> MouseInput {
        MouseInput {
            pos: at(row, col),
            kind,
            maybe_modifier_keys: shift.then(|| ModifierKeysMask::new().with_shift()),
        }
    }

    #[test]
    fn a_shift_drag_answers_the_ranges_and_a_blank_row_stands_for_the_text_above() {
        use crate::tui::pane_manager::Window;
        let theme = crate::tui::theme::HelixTheme::bundled_default();
        let text = "alpha beta\n\ngamma delta";
        let lines = crate::tui::widgets::markdown::render(text, &theme, 40);
        let source = Source {
            window: Window::Report(0),
            lines: &lines,
            text,
            scroll: 0,
            revision: 0,
        };
        let mut view = MarkdownView::default();
        view.set_geometry(at(0, 0), 10, 40);
        let mut selection = None;

        assert_eq!(view.offset_at(&source, at(1, 0)), Some(9));
        assert!(view.press(
            &mut selection,
            &source,
            &mouse(MouseInputKind::MouseDown(Button::Left), 0, 6, true),
            Some(&[]),
        ));
        assert!(selection.is_none(), "a highlight drag selects nothing");
        let ranges = view.drag(&mut selection, &source, at(2, 2));
        assert_eq!(ranges, Some(vec![(6, 17)]));
        assert_eq!(view.release(&mut selection, &source), None);
        assert!(!view.dragging());
    }

    #[test]
    fn a_drag_begun_on_an_older_text_is_dropped() {
        use crate::tui::pane_manager::Window;
        let theme = crate::tui::theme::HelixTheme::bundled_default();
        let text = "alpha beta";
        let lines = crate::tui::widgets::markdown::render(text, &theme, 40);
        let source = |revision| Source {
            window: Window::Report(0),
            lines: &lines,
            text,
            scroll: 0,
            revision,
        };
        let mut view = MarkdownView::default();
        view.set_geometry(at(0, 0), 10, 40);
        let mut selection = None;
        assert!(view.press(
            &mut selection,
            &source(1),
            &mouse(MouseInputKind::MouseDown(Button::Left), 0, 0, false),
            None,
        ));
        assert!(selection.is_some());

        view.drag(&mut selection, &source(2), at(0, 7));
        assert!(!view.dragging());
        assert!(selection.is_none());
    }

    #[test]
    fn a_drag_does_not_follow_its_slot_to_another_window() {
        use crate::tui::pane_manager::Window;
        let theme = crate::tui::theme::HelixTheme::bundled_default();
        let text = "alpha beta";
        let lines = crate::tui::widgets::markdown::render(text, &theme, 40);
        let source = |window| Source {
            window,
            lines: &lines,
            text,
            scroll: 0,
            revision: 0,
        };
        let mut view = MarkdownView::default();
        view.set_geometry(at(0, 0), 10, 40);
        let mut selection = None;
        assert!(view.press(
            &mut selection,
            &source(Window::Report(0)),
            &mouse(MouseInputKind::MouseDown(Button::Left), 0, 0, false),
            None,
        ));

        assert_eq!(
            view.drag(&mut selection, &source(Window::Report(1)), at(0, 7)),
            None
        );
        assert!(!view.dragging());
    }
}
