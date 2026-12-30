//! The bands of a Discussion window, one painter each: the frame lays them out once
//! (`layout::Bands`) and paints them from the same document.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// What a part of the document is marked with this frame: the selection in progress or the
/// node's highlights, never both, as in the file preview. A selection is painted on the
/// regular selection color with its foreground auto-contrasted, a highlight on the marker
/// color with the markdown colors.
pub(crate) struct PartMarks<'a> {
    pub(crate) selection: Option<(crate::tui::selection::DocPart, (usize, usize))>,
    pub(crate) highlights: Option<&'a crate::tui::panes::discussion::state::NodeHighlights>,
    pub(crate) selection_bg: crate::tui::theme::Color,
    pub(crate) marker: crate::tui::theme::Color,
    pub(crate) pane_bg: crate::tui::theme::Color,
}

impl PartMarks<'_> {
    fn of(
        &self,
        part: Option<crate::tui::selection::DocPart>,
    ) -> crate::tui::widgets::text_row::Marks<'_> {
        use crate::tui::widgets::text_row::Marks;
        match (part, self.selection.as_ref(), self.highlights) {
            (Some(part), Some((selected, range)), _) if *selected == part => Marks {
                ranges: std::slice::from_ref(range),
                bg: self.selection_bg,
                keep_fg: false,
            },
            (Some(part), None, Some(highlights)) => Marks {
                ranges: highlights.part(part),
                bg: self.marker,
                keep_fg: true,
            },
            _ => Marks::none(self.pane_bg),
        }
    }
}

/// The prompt's rows, fixed above the body; its last row ends in an ellipsis when the prompt
/// is longer than its band.
pub(crate) fn paint_prompt(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    bands: &crate::tui::panes::discussion::layout::Bands,
    doc: &crate::tui::panes::discussion::document::Doc,
    body_start: usize,
    (fg, bg): (crate::tui::theme::Color, crate::tui::theme::Color),
    marks: &PartMarks<'_>,
) {
    use crate::tui::widgets::markdown::Span;
    let cut = body_start > bands.prompt_rows;
    for row in 0..bands.prompt_rows {
        let Some(line) = doc.line(row) else {
            break;
        };
        let ellipsized;
        let spans = if cut && row + 1 == bands.prompt_rows {
            let text: String = line.spans.iter().map(|span| span.text.as_str()).collect();
            // The ellipsis gets no source offset of its own, so a highlight running past the
            // cut does not paint it.
            ellipsized = [
                Span {
                    src: line.spans.first().and_then(|span| span.src),
                    ..Span::plain(
                        crate::tui::widgets::text_layout::truncate(
                            &text,
                            bands.text_width().saturating_sub(1),
                        ),
                        fg,
                    )
                },
                Span::plain("…", fg),
            ];
            &ellipsized[..]
        } else {
            &line.spans[..]
        };
        crate::tui::widgets::text_row::paint_spans(
            ops,
            origin,
            row,
            spans,
            &crate::tui::widgets::text_row::RowColors { fg, bg },
            &marks.of(line.part),
            bands.width,
        );
    }
}

/// The body's rows, from document row `first`.
pub(crate) fn paint_body(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    bands: &crate::tui::panes::discussion::layout::Bands,
    doc: &crate::tui::panes::discussion::document::Doc,
    first: usize,
    (fg, pane_bg): (crate::tui::theme::Color, crate::tui::theme::Color),
    marks: &PartMarks<'_>,
) {
    for row_offset in 0..bands.body_rows {
        let (spans, part, bg) = match doc.line(first + row_offset) {
            Some(line) => (&line.spans[..], line.part, line.bg.unwrap_or(pane_bg)),
            None => (&[][..], None, pane_bg),
        };
        crate::tui::widgets::text_row::paint_spans(
            ops,
            origin,
            bands.body_top + row_offset,
            spans,
            &crate::tui::widgets::text_row::RowColors { fg, bg },
            &marks.of(part),
            bands.width,
        );
    }
}

/// The status lines, the part from `alert` on in the error color; the last row ends in an
/// ellipsis when they are more than the band holds.
pub(crate) fn paint_status(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    bands: &crate::tui::panes::discussion::layout::Bands,
    lines: &[(usize, &str)],
    alert: Option<&std::ops::Range<usize>>,
    (fg, error_fg, bg): (
        crate::tui::theme::Color,
        crate::tui::theme::Color,
        crate::tui::theme::Color,
    ),
) {
    let cut = lines.len() > bands.status_rows;
    for row in 0..bands.status_rows {
        let (offset, line) = lines.get(row).copied().unwrap_or((0, ""));
        let text = if cut && row + 1 == bands.status_rows {
            crate::tui::panes::discussion::layout::ellipsized(line, bands.text_width())
        } else {
            line.to_string()
        };
        let mut split = crate::tui::panes::discussion::status::alert_split(alert, offset, line)
            .unwrap_or(text.len());
        split = split.min(text.len());
        while !text.is_char_boundary(split) {
            split -= 1;
        }
        let spans: Vec<_> = [(&text[..split], fg), (&text[split..], error_fg)]
            .into_iter()
            .filter(|(part, _)| !part.is_empty())
            .map(|(part, color)| crate::tui::widgets::markdown::Span::plain(part, color))
            .collect();
        crate::tui::widgets::text_row::paint_spans(
            ops,
            origin,
            bands.status_top + row,
            &spans,
            &crate::tui::widgets::text_row::RowColors { fg, bg },
            &crate::tui::widgets::text_row::Marks::none(bg),
            bands.width,
        );
    }
}

/// The input band's ground, which the draft paints over.
pub(crate) fn paint_input(
    ops: &mut RenderOpIRVec,
    input_origin: VPPos,
    bands: &crate::tui::panes::discussion::layout::Bands,
    style: TuiStyle,
) {
    for row_offset in 0..bands.input_rows {
        *ops += RenderOpCommon::MoveCursorPositionRelTo(
            input_origin,
            vp_col(0) + vp_row(row_offset as u16),
        );
        *ops += RenderOpCommon::ApplyColors(Some(style));
        *ops += RenderOpIR::PaintTextWithAttributes(" ".repeat(bands.width).into(), Some(style));
    }
}
