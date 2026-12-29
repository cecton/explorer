//! One row of styled runs, painted where it stands: the rows a pane spells for itself — a
//! commit's header, a line of a diff — need no layout of their own, only a width to be cut
//! at.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// Paints `runs` on `row` from column `col` on, each after the last, cut where column
/// `stop` comes.
pub(crate) fn paint_runs(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    row: usize,
    col: usize,
    runs: &[(String, TuiStyle)],
    stop: usize,
) {
    let width_of = crate::tui::widgets::text_layout::display_width;
    let mut x = col;
    for (text, style) in runs {
        if x >= stop {
            return;
        }
        let truncated;
        let text: &str = if x + width_of(text) > stop {
            truncated = crate::tui::widgets::text_layout::truncate(text, stop - x);
            truncated.as_str()
        } else {
            text.as_str()
        };
        *ops +=
            RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(x as u16) + vp_row(row as u16));
        *ops += RenderOpCommon::ApplyColors(Some(*style));
        *ops += RenderOpIR::PaintTextWithAttributes(text.to_string().into(), Some(*style));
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
    *ops += RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(0) + vp_row(row as u16));
    *ops += RenderOpCommon::ApplyColors(Some(bg_style));
    *ops += RenderOpIR::PaintTextWithAttributes(" ".repeat(width).into(), Some(bg_style));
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
        paint_runs(&mut ops, vp_col(0) + vp_row(0), 3, 6, &runs(bg), 9);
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
        paint_runs(&mut ops, vp_col(0) + vp_row(0), 0, 0, &runs(bg), 2);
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
