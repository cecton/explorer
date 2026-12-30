//! The git log's frame: the rows of the list, the fixed block of the selected commit's
//! header under them, and the markdown of its description under that, laid out against the
//! theme and scrolled by the window's state.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

impl crate::tui::panes::git_log::GitLogPaneComponent {
    pub(crate) fn render_pane(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        current_box: FlexBox,
        _surface_bounds: VPBoundingBox,
        _has_focus: &mut HasFocus,
    ) -> CommonResult {
        use crate::tui::pane_manager::Window;
        throws!({
            let Some(window_id) = self.window_id(&global_data.state) else {
                return Ok(());
            };
            let origin = current_box.style_adjusted_bounds.origin_pos;
            let bounds = current_box.style_adjusted_bounds.bounds_size;
            let total_rows = bounds.row_height.as_usize();
            let pane_width = bounds.col_width.as_usize();
            self.content_origin_row = origin.row_index.as_usize();
            self.content_origin_col = origin.col_index.as_usize();
            self.content_rows = total_rows;
            self.content_cols = pane_width;
            self.block_origin_row = 0;
            self.block.clear();
            self.ref_spans.clear();
            self.help_rows.clear();
            self.body_origin_row = 0;
            self.body_rows = 0;
            self.body_side = 0;
            self.view.set_geometry(origin, 0, 0);

            let (list_rows, detail_rows) =
                crate::tui::panes::git_log::layout::split_rows(total_rows);
            self.list_rows = list_rows;
            let window = Window::GitLog(window_id);
            let state = &mut global_data.state;

            // A flash ends on its own clock: the tick that would repaint for it is a whole
            // second away, so the copy asks for the frame that turns it off. The notice of a
            // refused action ends the same way, once the frame it asked for arrives.
            if let Some(win) = state.git_logs.get_mut(&window_id) {
                if win.copied.is_some_and(|copied| {
                    copied.at.elapsed() >= crate::tui::panes::git_log::COPIED_FLASH
                }) {
                    win.copied = None;
                }
                if win
                    .notice
                    .as_ref()
                    .is_some_and(|notice| notice.live().is_none())
                {
                    win.notice = None;
                }
            }

            let (entries, selected, error, filtering, searching, detail_scroll, help) =
                match state.git_logs.get(&window_id) {
                    Some(win) => (
                        win.shown().map(std::sync::Arc::clone),
                        win.selected,
                        win.error.clone(),
                        win.filtered.is_some(),
                        crate::tui::panes::git_log::list::index_pending(win),
                        win.detail.offset,
                        win.help,
                    ),
                    None => (None, 0, None, false, false, 0, false),
                };
            let visible = state
                .git_logs
                .get(&window_id)
                .map(crate::tui::panes::git_log::list::visible_len)
                .unwrap_or(0);
            let mut scroll = state.pane_manager.fit_scroll(&window, list_rows, visible);
            if visible > 0 && list_rows > 0 {
                if selected < scroll {
                    scroll = selected;
                } else if selected >= scroll + list_rows {
                    scroll = selected + 1 - list_rows;
                }
                state.pane_manager.scroll_mut(&window).offset = scroll;
            }

            // One entry per painted row, and the chars the query matched in it: the filter
            // ranked the whole log, only the rows on screen are matched again.
            let row_entries: Vec<usize> =
                state.git_logs.get(&window_id).map_or(Vec::new(), |win| {
                    crate::tui::panes::git_log::list::painted_entries(win, scroll, list_rows)
                });
            let row_matches: Vec<Vec<u32>> = match state.git_logs.get(&window_id) {
                Some(win) => crate::tui::panes::git_log::list::visible_matches(
                    &mut self.log_query,
                    win,
                    &row_entries,
                ),
                None => Vec::new(),
            };

            use crate::tui::state::CommitLoad;
            let selected_id = state
                .git_logs
                .get(&window_id)
                .and_then(crate::tui::panes::git_log::list::selected_commit);
            // A drag began in one commit's body: once the selection is on another, its
            // offsets name bytes that are not on screen, and it would keep taking the mouse.
            if self.body_commit != selected_id {
                self.cancel_drag(state);
            }
            self.body_commit = selected_id;
            // The same goes for a copy flash: the mark of a copy must never sit on a value
            // nothing was copied from, so it goes when the selection names another commit.
            if let Some(win) = state.git_logs.get_mut(&window_id)
                && win
                    .copied
                    .is_some_and(|copied| Some(copied.commit) != selected_id)
            {
                win.copied = None;
            }
            // Read after the drops above, so this frame cannot paint a mark they just took.
            let copied = state.git_logs.get(&window_id).and_then(|win| win.copied);
            if let Some(id) = selected_id
                && state.commit_headers.begin(id)
            {
                crate::tui::panes::git_log::list::spawn_header_load(
                    state,
                    global_data.main_thread_channel_sender.clone(),
                    id,
                );
            }
            // A typed query is ranked against the whole history, which the list does not
            // hold: the walk starts on the frame the query first needs it, so a window
            // restored with a query gets its matches without a key being pressed.
            if let Some(source) = state
                .git_logs
                .get(&window_id)
                .filter(|win| win.index.is_none() && !win.query.text().is_empty())
                .map(|win| win.source.clone())
            {
                Self::load_index(
                    state,
                    global_data.main_thread_channel_sender.clone(),
                    window_id,
                    &source,
                );
            }
            crate::tui::panes::git_log::list::prune_commit_caches(state);

            let header =
                selected_id.and_then(|id| crate::tui::panes::git_log::header::header_of(state, id));
            let header_error = selected_id.and_then(|id| match state.commit_headers.get(id) {
                Some(CommitLoad::Failed(error)) => Some(error.clone()),
                _ => None,
            });
            let commit_refs: &[crate::git::log::GitRef] = selected_id
                .and_then(|id| entries.as_ref().and_then(|history| history.refs.get(&id)))
                .map_or(&[][..], Vec::as_slice);
            let message = header
                .as_ref()
                .map(|header| crate::git::message::split_message(&header.message));
            let block = match (header.as_ref(), message.as_ref()) {
                (Some(header), Some(message)) => {
                    crate::tui::panes::git_log::header::header_rows(header, message)
                }
                _ => Vec::new(),
            };
            let side = crate::tui::widgets::padding::side(state.padding, pane_width);
            let (block_rows, gap, body_rows) = crate::tui::panes::git_log::layout::split_detail(
                block.len(),
                detail_rows,
                crate::tui::widgets::padding::top(state.padding, detail_rows),
            );

            // The cache moves out for the length of the frame, so the body can be laid out
            // against the theme while it is on this side of the borrow. A loading header
            // lays nothing out: an empty body cached under the commit's key would be reused
            // once the body arrives, and the description would never show.
            let mut cache = state
                .git_logs
                .get_mut(&window_id)
                .and_then(|win| win.body_cache.take());
            // The last column inside the right padding is the description's scrollbar, so its
            // text stops short of it.
            let body_width = (pane_width - 2 * side).saturating_sub(1);
            let body_lines: &[crate::tui::widgets::markdown::MdLine] =
                match (selected_id, message.as_ref()) {
                    (Some(id), Some(message)) => crate::tui::widgets::markdown::Rendered::of(
                        &mut cache,
                        &hex::encode(id),
                        &message.body,
                        &state.theme,
                        body_width,
                    ),
                    _ => &[],
                };
            let body_len = body_lines.len();
            let detail_max = body_len.saturating_sub(body_rows);
            let detail_scroll = detail_scroll.min(detail_max);

            let ui = &state.theme.ui;
            let bg = ui.background;
            let bg_style = ui.text.on(bg);
            let normal_fg = ui.text;
            let error_fg = ui.error;
            let area = crate::tui::panes::git_log::list::LogArea {
                origin,
                pane_width,
                total_rows: list_rows,
            };

            let mut render_ops = RenderOpIRVec::new();

            if visible == 0 {
                let message = if let Some(err) = error {
                    (format!("error: {err}"), error_fg)
                } else if let Some(err) = state
                    .git_logs
                    .get(&window_id)
                    .and_then(crate::tui::panes::git_log::list::index_error)
                {
                    (format!("error: {err}"), error_fg)
                } else if searching {
                    ("Searching history…".to_string(), normal_fg)
                } else if entries.is_none() {
                    ("Loading git log…".to_string(), normal_fg)
                } else if filtering {
                    ("No matches".to_string(), normal_fg)
                } else {
                    ("(no commits)".to_string(), normal_fg)
                };
                crate::tui::panes::git_log::list::paint_log_message(
                    &mut render_ops,
                    &area,
                    &message.0,
                    message.1.on(bg),
                    bg_style,
                );
            } else {
                let history = entries.as_ref().expect("visible > 0 implies entries");
                let rows = crate::tui::panes::git_log::list::LogRows {
                    history,
                    scroll,
                    selected,
                    entries: &row_entries,
                    matches: &row_matches,
                };
                crate::tui::panes::git_log::list::paint_log_rows(
                    &mut render_ops,
                    &state.theme,
                    &area,
                    &rows,
                );
            }

            if detail_rows > 0 {
                let theme = &state.theme;
                let help_rows = if help {
                    let actions = crate::tui::panes::git_log::actions::help_actions(
                        state,
                        selected_id,
                        &window_id,
                    );
                    crate::tui::panes::git_log::actions::paint_help(
                        &mut render_ops,
                        theme,
                        origin,
                        list_rows,
                        detail_rows,
                        pane_width,
                        &actions,
                    )
                } else {
                    Vec::new()
                };
                self.help_rows = help_rows;
                if !help {
                    let selection = match (selected_id, message.as_ref()) {
                        (Some(id), Some(message)) => {
                            crate::tui::panes::markdown_view::MarkdownView::selected(
                                &state.text_selection,
                                &crate::tui::panes::markdown_view::Source {
                                    window,
                                    lines: body_lines,
                                    text: &message.body,
                                    scroll: detail_scroll,
                                    revision: crate::tui::panes::git_log::revision_of(id),
                                },
                            )
                        }
                        _ => None,
                    };
                    let detail = crate::tui::panes::git_log::header::Detail {
                        first_row: list_rows,
                        pane_width,
                        body_side: side,
                        body_width,
                        gap,
                        block: &block,
                        block_rows,
                        header: header.as_deref(),
                        message: message.as_ref(),
                        refs: commit_refs,
                        body: body_lines,
                        rows: detail_rows,
                        error: header_error.as_deref(),
                        copied,
                        scroll: detail_scroll,
                        selection,
                    };
                    let painted = crate::tui::panes::git_log::header::paint_detail(
                        &mut render_ops,
                        theme,
                        origin,
                        &detail,
                    );
                    self.block_origin_row = list_rows;
                    // Only the painted rows: a row the area cut must not name a field.
                    self.block.clear();
                    self.block.extend_from_slice(&block[..block_rows]);
                    self.ref_spans = painted.ref_spans;
                    self.body_origin_row = painted.body_row;
                    self.body_rows = painted.body_rows;
                    self.body_side = side;
                    self.view.set_geometry(
                        origin + vp_height(painted.body_row as u16) + vp_width(side as u16),
                        painted.body_rows,
                        body_width,
                    );
                }
            }
            if let Some(win) = state.git_logs.get_mut(&window_id) {
                win.body_cache = cache;
                // Stored under help too: the page keys clamp against it while the body is hidden.
                win.detail.scroll_max = body_len;
                win.detail.page_size = body_rows.max(1);
                win.detail.offset = detail_scroll;
            }

            global_data.pipeline.push(ZOrder::Normal, render_ops);
        });
    }
}
