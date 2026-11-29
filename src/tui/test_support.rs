//! Fixtures shared by the tests of the panes.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// The one `GlobalData` type every pane test hands around.
pub(crate) type GlobalDataForTests =
    GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>;

/// An 80x24 `GlobalData` over `state`, drawing to a mock output device.
pub(crate) fn global_data(state: crate::tui::state::AppState) -> GlobalDataForTests {
    let (main_tx, _) = tokio::sync::mpsc::channel(8);
    let size = vp_width(80) + vp_height(24);
    GlobalData::try_to_create_instance(
        main_tx,
        state,
        size,
        OutputDevice::new_mock().0,
        OfsBufPool::new(size),
    )
    .unwrap()
}

/// A plain key press.
pub(crate) fn key(key: Key) -> InputEvent {
    InputEvent::Keyboard(KeyPress::Plain { key })
}

/// The box a pane of `cols` columns and `rows` rows is given, at the terminal's top left.
pub(crate) fn frame_box(cols: u16, rows: u16) -> FlexBox {
    frame_box_at(0, 0, cols, rows)
}

/// The box a pane of `cols` columns and `rows` rows is given, at column `col` and row `row`:
/// a pane shares the screen with others, and a mouse event names a screen position.
pub(crate) fn frame_box_at(col: u16, row: u16, cols: u16, rows: u16) -> FlexBox {
    FlexBox {
        style_adjusted_bounds: VPBoundingBox::new(
            vp_col(col) + vp_row(row),
            vp_width(cols) + vp_height(rows),
        ),
        ..FlexBox::default()
    }
}
