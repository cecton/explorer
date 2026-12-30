#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// The colors of an input painted in a bar: the bar itself, its text, and the background of
/// a mouse selection. A bar already wearing the selection color takes the other title bar's
/// background for the selection, so the two are never the same cell color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BarColors {
    pub bar: crate::tui::theme::Color,
    pub text: crate::tui::theme::Color,
    pub selection: crate::tui::theme::Color,
}

impl BarColors {
    /// A pane's title bar: focused it wears `ui.selection`, else the status line's colors.
    pub(crate) fn in_pane(focused: bool, theme: &crate::tui::theme::HelixTheme) -> Self {
        let (bar, text) = title_bar_colors(focused, theme);
        Self {
            bar,
            text,
            selection: title_selection_bg(focused, theme),
        }
    }

    /// A modal's query line: the overlay surface, its text and its selected row's bar.
    pub(crate) fn in_overlay(theme: &crate::tui::theme::HelixTheme) -> Self {
        Self {
            bar: theme.ui.overlay,
            text: theme.ui.overlay_fg,
            selection: theme.ui.overlay_selected,
        }
    }
}

/// The background and the text of a title bar: a focused one wears the selection.
pub(crate) fn title_bar_colors(
    focused: bool,
    theme: &crate::tui::theme::HelixTheme,
) -> (crate::tui::theme::Color, crate::tui::theme::Color) {
    if focused {
        (theme.ui.selection, theme.ui.text)
    } else {
        (theme.ui.statusline_bg, theme.ui.statusline_fg)
    }
}

/// Background of a mouse selection in a title-bar input: a focused title bar already
/// wears `ui.selection`, so the selection takes the other title bar's background.
pub(crate) fn title_selection_bg(
    focused: bool,
    theme: &crate::tui::theme::HelixTheme,
) -> crate::tui::theme::Color {
    title_bar_colors(!focused, theme).0
}

/// Half the rows of `pane_box`, at least one: the most a title-bar input may grow to.
pub(crate) fn half_height(pane_box: &FlexBox) -> usize {
    (pane_box
        .style_adjusted_bounds
        .bounds_size
        .row_height
        .as_usize()
        / 2)
    .max(1)
}

/// Paints `input` on a bar's colors in at most `max_rows` rows; answers the rows taken.
pub(crate) fn render_input_title(
    ops: &mut RenderOpIRVec,
    pane_box: &FlexBox,
    input: &mut crate::tui::widgets::input_line::InputLine,
    prompt: &str,
    focused: bool,
    colors: BarColors,
    max_rows: usize,
) -> usize {
    let origin = pane_box.style_adjusted_bounds.origin_pos;
    let width = pane_box
        .style_adjusted_bounds
        .bounds_size
        .col_width
        .as_u16();
    let height = input.height(None, prompt, width, max_rows);
    let BarColors {
        bar: color_bg,
        text: color_fg,
        selection: color_selection,
    } = colors;
    let bg_style = color_fg.on(color_bg);
    crate::tui::widgets::text_row::fill_rows(ops, origin, 0..height, width as usize, bg_style);
    input.render(
        ops,
        None,
        prompt,
        origin,
        width,
        height,
        focused,
        (color_bg, color_fg, color_selection),
    );
    height
}

/// `right`, when given and narrower than the bar, sits at its right edge, never bold, and
/// the title is cut short of it.
pub(crate) fn render_pane_title(
    mut render_ops: &mut RenderOpIRVec,
    pane_box: &FlexBox,
    title: &str,
    right: Option<&str>,
    is_deleted: bool,
    theme: &crate::tui::theme::HelixTheme,
    focused: bool,
) {
    let origin = pane_box.style_adjusted_bounds.origin_pos;
    let width = pane_box
        .style_adjusted_bounds
        .bounds_size
        .col_width
        .as_usize();

    let (color_bg, title_fg) = title_bar_colors(focused, theme);
    let color_fg = if is_deleted { theme.ui.error } else { title_fg };
    let mut style = color_fg.on(color_bg);
    if focused {
        style.attribs.bold = Some(tui_style_attrib::Bold);
    }

    let right = right
        .map(|label| format!(" {label} "))
        .filter(|label| crate::tui::widgets::text_layout::display_width(label) < width);
    let right_width = right
        .as_deref()
        .map_or(0, crate::tui::widgets::text_layout::display_width);
    let padded = format!(" {title} ");
    let display = truncate_title(&padded, width - right_width);

    render_ops += RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(0) + vp_row(0));
    render_ops += RenderOpCommon::ApplyColors(Some(style));
    render_ops += RenderOpIR::PaintTextWithAttributes(" ".repeat(width).into(), Some(style));
    render_ops += RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(0) + vp_row(0));
    render_ops += RenderOpIR::PaintTextWithAttributes(display.into(), Some(style));
    if let Some(label) = right {
        let plain = title_fg.on(color_bg);
        render_ops += RenderOpCommon::MoveCursorPositionRelTo(
            origin,
            vp_col((width - right_width) as u16) + vp_row(0),
        );
        render_ops += RenderOpCommon::ApplyColors(Some(plain));
        render_ops += RenderOpIR::PaintTextWithAttributes(label.into(), Some(plain));
    }
}

fn truncate_title(padded: &str, width: usize) -> String {
    if crate::tui::widgets::text_layout::display_width(padded) <= width {
        return padded.to_string();
    }
    format!(
        "{}…",
        crate::tui::widgets::text_layout::truncate(padded, width.saturating_sub(1))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_title_never_splits_multibyte_chars() {
        let title = "commit abcdef0 né抵 — summary text that is long";
        let out = truncate_title(title, 21);
        assert!(crate::tui::widgets::text_layout::display_width(&out) <= 21);
        assert!(out.ends_with('…'));
        assert_eq!(truncate_title("short", 21), "short");
    }

    /// A CJK title is two columns a char: it is cut by columns, never past the pane.
    #[test]
    fn truncate_title_counts_columns_not_chars() {
        let title = " 抵抵抵抵抵抵抵抵抵抵 ";
        for width in 1..=24 {
            let out = truncate_title(title, width);
            assert!(
                crate::tui::widgets::text_layout::display_width(&out) <= width,
                "{width}: {out:?}"
            );
        }
        assert_eq!(truncate_title(title, 24), title);
        assert_eq!(truncate_title(title, 9), " 抵抵抵…");
    }

    /// A right label sits at the bar's right edge and cuts the title short of it; one as
    /// wide as the bar is dropped, so the title keeps the bar.
    #[test]
    fn a_right_label_sits_at_the_edge_and_cuts_the_title() {
        let theme = crate::tui::theme::HelixTheme::bundled_default();
        let bar = |width: u16, right| {
            let pane_box = FlexBox {
                style_adjusted_bounds: VPBoundingBox::new(
                    vp_col(0) + vp_row(0),
                    vp_width(width) + vp_height(1),
                ),
                ..FlexBox::default()
            };
            let mut ops = RenderOpIRVec::new();
            render_pane_title(
                &mut ops,
                &pane_box,
                "a long title",
                right,
                false,
                &theme,
                false,
            );
            crate::tui::widgets::test_support::Screen::of_ops(ops, vp_width(width) + vp_height(1))
                .text(0)
        };
        assert_eq!(bar(20, Some("model")), " a long titl… model");
        assert_eq!(bar(7, Some("model")), " a lon…");
    }
}
