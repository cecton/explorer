//! The labelled query box of the pickers that carry a tag: the tag sits at the box's right
//! so the typed text is cut short before it, never painted under it.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) const HEIGHT: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BoxColors {
    pub surface: crate::tui::theme::Color,
    pub text: crate::tui::theme::Color,
    pub border: crate::tui::theme::Color,
    pub selection: crate::tui::theme::Color,
}

impl BoxColors {
    pub(crate) fn in_overlay(theme: &crate::tui::theme::HelixTheme) -> Self {
        Self {
            surface: theme.ui.overlay,
            text: theme.ui.overlay_fg,
            border: theme.ui.dim,
            selection: theme.ui.overlay_selected,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tag<'a> {
    pub text: &'a str,
    pub color: crate::tui::theme::Color,
}

pub(crate) fn render(
    mut ops: &mut RenderOpIRVec,
    origin: VPPos,
    width: usize,
    label: &str,
    input: &mut crate::tui::widgets::input_line::InputLine,
    tag: Option<Tag<'_>>,
    colors: BoxColors,
) {
    use crate::tui::theme::Color;
    if width < 4 {
        return;
    }
    let span = width - 2;
    let title = format!(" {label} ");
    let title = if crate::tui::widgets::text_layout::display_width(&title) <= span {
        title
    } else {
        String::new()
    };
    let border_style = colors.border.on(colors.surface);
    let text_style = colors.text.on(colors.surface);
    let mut paint = |row: u16, col: usize, text: &str, style: TuiStyle| {
        ops += RenderOpCommon::MoveCursorPositionAbs(origin + vp_col(col as u16) + vp_row(row));
        ops += RenderOpCommon::ApplyColors(Some(style));
        ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
    };
    paint(0, 0, &format!("╭{}╮", "─".repeat(span)), border_style);
    paint(0, 1, &title, text_style);
    paint(1, 0, "│", border_style);
    paint(1, width - 1, "│", border_style);
    paint(2, 0, &format!("╰{}╯", "─".repeat(span)), border_style);

    let inner = width.saturating_sub(4);
    let pill = tag.map(|tag| (format!(" {} ", tag.text), tag.color));
    let pill =
        pill.filter(|(text, _)| crate::tui::widgets::text_layout::display_width(text) < inner);
    let typing = match &pill {
        Some((text, color)) => {
            let at = width - 2 - crate::tui::widgets::text_layout::display_width(text);
            let mut style = crate::tui::widgets::contrast::ensure_readable_fg(
                Color::from_u8(255, 255, 255),
                *color,
            )
            .on(*color);
            style.attribs.bold = Some(tui_style_attrib::Bold);
            paint(1, at, text, style);
            inner - crate::tui::widgets::text_layout::display_width(text) - 1
        }
        None => inner,
    };
    input.render(
        ops,
        None,
        "",
        origin + vp_col(2) + vp_row(1),
        typing as u16,
        1,
        true,
        (colors.surface, colors.text, colors.selection),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted_rows(width: usize, text: &str, tag: Option<Tag<'_>>) -> Vec<String> {
        use crate::tui::theme::HelixTheme;
        use crate::tui::widgets::input_line::InputLine;
        let mut input = InputLine::default();
        input.set_text(text);
        let mut ops = RenderOpIRVec::new();
        render(
            &mut ops,
            vp_col(0) + vp_row(0),
            width,
            "Theme",
            &mut input,
            tag,
            BoxColors::in_overlay(&HelixTheme::bundled_default()),
        );
        let screen = vp_width(width as u16) + vp_height(3);
        let mut pipeline = render_pipeline!();
        pipeline.push(ZOrder::High, ops);
        let mut ofs_buf = OfsBuf::new(Flat2DArray::new_empty(screen, PixelChar::Spacer));
        pipeline.compose_render_ops_into_ofs_buf(
            screen,
            &mut ofs_buf,
            &mut std::default::Default::default(),
        );
        (0..3u16)
            .map(|row| {
                ofs_buf
                    .get_row(vp_row(row))
                    .expect("a painted row")
                    .iter()
                    .map(|pixel| match pixel {
                        PixelChar::PlainText { display_char, .. } => *display_char,
                        _ => ' ',
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_box_has_rounded_corners_and_its_label_on_top() {
        let rows = painted_rows(20, "", None);
        assert_eq!(rows[0], "╭ Theme ───────────╮");
        assert!(rows[1].starts_with('│') && rows[1].ends_with('│'));
        assert_eq!(rows[2], format!("╰{}╯", "─".repeat(18)));
    }

    #[test]
    fn the_tag_is_right_aligned_and_the_query_stops_before_it() {
        use crate::tui::theme::Color;
        let tag = Tag {
            text: "Light",
            color: Color::from_u8(0xe0, 0xb0, 0x40),
        };
        let rows = painted_rows(24, "a_very_long_theme_name_typed", Some(tag));
        assert!(rows[1].ends_with(" Light  │"), "{:?}", rows[1]);
        let typed: String = rows[1].chars().skip(2).take(11).collect();
        assert!(!typed.contains("Light"), "{typed:?}");
    }
}
