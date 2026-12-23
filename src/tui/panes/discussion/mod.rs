#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) mod document;
pub(crate) mod launch;
pub(crate) mod layout;
pub(crate) mod queue;
pub(crate) mod selection;
pub(crate) mod status;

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

    pub(crate) fn show(state: &mut crate::tui::state::AppState, id: usize) {
        use crate::tui::pane_manager::Window;
        crate::tui::focus::focus_window(state, Window::Discussion(id));
    }

    /// Runs the prompt of `node` again as a new sibling, with the model `spec`, and
    /// opens it. A refusal is reported in the tree.
    pub(crate) fn duplicate(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        node: &crate::conversation::NodeId,
        spec: crate::model_spec::ModelSpec,
    ) {
        // Prompts queued ahead of this one start first, so it cannot overtake them.
        Self::release_queue(state, main_tx.clone());
        if !state.queued_turns.is_empty() {
            state.tree_view.notice = Some("prompts are queued ahead of this one".to_string());
            return;
        }
        let launch = {
            let tree = state.conversations.read();
            let dir = tree.node_dir(node);
            let prompt = dir
                .as_ref()
                .map(|dir| crate::conversation::files::read_prompt_and_reply(dir).0)
                .unwrap_or_default();
            let input = dir.and_then(|dir| crate::conversation::files::read_typed_input(&dir));
            crate::tui::panes::discussion::launch::Launch::replay(&tree, node, prompt, spec)
                .map(|launch| crate::tui::panes::discussion::launch::Launch { input, ..launch })
        };
        let Some(launch) = launch else {
            return;
        };
        match crate::tui::panes::discussion::launch::start_turn(state, main_tx.clone(), launch) {
            Ok(sibling) => Self::open(state, main_tx, sibling),
            Err(refusal) => state.tree_view.notice = Some(refusal.into_reason()),
        }
    }

    /// Opens a window on the parent of `node` with the input prefilled with the node's
    /// prompt as it was typed, so that an edited version can be sent as a new sibling.
    pub(crate) fn open_edit(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        node: &crate::conversation::NodeId,
    ) {
        use crate::tui::state::DiscussionState;
        use crate::tui::widgets::input_line::InputLine;
        let (parent, draft, model) = {
            let tree = state.conversations.read();
            let Some(source) = tree.node(node) else {
                return;
            };
            let draft = tree
                .node_dir(node)
                .map(|dir| crate::conversation::files::read_input(&dir))
                .unwrap_or_default();
            (source.parent.clone(), draft, source.meta.model_spec())
        };
        let id = state.next_id();
        state.discussions.insert(
            id,
            DiscussionState {
                loaded: parent.is_none(),
                node: parent,
                draft: InputLine::with_text(draft),
                model,
                ..Default::default()
            },
        );
        Self::load_content(state, main_tx, id);
        Self::show(state, id);
    }

    /// Focuses the window showing `node`, or opens one with the model that ran it.
    pub(crate) fn open(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        node: crate::conversation::NodeId,
    ) {
        use crate::tui::state::DiscussionState;
        let existing = state
            .discussions
            .iter()
            .find(|(_, discussion)| discussion.node.as_ref() == Some(&node))
            .map(|(id, _)| *id);
        let id = existing.unwrap_or_else(|| {
            let id = state.next_id();
            let mut discussion = DiscussionState {
                node: Some(node),
                ..Default::default()
            };
            discussion.model = crate::tui::panes::discussion::launch::shown_meta(
                &state.conversations.read(),
                &discussion,
            )
            .and_then(|meta| meta.model_spec());
            state.discussions.insert(id, discussion);
            Self::load_content(state, main_tx, id);
            id
        });
        Self::show(state, id);
    }

    /// Opens a window for a new conversation, offering the model last picked.
    pub(crate) fn open_new_root(state: &mut crate::tui::state::AppState) {
        Self::show_new(state, crate::tui::state::DiscussionState::default());
    }

    /// Shows `discussion` as a new window, offering the model last picked.
    fn show_new(
        state: &mut crate::tui::state::AppState,
        discussion: crate::tui::state::DiscussionState,
    ) {
        let id = state.next_id();
        state.discussions.insert(
            id,
            crate::tui::state::DiscussionState {
                loaded: true,
                model: state.last_picked_model.clone(),
                ..discussion
            },
        );
        Self::show(state, id);
    }

    /// Opens a window for a new conversation whose prompt asks to investigate `todo`, unless
    /// the list lacks it.
    pub(crate) fn open_investigation(
        state: &mut crate::tui::state::AppState,
        todo: &crate::todo::TodoId,
    ) {
        use crate::todo::Status;
        use crate::tui::state::DiscussionState;
        use crate::tui::widgets::input_line::InputLine;
        let Some((title, status)) = state
            .todos
            .read()
            .item(todo)
            .map(|item| (item.title.clone(), item.status))
        else {
            return;
        };
        let ending = if status == Status::Backlog {
            "and reclassify it (todo or closed, with a reason)."
        } else {
            "and change its status only if your findings call for it, with a reason."
        };
        let prompt = format!(
            "Investigate todo {todo} \u{2014} {title}. Read it with the todo tool, find out \
             whether it is real and what it would take, record your findings as a comment, \
             {ending}"
        );
        Self::show_new(
            state,
            DiscussionState {
                draft: InputLine::with_text(prompt),
                investigates: Some(todo.clone()),
                ..Default::default()
            },
        );
    }

    /// Reads the prompt and reply of window `id`'s node off the UI thread.
    pub(crate) fn load_content(
        state: &crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: usize,
    ) {
        use crate::signal::AppSignal;
        let Some(discussion) = state.discussions.get(&id) else {
            return;
        };
        let Some(node) = discussion.node.clone() else {
            return;
        };
        let dir = state.conversations.read().node_dir(&node);
        let Some(dir) = dir else {
            return;
        };
        tokio::task::spawn_blocking(move || {
            let (prompt, reply) = crate::conversation::files::read_prompt_and_reply(&dir);
            let work_log = crate::conversation::files::read_work_log(&dir);
            crate::signal::send(
                &main_tx,
                AppSignal::NodeContentLoaded {
                    window_id: id,
                    node,
                    prompt,
                    reply,
                    work_log,
                },
            );
        });
    }

    /// Sends the draft of window `id`. A turn running on the node it shows takes it
    /// directly: it joins the loop at its next round and the draft is cleared. A prompt
    /// for any other turn is queued, and stays in the input until its turn starts. A
    /// refused send keeps the draft and explains itself in the window's notice.
    fn send(state: &mut crate::tui::state::AppState, main_tx: crate::signal::MainTx, id: usize) {
        use crate::tui::modal::model_picker;
        use crate::tui::panes::discussion::launch::Refusal;
        use crate::tui::state::ModelPickerPurpose;
        if Self::inject(state, id) {
            return;
        }
        let has_model = {
            let Some(discussion) = state.discussions.get(&id) else {
                return;
            };
            if discussion.draft.text().trim().is_empty() {
                return;
            }
            discussion.model.is_some()
        };
        // A queue held back goes first, so that this prompt cannot overtake it.
        Self::release_queue(state, main_tx.clone());
        if state.queued_turns.iter().any(|entry| entry.window == id) {
            return;
        }
        if !has_model {
            model_picker::open(state, main_tx, ModelPickerPurpose::Window(id));
            return;
        }
        let launched = if state.queued_turns.is_empty() {
            crate::tui::panes::discussion::launch::launch_window(state, main_tx, id)
        } else {
            Some(Err(Refusal::Busy(
                "prompts are queued ahead of this one".to_string(),
            )))
        };
        match launched {
            None | Some(Ok(())) => {}
            Some(Err(Refusal::Busy(_))) => {
                crate::tui::panes::discussion::queue::enqueue(state, id, None);
            }
            Some(Err(Refusal::Quota { until })) => {
                crate::tui::panes::discussion::queue::enqueue(state, id, Some(until));
            }
            Some(Err(refusal)) => {
                if let Some(discussion) = state.discussions.get_mut(&id) {
                    discussion.notice = Some(refusal.into_reason());
                }
            }
        }
    }

    /// Hands the draft of window `id` to the turn running on the node it shows, when
    /// there is one: it joins the loop at its next round and the draft is cleared.
    /// Returns whether it did.
    fn inject(state: &mut crate::tui::state::AppState, id: usize) -> bool {
        let Some(discussion) = state.discussions.get_mut(&id) else {
            return false;
        };
        let typed = discussion.draft.text().trim().to_string();
        if typed.is_empty() {
            return false;
        }
        let running = discussion
            .node
            .clone()
            .and_then(|node| state.running_turns.get(&node));
        let Some(handle) = running else {
            return false;
        };
        {
            let mut live = handle.live.lock();
            if live.closed {
                return false;
            }
            live.injected.push_back(typed);
        }
        discussion.draft.clear();
        discussion.notice = None;
        state.mark_session_dirty();
        true
    }

    /// Makes window `id` show `node`, the node its draft was just sent as.
    fn apply_sent(
        state: &mut crate::tui::state::AppState,
        id: usize,
        node: crate::conversation::NodeId,
        prompt: String,
    ) {
        let Some(discussion) = state.discussions.get_mut(&id) else {
            return;
        };
        discussion.node = Some(node);
        discussion.prompt = prompt;
        discussion.reply.clear();
        discussion.work_log.clear();
        discussion.log_start = 0;
        discussion.thinking.clear();
        discussion.draft.clear();
        discussion.loaded = true;
        discussion.notice = None;
        discussion.content_revision += 1;
        crate::tui::panes::discussion::document::start_view(state, id);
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
                Self::send(state, main_tx, id);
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
                    Self::restore_injected(state, &node, &handle);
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

/// Shows loaded content unless the window has moved to another node since.
pub(crate) fn content_loaded(
    state: &mut crate::tui::state::AppState,
    window_id: usize,
    node: &crate::conversation::NodeId,
    prompt: &str,
    reply: &str,
    work_log: &[String],
) {
    let Some(discussion) = state.discussions.get_mut(&window_id) else {
        return;
    };
    if discussion.node.as_ref() != Some(node) {
        return;
    }
    discussion.show_content(prompt.to_string(), reply.to_string(), work_log.to_vec());
    discussion.loaded = true;
    if discussion.model.is_none() {
        discussion.model = crate::tui::panes::discussion::launch::shown_meta(
            &state.conversations.read(),
            discussion,
        )
        .and_then(|meta| meta.model_spec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::document::locate;
    use crate::tui::pane_manager::Side;
    use crate::tui::panes::discussion::document::DocLine;
    use crate::tui::panes::discussion::document::part_text;
    use crate::tui::panes::discussion::launch::Launch;
    use crate::tui::panes::discussion::launch::Refusal;
    use crate::tui::panes::discussion::launch::TurnKind;
    use crate::tui::panes::discussion::launch::compose_launch;
    use crate::tui::panes::discussion::launch::node_mode;
    use crate::tui::panes::discussion::launch::start_turn;
    use crate::tui::panes::discussion::queue::drop_queue_entry;
    use crate::tui::panes::discussion::queue::move_queued;
    use crate::tui::panes::discussion::queue::ordinal;
    use crate::tui::panes::discussion::queue::queue_hint;
    use crate::tui::panes::discussion::queue::quota_hold;
    use crate::tui::panes::discussion::queue::take_back;
    use crate::tui::panes::discussion::status::fmt_elapsed;
    use crate::tui::panes::discussion::status::fmt_tokens;
    use crate::tui::panes::discussion::status::resume_hint;
    use crate::tui::panes::discussion::status::status_line;
    use crate::tui::panes::discussion::status::status_text;
    use crate::tui::test_support::frame_box;
    use crate::tui::test_support::key;
    use crate::tui::theme::Color;
    use camino::Utf8PathBuf;
    use std::sync::Arc;

    fn node_with_metadata(
        metadata: &str,
    ) -> (
        tempfile::TempDir,
        crate::conversation::ConversationTree,
        crate::conversation::NodeId,
    ) {
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        use crate::conversation::test_support::write_node;
        use crate::util::test_support::temp_root;
        let (tmp, root) = temp_root();
        let id = NodeId::new("2026-10-05T14-32-07Z");
        write_node(
            &root.join(id.as_str()),
            &[(crate::conversation::files::METADATA, metadata)],
        );
        (tmp, ConversationTree::load(&root), id)
    }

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

    #[test]
    fn token_counts_are_abbreviated() {
        assert_eq!(fmt_tokens(0), "0");
        assert_eq!(fmt_tokens(999), "999");
        assert_eq!(fmt_tokens(1000), "1k");
        assert_eq!(fmt_tokens(1200), "1k");
        assert_eq!(fmt_tokens(28937), "28k");
        assert_eq!(fmt_tokens(1_000_000), "1.0M");
        assert_eq!(fmt_tokens(1_234_567), "1.2M");
    }

    #[test]
    fn status_text_names_the_compact_type() {
        let (_tmp, tree, id) = node_with_metadata("type: compact\nstatus: done\ntokens-in: 1200\n");
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "done · compact · 1k");
        assert_eq!(alert, None);
    }

    #[test]
    fn status_text_does_not_repeat_a_commit_mode() {
        let (_tmp, tree, id) = node_with_metadata(
            "type: commit\nstatus: done\ncommits: 0123456789abcdef 89abcdef01234567\ntokens-in: 1200\ncached-in: 1152\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "done · 0123456 89abcde · 1k · 1k cached");
        assert_eq!(alert, None);
    }

    #[test]
    fn status_text_shows_the_cache_hits_of_the_context() {
        let (_tmp, tree, id) = node_with_metadata(
            "type: feedback\nstatus: done\ntokens-in: 28937\ncached-in: 28416\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "done · 28k · 28k cached");
        assert_eq!(alert, None);
    }

    #[test]
    fn status_text_does_not_repeat_the_feedback_mode() {
        let (_tmp, tree, id) =
            node_with_metadata("type: feedback\nstatus: done\ntokens-in: 28937\n");
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "done · 28k");
        assert_eq!(alert, None);
    }

    #[test]
    fn status_text_reports_the_error_of_a_failed_node() {
        let (_tmp, tree, id) =
            node_with_metadata("type: feedback\nstatus: failed\nerror: rate limited\n");
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "failed: rate limited");
        assert_eq!(alert, Some(0..text.len()));
    }

    #[test]
    fn the_red_part_of_a_failed_node_is_its_error_alone() {
        let (_tmp, tree, id) = node_with_metadata(
            "type: feedback\nstatus: failed\nerror: rate limited\n{\"detail\": 1}\ntokens-in: 1200\n",
        );
        let (text, alert) = status_text(&tree.node(&id).unwrap().meta);
        assert_eq!(text, "1k · failed: rate limited");
        assert_eq!(&text[alert.unwrap()], "failed: rate limited");
    }

    #[test]
    fn model_spec_needs_endpoint_model_and_a_known_effort() {
        let (_tmp, tree, id) =
            node_with_metadata("endpoint: router\nmodel: org/model-x\neffort: high\n");
        let spec = tree.node(&id).unwrap().meta.model_spec().unwrap();
        assert_eq!(spec.to_string(), "router/org/model-x/high");

        let (_tmp, tree, id) = node_with_metadata("endpoint: router\nmodel: m\n");
        assert!(tree.node(&id).unwrap().meta.model_spec().is_none());
    }

    #[test]
    fn node_mode_follows_the_node_type() {
        use crate::agent::Mode;
        let (_tmp, tree, id) = node_with_metadata("type: commit\n");
        assert_eq!(node_mode(tree.node(&id).unwrap()), Mode::Commit);
        let (_tmp, tree, id) = node_with_metadata("type: compact\n");
        assert_eq!(node_mode(tree.node(&id).unwrap()), Mode::Feedback);
    }

    /// A state over a done root `a1` and its failed child `a2`, which was sent with the
    /// `review` command; window 0 shows `a1` and window 1 shows `a2`.
    fn state_with_failed_child() -> (tempfile::TempDir, crate::tui::state::AppState) {
        use crate::agent::AgentConfig;
        use crate::agent::commands::Command;
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        use crate::model_spec::ModelSpec;
        use crate::tui::state::AppState;
        use crate::tui::state::DiscussionState;
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
        let parent = root.join("a1");
        let child = parent.join("a2");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(
            parent.join(crate::conversation::files::METADATA),
            "status: done\n",
        )
        .unwrap();
        std::fs::write(
            child.join(crate::conversation::files::METADATA),
            "status: failed\n",
        )
        .unwrap();
        std::fs::write(
            child.join(crate::conversation::files::PROMPT),
            "Review it.\n\nfoo",
        )
        .unwrap();
        std::fs::write(child.join(crate::conversation::files::INPUT), "/review foo").unwrap();

        let mut state = AppState::blank_for_test();
        *state.conversations.write() = ConversationTree::load(&root);
        state.agent = Arc::new(AgentConfig {
            commands: vec![
                Command::parse("review", "Review it.").unwrap(),
                Command::parse("squash", "---\nsystem-prompt: off\n---\nSquash since:").unwrap(),
            ],
            ..Default::default()
        });
        for (id, node) in [(0, "a1"), (1, "a2")] {
            state.discussions.insert(
                id,
                DiscussionState {
                    node: Some(NodeId::new(node)),
                    model: ModelSpec::parse("mock/m/low"),
                    loaded: true,
                    ..Default::default()
                },
            );
        }
        (tmp, state)
    }

    fn feedback_launch() -> Launch {
        use crate::agent::Mode;
        use crate::model_spec::ModelSpec;
        Launch {
            parent: None,
            prompt: "hello".to_string(),
            input: None,
            kind: TurnKind::Prompt(Mode::Feedback),
            command: None,
            spec: ModelSpec::parse("mock/m/low").unwrap(),
            investigates: None,
        }
    }

    /// A configured endpoint, so that a refusal is the trust gate and not a missing token.
    fn agent_with_endpoint() -> Arc<crate::agent::AgentConfig> {
        use crate::agent::AgentConfig;
        use crate::endpoint::Endpoint;
        use crate::endpoint::EndpointKind;
        use crate::endpoint::Provider;
        Arc::new(AgentConfig {
            endpoints: vec![Endpoint {
                name: "mock".to_string(),
                kind: EndpointKind::Http {
                    url: "http://localhost:1".to_string(),
                    token: "t".to_string(),
                    provider: Provider::OpenAi,
                },
            }],
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn no_turn_runs_in_a_repository_the_user_has_not_trusted() {
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = false;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        let refused = start_turn(&mut state, main_tx.clone(), feedback_launch());
        assert_eq!(refused, Err(Refusal::Untrusted));
        assert!(
            Refusal::Untrusted
                .into_reason()
                .contains("trust on the command line")
        );

        state.trusted = true;
        let started = start_turn(&mut state, main_tx, feedback_launch());
        assert!(started.is_ok(), "{started:?}");
    }

    #[tokio::test]
    async fn an_investigation_is_prefilled_and_links_the_node_it_starts_even_when_edited() {
        use crate::model_spec::ModelSpec;
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        let (tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let store_dir = Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        let todo = {
            let mut store = crate::todo::TodoStore::load(&store_dir);
            let todo = store
                .create(
                    1_700_000_000,
                    &NewItem {
                        parent: None,
                        title: "Flaky scroll",
                        summary: "",
                        body: "b",
                        priority: Priority::P2,
                        priority_reason: None,
                    },
                    &Origin::user(),
                )
                .unwrap();
            *state.todos.write() = store;
            todo
        };
        DiscussionComponent::open_investigation(&mut state, &todo);
        let id = state.next_id() - 1;
        let discussion = state.discussions.get_mut(&id).unwrap();
        let prompt = discussion.draft.text().to_string();
        assert!(prompt.contains(todo.as_str()) && prompt.contains("Flaky scroll"));
        discussion.draft = crate::tui::widgets::input_line::InputLine::with_text("look at it");
        discussion.model = Some(ModelSpec::parse("mock/m/low").unwrap());
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        let launched = launch::launch_window(&mut state, main_tx, id);
        assert!(matches!(launched, Some(Ok(()))), "{launched:?}");
        let node = state.discussions[&id].node.clone().unwrap();
        assert_eq!(
            state.todos.read().linked_to(&node),
            std::slice::from_ref(&todo)
        );
        assert_eq!(state.discussions[&id].investigates, None);
    }

    fn investigation_prompt(status: crate::todo::Status) -> String {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        let (tmp, mut state) = state_with_failed_child();
        let mut store = crate::todo::TodoStore::load(
            &Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap(),
        );
        let todo = store
            .create(
                1_700_000_000,
                &NewItem {
                    parent: None,
                    title: "Flaky scroll",
                    summary: "",
                    body: "b",
                    priority: Priority::P2,
                    priority_reason: None,
                },
                &Origin::user(),
            )
            .unwrap();
        store
            .set_status(&todo, status, None, &Origin::user(), 1_700_000_100)
            .unwrap();
        *state.todos.write() = store;
        let first = state.next_id() + 1;
        DiscussionComponent::open_investigation(&mut state, &todo);
        state.discussions[&first].draft.text().to_string()
    }

    #[test]
    fn a_backlog_investigation_asks_for_a_reclassification() {
        use crate::todo::Status;
        let prompt = investigation_prompt(Status::Backlog);
        assert!(prompt.contains("reclassify it (todo or closed, with a reason)"));
    }

    #[test]
    fn an_investigation_of_a_started_item_does_not_ask_to_demote_it() {
        use crate::todo::Status;
        let prompt = investigation_prompt(Status::InProgress);
        assert!(prompt.contains("only if your findings call for it"));
        assert!(!prompt.contains("reclassify"));
    }

    #[test]
    fn investigating_a_missing_item_opens_nothing() {
        let (_tmp, mut state) = state_with_failed_child();
        let first = state.next_id();
        let missing = crate::todo::TodoId::new("todo-2000-01-01-00-00");
        DiscussionComponent::open_investigation(&mut state, &missing);
        assert_eq!(state.next_id(), first + 1, "no window id was taken");
    }

    fn queue(state: &mut crate::tui::state::AppState, windows: &[usize]) {
        use crate::tui::state::PendingTurn;
        state.queued_turns = windows
            .iter()
            .map(|window| PendingTurn {
                window: *window,
                parent: None,
                hold_until: None,
            })
            .collect();
    }

    fn queued_windows(state: &crate::tui::state::AppState) -> Vec<usize> {
        state
            .queued_turns
            .iter()
            .map(|entry| entry.window)
            .collect()
    }

    #[tokio::test]
    async fn a_message_sent_while_the_turn_runs_reaches_the_turn_instead_of_the_queue() {
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        let node = start_turn(&mut state, main_tx.clone(), feedback_launch()).unwrap();
        state.discussions.get_mut(&0).unwrap().node = Some(node.clone());
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("also handle the parser");

        DiscussionComponent::send(&mut state, main_tx, 0);

        let handle = state.running_turns.get(&node).unwrap();
        assert_eq!(
            handle.live.lock().take_injected(),
            ["also handle the parser"]
        );
        assert!(state.discussions[&0].draft.text().is_empty());
        assert!(state.queued_turns.is_empty());
    }

    #[tokio::test]
    async fn a_message_for_a_closed_turn_is_queued_instead() {
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        let node = start_turn(&mut state, main_tx.clone(), feedback_launch()).unwrap();
        state.discussions.get_mut(&0).unwrap().node = Some(node.clone());
        state.running_turns.get(&node).unwrap().live.lock().closed = true;
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("too late");

        assert!(!DiscussionComponent::inject(&mut state, 0));
        let handle = state.running_turns.get(&node).unwrap();
        assert!(handle.live.lock().injected.is_empty());
        assert_eq!(state.discussions[&0].draft.text(), "too late");

        // Sent, it queues on the running turn rather than reaching it.
        DiscussionComponent::send(&mut state, main_tx, 0);
        assert_eq!(queued_windows(&state), [0]);
        assert!(
            state
                .running_turns
                .get(&node)
                .unwrap()
                .live
                .lock()
                .injected
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_message_the_turn_never_read_goes_back_to_the_input() {
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        let node = start_turn(&mut state, main_tx.clone(), feedback_launch()).unwrap();
        let handle = state.running_turns.get(&node).unwrap().clone();
        handle
            .live
            .lock()
            .injected
            .push_back("never read".to_string());

        // The window has something newer typed in it; the message lands under it.
        state.discussions.get_mut(&0).unwrap().node = Some(node.clone());
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("typed later");
        DiscussionComponent::restore_injected(&mut state, &node, &handle);
        assert_eq!(
            state.discussions[&0].draft.text(),
            "typed later\nnever read"
        );

        // An empty input takes the message as is.
        state.discussions.get_mut(&0).unwrap().draft.clear();
        handle.live.lock().injected.push_back("again".to_string());
        DiscussionComponent::restore_injected(&mut state, &node, &handle);
        assert_eq!(state.discussions[&0].draft.text(), "again");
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

    #[tokio::test]
    async fn a_resume_is_allowed_on_an_interrupted_node_that_already_has_children() {
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        // a2 already has a child, and its own turn failed.
        let root = state
            .conversations
            .read()
            .node_dir(&NodeId::new("a1"))
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let dir = root.join("a1").join("a2");
        std::fs::create_dir_all(dir.join("a3")).unwrap();
        std::fs::write(
            dir.join("a3").join(crate::conversation::files::METADATA),
            "status: done\n",
        )
        .unwrap();
        *state.conversations.write() = ConversationTree::load(&root);
        assert!(
            !state
                .conversations
                .read()
                .node(&NodeId::new("a2"))
                .unwrap()
                .children
                .is_empty()
        );

        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("go on");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(matches!(launch.kind, TurnKind::Continue { .. }));
        assert!(
            start_turn(&mut state, main_tx, launch).is_ok(),
            "a resume of an interrupted node with children must be allowed"
        );
    }

    #[tokio::test]
    async fn the_model_of_a_window_whose_turn_runs_cannot_be_changed() {
        use crate::tui::modal::Modal;
        use crate::tui::modal::model_picker;
        use crate::tui::state::ModelPickerPurpose;
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        let node = start_turn(&mut state, main_tx.clone(), feedback_launch()).unwrap();
        state.discussions.get_mut(&0).unwrap().node = Some(node);

        model_picker::open(&mut state, main_tx, ModelPickerPurpose::Window(0));

        assert!(
            !matches!(state.modal, Some(Modal::ModelPicker(_))),
            "the picker of a running turn never opens"
        );
        assert_eq!(
            state.discussions[&0].notice.as_deref(),
            Some("this turn is running: its model is fixed until it ends")
        );
    }

    #[test]
    fn ordinal_names_a_place_in_the_queue() {
        let places: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 101, 111]
            .into_iter()
            .map(ordinal)
            .collect();
        assert_eq!(
            places,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "101st",
                "111th"
            ]
        );
    }

    #[test]
    fn a_queued_prompt_moves_one_place_at_a_time_and_stops_at_the_ends() {
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        queue(&mut state, &[7, 8, 9]);

        move_queued(&mut state, 9, true);
        assert_eq!(queued_windows(&state), [7, 9, 8]);
        move_queued(&mut state, 9, true);
        move_queued(&mut state, 9, true);
        assert_eq!(queued_windows(&state), [9, 7, 8]);
        move_queued(&mut state, 7, false);
        move_queued(&mut state, 7, false);
        assert_eq!(queued_windows(&state), [9, 8, 7]);
        move_queued(&mut state, 4, true);
        assert_eq!(queued_windows(&state), [9, 8, 7]);

        drop_queue_entry(&mut state, 8);
        assert_eq!(queued_windows(&state), [9, 7]);
        assert!(
            queue_hint(&state, 7)
                .unwrap()
                .starts_with("queued · 2nd · ")
        );
        assert!(queue_hint(&state, 8).is_none());
    }

    #[test]
    fn elapsed_time_drops_the_leading_zero_units_only() {
        assert_eq!(fmt_elapsed(0), "0s");
        assert_eq!(fmt_elapsed(59), "59s");
        assert_eq!(fmt_elapsed(60), "1m 0s");
        assert_eq!(fmt_elapsed(125), "2m 5s");
        assert_eq!(fmt_elapsed(3605), "1h 0m 5s");
        assert_eq!(fmt_elapsed(3725), "1h 2m 5s");
    }

    #[test]
    fn the_work_log_text_follows_the_entries_shown() {
        use crate::tui::selection::DocPart;
        use crate::tui::state::DiscussionState;
        let discussion = DiscussionState {
            work_log: vec!["old".into(), "new".into()],
            log_start: 1,
            ..crate::tui::state::DiscussionState::default()
        };
        assert_eq!(part_text(&discussion, DocPart::WorkLog), "new");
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
    fn status_line_shows_the_place_of_a_queued_prompt() {
        let (_tmp, mut state) = state_with_failed_child();
        let (idle, _) = status_line(&state, 0, &state.discussions[&0]);
        assert!(!idle.contains("queued"));

        queue(&mut state, &[1, 0]);
        let (status, alert) = status_line(&state, 0, &state.discussions[&0]);
        assert!(status.starts_with("queued · 2nd · "));
        assert!(status.ends_with("Esc:Take back"));
        assert_eq!(alert, None);
    }

    #[test]
    fn a_quota_hold_shows_only_on_the_head_of_the_queue() {
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        let until = crate::util::time::now_secs() + 3600;
        state.queued_turns = vec![
            PendingTurn {
                window: 1,
                parent: None,
                hold_until: None,
            },
            PendingTurn {
                window: 0,
                parent: None,
                hold_until: Some(until),
            },
        ];
        let hint = queue_hint(&state, 0).unwrap();
        assert!(hint.starts_with("queued · 2nd · "), "{hint}");

        state.queued_turns.swap(0, 1);
        let hint = queue_hint(&state, 0).unwrap();
        assert!(hint.starts_with("queued · 1st · "), "{hint}");
        assert!(quota_hold(&state, 0).is_some());
    }

    #[test]
    fn a_notice_is_the_red_end_of_the_status_line() {
        let (_tmp, mut state) = state_with_failed_child();
        queue(&mut state, &[0]);
        state.discussions.get_mut(&0).unwrap().notice = Some("nope".to_string());
        let (status, alert) = status_line(&state, 0, &state.discussions[&0]);
        assert!(status.starts_with("queued · 1st · "), "{status}");
        assert_eq!(&status[alert.unwrap()], "nope");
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
    fn the_quota_hold_ends_with_its_time() {
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        state.queued_turns = vec![PendingTurn {
            window: 0,
            parent: None,
            hold_until: Some(crate::util::time::now_secs() + 3600),
        }];
        let (status, alert) = status_line(&state, 0, &state.discussions[&0]);
        assert!(status.starts_with("queued · 1st · "), "{status}");
        assert!(
            status[alert.unwrap()].starts_with("queue held: the quota is used up"),
            "{status}"
        );

        state.queued_turns[0].hold_until = Some(crate::util::time::now_secs() - 1);
        assert_eq!(status_line(&state, 0, &state.discussions[&0]).1, None);
    }

    #[test]
    fn a_draft_is_composed_below_a_done_node_and_beside_a_failed_one() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        let (_tmp, mut state) = state_with_failed_child();
        assert!(compose_launch(&state, 0).is_none());

        for discussion in state.discussions.values_mut() {
            discussion.draft.set_text("/review bar");
        }
        let below = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(below.parent, Some(NodeId::new("a1")));
        assert_eq!(below.prompt, "Review it.\n\nbar");
        assert_eq!(below.input.as_deref(), Some("/review bar"));
        assert_eq!(below.command.as_deref(), Some("review"));
        assert!(matches!(below.kind, TurnKind::Prompt(Mode::Feedback)));

        let beside = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(beside.parent, Some(NodeId::new("a1")));

        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/squash main");
        let squash = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(squash.prompt, "Squash since:\n\nmain");
        assert_eq!(squash.input.as_deref(), Some("/squash main"));
        assert_eq!(squash.command.as_deref(), Some("squash"));
        assert!(matches!(squash.kind, TurnKind::NoSystemPrompt));

        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("as typed");
        let typed = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(typed.prompt, "as typed");
        assert!(typed.input.is_none());
        assert!(typed.command.is_none());

        state.discussions.get_mut(&0).unwrap().model = None;
        assert!(compose_launch(&state, 0).is_none());
    }

    #[test]
    fn a_whitespace_padded_draft_is_trimmed_and_the_draft_keeps_its_text() {
        let (_tmp, mut state) = state_with_failed_child();
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("\n  review the parser  \n");
        let launch = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(launch.prompt, "review the parser");
        assert!(launch.input.is_none());
        assert_eq!(
            state.discussions[&0].draft.text(),
            "\n  review the parser  \n"
        );
    }

    #[test]
    fn continue_composes_a_child_of_the_node_shown() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        use crate::conversation::NodeType;
        let (_tmp, mut state) = state_with_failed_child();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/continue");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a2")));
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Feedback,
                ..
            }
        ));
        assert!(launch.command.is_none());

        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.node_type = Some(NodeType::Commit);
            })
            .unwrap();
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Commit,
                system_prompt: true
            }
        ));
        assert!(launch.command.is_none());
        // Resuming an interrupted update keeps it an update, so it is never nudged to commit.
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.command = Some("update".to_string());
                meta.no_system_prompt = true;
            })
            .unwrap();
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Commit,
                system_prompt: false
            }
        ));
        assert_eq!(launch.command.as_deref(), Some("update"));
        // The note carries the recorded error and the prompt as typed.
        assert!(launch.prompt.contains("was interrupted"));
        assert!(launch.prompt.contains("[Note from Explorer:"));
        assert!(launch.input.as_deref() == Some("/continue"));

        // Bare, in a new conversation: nothing to resume.
        state.discussions.get_mut(&0).unwrap().node = None;
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/continue");
        assert!(matches!(
            compose_launch(&state, 0),
            Some(Err(Refusal::Rejected(reason))) if reason.contains("nothing to resume")
        ));
    }

    #[test]
    fn continue_note_carries_the_error_and_says_the_work_was_discarded() {
        use crate::conversation::NodeId;
        let (_tmp, mut state) = state_with_failed_child();
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.error = Some("rate limited".into());
                meta.scratch_reset = true;
            })
            .unwrap();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/continue finish it");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(launch.prompt.contains("was interrupted: rate limited"));
        assert!(launch.prompt.contains("discarded"));
        assert!(!launch.prompt.contains("stash"));
        assert!(
            launch
                .prompt
                .ends_with("Additional instructions from the user: finish it")
        );
    }

    #[test]
    fn continue_note_does_not_claim_a_discard_when_the_turn_left_nothing() {
        let (_tmp, mut state) = state_with_failed_child();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/continue");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(!launch.prompt.contains("discarded"));
        assert!(launch.prompt.contains("nothing was lost"));
    }

    #[test]
    fn commit_command_composes_a_go_ahead_in_commit_mode() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        let (_tmp, mut state) = state_with_failed_child();
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/commit");
        let bare = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(bare.parent, Some(NodeId::new("a1")));
        assert_eq!(bare.prompt, "OK, go ahead.");
        assert_eq!(bare.input.as_deref(), Some("/commit"));
        assert!(bare.command.is_none());
        assert!(matches!(bare.kind, TurnKind::Prompt(Mode::Commit)));

        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/commit keep the name");
        let detailed = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(
            detailed.prompt,
            "OK, go ahead.\n\nAdditional instructions:\n\nkeep the name"
        );
        assert_eq!(detailed.input.as_deref(), Some("/commit keep the name"));

        let root = state.discussions.get_mut(&0).unwrap();
        root.node = None;
        assert!(matches!(
            compose_launch(&state, 0),
            Some(Ok(Launch { parent: None, .. }))
        ));
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/commit ");
        assert!(matches!(
            compose_launch(&state, 0),
            Some(Err(Refusal::Rejected(_)))
        ));
    }

    #[test]
    fn the_empty_input_of_an_interrupted_node_says_a_message_resumes_it() {
        let (_tmp, state) = state_with_failed_child();
        // Window 1 shows the failed a2; window 0 shows the done a1.
        assert_eq!(
            resume_hint(&state, &state.discussions[&1]).as_deref(),
            Some("sending a message resumes the interrupted turn")
        );
        assert!(resume_hint(&state, &state.discussions[&0]).is_none());
    }

    #[test]
    fn a_plain_message_on_a_failed_node_resumes_it() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        let (_tmp, mut state) = state_with_failed_child();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("keep going, use the other parser");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a2")));
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Feedback,
                ..
            }
        ));
        assert!(launch.prompt.contains("was interrupted"));
        assert_eq!(
            launch.input.as_deref(),
            Some("keep going, use the other parser")
        );
        assert!(launch.command.is_none());

        // A slash command keeps its meaning: it runs as a sibling of the failed node.
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/review bar");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a1")));
        assert!(matches!(launch.kind, TurnKind::Prompt(Mode::Feedback)));

        // A done node takes a child as before.
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("and now this");
        let launch = compose_launch(&state, 0).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a1")));
        assert!(matches!(launch.kind, TurnKind::Prompt(Mode::Feedback)));
    }

    #[test]
    fn update_command_composes_its_task_as_a_commit_turn() {
        use crate::conversation::NodeId;
        let (_tmp, mut state) = state_with_failed_child();
        for (typed, expected) in [
            ("/update", crate::agent::commands::update_prompt("")),
            (
                "/update docs/ only",
                crate::agent::commands::update_prompt("docs/ only"),
            ),
        ] {
            state.discussions.get_mut(&0).unwrap().draft.set_text(typed);
            let launch = compose_launch(&state, 0).unwrap().unwrap();
            assert_eq!(launch.parent, Some(NodeId::new("a1")));
            assert_eq!(launch.prompt, expected);
            assert_eq!(launch.input.as_deref(), Some(typed));
            assert_eq!(launch.command.as_deref(), Some("update"));
            assert!(matches!(launch.kind, TurnKind::Update));
        }

        // Unlike `/commit`, an update needs no node to go with: it runs in a new conversation too.
        let root = state.discussions.get_mut(&0).unwrap();
        root.node = None;
        root.draft.set_text("/update ");
        assert!(matches!(
            compose_launch(&state, 0),
            Some(Ok(Launch { parent: None, .. }))
        ));
    }

    #[test]
    fn an_update_node_replays_as_an_update_turn() {
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        use crate::model_spec::ModelSpec;
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
        let update = root.join("a1");
        std::fs::create_dir_all(&update).unwrap();
        std::fs::write(
            update.join(crate::conversation::files::METADATA),
            "type: commit\ncommand: update\nsystem-prompt: off\n",
        )
        .unwrap();
        let tree = ConversationTree::load(&root);
        let spec = ModelSpec::parse("mock/m/low").unwrap();
        let launch = Launch::replay(&tree, &NodeId::new("a1"), "go".to_string(), spec).unwrap();
        assert!(matches!(launch.kind, TurnKind::Update));
        assert_eq!(launch.command.as_deref(), Some("update"));
    }

    #[test]
    fn a_message_on_a_cancelled_node_resumes_it() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        use crate::conversation::NodeStatus;
        let (_tmp, mut state) = state_with_failed_child();
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.status = Some(NodeStatus::Cancelled);
            })
            .unwrap();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("go on");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a2")));
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Feedback,
                ..
            }
        ));
        assert!(launch.prompt.contains(crate::conversation::CANCELLED_ERROR));
    }

    #[test]
    fn a_failed_commit_node_resumes_in_commit_mode() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        use crate::conversation::NodeType;
        let (_tmp, mut state) = state_with_failed_child();
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.node_type = Some(NodeType::Commit);
            })
            .unwrap();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("go on");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert!(matches!(
            launch.kind,
            TurnKind::Continue {
                mode: Mode::Commit,
                ..
            }
        ));
    }

    #[test]
    fn a_message_on_a_failed_compact_node_does_not_resume_it() {
        use crate::agent::Mode;
        use crate::conversation::NodeId;
        use crate::conversation::NodeType;
        let (_tmp, mut state) = state_with_failed_child();
        state
            .conversations
            .write()
            .update_meta(&NodeId::new("a2"), |meta| {
                meta.node_type = Some(NodeType::Compact);
            })
            .unwrap();
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("try again");
        let launch = compose_launch(&state, 1).unwrap().unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a1")));
        assert!(matches!(launch.kind, TurnKind::Prompt(Mode::Feedback)));

        // And `/continue` there is refused rather than building on nothing.
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/continue");
        assert!(matches!(
            compose_launch(&state, 1),
            Some(Err(Refusal::Rejected(reason))) if reason.contains("no work to resume")
        ));
    }

    #[test]
    fn take_back_takes_the_head_most_prompt_below_the_node() {
        use crate::conversation::NodeId;
        use crate::tui::state::DiscussionState;
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        state.queued_turns = vec![
            PendingTurn {
                window: 1,
                parent: Some(NodeId::new("a1")),
                hold_until: None,
            },
            PendingTurn {
                window: 2,
                parent: Some(NodeId::new("a1")),
                hold_until: None,
            },
        ];
        state.discussions.insert(
            2,
            DiscussionState {
                node: Some(NodeId::new("a1")),
                ..Default::default()
            },
        );
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("queued text");

        take_back(
            &mut state,
            tokio::sync::mpsc::channel(1).0,
            &NodeId::new("a3"),
        );
        assert_eq!(queued_windows(&state), [1, 2]);

        // The head-most entry leaves the queue and its text stays its window's draft;
        // release then drops the other window's entry, whose draft is empty.
        take_back(&mut state, main_tx, &NodeId::new("a1"));
        assert!(state.queued_turns.is_empty());
        assert_eq!(state.discussions[&1].draft.text(), "queued text");
    }

    #[tokio::test]
    async fn a_copy_still_being_made_holds_the_repository_and_the_queue_in_order() {
        use crate::agent::Mode;
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(false));

        // A copy still being walked reads the tree: the commit waits for the walk to end.
        let commit = Launch {
            kind: TurnKind::Prompt(Mode::Commit),
            ..feedback_launch()
        };
        let Err(Refusal::Busy(reason)) = start_turn(&mut state, main_tx.clone(), commit) else {
            panic!("a commit started while a copy was being made");
        };
        assert!(
            reason.contains("1 feedback turn is still copying"),
            "{reason}"
        );

        // The commit is first in the queue: a feedback prompt behind it does not jump ahead.
        for (window, text) in [(0, "/commit"), (1, "look at x")] {
            state
                .discussions
                .get_mut(&window)
                .unwrap()
                .draft
                .set_text(text);
        }
        let parent = state.discussions[&0].node.clone();
        state.queued_turns = vec![
            PendingTurn {
                window: 0,
                parent,
                hold_until: None,
            },
            PendingTurn {
                window: 1,
                parent: Some(NodeId::new("a2")),
                hold_until: None,
            },
        ];
        DiscussionComponent::release_queue(&mut state, main_tx.clone());
        assert_eq!(queued_windows(&state), [0, 1]);
        assert_eq!(state.running_turns.len(), 1);
        let notice = state.discussions[&0].notice.as_deref().unwrap();
        assert!(
            notice.starts_with("queue held: 1 feedback turn is still copying"),
            "{notice}"
        );
        assert_eq!(state.discussions[&1].notice, None);

        // The copy is made: the commit starts without waiting for the turn made in it.
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(true));
        DiscussionComponent::release_queue(&mut state, main_tx);
        assert_eq!(state.running_turns.len(), 2);
        assert!(!queued_windows(&state).contains(&0));
    }

    #[tokio::test]
    async fn a_feedback_turn_in_place_starts_beside_copies() {
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(true));

        // The repository of the test has no build, so the turn is planned in place.
        let started = start_turn(&mut state, main_tx, feedback_launch());
        assert!(started.is_ok(), "{started:?}");
        assert_eq!(state.running_turns.len(), 2);
    }

    #[tokio::test]
    async fn two_turns_of_the_repository_still_exclude_each_other() {
        use crate::agent::Mode;
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(true));
        let commit = Launch {
            kind: TurnKind::Prompt(Mode::Commit),
            ..feedback_launch()
        };
        assert!(start_turn(&mut state, main_tx.clone(), commit).is_ok());

        // The commit now works the repository itself: nothing else may join it.
        let other = Launch {
            kind: TurnKind::Prompt(Mode::Commit),
            ..feedback_launch()
        };
        let Err(Refusal::Busy(reason)) = start_turn(&mut state, main_tx.clone(), other) else {
            panic!("a second repository turn started");
        };
        assert!(reason.contains("repository itself"), "{reason}");
        let Err(Refusal::Busy(reason)) = start_turn(&mut state, main_tx.clone(), feedback_launch())
        else {
            panic!("a feedback turn started beside a commit");
        };
        assert!(reason.contains("repository itself"), "{reason}");
    }

    #[test]
    fn dropping_the_head_of_the_queue_asks_for_a_release() {
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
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
        crate::tui::panes::discussion::queue::drop_queue_entry(&mut state, 1);
        assert!(!state.release_pending);
        crate::tui::panes::discussion::queue::drop_queue_entry(&mut state, 0);
        assert!(state.release_pending);
    }

    #[test]
    fn moving_a_prompt_past_a_quota_held_head_asks_for_a_release() {
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        state.queued_turns = vec![
            PendingTurn {
                window: 0,
                parent: None,
                hold_until: Some(crate::util::time::now_secs() + 3600),
            },
            PendingTurn {
                window: 1,
                parent: None,
                hold_until: None,
            },
        ];
        crate::tui::panes::discussion::queue::move_queued(&mut state, 1, true);
        assert_eq!(queued_windows(&state), [1, 0]);
        assert!(state.release_pending);
    }

    #[test]
    fn taking_back_a_queued_prompt_clears_the_held_notice() {
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        state.queued_turns = vec![PendingTurn {
            window: 1,
            parent: None,
            hold_until: None,
        }];
        state.discussions.get_mut(&1).unwrap().notice =
            Some("queue held: a turn is running · Enter:Retry".to_string());
        crate::tui::panes::discussion::queue::drop_queue_entry(&mut state, 1);
        assert_eq!(state.discussions[&1].notice, None);
    }

    #[tokio::test]
    async fn a_prompt_sent_behind_a_held_commit_queues_behind_it() {
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state
            .running_turns
            .insert(NodeId::new("c1"), TurnHandle::for_test_copy(false));
        state
            .discussions
            .get_mut(&0)
            .unwrap()
            .draft
            .set_text("/commit");
        state
            .discussions
            .get_mut(&1)
            .unwrap()
            .draft
            .set_text("/compact");
        let parent = state.discussions[&0].node.clone();
        state.queued_turns = vec![PendingTurn {
            window: 0,
            parent,
            hold_until: None,
        }];

        // A compact turn would be admitted beside the copy, but the commit ahead of it waits.
        DiscussionComponent::send(&mut state, main_tx, 1);
        assert_eq!(queued_windows(&state), [0, 1]);
        assert_eq!(state.running_turns.len(), 1);
    }

    #[test]
    fn esc_takes_back_the_prompt_of_its_own_window_only() {
        use crate::agent::Mode;
        use crate::agent::turn::TurnHandle;
        use crate::conversation::NodeId;
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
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

        assert_eq!(queued_windows(&global_data.state), [0]);
        assert_eq!(global_data.state.discussions[&1].draft.text(), "second");
    }

    #[test]
    fn a_queued_prompt_that_cannot_be_sent_leaves_the_queue() {
        use crate::conversation::NodeId;
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        state.discussions.get_mut(&0).unwrap().draft.set_text("go");
        state.discussions.get_mut(&1).unwrap().draft.set_text("   ");
        state.queued_turns = vec![
            PendingTurn {
                window: 5,
                parent: None,
                hold_until: None,
            },
            PendingTurn {
                window: 1,
                parent: Some(NodeId::new("a2")),
                hold_until: None,
            },
            PendingTurn {
                window: 0,
                parent: None,
                hold_until: None,
            },
        ];

        DiscussionComponent::release_queue(&mut state, main_tx);

        assert!(state.queued_turns.is_empty());
        assert!(state.running_turns.is_empty());
        assert!(state.discussions[&1].notice.is_none());
        assert_eq!(
            state.discussions[&0].notice.as_deref(),
            Some("this window moved on since the prompt was queued")
        );
        assert_eq!(state.discussions[&0].draft.text(), "go");
    }

    #[tokio::test]
    async fn a_used_up_quota_refuses_a_turn_until_the_reset() {
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        let resets_at = crate::util::time::now_secs() + 3600;
        state.usage.insert(
            "mock".to_string(),
            crate::usage::Usage::used_up(Some(resets_at)),
        );

        let refused = start_turn(&mut state, main_tx.clone(), feedback_launch());
        assert_eq!(refused, Err(Refusal::Quota { until: resets_at }));
        assert!(
            Refusal::Quota { until: resets_at }
                .into_reason()
                .contains("used up until")
        );

        // The window has started over: the turn runs.
        state.usage.get_mut("mock").unwrap().windows[0].resets_at =
            Some(crate::util::time::now_secs() - 1);
        let started = start_turn(&mut state, main_tx, feedback_launch());
        assert!(started.is_ok(), "{started:?}");
    }

    #[tokio::test]
    async fn a_prompt_sent_with_the_quota_used_up_is_queued_until_the_reset() {
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _rx) = tokio::sync::mpsc::channel(8);
        state.discussions.get_mut(&0).unwrap().draft.set_text("go");
        let resets_at = crate::util::time::now_secs() + 3600;
        state.usage.insert(
            "mock".to_string(),
            crate::usage::Usage::used_up(Some(resets_at)),
        );

        // The prompt is accepted and queued rather than sent into the used-up quota.
        DiscussionComponent::send(&mut state, main_tx.clone(), 0);
        assert_eq!(queued_windows(&state), [0]);
        assert!(state.running_turns.is_empty());
        assert_eq!(state.queued_turns[0].hold_until, Some(resets_at));
        assert!(
            queue_hint(&state, 0)
                .unwrap()
                .starts_with("queued · 1st · ")
        );
        assert!(quota_hold(&state, 0).is_some());

        // Nothing tries the prompt again before the reset passes.
        DiscussionComponent::release_queue(&mut state, main_tx.clone());
        assert_eq!(queued_windows(&state), [0]);
        assert_eq!(state.discussions[&0].notice, None);

        // The hold lifts and the window has started over: the prompt starts on its own.
        state.queued_turns[0].hold_until = Some(crate::util::time::now_secs() - 1);
        state.usage.insert(
            "mock".to_string(),
            crate::usage::Usage::used_up(Some(resets_at - 7200)),
        );
        DiscussionComponent::release_queue(&mut state, main_tx);
        assert!(state.queued_turns.is_empty());
        assert_eq!(state.running_turns.len(), 1);
    }

    #[test]
    fn a_hold_that_lifts_into_a_still_used_up_quota_is_held_again() {
        use crate::conversation::NodeId;
        use crate::tui::state::PendingTurn;
        let (_tmp, mut state) = state_with_failed_child();
        state.agent = agent_with_endpoint();
        state.trusted = true;
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        state.discussions.get_mut(&0).unwrap().draft.set_text("go");
        let resets_at = crate::util::time::now_secs() + 3600;
        state.usage.insert(
            "mock".to_string(),
            crate::usage::Usage::used_up(Some(resets_at)),
        );
        state.queued_turns = vec![PendingTurn {
            window: 0,
            parent: Some(NodeId::new("a1")),
            hold_until: Some(crate::util::time::now_secs() - 1),
        }];

        DiscussionComponent::release_queue(&mut state, main_tx);

        // The quota is still used up: the prompt waits for the new reset, not a failure.
        assert_eq!(queued_windows(&state), [0]);
        assert_eq!(state.queued_turns[0].hold_until, Some(resets_at));
        assert_eq!(state.discussions[&0].notice, None);
        let hold = quota_hold(&state, 0).unwrap();
        assert!(
            hold.starts_with("queue held: the quota is used up"),
            "{hold}"
        );
    }

    #[test]
    fn replay_keeps_parent_mode_and_command_of_the_node() {
        use crate::agent::Mode;
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        use crate::model_spec::ModelSpec;
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
        let parent = root.join("a1");
        let commit = parent.join("a2");
        let compact = parent.join("a3");
        let squash = parent.join("a4");
        for (dir, metadata) in [
            (&parent, "type: feedback\n"),
            (&commit, "type: commit\ncommand: review\n"),
            (&compact, "type: compact\n"),
            (
                &squash,
                "type: commit\ncommand: squash\nsystem-prompt: off\n",
            ),
        ] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(crate::conversation::files::METADATA), metadata).unwrap();
        }
        let tree = ConversationTree::load(&root);
        let spec = ModelSpec::parse("mock/m/low").unwrap();

        let launch =
            Launch::replay(&tree, &NodeId::new("a2"), "do it".to_string(), spec.clone()).unwrap();
        assert_eq!(launch.parent, Some(NodeId::new("a1")));
        assert_eq!(launch.prompt, "do it");
        assert!(matches!(launch.kind, TurnKind::Prompt(Mode::Commit)));
        assert_eq!(launch.command.as_deref(), Some("review"));

        let typed = "/compact keep names".to_string();
        let launch = Launch::replay(&tree, &NodeId::new("a3"), typed, spec.clone()).unwrap();
        assert!(
            matches!(launch.kind, TurnKind::Compact { ref instructions } if instructions == "keep names")
        );

        let launch =
            Launch::replay(&tree, &NodeId::new("a4"), "x".to_string(), spec.clone()).unwrap();
        assert!(matches!(launch.kind, TurnKind::NoSystemPrompt));
        assert_eq!(launch.command.as_deref(), Some("squash"));

        let root_launch =
            Launch::replay(&tree, &NodeId::new("a1"), "hi".to_string(), spec).unwrap();
        assert_eq!(root_launch.parent, None);
        assert!(matches!(root_launch.kind, TurnKind::Prompt(Mode::Feedback)));
    }

    #[tokio::test]
    async fn opening_a_node_starts_nothing_and_keeps_what_the_attempt_left() {
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeId;
        use crate::tui::state::AppState;
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
        let dir = root.join("a1").join("a2");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            root.join("a1").join(crate::conversation::files::METADATA),
            "status: done\n",
        )
        .unwrap();
        // No endpoint, model or effort: opening must not need them.
        let metadata = "status: failed\nerror: boom\n";
        std::fs::write(dir.join(crate::conversation::files::METADATA), metadata).unwrap();
        std::fs::write(dir.join(crate::conversation::files::PROMPT), "do it").unwrap();
        std::fs::write(dir.join(crate::conversation::files::REPLY), "partial").unwrap();
        std::fs::write(
            dir.join(crate::conversation::files::ACTIVITY),
            "- shell ls\n",
        )
        .unwrap();
        std::fs::write(dir.join(crate::conversation::files::TRANSCRIPT), "{}\n").unwrap();
        std::fs::create_dir_all(dir.join(crate::conversation::files::AGENTS_DIR).join("1"))
            .unwrap();
        std::fs::create_dir_all(dir.join(crate::conversation::files::PROCESSES_DIR)).unwrap();

        let mut state = AppState::blank_for_test();
        *state.conversations.write() = ConversationTree::load(&root);
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(1);
        DiscussionComponent::open(&mut state, main_tx, NodeId::new("a2"));

        assert_eq!(state.discussions.len(), 1);
        let discussion = state.discussions.values().next().unwrap();
        assert_eq!(discussion.node, Some(NodeId::new("a2")));
        assert!(discussion.draft.text().is_empty());
        assert!(discussion.notice.is_none());
        assert!(state.running_turns.is_empty());
        for name in [
            crate::conversation::files::REPLY,
            crate::conversation::files::ACTIVITY,
            crate::conversation::files::TRANSCRIPT,
        ] {
            assert!(dir.join(name).exists(), "{name} was deleted");
        }
        for name in [
            crate::conversation::files::AGENTS_DIR,
            crate::conversation::files::PROCESSES_DIR,
        ] {
            assert!(dir.join(name).exists(), "{name}/ was deleted");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join(crate::conversation::files::METADATA)).unwrap(),
            metadata
        );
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
