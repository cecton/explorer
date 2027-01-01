//! The wrapped lines of a window's texts, and the helpers that turn a screen position into
//! an offset in one of them. Shared by every window that shows a list of texts, so that
//! selection and highlights work the same in each: `P` names the text a line belongs to.

#[derive(Clone)]
pub(crate) struct DocLine<P> {
    /// Text the line shows a piece of; `None` for the blank line between two of them.
    pub(crate) part: Option<P>,
    /// Each span's `src` is a byte offset in the text of `part`.
    pub(crate) spans: Vec<crate::tui::widgets::markdown::Span>,
    /// Set on code block lines, painted instead of the surrounding background.
    pub(crate) bg: Option<crate::tui::theme::Color>,
}

/// The document of one window: the wrapped lines of each section, in the order the window
/// shows them. Each section is laid out on its own, so a window re-wraps what changed and
/// leaves the rest of the document alone.
#[derive(Clone)]
pub(crate) struct Doc<P> {
    sections: Vec<Vec<DocLine<P>>>,
    /// Row the lines of each section start at.
    starts: Vec<usize>,
    rows: usize,
}

impl<P> Default for Doc<P> {
    fn default() -> Self {
        Self {
            sections: Vec::new(),
            starts: Vec::new(),
            rows: 0,
        }
    }
}

impl<P> Doc<P> {
    pub(crate) fn len(&self) -> usize {
        self.rows
    }

    /// The lines of section `index`, to be laid out again. [`Doc::refresh`] must follow.
    pub(crate) fn section_mut(&mut self, index: usize) -> &mut Vec<DocLine<P>> {
        if index >= self.sections.len() {
            self.sections.resize_with(index + 1, Vec::new);
        }
        &mut self.sections[index]
    }

    pub(crate) fn refresh(&mut self) {
        self.starts.clear();
        let mut at = 0;
        for section in &self.sections {
            self.starts.push(at);
            at += section.len();
        }
        self.rows = at;
    }

    /// Row the lines of section `index` start at; past the last section, the end.
    pub(crate) fn section_start(&self, index: usize) -> usize {
        self.starts.get(index).copied().unwrap_or(self.rows)
    }

    /// The line at `row` of the document.
    pub(crate) fn line(&self, row: usize) -> Option<&DocLine<P>> {
        // An empty section shares the next one's start, so the last section starting at
        // or before `row` is the one that can hold it.
        let index = self
            .starts
            .partition_point(|start| *start <= row)
            .checked_sub(1)?;
        self.sections[index].get(row - self.starts[index])
    }

    #[cfg(test)]
    pub(crate) fn from_sections(sections: Vec<Vec<DocLine<P>>>) -> Self {
        let mut doc = Self {
            sections,
            ..Self::default()
        };
        doc.refresh();
        doc
    }
}

/// Wraps `text` into the lines of `part`, whose source offsets start at `base`.
pub(crate) fn push_wrapped<P: Copy>(
    lines: &mut Vec<DocLine<P>>,
    text: &str,
    base: usize,
    width: usize,
    part: P,
    fg: crate::tui::theme::Color,
) {
    use crate::tui::widgets::markdown::InlineStyle;
    let style = InlineStyle::plain(fg);
    for (start, text) in crate::tui::widgets::text_layout::wrap(text, width) {
        let mut spans = Vec::new();
        crate::tui::widgets::markdown::push_typed(&mut spans, text, style, Some(base + start));
        lines.push(DocLine {
            part: Some(part),
            spans,
            bg: None,
        });
    }
}

pub(crate) fn blank_line<P>() -> DocLine<P> {
    DocLine {
        part: None,
        spans: Vec::new(),
        bg: None,
    }
}

pub(crate) fn ends_with_blank<P>(lines: &[DocLine<P>]) -> bool {
    lines.last().is_some_and(|line| line.part.is_none())
}

/// The text and source offset under `row` and `col` of the document. A row without
/// text (blank line, rule) stands for the end of the text above it, or else the start
/// of the text below.
pub(crate) fn locate<P: Copy>(doc: &Doc<P>, row: usize, col: usize) -> Option<(P, usize)> {
    locate_in(
        doc.len(),
        row,
        col,
        |row| doc.line(row),
        |line| !line.spans.is_empty(),
        |line, col| {
            Some((
                line.part?,
                crate::tui::widgets::markdown::offset_at(&line.spans, col)?,
            ))
        },
    )
}

/// What `at` reads under `row` and `col` of `len` rows, `line` reading a row and `shows_text`
/// telling a row with text. A row without text stands for the end of the nearest text above
/// it, or else the start of the one below; past the last row is the end of the last one.
pub(crate) fn locate_in<'a, L: 'a, T>(
    len: usize,
    row: usize,
    col: usize,
    line: impl Fn(usize) -> Option<&'a L>,
    shows_text: impl Fn(&L) -> bool,
    at: impl Fn(&L, usize) -> Option<T>,
) -> Option<T> {
    let last = len.checked_sub(1)?;
    let (row, col) = if row > last {
        (last, usize::MAX)
    } else {
        (row, col)
    };
    let text = |row| line(row).filter(|line| shows_text(line));
    at(line(row)?, col)
        .or_else(|| {
            (0..row)
                .rev()
                .find_map(text)
                .and_then(|line| at(line, usize::MAX))
        })
        .or_else(|| (row + 1..len).find_map(text).and_then(|line| at(line, 0)))
}

/// The word under a click at byte `anchor` of `text`, or `None` when the click is past
/// the text or inside a character.
pub(crate) fn word_at(text: &str, anchor: usize) -> Option<(usize, usize)> {
    if anchor >= text.len() || !text.is_char_boundary(anchor) {
        return None;
    }
    Some(crate::util::text::word_bounds(text, anchor))
}

/// The range a drag covers now, in the text it began in: `anchor` is where it began and
/// `cursor` the text and offset under the mouse. A drag never leaves its text: past it,
/// it reaches that text's start or end. `None` leaves the drag as it was.
pub(crate) fn drag_span<P: Ord + Copy>(
    text: &str,
    part: P,
    anchor: usize,
    cursor: Option<(P, usize)>,
) -> Option<(usize, usize)> {
    // Found again on each move: the word under the click grows as a turn appends.
    let word = crate::util::text::word_bounds(text, anchor);
    match cursor? {
        (cursor_part, cursor) if cursor_part == part => {
            if cursor >= text.len() || !text.is_char_boundary(cursor) {
                return None;
            }
            Some(crate::util::text::drag_range(text, anchor, word, cursor))
        }
        (cursor_part, _) if cursor_part < part => Some((0, word.1)),
        _ => Some((word.0, text.len())),
    }
}

pub(crate) fn dragged_ranges(
    modifier: crate::tui::selection::DragModifier,
    snapshot: &[(usize, usize)],
    lo: usize,
    hi: usize,
) -> Vec<(usize, usize)> {
    use crate::tui::selection::DragModifier;
    match modifier {
        DragModifier::Shift => add_range(snapshot, lo, hi),
        DragModifier::Ctrl => remove_range(snapshot, lo, hi),
    }
}

pub(crate) fn slice_of(text: &str, lo: usize, hi: usize) -> Option<String> {
    text.get(lo..hi)
        .filter(|selected| !selected.is_empty())
        .map(str::to_string)
}

/// `ranges` with `lo..hi` added, overlapping and touching ranges merged.
pub(crate) fn add_range(ranges: &[(usize, usize)], lo: usize, hi: usize) -> Vec<(usize, usize)> {
    let mut all = ranges.to_vec();
    all.push((lo, hi));
    all.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(all.len());
    for (start, end) in all {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// `ranges` with `lo..hi` removed, splitting the ranges it cuts through.
pub(crate) fn remove_range(ranges: &[(usize, usize)], lo: usize, hi: usize) -> Vec<(usize, usize)> {
    let mut kept = Vec::with_capacity(ranges.len() + 1);
    for &(start, end) in ranges {
        if start < lo.min(end) {
            kept.push((start, lo.min(end)));
        }
        if hi.max(start) < end {
            kept.push((hi.max(start), end));
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Part {
        A,
        B,
        C,
    }

    fn line(part: Option<Part>, text: &str, src: usize) -> DocLine<Part> {
        let spans = if text.is_empty() {
            Vec::new()
        } else {
            vec![crate::tui::widgets::markdown::Span {
                src: Some(src),
                ..crate::tui::widgets::markdown::Span::plain(
                    text,
                    crate::tui::theme::Color::from_u8(0, 0, 0),
                )
            }]
        };
        DocLine {
            part,
            spans,
            bg: None,
        }
    }

    #[test]
    fn locate_crosses_the_boundaries_of_any_number_of_sections() {
        let doc = Doc::from_sections(vec![
            vec![line(Some(Part::A), "aa", 0), line(None, "", 0)],
            Vec::new(),
            vec![line(Some(Part::B), "bb", 0), line(None, "", 0)],
            vec![line(Some(Part::C), "cc", 4), line(None, "", 0)],
        ]);
        assert_eq!(doc.len(), 6);
        assert_eq!(locate(&doc, 0, 1), Some((Part::A, 1)));
        assert_eq!(locate(&doc, 1, 0), Some((Part::A, 1)));
        assert_eq!(locate(&doc, 2, 1), Some((Part::B, 1)));
        assert_eq!(locate(&doc, 4, 0), Some((Part::C, 4)));
        assert_eq!(locate(&doc, 99, 0), Some((Part::C, 5)));
        assert_eq!(locate(&Doc::<Part>::default(), 0, 0), None);
    }

    #[test]
    fn sections_grow_with_the_document() {
        let mut doc = Doc::<Part>::default();
        doc.section_mut(2).push(line(Some(Part::B), "bb", 0));
        doc.refresh();
        assert_eq!(doc.len(), 1);
        assert!(doc.line(0).is_some());
        doc.section_mut(0).push(line(Some(Part::A), "aa", 0));
        doc.refresh();
        assert_eq!(doc.len(), 2);
        assert_eq!(doc.line(0).and_then(|line| line.part), Some(Part::A));
    }

    #[test]
    fn a_drag_stays_in_its_text_and_reaches_its_ends() {
        let text = "alpha beta gamma";
        assert_eq!(drag_span(text, 1, 6, Some((1, 12))), Some((6, 16)));
        assert_eq!(drag_span(text, 1, 6, Some((0, 3))), Some((0, 10)));
        assert_eq!(drag_span(text, 1, 6, Some((2, 0))), Some((6, 16)));
        assert_eq!(drag_span(text, 1, 6, Some((1, 16))), None);
        assert_eq!(drag_span(text, 1, 6, None), None);
        assert_eq!(word_at(text, 7), Some((6, 10)));
        assert_eq!(word_at(text, 16), None);
        assert_eq!(slice_of(text, 6, 10).as_deref(), Some("beta"));
        assert_eq!(slice_of(text, 6, 6), None);
    }

    #[test]
    fn add_range_merges_overlapping_and_touching_ranges() {
        assert_eq!(add_range(&[], 3, 6), [(3, 6)]);
        assert_eq!(add_range(&[(0, 3), (10, 12)], 3, 6), [(0, 6), (10, 12)]);
        assert_eq!(add_range(&[(0, 3), (10, 12)], 2, 11), [(0, 12)]);
        assert_eq!(add_range(&[(8, 9)], 0, 2), [(0, 2), (8, 9)]);
    }

    #[test]
    fn remove_range_trims_splits_and_drops_ranges() {
        assert_eq!(remove_range(&[(0, 10)], 3, 6), [(0, 3), (6, 10)]);
        assert_eq!(remove_range(&[(0, 5), (8, 12)], 4, 9), [(0, 4), (9, 12)]);
        assert_eq!(remove_range(&[(2, 4), (6, 8)], 0, 5), [(6, 8)]);
        assert_eq!(remove_range(&[(2, 4)], 4, 9), [(2, 4)]);
        assert_eq!(remove_range(&[(2, 4)], 0, 2), [(2, 4)]);
    }
}
