#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// Dispatcher component for a single pane slot. Holds both inner component types and
/// delegates to the correct one based on the window its slot holds in `window_stack`, whose
/// box is the one `PaneManager::relayout` computed for the frame.
pub struct PaneComponent {
    pub id: FlexBoxId,
    pub slot: usize,
    git_log: crate::tui::panes::git_log::GitLogPaneComponent,
    commit_diff: crate::tui::panes::commit_diff_pane::CommitDiffPaneComponent,
    report: crate::tui::panes::report_pane::ReportComponent,
    todo: crate::tui::panes::todo::TodoComponent,
    discussion: crate::tui::panes::discussion::DiscussionComponent,
    preview: crate::tui::panes::preview::FilePreviewComponent,
    terminal: crate::tui::panes::terminal::TerminalPaneComponent,
    /// The content area (below the title bar), including the scrollbar column; the
    /// scrollbar's track is taken from it at each paint.
    content_box: FlexBox,
    scrollbar_target: ScrollTarget,
    scrollbar: crate::tui::widgets::scrollbar::Scrollbar,
}

/// What a scrollbar moves: the window's own scroll, or the description under a git log's
/// header, which is not the window's scroll at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollTarget {
    #[default]
    Window,
    GitLogBody(usize),
}

impl PaneComponent {
    pub fn new_boxed(
        slot: usize,
        id: FlexBoxId,
    ) -> BoxedSafeComponent<crate::tui::state::AppState, crate::signal::AppSignal> {
        Box::new(Self::new(slot, id))
    }

    fn new(slot: usize, id: FlexBoxId) -> Self {
        use crate::tui::panes::commit_diff_pane::CommitDiffPaneComponent;
        use crate::tui::panes::discussion::DiscussionComponent;
        use crate::tui::panes::git_log::GitLogPaneComponent;
        use crate::tui::panes::preview::FilePreviewComponent;
        use crate::tui::panes::report_pane::ReportComponent;
        use crate::tui::panes::terminal::TerminalPaneComponent;
        use crate::tui::panes::todo::TodoComponent;
        Self {
            id,
            slot,
            git_log: GitLogPaneComponent::new(id),
            commit_diff: CommitDiffPaneComponent::new(id),
            report: ReportComponent::new(id),
            todo: TodoComponent::new(id),
            discussion: DiscussionComponent::new(id),
            preview: FilePreviewComponent::new(id),
            terminal: TerminalPaneComponent::new(id, slot),
            content_box: FlexBox::default(),
            scrollbar_target: ScrollTarget::default(),
            scrollbar: crate::tui::widgets::scrollbar::Scrollbar::default(),
        }
    }

    /// The content area's origin row, origin column and column count.
    fn content_geometry(&self) -> (usize, usize, usize) {
        let bounds = self.content_box.style_adjusted_bounds;
        (
            bounds.origin_pos.row_index.as_usize(),
            bounds.origin_pos.col_index.as_usize(),
            bounds.bounds_size.col_width.as_usize(),
        )
    }

    fn active_window(
        &self,
        state: &crate::tui::state::AppState,
    ) -> Option<crate::tui::pane_manager::Window> {
        state.pane_manager.slot_window(self.slot)
    }

    fn handle_scrollbar(
        &mut self,
        mouse: &MouseInput,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        window: &crate::tui::pane_manager::Window,
    ) -> EventPropagation {
        use crate::tui::pane_manager::Window;
        let state = &mut global_data.state;
        let target = self.scrollbar_target;
        let Some(scroll) = span_metrics(state, window, target) else {
            return EventPropagation::Propagate;
        };
        if matches!(window, Window::Terminal(_)) && scroll.scroll_max <= scroll.page_size {
            return EventPropagation::Propagate;
        }
        if let Some(to) = self
            .scrollbar
            .handle(mouse, scroll, crate::tui::pane_manager::WHEEL_STEP)
        {
            scroll_span(state, window, target, to);
        }
        EventPropagation::ConsumedRender
    }
}

impl PaneComponent {
    pub(crate) fn render_title_row(
        &self,
        ops: &mut RenderOpIRVec,
        pane_box: &FlexBox,
        focused: bool,
        state: &mut crate::tui::state::AppState,
    ) -> usize {
        use crate::tui::pane_manager::Window;
        let Some(window) = self.active_window(state) else {
            return 0;
        };
        match window {
            Window::FilePreview(_) => self.preview.render_title_row(ops, pane_box, focused, state),
            Window::Terminal(_) => self
                .terminal
                .render_title_row(ops, pane_box, focused, state),
            Window::GitLog(_) => self.git_log.render_title_row(ops, pane_box, focused, state),
            Window::CommitDiff(_) => self
                .commit_diff
                .render_title_row(ops, pane_box, focused, state),
            Window::Discussion(_) => self
                .discussion
                .render_title_row(ops, pane_box, focused, state),
            Window::Report(_) => self.report.render_title_row(ops, pane_box, focused, state),
            Window::Todo(_) => self.todo.render_title_row(ops, pane_box, focused, state),
        }
    }
}

/// Scrolls `window` to `target` as its kind clamps it: a terminal's scrollback is its own
/// buffer, a file preview's position is saved with the session.
fn scroll_to(
    state: &mut crate::tui::state::AppState,
    window: &crate::tui::pane_manager::Window,
    target: usize,
) {
    use crate::tui::pane_manager::Window;
    match window {
        Window::FilePreview(_)
        | Window::GitLog(_)
        | Window::CommitDiff(_)
        | Window::Report(_)
        | Window::Todo(_)
        | Window::Discussion(_) => {
            state.pane_manager.scroll_mut(window).scroll_to(target);
            if matches!(window, Window::FilePreview(_)) {
                state.mark_session_dirty();
            }
        }
        Window::Terminal(id) => {
            let Some(pane) = state.terminal_panes.get(id) else {
                return;
            };
            let mut pane = pane.lock();
            let scrollback_len = pane.ofs_buf.get_history_len();
            let clamped = target.min(scrollback_len);
            pane.scroll_offset = scrollback_len.saturating_sub(clamped);
            state.terminal_grabbed = false;
        }
    }
}

/// Scrolls what `target` names to `target_scroll`: the window's own scroll, or the
/// description under a git log's header, which the pane manager does not track.
fn scroll_span(
    state: &mut crate::tui::state::AppState,
    window: &crate::tui::pane_manager::Window,
    span: ScrollTarget,
    target_scroll: usize,
) {
    let ScrollTarget::GitLogBody(id) = span else {
        scroll_to(state, window, target_scroll);
        return;
    };
    let Some(win) = state.git_logs.get_mut(&id) else {
        return;
    };
    win.detail.scroll_to(target_scroll);
}

/// The scroll, content height and page size of what `target` names.
fn span_metrics(
    state: &crate::tui::state::AppState,
    window: &crate::tui::pane_manager::Window,
    target: ScrollTarget,
) -> Option<crate::tui::widgets::scrollbar::Scroll> {
    if let ScrollTarget::GitLogBody(id) = target {
        return Some(state.git_logs.get(&id)?.detail);
    }
    scroll_metrics(state, window)
}

/// The scroll, content height and page size of `window`; `None` for a missing or alternate terminal.
fn scroll_metrics(
    state: &crate::tui::state::AppState,
    window: &crate::tui::pane_manager::Window,
) -> Option<crate::tui::widgets::scrollbar::Scroll> {
    use crate::tui::pane_manager::Window;
    use crate::tui::widgets::scrollbar::Scroll;
    if let Window::Terminal(id) = window {
        let pane = state.terminal_panes.get(id)?.lock();
        if pane.ofs_buf.get_terminal_mode().active_screen_buffer == ActiveScreenBuffer::Alternate {
            return None;
        }
        let scrollback_len = pane.ofs_buf.get_history_len();
        let buffer_height = pane.ofs_buf.get_window_size().row_height.as_usize();
        let scroll = scrollback_len.saturating_sub(pane.scroll_offset.min(scrollback_len));
        return Some(Scroll {
            offset: scroll,
            page_size: buffer_height,
            scroll_max: scrollback_len + buffer_height,
        });
    }
    let mut scroll = state.pane_manager.scroll(window);
    // A commit diff scrolls past its content to bring the last file header to the top, even
    // when the diff fits; the bar shows the content alone, not that room.
    if let Window::CommitDiff(id) = window
        && let Some(view) = state.diff_views.get(id)
    {
        scroll.scroll_max =
            crate::tui::pane_manager::scroll_extent(view.rows().len(), scroll.page_size.max(1));
    }
    Some(scroll)
}

impl Component<crate::tui::state::AppState, crate::signal::AppSignal> for PaneComponent {
    fn reset(&mut self) {}

    fn get_id(&self) -> FlexBoxId {
        self.id
    }

    fn handle_event(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        input_event: InputEvent,
        has_focus: &mut HasFocus,
    ) -> CommonResult<EventPropagation> {
        use crate::tui::pane_manager::Window;
        let active_window = self.active_window(&global_data.state);

        // A drag ends with the window that started it.
        if !matches!(active_window, Some(Window::FilePreview(_))) {
            self.preview.cancel_drag(&mut global_data.state);
        }
        if !matches!(active_window, Some(Window::Terminal(_))) {
            self.terminal.cancel_drag(&mut global_data.state);
        }
        if !matches!(active_window.as_ref(), Some(Window::Discussion(_))) {
            self.discussion.cancel_drag(&mut global_data.state);
        }
        if !matches!(active_window.as_ref(), Some(Window::Report(_))) {
            self.report.cancel_drag(&mut global_data.state);
        }
        if !matches!(active_window.as_ref(), Some(Window::Todo(_))) {
            self.todo.cancel_drag(&mut global_data.state);
        }
        if !matches!(active_window.as_ref(), Some(Window::GitLog(_))) {
            self.git_log.cancel_drag(&mut global_data.state);
        }

        // An input selection ends with anything but the mouse on its own window.
        if let Some(window) = global_data.state.drag.input {
            let selecting = global_data
                .state
                .open_input(&window)
                .is_some_and(|input| input.selecting());
            if !selecting
                || active_window != Some(window)
                || !matches!(input_event, InputEvent::Mouse(_))
            {
                global_data.state.cancel_input_drag();
            }
        }

        // The window's input takes its clicks and drags before anything else.
        if let InputEvent::Mouse(mouse) = &input_event
            && let Some(window) = active_window
            && global_data.state.input_mouse(window, mouse)
        {
            return Ok(EventPropagation::ConsumedRender);
        }

        // Check for scrollbar mouse interaction first. Outside a drag, a row outside the
        // bar's rows is the window's, not the track's: the list of a git log sits over the
        // column its description's bar is in.
        if !global_data.state.drag.active
            && let InputEvent::Mouse(mouse) = input_event
            && let Some(ref window) = active_window
            && self.scrollbar.takes(&mouse)
        {
            // The bar takes its events before the todo component sees them.
            let _ = match window {
                Window::Todo(id) => crate::tui::panes::todo::TodoComponent::take_armed_delete(
                    &mut global_data.state,
                    *id,
                    &input_event,
                ),
                _ => None,
            };
            return Ok(self.handle_scrollbar(&mouse, global_data, window));
        }

        // Check for title bar range click.
        if let InputEvent::Mouse(mouse) = input_event
            && let Some(window) = active_window
            && let Window::FilePreview(key) = window
        {
            let (origin_row, origin_col, pane_width) = self.content_geometry();
            let title_bar_row = origin_row.saturating_sub(1);
            let col = mouse.pos.col_index.as_usize();
            let row = mouse.pos.row_index.as_usize();

            if row == title_bar_row
                && col >= origin_col
                && col < origin_col + pane_width
                && matches!(mouse.kind, MouseInputKind::MouseDown(Button::Left))
                && let Some((lo, hi)) = self.preview.range_at_title_col(
                    &global_data.state,
                    col - origin_col,
                    pane_width,
                )
            {
                crate::tui::panes::preview::scroll_to_ranges(
                    &mut global_data.state,
                    key,
                    &[(lo, hi).into()],
                );
                global_data.state.mark_session_dirty();
                return Ok(EventPropagation::ConsumedRender);
            }
        }

        if let InputEvent::Mouse(mouse) = input_event {
            let taken = match active_window {
                Some(Window::FilePreview(key)) => {
                    self.preview.handle_mouse(global_data, mouse, key)
                }
                Some(Window::Terminal(id)) => self.terminal.handle_mouse(global_data, mouse, id),
                Some(Window::CommitDiff(id)) => {
                    self.commit_diff.handle_mouse(global_data, mouse, id)
                }
                _ => false,
            };
            if taken {
                return Ok(EventPropagation::ConsumedRender);
            }
        }

        match active_window {
            Some(Window::FilePreview(_)) => r3bl_tui::Component::handle_event(
                &mut self.preview,
                global_data,
                input_event,
                has_focus,
            ),
            Some(Window::Terminal(_)) => r3bl_tui::Component::handle_event(
                &mut self.terminal,
                global_data,
                input_event,
                has_focus,
            ),
            Some(Window::GitLog(_)) => r3bl_tui::Component::handle_event(
                &mut self.git_log,
                global_data,
                input_event,
                has_focus,
            ),
            Some(Window::CommitDiff(_)) => r3bl_tui::Component::handle_event(
                &mut self.commit_diff,
                global_data,
                input_event,
                has_focus,
            ),
            Some(Window::Discussion(_)) => r3bl_tui::Component::handle_event(
                &mut self.discussion,
                global_data,
                input_event,
                has_focus,
            ),
            Some(Window::Report(_)) => r3bl_tui::Component::handle_event(
                &mut self.report,
                global_data,
                input_event,
                has_focus,
            ),
            Some(Window::Todo(_)) => r3bl_tui::Component::handle_event(
                &mut self.todo,
                global_data,
                input_event,
                has_focus,
            ),
            None => Ok(EventPropagation::Propagate),
        }
    }

    fn render(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        current_box: FlexBox,
        surface_bounds: VPBoundingBox,
        has_focus: &mut HasFocus,
    ) -> CommonResult {
        use crate::tui::pane_manager::Window;
        throws!({
            let mut title_ops = RenderOpIRVec::new();
            let focused =
                has_focus.get_id() == Some(self.id) && global_data.state.panes_have_keyboard();
            let active_window = self.active_window(&global_data.state);
            let title_height = self.render_title_row(
                &mut title_ops,
                &current_box,
                focused,
                &mut global_data.state,
            );

            let has_scrollbar = match active_window {
                Some(Window::Terminal(id)) => global_data
                    .state
                    .with_terminal(id, |pane| {
                        pane.ofs_buf.get_terminal_mode().active_screen_buffer
                            != ActiveScreenBuffer::Alternate
                    })
                    .unwrap_or(true),
                _ => true,
            };

            let bounds = current_box.style_adjusted_bounds;
            let origin = bounds.origin_pos + vp_height(title_height as u16);
            let size = bounds.bounds_size.col_width
                + (bounds.bounds_size.row_height - vp_height(title_height as u16));
            let content_box = FlexBox {
                style_adjusted_bounds: VPBoundingBox::new(origin, size),
                ..current_box
            };
            let scrollbar_col = if has_scrollbar {
                size.col_width - vp_width(1)
            } else {
                size.col_width
            };
            // A git log's list and header use the scrollbar column too: its only bar sits on
            // the description, which keeps that column free itself.
            let child_col = match active_window {
                Some(Window::GitLog(_)) => size.col_width,
                _ => scrollbar_col,
            };
            // Text read as prose sits inside the padding, its bar just inside the right one;
            // code, lists and terminals keep every column.
            let (top, side) = match active_window {
                Some(Window::Report(_)) => text_padding(global_data.state.padding, size),
                Some(Window::FilePreview(key)) if global_data.state.shows_markdown(key) => {
                    text_padding(global_data.state.padding, size)
                }
                _ => (0, 0),
            };
            let inner_bounds = FlexBox {
                style_adjusted_bounds: VPBoundingBox::new(
                    origin + vp_height(top as u16) + vp_width(side as u16),
                    vp_width(child_col.as_usize().saturating_sub(2 * side) as u16)
                        + vp_height(size.row_height.as_usize().saturating_sub(top) as u16),
                ),
                ..current_box
            };

            // Store content area geometry for scrollbar mouse event handling.
            self.content_box = content_box;

            // Push title ops first (display behind content).
            if title_height > 0 {
                global_data.pipeline.push(ZOrder::Normal, title_ops);
            }

            // Render active child component (pushes into global_data.pipeline).
            match active_window {
                Some(Window::Report(_)) => {
                    self.report
                        .render(global_data, inner_bounds, surface_bounds, has_focus)?
                }
                Some(Window::FilePreview(_)) => {
                    self.preview
                        .render(global_data, inner_bounds, surface_bounds, has_focus)?
                }
                Some(Window::Terminal(_)) => {
                    self.terminal
                        .render(global_data, inner_bounds, surface_bounds, has_focus)?
                }
                Some(Window::GitLog(_)) => {
                    self.git_log
                        .render(global_data, inner_bounds, surface_bounds, has_focus)?
                }
                Some(Window::CommitDiff(_)) => {
                    self.commit_diff
                        .render(global_data, inner_bounds, surface_bounds, has_focus)?
                }
                Some(Window::Discussion(_)) => {
                    self.discussion
                        .render(global_data, content_box, surface_bounds, has_focus)?
                }
                Some(Window::Todo(_)) => {
                    self.todo
                        .render(global_data, inner_bounds, surface_bounds, has_focus)?
                }
                None => {}
            };

            // What the bar covers: the whole pane, less the top padding of a prose window, but
            // for a Discussion, whose bar rides its body band inside the padding, and a git
            // log, whose bar is under its list and so scrolls the description beside the
            // fixed header.
            let (origin_row, origin_col, pane_cols) = self.content_geometry();
            let (first_row, rows, cols, target) = match active_window {
                Some(Window::Discussion(_)) => {
                    let (first_row, rows, cols) = self.discussion.scrollbar_track();
                    (first_row, rows, cols, ScrollTarget::Window)
                }
                Some(Window::GitLog(id)) => (
                    self.git_log.body_first_row(),
                    self.git_log.body_rows(),
                    pane_cols - self.git_log.body_side(),
                    ScrollTarget::GitLogBody(id),
                ),
                _ => (
                    top,
                    size.row_height.as_usize().saturating_sub(top),
                    pane_cols - side,
                    ScrollTarget::Window,
                ),
            };
            // No scrollbar is painted where the window has no scroll metrics (a terminal on
            // its alternate screen): that column belongs to the window.
            let scroll =
                active_window.and_then(|window| span_metrics(&global_data.state, &window, target));
            self.scrollbar_target = target;
            self.scrollbar.set_track(match scroll {
                Some(_) => crate::tui::widgets::scrollbar::Track {
                    origin_row,
                    origin_col,
                    cols,
                    first_row,
                    rows,
                },
                None => crate::tui::widgets::scrollbar::Track::default(),
            });

            if let Some(scroll) = scroll {
                let mut scrollbar_ops = RenderOpIRVec::new();
                self.scrollbar
                    .render(&mut scrollbar_ops, scroll, &global_data.state.theme);
                global_data.pipeline.push(ZOrder::Normal, scrollbar_ops);
            }
        });
    }
}

fn text_padding(padding: usize, size: VPSize) -> (usize, usize) {
    (
        crate::tui::widgets::padding::top(padding, size.row_height.as_usize()),
        crate::tui::widgets::padding::side(padding, size.col_width.as_usize()),
    )
}

/// The id of the first pane slot; each slot takes the next value.
const FIRST_PANE_ID: u8 = 2;

pub(crate) fn pane_id(slot: usize) -> FlexBoxId {
    FlexBoxId::new(FIRST_PANE_ID + slot.min(crate::tui::pane_manager::MAX_PANES - 1) as u8)
}

pub(crate) fn pane_slot(id: FlexBoxId) -> Option<usize> {
    let slot = usize::from(id.inner.checked_sub(FIRST_PANE_ID)?);
    (slot < crate::tui::pane_manager::MAX_PANES).then_some(slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pane_manager::Side;

    #[test]
    fn a_pane_slot_and_its_id_map_back_to_each_other() {
        for slot in 0..crate::tui::pane_manager::MAX_PANES {
            assert_eq!(pane_slot(pane_id(slot)), Some(slot));
        }
    }

    #[test]
    fn a_slot_past_the_last_pane_stays_on_the_last_pane() {
        let last = crate::tui::pane_manager::MAX_PANES - 1;
        assert_eq!(pane_id(last + 1), pane_id(last));
        assert_eq!(pane_slot(pane_id(last + 1)), Some(last));
    }

    /// A preview of two lines in slot 0 of an 80x24 screen, rendered once for its geometry.
    struct PreviewFixture {
        _dir: tempfile::TempDir,
        component: BoxedSafeComponent<crate::tui::state::AppState, crate::signal::AppSignal>,
        global_data: GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        origin: VPPos,
    }

    impl PreviewFixture {
        fn new() -> Self {
            use crate::loader::FileKey;
            use crate::tui::pane_manager::Window;
            use crate::tui::state::AppState;
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("sample.txt");
            std::fs::write(&path, "foo beta gamma\nsecond line here\n").unwrap();
            let file =
                crate::loader::LoadedFile::load(camino::Utf8PathBuf::from_path_buf(path).unwrap())
                    .unwrap();
            let mut state = AppState::for_test_with_files(
                vec![file],
                camino::Utf8PathBuf::from("/tmp/nowhere"),
            );
            let window = Window::FilePreview(FileKey(0));
            state.pane_manager.push_window(window, Side::After);
            state.pane_manager.set_focus(window);
            let size = vp_width(80) + vp_height(24);
            state.pane_manager.relayout(size);
            let pane_box = *state.pane_manager.slot_box(0).unwrap();
            let mut global_data = crate::tui::test_support::global_data(state);
            let mut component = PaneComponent::new_boxed(0, pane_id(0));
            let origin = pane_box.style_adjusted_bounds.origin_pos;
            component
                .render(
                    &mut global_data,
                    pane_box,
                    VPBoundingBox::new(origin, size),
                    &mut HasFocus::default(),
                )
                .unwrap();
            Self {
                _dir: dir,
                component,
                global_data,
                origin,
            }
        }

        /// A mouse event on character `col` of line `line` (0-based), past the gutter.
        fn mouse(&mut self, kind: MouseInputKind, line: usize, col: usize) -> EventPropagation {
            let pos = vp_col(self.origin.col_index.as_u16() + 3 + col as u16)
                + vp_row(self.origin.row_index.as_u16() + 1 + line as u16);
            self.component
                .handle_event(
                    &mut self.global_data,
                    InputEvent::Mouse(MouseInput {
                        pos,
                        kind,
                        maybe_modifier_keys: None,
                    }),
                    &mut HasFocus::default(),
                )
                .unwrap()
        }

        fn selection(&self) -> Option<(usize, usize)> {
            use crate::tui::selection::SelPoint;
            let sel = self.global_data.state.text_selection.as_ref()?;
            match (sel.start, sel.end) {
                (SelPoint::Preview { offset: start }, SelPoint::Preview { offset: end }) => {
                    Some((start, end))
                }
                _ => None,
            }
        }
    }

    /// A rendered markdown preview sits inside the padding, its bar just inside the right
    /// one, below the top padding; a click maps from the inset text, and one in the padding
    /// selects nothing.
    #[test]
    fn a_markdown_preview_is_padded_and_clicks_map_from_its_inset_text() {
        use crate::loader::FileKey;
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::SelPoint;
        use crate::tui::state::AppState;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.md");
        std::fs::write(&path, "foo bar baz\n").unwrap();
        let file =
            crate::loader::LoadedFile::load(camino::Utf8PathBuf::from_path_buf(path).unwrap())
                .unwrap();
        let mut state =
            AppState::for_test_with_files(vec![file], camino::Utf8PathBuf::from("/tmp/nowhere"));
        let window = Window::FilePreview(FileKey(0));
        state.pane_manager.push_window(window, Side::After);
        state.pane_manager.set_focus(window);
        assert!(state.shows_markdown(FileKey(0)));
        let size = vp_width(80) + vp_height(24);
        state.pane_manager.relayout(size);
        let pane_box = *state.pane_manager.slot_box(0).unwrap();
        let mut global_data = crate::tui::test_support::global_data(state);
        let mut component = PaneComponent::new(0, pane_id(0));
        let origin = pane_box.style_adjusted_bounds.origin_pos;
        component
            .render(
                &mut global_data,
                pane_box,
                VPBoundingBox::new(origin, size),
                &mut HasFocus::default(),
            )
            .unwrap();

        let (origin_row, origin_col, pane_cols) = component.content_geometry();
        let content_rows = component
            .content_box
            .style_adjusted_bounds
            .bounds_size
            .row_height
            .as_usize();
        let track = component.scrollbar.track();
        assert_eq!(track.first_row, 1, "one row of padding above the text");
        assert_eq!(track.rows, content_rows - 1);
        assert_eq!(
            track.cols,
            pane_cols - 2,
            "the bar is inside the right padding"
        );
        assert_eq!(
            global_data.state.pane_manager.window_page_width(&window),
            pane_cols - 2 * 2 - 1
        );

        let mut press = |col: usize| {
            let click = InputEvent::Mouse(MouseInput {
                pos: vp_col(col as u16) + vp_row((origin_row + 1) as u16),
                kind: MouseInputKind::MouseDown(Button::Left),
                maybe_modifier_keys: None,
            });
            component
                .handle_event(&mut global_data, click, &mut HasFocus::default())
                .unwrap();
            global_data.state.text_selection.take().map(|sel| sel.start)
        };
        assert_eq!(
            press(origin_col + 1),
            None,
            "the left padding selects nothing"
        );
        assert_eq!(
            press(origin_col + 2 + 4),
            Some(SelPoint::Markdown { offset: 4 }),
            "the click lands on `bar`"
        );
    }

    /// A click on the rightmost column of a full-screen program reaches the program.
    #[test]
    fn a_click_on_the_rightmost_column_of_a_full_screen_program_reaches_it() {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::terminal::state::TerminalPane;
        use crate::tui::state::AppState;
        let (mut pane, mut rx) = TerminalPane::for_test(vp_width(20) + vp_height(5));
        let _unused = pane
            .ofs_buf
            .apply_ansi_bytes("\x1b[?1049h\x1b[?1000h\x1b[?1006h");
        let mut state = AppState::blank_for_test();
        state
            .terminal_panes
            .insert(0, std::sync::Arc::new(parking_lot::Mutex::new(pane)));
        state
            .pane_manager
            .push_window(Window::Terminal(0), Side::After);
        state.pane_manager.set_focus(Window::Terminal(0));
        state.terminal_grabbed = true;
        let size = vp_width(80) + vp_height(24);
        state.pane_manager.relayout(size);
        let pane_box = *state.pane_manager.slot_box(0).unwrap();
        let mut global_data = crate::tui::test_support::global_data(state);
        let mut component = PaneComponent::new_boxed(0, pane_id(0));
        let origin = pane_box.style_adjusted_bounds.origin_pos;
        let bounds = VPBoundingBox::new(origin, size);
        component
            .render(&mut global_data, pane_box, bounds, &mut HasFocus::default())
            .unwrap();

        let last_col = origin.col_index.as_u16()
            + pane_box
                .style_adjusted_bounds
                .bounds_size
                .col_width
                .as_u16()
            - 1;
        let click = InputEvent::Mouse(MouseInput {
            pos: vp_col(last_col) + vp_row(origin.row_index.as_u16() + 1),
            kind: MouseInputKind::MouseDown(Button::Left),
            maybe_modifier_keys: None,
        });
        // Rendering may have sent a resize first; only a write is the click.
        while rx.try_recv().is_ok() {}
        component
            .handle_event(&mut global_data, click, &mut HasFocus::default())
            .unwrap();
        assert!(
            matches!(rx.try_recv(), Ok(PtyInputEvent::Write(_))),
            "the click was written to the program"
        );
    }

    /// A git log window in slot 0 of a 80x24 screen, rendered once: its description's bar
    /// is what the pane leaves in its scrollbar's track, and its list is above it.
    struct GitLogFixture {
        global_data: crate::tui::test_support::GlobalDataForTests,
        component: PaneComponent,
        origin_row: usize,
        col_count: usize,
        id: usize,
    }

    impl GitLogFixture {
        fn new(detail_offset: usize) -> Self {
            use crate::tui::pane_manager::Window;
            use crate::tui::panes::git_log::state::GitLogWindowState;
            use crate::tui::state::AppState;
            let id = 0;
            let commit = [7u8; 20];
            let mut state = AppState::blank_for_test();
            state
                .pane_manager
                .push_window(Window::GitLog(id), Side::After);
            state.pane_manager.set_focus(Window::GitLog(id));
            let win = GitLogWindowState {
                list: Some(std::sync::Arc::new(crate::git::log::LogHistory {
                    entries: vec![crate::git::log::LogEntry {
                        id: commit,
                        summary: "feat: one".to_string(),
                        date: crate::util::time::format_log_time(0, 0),
                    }],
                    truncated: false,
                    refs: std::collections::HashMap::new(),
                    head: Some(commit),
                })),
                detail: crate::tui::widgets::scrollbar::Scroll {
                    offset: detail_offset,
                    ..crate::tui::widgets::scrollbar::Scroll::default()
                },
                ..GitLogWindowState::default()
            };
            state.git_logs.insert(id, win);
            // A description long enough to scroll: sixty paragraphs of one line each.
            let body = (0..60)
                .map(|i| format!("A line of the description, number {i}."))
                .collect::<Vec<_>>()
                .join("\n\n");
            state.commit_headers.finish(
                commit,
                Ok(std::sync::Arc::new(crate::git::log::CommitHeader {
                    id: commit,
                    author: crate::git::log::Signature {
                        name: "Test".to_string(),
                        email: "test@example.com".to_string(),
                        date: crate::util::time::format_log_time(0, 0),
                        when: (0, 0),
                    },
                    committer: crate::git::log::Signature {
                        name: "Test".to_string(),
                        email: "test@example.com".to_string(),
                        date: crate::util::time::format_log_time(0, 0),
                        when: (0, 0),
                    },
                    message: format!("feat: one\n\n{body}\n"),
                })),
            );
            let size = vp_width(80) + vp_height(24);
            state.pane_manager.relayout(size);
            let pane_box = *state.pane_manager.slot_box(0).unwrap();
            let mut global_data = crate::tui::test_support::global_data(state);
            let mut component = PaneComponent::new(0, pane_id(0));
            let origin = pane_box.style_adjusted_bounds.origin_pos;
            component
                .render(
                    &mut global_data,
                    pane_box,
                    VPBoundingBox::new(origin, size),
                    &mut HasFocus::default(),
                )
                .unwrap();
            let (origin_row, _, col_count) = component.content_geometry();
            Self {
                global_data,
                component,
                origin_row,
                col_count,
                id,
            }
        }

        /// A click in the description's scrollbar column, inside the right padding, on
        /// content row `row`.
        fn click_at(&mut self, row: usize) {
            let col = self.col_count - 1 - self.component.git_log.body_side();
            let click = InputEvent::Mouse(MouseInput {
                pos: vp_col(col as u16) + vp_row(row as u16),
                kind: MouseInputKind::MouseDown(Button::Left),
                maybe_modifier_keys: None,
            });
            self.component
                .handle_event(&mut self.global_data, click, &mut HasFocus::default())
                .unwrap();
        }
    }

    /// The bar of a git log is the description's: it starts under the list, its rows are the
    /// description's, and moving it moves `detail` — not the list's scroll.
    #[test]
    fn the_git_log_scrollbar_moves_the_description_under_its_header() {
        use crate::tui::pane_manager::Window;
        let mut fixture = GitLogFixture::new(0);
        let span = fixture.component.scrollbar.track();
        assert_eq!(
            fixture.component.scrollbar_target,
            ScrollTarget::GitLogBody(fixture.id)
        );
        assert!(span.first_row > 0, "the bar starts under the list");
        assert_eq!(span.rows, fixture.component.git_log.body_rows());

        let row = fixture.origin_row + span.first_row + span.rows / 3;
        fixture.click_at(row);

        let state = &fixture.global_data.state;
        assert!(
            state.git_logs[&fixture.id].detail.offset > 0,
            "the description moved"
        );
        let window = Window::GitLog(fixture.id);
        assert_eq!(
            state.pane_manager.scroll(&window).offset,
            0,
            "the list did not move"
        );
    }

    /// A click in the last column above the bar is the list's: the list sits over the column
    /// the description's bar is in, and its rows are no stretch of that track.
    #[test]
    fn a_click_in_the_scrolling_column_above_the_bar_is_not_the_track() {
        let mut fixture = GitLogFixture::new(0);
        let top = fixture.origin_row;
        fixture.click_at(top);
        assert_eq!(
            fixture.global_data.state.git_logs[&fixture.id]
                .detail
                .offset,
            0,
            "the click did not drag the description's track"
        );
    }

    /// The bar of a commit diff shows its content: the window scrolls past the end to bring
    /// the last file header to the top even when the diff fits, and that room is not
    /// content there is none of.
    #[test]
    fn the_bar_of_a_diff_that_fits_shows_the_content_not_the_overscroll_room() {
        use crate::git::diff::CommitDiff;
        use crate::git::diff::DiffTarget;
        use crate::git::diff::{DiffKind, FileStatus};
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::diff_view::DiffMode;
        use crate::tui::panes::diff_view::DiffViewState;
        use crate::tui::state::AppState;
        let id = DiffTarget::commit([7u8; 20]);
        let window = Window::CommitDiff(id);
        let mut state = AppState::blank_for_test();
        let diff = CommitDiff {
            summary: None,
            lines: std::sync::Arc::new(vec![crate::git::diff::DiffLine {
                kind: DiffKind::Context,
                text: "one".to_string(),
            }]),
            files: vec![crate::git::diff::DiffFile {
                path: "x".to_string(),
                status: FileStatus::Modified,
                lines: 0..1,
                added: 1,
                removed: 1,
                binary: false,
            }],
        };
        state.diff_views.insert(
            id,
            DiffViewState::new(&diff, Some(FileStatus::Deleted), DiffMode::Unified),
        );
        let rows = state.diff_views[&id].rows().len();
        state.pane_manager.scroll_mut(&window).page_size = 24;
        // What the window itself allows: past the content, until the header is on top.
        state.pane_manager.scroll_mut(&window).scroll_max = rows + 24;
        let fits = scroll_metrics(&state, &window).expect("a diff has metrics");
        assert_eq!(
            fits.scroll_max, rows,
            "the content, not the overscroll room"
        );
        assert_eq!(
            fits.max_offset(),
            0,
            "nothing scrolls, so the thumb fills the track"
        );

        state.pane_manager.scroll_mut(&window).page_size = 2;
        let tall = scroll_metrics(&state, &window).expect("a diff has metrics");
        assert_eq!(
            tall.scroll_max,
            crate::tui::pane_manager::scroll_extent(rows, 2),
            "content taller than the pane is what it always was"
        );
    }

    /// The release that ends a drag goes to whatever the pointer is over, so a drag started
    /// on the bar and released over the pane next door never ends: the bar is still dragging.
    /// The press after it must not go on dragging either — it is a click on the preview, and
    /// selects the word under it.
    #[test]
    fn a_press_after_a_release_lost_beside_the_bar_selects_the_text_under_it() {
        use crate::loader::FileKey;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.txt");
        let text = (0..200).map(|i| format!("line {i}\n")).collect::<String>();
        std::fs::write(&path, text).unwrap();
        let file =
            crate::loader::LoadedFile::load(camino::Utf8PathBuf::from_path_buf(path).unwrap())
                .unwrap();
        let mut state =
            AppState::for_test_with_files(vec![file], camino::Utf8PathBuf::from("/tmp/nowhere"));
        let (left, right) = (Window::FilePreview(FileKey(0)), Window::Report(0));
        for window in [right, left].iter() {
            state.pane_manager.push_window(*window, Side::After);
        }
        state.pane_manager.set_focus(left);
        let size = vp_width(80) + vp_height(24);
        state.pane_manager.relayout(size);
        let pane_box = *state.pane_manager.slot_box(0).unwrap();
        let bounds = pane_box.style_adjusted_bounds.bounds_size;
        let origin = pane_box.style_adjusted_bounds.origin_pos;
        let mut global_data = crate::tui::test_support::global_data(state);
        let mut component = PaneComponent::new(0, pane_id(0));
        component
            .render(
                &mut global_data,
                pane_box,
                VPBoundingBox::new(origin, size),
                &mut HasFocus::default(),
            )
            .unwrap();

        let bar = vp_col(origin.col_index.as_u16() + bounds.col_width.as_u16() - 1)
            + vp_row(origin.row_index.as_u16() + 2);
        let content = vp_col(origin.col_index.as_u16() + 3) + vp_row(origin.row_index.as_u16() + 2);
        let mouse = |pos, kind| {
            InputEvent::Mouse(MouseInput {
                pos,
                kind,
                maybe_modifier_keys: None,
            })
        };

        component
            .handle_event(
                &mut global_data,
                mouse(bar, MouseInputKind::MouseDown(Button::Left)),
                &mut HasFocus::default(),
            )
            .unwrap();
        assert_eq!(
            global_data.state.pane_manager.scroll(&left).offset,
            0,
            "the press landed on the thumb"
        );
        component
            .handle_event(
                &mut global_data,
                mouse(content, MouseInputKind::MouseDown(Button::Left)),
                &mut HasFocus::default(),
            )
            .unwrap();
        assert!(
            global_data.state.text_selection.is_some(),
            "the press after the lost release clicks the text"
        );
        assert_eq!(
            global_data.state.pane_manager.scroll(&left).offset,
            0,
            "and does not scroll what the bar scrolls"
        );
    }

    /// A pane under a modal takes no key, so its title must not say it has the keyboard:
    /// the modal is the only thing on screen that does.
    #[test]
    fn the_title_of_a_focused_pane_is_not_the_focused_one_under_a_modal() {
        use crate::tui::modal::Modal;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        let window = Window::Report(0);
        crate::tui::panes::report_pane::ReportComponent::show(
            &mut state,
            "title".to_string(),
            "body".to_string(),
        );
        state.pane_manager.set_focus(window);
        let size = vp_width(40) + vp_height(10);
        state.pane_manager.relayout(size);
        let theme = state.theme.clone();
        let mut global_data = crate::tui::test_support::global_data(state);
        let pane_box = *global_data.state.pane_manager.slot_box(0).unwrap();
        let mut component = PaneComponent::new(0, pane_id(0));
        let mut has_focus = HasFocus::default();
        has_focus.set_id(pane_id(0));
        let title_bg = |global_data: &mut crate::tui::test_support::GlobalDataForTests,
                        component: &mut PaneComponent,
                        has_focus: &mut HasFocus| {
            global_data.pipeline = render_pipeline!();
            component
                .render(
                    global_data,
                    pane_box,
                    VPBoundingBox::new(pane_box.style_adjusted_bounds.origin_pos, size),
                    has_focus,
                )
                .unwrap();
            global_data
                .pipeline
                .get(&ZOrder::Normal)
                .list
                .iter()
                .find_map(|op| match op {
                    RenderOpIR::PaintTextWithAttributes(text, Some(style))
                        if text.contains("title") =>
                    {
                        style.color_bg
                    }
                    _ => None,
                })
        };
        assert_eq!(
            title_bg(&mut global_data, &mut component, &mut has_focus),
            theme.ui.selection.tui(),
            "focused, the title wears the selection color"
        );

        Modal::open(&mut global_data.state, Modal::WindowPicker);
        assert_eq!(
            title_bg(&mut global_data, &mut component, &mut has_focus),
            theme.ui.statusline_bg.tui(),
            "under a modal, the same title wears the unfocused colors"
        );
    }

    #[test]
    fn a_click_on_a_preview_selects_its_word_and_a_drag_extends_it() {
        let mut fixture = PreviewFixture::new();
        let down = MouseInputKind::MouseDown(Button::Left);
        let drag = MouseInputKind::MouseDrag(Button::Left);
        assert!(matches!(
            fixture.mouse(down, 0, 5),
            EventPropagation::ConsumedRender
        ));
        assert_eq!(
            fixture.selection(),
            Some((4, 4)),
            "a click starts the selection at the start of its word"
        );
        assert!(fixture.global_data.state.drag.active);
        fixture.mouse(drag, 0, 11);
        assert_eq!(
            fixture.selection(),
            Some((4, 14)),
            "from the clicked word to the end of the one under the pointer"
        );
        fixture.mouse(drag, 1, 3);
        assert_eq!(
            fixture.selection(),
            Some((4, 15 + 3)),
            "another line: from the clicked word to the pointer"
        );
    }

    #[test]
    fn three_quick_clicks_on_a_preview_select_its_line() {
        let mut fixture = PreviewFixture::new();
        let down = MouseInputKind::MouseDown(Button::Left);
        // No MouseUp: it copies. The highlight keeps the second click off the language server.
        fixture.global_data.state.symbol_highlights.push(
            crate::tui::symbols::SymbolHighlightGroup {
                qualified_name: "beta".to_string(),
                origin_file: crate::loader::FileKey(0),
                origin_line: 0,
                origin_char: 4,
                origin_word: Some("beta".to_string()),
                origin_byte_start: Some(4),
                origin_byte_end: Some(8),
                color: RgbValue::from_u8(255, 0, 0),
                locations: Vec::new(),
                needs_rebuild: false,
            },
        );
        fixture.mouse(down, 0, 5);
        assert_eq!(fixture.selection(), Some((4, 4)), "first click");
        fixture.mouse(down, 0, 5);
        assert_eq!(
            fixture.selection(),
            Some((4, 4)),
            "the second click leaves the selection alone"
        );
        assert!(
            fixture.global_data.state.symbol_highlights.is_empty(),
            "and removes the highlight under it"
        );
        fixture.mouse(down, 0, 5);
        assert_eq!(fixture.selection(), Some((0, 14)), "the third: the line");
        assert!(fixture.global_data.state.drag.active);
    }
}
