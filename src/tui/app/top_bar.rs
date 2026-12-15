#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// Rows the bar takes above the panes.
pub(crate) const HEIGHT: u16 = 1;

/// What the bar says, in three slots. Only the centre is used so far.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct TopBar {
    pub left: String,
    pub center: String,
    pub right: String,
}

impl TopBar {
    pub(super) fn of(state: &crate::tui::state::AppState) -> Self {
        Self {
            center: state.path_style.display(&state.root),
            ..Self::default()
        }
    }
}

/// The end of `text` that fits `width` cells, behind an ellipsis when something was cut: the
/// last components of a path are the ones that tell projects apart.
pub(super) fn cut_left(text: &str, width: usize) -> String {
    let width_of = crate::tui::widgets::text_layout::display_width;
    if width_of(text) <= width {
        return text.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut kept: Vec<char> = Vec::new();
    let mut used = 1;
    for c in text.chars().rev() {
        let w = width_of(c.encode_utf8(&mut [0; 4]));
        if used + w > width {
            break;
        }
        used += w;
        kept.push(c);
    }
    kept.push('…');
    kept.iter().rev().collect()
}

pub(super) fn render_top_bar(
    pipeline: &mut RenderPipeline,
    size: VPSize,
    state: &crate::tui::state::AppState,
) {
    let theme = &state.theme;
    let style = theme.ui.statusline_fg.on(theme.ui.statusline_bg);
    let width = size.col_width.as_usize();
    let bar = TopBar::of(state);
    let width_of = crate::tui::widgets::text_layout::display_width;

    let mut ops = RenderOpIRVec::new();
    let mut paint = |col: usize, text: &str| {
        ops += RenderOpCommon::MoveCursorPositionAbs(vp_col(col as u16) + vp_row(0));
        ops += RenderOpCommon::ApplyColors(Some(style));
        ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
    };
    paint(0, &" ".repeat(width));

    let side = width_of(&bar.left).max(width_of(&bar.right));
    let margin = if side == 0 { 1 } else { side + 2 };
    let center = cut_left(&bar.center, width.saturating_sub(2 * margin));
    paint(width.saturating_sub(width_of(&center)) / 2, &center);
    if !bar.left.is_empty() {
        paint(
            1,
            &crate::tui::widgets::text_layout::truncate(&bar.left, side),
        );
    }
    if !bar.right.is_empty() {
        let right = crate::tui::widgets::text_layout::truncate(&bar.right, side);
        paint(width.saturating_sub(width_of(&right) + 1), &right);
    }
    ops += RenderOpCommon::ResetColor;
    pipeline.push(ZOrder::Normal, ops);
}

/// Sets the terminal's title to the compact root, so each tab says which project it holds.
/// Sent again on every resize: the daemon makes the app repaint when a client attaches, and
/// a client that attached to another session has the title of the one before.
pub(super) fn set_title(state: &crate::tui::state::AppState) {
    use std::io::{IsTerminal, Write};
    let stdout = std::io::stdout();
    // Only the session client restores the shell's title on exit.
    if !crate::cli::in_session() || !stdout.is_terminal() {
        return;
    }
    let title: String = state
        .path_style
        .display(&state.root)
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let mut out = stdout.lock();
    let _ = out
        .write_all(format!("\x1b]2;{title}\x07").as_bytes())
        .and_then(|()| out.flush());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_too_wide_loses_its_start_and_keeps_its_end() {
        assert_eq!(cut_left("~/repos/explorer", 40), "~/repos/explorer");
        assert_eq!(cut_left("~/repos/explorer", 9), "…explorer");
        assert_eq!(cut_left("~/repos/explorer", 1), "…");
        assert_eq!(cut_left("~/repos/explorer", 0), "");
        assert_eq!(cut_left("ab\u{4e2d}\u{6587}", 4), "…\u{6587}");
    }

    #[test]
    fn the_root_is_centred_in_the_statusline_colors() {
        let mut state = crate::tui::state::AppState::blank_for_test();
        state.root = "/srv/app".into();
        let size = vp_width(20) + vp_height(5);
        let mut pipeline = render_pipeline!();
        render_top_bar(&mut pipeline, size, &state);
        let mut ofs_buf = OfsBuf::new(Flat2DArray::new_empty(size, PixelChar::Spacer));
        pipeline.compose_render_ops_into_ofs_buf(
            size,
            &mut ofs_buf,
            &mut std::default::Default::default(),
        );
        let row = ofs_buf.get_row(vp_row(0)).expect("the bar's row");
        let text: String = row
            .iter()
            .map(|pixel| match pixel {
                PixelChar::PlainText { display_char, .. } => *display_char,
                _ => '?',
            })
            .collect();
        assert_eq!(text, "      /srv/app      ");
        let below = ofs_buf.get_row(vp_row(1)).expect("a row");
        assert!(matches!(below[8], PixelChar::Spacer));
    }
}
