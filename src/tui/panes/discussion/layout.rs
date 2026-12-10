//! Where the bands of a discussion window go: the prompt, fixed under the title bar; the
//! body, the only band that scrolls; the status line; and the input. The `padding` setting
//! is the rows between two bands and below the input, and the columns at each side
//! (`widgets::padding`). Every band has the same columns, and text is wrapped one column
//! short of them: the last one is the body's scrollbar.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Bands {
    /// Columns left of the bands, and right of them.
    pub(crate) side: usize,
    pub(crate) width: usize,
    pub(crate) prompt_rows: usize,
    pub(crate) body_top: usize,
    pub(crate) body_rows: usize,
    pub(crate) status_top: usize,
    pub(crate) status_rows: usize,
    pub(crate) input_top: usize,
    pub(crate) input_rows: usize,
}

impl Bands {
    pub(crate) fn text_width(&self) -> usize {
        self.width.saturating_sub(1)
    }

    /// The document row under pane row `row`. The prompt is fixed above the body, which
    /// scrolls: a row past the prompt is the body's, clamped to its rows.
    pub(crate) fn doc_row(&self, row: usize, body_start: usize, scroll: usize) -> usize {
        if row < self.prompt_rows || self.body_rows == 0 {
            row.min(self.prompt_rows.saturating_sub(1))
        } else {
            body_start + scroll + row.saturating_sub(self.body_top).min(self.body_rows - 1)
        }
    }
}

/// Shares the rows of a pane between the bands. The status and the prompt are capped at half
/// of what is left, so that neither a long error nor a long prompt leaves the body nothing.
pub(crate) fn lay_out(
    padding: usize,
    pane_width: usize,
    total_rows: usize,
    input_rows: usize,
    status_lines: usize,
    prompt_lines: usize,
) -> Bands {
    let side = crate::tui::widgets::padding::side(padding, pane_width);
    let width = pane_width - 2 * side;
    let input_rows = input_rows.min(total_rows);
    let free = total_rows - input_rows;
    let gap = crate::tui::widgets::padding::top(padding, free);
    let avail = free - 3 * gap;
    let status_rows = if avail == 0 {
        0
    } else {
        status_lines.max(1).min((avail / 2).max(1))
    };
    let rest = avail - status_rows;
    let prompt_rows = prompt_lines.min(rest.saturating_sub(gap) / 2);
    // Without a prompt the body touches the title bar.
    let prompt_gap = if prompt_rows > 0 { gap } else { 0 };
    let body_top = prompt_rows + prompt_gap;
    let body_rows = rest - body_top;
    let status_top = body_top + body_rows + gap;
    let input_top = status_top + status_rows + gap;
    Bands {
        side,
        width,
        prompt_rows,
        body_top,
        body_rows,
        status_top,
        status_rows,
        input_top,
        input_rows,
    }
}

/// `text` cut to `width` columns, its last one an ellipsis: the last row of a band that
/// shows fewer rows than its text has.
pub(crate) fn ellipsized(text: &str, width: usize) -> String {
    let mut cut = crate::tui::widgets::text_layout::truncate(text, width.saturating_sub(1));
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bands_leave_padding_around_them_and_fill_the_pane() {
        let bands = lay_out(1, 40, 20, 2, 1, 3);
        assert_eq!((bands.side, bands.width, bands.text_width()), (2, 36, 35));
        assert_eq!(bands.prompt_rows, 3, "the prompt touches the title bar");
        assert_eq!(bands.body_top, 4, "a gap under the prompt");
        assert_eq!(bands.status_top, bands.body_top + bands.body_rows + 1);
        assert_eq!(bands.input_top, bands.status_top + bands.status_rows + 1);
        assert_eq!(
            bands.input_top + bands.input_rows + 1,
            20,
            "a gap under the input, to the bottom edge"
        );
    }

    #[test]
    fn a_padding_of_zero_fills_the_pane_edge_to_edge() {
        let bands = lay_out(0, 40, 20, 2, 1, 3);
        assert_eq!((bands.side, bands.width), (0, 40));
        assert_eq!(bands.body_top, 3);
        assert_eq!(bands.status_top, bands.body_top + bands.body_rows);
        assert_eq!(bands.input_top + bands.input_rows, 20);
    }

    #[test]
    fn a_long_status_takes_several_rows_up_to_half_the_room_left() {
        let bands = lay_out(1, 40, 20, 2, 3, 1);
        assert_eq!(bands.status_rows, 3);
        // 20 rows, 2 for the input, 3 gaps: 15 left, 7 at most for the status.
        let bands = lay_out(1, 40, 20, 2, 50, 1);
        assert_eq!(bands.status_rows, 7);
        assert!(bands.body_rows > 0);
    }

    #[test]
    fn a_long_prompt_is_capped_at_half_the_rows_left_for_it_and_the_body() {
        let bands = lay_out(1, 40, 20, 2, 1, 50);
        // 15 rows after the input and the gaps, 1 for the status, 1 for the prompt's gap.
        assert_eq!(bands.prompt_rows, 6);
        assert_eq!(bands.body_rows, 7);
    }

    #[test]
    fn without_a_prompt_the_body_touches_the_title_bar() {
        let bands = lay_out(1, 40, 20, 2, 1, 0);
        assert_eq!((bands.prompt_rows, bands.body_top), (0, 0));
        assert_eq!(bands.input_top + bands.input_rows + 1, 20);
    }

    #[test]
    fn a_small_pane_gives_up_its_padding_first() {
        let bands = lay_out(3, 9, 4, 2, 1, 1);
        assert_eq!(bands.side, 2, "a quarter of the pane at most");
        assert_eq!(bands.status_top, 1, "no gap fits: the status still does");
        assert_eq!(bands.input_top + bands.input_rows, 4);
        let bands = lay_out(1, 40, 2, 2, 1, 1);
        assert_eq!((bands.status_rows, bands.body_rows), (0, 0));
    }

    #[test]
    fn a_row_maps_to_the_fixed_prompt_or_through_the_scroll_to_the_body() {
        let bands = lay_out(1, 40, 20, 2, 1, 3);
        let (body_start, scroll) = (5, 10);
        assert_eq!(
            bands.doc_row(1, body_start, scroll),
            1,
            "the prompt never scrolls"
        );
        assert_eq!(
            bands.doc_row(bands.body_top + 2, body_start, scroll),
            body_start + scroll + 2
        );
        assert_eq!(
            bands.doc_row(bands.body_top - 1, body_start, scroll),
            body_start + scroll,
            "the gap under the prompt goes to the body's first row"
        );
        assert_eq!(
            bands.doc_row(19, body_start, scroll),
            body_start + scroll + bands.body_rows - 1,
            "a row below the body goes to its last row"
        );
    }

    #[test]
    fn an_ellipsized_line_ends_with_the_ellipsis_within_its_width() {
        assert_eq!(ellipsized("abcdef", 4), "abc…");
        assert_eq!(ellipsized("ab", 4), "ab…");
    }
}
