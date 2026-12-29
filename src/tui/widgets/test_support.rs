//! Readers of what a test painted, for the tests of the widgets and of everything above them.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) struct Screen(pub Vec<Vec<PixelChar>>);

impl Screen {
    pub(crate) fn compose(pipeline: &RenderPipeline, size: VPSize) -> Self {
        let mut ofs_buf = OfsBuf::new(Flat2DArray::new_empty(size, PixelChar::Spacer));
        pipeline.compose_render_ops_into_ofs_buf(
            size,
            &mut ofs_buf,
            &mut std::default::Default::default(),
        );
        Self(
            (0..size.row_height.as_u16())
                .map(|row| {
                    ofs_buf
                        .get_row(vp_row(row))
                        .expect("a composed row")
                        .to_vec()
                })
                .collect(),
        )
    }

    pub(crate) fn of_ops(ops: RenderOpIRVec, size: VPSize) -> Self {
        let mut pipeline = render_pipeline!();
        pipeline.push(ZOrder::Normal, ops);
        Self::compose(&pipeline, size)
    }

    pub(crate) fn text(&self, row: usize) -> String {
        let line: String = self.0[row]
            .iter()
            .map(|pixel| match pixel {
                PixelChar::PlainText { display_char, .. } => *display_char,
                _ => ' ',
            })
            .collect();
        line.trim_end().to_string()
    }

    pub(crate) fn texts(&self) -> Vec<String> {
        (0..self.0.len()).map(|row| self.text(row)).collect()
    }

    /// `None` where nothing painted, and outside the screen.
    pub(crate) fn cell(&self, row: usize, col: usize) -> Option<PixelChar> {
        let pixel = *self.0.get(row)?.get(col)?;
        (!matches!(pixel, PixelChar::Spacer)).then_some(pixel)
    }

    pub(crate) fn style(&self, row: usize, col: usize) -> TuiStyle {
        match self.0[row][col] {
            PixelChar::PlainText { style, .. } => style,
            _ => TuiStyle::default(),
        }
    }
}

pub(crate) fn painted_texts(ops: &RenderOpIRVec) -> Vec<String> {
    ops.iter()
        .filter_map(|op| match op {
            RenderOpIR::PaintTextWithAttributes(text, _) => Some(text.to_string()),
            _ => None,
        })
        .collect()
}
