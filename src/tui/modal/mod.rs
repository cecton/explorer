#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) mod branch_picker;
pub(crate) mod conversation_tree;
pub(crate) mod diff_file_picker;
pub(crate) mod list;
pub(crate) mod model_picker;
pub(crate) mod session_picker;
pub(crate) mod theme_picker;
pub(crate) mod window_picker;

/// The modal painted over every pane, which takes every event while it is open.
///
/// A modal is not a window: it has no pane slot, no entry in the session and no place in the
/// window stack. It paints at [`ZOrder::High`], above the frame the panes and the status bar
/// already painted, and while it is open no pane sees an event at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Modal {
    /// The fuzzy picker of open windows and, once a query is typed, of files by name.
    WindowPicker,
    /// The theme picker, previewing each theme as the selection moves.
    ThemePicker,
    /// The model picker, choosing for what [`crate::tui::modal::model_picker::ModelPickerPurpose`] names.
    ModelPicker(crate::tui::modal::model_picker::ModelPickerPurpose),
    /// The branch picker of the git log window with this id: HEAD, then every branch and tag.
    BranchPicker(usize),
    /// The files of the diff window on this diff, with their counts: jumps to the chosen one.
    DiffFilePicker(crate::git::diff::DiffTarget),
    /// The session picker: switches the client to another project's session.
    SessionPicker,
    /// The conversation tree: a frameless panel over one column rather than a centred box.
    ConversationTree,
}

impl Modal {
    /// What the modal calls itself, for the status bar.
    pub fn title(&self) -> &'static str {
        match self {
            Modal::WindowPicker => "Windows",
            Modal::ThemePicker => "Themes",
            Modal::ModelPicker(_) => "Model",
            Modal::BranchPicker(_) => "Branches",
            Modal::DiffFilePicker(_) => "Files",
            Modal::SessionPicker => "Sessions",
            Modal::ConversationTree => "Conversations",
        }
    }

    pub const TODO_HINT: &'static str = "Esc:Close  Tab:Conversations  Enter:Open  Shift+Enter:Open before  /:Search  n,N:New item  i:Investigate  s:Status  p:Priority";
    pub const TODO_CHOICE_HINT: &'static str = "Esc:Cancel  Up,Down:Choose  Enter:Next";
    pub const TODO_REASON_HINT: &'static str = "Esc:Cancel  Enter:Save";

    /// The keys the modal takes, for the status bar. A modal takes every key there is, so
    /// this is the whole of what the bar says while one is open.
    pub fn hint(&self) -> &'static str {
        match self {
            Modal::WindowPicker => {
                "Esc:Close  Enter:Open  Shift+Enter:Open before  Ctrl+X:Close window"
            }
            Modal::ThemePicker => "Esc:Cancel  Tab:Dark/Light  Enter:Save",
            Modal::ModelPicker(_) => "Esc:Cancel  Tab:Effort  Enter:Choose",
            Modal::BranchPicker(_) => "Esc:Cancel  Enter:Show",
            Modal::DiffFilePicker(_) => "Esc:Cancel  Enter:Go to file",
            Modal::SessionPicker => "Esc:Cancel  Enter:Switch  Ctrl+X twice:End session",
            Modal::ConversationTree => {
                "Esc:Close  Tab:Todo  Enter:Open  Shift+Enter:Open before  /:Search  n,N:New  m:Other model  e:Edit  c:Commits  f:Favorite  dd:Delete  u:Take back"
            }
        }
    }

    pub fn layout(&self) -> ModalLayout {
        match self {
            Modal::ThemePicker => ModalLayout {
                max_width: 48,
                query_rows: crate::tui::widgets::input_box::HEIGHT,
                ..ModalLayout::LINE
            },
            Modal::ModelPicker(_) => ModalLayout {
                query_rows: crate::tui::widgets::input_box::HEIGHT,
                ..ModalLayout::LINE
            },
            Modal::DiffFilePicker(_) => ModalLayout {
                footer_rows: 1,
                ..ModalLayout::LINE
            },
            Modal::WindowPicker
            | Modal::BranchPicker(_)
            | Modal::SessionPicker
            | Modal::ConversationTree => ModalLayout::LINE,
        }
    }

    /// Opens `modal`, remembering where the keyboard was so it can go back there.
    ///
    /// The panes stop taking the keyboard the moment a modal opens: a grabbed terminal is
    /// released, a selection in a pane is dropped and a leader chord in progress is
    /// abandoned, so nothing behind the modal keeps acting as if it were in front.
    pub fn open(state: &mut crate::tui::state::AppState, modal: Modal) {
        if modal != Modal::ThemePicker {
            Self::revert_previewed_theme(state);
        }
        if state.modal.is_none() {
            state.modal_origin = state.pane_manager.focused_window();
        }
        state.modal = Some(modal);
        state.terminal_grabbed = false;
        state.cancel_input_drag();
        state.drag.active = false;
        state.leader_active = false;
    }

    /// Puts the confirmed theme back when the theme picker is left without Enter, so a
    /// previewed theme is never kept (nor saved to the session) by accident.
    fn revert_previewed_theme(state: &mut crate::tui::state::AppState) {
        if state.modal == Some(Modal::ThemePicker) {
            state.theme = state.saved_theme.clone();
        }
    }

    /// Closes the modal and gives the keyboard back to the window it opened over, if that
    /// window is still in the stack. A terminal gets it back ungrabbed, as after `Tab`.
    pub fn close(state: &mut crate::tui::state::AppState) {
        Self::revert_previewed_theme(state);
        state.modal = None;
        state.modal_area = None;
        state.window_picker.reset();
        state.theme_picker.reset();
        state.model_picker.reset();
        state.branch_picker.reset();
        state.diff_file_picker.reset();
        state.session_picker.reset();
        state.sessions = None;
        let Some(origin) = state.modal_origin.take() else {
            return;
        };
        if !state.pane_manager.window_stack.contains(&origin) {
            return;
        }
        let old = state.pane_manager.focused_window();
        // `set_focus` makes the layout give way to the window, which a hover must not do.
        if old != Some(origin) {
            state.pane_manager.set_focus(origin);
        }
        crate::tui::focus::refocus(state, old);
    }
}

/// Hands `input_event` to the open modal, and answers whether it did something with it.
///
/// `AppMain` sends every event here while a modal is up, so the panes never see one.
pub fn dispatch(
    state: &mut crate::tui::state::AppState,
    input_event: InputEvent,
    window_picker_senders: crate::tui::modal::window_picker::Senders<'_>,
    tree: &mut crate::tui::modal::conversation_tree::ConversationTreeComponent,
    main_tx: crate::signal::MainTx,
) {
    use crate::tui::modal::branch_picker;
    use crate::tui::modal::model_picker;
    use crate::tui::modal::theme_picker;
    use crate::tui::modal::window_picker;
    match state.modal.clone() {
        Some(Modal::WindowPicker) => {
            window_picker::handle(state, &input_event, window_picker_senders, main_tx)
        }
        Some(Modal::ThemePicker) => theme_picker::handle(state, &input_event),
        Some(Modal::ModelPicker(purpose)) => {
            model_picker::handle(state, &input_event, purpose, main_tx)
        }
        Some(Modal::BranchPicker(window_id)) => {
            branch_picker::handle(state, &input_event, window_id, main_tx)
        }
        Some(Modal::DiffFilePicker(target)) => {
            crate::tui::modal::diff_file_picker::handle(state, &input_event, target)
        }
        Some(Modal::SessionPicker) => {
            crate::tui::modal::session_picker::handle(state, &input_event, main_tx)
        }
        Some(Modal::ConversationTree) => {
            crate::tui::modal::conversation_tree::handle(state, tree, input_event, main_tx)
        }
        None => {}
    }
}

/// The box a modal paints in: centred on the frame the panes painted, or on the pane of the
/// window it is for, as wide as a pane is worth reading and as tall as its rows need, but
/// never more than half of what it centres on, unless that leaves too little of the list
/// (`MIN_LIST_ROWS`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModalBox {
    pub origin: VPPos,
    pub width: usize,
    pub rows: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModalLayout {
    pub max_width: u16,
    pub query_rows: usize,
    /// Fixed rows under the list, one blank row below it.
    pub footer_rows: usize,
}

impl ModalLayout {
    /// A query on one line, in a box about one pane's worth of readable lines wide.
    pub const LINE: Self = Self {
        max_width: 80,
        query_rows: 1,
        footer_rows: 0,
    };

    fn chrome_rows(self) -> usize {
        let footer = match self.footer_rows {
            0 => 0,
            rows => rows + 1,
        };
        self.query_rows + footer + 2 * PAD_Y as usize
    }

    /// The layout on a surface of `rows` rows: the footer goes before the list falls under
    /// its minimum.
    fn fitted(self, rows: usize, results: usize) -> Self {
        if self.chrome_rows() + results.min(MIN_LIST_ROWS) > rows {
            Self {
                footer_rows: 0,
                ..self
            }
        } else {
            self
        }
    }
}

/// The list rows a box takes even past half of its surface, when the surface has them.
const MIN_LIST_ROWS: usize = 5;
/// Horizontal margin of the box on each side, so the panes behind it stay visible.
const MARGIN: u16 = 4;
/// Blank columns between the box's edge and its content, on each side.
pub(crate) const PAD_X: u16 = 4;
/// Blank rows above and below the content of a panel.
pub(crate) const PAD_Y: u16 = 2;

impl ModalBox {
    fn whole_surface(surface: VPSize, top: u16) -> Self {
        Self {
            origin: vp_col(0) + vp_row(top),
            width: surface.col_width.as_usize(),
            rows: surface.row_height.as_usize(),
        }
    }

    #[cfg(test)]
    pub fn for_modal(surface: VPSize, results: usize, layout: ModalLayout) -> Self {
        Self::for_modal_in(Self::whole_surface(surface, 0), results, layout)
    }

    pub fn for_modal_in(anchor: ModalBox, results: usize, layout: ModalLayout) -> Self {
        let cols = (anchor.width as u16).max(1);
        let surface_rows = (anchor.rows as u16).max(1);
        let chrome = layout.chrome_rows();
        let width = cols
            .saturating_sub(2 * MARGIN)
            .clamp(1, layout.max_width)
            .max(3)
            .min(cols);
        // No `clamp`: its bounds cross on a terminal shorter than the chrome, and it panics.
        // A one-row screen gets its one row, with no blank rows above or below.
        let least = chrome + results.min(MIN_LIST_ROWS);
        let max_rows = (surface_rows as usize / 2)
            .max(least)
            .min(surface_rows as usize);
        let rows = (results + chrome).min(max_rows).max(1);
        Self {
            origin: anchor.origin
                + vp_col((cols - width) / 2)
                + vp_row((surface_rows - rows as u16) / 2),
            width: width as usize,
            rows,
        }
    }

    /// The box the list paints in: under the query, inside the padding.
    pub fn list_box(&self, layout: ModalLayout) -> ModalBox {
        ModalBox {
            origin: self.origin + vp_col(PAD_X) + vp_row(PAD_Y + layout.query_rows as u16),
            width: self.width.saturating_sub(2 * PAD_X as usize),
            rows: self.rows.saturating_sub(layout.chrome_rows()),
        }
    }

    fn footer_origin(&self, layout: ModalLayout) -> VPPos {
        let list = self.list_box(layout);
        list.origin + vp_row(list.rows as u16 + 1)
    }

    /// The box the query paints in.
    pub fn query_box(&self, layout: ModalLayout) -> FlexBox {
        FlexBox {
            style_adjusted_bounds: VPBoundingBox::new(
                self.origin + vp_col(PAD_X) + vp_row(PAD_Y),
                vp_width(self.width.saturating_sub(2 * PAD_X as usize) as u16)
                    + vp_height(layout.query_rows as u16),
            ),
            ..FlexBox::default()
        }
    }

    /// Whether `pos` is inside the box: a modal takes the wheel only over itself.
    pub fn contains(&self, pos: VPPos) -> bool {
        let col = pos.col_index.as_usize();
        let row = pos.row_index.as_usize();
        let left = self.origin.col_index.as_usize();
        let top = self.origin.row_index.as_usize();
        col >= left && col < left + self.width && row >= top && row < top + self.rows
    }

    /// The box painted as one blank surface: the padding around the content is what sets
    /// it apart from the panes, so no glyph is drawn.
    pub fn render_frame(&self, surface: crate::tui::theme::Color) -> RenderOpIRVec {
        let mut ops = RenderOpIRVec::new();
        let fill = surface.on(surface);
        for offset in 0..self.rows {
            ops += RenderOpCommon::MoveCursorPositionAbs(self.origin + vp_row(offset as u16));
            ops += RenderOpCommon::ApplyColors(Some(fill));
            ops += RenderOpIR::PaintTextWithAttributes(" ".repeat(self.width).into(), Some(fill));
        }
        ops
    }
}

/// Paints the open modal over the frame: its box, its query and its list, `None` when
/// no modal is open. This is the one place modals are painted.
pub fn render(
    state: &mut crate::tui::state::AppState,
    components: &mut crate::tui::modal::list::ModalComponents,
    surface: VPSize,
) -> Option<RenderOpIRVec> {
    use crate::tui::widgets::title_row::BarColors;
    let modal = state.modal.clone()?;
    let results = match modal {
        Modal::WindowPicker => state.window_picker.results.len(),
        Modal::ThemePicker => state.theme_picker.results.len(),
        Modal::ModelPicker(_) => state.model_picker.results.len(),
        Modal::BranchPicker(_) => state.branch_picker.results.len(),
        Modal::DiffFilePicker(target) => {
            crate::tui::modal::diff_file_picker::listed(state, target).len()
        }
        Modal::SessionPicker => state.session_picker.results.len(),
        Modal::ConversationTree => {
            return Some(crate::tui::modal::conversation_tree::render(
                state,
                &mut components.tree,
                surface,
            ));
        }
    };
    // An empty list keeps one row, where "No results" or the reason for it is painted.
    let results = results.max(1);
    let anchor = anchor_of(state, &modal, surface);
    let layout = modal.layout().fitted(anchor.rows, results);
    let box_ = ModalBox::for_modal_in(anchor, results, layout);
    let list = box_.list_box(layout);
    state.modal_area = Some(list);
    let mut ops = box_.render_frame(state.theme.ui.overlay);
    let footer = match &modal {
        Modal::DiffFilePicker(target) if layout.footer_rows > 0 => {
            crate::tui::modal::diff_file_picker::summary(state, *target, list.width)
        }
        _ => None,
    };
    if let Some(text) = footer {
        let style = state.theme.ui.overlay_fg.on(state.theme.ui.overlay);
        crate::tui::widgets::text_row::paint_runs(
            &mut ops,
            box_.footer_origin(layout),
            0,
            0,
            [(text, style)],
            list.width,
        );
    }

    let query = box_.query_box(layout);
    // A box with no room for its query would paint the query's rows past its edge.
    let has_query_rows = box_.rows >= PAD_Y as usize + layout.query_rows;
    let boxed = match &modal {
        Modal::ThemePicker => Some((
            "Theme",
            &mut state.theme_picker.query,
            Some(crate::tui::modal::theme_picker::tag(
                state.theme_picker_light,
            )),
        )),
        Modal::ModelPicker(_) => Some((
            "Model",
            &mut state.model_picker.query,
            crate::tui::modal::model_picker::tag(state.model_picker_effort),
        )),
        Modal::WindowPicker
        | Modal::BranchPicker(_)
        | Modal::DiffFilePicker(_)
        | Modal::SessionPicker
        | Modal::ConversationTree => None,
    };
    if let Some((label, input, tag)) = boxed {
        use crate::tui::widgets::input_box::BoxColors;
        if has_query_rows {
            crate::tui::widgets::input_box::render(
                &mut ops,
                query.style_adjusted_bounds.origin_pos,
                query.style_adjusted_bounds.bounds_size.col_width.as_usize(),
                label,
                input,
                tag,
                BoxColors::in_overlay(&state.theme),
            );
        }
        return Some(paint_list(state, components, &modal, &list, ops));
    }
    let (input, prompt) = match &modal {
        Modal::WindowPicker => (&mut state.window_picker.query, ""),
        Modal::BranchPicker(_) => (&mut state.branch_picker.query, "Branch: "),
        Modal::DiffFilePicker(_) => (&mut state.diff_file_picker.query, "> "),
        Modal::SessionPicker => (&mut state.session_picker.query, "Session: "),
        Modal::ThemePicker | Modal::ModelPicker(_) | Modal::ConversationTree => return None,
    };
    // A box no wider than the prompt would paint the query past its edge.
    if has_query_rows
        && query.style_adjusted_bounds.bounds_size.col_width.as_usize()
            > crate::tui::widgets::text_layout::display_width(prompt)
    {
        crate::tui::widgets::title_row::render_input_title(
            &mut ops,
            &query,
            input,
            prompt,
            true,
            BarColors::in_overlay(&state.theme),
            1,
        );
    }
    Some(paint_list(state, components, &modal, &list, ops))
}

fn anchor_of(state: &crate::tui::state::AppState, modal: &Modal, surface: VPSize) -> ModalBox {
    let whole = ModalBox::whole_surface(surface, state.pane_manager.surface_top());
    use crate::tui::modal::model_picker::ModelPickerPurpose;
    use crate::tui::pane_manager::Window;
    let window = match modal {
        Modal::ModelPicker(ModelPickerPurpose::Window(id)) => Window::Discussion(*id),
        Modal::DiffFilePicker(target) => Window::CommitDiff(*target),
        _ => return whole,
    };
    state
        .pane_manager
        .visible()
        .iter()
        .find(|slot| slot.window == window)
        .map_or(whole, |slot| {
            let bounds = slot.box_.style_adjusted_bounds;
            ModalBox {
                origin: bounds.origin_pos,
                width: bounds.bounds_size.col_width.as_usize(),
                rows: bounds.bounds_size.row_height.as_usize(),
            }
        })
}

fn paint_list(
    state: &mut crate::tui::state::AppState,
    components: &mut crate::tui::modal::list::ModalComponents,
    modal: &Modal,
    list: &ModalBox,
    mut ops: RenderOpIRVec,
) -> RenderOpIRVec {
    use crate::util::fuzzy::Kind;
    let rows = match modal {
        Modal::WindowPicker => {
            crate::tui::modal::window_picker::render(state, components.of(Kind::Paths), list)
        }
        Modal::ThemePicker => {
            crate::tui::modal::theme_picker::render(state, components.of(Kind::Plain), list)
        }
        Modal::ModelPicker(_) => {
            crate::tui::modal::model_picker::render(state, components.of(Kind::Plain), list)
        }
        Modal::BranchPicker(_) => {
            crate::tui::modal::branch_picker::render(state, components.of(Kind::Plain), list)
        }
        Modal::DiffFilePicker(target) => crate::tui::modal::diff_file_picker::render(
            state,
            components.of(Kind::Paths),
            list,
            *target,
        ),
        Modal::SessionPicker => {
            crate::tui::modal::session_picker::render(state, components.of(Kind::Paths), list)
        }
        Modal::ConversationTree => return ops,
    };
    ops.list.extend(rows.list);
    ops
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::modal::model_picker::ModelPickerPurpose;
    use crate::tui::pane_manager::Window;
    use crate::tui::state::AppState;

    fn size(cols: u16, rows: u16) -> VPSize {
        vp_width(cols) + vp_height(rows)
    }

    /// Composes `pipeline` at `screen` and reads back one cell, `None` for a cell nothing
    /// painted over the empty buffer.
    fn painted(screen: VPSize, pipeline: RenderPipeline, row: u16, col: u16) -> Option<PixelChar> {
        crate::tui::widgets::test_support::Screen::compose(&pipeline, screen)
            .cell(row as usize, col as usize)
    }

    fn char_at(screen: VPSize, pipeline: RenderPipeline, row: u16, col: u16) -> Option<char> {
        match painted(screen, pipeline, row, col) {
            Some(PixelChar::PlainText { display_char, .. }) => Some(display_char),
            _ => None,
        }
    }

    fn frame(modal: &ModalBox) -> RenderPipeline {
        let mut pipeline = render_pipeline!();
        pipeline.push(
            ZOrder::High,
            modal.render_frame(crate::tui::theme::Color::from_u8(10, 10, 10)),
        );
        pipeline
    }

    #[test]
    fn a_modal_centres_itself_and_keeps_its_margins() {
        let wide = ModalBox::for_modal(size(200, 50), 4, ModalLayout::LINE);
        assert_eq!(wide.width, ModalLayout::LINE.max_width as usize);
        assert_eq!(
            wide.origin.col_index.as_u16(),
            (200 - ModalLayout::LINE.max_width) / 2
        );
        assert_eq!(
            wide.rows, 9,
            "four rows and the five of its padding and query line"
        );
        let narrow = ModalBox::for_modal(size(40, 24), 4, ModalLayout::LINE);
        assert_eq!(narrow.width, 32);
        assert_eq!(narrow.origin.col_index.as_u16(), 4);
    }

    /// A list longer than half the screen keeps its query line and its padding and gives way
    /// in the middle, so the box never covers the panes it sits over.
    #[test]
    fn a_long_list_stops_at_half_the_screen() {
        let modal = ModalBox::for_modal(size(80, 24), 500, ModalLayout::LINE);
        assert_eq!(modal.rows, 12);
        assert_eq!(modal.origin.row_index.as_u16(), 6);
        let list = modal.list_box(ModalLayout::LINE);
        assert_eq!(list.rows, 7);
        assert_eq!(list.width, modal.width - 8);
        assert_eq!(list.origin, modal.origin + vp_col(4) + vp_row(3));
    }

    #[test]
    fn a_short_surface_keeps_five_list_rows_and_gives_up_the_footer_first() {
        let layout = ModalLayout {
            footer_rows: 1,
            ..ModalLayout::LINE
        };
        for (rows, list_rows, footer) in [
            (8, 3, false),
            (10, 5, false),
            (12, 5, true),
            (14, 5, true),
            (20, 5, true),
            (30, 8, true),
        ] {
            let fitted = layout.fitted(rows as usize, 40);
            let modal = ModalBox::for_modal(size(80, rows), 40, fitted);
            assert_eq!(modal.list_box(fitted).rows, list_rows, "{rows} rows");
            assert_eq!(fitted.footer_rows > 0, footer, "{rows} rows");
        }
    }

    /// A terminal only a row or two tall still draws its modal: the height gives way, it
    /// never asks for bounds it cannot honour.
    #[test]
    fn a_surface_shorter_than_the_chrome_still_has_a_box() {
        for rows in 1..=3u16 {
            let modal = ModalBox::for_modal(size(40, rows), 5, ModalLayout::LINE);
            assert!(modal.rows <= rows as usize, "{rows} rows: {modal:?}");
            assert!(
                modal.origin.row_index.as_u16() + modal.rows as u16 <= rows,
                "{rows} rows: {modal:?}"
            );
        }
    }

    #[test]
    fn a_theme_picker_too_short_for_its_query_draws_no_query_box() {
        use crate::tui::modal::list::ModalComponents;
        use crate::tui::modal::theme_picker;
        let mut state = AppState::blank_for_test();
        crate::tui::focus::focus_window(&mut state, Window::Report(0));
        theme_picker::open(&mut state);
        for rows in 1..=3u16 {
            let screen = size(40, rows);
            let ops = render(&mut state, &mut ModalComponents::new(), screen).expect("paints");
            let mut pipeline = render_pipeline!();
            pipeline.push(ZOrder::High, ops);
            for row in 0..rows {
                for col in 0..40 {
                    assert!(
                        !matches!(char_at(screen, pipeline.clone(), row, col), Some('╭' | '╰')),
                        "{rows} rows: a box corner at {row},{col}"
                    );
                }
            }
        }
    }

    /// A surface too small for the box still paints inside itself: the height gives way
    /// first, and a width too narrow for the padding keeps the fill alone.
    #[test]
    fn a_tiny_surface_never_paints_outside_itself() {
        let small = ModalBox::for_modal(size(3, 3), 10, ModalLayout::LINE);
        assert_eq!(small.width, 3);
        assert!(small.rows <= 3);
        assert!(small.origin.row_index.as_u16() + small.rows as u16 <= 3);
        let short = ModalBox::for_modal(size(80, 4), 100, ModalLayout::LINE);
        assert!(short.rows <= 4);
        assert_eq!(short.origin.row_index.as_u16(), 0);
    }

    #[test]
    fn the_box_knows_what_it_covers() {
        let modal = ModalBox::for_modal(size(100, 40), 5, ModalLayout::LINE);
        assert!(modal.contains(modal.origin));
        assert!(modal.contains(modal.origin + vp_col(modal.width as u16 - 1)));
        assert!(!modal.contains(modal.origin + vp_col(modal.width as u16)));
        let top = modal.origin.row_index.as_u16();
        assert!(!modal.contains(vp_col(0) + vp_row(top - 1)));
    }

    /// The box is a blank surface: a space under every cell inside it, no glyph anywhere,
    /// and nothing painted outside.
    #[test]
    fn the_box_fills_its_cells_with_blanks_and_draws_no_glyph() {
        let modal = ModalBox::for_modal(size(60, 30), 2, ModalLayout::LINE);
        let screen = size(60, 30);
        let (top, left) = (
            modal.origin.row_index.as_u16(),
            modal.origin.col_index.as_u16(),
        );
        for row in top..top + modal.rows as u16 {
            for col in left..left + modal.width as u16 {
                assert_eq!(char_at(screen, frame(&modal), row, col), Some(' '));
            }
        }
        assert_eq!(char_at(screen, frame(&modal), top, left - 1), None);
        assert_eq!(char_at(screen, frame(&modal), top - 1, left), None);
        assert_eq!(
            char_at(screen, frame(&modal), top + modal.rows as u16, left),
            None
        );
        assert_eq!(char_at(screen, frame(&modal), 0, 0), None);
    }

    #[test]
    fn a_modal_centres_inside_an_anchor_that_is_not_at_column_zero() {
        let anchor = ModalBox {
            origin: vp_col(60) + vp_row(2),
            width: 60,
            rows: 20,
        };
        let modal = ModalBox::for_modal_in(anchor, 4, ModalLayout::LINE);
        assert_eq!(modal.width, 52);
        assert_eq!(modal.origin.col_index.as_u16(), 60 + 4);
        assert_eq!(
            modal.origin.row_index.as_u16(),
            2 + (20 - modal.rows as u16) / 2
        );
        let tiny = ModalBox::for_modal_in(
            ModalBox {
                origin: vp_col(10) + vp_row(1),
                width: 2,
                rows: 1,
            },
            9,
            ModalLayout::LINE,
        );
        assert!(tiny.width <= 2 && tiny.rows == 1);
    }

    fn pane(window: Window, col: u16, width: u16) -> crate::tui::pane_manager::PaneSlot {
        crate::tui::pane_manager::PaneSlot {
            window,
            box_: crate::tui::test_support::frame_box_at(col, 0, width, 30),
        }
    }

    #[test]
    fn a_window_model_picker_centres_on_its_pane_and_falls_back_to_the_surface() {
        use crate::tui::modal::list::ModalComponents;
        let screen = size(180, 30);
        let mut state = AppState::blank_for_test();
        state.pane_manager.set_visible(vec![
            pane(Window::Discussion(1), 0, 60),
            pane(Window::Discussion(2), 60, 60),
            pane(Window::Discussion(3), 120, 60),
        ]);
        let layout = Modal::ModelPicker(ModelPickerPurpose::Window(2)).layout();
        let results = state.model_picker.results.len().max(1);

        state.modal = Some(Modal::ModelPicker(ModelPickerPurpose::Window(2)));
        render(&mut state, &mut ModalComponents::new(), screen).expect("the modal paints");
        let list = state.modal_area.expect("the list is placed");
        let inside = ModalBox::for_modal_in(
            ModalBox {
                origin: vp_col(60) + vp_row(0),
                width: 60,
                rows: 30,
            },
            results,
            layout,
        );
        assert_eq!(list, inside.list_box(layout));
        assert!(inside.origin.col_index.as_u16() >= 60 && inside.origin.col_index.as_u16() < 120);

        state.modal = Some(Modal::ModelPicker(ModelPickerPurpose::Window(9)));
        render(&mut state, &mut ModalComponents::new(), screen).expect("the modal paints");
        let whole = ModalBox::for_modal(screen, results, layout);
        assert_eq!(state.modal_area, Some(whole.list_box(layout)));
    }

    /// The point of painting at `ZOrder::High`: the pane's cells are under the box, and the
    /// cells it covers are the modal's. One column outside, the pane still shows.
    #[test]
    fn the_box_covers_the_pane_it_stands_on() {
        let screen = size(60, 30);
        let pane_style = crate::tui::theme::Color::from_u8(255, 255, 255)
            .on(crate::tui::theme::Color::from_u8(0, 0, 0));
        let mut pane_ops = RenderOpIRVec::new();
        for row in 0..30u16 {
            pane_ops += RenderOpCommon::MoveCursorPositionAbs(vp_col(0) + vp_row(row));
            pane_ops += RenderOpCommon::ApplyColors(Some(pane_style));
            pane_ops +=
                RenderOpIR::PaintTextWithAttributes("x".repeat(60).into(), Some(pane_style));
        }
        let modal = ModalBox::for_modal(screen, 3, ModalLayout::LINE);
        let mut pipeline = render_pipeline!();
        pipeline.push(ZOrder::Normal, pane_ops);
        pipeline.push(
            ZOrder::High,
            modal.render_frame(crate::tui::theme::Color::from_u8(10, 10, 10)),
        );

        let (top, left) = (
            modal.origin.row_index.as_u16(),
            modal.origin.col_index.as_u16(),
        );
        assert_eq!(
            char_at(screen, pipeline.clone(), top, left),
            Some(' '),
            "the corner of the box is the modal"
        );
        assert_eq!(
            char_at(screen, pipeline.clone(), top, left - 1),
            Some('x'),
            "beside the box is the pane"
        );
        assert_eq!(
            char_at(screen, pipeline, top - 1, left + 1),
            Some('x'),
            "above the box is the pane"
        );
    }

    /// A row longer than the list keeps its text inside: a long path in a narrow modal
    /// would otherwise paint over the padding and past the box.
    #[test]
    fn a_row_too_wide_for_the_list_stops_at_its_edge() {
        use crate::tui::widgets::fuzzy_picker::PickerColors;
        use crate::tui::widgets::fuzzy_picker::PickerRow;
        let modal = ModalBox::for_modal(size(20, 12), 3, ModalLayout::LINE);
        let list = modal.list_box(ModalLayout::LINE);
        let rows = vec![PickerRow::plain("a/very/long/path/that/does/not/fit.rs")];
        use crate::util::fuzzy::Kind;
        let mut painter = crate::tui::widgets::fuzzy_picker::FuzzyPicker::new(Kind::Plain);
        let ops = painter.render_results(
            PickerColors::in_overlay(&crate::tui::theme::HelixTheme::bundled_default()),
            "",
            &rows,
            Some(0),
            list.origin,
            list.rows,
            list.width,
        );
        let mut pipeline = render_pipeline!();
        pipeline.push(
            ZOrder::High,
            modal.render_frame(crate::tui::theme::Color::default()),
        );
        pipeline.push(ZOrder::High, ops);

        // The row's text stops at the list's edge: the padding columns stay blank, and the
        // cell just outside the box is untouched.
        let screen = size(20, 12);
        let (top, left) = (
            modal.origin.row_index.as_u16(),
            modal.origin.col_index.as_u16(),
        );
        let right = left + modal.width as u16 - 1;
        for pad in (left..left + PAD_X).chain(right + 1 - PAD_X..=right) {
            assert_eq!(
                char_at(screen, pipeline.clone(), top + 3, pad),
                Some(' '),
                "column {pad} is padding"
            );
        }
        assert_eq!(
            char_at(screen, pipeline.clone(), top + 3, right + 1),
            None,
            "nothing is painted past the box"
        );
    }

    /// The whole modal, through the frame's own entry point: the theme picker over a state
    /// that has one, its box painted over the pane's cells, its list inside its padding, and
    /// the page size the keys will page by kept for the events that follow.
    #[test]
    fn the_frame_paints_the_open_modal_over_the_panes() {
        use crate::tui::modal::list::ModalComponents;
        use crate::tui::modal::theme_picker;
        let mut state = AppState::blank_for_test();
        crate::tui::focus::focus_window(&mut state, Window::Report(0));
        theme_picker::open(&mut state);

        let screen = size(60, 30);
        assert_eq!(state.modal, Some(Modal::ThemePicker));
        let ops =
            render(&mut state, &mut ModalComponents::new(), screen).expect("the modal paints");
        let layout = Modal::ThemePicker.layout();
        let modal = ModalBox::for_modal(screen, state.theme_picker.results.len(), layout);
        assert_eq!(state.modal_area, Some(modal.list_box(layout)));

        let pane_style = crate::tui::theme::Color::from_u8(255, 255, 255)
            .on(crate::tui::theme::Color::from_u8(0, 0, 0));
        let mut pane_ops = RenderOpIRVec::new();
        for row in 0..30u16 {
            pane_ops += RenderOpCommon::MoveCursorPositionAbs(vp_col(0) + vp_row(row));
            pane_ops += RenderOpCommon::ApplyColors(Some(pane_style));
            pane_ops +=
                RenderOpIR::PaintTextWithAttributes("x".repeat(60).into(), Some(pane_style));
        }
        let mut pipeline = render_pipeline!();
        pipeline.push(ZOrder::Normal, pane_ops);
        pipeline.push(ZOrder::High, ops);

        let (top, left) = (
            modal.origin.row_index.as_u16(),
            modal.origin.col_index.as_u16(),
        );
        assert_eq!(char_at(screen, pipeline.clone(), top, left), Some(' '));
        assert_eq!(
            char_at(screen, pipeline.clone(), top, left - 1),
            Some('x'),
            "the panes are still there beside the box"
        );
        // The list starts under the query box, at the row its selection scrolled to.
        let scrolled_to = state.theme_picker.results[state.theme_picker.scroll_offset]
            .chars()
            .next();
        assert_eq!(
            char_at(screen, pipeline, top + 5, left + 4),
            scrolled_to,
            "the first row painted is the one the list scrolled to"
        );
    }

    /// The first row of the list, read back as text.
    fn list_row_text(state: &AppState, screen: VPSize, ops: RenderOpIRVec) -> String {
        let list = state.modal_area.expect("the list was painted");
        let mut pipeline = render_pipeline!();
        pipeline.push(ZOrder::High, ops);
        let top = list.origin.row_index.as_u16();
        let left = list.origin.col_index.as_u16();
        (left..left + list.width as u16)
            .map(|col| char_at(screen, pipeline.clone(), top, col).unwrap_or(' '))
            .collect()
    }

    #[test]
    fn a_modal_with_no_result_says_so() {
        use crate::tui::modal::list::ModalComponents;
        use crate::tui::modal::theme_picker;
        let mut state = AppState::blank_for_test();
        theme_picker::open(&mut state);
        state.theme_picker.results.clear();
        state.theme_picker.selected = None;
        let screen = size(60, 30);
        let ops = render(&mut state, &mut ModalComponents::new(), screen).expect("paints");
        assert!(
            list_row_text(&state, screen, ops).contains("No results"),
            "the list keeps one row for the message"
        );
    }

    #[test]
    fn the_model_picker_with_nothing_to_offer_says_why() {
        use crate::tui::modal::list::ModalComponents;
        let mut state = AppState::blank_for_test();
        Modal::open(
            &mut state,
            Modal::ModelPicker(ModelPickerPurpose::Window(1)),
        );
        state.model_picker.results.clear();
        let screen = size(100, 30);
        let ops = render(&mut state, &mut ModalComponents::new(), screen).expect("paints");
        assert!(
            list_row_text(&state, screen, ops).contains("No endpoint"),
            "the explanation is painted, not a list of zero rows"
        );
    }

    #[test]
    fn a_frame_maps_only_the_rows_the_list_shows() {
        use crate::tui::widgets::fuzzy_picker::FuzzyPickerState;
        let mut picker = FuzzyPickerState {
            results: (0..20_000).collect(),
            selected: Some(12_345),
            ..Default::default()
        };
        let list = ModalBox::for_modal(size(80, 24), picker.results.len(), ModalLayout::LINE)
            .list_box(ModalLayout::LINE);
        let view = crate::tui::modal::list::visible(&mut picker, list.rows);
        assert_eq!(view.range.len(), list.rows);
        assert!(view.range.contains(&12_345));
        assert_eq!(view.range.start + view.selected, 12_345);
    }

    /// What the gate in `app/input.rs` hands a modal: a key the picker does not know is still
    /// the modal's, so no pane and no leader chord sees it. The theme picker keeps its query
    /// cleared and only Esc closes it.
    #[test]
    fn a_dispatch_keeps_the_event_inside_the_modal() {
        use crate::tui::modal::theme_picker;
        let mut state = AppState::blank_for_test();
        crate::tui::focus::focus_window(&mut state, Window::Report(0));
        theme_picker::open(&mut state);
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        let generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (results_tx, _results_rx) = tokio::sync::mpsc::channel(1);
        let send = |state: &mut crate::tui::state::AppState, event| {
            dispatch(
                state,
                event,
                crate::tui::modal::window_picker::Senders {
                    generation: &generation,
                    results_tx: &results_tx,
                },
                &mut crate::tui::modal::conversation_tree::ConversationTreeComponent::new(),
                main_tx.clone(),
            );
        };

        // A key no picker knows: the event is the modal's alone, and the panes are untouched.
        send(
            &mut state,
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('x'),
            }),
        );
        assert_eq!(state.theme_picker.query.text(), "x");
        assert_eq!(state.modal, Some(Modal::ThemePicker));
        assert_eq!(
            state.pane_manager.focused_window(),
            Some(Window::Report(0)),
            "a pane key never reaches the panes"
        );

        send(
            &mut state,
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }),
        );
        assert!(state.modal.is_none(), "Esc is the only way out");
        assert_eq!(
            state.pane_manager.focused_window(),
            Some(Window::Report(0)),
            "the keyboard goes back to the window it came from"
        );
    }

    #[test]
    fn opening_a_modal_releases_the_keyboard_and_a_selection() {
        let mut state = AppState::blank_for_test();
        crate::tui::focus::focus_window(&mut state, Window::Report(0));
        state.terminal_grabbed = true;
        state.drag.active = true;
        state.drag.input = Some(Window::Report(0));
        state.leader_active = true;

        Modal::open(&mut state, Modal::ThemePicker);

        assert_eq!(state.modal, Some(Modal::ThemePicker));
        assert!(!state.terminal_grabbed);
        assert!(!state.drag.active);
        assert!(state.drag.input.is_none());
        assert!(!state.leader_active);
        assert_eq!(state.modal_origin, Some(Window::Report(0)));
    }

    fn previewing_another_theme(state: &mut AppState) -> String {
        use crate::tui::theme::HelixTheme;
        let confirmed = state.theme.name().to_string();
        crate::tui::modal::theme_picker::open(state);
        let other = HelixTheme::theme_names()
            .find(|name| *name != confirmed)
            .expect("a second bundled theme");
        state.theme = HelixTheme::from_name(other).expect("bundled theme");
        confirmed
    }

    #[test]
    fn opening_another_modal_over_the_theme_picker_reverts_the_preview() {
        let mut state = AppState::blank_for_test();
        let confirmed = previewing_another_theme(&mut state);
        Modal::open(&mut state, Modal::WindowPicker);
        assert_eq!(state.theme.name(), confirmed);
    }

    #[test]
    fn closing_the_theme_picker_any_way_reverts_the_preview() {
        let mut state = AppState::blank_for_test();
        let confirmed = previewing_another_theme(&mut state);
        Modal::close(&mut state);
        assert_eq!(state.theme.name(), confirmed);
    }

    #[test]
    fn closing_a_modal_returns_the_keyboard_to_the_window_it_opened_over() {
        let mut state = AppState::blank_for_test();
        crate::tui::focus::focus_window(&mut state, Window::Report(0));
        Modal::open(&mut state, Modal::WindowPicker);
        Modal::close(&mut state);

        assert!(state.modal.is_none());
        assert_eq!(state.pane_manager.focused_window(), Some(Window::Report(0)));
        assert!(state.modal_origin.is_none());
        assert!(state.modal_area.is_none());
    }

    #[test]
    fn closing_a_modal_over_a_hovered_window_moves_no_pane() {
        let mut state = AppState::blank_for_test();
        let windows = [Window::Report(0), Window::Report(1)];
        for window in windows {
            crate::tui::focus::focus_window(&mut state, window);
        }
        let states = &mut state.pane_manager.window_states;
        states.entry(windows[1]).or_default().wide = true;
        state.pane_manager.set_focus(windows[0]);
        state.pane_manager.relayout(size(200, 40));
        state.pane_manager.hover_focus(windows[1]);
        Modal::open(&mut state, Modal::WindowPicker);
        Modal::close(&mut state);
        state.pane_manager.relayout(size(200, 40));

        assert_eq!(state.pane_manager.focused_window(), Some(windows[1]));
        let visible = state.pane_manager.visible();
        let shown: Vec<Window> = visible.iter().map(|slot| slot.window).collect();
        assert_eq!(shown, windows);
    }

    /// The window the modal opened over can be closed from behind it: the keyboard is not
    /// given to a window that is no longer there.
    #[test]
    fn closing_a_modal_over_a_closed_window_leaves_the_focus_alone() {
        let mut state = AppState::blank_for_test();
        crate::tui::focus::focus_window(&mut state, Window::Report(0));
        crate::tui::focus::focus_window(&mut state, Window::Report(0));
        Modal::open(&mut state, Modal::WindowPicker);
        state.pane_manager.remove_window(&Window::Report(0));
        let focused = state.pane_manager.focused_window();
        Modal::close(&mut state);

        assert_eq!(state.pane_manager.focused_window(), focused);
    }

    #[test]
    fn a_modal_opened_twice_keeps_the_origin_of_the_first_one() {
        let mut state = AppState::blank_for_test();
        crate::tui::focus::focus_window(&mut state, Window::Report(0));
        Modal::open(&mut state, Modal::ThemePicker);
        Modal::open(
            &mut state,
            Modal::ModelPicker(ModelPickerPurpose::Window(1)),
        );
        assert_eq!(
            state.modal,
            Some(Modal::ModelPicker(ModelPickerPurpose::Window(1)))
        );
        assert_eq!(state.modal_origin, Some(Window::Report(0)));
    }
}
