//! One row of styled runs, painted where it stands: the rows a pane spells for itself — a
//! commit's header, a line of a diff — need no layout of their own, only a width to be cut
//! at. A row of rendered markdown is the same runs, cut first where its marked source
//! ranges begin and end.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// Paints `runs` on `row` from column `col` on, each after the last, cut where column
/// `stop` comes.
pub(crate) fn paint_runs<S: AsRef<str>>(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    row: usize,
    col: usize,
    runs: impl IntoIterator<Item = (S, TuiStyle)>,
    stop: usize,
) {
    let width_of = crate::tui::widgets::text_layout::display_width;
    let mut x = col;
    for (text, style) in runs {
        if x >= stop {
            return;
        }
        let text = text.as_ref();
        let truncated;
        let text: &str = if x + width_of(text) > stop {
            truncated = crate::tui::widgets::text_layout::truncate(text, stop - x);
            truncated.as_str()
        } else {
            text
        };
        *ops +=
            RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(x as u16) + vp_row(row as u16));
        *ops += RenderOpCommon::ApplyColors(Some(style));
        *ops += RenderOpIR::PaintTextWithAttributes(text.to_string().into(), Some(style));
        x += width_of(text);
    }
}

/// One whole row of a pane: its stripe in `bg_style`, then its runs from the left, cut
/// where the row ends.
pub(crate) fn paint_row(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    row: usize,
    width: usize,
    bg_style: TuiStyle,
    runs: &[(String, TuiStyle)],
) {
    fill_rows(ops, origin, row..row + 1, width, bg_style);
    paint_runs(
        ops,
        origin,
        row,
        0,
        runs.iter().map(|(text, style)| (text, *style)),
        width,
    );
}

/// Paints `rows` blank in `style`, `width` cells each: the ground a row's text or an input
/// is painted over.
pub(crate) fn fill_rows(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    rows: std::ops::Range<usize>,
    width: usize,
    style: TuiStyle,
) {
    let blank = " ".repeat(width);
    for row in rows {
        *ops += RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(0) + vp_row(row as u16));
        *ops += RenderOpCommon::ApplyColors(Some(style));
        *ops += RenderOpIR::PaintTextWithAttributes(blank.as_str().into(), Some(style));
    }
}

/// Paint style for one markdown span: its fg over its own background, else the row's
/// `bg`, with the span's attributes.
fn span_style(
    span: &crate::tui::widgets::markdown::Span,
    bg: crate::tui::theme::Color,
) -> TuiStyle {
    let mut style = span.style.fg.on(span.style.bg.unwrap_or(bg));
    if span.style.bold {
        style.attribs.bold = Some(tui_style_attrib::Bold);
    }
    if span.style.italic {
        style.attribs.italic = Some(tui_style_attrib::Italic);
    }
    if span.style.underline {
        style.attribs.underline = Some(tui_style_attrib::Underline);
    }
    if span.style.strikethrough {
        style.attribs.strikethrough = Some(tui_style_attrib::Strikethrough);
    }
    style
}

/// A run of cells of one span that are all marked (selected or highlighted) or all not.
struct Piece<'a> {
    text: &'a str,
    span: &'a crate::tui::widgets::markdown::Span,
    marked: bool,
}

/// Cuts the spans of a row where `marked` source ranges begin and end. Cells the source
/// has no place for are marked when the text on both sides of them is.
fn row_pieces<'a>(
    spans: &'a [crate::tui::widgets::markdown::Span],
    marked: &[(usize, usize)],
) -> Vec<Piece<'a>> {
    use unicode_segmentation::UnicodeSegmentation;
    if marked.is_empty() {
        return spans
            .iter()
            .map(|span| Piece {
                text: &span.text,
                span,
                marked: false,
            })
            .collect();
    }
    let mut runs: Vec<(&str, &crate::tui::widgets::markdown::Span, Option<bool>)> =
        Vec::with_capacity(spans.len());
    for span in spans {
        let Some(src) = span.src else {
            runs.push((&span.text, span, span.src.map(|_| false)));
            continue;
        };
        let mut start = 0;
        let mut state = None;
        for (at, _) in span.text.grapheme_indices(true) {
            let hit = marked
                .iter()
                .any(|&(lo, hi)| (lo..hi).contains(&(src + at)));
            if state.is_some_and(|state| state != hit) {
                runs.push((&span.text[start..at], span, state));
                start = at;
            }
            state = Some(hit);
        }
        if start < span.text.len() {
            runs.push((&span.text[start..], span, state));
        }
    }
    let states: Vec<Option<bool>> = runs.iter().map(|run| run.2).collect();
    runs.into_iter()
        .enumerate()
        .map(|(i, (text, span, state))| Piece {
            text,
            span,
            marked: state.unwrap_or_else(|| {
                let before = states[..i].iter().rev().find_map(|state| *state);
                let after = states[i + 1..].iter().find_map(|state| *state);
                before == Some(true) && after == Some(true)
            }),
        })
        .collect()
}

/// How a row's marked source ranges are painted: the colour laid over the text they
/// cover, and whether the text keeps the foreground it was rendered with.
pub(crate) struct Marks<'a> {
    pub(crate) ranges: &'a [(usize, usize)],
    pub(crate) bg: crate::tui::theme::Color,
    pub(crate) keep_fg: bool,
}

impl<'a> Marks<'a> {
    /// No marked range: the row is painted as the markdown rendered it.
    pub(crate) fn none(bg: crate::tui::theme::Color) -> Marks<'a> {
        Marks {
            ranges: &[],
            bg,
            keep_fg: true,
        }
    }
}

/// The colours of one painted row.
pub(crate) struct RowColors {
    /// The text of the spans the row paints.
    pub(crate) fg: crate::tui::theme::Color,
    /// The stripe behind the whole row.
    pub(crate) bg: crate::tui::theme::Color,
}

/// Paints one row of markdown spans at `origin`, `row` down: the stripe behind them in
/// `colors.bg`, then each span at its column, cut where the row runs out of `width`. The
/// cells a marked range covers take `marks.bg`, and their text a readable foreground
/// unless the caller keeps the rendered one.
pub(crate) fn paint_spans(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    row: usize,
    spans: &[crate::tui::widgets::markdown::Span],
    colors: &RowColors,
    marks: &Marks<'_>,
    width: usize,
) {
    let (fg, bg) = (colors.fg, colors.bg);
    fill_rows(ops, origin, row..row + 1, width, fg.on(bg));
    let runs = row_pieces(spans, marks.ranges).into_iter().map(|piece| {
        let mut style = span_style(piece.span, bg);
        if piece.marked {
            style.color_bg = marks.bg.tui();
            if !marks.keep_fg {
                style.color_fg = crate::tui::widgets::contrast::ensure_readable_fg(
                    piece.span.style.fg,
                    marks.bg,
                )
                .tui();
            }
        }
        (piece.text, style)
    });
    paint_runs(ops, origin, row, 0, runs, width);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(value: u8) -> crate::tui::theme::Color {
        crate::tui::theme::Color::from_u8(value, value, value)
    }

    fn runs(bg: crate::tui::theme::Color) -> Vec<(String, TuiStyle)> {
        vec![
            ("ab".to_string(), color(1).on(bg)),
            ("cdef".to_string(), color(2).on(bg)),
        ]
    }

    /// A run that would cross the edge is cut there, and the runs after it are dropped.
    #[test]
    fn a_run_is_cut_where_the_row_ends() {
        let bg = color(9);
        let mut ops = RenderOpIRVec::new();
        paint_row(&mut ops, vp_col(0) + vp_row(0), 0, 4, bg.on(bg), &runs(bg));
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops),
            ["    ", "ab", "cd"]
        );
    }

    /// Runs start at the column they are given, and a run reaching the stop is cut there.
    #[test]
    fn runs_painted_from_a_column_stop_at_it() {
        let bg = color(9);
        let mut ops = RenderOpIRVec::new();
        paint_runs(&mut ops, vp_col(0) + vp_row(0), 3, 6, runs(bg), 9);
        let columns: Vec<u16> = ops
            .iter()
            .filter_map(|op| match op {
                RenderOpIR::Common(RenderOpCommon::MoveCursorPositionRelTo(_, at)) => {
                    Some(at.col_index.as_u16())
                }
                _ => None,
            })
            .collect();
        assert_eq!(columns, [6, 8]);
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops),
            ["ab", "c"]
        );
    }

    /// A run that starts at the stop column or past it is not painted at all.
    #[test]
    fn a_run_starting_past_the_stop_is_skipped() {
        let bg = color(9);
        let mut ops = RenderOpIRVec::new();
        paint_runs(&mut ops, vp_col(0) + vp_row(0), 0, 0, runs(bg), 2);
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops),
            ["ab"]
        );
    }

    #[test]
    fn a_row_with_no_runs_is_only_its_stripe() {
        let bg = color(9);
        let mut ops = RenderOpIRVec::new();
        paint_row(&mut ops, vp_col(0) + vp_row(0), 0, 3, bg.on(bg), &[]);
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops),
            ["   "]
        );
    }
}

#[cfg(test)]
mod span_tests {
    use super::*;
    use crate::tui::theme::Color;
    use crate::tui::widgets::markdown::Span;

    fn span(text: &str, src: Option<usize>, fg: Color) -> Span {
        Span {
            src,
            ..Span::plain(text, fg)
        }
    }

    #[test]
    fn row_pieces_cut_spans_at_the_marks_and_fill_the_gaps_between_them() {
        let spans = [
            span("one", Some(0), Color::from_u8(0, 0, 0)),
            span(" ", None, Color::from_u8(0, 0, 0)),
            span("two", Some(8), Color::from_u8(0, 0, 0)),
        ];
        let pieces = |marked: &[(usize, usize)]| -> Vec<(String, bool)> {
            row_pieces(&spans, marked)
                .iter()
                .map(|piece| (piece.text.to_string(), piece.marked))
                .collect()
        };
        let piece = |text: &str, marked: bool| (text.to_string(), marked);
        assert_eq!(
            pieces(&[]),
            [piece("one", false), piece(" ", false), piece("two", false)]
        );
        assert_eq!(
            pieces(&[(1, 11)]),
            [
                piece("o", false),
                piece("ne", true),
                piece(" ", true),
                piece("two", true)
            ]
        );
        assert_eq!(
            pieces(&[(0, 3)]),
            [piece("one", true), piece(" ", false), piece("two", false)]
        );
    }

    #[test]
    fn paint_spans_paints_nothing_past_the_end_of_the_row() {
        let black = Color::from_u8(0, 0, 0);
        let spans = [span("abcd", None, black), span("efgh", None, black)];
        let mut ops = RenderOpIRVec::new();
        paint_spans(
            &mut ops,
            vp_col(0) + vp_row(0),
            0,
            &spans,
            &RowColors {
                fg: black,
                bg: black,
            },
            &Marks::none(black),
            3,
        );
        let painted: Vec<String> = ops
            .list
            .iter()
            .filter_map(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, _) => Some(text.to_string()),
                _ => None,
            })
            .collect();
        // The stripe, then the first span cut to the row; the second span is not painted.
        assert_eq!(painted, ["   ", "abc"]);
    }
}
