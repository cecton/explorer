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
    conversation_tree: crate::tui::panes::conversation_tree::ConversationTreeComponent,
    discussion: crate::tui::panes::discussion::DiscussionComponent,
    preview: crate::tui::panes::preview::FilePreviewComponent,
    terminal: crate::tui::panes::terminal::TerminalPaneComponent,
    /// The content area (below the title bar), including the scrollbar column; the
    /// scrollbar's mouse events are read against it.
    content_box: FlexBox,
    /// The rows the scrollbar spans, and the first of them: a git log's bar is under its
    /// list, not beside it.
    scrollbar_span: ScrollbarSpan,
    /// Whether the user is currently dragging the scrollbar thumb.
    scrollbar_dragging: bool,
    /// (scroll, rel_y) at thumb grab time (None if drag started on track).
    scrollbar_grab_state: Option<(usize, usize)>,
}

/// The rows of a window's scrollbar: where it starts, how many rows it covers, and what it
/// scrolls. Every window has one; a git log's begins under its list, so only the
/// description beside the header gets a bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollbarSpan {
    /// Rows from the top of the content area to the bar's first row.
    pub first_row: usize,
    pub rows: usize,
    pub target: ScrollTarget,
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
        use crate::tui::panes::conversation_tree::ConversationTreeComponent;
        use crate::tui::panes::discussion::DiscussionComponent;
        use crate::tui::panes::git_log::GitLogPaneComponent;
        use crate::tui::panes::preview::FilePreviewComponent;
        use crate::tui::panes::report_pane::ReportComponent;
        use crate::tui::panes::terminal::TerminalPaneComponent;
        Self {
            id,
            slot,
            git_log: GitLogPaneComponent::new(id),
            commit_diff: CommitDiffPaneComponent::new(id),
            report: ReportComponent::new(id),
            conversation_tree: ConversationTreeComponent::new(id),
            discussion: DiscussionComponent::new(id),
            preview: FilePreviewComponent::new(id),
            terminal: TerminalPaneComponent::new(id, slot),
            content_box: FlexBox::default(),
            scrollbar_span: ScrollbarSpan::default(),
            scrollbar_dragging: false,
            scrollbar_grab_state: None,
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
        mouse: MouseInput,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        window: &crate::tui::pane_manager::Window,
    ) -> EventPropagation {
        use crate::tui::pane_manager::Window;
        let row = mouse.pos.row_index.as_usize();
        let (origin_row, _, _) = self.content_geometry();
        let span = self.scrollbar_span;
        // Rows are counted from the bar's own first row: a git log's bar starts under its
        // list, and the rows above it are the list's, not a stretch of the track.
        let rel_y = row.saturating_sub(origin_row + span.first_row);

        let state = &mut global_data.state;
        let Some((scroll, scroll_max, page_size)) = span_metrics(state, window, span.target) else {
            return EventPropagation::Propagate;
        };
        if matches!(window, Window::Terminal(_)) && scroll_max <= page_size {
            return EventPropagation::Propagate;
        }
        let scrollbar_height = span.rows;

        match mouse.kind {
            MouseInputKind::MouseDown(Button::Left) => {
                if scroll_max > page_size && scrollbar_height > 0 {
                    let thumb_height = thumb_size(scrollbar_height, page_size, scroll_max);
                    let thumb_pos = thumb_position(
                        scroll,
                        scrollbar_height,
                        thumb_height,
                        scroll_max,
                        page_size,
                    );
                    if rel_y >= thumb_pos && rel_y < thumb_pos + thumb_height {
                        // Grab the thumb: snapshot current state, no scroll jump.
                        self.scrollbar_dragging = true;
                        self.scrollbar_grab_state = Some((scroll, rel_y));
                        return EventPropagation::ConsumedRender;
                    } else {
                        // Click on track: jump directly to clicked position.
                        self.scrollbar_dragging = true;
                        self.scrollbar_grab_state = None;
                        let target = scroll_from_y(rel_y, scrollbar_height, scroll_max, page_size);
                        scroll_span(state, window, span.target, target);
                    }
                }
                EventPropagation::ConsumedRender
            }
            MouseInputKind::MouseDrag(Button::Left) if self.scrollbar_dragging => {
                if scroll_max > page_size && scrollbar_height > 0 {
                    let target = if let Some((grab_scroll, grab_rel_y)) = self.scrollbar_grab_state
                    {
                        let thumb_height = thumb_size(scrollbar_height, page_size, scroll_max);
                        let denom = (scrollbar_height - thumb_height).max(1);
                        let range = scroll_max - page_size;
                        let delta_y = (rel_y as isize) - (grab_rel_y as isize);
                        let delta_scroll = delta_y * (range as isize) / (denom as isize);
                        ((grab_scroll as isize) + delta_scroll).max(0) as usize
                    } else {
                        scroll_from_y(rel_y, scrollbar_height, scroll_max, page_size)
                    };
                    scroll_span(state, window, span.target, target);
                }
                EventPropagation::ConsumedRender
            }
            MouseInputKind::MouseUp(Button::Left) => {
                self.scrollbar_dragging = false;
                self.scrollbar_grab_state = None;
                EventPropagation::ConsumedRender
            }
            MouseInputKind::ScrollUp => {
                let target = scroll.saturating_sub(crate::tui::pane_manager::WHEEL_STEP);
                scroll_span(state, window, span.target, target);
                EventPropagation::ConsumedRender
            }
            MouseInputKind::ScrollDown => {
                let target = scroll.saturating_add(crate::tui::pane_manager::WHEEL_STEP);
                scroll_span(state, window, span.target, target);
                EventPropagation::ConsumedRender
            }
            _ => EventPropagation::ConsumedRender,
        }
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
            Window::ConversationTree => self
                .conversation_tree
                .render_title_row(ops, pane_box, focused, state),
            Window::Discussion(_) => self
                .discussion
                .render_title_row(ops, pane_box, focused, state),
            Window::Report(_) => self.report.render_title_row(ops, pane_box, focused, state),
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
        | Window::ConversationTree
        | Window::Discussion(_) => {
            state.pane_manager.set_window_scroll(window, target);
            state.pane_manager.clamp_scroll(window);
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
    let max = win.body_scroll_max.saturating_sub(win.body_page_size);
    win.detail_scroll = target_scroll.min(max);
}

/// The scroll, content height and page size of what `target` names.
fn span_metrics(
    state: &crate::tui::state::AppState,
    window: &crate::tui::pane_manager::Window,
    target: ScrollTarget,
) -> Option<(usize, usize, usize)> {
    if let ScrollTarget::GitLogBody(id) = target {
        let win = state.git_logs.get(&id)?;
        return Some((win.detail_scroll, win.body_scroll_max, win.body_page_size));
    }
    scroll_metrics(state, window)
}

/// The scroll, content height and page size of `window`; `None` for a missing or alternate terminal.
fn scroll_metrics(
    state: &crate::tui::state::AppState,
    window: &crate::tui::pane_manager::Window,
) -> Option<(usize, usize, usize)> {
    use crate::tui::pane_manager::Window;
    if let Window::Terminal(id) = window {
        let pane = state.terminal_panes.get(id)?.lock();
        if pane.ofs_buf.get_terminal_mode().active_screen_buffer == ActiveScreenBuffer::Alternate {
            return None;
        }
        let scrollback_len = pane.ofs_buf.get_history_len();
        let buffer_height = pane.ofs_buf.get_window_size().row_height.as_usize();
        let scroll = scrollback_len.saturating_sub(pane.scroll_offset.min(scrollback_len));
        return Some((scroll, scrollback_len + buffer_height, buffer_height));
    }
    Some((
        state.pane_manager.window_scroll(window),
        state.pane_manager.window_scroll_max(window),
        state.pane_manager.window_page_size(window),
    ))
}

pub(super) fn thumb_size(scrollbar_height: usize, page_size: usize, scroll_max: usize) -> usize {
    std::cmp::max(1, (scrollbar_height * page_size) / scroll_max.max(1))
}

pub(super) fn thumb_position(
    scroll: usize,
    scrollbar_height: usize,
    thumb_height: usize,
    scroll_max: usize,
    page_size: usize,
) -> usize {
    if scroll_max <= page_size {
        0
    } else {
        (scroll * (scrollbar_height - thumb_height)) / (scroll_max - page_size)
    }
}

fn scroll_from_y(
    rel_y: usize,
    scrollbar_height: usize,
    scroll_max: usize,
    page_size: usize,
) -> usize {
    if scroll_max <= page_size || scrollbar_height == 0 {
        return 0;
    }
    (rel_y * (scroll_max - page_size)) / (scrollbar_height.saturating_sub(1).max(1))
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
        if !matches!(active_window.as_ref(), Some(Window::GitLog(_))) {
            self.git_log.cancel_drag(&mut global_data.state);
        }

        // An input selection ends with anything but the mouse on its own window.
        if let Some(window) = global_data.state.input_drag {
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

        // Check for scrollbar mouse interaction first.
        if !global_data.state.mouse_drag_active
            && let InputEvent::Mouse(mouse) = input_event
        {
            let col = mouse.pos.col_index.as_usize();
            let row = mouse.pos.row_index.as_usize();
            let (origin_row, origin_col, col_count) = self.content_geometry();
            let scrollbar_col = origin_col + col_count.saturating_sub(1);
            let span = self.scrollbar_span;
            let top_row = origin_row + span.first_row;
            let bottom_row = top_row + span.rows;

            // A row outside the bar's span is the window's, not the track's: the list of a
            // git log sits over the column its description's bar is in.
            let in_vertical = if self.scrollbar_dragging {
                row >= top_row
            } else {
                row >= top_row && row < bottom_row
            };
            let in_horizontal = col == scrollbar_col
                || (self.scrollbar_dragging && col >= origin_col && col < origin_col + col_count);

            if span.rows > 0
                && in_vertical
                && in_horizontal
                && let Some(ref window) = active_window
            {
                return Ok(self.handle_scrollbar(mouse, global_data, window));
            }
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
                    &[(lo, hi)],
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
            Some(Window::ConversationTree) => r3bl_tui::Component::handle_event(
                &mut self.conversation_tree,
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
            let focused = has_focus.get_id() == Some(self.id);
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
            let inner_bounds = FlexBox {
                style_adjusted_bounds: VPBoundingBox::new(origin, child_col + size.row_height),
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
                Some(Window::ConversationTree) => self.conversation_tree.render(
                    global_data,
                    inner_bounds,
                    surface_bounds,
                    has_focus,
                )?,
                Some(Window::Discussion(_)) => {
                    self.discussion
                        .render(global_data, content_box, surface_bounds, has_focus)?
                }
                None => {}
            };

            // What the bar covers: the whole pane, but for a Discussion, which keeps its
            // input out of the column, and a git log, whose bar is under its list and so
            // scrolls the description beside the fixed header.
            let span = match active_window {
                Some(Window::Discussion(_)) => ScrollbarSpan {
                    first_row: 0,
                    rows: self.discussion.scrollbar_rows(),
                    target: ScrollTarget::Window,
                },
                Some(Window::GitLog(id)) => ScrollbarSpan {
                    first_row: self.git_log.body_first_row(),
                    rows: self.git_log.body_rows(),
                    target: ScrollTarget::GitLogBody(id),
                },
                _ => ScrollbarSpan {
                    first_row: 0,
                    rows: size.row_height.as_usize(),
                    target: ScrollTarget::Window,
                },
            };
            // No scrollbar is painted where the window has no scroll metrics (a terminal on
            // its alternate screen): that column belongs to the window.
            let has_scrollbar = active_window.is_some_and(|window| {
                span_metrics(&global_data.state, &window, span.target).is_some()
            });
            self.scrollbar_span = if has_scrollbar {
                span
            } else {
                ScrollbarSpan::default()
            };

            // Render scrollbar on the rightmost column if there's an active window.
            if let Some(window) = active_window {
                let span = self.scrollbar_span;
                let Some((scroll, scroll_max, page_size)) =
                    span_metrics(&global_data.state, &window, span.target)
                else {
                    return Ok(());
                };
                let mut scrollbar_ops = RenderOpIRVec::new();
                render_scrollbar(
                    &mut scrollbar_ops,
                    &content_box,
                    span.first_row,
                    span.rows,
                    scroll,
                    scroll_max,
                    page_size,
                    &global_data.state.theme,
                );
                global_data.pipeline.push(ZOrder::Normal, scrollbar_ops);
            }
        });
    }
}
#[allow(clippy::too_many_arguments)]
fn render_scrollbar(
    render_ops: &mut RenderOpIRVec,
    content_box: &FlexBox,
    first_row: usize,
    visible_rows: usize,
    scroll: usize,
    scroll_max: usize,
    page_size: usize,
    theme: &crate::tui::theme::HelixTheme,
) {
    if visible_rows == 0 {
        return;
    }

    let origin = content_box.style_adjusted_bounds.origin_pos;
    let scroll_col = (content_box
        .style_adjusted_bounds
        .bounds_size
        .col_width
        .as_usize())
    .saturating_sub(1);

    let track_bg = theme.ui.scroll_track;
    let thumb_bg = theme.ui.scroll_thumb;

    // Double the vertical resolution using half-block characters.
    let sub_rows = visible_rows * 2;
    let sub_thumb = std::cmp::max(1, (sub_rows * page_size) / scroll_max.max(1));
    let sub_thumb_start = if scroll_max <= page_size {
        0
    } else {
        (scroll * (sub_rows - sub_thumb)) / (scroll_max - page_size)
    };

    for row_offset in 0..visible_rows {
        let sub_top = row_offset * 2;
        let sub_bot = row_offset * 2 + 1;

        let in_top = sub_top >= sub_thumb_start && sub_top < sub_thumb_start + sub_thumb;
        let in_bot = sub_bot >= sub_thumb_start && sub_bot < sub_thumb_start + sub_thumb;

        let (ch, bg) = match (in_top, in_bot) {
            (true, true) => ('█', thumb_bg),
            (true, false) => ('▀', thumb_bg),
            (false, true) => ('▄', thumb_bg),
            (false, false) => (' ', track_bg),
        };

        let style = bg.on(track_bg);
        *render_ops += RenderOpCommon::MoveCursorPositionRelTo(
            origin,
            vp_col(scroll_col as u16) + vp_row((first_row + row_offset) as u16),
        );
        *render_ops += RenderOpCommon::ApplyColors(Some(style));
        *render_ops += RenderOpIR::PaintTextWithAttributes(ch.to_string().into(), Some(style));
    }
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
            let file = crate::loader::LoadedFile::load(path).unwrap();
            let mut state = AppState::for_test_with_files(
                vec![file],
                camino::Utf8PathBuf::from("/tmp/nowhere"),
            );
            let window = Window::FilePreview(FileKey(0));
            state.pane_manager.push_window(window);
            state.pane_manager.focused_window = Some(window);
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

        fn selection(&self) -> Option<(usize, usize, usize, usize)> {
            use crate::tui::selection::SelPoint;
            let sel = self.global_data.state.text_selection.as_ref()?;
            match (sel.start, sel.end) {
                (
                    SelPoint::Preview {
                        line_idx: sl,
                        byte_offset: sb,
                    },
                    SelPoint::Preview {
                        line_idx: el,
                        byte_offset: eb,
                    },
                ) => Some((sl, sb, el, eb)),
                _ => None,
            }
        }
    }

    /// A click on the rightmost column of a full-screen program reaches the program.
    #[test]
    fn a_click_on_the_rightmost_column_of_a_full_screen_program_reaches_it() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::{AppState, TerminalPane};
        let (mut pane, mut rx) = TerminalPane::for_test(vp_width(20) + vp_height(5));
        let _unused = pane
            .ofs_buf
            .apply_ansi_bytes("\x1b[?1049h\x1b[?1000h\x1b[?1006h");
        let mut state = AppState::blank_for_test();
        state
            .terminal_panes
            .insert(0, std::sync::Arc::new(parking_lot::Mutex::new(pane)));
        state.pane_manager.push_window(Window::Terminal(0));
        state.pane_manager.focused_window = Some(Window::Terminal(0));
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
    /// is what the pane leaves in `scrollbar_span`, and its list is above it.
    struct GitLogFixture {
        global_data: crate::tui::test_support::GlobalDataForTests,
        component: PaneComponent,
        origin_row: usize,
        col_count: usize,
        id: usize,
    }

    impl GitLogFixture {
        fn new(detail_scroll: usize) -> Self {
            use crate::tui::pane_manager::Window;
            use crate::tui::state::AppState;
            use crate::tui::state::GitLogWindowState;
            let id = 0;
            let commit = [7u8; 20];
            let mut state = AppState::blank_for_test();
            state.pane_manager.push_window(Window::GitLog(id));
            state.pane_manager.focused_window = Some(Window::GitLog(id));
            let win = GitLogWindowState {
                list: Some(std::sync::Arc::new(crate::git::LogHistory {
                    entries: vec![crate::git::LogEntry {
                        id: commit,
                        summary: "feat: one".to_string(),
                        date: crate::util::time::format_log_time(0, 0),
                    }],
                    truncated: false,
                    refs: std::collections::HashMap::new(),
                    head: Some(commit),
                })),
                detail_scroll,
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
                Ok(std::sync::Arc::new(crate::git::CommitHeader {
                    id: commit,
                    author: crate::git::Signature {
                        name: "Test".to_string(),
                        email: "test@example.com".to_string(),
                        date: crate::util::time::format_log_time(0, 0),
                        when: (0, 0),
                    },
                    committer: crate::git::Signature {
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

        /// A click in the scrolling column on content row `row`.
        fn click_at(&mut self, row: usize) {
            let click = InputEvent::Mouse(MouseInput {
                pos: vp_col((self.col_count - 1) as u16) + vp_row(row as u16),
                kind: MouseInputKind::MouseDown(Button::Left),
                maybe_modifier_keys: None,
            });
            self.component
                .handle_event(&mut self.global_data, click, &mut HasFocus::default())
                .unwrap();
        }
    }

    /// The bar of a git log is the description's: it starts under the list, its rows are the
    /// description's, and moving it moves `detail_scroll` — not the list's scroll.
    #[test]
    fn the_git_log_scrollbar_moves_the_description_under_its_header() {
        use crate::tui::pane_manager::Window;
        let mut fixture = GitLogFixture::new(0);
        let span = fixture.component.scrollbar_span;
        assert_eq!(span.target, ScrollTarget::GitLogBody(fixture.id));
        assert!(span.first_row > 0, "the bar starts under the list");
        assert_eq!(span.rows, fixture.component.git_log.body_rows());

        let row = fixture.origin_row + span.first_row + span.rows / 3;
        fixture.click_at(row);

        let state = &fixture.global_data.state;
        assert!(
            state.git_logs[&fixture.id].detail_scroll > 0,
            "the description moved"
        );
        let window = Window::GitLog(fixture.id);
        assert_eq!(
            state.pane_manager.window_scroll(&window),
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
            fixture.global_data.state.git_logs[&fixture.id].detail_scroll, 0,
            "the click did not drag the description's track"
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
            Some((0, 4, 0, 4)),
            "a click starts the selection at the start of its word"
        );
        assert!(fixture.global_data.state.mouse_drag_active);
        fixture.mouse(drag, 0, 11);
        assert_eq!(
            fixture.selection(),
            Some((0, 4, 0, 14)),
            "from the clicked word to the end of the one under the pointer"
        );
        fixture.mouse(drag, 1, 3);
        assert_eq!(
            fixture.selection(),
            Some((0, 4, 1, 15 + 3)),
            "another line: from the clicked word to the pointer"
        );
    }

    #[test]
    fn three_quick_clicks_on_a_preview_select_its_line() {
        let mut fixture = PreviewFixture::new();
        let down = MouseInputKind::MouseDown(Button::Left);
        // No MouseUp: it copies. The highlight keeps the second click off the language server.
        fixture
            .global_data
            .state
            .symbol_highlights
            .push(crate::tui::state::SymbolHighlightGroup {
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
            });
        fixture.mouse(down, 0, 5);
        assert_eq!(fixture.selection(), Some((0, 4, 0, 4)), "first click");
        fixture.mouse(down, 0, 5);
        assert_eq!(
            fixture.selection(),
            Some((0, 4, 0, 4)),
            "the second click leaves the selection alone"
        );
        assert!(
            fixture.global_data.state.symbol_highlights.is_empty(),
            "and removes the highlight under it"
        );
        fixture.mouse(down, 0, 5);
        assert_eq!(
            fixture.selection(),
            Some((0, 0, 0, 14)),
            "the third: the line"
        );
        assert!(fixture.global_data.state.mouse_drag_active);
    }
}
