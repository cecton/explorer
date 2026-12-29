#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) mod document;
pub(crate) mod launch;
pub(crate) mod layout;
pub(crate) mod queue;
pub(crate) mod selection;
pub(crate) mod status;
#[cfg(test)]
mod test_support;
pub(crate) mod window;

/// A mouse drag over the document, from the word under the first click.
struct Drag {
    window_id: usize,
    kind: crate::tui::panes::discussion::selection::DragKind,
    part: crate::tui::selection::DocPart,
    /// Byte offset under the click.
    anchor: usize,
    /// The revision of the window's texts, and the first work-log entry on screen, when
    /// the drag began. Text that only grows keeps the offsets valid; a replaced text, or
    /// a work log shown from another entry, leaves them naming text the user never saw.
    content_revision: u64,
    shown_log_start: usize,
    /// Whether that text was on screen. The work log can leave it without a byte of it
    /// changing, once the node is done with its reply or a round of it is dropped.
    laid_out: bool,
}

impl Drag {
    /// Whether the text this drag began in is still the text under it: a text replaced,
    /// a work log shown from another entry, or a text that left the screen, all leave its
    /// offsets naming text the user never saw. Text appended while a turn runs does not.
    fn still_stands(&self, state: &crate::tui::state::AppState) -> bool {
        use crate::tui::selection::DocPart;
        let part = self.part;
        let Some(discussion) = state.discussions.get(&self.window_id) else {
            return false;
        };
        discussion.content_revision == self.content_revision
            && crate::tui::panes::discussion::selection::part_is_on_screen(state, discussion, part)
                == self.laid_out
            && (part != DocPart::WorkLog || discussion.shown_log_start() == self.shown_log_start)
    }
}

pub struct DiscussionComponent {
    id: FlexBoxId,
    /// Screen row and column of the pane's content at last render, its width, where its
    /// bands were and the document row its body started at, used for mouse event handling.
    origin: (usize, usize),
    pane_width: usize,
    bands: crate::tui::panes::discussion::layout::Bands,
    body_start: usize,
    drag: Option<Drag>,
}

impl DiscussionComponent {
    pub fn new(id: FlexBoxId) -> Self {
        Self {
            id,
            origin: (0, 0),
            pane_width: 0,
            bands: crate::tui::panes::discussion::layout::Bands::default(),
            body_start: 0,
            drag: None,
        }
    }

    /// The discussion this pane slot shows, read from the window stack.
    fn window_id(&self, state: &crate::tui::state::AppState) -> Option<usize> {
        use crate::tui::pane_manager::Window;
        let slot = crate::tui::pane_component::pane_slot(self.id)?;
        match state.pane_manager.slot_window(slot)? {
            Window::Discussion(id) => Some(id),
            _ => None,
        }
    }

    /// Drops the drag in progress, if any, and its selection.
    pub(crate) fn cancel_drag(&mut self, state: &mut crate::tui::state::AppState) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        use crate::tui::panes::discussion::selection::DragKind;
        if matches!(drag.kind, DragKind::Select) {
            state.text_selection = None;
        }
        state.mouse_drag_active = false;
    }

    pub fn scrollbar_track(&self) -> (usize, usize, usize) {
        (
            self.bands.body_top,
            self.bands.body_rows,
            self.pane_width - self.bands.side,
        )
    }

    fn in_doc(&self, pos: VPPos) -> bool {
        let (origin_row, origin_col) = self.origin;
        let (Some(row), Some(col)) = (
            pos.row_index.as_usize().checked_sub(origin_row),
            pos.col_index
                .as_usize()
                .checked_sub(origin_col + self.bands.side),
        ) else {
            return false;
        };
        let bands = &self.bands;
        col < bands.text_width()
            && (row < bands.prompt_rows
                || (bands.body_top..bands.body_top + bands.body_rows).contains(&row))
    }
    /// The text and source offset under a screen position, clamped to the document area.
    fn locate(
        &self,
        state: &crate::tui::state::AppState,
        discussion: &crate::tui::state::DiscussionState,
        window_id: usize,
        pos: VPPos,
    ) -> Option<(crate::tui::selection::DocPart, usize)> {
        use crate::tui::pane_manager::Window;
        let cache = Some(&discussion.doc_cache).filter(|cache| cache.shows(discussion))?;
        let (origin_row, origin_col) = self.origin;
        let bands = &self.bands;
        let row = pos.row_index.as_usize().saturating_sub(origin_row);
        let col = pos
            .col_index
            .as_usize()
            .saturating_sub(origin_col + bands.side);
        let scroll = state
            .pane_manager
            .window_scroll(&Window::Discussion(window_id));
        let doc_row = bands.doc_row(row, self.body_start, scroll);
        crate::tui::document::locate(&cache.doc, doc_row, col)
    }

    pub(crate) fn title(state: &crate::tui::state::AppState, window_id: usize) -> String {
        let tree = state.conversations.read();
        state
            .discussions
            .get(&window_id)
            .and_then(|discussion| {
                let node = discussion.node.as_ref()?;
                tree.node(node).map(|node| {
                    let marker = if node.meta.favorite { "* " } else { "" };
                    format!("{marker}{}", node.display_title())
                })
            })
            .unwrap_or_else(|| "New conversation".to_string())
    }

    pub fn render_title_row(
        &self,
        ops: &mut RenderOpIRVec,
        pane_box: &FlexBox,
        focused: bool,
        state: &mut crate::tui::state::AppState,
    ) -> usize {
        let theme = &state.theme;
        let Some(window_id) = self.window_id(state) else {
            return 0;
        };
        let title = Self::title(state, window_id);
        let model = state
            .discussions
            .get(&window_id)
            .and_then(|discussion| discussion.model.as_ref())
            .map_or_else(
                || {
                    format!(
                        "no model ({})",
                        crate::tui::panes::discussion::status::model_picker_chord(&state.keymap)
                    )
                },
                |spec| spec.short_label(),
            );

        let pane_width = pane_box
            .style_adjusted_bounds
            .bounds_size
            .col_width
            .as_usize();
        let label = format!(" {model} ");
        let label_width = crate::tui::widgets::text_layout::display_width(&label);
        let title_box = FlexBox {
            style_adjusted_bounds: VPBoundingBox::new(
                pane_box.style_adjusted_bounds.origin_pos,
                vp_width(pane_width.saturating_sub(label_width) as u16)
                    + pane_box.style_adjusted_bounds.bounds_size.row_height,
            ),
            ..*pane_box
        };
        crate::tui::widgets::title_row::render_pane_title(ops, pane_box, "", false, theme, focused);
        crate::tui::widgets::title_row::render_pane_title(
            ops, &title_box, &title, false, theme, focused,
        );
        if label_width < pane_width {
            let (bg, fg) = crate::tui::widgets::title_row::title_bar_colors(focused, theme);
            let style = fg.on(bg);
            *ops += RenderOpCommon::MoveCursorPositionRelTo(
                pane_box.style_adjusted_bounds.origin_pos,
                vp_col((pane_width - label_width) as u16) + vp_row(0),
            );
            *ops += RenderOpCommon::ApplyColors(Some(style));
            *ops += RenderOpIR::PaintTextWithAttributes(label.into(), Some(style));
        }
        1
    }
}

impl Component<crate::tui::state::AppState, crate::signal::AppSignal> for DiscussionComponent {
    fn reset(&mut self) {}

    fn get_id(&self) -> FlexBoxId {
        self.id
    }

    fn handle_event(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        input_event: InputEvent,
        _has_focus: &mut HasFocus,
    ) -> CommonResult<EventPropagation> {
        use crate::tui::pane_manager::Window;
        let main_tx = global_data.main_thread_channel_sender.clone();
        let Some(id) = self.window_id(&global_data.state) else {
            return Ok(EventPropagation::Propagate);
        };
        let state = &mut global_data.state;
        let window = Window::Discussion(id);
        if self.drag.as_ref().is_some_and(|drag| drag.window_id != id) {
            self.cancel_drag(state);
        }
        let Some(discussion) = state.discussions.get_mut(&id) else {
            return Ok(EventPropagation::Propagate);
        };
        let running = discussion
            .node
            .as_ref()
            .and_then(|node| state.running_turns.get(node));
        let queued = state.queued_turns.iter().any(|entry| entry.window == id);
        let scroll = state.pane_manager.window_scroll(&window);
        let page = state.pane_manager.window_page_size(&window).max(1);

        let target = match &input_event {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }) => {
                crate::tui::panes::discussion::launch::send(state, main_tx, id);
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) if queued => {
                crate::tui::panes::discussion::queue::take_back_window(state, main_tx, id);
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) if running.is_some() => {
                let Some(node) = discussion.node.clone() else {
                    return Ok(EventPropagation::ConsumedRender);
                };
                let Some(handle) = state.running_turns.get(&node).cloned() else {
                    return Ok(EventPropagation::ConsumedRender);
                };
                // A message the turn has not read yet comes back to the input; only a
                // second Esc cancels the turn itself.
                if handle.live.lock().injected.is_empty() {
                    handle.cancel();
                } else {
                    crate::tui::panes::discussion::queue::restore_injected(state, &node, &handle);
                }
                return Ok(EventPropagation::ConsumedRender);
            }
            // Ctrl+Plus arrives as `+` or `=`, shifted or not, depending on the terminal.
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::Character('+' | '='),
                mask:
                    ModifierKeysMask {
                        ctrl_key_state: KeyState::Pressed,
                        alt_key_state: KeyState::NotPressed,
                        ..
                    },
            }) if queued => {
                crate::tui::panes::discussion::queue::move_queued(state, id, true);
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::Character('-'),
                mask:
                    ModifierKeysMask {
                        ctrl_key_state: KeyState::Pressed,
                        alt_key_state: KeyState::NotPressed,
                        ..
                    },
            }) if queued => {
                crate::tui::panes::discussion::queue::move_queued(state, id, false);
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::PageUp),
            }) => scroll.saturating_sub(page),
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::PageDown),
            }) => scroll + page,
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::Up),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => scroll.saturating_sub(1),
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::Down),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => scroll + 1,
            InputEvent::Mouse(
                mouse @ MouseInput {
                    kind: MouseInputKind::MouseDown(Button::Left),
                    ..
                },
            ) if self.in_doc(mouse.pos) => {
                self.begin_drag(state, mouse);
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::MouseDrag(Button::Left),
                pos,
                ..
            }) if self.drag.is_some() => {
                self.update_drag(state, *pos);
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::MouseUp(Button::Left),
                ..
            }) if self.drag.is_some() => {
                self.end_drag(state);
                return Ok(EventPropagation::ConsumedRender);
            }
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::ScrollUp,
                ..
            }) => scroll.saturating_sub(crate::tui::pane_manager::WHEEL_STEP),
            InputEvent::Mouse(MouseInput {
                kind: MouseInputKind::ScrollDown,
                ..
            }) => scroll + crate::tui::pane_manager::WHEEL_STEP,
            _ => {
                if discussion.draft.handle_key(&input_event) {
                    state.mark_session_dirty();
                    return Ok(EventPropagation::ConsumedRender);
                }
                return Ok(EventPropagation::Propagate);
            }
        };
        state.pane_manager.set_window_scroll(&window, target);
        state.pane_manager.clamp_scroll(&window);
        Ok(EventPropagation::ConsumedRender)
    }

    fn render(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        current_box: FlexBox,
        _surface_bounds: VPBoundingBox,
        has_focus: &mut HasFocus,
    ) -> CommonResult {
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::DocPart;
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        throws!({
            let origin = current_box.style_adjusted_bounds.origin_pos;
            let bounds = current_box.style_adjusted_bounds.bounds_size;
            let total_rows = bounds.row_height.as_usize();
            let pane_width = bounds.col_width.as_usize();
            // The early returns below paint nothing, so the scrollbar and the mouse must not
            // keep using the bands of an earlier frame.
            self.origin = (origin.row_index.as_usize(), origin.col_index.as_usize());
            self.pane_width = pane_width;
            self.bands = crate::tui::panes::discussion::layout::Bands::default();
            self.body_start = 0;
            let Some(window_id) = self.window_id(&global_data.state) else {
                return Ok(());
            };
            let window = Window::Discussion(window_id);
            let focused =
                has_focus.get_id() == Some(self.id) && global_data.state.panes_have_keyboard();
            let state = &mut global_data.state;

            // A running turn's reply lives in its handle; mirror it when it changed.
            let output = state.discussions.get(&window_id).and_then(|discussion| {
                crate::tui::panes::discussion::launch::running_output(state, discussion)
            });
            if let Some(output) = &output
                && let Some(discussion) = state.discussions.get_mut(&window_id)
            {
                let live = output.lock();
                discussion.mirror(&live);
            } else if let Some(discussion) = state.discussions.get_mut(&window_id)
                && discussion.log_start != 0
            {
                // Once the turn is over, its whole work log is on screen again.
                discussion.log_start = 0;
            }
            let Some(discussion) = state.discussions.get(&window_id) else {
                return Ok(());
            };

            let theme = &state.theme;
            let pane_bg = theme.ui.background;
            let prompt_bg = theme.ui.prompt;
            let text_fg = theme.ui.text;
            let status_fg = theme.ui.dim;
            let error_fg = theme.ui.error;
            // A surface of its own, like Helix's help box: the input sits inside the
            // window, where the focused title colors would read as the window's own row.
            let input_bg = theme.ui.input;
            // `ui.selection`, the regular color of the file preview.
            let selection_bg = theme.ui.selection;
            let marker = crate::tui::theme::marker_bg(theme);

            let (status, alert) =
                crate::tui::panes::discussion::status::status_line(state, window_id, discussion);
            let hint =
                crate::agent::commands::placeholder(discussion.draft.text(), &state.agent.commands)
                    .or_else(|| {
                        crate::tui::panes::discussion::status::resume_hint(state, discussion)
                    });
            let padding = state.padding;
            let band_width =
                pane_width - 2 * crate::tui::widgets::padding::side(padding, pane_width);
            let text_width = band_width.saturating_sub(1);
            let input_rows = discussion.draft.height(
                hint.as_deref(),
                "",
                band_width as u16,
                (total_rows / 2).max(1),
            );
            let status_lines = crate::tui::widgets::text_layout::wrap(&status, text_width);

            // As in the file preview, a selection in progress hides the highlights.
            let selection = match &state.text_selection {
                Some(TextSelection {
                    window: selected,
                    start:
                        SelPoint::Discussion {
                            part,
                            offset: start,
                        },
                    end: SelPoint::Discussion { offset: end, .. },
                    ..
                }) if *selected == window => Some((*part, (*start.min(end), *start.max(end)))),
                _ => None,
            };
            let highlights = discussion
                .node
                .as_ref()
                .and_then(|node| state.discussion_highlights.get(node));
            // Each part carries either the selection in progress or the node's highlights,
            // never both: a selection hides the highlights, as in the file preview. A
            // selection is painted on the regular selection color with its foreground
            // auto-contrasted, a highlight on the marker color with the markdown colors.
            let marks_of = |part: Option<DocPart>| -> crate::tui::widgets::markdown::Marks<'_> {
                use crate::tui::widgets::markdown::Marks;
                match (part, selection.as_ref(), highlights) {
                    (Some(part), Some((selected, range)), _) if *selected == part => Marks {
                        ranges: std::slice::from_ref(range),
                        bg: selection_bg,
                        keep_fg: false,
                    },
                    (Some(part), None, Some(highlights)) => Marks {
                        ranges: highlights.part(part),
                        bg: marker,
                        keep_fg: true,
                    },
                    _ => Marks::none(pane_bg),
                }
            };

            let shown = crate::tui::panes::discussion::status::work_log_shown(
                &state.conversations.read(),
                discussion,
            );
            let running = output.is_some();
            let Some(discussion) = state.discussions.get_mut(&window_id) else {
                return Ok(());
            };
            let doc = crate::tui::panes::discussion::document::doc_lines(
                discussion, shown, theme, text_width,
            );
            let body_start = crate::tui::panes::discussion::document::body_start(doc);
            let bands = crate::tui::panes::discussion::layout::lay_out(
                padding,
                pane_width,
                total_rows,
                input_rows,
                status_lines.len(),
                body_start,
            );
            self.bands = bands;
            self.body_start = body_start;

            let body_lines = doc.len() - body_start;
            let max_scroll = body_lines.saturating_sub(bands.body_rows);
            let previous = state.pane_manager.window_scroll_state(&window);
            // The view rides the bottom of the body across anything that changes how much
            // of it fits, `previous` being the previous frame's scroll and `at_end` its
            // bottom. A running turn rides it from its first frame, where the body still
            // fits and its two ends are the same row; a finished one only while the user left
            // it there, so a scroll away from the bottom holds.
            let follow = (running || previous.offset > 0) && previous.at_end();
            let scroll = if follow {
                max_scroll
            } else {
                previous.offset.min(max_scroll)
            };

            let mut render_ops = RenderOpIRVec::new();
            let paint = |ops: &mut RenderOpIRVec,
                         origin: VPPos,
                         row: usize,
                         spans: &[crate::tui::widgets::markdown::Span],
                         (fg, bg): (crate::tui::theme::Color, crate::tui::theme::Color),
                         marks: &crate::tui::widgets::markdown::Marks<'_>,
                         width: usize| {
                crate::tui::widgets::markdown::paint_row(
                    ops,
                    origin,
                    row,
                    spans,
                    &crate::tui::widgets::markdown::RowColors { fg, bg },
                    marks,
                    width,
                );
            };
            for row in 0..total_rows {
                paint(
                    &mut render_ops,
                    origin,
                    row,
                    &[],
                    (text_fg, pane_bg),
                    &crate::tui::widgets::markdown::Marks::none(pane_bg),
                    pane_width,
                );
            }
            let band_origin = origin + vp_width(bands.side as u16);
            let cut_prompt = body_start > bands.prompt_rows;
            for row in 0..bands.prompt_rows {
                let Some(line) = doc.line(row) else {
                    break;
                };
                let ellipsized;
                let spans = if cut_prompt && row + 1 == bands.prompt_rows {
                    let text: String = line.spans.iter().map(|span| span.text.as_str()).collect();
                    // The ellipsis gets no source offset of its own, so a highlight running
                    // past the cut does not paint it.
                    ellipsized = [
                        crate::tui::widgets::markdown::Span {
                            src: line.spans.first().and_then(|span| span.src),
                            ..crate::tui::widgets::markdown::Span::plain(
                                crate::tui::widgets::text_layout::truncate(
                                    &text,
                                    text_width.saturating_sub(1),
                                ),
                                text_fg,
                            )
                        },
                        crate::tui::widgets::markdown::Span::plain("…", text_fg),
                    ];
                    &ellipsized[..]
                } else {
                    &line.spans[..]
                };
                paint(
                    &mut render_ops,
                    band_origin,
                    row,
                    spans,
                    (text_fg, prompt_bg),
                    &marks_of(line.part),
                    band_width,
                );
            }
            for row_offset in 0..bands.body_rows {
                let (spans, part, bg) = match doc.line(body_start + scroll + row_offset) {
                    Some(line) => (&line.spans[..], line.part, line.bg.unwrap_or(pane_bg)),
                    None => (&[][..], None, pane_bg),
                };
                paint(
                    &mut render_ops,
                    band_origin,
                    bands.body_top + row_offset,
                    spans,
                    (text_fg, bg),
                    &marks_of(part),
                    band_width,
                );
            }
            let cut_status = status_lines.len() > bands.status_rows;
            for row in 0..bands.status_rows {
                let (offset, line) = status_lines.get(row).copied().unwrap_or((0, ""));
                let text = if cut_status && row + 1 == bands.status_rows {
                    crate::tui::panes::discussion::layout::ellipsized(line, text_width)
                } else {
                    line.to_string()
                };
                let mut split = crate::tui::panes::discussion::status::alert_split(
                    alert.as_ref(),
                    offset,
                    line,
                )
                .unwrap_or(text.len());
                split = split.min(text.len());
                while !text.is_char_boundary(split) {
                    split -= 1;
                }
                let spans: Vec<_> = [(&text[..split], status_fg), (&text[split..], error_fg)]
                    .into_iter()
                    .filter(|(part, _)| !part.is_empty())
                    .map(|(part, color)| crate::tui::widgets::markdown::Span::plain(part, color))
                    .collect();
                paint(
                    &mut render_ops,
                    band_origin,
                    bands.status_top + row,
                    &spans,
                    (status_fg, pane_bg),
                    &crate::tui::widgets::markdown::Marks::none(pane_bg),
                    band_width,
                );
            }

            let mut input_ops = RenderOpIRVec::new();
            let input_origin = band_origin + vp_height(bands.input_top as u16);
            let input_style = text_fg.on(input_bg);
            for row_offset in 0..bands.input_rows {
                input_ops += RenderOpCommon::MoveCursorPositionRelTo(
                    input_origin,
                    vp_col(0) + vp_row(row_offset as u16),
                );
                input_ops += RenderOpCommon::ApplyColors(Some(input_style));
                input_ops += RenderOpIR::PaintTextWithAttributes(
                    " ".repeat(band_width).into(),
                    Some(input_style),
                );
            }

            state
                .pane_manager
                .set_window_page_size(&window, bands.body_rows);
            state
                .pane_manager
                .set_window_scroll_max(&window, body_lines);
            state.pane_manager.set_window_scroll(&window, scroll);
            if let Some(discussion) = state.discussions.get_mut(&window_id) {
                discussion.draft.render(
                    &mut input_ops,
                    hint.as_deref().map(|hint| (hint, status_fg)),
                    "",
                    input_origin,
                    band_width as u16,
                    bands.input_rows,
                    focused,
                    (input_bg, text_fg, selection_bg),
                );
            }
            global_data.pipeline.push(ZOrder::Normal, render_ops);
            global_data.pipeline.push(ZOrder::Normal, input_ops);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::document::locate;
    use crate::tui::pane_manager::Side;
    use crate::tui::panes::discussion::document::DocLine;

    use crate::tui::test_support::frame_box;
    use crate::tui::test_support::key;
    use crate::tui::theme::Color;

    fn span(text: &str, src: Option<usize>) -> crate::tui::widgets::markdown::Span {
        crate::tui::widgets::markdown::Span {
            src,
            ..crate::tui::widgets::markdown::Span::plain(text, Color::from_u8(0, 0, 0))
        }
    }

    fn doc_line(
        part: Option<crate::tui::selection::DocPart>,
        spans: Vec<crate::tui::widgets::markdown::Span>,
    ) -> DocLine {
        DocLine {
            part,
            spans,
            bg: None,
        }
    }

    #[test]
    fn locate_sends_a_row_without_text_to_the_text_around_it() {
        use crate::tui::panes::discussion::document::Doc;
        use crate::tui::selection::DocPart;
        let doc = Doc::from_sections(vec![
            vec![
                doc_line(Some(DocPart::Prompt), vec![span("hi", Some(0))]),
                doc_line(None, Vec::new()),
            ],
            Vec::new(),
            Vec::new(),
            vec![
                doc_line(Some(DocPart::Reply), vec![span("one", Some(0))]),
                doc_line(Some(DocPart::Reply), Vec::new()),
                doc_line(Some(DocPart::Reply), vec![span("two", Some(5))]),
            ],
        ]);
        assert_eq!(locate(&doc, 0, 1), Some((DocPart::Prompt, 1)));
        assert_eq!(locate(&doc, 1, 0), Some((DocPart::Prompt, 1)));
        assert_eq!(locate(&doc, 3, 0), Some((DocPart::Reply, 2)));
        assert_eq!(locate(&doc, 4, 1), Some((DocPart::Reply, 6)));
        assert_eq!(locate(&doc, 99, 0), Some((DocPart::Reply, 7)));
        let blank = Doc::from_sections(vec![vec![doc_line(None, Vec::new())]]);
        assert_eq!(locate(&blank, 0, 0), None);
        assert_eq!(locate(&Doc::default(), 0, 0), None);
    }

    #[test]
    fn drag_range_takes_whole_words_across_lines_in_both_directions() {
        let text = "one two\nthree four";
        let word = crate::util::text::word_bounds(text, 5);
        assert_eq!(word, (4, 7));
        assert_eq!(crate::util::text::drag_range(text, 5, word, 5), (4, 7));
        assert_eq!(crate::util::text::drag_range(text, 5, word, 15), (4, 18));
        assert_eq!(&text[4..18], "two\nthree four");
        assert_eq!(crate::util::text::drag_range(text, 5, word, 1), (0, 7));
    }

    /// A window showing `work_log` from entry `log_start` on, and a drag over the text of
    /// the entries on screen.
    fn state_with_a_work_log_drag(
        work_log: &[&str],
        log_start: usize,
    ) -> (crate::tui::state::AppState, DiscussionComponent) {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::discussion::selection::DragKind;
        use crate::tui::selection::DocPart;
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        use crate::tui::state::AppState;
        use crate::tui::state::DiscussionState;
        let mut state = AppState::blank_for_test();
        let entries: Vec<String> = work_log.iter().map(|entry| (*entry).to_string()).collect();
        state.discussions.insert(
            0,
            DiscussionState {
                work_log: entries,
                log_start,
                ..Default::default()
            },
        );
        let mut component = DiscussionComponent::new(crate::tui::pane_component::pane_id(0));
        let shown = state.discussions[&0].shown_work_log().join("\n");
        let content_revision = state.discussions[&0].content_revision;
        component.drag = Some(crate::tui::panes::discussion::Drag {
            window_id: 0,
            kind: DragKind::Select,
            part: DocPart::WorkLog,
            anchor: 0,
            content_revision,
            shown_log_start: state.discussions[&0].shown_log_start(),
            laid_out: true,
        });
        let point = |offset| SelPoint::Discussion {
            part: DocPart::WorkLog,
            offset,
        };
        state.text_selection = Some(TextSelection {
            window: Window::Discussion(0),
            start: point(0),
            end: point(shown.len()),
            click_anchor: Some(point(0)),
            click_word: Some((point(0), point(shown.len()))),
        });
        state.mouse_drag_active = true;
        (state, component)
    }

    #[test]
    fn a_drag_survives_the_text_it_began_in_not_changing() {
        let (mut state, mut component) = state_with_a_work_log_drag(&["old", "shown"], 1);
        component.update_drag(&mut state, vp_col(0) + vp_row(1));
        assert!(component.drag.is_some());
        assert!(state.text_selection.is_some());
    }

    #[test]
    fn a_drag_survives_the_text_growing_while_a_turn_runs() {
        use crate::tui::selection::DocPart;
        let (mut state, mut component) = state_with_a_work_log_drag(&["old", "shown"], 1);
        // A running turn appends to the work log without moving the content revision.
        let discussion = state.discussions.get_mut(&0).unwrap();
        discussion.work_log.push("next".to_string());
        component.update_drag(&mut state, vp_col(0) + vp_row(1));
        assert!(
            component.drag.is_some(),
            "a new entry keeps a work-log drag"
        );

        // Nor does the reply streaming in end a drag over it.
        let drag = component.drag.as_mut().unwrap();
        (drag.part, drag.laid_out) = (DocPart::Reply, true);
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .reply
            .push_str("streamed");
        component.update_drag(&mut state, vp_col(0) + vp_row(1));
        assert!(component.drag.is_some(), "a growing reply keeps its drag");

        // Nor the thinking: on screen once it has text, it stays there as it grows.
        let discussion = state.discussions.get_mut(&0).unwrap();
        discussion.thinking.push_str("pondering");
        let drag = component.drag.as_mut().unwrap();
        (drag.part, drag.laid_out) = (DocPart::Thinking, true);
        component.update_drag(&mut state, vp_col(0) + vp_row(1));
        assert!(component.drag.is_some(), "the thinking is on screen");
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .thinking
            .push_str(" further");
        component.update_drag(&mut state, vp_col(0) + vp_row(1));
        assert!(
            component.drag.is_some(),
            "a growing thinking keeps its drag"
        );
    }

    #[test]
    fn a_release_copies_the_text_the_drag_covered() {
        let (state, component) = state_with_a_work_log_drag(&["old", "shown"], 1);
        assert_eq!(component.selected_text(&state).as_deref(), Some("shown"));
    }

    #[test]
    fn a_release_after_the_text_changed_copies_nothing() {
        let (mut state, component) = state_with_a_work_log_drag(&["old", "shown"], 1);
        // Texts of the same length, as a reload of another node's log can leave them:
        // only the change itself tells the offsets apart from the text they name.
        state.discussions.get_mut(&0).unwrap().work_log =
            vec!["other".to_string(), "words".to_string()];
        state.discussions.get_mut(&0).unwrap().content_revision += 1;

        assert_eq!(component.selected_text(&state), None);
    }

    #[test]
    fn a_window_takes_what_the_turn_produced_since_the_last_frame() {
        use crate::agent::turn::live::LiveTurn;
        use crate::tui::state::DiscussionState;
        let mut discussion = DiscussionState {
            reply: "one".to_string(),
            work_log: vec!["a".to_string()],
            ..DiscussionState::default()
        };
        let live = LiveTurn::for_test("one two", &["a", "b"], "thinking", "do it");

        discussion.mirror(&live);
        assert_eq!(discussion.reply, "one two");
        assert_eq!(discussion.work_log, ["a", "b"]);
        assert_eq!(discussion.thinking, "thinking");
        assert_eq!(discussion.prompt, "do it");
        assert_eq!(discussion.live_revision, Some(live.revision()));

        // A frame with nothing new copies nothing and leaves the texts as they are.
        let revision = discussion.content_revision;
        discussion.mirror(&live);
        assert_eq!(discussion.content_revision, revision);
        assert_eq!(discussion.reply, "one two");
    }

    #[test]
    fn texts_replaced_as_a_whole_are_taken_whole() {
        use crate::agent::turn::live::LiveTurn;
        use crate::tui::state::DiscussionState;
        let mut discussion = DiscussionState {
            reply: "the first reply".to_string(),
            ..DiscussionState::default()
        };
        let live = LiveTurn::for_test("a different answer", &[], "", "");

        discussion.mirror(&live);
        assert_eq!(discussion.reply, "a different answer");
        assert_eq!(
            discussion.content_revision, 1,
            "the layout is laid out again"
        );
    }

    #[test]
    fn texts_replaced_from_disk_are_taken_again_from_the_running_turn() {
        use crate::agent::turn::live::LiveTurn;
        use crate::tui::state::DiscussionState;
        let mut discussion = DiscussionState::default();
        let live = LiveTurn::for_test("answered so far", &["a", "b"], "still thinking", "do it");
        discussion.mirror(&live);
        assert_eq!(discussion.thinking, "still thinking");

        // What `NodeContentLoaded` hands over: the reply as far as it was flushed, and
        // the work log alone, with no thinking at all.
        discussion.show_content(
            "do it".to_string(),
            "answered".to_string(),
            vec!["a".to_string(), "b".to_string()],
        );
        assert!(discussion.thinking.is_empty());
        assert_eq!(discussion.live_revision, None);

        // The same revision as the last frame, since the turn wrote nothing meanwhile,
        // and the texts it holds are the ones the window has to show again.
        discussion.mirror(&live);
        assert_eq!(discussion.reply, "answered so far");
        assert_eq!(discussion.thinking, "still thinking");
        assert_eq!(discussion.live_revision, Some(live.revision()));
    }

    #[test]
    fn a_key_leaves_the_notice_of_a_window_in_place() {
        use r3bl_tui::Key;
        let mut global_data = global_data_with_drafts(&[""]);
        global_data.state.discussions.get_mut(&0).unwrap().notice = Some("nope".to_string());
        let mut component = DiscussionComponent::new(crate::tui::pane_component::pane_id(0));
        type_into(
            &mut component,
            &mut global_data,
            0,
            &[crate::tui::test_support::key(Key::Character('a'))],
        );
        assert_eq!(global_data.state.discussions[&0].draft.text(), "a");
        assert_eq!(
            global_data.state.discussions[&0].notice.as_deref(),
            Some("nope")
        );
    }

    #[test]
    fn esc_takes_back_the_prompt_of_its_own_window_only() {
        use crate::agent::Mode;
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) =
            crate::tui::panes::discussion::test_support::state_with_failed_child();
        state.agent = crate::tui::panes::discussion::test_support::agent_with_endpoint();
        state.trusted = true;
        // A running repository turn holds the queue, so both prompts stay queued.
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test(Mode::Commit, ""));
        // Two windows on new conversations: neither has a node to take a prompt back by.
        for (window, text) in [(0, "first"), (1, "second")] {
            let discussion = state.discussions.get_mut(&window).unwrap();
            discussion.draft.set_text(text);
            discussion.node = None;
        }
        state.queued_turns = vec![
            PendingTurn {
                window: 0,
                parent: None,
                hold_until: None,
            },
            PendingTurn {
                window: 1,
                parent: None,
                hold_until: None,
            },
        ];
        let mut global_data = crate::tui::test_support::global_data(state);
        let mut component = DiscussionComponent::new(crate::tui::pane_component::pane_id(0));
        let esc = InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Esc),
        });
        type_into(&mut component, &mut global_data, 1, &[esc]);

        assert_eq!(
            crate::tui::panes::discussion::test_support::queued_windows(&global_data.state),
            [0]
        );
        assert_eq!(global_data.state.discussions[&1].draft.text(), "second");
    }

    /// Sends `events` to `window` through `component`, as the pane slot showing it would:
    /// the window has to sit in the slot the component is drawn in.
    fn type_into(
        component: &mut DiscussionComponent,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        window: usize,
        events: &[InputEvent],
    ) {
        use crate::tui::pane_manager::Window;
        let slot = crate::tui::pane_component::pane_slot(r3bl_tui::Component::get_id(component))
            .expect("a pane id");
        let stack = &mut global_data.state.pane_manager.window_stack;
        while stack.len() <= slot {
            stack.push(Window::Discussion(window));
        }
        stack[slot] = Window::Discussion(window);
        for event in events {
            component
                .handle_event(global_data, event.clone(), &mut HasFocus::default())
                .unwrap();
        }
    }

    fn global_data_with_drafts(
        drafts: &[&str],
    ) -> GlobalData<crate::tui::state::AppState, crate::signal::AppSignal> {
        use crate::tui::state::AppState;
        use crate::tui::state::DiscussionState;
        use crate::tui::widgets::input_line::InputLine;
        let mut state = AppState::blank_for_test();
        for (id, draft) in drafts.iter().enumerate() {
            state.discussions.insert(
                id,
                DiscussionState {
                    draft: InputLine::with_text(*draft),
                    ..Default::default()
                },
            );
        }
        crate::tui::test_support::global_data(state)
    }

    /// The prompt stays under the title bar and the scrollbar spans the body band only, in
    /// its last column, inside the side padding.
    #[test]
    fn the_scrollbar_spans_the_body_band_under_the_fixed_prompt() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        use crate::tui::state::DiscussionState;
        let mut state = AppState::blank_for_test();
        state.discussions.insert(
            0,
            DiscussionState {
                node: Some(crate::conversation::NodeId::new("2026-11-11T10-00-00Z")),
                prompt: "do it".to_string(),
                reply: "line\n\n".repeat(30),
                ..Default::default()
            },
        );
        state
            .pane_manager
            .push_window(Window::Discussion(0), Side::After);
        let mut global_data = crate::tui::test_support::global_data(state);
        let frame = frame_box(40, 20);
        let mut component = DiscussionComponent::new(crate::tui::pane_component::pane_id(0));
        component
            .render(
                &mut global_data,
                frame,
                frame.style_adjusted_bounds,
                &mut HasFocus::default(),
            )
            .unwrap();

        let (first_row, rows, cols) = component.scrollbar_track();
        assert_eq!(first_row, 2, "one prompt row, then a gap");
        assert_eq!(cols, 38, "the bar is inside the right padding");
        assert_eq!(rows, component.bands.body_rows);
        let scroll = global_data
            .state
            .pane_manager
            .window_scroll_state(&Window::Discussion(0));
        assert_eq!(scroll.page_size, rows);
        let body_lines = global_data.state.discussions[&0].doc_cache.doc.len() - 1;
        assert_eq!(scroll.scroll_max, body_lines, "the prompt is not scrolled");

        global_data.state.discussions.remove(&0);
        component
            .render(
                &mut global_data,
                frame,
                frame.style_adjusted_bounds,
                &mut HasFocus::default(),
            )
            .unwrap();
        assert_eq!(
            component.scrollbar_track().1,
            0,
            "a frame that paints nothing keeps no bar from the last one"
        );
    }

    /// A window opened with nothing focused lands at the view start and moves a Discussion
    /// to the next pane slot; the document it had laid out goes with it rather than staying
    /// with the slot.
    #[test]
    fn a_discussion_moved_to_another_slot_is_not_laid_out_again() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        use crate::tui::state::DiscussionState;
        let mut state = AppState::blank_for_test();
        for id in [0, 1] {
            state.discussions.insert(
                id,
                DiscussionState {
                    reply: "the answer\n\nin two paragraphs".to_string(),
                    ..Default::default()
                },
            );
        }
        state
            .pane_manager
            .push_window(Window::Discussion(0), Side::After);
        let mut global_data = crate::tui::test_support::global_data(state);
        let frame = frame_box(40, 12);
        let render = |component: &mut DiscussionComponent,
                      global_data: &mut GlobalData<
            crate::tui::state::AppState,
            crate::signal::AppSignal,
        >| {
            component
                .render(
                    global_data,
                    frame,
                    frame.style_adjusted_bounds,
                    &mut HasFocus::default(),
                )
                .unwrap();
        };
        let rebuilds = |global_data: &GlobalData<
            crate::tui::state::AppState,
            crate::signal::AppSignal,
        >| global_data.state.discussions[&0].doc_cache.rebuilds;

        let mut first_slot = DiscussionComponent::new(crate::tui::pane_component::pane_id(0));
        let mut second_slot = DiscussionComponent::new(crate::tui::pane_component::pane_id(1));
        render(&mut first_slot, &mut global_data);
        let laid_out = rebuilds(&global_data);
        assert!(laid_out > 0, "the first frame lays the document out");

        global_data
            .state
            .pane_manager
            .push_window(Window::Discussion(1), Side::After);
        assert_eq!(
            global_data.state.pane_manager.slot_window(1),
            Some(Window::Discussion(0))
        );
        render(&mut second_slot, &mut global_data);
        assert_eq!(
            rebuilds(&global_data),
            laid_out,
            "the window keeps its document in its new slot"
        );
    }

    #[test]
    fn shift_up_and_down_scroll_the_conversation_by_one_row() {
        use crate::tui::pane_manager::Window;
        let mut global_data = global_data_with_drafts(&["draft"]);
        let window = Window::Discussion(0);
        let pane_manager = &mut global_data.state.pane_manager;
        pane_manager.set_window_view(&window, 0, 100, 10);
        let mut component = DiscussionComponent::new(crate::tui::pane_component::pane_id(0));
        let shift = |key| {
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(key),
                mask: ModifierKeysMask::new().with_shift(),
            })
        };
        let scroll = |global_data: &GlobalData<
            crate::tui::state::AppState,
            crate::signal::AppSignal,
        >| global_data.state.pane_manager.window_scroll(&window);

        type_into(
            &mut component,
            &mut global_data,
            0,
            &[shift(SpecialKey::Down)],
        );
        assert_eq!(scroll(&global_data), 1);
        type_into(
            &mut component,
            &mut global_data,
            0,
            &[shift(SpecialKey::Down)],
        );
        assert_eq!(scroll(&global_data), 2);
        type_into(
            &mut component,
            &mut global_data,
            0,
            &[shift(SpecialKey::Up)],
        );
        assert_eq!(scroll(&global_data), 1);
        type_into(
            &mut component,
            &mut global_data,
            0,
            &[shift(SpecialKey::Up), shift(SpecialKey::Up)],
        );
        assert_eq!(scroll(&global_data), 0);
        assert_eq!(global_data.state.discussions[&0].draft.text(), "draft");
    }

    #[test]
    fn the_input_cursor_follows_its_window_to_another_pane_slot() {
        let mut global_data = global_data_with_drafts(&["hello world"]);
        let mut first_slot = DiscussionComponent::new(crate::tui::pane_component::pane_id(0));
        let mut second_slot = DiscussionComponent::new(crate::tui::pane_component::pane_id(1));
        let left = key(Key::SpecialKey(SpecialKey::Left));

        let moves = [left.clone(), left.clone(), left.clone(), left.clone(), left];
        type_into(&mut first_slot, &mut global_data, 0, &moves);
        type_into(
            &mut second_slot,
            &mut global_data,
            0,
            &[key(Key::Character('X'))],
        );
        assert_eq!(
            global_data.state.discussions[&0].draft.text(),
            "hello Xworld"
        );
        type_into(
            &mut first_slot,
            &mut global_data,
            0,
            &[key(Key::Character('Y'))],
        );
        assert_eq!(
            global_data.state.discussions[&0].draft.text(),
            "hello XYworld"
        );
    }

    #[test]
    fn two_windows_of_one_pane_slot_keep_their_own_input_cursors() {
        let mut global_data = global_data_with_drafts(&["hello world", "other"]);
        let mut slot = DiscussionComponent::new(crate::tui::pane_component::pane_id(0));
        let left = key(Key::SpecialKey(SpecialKey::Left));
        let home = key(Key::SpecialKey(SpecialKey::Home));

        let moves = [left.clone(), left.clone(), left.clone(), left.clone(), left];
        type_into(&mut slot, &mut global_data, 0, &moves);
        type_into(
            &mut slot,
            &mut global_data,
            1,
            &[home, key(Key::Character('A'))],
        );
        type_into(&mut slot, &mut global_data, 0, &[key(Key::Character('X'))]);
        type_into(&mut slot, &mut global_data, 1, &[key(Key::Character('B'))]);
        assert_eq!(
            global_data.state.discussions[&0].draft.text(),
            "hello Xworld"
        );
        assert_eq!(global_data.state.discussions[&1].draft.text(), "ABother");
    }

    #[test]
    fn a_window_input_holds_the_mouse_while_it_selects() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        use crate::tui::state::DiscussionState;
        use crate::tui::widgets::input_line::InputLine;
        let mut state = AppState::blank_for_test();
        state.discussions.insert(
            0,
            DiscussionState {
                draft: InputLine::with_text("one two"),
                ..Default::default()
            },
        );
        let color = Color::from_u8(0, 0, 0);
        let mut ops = RenderOpIRVec::new();
        state.discussions.get_mut(&0).unwrap().draft.render(
            &mut ops,
            None,
            "",
            vp_col(0) + vp_row(9),
            20,
            1,
            true,
            (color, color, color),
        );
        let mouse = |kind| MouseInput {
            pos: vp_col(1) + vp_row(9),
            kind,
            maybe_modifier_keys: None,
        };
        let window = Window::Discussion(0);
        let down = mouse(MouseInputKind::MouseDown(Button::Left));
        let up = mouse(MouseInputKind::MouseUp(Button::Left));

        assert!(!state.input_mouse(Window::Discussion(1), &down));
        assert!(!state.input_mouse(Window::Report(1), &down));
        assert!(state.input_mouse(window, &down));
        assert_eq!(state.input_drag, Some(window));
        assert!(state.mouse_drag_active);
        assert!(state.input_mouse(window, &up));
        assert_eq!(state.input_drag, None);
        assert!(!state.mouse_drag_active);
        assert!(!state.input_mouse(window, &up));

        assert!(state.input_mouse(window, &down));
        state.cancel_input_drag();
        assert!(!state.mouse_drag_active);
        assert!(!state.discussions[&0].draft.selecting());
    }
}
