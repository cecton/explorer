//! The conversation tree as a modal: a frameless panel over one whole column of the surface.
//!
//! Which column it covers takes the first column of the grid with no pane in it. Only when
//! every column holds one does it follow where the keyboard was: the one just right of the
//! column holding the focused window, so the pane being worked in stays in view, or the one
//! just left of it when that window is in the last column. The panel is told apart from the
//! panes by `Ui::overlay` and its blank padding, not by a frame.
#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::collections::HashSet;

pub(crate) mod filter;
pub(crate) mod input;
pub(crate) mod layout;
pub(crate) mod render;
pub(crate) mod state;
pub(crate) mod todo;

#[cfg(test)]
pub(crate) mod test_support;

#[derive(Default)]
pub struct ConversationTreeComponent {
    content_origin_row: usize,
    content_origin_col: usize,
    /// Columns the rows were painted in: the panel's scrollbar is not a row.
    content_width: usize,
    /// Row index shown on each visible content line, for mouse hit-testing.
    line_rows: Vec<usize>,
    /// Clickable commit label of each visible line as `(start column, width)`:
    /// `Some` only on a head line whose node has commits.
    label_zones: Vec<Option<(usize, usize)>>,
    /// A double click ends its run, so the press after it starts another.
    last_click: crate::tui::widgets::multi_click::MultiClick<usize>,
    /// The filter's last answer, so a frame that changes neither the query nor the tree
    /// does not run it again.
    filter_cache: filter::FilterCache,
    pub(crate) scrollbar: crate::tui::widgets::scrollbar::Scrollbar,
}

impl ConversationTreeComponent {
    const TITLE: &str = "Conversations";

    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn title(state: &crate::tui::state::AppState) -> String {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        if state.tree_mode == TreeMode::Todo {
            return Self::todo_title(state);
        }
        // The tree is where a conversation starts, so it is where the repository says
        // whether one can: its title carries that instead of a status-bar segment.
        let name = if state.trusted {
            Self::TITLE.to_string()
        } else {
            format!("{} (untrusted)", Self::TITLE)
        };
        if state.tree_view.list.filtering() {
            format!("{name} — {}", state.tree_view.list.query.text().trim())
        } else {
            name
        }
    }

    /// The rows the panel shows, and what matched in them while a filter holds a word.
    pub(crate) fn rows(
        &mut self,
        state: &crate::tui::state::AppState,
    ) -> (Vec<layout::TreeRow>, std::sync::Arc<[filter::FilterMatch]>) {
        let tree = state.conversations.read();
        layout::rows(state, &tree, &mut self.filter_cache)
    }

    /// Asks the summary model again for an untitled node the cursor just landed on.
    fn retitle_selected(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: crate::conversation::NodeId,
    ) {
        use crate::signal::AppSignal;
        let Some(backend) = state
            .agent
            .summary_model
            .as_ref()
            .and_then(|summary| state.agent.backend(summary))
        else {
            return;
        };
        let (node_dir, session, meta) = {
            let tree = state.conversations.read();
            let Some(node) = tree.node(&id) else { return };
            let Some(node_dir) = tree.node_dir(&id) else {
                return;
            };
            let has_reply = || {
                crate::conversation::files::has_content(&crate::conversation::files::read_reply(
                    &node_dir,
                ))
            };
            if !needs_retitle(&id, node, has_reply, &state.tree_view.retitling) {
                return;
            }
            let session = tree
                .lineage(&id)
                .first()
                .unwrap_or(&id)
                .as_str()
                .to_string();
            (node_dir, session, node.meta.clone())
        };
        state.tree_view.retitling.insert(id.clone());
        let root = state.root.clone();
        tokio::spawn(async move {
            crate::agent::turn::title::retitle(
                &id,
                &node_dir,
                &session,
                &root,
                meta.commits,
                &backend,
                &main_tx,
            )
            .await;
            crate::signal::send(&main_tx, AppSignal::NodeRetitleEnded { node: id });
        });
    }

    pub(crate) fn render_title_row(
        &self,
        ops: &mut RenderOpIRVec,
        pane_box: &FlexBox,
        focused: bool,
        state: &mut crate::tui::state::AppState,
    ) -> usize {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        if state.tree_mode == TreeMode::Todo {
            return self.render_todo_title_row(ops, pane_box, focused, state);
        }
        if !state.tree_view.list.search_active {
            let title = Self::title(state);
            crate::tui::widgets::title_row::render_pane_title(
                ops,
                pane_box,
                &title,
                None,
                false,
                &state.theme,
                focused,
            );
            return 1;
        }
        let colors = crate::tui::widgets::title_row::BarColors::in_pane(focused, &state.theme);
        crate::tui::widgets::title_row::render_input_title(
            ops,
            pane_box,
            &mut state.tree_view.list.query,
            "/",
            focused,
            colors,
            1,
        )
    }

    /// Handles one event of the open panel, and asks again for the title of a node the
    /// event moved the selection onto.
    pub(crate) fn handle(
        &mut self,
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        input_event: InputEvent,
    ) {
        use crate::tui::modal::conversation_tree::state::RowTarget;
        use crate::tui::modal::conversation_tree::state::TreeMode;
        if state.tree_mode == TreeMode::Todo {
            self.handle_todo(state, input_event);
            return;
        }
        let before = state.tree_view.list.selected.clone();
        self.handle_input(state, main_tx.clone(), input_event);
        if state.tree_view.list.selected != before
            && let Some(RowTarget::Node(id)) = state.tree_view.list.selected.clone()
        {
            Self::retitle_selected(state, main_tx, id);
        }
    }
}

/// Whether an untitled finished node has something to describe and no retitle is running.
/// `has_reply` is asked last, and only when neither the status nor the commits have
/// already answered: asking costs a read of the node's reply.
fn needs_retitle(
    id: &crate::conversation::NodeId,
    node: &crate::conversation::Node,
    has_reply: impl FnOnce() -> bool,
    retitling: &HashSet<crate::conversation::NodeId>,
) -> bool {
    use crate::conversation::NodeStatus;
    node.title.is_none()
        && node.meta.status != Some(NodeStatus::Running)
        && !retitling.contains(id)
        && (node.meta.status == Some(NodeStatus::Done)
            || !node.meta.commits.is_empty()
            || has_reply())
}

/// Drops the state of vanished nodes; each restored Discussion loads or closes.
pub(crate) fn conversations_loaded(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
) {
    use crate::tui::pane_manager::Window;
    let tree = std::sync::Arc::clone(&state.conversations);
    let tree = tree.read();
    state
        .tree_view
        .expanded
        .retain(|id| tree.node(id).is_some());
    state
        .discussion_highlights
        .retain(|id, _| tree.node(id).is_some());
    let restored: Vec<(usize, bool)> = state
        .discussions
        .iter()
        .filter_map(|(id, discussion)| {
            let node = discussion.node.as_ref()?;
            Some((*id, tree.node(node).is_some()))
        })
        .collect();
    for (id, exists) in restored {
        if exists {
            crate::tui::panes::discussion::window::load_content(state, main_tx.clone(), id);
        } else {
            crate::tui::focus::close_window(state, Window::Discussion(id));
        }
    }
}

fn search_active(state: &crate::tui::state::AppState) -> bool {
    use crate::tui::modal::conversation_tree::state::TreeMode;
    match state.tree_mode {
        TreeMode::Conversations => state.tree_view.list.search_active,
        TreeMode::Todo => state.todo_view.list.search_active,
    }
}

fn query_mut(
    state: &mut crate::tui::state::AppState,
) -> &mut crate::tui::widgets::input_line::InputLine {
    use crate::tui::modal::conversation_tree::state::TreeMode;
    match state.tree_mode {
        TreeMode::Conversations => &mut state.tree_view.list.query,
        TreeMode::Todo => &mut state.todo_view.list.query,
    }
}

fn scroll_mut(
    state: &mut crate::tui::state::AppState,
) -> &mut crate::tui::widgets::scrollbar::Scroll {
    use crate::tui::modal::conversation_tree::state::TreeMode;
    match state.tree_mode {
        TreeMode::Conversations => &mut state.tree_view.list.scroll,
        TreeMode::Todo => &mut state.todo_view.list.scroll,
    }
}

/// Whether Esc has something of its own to end before it may close the panel: the `/`
/// input, the filter it left applied, or a change under way.
fn holds_esc(state: &crate::tui::state::AppState) -> bool {
    use crate::tui::modal::conversation_tree::state::TreeMode;
    match state.tree_mode {
        TreeMode::Conversations => {
            state.tree_view.list.search_active || state.tree_view.list.filtering()
        }
        TreeMode::Todo => {
            state.todo_view.list.search_active
                || state.todo_view.list.filtering()
                || state.todo_view.pending.is_some()
        }
    }
}

/// Tab and Shift+Tab flip between the two lists, unless the mode in front is in the
/// middle of something typed or chosen, which a stray Tab must not abandon.
fn switch_mode(state: &mut crate::tui::state::AppState) {
    let busy = search_active(state) || state.todo_view.pending.is_some();
    if busy {
        return;
    }
    let mode = state.tree_mode.other();
    show(state, mode);
}

/// Puts `mode` in front. Each list keeps its own filter, cursor and scroll.
fn show(
    state: &mut crate::tui::state::AppState,
    mode: crate::tui::modal::conversation_tree::state::TreeMode,
) {
    state.tree_mode = mode;
    state.notice = None;
    state.tree_view.armed_delete = None;
    state.todo_view.armed_delete = None;
}

/// Where the panel stands: the whole column it covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Panel {
    pub area: crate::tui::modal::ModalBox,
}

impl Panel {
    /// The panel for a frame, standing in one column of the surface's grid. It takes the
    /// first column holding no pane, so blank screen goes before work; with every column
    /// occupied it covers the one just right of those `origin` covers, or the one just left
    /// of them when they reach the last, or the last itself when they are the whole grid. With
    /// `origin` in none it covers the first. With a one-column grid, or no panes at all, it
    /// covers all of `surface`.
    pub(crate) fn place(
        visible: &[crate::tui::pane_manager::PaneSlot],
        origin: Option<crate::tui::pane_manager::Window>,
        surface: VPSize,
    ) -> Self {
        let covers = |slot: &crate::tui::pane_manager::PaneSlot, start: usize| {
            let bounds = slot.box_.style_adjusted_bounds;
            let left = bounds.origin_pos.col_index.as_usize();
            (left..left + bounds.bounds_size.col_width.as_usize()).contains(&start)
        };
        let rows = surface.row_height.as_usize();
        let in_column = |start: usize, width: usize| Self {
            area: crate::tui::modal::ModalBox {
                origin: vp_col(start as u16) + vp_row(0),
                width,
                rows,
            },
        };
        let grid = crate::tui::pane_manager::column_grid(surface.col_width.as_u16());
        if grid.len() == 1 || visible.is_empty() {
            return in_column(0, surface.col_width.as_usize());
        }
        let holds_pane = |start: usize| visible.iter().any(|slot| covers(slot, start));
        if let Some(&(start, width)) = grid.iter().find(|(start, _)| !holds_pane(*start)) {
            return in_column(start, width);
        }
        // Every column holds a pane, so one is covered. A window in no visible column, or
        // none in focus, leaves the first.
        let of_origin = visible
            .iter()
            .find(|slot| Some(slot.window) == origin)
            .and_then(|slot| {
                let first = grid.iter().position(|(start, _)| covers(slot, *start))?;
                let last = grid.iter().rposition(|(start, _)| covers(slot, *start))?;
                Some((first, last))
            });
        let index = match of_origin {
            None => 0,
            Some((_, last)) if last + 1 < grid.len() => last + 1,
            Some((first, last)) => first.checked_sub(1).unwrap_or(last),
        };
        let (start, width) = grid[index];
        in_column(start, width)
    }

    /// Where the tree paints: the panel inside its blank padding.
    fn content(&self) -> (VPPos, usize, usize) {
        let area = self.area;
        (
            area.origin + vp_col(crate::tui::modal::PAD_X) + vp_row(crate::tui::modal::PAD_Y),
            area.width
                .saturating_sub(2 * crate::tui::modal::PAD_X as usize),
            area.rows
                .saturating_sub(2 * crate::tui::modal::PAD_Y as usize),
        )
    }
}

/// Opens the panel on `mode` unarmed: Esc closes it without the tree's keys, so a `d` armed
/// before a close must not survive into the next opening.
pub(crate) fn open(
    state: &mut crate::tui::state::AppState,
    mode: crate::tui::modal::conversation_tree::state::TreeMode,
) {
    use crate::tui::modal::Modal;
    use crate::tui::modal::conversation_tree::state::TreeMode;
    state.tree_view.armed_delete = None;
    state.todo_view.armed_delete = None;
    state.notice = None;
    state.tree_mode = mode;
    match mode {
        TreeMode::Conversations => reveal_focused_conversation(state),
        TreeMode::Todo => reveal_focused_todo(state),
    }
    Modal::open(state, Modal::ConversationTree);
}

/// A held filter lists matches flat and might not contain the node, so it is dropped here.
fn reveal_focused_conversation(state: &mut crate::tui::state::AppState) {
    use crate::tui::modal::conversation_tree::state::RowTarget;
    use crate::tui::pane_manager::Window;
    let Some(Window::Discussion(window)) = state.pane_manager.focused_window() else {
        return;
    };
    let Some(id) = state
        .discussions
        .get(&window)
        .and_then(|discussion| discussion.node.clone())
    else {
        return;
    };
    if state.tree_view.list.filtering() {
        state.tree_view.list.query.set_text("");
    }
    ConversationTreeComponent::reveal(state, RowTarget::Node(id));
    state.tree_view.list.center_selection = true;
    state.mark_session_dirty();
}

/// A held filter is dropped here for the same reason as in [`reveal_focused_conversation`].
/// A draft window has no item yet, so it leaves the list as it was.
fn reveal_focused_todo(state: &mut crate::tui::state::AppState) {
    use crate::tui::pane_manager::Window;
    let Some(Window::Todo(window)) = state.pane_manager.focused_window() else {
        return;
    };
    let Some(todo) = state
        .todo_windows
        .get(&window)
        .map(|shown| shown.todo.clone())
    else {
        return;
    };
    state.todo_view.list.query.set_text("");
    ConversationTreeComponent::reveal_todo(state, todo);
    state.todo_view.list.center_selection = true;
}

/// Closes the panel, ending the `/` filter as Enter does: the query stays applied, and the
/// next opening shows the tree rather than the half-typed line. The bar of the panel is in
/// [`crate::tui::modal::list::ModalComponents`], out of reach of the state, and it drops a
/// drag of its own accord on the press that follows a lost release.
pub(crate) fn close(state: &mut crate::tui::state::AppState) {
    use crate::tui::modal::Modal;
    state.tree_view.list.end_search();
    state.todo_view.list.end_search();
    state.todo_view.pending = None;
    Modal::close(state);
}

/// What `leader_chord` found: whether `key` is part of a leader chord at all, and which of the
/// panel's chords it is — `None` for the leader key alone, for a key bound to anything else,
/// and for a leader press with nothing after it yet.
///
/// The chords are those of [`crate::tui::keymap::Action::OpenConversations`] and
/// [`crate::tui::keymap::Action::OpenTodo`] and of their `Before` twins, so each key reaches its
/// own list; a twin is answered as itself, for `take_chord` to set the side. A leader press
/// arms the wait, and every key of the chord is the chord's: nothing behind the panel acts on
/// a chord aimed past it.
fn leader_chord(
    state: &mut crate::tui::state::AppState,
    key: &KeyPress,
) -> (bool, Option<crate::tui::keymap::Action>) {
    use crate::tui::keymap::Action;
    let keymap = &state.keymap;
    if !state.leader_active {
        if *key == keymap.leader_key {
            state.leader_active = true;
            return (true, None);
        }
        return (false, None);
    }
    // While armed, every key is the chord's — the leader key too: pressed twice it is the
    // chord the panes read as GrabTerminal, and re-arming it here would swallow the key
    // after the chord as well.
    state.leader_active = false;
    let action = match keymap.leader_action(key) {
        Some(
            action @ (Action::OpenConversations
            | Action::OpenConversationsBefore
            | Action::OpenTodo
            | Action::OpenTodoBefore),
        ) => Some(action),
        _ => None,
    };
    (true, action)
}

/// Takes one of the panel's two chords. The chord of the mode in front closes the panel; the
/// other one switches to its own list, leaving each list's filter, cursor and scroll where
/// they were, and does nothing while a mode is in the middle of something typed or chosen,
/// as Tab does. A `Before` twin does the same and makes the rows opened from the panel open
/// before the focused window, its plain twin after it.
fn take_chord(state: &mut crate::tui::state::AppState, action: crate::tui::keymap::Action) {
    use crate::tui::keymap::Action;
    use crate::tui::modal::conversation_tree::state::TreeMode;
    use crate::tui::pane_manager::Side;
    let mode = match action {
        Action::OpenTodo | Action::OpenTodoBefore => TreeMode::Todo,
        _ => TreeMode::Conversations,
    };
    if state.tree_mode == mode {
        close(state);
        return;
    }
    if search_active(state) || state.todo_view.pending.is_some() {
        return;
    }
    state.open_side = match action {
        Action::OpenConversationsBefore | Action::OpenTodoBefore => Side::Before,
        _ => Side::After,
    };
    show(state, mode);
}

/// Switches the list on Tab, closes the panel on Esc once no filter or change is left to end,
/// on the leader chord of the list in front, and on a press outside it. The bar takes the pointer
/// over its column, and every event of a drag wherever it lands; a move alone is dropped, and
/// every other event is the list's. The open search input takes the pointer first, so a
/// selection dragged out of the panel still ends. A press outside only closes: passing it on
/// would focus a pane while the panel is still up.
pub(crate) fn handle(
    state: &mut crate::tui::state::AppState,
    tree: &mut crate::tui::modal::conversation_tree::ConversationTreeComponent,
    input_event: InputEvent,
    main_tx: crate::signal::MainTx,
) {
    let outside = |state: &crate::tui::state::AppState, pos| {
        !state.modal_area.is_some_and(|area| area.contains(pos))
    };
    if let InputEvent::Keyboard(key) = &input_event
        && let (chord, action) = leader_chord(state, key)
        && chord
    {
        if let Some(action) = action {
            take_chord(state, action);
        }
        return;
    }
    // Anything but a chord ends the wait, as it does in the panes: the leader armed for one
    // key, and this event is not one of its keys.
    state.leader_active = false;
    match &input_event {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Tab | SpecialKey::BackTab),
        }) => switch_mode(state),
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Esc),
        }) if !holds_esc(state) => close(state),
        InputEvent::Mouse(mouse)
            if search_active(state) && query_mut(state).handle_mouse(mouse) => {}
        // A press on the bar disarms what the tree would have disarmed, as the tree takes every
        // press.
        InputEvent::Mouse(mouse) if tree.scrollbar.takes(mouse) => {
            if matches!(mouse.kind, MouseInputKind::MouseDown(_)) {
                state.notice = None;
                state.tree_view.armed_delete = None;
                state.todo_view.armed_delete = None;
            }
            let scroll = *scroll_mut(state);
            let wheel = crate::tui::pane_manager::WHEEL_STEP;
            if let Some(target) = tree.scrollbar.handle(mouse, scroll, wheel) {
                scroll_mut(state).scroll_to(target);
            }
        }
        InputEvent::Mouse(MouseInput {
            kind: MouseInputKind::MouseMove,
            ..
        }) => {}
        InputEvent::Mouse(MouseInput {
            kind: MouseInputKind::MouseDown(_),
            pos,
            ..
        }) if outside(state, *pos) => close(state),
        InputEvent::Mouse(mouse) if outside(state, mouse.pos) => {}
        _ => tree.handle(state, main_tx, input_event),
    }
}

/// Paints the panel: its column filled with `Ui::overlay`, then the title row, the tree and
/// its scrollbar inside the padding.
pub(crate) fn render(
    state: &mut crate::tui::state::AppState,
    tree: &mut crate::tui::modal::conversation_tree::ConversationTreeComponent,
    surface: VPSize,
) -> RenderOpIRVec {
    use crate::tui::modal::conversation_tree::state::TreeMode;
    let mut panel = Panel::place(state.pane_manager.visible(), state.modal_origin, surface);
    panel.area.origin = panel.area.origin + vp_row(state.pane_manager.surface_top());
    state.modal_area = Some(panel.area);
    let surface_color = state.theme.ui.overlay;
    let mut ops = panel.area.render_frame(surface_color);

    let (origin, width, content_rows) = panel.content();
    let title_box = FlexBox {
        style_adjusted_bounds: VPBoundingBox::new(
            origin,
            vp_width(width as u16) + vp_height(1.min(content_rows) as u16),
        ),
        ..FlexBox::default()
    };
    let title_rows = tree.render_title_row(&mut ops, &title_box, true, state);
    let body_rows = content_rows.saturating_sub(title_rows);
    if width >= 2 && body_rows > 0 {
        let body_origin = origin + vp_row(title_rows as u16);
        let body_size = vp_width(width as u16 - 1) + vp_height(body_rows as u16);
        let body = match state.tree_mode {
            TreeMode::Conversations => {
                tree.render_pane(state, body_origin, body_size, surface_color)
            }
            TreeMode::Todo => tree.render_todo_pane(state, body_origin, body_size, surface_color),
        };
        ops.list.extend(body.list);
        let scroll = *scroll_mut(state);
        tree.scrollbar
            .set_track(crate::tui::widgets::scrollbar::Track {
                origin_row: body_origin.row_index.as_usize(),
                origin_col: body_origin.col_index.as_usize(),
                cols: width,
                first_row: 0,
                rows: body_rows,
            });
        tree.scrollbar.render(&mut ops, scroll, &state.theme);
    } else {
        tree.scrollbar
            .set_track(crate::tui::widgets::scrollbar::Track::default());
    }

    ops
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pane_manager::Side;

    #[test]
    fn shift_up_and_down_scroll_the_tree_by_one_row_without_moving_the_selection() {
        use crate::tui::modal::conversation_tree::test_support::tree_with;
        let (_tmp, tree) = tree_with(&["a1", "a2"]);
        let mut state = crate::tui::state::AppState::for_test(camino::Utf8PathBuf::from("/tmp"));
        *state.conversations.write() = tree;
        state.tree_view.list.scroll.scroll_max = 100;
        state.tree_view.list.scroll.page_size = 10;
        let mut component = ConversationTreeComponent::new();
        let selected = state.tree_view.list.selected.clone();
        let shift = |key| {
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(key),
                mask: ModifierKeysMask::new().with_shift(),
            })
        };
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(8);
        let mut send = |state: &mut crate::tui::state::AppState, key| {
            component.handle(state, main_tx.clone(), shift(key));
        };

        send(&mut state, SpecialKey::Down);
        send(&mut state, SpecialKey::Down);
        send(&mut state, SpecialKey::Up);
        assert_eq!(state.tree_view.list.scroll.offset, 1);
        send(&mut state, SpecialKey::Up);
        send(&mut state, SpecialKey::Up);
        assert_eq!(state.tree_view.list.scroll.offset, 0);
        assert_eq!(state.tree_view.list.selected, selected);
    }

    #[test]
    fn the_title_says_the_repository_is_untrusted() {
        use crate::tui::state::AppState;
        let mut state = AppState::for_test(camino::Utf8PathBuf::from("/tmp"));
        assert_eq!(
            ConversationTreeComponent::title(&state),
            "Conversations (untrusted)"
        );
        state.trusted = true;
        assert_eq!(ConversationTreeComponent::title(&state), "Conversations");
        state.tree_view.list.query.set_text("queue");
        state.tree_view.list.search_active = true;
        assert_eq!(
            ConversationTreeComponent::title(&state),
            "Conversations — queue"
        );
    }

    #[test]
    fn only_finished_untitled_nodes_with_something_to_describe_are_retitled() {
        use crate::conversation::NodeId;
        use crate::conversation::NodeStatus;
        use crate::tui::modal::conversation_tree::test_support::tree_with;
        let (_tmp, tree) = tree_with(&["a1"]);
        let id = NodeId::new("a1");
        let mut node = tree.node(&id).unwrap().clone();
        let none = HashSet::new();
        node.meta.status = Some(NodeStatus::Failed);
        assert!(!needs_retitle(&id, &node, || false, &none));
        assert!(needs_retitle(&id, &node, || true, &none));
        node.meta.commits = vec!["abc".to_string()];
        assert!(needs_retitle(&id, &node, || false, &none));
        node.meta.commits.clear();
        node.meta.status = Some(NodeStatus::Done);
        assert!(needs_retitle(&id, &node, || false, &none));
        assert!(!needs_retitle(
            &id,
            &node,
            || false,
            &HashSet::from([id.clone()])
        ));
        node.meta.status = Some(NodeStatus::Running);
        assert!(!needs_retitle(&id, &node, || true, &none));
        node.meta.status = Some(NodeStatus::Done);
        node.title = Some("Titled".to_string());
        assert!(!needs_retitle(&id, &node, || true, &none));
    }

    /// The reply is only read when neither the status nor the commits already say the
    /// node has something to describe, and the common case is a finished turn.
    #[test]
    fn a_node_whose_status_already_answers_is_not_asked_for_its_reply() {
        use crate::conversation::NodeId;
        use crate::conversation::NodeStatus;
        use crate::tui::modal::conversation_tree::test_support::tree_with;
        let (_tmp, tree) = tree_with(&["a1"]);
        let id = NodeId::new("a1");
        let mut node = tree.node(&id).unwrap().clone();
        let none = HashSet::new();
        let asked = std::cell::Cell::new(0);
        let has_reply = || {
            asked.set(asked.get() + 1);
            true
        };

        node.meta.status = Some(NodeStatus::Done);
        assert!(needs_retitle(&id, &node, has_reply, &none));
        assert_eq!(asked.get(), 0, "a done turn needs no reply to decide");

        node.meta.status = Some(NodeStatus::Running);
        assert!(!needs_retitle(&id, &node, has_reply, &none));
        assert_eq!(asked.get(), 0, "a running turn is never retitled");

        node.meta.status = Some(NodeStatus::Failed);
        node.meta.commits = vec!["abc".to_string()];
        assert!(needs_retitle(&id, &node, has_reply, &none));
        assert_eq!(asked.get(), 0, "commits answer it on their own");

        node.meta.commits.clear();
        assert!(needs_retitle(&id, &node, has_reply, &none));
        assert_eq!(
            asked.get(),
            1,
            "a failed turn without commits is asked once"
        );

        node.title = Some("Titled".to_string());
        assert!(!needs_retitle(&id, &node, has_reply, &none));
        assert_eq!(asked.get(), 1, "a titled node is not asked either");

        // A node whose retitle is under way is refused before its reply is looked for:
        // unlike the title and the status, nothing else in the rule knows about it.
        node.title = None;
        node.meta.status = Some(NodeStatus::Failed);
        assert!(!needs_retitle(
            &id,
            &node,
            has_reply,
            &HashSet::from([id.clone()])
        ));
        assert_eq!(asked.get(), 1, "a node being retitled is not asked");
    }

    #[tokio::test]
    async fn a_loaded_tree_prunes_what_vanished_and_closes_its_discussions() {
        use crate::conversation::NodeId;
        use crate::tui::modal::conversation_tree::test_support::tree_with;
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::discussion::state::DiscussionState;
        use crate::tui::state::AppState;
        let (_tmp, tree) = tree_with(&["a1"]);
        let mut state = AppState::for_test(camino::Utf8PathBuf::from("/tmp"));
        *state.conversations.write() = tree;
        let (kept, gone) = (NodeId::new("a1"), NodeId::new("gone"));
        state.tree_view.expanded = HashSet::from([kept.clone(), gone.clone()]);
        for node in [&kept, &gone] {
            state
                .discussion_highlights
                .insert(node.clone(), Default::default());
        }
        for (id, node) in [(0, &kept), (1, &gone)] {
            state.discussions.insert(
                id,
                DiscussionState {
                    node: Some(node.clone()),
                    ..Default::default()
                },
            );
            state
                .pane_manager
                .push_window(Window::Discussion(id), Side::After);
        }
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(8);

        conversations_loaded(&mut state, main_tx);

        assert_eq!(state.tree_view.expanded, HashSet::from([kept.clone()]));
        assert_eq!(
            state.discussion_highlights.keys().collect::<Vec<_>>(),
            vec![&kept]
        );
        assert!(state.discussions.contains_key(&0));
        assert!(!state.discussions.contains_key(&1));
        assert!(
            !state
                .pane_manager
                .window_stack
                .contains(&Window::Discussion(1))
        );
        assert!(
            state
                .pane_manager
                .window_stack
                .contains(&Window::Discussion(0))
        );
    }

    #[tokio::test]
    async fn opening_a_node_puts_its_pane_after_the_column_that_was_focused() {
        use crate::tui::modal::Modal;
        use crate::tui::modal::conversation_tree::test_support::tree_with;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let (_tmp, tree) = tree_with(&["a1"]);
        let mut state = AppState::for_test(camino::Utf8PathBuf::from("/tmp"));
        *state.conversations.write() = tree;
        for report in 1..=3 {
            crate::tui::focus::focus_window(&mut state, Window::Report(report));
        }
        state.pane_manager.set_focus(Window::Report(2));
        Modal::open(&mut state, Modal::ConversationTree);
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(8);
        let mut component = ConversationTreeComponent::new();

        component.handle(
            &mut state,
            main_tx,
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }),
        );

        assert_eq!(
            state.pane_manager.window_stack,
            vec![
                Window::Report(1),
                Window::Report(2),
                Window::Discussion(0),
                Window::Report(3)
            ]
        );
        assert_eq!(
            state.pane_manager.focused_window(),
            Some(Window::Discussion(0))
        );
    }

    #[test]
    fn thread_end_is_the_last_reply_before_a_leaf_or_a_fork() {
        use crate::conversation::NodeId;
        use crate::tui::modal::conversation_tree::test_support::tree_with;
        let (_tmp, tree) = tree_with(&["a1/a2/a3", "b1/b2/b3/c4", "b1/b2/b3/d4", "e1"]);
        let end = |head: &str| tree.thread_end(&NodeId::new(head));
        assert_eq!(end("a1"), Some(NodeId::new("a3")));
        assert_eq!(end("b1"), Some(NodeId::new("b2")));
        assert_eq!(end("b3"), None);
        assert_eq!(end("e1"), None);
    }

    #[test]
    fn folds_on_the_way_are_the_forks_and_thread_heads() {
        use crate::conversation::NodeId;
        use crate::tui::modal::conversation_tree::test_support::tree_with;
        let (_tmp, tree) = tree_with(&["a1/a2/a3/b4/b5", "a1/a2/a3/c4"]);
        let folds = tree.folds_on_the_way(&NodeId::new("b5"));
        let names: Vec<&str> = folds.iter().map(NodeId::as_str).collect();
        assert_eq!(names, ["a1", "a3", "b4"]);
    }
}

#[cfg(test)]
mod panel_tests {
    use super::*;
    use crate::tui::modal::Modal;
    use crate::tui::pane_manager::Side;
    use crate::tui::pane_manager::Window;
    use crate::tui::state::AppState;

    fn state_with_columns(windows: &[Window], cols: u16) -> AppState {
        let mut state = AppState::blank_for_test();
        for window in windows.iter().rev() {
            state.pane_manager.push_window(*window, Side::After);
        }
        state.pane_manager.relayout(vp_width(cols) + vp_height(20));
        state
    }

    fn place(state: &AppState, origin: Window, cols: u16) -> Panel {
        Panel::place(
            state.pane_manager.visible(),
            Some(origin),
            vp_width(cols) + vp_height(20),
        )
    }

    #[test]
    fn the_panel_covers_the_column_just_right_of_the_one_in_focus() {
        let windows = [Window::Report(1), Window::Report(2), Window::Report(3)];
        let state = state_with_columns(&windows, 300);
        let first = place(&state, Window::Report(1), 300);
        assert_eq!(first.area.origin.col_index.as_usize(), 100);
        assert_eq!(first.area.width, 100);
        assert_eq!(first.area.rows, 20);
        let middle = place(&state, Window::Report(2), 300);
        assert_eq!(middle.area.origin.col_index.as_usize(), 200);
        assert_eq!(middle.area.width, 100);
    }

    #[test]
    fn the_panel_covers_the_column_just_left_of_the_last_one() {
        let windows = [Window::Report(1), Window::Report(2), Window::Report(3)];
        let state = state_with_columns(&windows, 300);
        let panel = place(&state, Window::Report(3), 300);
        assert_eq!(panel.area.origin.col_index.as_usize(), 100);
        assert_eq!(panel.area.width, 100);
        // With no window focused there is no column to stand beside: the first, not the
        // whole surface, which is for a layout of one column. A window the view does not
        // show, or one closed since, is the same case.
        for origin in [None, Some(Window::Report(9))] {
            let none = Panel::place(
                state.pane_manager.visible(),
                origin,
                vp_width(300) + vp_height(20),
            );
            assert_eq!(none.area.origin.col_index.as_usize(), 0, "{origin:?}");
            assert_eq!(none.area.width, 100, "{origin:?}");
        }
    }

    #[test]
    fn one_window_on_a_two_column_surface_leaves_the_panel_in_the_free_column() {
        let state = state_with_columns(&[Window::Report(1)], 200);
        let panel = Panel::place(
            state.pane_manager.visible(),
            Some(Window::Report(1)),
            vp_width(200) + vp_height(20),
        );
        assert_eq!(panel.area.origin.col_index.as_usize(), 100);
        assert_eq!(panel.area.width, 100);
    }

    #[test]
    fn the_panel_takes_the_unallocated_column_before_it_covers_a_pane() {
        let windows = [Window::Report(1), Window::Report(2)];
        let state = state_with_columns(&windows, 300);
        for origin in [Some(Window::Report(1)), Some(Window::Report(2)), None] {
            let panel = Panel::place(
                state.pane_manager.visible(),
                origin,
                vp_width(300) + vp_height(20),
            );
            assert_eq!(panel.area.origin.col_index.as_usize(), 200, "{origin:?}");
            assert_eq!(panel.area.width, 100, "{origin:?}");
        }
    }

    fn widen(state: &mut AppState, window: Window, cols: u16) {
        let states = &mut state.pane_manager.window_states;
        states.entry(window).or_default().wide = true;
        state.pane_manager.relayout(vp_width(cols) + vp_height(20));
    }

    #[test]
    fn a_wide_pane_is_left_alone_while_a_column_is_free() {
        let mut state = state_with_columns(&[Window::Report(1)], 300);
        widen(&mut state, Window::Report(1), 300);
        let panel = place(&state, Window::Report(1), 300);
        assert_eq!(panel.area.origin.col_index.as_usize(), 200);
        assert_eq!(panel.area.width, 100);
    }

    #[test]
    fn the_panel_stands_beside_a_wide_pane_or_over_its_last_column() {
        let windows = [Window::Report(1), Window::Report(2)];
        for (wide, left) in [(1, 200), (2, 0)] {
            let mut state = state_with_columns(&windows, 300);
            widen(&mut state, Window::Report(wide), 300);
            let panel = place(&state, Window::Report(wide), 300);
            assert_eq!(panel.area.origin.col_index.as_usize(), left, "{wide}");
            assert_eq!(panel.area.width, 100, "{wide}");
        }
        let mut state = state_with_columns(&[Window::Report(1)], 200);
        widen(&mut state, Window::Report(1), 200);
        let panel = place(&state, Window::Report(1), 200);
        assert_eq!(panel.area.origin.col_index.as_usize(), 100);
        assert_eq!(panel.area.width, 100);
    }

    #[test]
    fn a_single_column_is_covered_whole() {
        let state = state_with_columns(&[Window::Report(1)], 120);
        let panel = Panel::place(
            state.pane_manager.visible(),
            Some(Window::Report(1)),
            vp_width(120) + vp_height(20),
        );
        assert_eq!(panel.area.width, 120);
        assert_eq!(panel.area.origin.col_index.as_usize(), 0);
    }

    #[test]
    fn the_tree_paints_inside_the_blank_padding() {
        let state = state_with_columns(&[Window::Report(1)], 120);
        let panel = Panel::place(
            state.pane_manager.visible(),
            Some(Window::Report(1)),
            vp_width(120) + vp_height(20),
        );
        let (origin, width, rows) = panel.content();
        assert_eq!(origin.col_index.as_usize(), 4);
        assert_eq!(origin.row_index.as_usize(), 2);
        assert_eq!((width, rows), (112, 16));
    }

    fn key(key: SpecialKey) -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(key),
        })
    }

    fn open_panel() -> (
        AppState,
        crate::tui::modal::conversation_tree::ConversationTreeComponent,
    ) {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let mut state = AppState::blank_for_test();
        crate::tui::focus::focus_window(&mut state, Window::Report(1));
        open(&mut state, TreeMode::Conversations);
        (
            state,
            crate::tui::modal::conversation_tree::ConversationTreeComponent::new(),
        )
    }

    fn send(
        state: &mut AppState,
        tree: &mut crate::tui::modal::conversation_tree::ConversationTreeComponent,
        event: InputEvent,
    ) {
        let (main_tx, _main_rx) = tokio::sync::mpsc::channel(8);
        handle(state, tree, event, main_tx);
    }

    #[test]
    fn esc_closes_the_panel_and_gives_focus_back() {
        let (mut state, mut tree) = open_panel();
        assert_eq!(state.modal, Some(Modal::ConversationTree));
        crate::tui::focus::focus_window(&mut state, Window::Report(2));
        state.modal_origin = Some(Window::Report(1));
        send(&mut state, &mut tree, key(SpecialKey::Esc));
        assert_eq!(state.modal, None);
        assert_eq!(state.pane_manager.focused_window(), Some(Window::Report(1)));
    }

    fn focused_on(names: &[&str], node: &str) -> (AppState, tempfile::TempDir) {
        use crate::tui::panes::discussion::state::DiscussionState;
        let (tmp, conversations) =
            crate::tui::modal::conversation_tree::test_support::tree_with(names);
        let mut state = AppState::blank_for_test();
        *state.conversations.write() = conversations;
        state.discussions.insert(
            0,
            DiscussionState {
                node: Some(crate::conversation::NodeId::new(node)),
                ..Default::default()
            },
        );
        state
            .pane_manager
            .push_window(Window::Discussion(0), Side::After);
        crate::tui::focus::focus_window(&mut state, Window::Discussion(0));
        (state, tmp)
    }

    #[test]
    fn opening_from_a_conversation_selects_its_node_and_drops_a_held_filter() {
        use crate::tui::modal::conversation_tree::state::{RowTarget, TreeMode};
        let (mut state, _tmp) = focused_on(&["a1/b1", "a1/b2/c1", "z1"], "c1");
        state.tree_view.list.query.set_text("z1");
        state.session_dirty = false;
        open(&mut state, TreeMode::Conversations);
        let id = crate::conversation::NodeId::new("c1");
        assert_eq!(state.tree_view.list.selected, Some(RowTarget::Node(id)));
        assert!(!state.tree_view.list.filtering());
        assert!(state.tree_view.list.center_selection);
        assert!(
            state.session_dirty,
            "the session saves the filter and the folds"
        );
        assert!(
            state
                .tree_view
                .expanded
                .contains(&crate::conversation::NodeId::new("a1"))
        );
    }

    #[test]
    fn opening_from_another_window_leaves_the_selection_alone() {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, _tree) = open_panel();
        assert!(!state.tree_view.list.center_selection);
        assert_eq!(state.tree_view.list.selected, None);
        state.tree_view.list.query.set_text("queue");
        open(&mut state, TreeMode::Conversations);
        assert!(state.tree_view.list.filtering());
        assert_eq!(state.tree_view.list.selected, None);
        assert!(!state.tree_view.list.center_selection);
    }

    #[test]
    fn opening_from_a_conversation_centres_its_row() {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let names: Vec<String> = (0..40).map(|i| format!("n{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (mut state, _tmp) = focused_on(&names, "n20");
        let mut tree = crate::tui::modal::conversation_tree::ConversationTreeComponent::new();
        open(&mut state, TreeMode::Conversations);
        render(&mut state, &mut tree, vp_width(20) + vp_height(10));
        assert!(!state.tree_view.list.center_selection);
        let page = state.tree_view.list.scroll.page_size;
        let offset = state.tree_view.list.scroll.offset;
        assert!(offset > 0);
        let row = state
            .tree_view
            .list
            .selected
            .as_ref()
            .and_then(|target| target.node())
            .map(|id| {
                id.as_str()
                    .trim_start_matches('n')
                    .parse::<usize>()
                    .unwrap()
            })
            .unwrap();
        assert!(row >= offset && row < offset + page);
        assert!((row - offset).abs_diff(page / 2) <= 2);
    }

    #[test]
    fn esc_clears_a_filter_before_it_closes_the_panel() {
        let (mut state, mut tree) = open_panel();
        state.tree_view.list.query.set_text("queue");
        send(&mut state, &mut tree, key(SpecialKey::Esc));
        assert_eq!(state.modal, Some(Modal::ConversationTree));
        assert!(!state.tree_view.list.filtering());
        send(&mut state, &mut tree, key(SpecialKey::Esc));
        assert_eq!(state.modal, None);
    }

    #[test]
    fn closing_the_panel_ends_an_open_search_input_and_keeps_its_query() {
        let (mut state, mut tree, _tmp) = rendered_panel(&["a1", "b1"]);
        send(&mut state, &mut tree, key(SpecialKey::Down));
        send(
            &mut state,
            &mut tree,
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('/'),
            }),
        );
        state.tree_view.list.query.set_text("a");
        assert!(
            state.tree_view.list.before_search.is_some(),
            "`/` remembered a row"
        );

        close(&mut state);

        assert_eq!(state.modal, None);
        assert!(!state.tree_view.list.search_active);
        assert!(state.tree_view.list.filtering(), "the query stays applied");
        assert!(
            state.tree_view.list.before_search.is_none(),
            "the row `before_search` held is left behind as well"
        );
    }

    #[test]
    fn a_paste_in_the_search_filters_the_conversations() {
        use crate::tui::modal::conversation_tree::state::RowTarget;
        let (mut state, mut tree) = open_panel();
        let (_tmp, conversations) =
            crate::tui::modal::conversation_tree::test_support::described_tree(&[
                ("a1", "alpha", ""),
                ("b1", "beta", ""),
            ]);
        *state.conversations.write() = conversations;
        send(
            &mut state,
            &mut tree,
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('/'),
            }),
        );
        send(
            &mut state,
            &mut tree,
            InputEvent::BracketedPaste("beta".to_string()),
        );
        assert_eq!(state.tree_view.list.query.text(), "beta");
        let id = crate::conversation::NodeId::new("b1");
        assert_eq!(state.tree_view.list.selected, Some(RowTarget::Node(id)));
    }

    /// The leader is swallowed by the panel: without a chord of its own, the `c` after it
    /// reached the tree's own `c` and opened a node's commits.
    #[test]
    fn the_leader_chord_that_opened_the_panel_closes_it() {
        use crate::tui::keymap::Action;
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, mut tree) = open_panel();
        let leader = state.keymap.leader_key;
        let c = match state.keymap.leader_key_for(Action::OpenConversations) {
            Some(key) => key,
            None => panic!("the leader binds opening the panel"),
        };
        send(&mut state, &mut tree, InputEvent::Keyboard(leader));
        assert_eq!(state.modal, Some(Modal::ConversationTree));
        send(&mut state, &mut tree, InputEvent::Keyboard(c));
        assert_eq!(state.modal, None);
        assert_eq!(state.tree_mode, TreeMode::Conversations);
        assert!(state.git_logs.is_empty(), "no node's commits were opened");
        assert!(!state.leader_active);
    }

    /// Each chord toggles its own list: the one in front closes the panel, the other one
    /// brings its list forward without losing what each list holds.
    #[test]
    fn each_chord_closes_its_own_list_and_switches_to_the_other() {
        use crate::tui::keymap::Action;
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, mut tree) = open_panel();
        state.tree_view.list.query.set_text("queue");
        state.tree_view.list.scroll.offset = 4;
        state.todo_view.list.query.set_text("item");
        state.todo_view.list.scroll.offset = 7;
        let leader = state.keymap.leader_key;
        let chord = |state: &AppState, action: Action| {
            let key = state
                .keymap
                .leader_key_for(action)
                .unwrap_or_else(|| panic!("the leader binds {action:?}"));
            [InputEvent::Keyboard(leader), InputEvent::Keyboard(key)]
        };

        for event in chord(&state, Action::OpenTodo) {
            send(&mut state, &mut tree, event);
        }
        assert_eq!(state.tree_mode, TreeMode::Todo);
        assert_eq!(state.modal, Some(Modal::ConversationTree));

        for event in chord(&state, Action::OpenConversations) {
            send(&mut state, &mut tree, event);
        }
        assert_eq!(state.tree_mode, TreeMode::Conversations);
        assert_eq!(state.modal, Some(Modal::ConversationTree));
        assert_eq!(state.tree_view.list.query.text(), "queue");
        assert_eq!(state.tree_view.list.scroll.offset, 4, "its scroll is kept");
        assert_eq!(state.todo_view.list.query.text(), "item");
        assert_eq!(
            state.todo_view.list.scroll.offset, 7,
            "so is the other list's"
        );

        for event in chord(&state, Action::OpenConversations) {
            send(&mut state, &mut tree, event);
        }
        assert_eq!(state.modal, None);
    }

    /// A chord does not abandon a filter being typed, as Tab does not.
    #[test]
    fn a_chord_does_not_switch_while_the_search_input_is_open() {
        use crate::tui::keymap::Action;
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, mut tree) = open_panel();
        state.tree_view.list.search_active = true;
        let leader = state.keymap.leader_key;
        let t = state
            .keymap
            .leader_key_for(Action::OpenTodo)
            .expect("the leader binds the todo list");
        send(&mut state, &mut tree, InputEvent::Keyboard(leader));
        send(&mut state, &mut tree, InputEvent::Keyboard(t));
        assert_eq!(state.tree_mode, TreeMode::Conversations);
        assert!(
            state.tree_view.list.search_active,
            "the filter is still open"
        );
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    /// A `Before` chord that switches nothing must not move the rows the open panel opens.
    #[test]
    fn a_before_chord_that_does_not_switch_leaves_the_side_alone() {
        use crate::tui::keymap::Action;
        let (mut state, mut tree) = open_panel();
        state.tree_view.list.search_active = true;
        let leader = state.keymap.leader_key;
        let t = state
            .keymap
            .leader_key_for(Action::OpenTodoBefore)
            .expect("the leader binds the todo list before");
        send(&mut state, &mut tree, InputEvent::Keyboard(leader));
        send(&mut state, &mut tree, InputEvent::Keyboard(t));
        assert_eq!(state.open_side, Side::After);
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    /// Nor does it abandon a status or priority half chosen in the todo list. The chord of
    /// the list in front still closes, as Esc does once the picker is done with.
    #[test]
    fn a_chord_does_not_switch_while_a_todo_picker_is_open() {
        use crate::tui::keymap::Action;
        use crate::tui::modal::conversation_tree::state::TodoPending;
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, mut tree) = open_panel();
        state.tree_mode = TreeMode::Todo;
        state.todo_view.pending = Some(TodoPending::Status(1));
        let leader = state.keymap.leader_key;
        let chat = state
            .keymap
            .leader_key_for(Action::OpenConversations)
            .expect("the leader binds the chat");
        send(&mut state, &mut tree, InputEvent::Keyboard(leader));
        send(&mut state, &mut tree, InputEvent::Keyboard(chat));
        assert_eq!(state.tree_mode, TreeMode::Todo, "the picker keeps the list");
        assert!(state.todo_view.pending.is_some(), "and goes on");
        assert_eq!(state.modal, Some(Modal::ConversationTree));

        let todo = state
            .keymap
            .leader_key_for(Action::OpenTodo)
            .expect("the leader binds the todo list");
        send(&mut state, &mut tree, InputEvent::Keyboard(leader));
        send(&mut state, &mut tree, InputEvent::Keyboard(todo));
        assert_eq!(
            state.modal, None,
            "the chord of the list in front still closes"
        );
    }

    /// Every other key of a leader chord is the chord's: the tree does not act on it.
    #[test]
    fn a_leader_chord_with_another_action_is_swallowed() {
        let (mut state, mut tree) = open_panel();
        let leader = state.keymap.leader_key;
        let d = InputEvent::Keyboard(KeyPress::Plain {
            key: Key::Character('d'),
        });
        send(&mut state, &mut tree, InputEvent::Keyboard(leader));
        send(&mut state, &mut tree, d);
        assert_eq!(state.modal, Some(Modal::ConversationTree));
        assert!(state.tree_view.armed_delete.is_none(), "no delete armed");
        assert!(!state.leader_active);
    }

    /// The leader pressed twice is one chord, as it is in the panes, where the second press
    /// is `GrabTerminal`. It must not re-arm the wait and eat the key after the chord.
    #[test]
    fn the_leader_pressed_twice_ends_the_chord_and_the_next_key_is_the_trees() {
        let (mut state, mut tree) = open_panel();
        let leader = state.keymap.leader_key;
        send(&mut state, &mut tree, InputEvent::Keyboard(leader));
        send(&mut state, &mut tree, InputEvent::Keyboard(leader));
        assert!(!state.leader_active, "the second press resolved the chord");

        send(
            &mut state,
            &mut tree,
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('/'),
            }),
        );
        assert!(
            state.tree_view.list.search_active,
            "the key after the chord reached the tree"
        );
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    #[test]
    fn a_closed_panel_reopens_with_no_delete_armed() {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, mut tree) = open_panel();
        state.tree_view.armed_delete = Some(crate::conversation::NodeId::new("a1"));
        send(&mut state, &mut tree, key(SpecialKey::Esc));
        assert_eq!(state.modal, None);
        open(&mut state, TreeMode::Conversations);
        assert!(state.tree_view.armed_delete.is_none());
    }

    #[test]
    fn esc_in_the_open_search_input_leaves_the_panel_open() {
        let (mut state, mut tree) = open_panel();
        state.tree_view.list.search_active = true;
        send(&mut state, &mut tree, key(SpecialKey::Esc));
        assert_eq!(state.modal, Some(Modal::ConversationTree));
        assert!(!state.tree_view.list.search_active);
    }

    #[test]
    fn a_pointer_outside_the_panel_is_ignored() {
        let (mut state, mut tree) = open_panel();
        state.modal_area = Some(crate::tui::modal::ModalBox {
            origin: vp_col(10) + vp_row(0),
            width: 10,
            rows: 5,
        });
        let wheel = InputEvent::Mouse(MouseInput {
            pos: vp_col(0) + vp_row(1),
            kind: MouseInputKind::ScrollDown,
            maybe_modifier_keys: None,
        });
        state.tree_view.list.scroll.scroll_max = 100;
        state.tree_view.list.scroll.page_size = 5;
        send(&mut state, &mut tree, wheel);
        assert_eq!(state.tree_view.list.scroll.offset, 0);
        let inside = InputEvent::Mouse(MouseInput {
            pos: vp_col(12) + vp_row(1),
            kind: MouseInputKind::ScrollDown,
            maybe_modifier_keys: None,
        });
        send(&mut state, &mut tree, inside);
        assert_eq!(
            state.tree_view.list.scroll.offset,
            crate::tui::pane_manager::WHEEL_STEP
        );
    }

    fn press(col: u16, row: u16) -> InputEvent {
        InputEvent::Mouse(MouseInput {
            pos: vp_col(col) + vp_row(row),
            kind: MouseInputKind::MouseDown(Button::Left),
            maybe_modifier_keys: None,
        })
    }

    fn mouse_at(col: u16, row: u16) -> MouseInput {
        MouseInput {
            pos: vp_col(col) + vp_row(row),
            kind: MouseInputKind::MouseDrag(Button::Left),
            maybe_modifier_keys: None,
        }
    }

    #[test]
    fn a_press_outside_the_panel_closes_it_without_reaching_the_tree() {
        let (mut state, mut tree) = open_panel();
        state.modal_area = Some(crate::tui::modal::ModalBox {
            origin: vp_col(10) + vp_row(0),
            width: 10,
            rows: 5,
        });
        send(&mut state, &mut tree, press(12, 1));
        assert_eq!(state.modal, Some(Modal::ConversationTree));
        send(&mut state, &mut tree, press(0, 1));
        assert_eq!(state.modal, None);
        assert_eq!(state.pane_manager.focused_window(), Some(Window::Report(1)));
    }

    /// A panel of `names` over a 20x10 surface, rendered once so the tree knows where its
    /// rows are, with the first row selected.
    fn rendered_panel(
        names: &[&str],
    ) -> (
        AppState,
        crate::tui::modal::conversation_tree::ConversationTreeComponent,
        tempfile::TempDir,
    ) {
        use crate::tui::modal::conversation_tree::test_support::tree_with;
        let (tmp, conversations) = tree_with(names);
        let (mut state, mut tree) = open_panel();
        *state.conversations.write() = conversations;
        render(&mut state, &mut tree, vp_width(20) + vp_height(10));
        (state, tree, tmp)
    }

    /// What the selection is after pressing each of the first rows of `col`.
    fn selections_pressing_down(
        state: &mut AppState,
        tree: &mut crate::tui::modal::conversation_tree::ConversationTreeComponent,
        col: u16,
    ) -> Vec<Option<crate::tui::modal::conversation_tree::state::RowTarget>> {
        (3..=5)
            .map(|row| {
                send(state, tree, press(col, row));
                state.tree_view.list.selected.clone()
            })
            .collect()
    }

    #[test]
    fn a_click_on_the_scrollbar_column_selects_no_row() {
        let (mut state, mut tree, _tmp) = rendered_panel(&["a1", "b1", "c1"]);
        let first = state.tree_view.list.selected.clone();
        let on_bar = selections_pressing_down(&mut state, &mut tree, 15);
        assert!(on_bar.iter().all(|selected| *selected == first));
        let on_rows = selections_pressing_down(&mut state, &mut tree, 5);
        assert!(on_rows.iter().any(|selected| *selected != first));
    }

    #[test]
    fn the_padding_and_the_scrollbar_of_a_right_hand_panel_select_no_row() {
        let windows = [Window::Report(1), Window::Report(2), Window::Report(3)];
        let mut state = state_with_columns(&windows, 300);
        state.modal_origin = Some(Window::Report(2));
        let mut tree = crate::tui::modal::conversation_tree::ConversationTreeComponent::new();
        let (_tmp, conversations) =
            crate::tui::modal::conversation_tree::test_support::tree_with(&["a1", "b1", "c1"]);
        *state.conversations.write() = conversations;
        state.modal = Some(Modal::ConversationTree);
        render(&mut state, &mut tree, vp_width(300) + vp_height(10));
        let area = state.modal_area.expect("the panel was painted");
        assert_eq!(area.origin.col_index.as_usize(), 200);
        assert_eq!(area.width, 100);
        let left = area.origin.col_index.as_usize() as u16;
        let edge = left + area.width as u16 - 1;
        let first = state.tree_view.list.selected.clone();
        for col in [edge, edge - 1, edge - 2, edge - 3, edge - 4] {
            let pressed = selections_pressing_down(&mut state, &mut tree, col);
            assert!(
                pressed.iter().all(|selected| *selected == first),
                "col {col}"
            );
        }
        let on_rows = selections_pressing_down(&mut state, &mut tree, left + 5);
        assert!(on_rows.iter().any(|selected| *selected != first));
    }

    #[test]
    fn the_scrollbar_of_the_panel_is_clicked_and_dragged_over_the_tree_scroll() {
        let names: Vec<String> = (0..40).map(|i| format!("n{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (mut state, mut tree, _tmp) = rendered_panel(&names);
        let max = state.tree_view.list.scroll.scroll_max;
        assert!(max > state.tree_view.list.scroll.page_size);
        state.tree_view.list.scroll.scroll_to(max);
        assert!(state.tree_view.list.scroll.offset > 0);
        send(&mut state, &mut tree, press(15, 3));
        assert_eq!(
            state.tree_view.list.scroll.offset, 0,
            "a press on the top of the track jumps there"
        );
        send(&mut state, &mut tree, press(15, 7));
        assert_eq!(
            state.tree_view.list.scroll.offset,
            state.tree_view.list.scroll.max_offset()
        );
        let drag = InputEvent::Mouse(MouseInput {
            pos: vp_col(0) + vp_row(3),
            kind: MouseInputKind::MouseDrag(Button::Left),
            maybe_modifier_keys: None,
        });
        send(&mut state, &mut tree, drag);
        assert_eq!(
            state.tree_view.list.scroll.offset, 0,
            "a drag follows the pointer"
        );
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    #[test]
    fn a_press_on_the_bar_disarms_a_pending_delete() {
        let names: Vec<String> = (0..40).map(|i| format!("n{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (mut state, mut tree, _tmp) = rendered_panel(&names);
        state.tree_view.armed_delete = Some(crate::conversation::NodeId::new("n1"));
        send(&mut state, &mut tree, press(15, 7));
        assert!(state.tree_view.armed_delete.is_none());
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    #[test]
    fn a_drag_released_outside_the_panel_ends_on_the_bar() {
        let names: Vec<String> = (0..40).map(|i| format!("n{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (mut state, mut tree, _tmp) = rendered_panel(&names);
        send(&mut state, &mut tree, press(15, 7));
        let release = InputEvent::Mouse(MouseInput {
            pos: vp_col(30) + vp_row(5),
            kind: MouseInputKind::MouseUp(Button::Left),
            maybe_modifier_keys: None,
        });
        send(&mut state, &mut tree, release);
        let drag = InputEvent::Mouse(MouseInput {
            pos: vp_col(2) + vp_row(5),
            kind: MouseInputKind::MouseDrag(Button::Left),
            maybe_modifier_keys: None,
        });
        send(&mut state, &mut tree, drag);
        assert!(
            !tree.scrollbar.takes(&mouse_at(2, 5)),
            "the release ended the drag"
        );
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    /// A panel closed mid-drag never sees the release. The next press must select the row
    /// under it rather than go on dragging the bar it left behind.
    #[test]
    fn a_press_after_the_panel_closed_mid_drag_selects_a_row() {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let names: Vec<String> = (0..40).map(|i| format!("n{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (mut state, mut tree, _tmp) = rendered_panel(&names);
        send(&mut state, &mut tree, press(15, 7));
        assert_eq!(
            state.tree_view.list.scroll.offset,
            state.tree_view.list.scroll.max_offset()
        );
        send(&mut state, &mut tree, key(SpecialKey::Esc));
        assert_eq!(state.modal, None);

        open(&mut state, TreeMode::Conversations);
        render(&mut state, &mut tree, vp_width(20) + vp_height(10));
        let scrolled = state.tree_view.list.scroll.offset;
        let before = state.tree_view.list.selected.clone();
        send(&mut state, &mut tree, press(5, 3));
        assert_eq!(
            state.tree_view.list.scroll.offset, scrolled,
            "the bar is not dragged"
        );
        assert_ne!(
            state.tree_view.list.selected, before,
            "the press picked a row"
        );
    }

    #[test]
    fn a_click_on_the_title_row_goes_to_the_open_search_input() {
        let (mut state, mut tree, _tmp) = rendered_panel(&["a1"]);
        state.tree_view.list.search_active = true;
        state.tree_view.list.query.set_text("hello");
        render(&mut state, &mut tree, vp_width(20) + vp_height(10));
        assert!(!state.tree_view.list.query.selecting());
        send(&mut state, &mut tree, press(5, 2));
        assert!(
            state.tree_view.list.query.selecting(),
            "the input took the press"
        );
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    /// The input of the title row keeps its selection to itself: the panel hands it every
    /// mouse event while it is open, and the drag and the release are the input's, not a
    /// scrollbar's or a click on a row.
    #[test]
    fn a_drag_across_the_open_search_input_selects_its_text() {
        let (mut state, mut tree, _tmp) = rendered_panel(&["a1"]);
        state.tree_view.list.search_active = true;
        state.tree_view.list.query.set_text("hello world");
        render(&mut state, &mut tree, vp_width(24) + vp_height(10));
        let mouse = |col: u16, kind| {
            InputEvent::Mouse(MouseInput {
                pos: vp_col(col) + vp_row(2),
                kind,
                maybe_modifier_keys: None,
            })
        };
        let selected = state.tree_view.list.selected.clone();
        send(
            &mut state,
            &mut tree,
            mouse(5, MouseInputKind::MouseDown(Button::Left)),
        );
        send(
            &mut state,
            &mut tree,
            mouse(9, MouseInputKind::MouseDrag(Button::Left)),
        );
        send(
            &mut state,
            &mut tree,
            mouse(9, MouseInputKind::MouseUp(Button::Left)),
        );
        assert!(
            !state.tree_view.list.query.selecting(),
            "the release ends it"
        );
        assert!(
            crate::util::clipboard::last().is_some_and(|text| !text.is_empty()),
            "the selection was copied"
        );
        assert_eq!(state.tree_view.list.selected, selected);
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    #[test]
    fn the_panel_fills_its_column_with_its_surface_and_draws_no_glyph_at_its_edge() {
        let windows = [Window::Report(1), Window::Report(2)];
        let mut state = state_with_columns(&windows, 200);
        state.modal_origin = Some(Window::Report(1));
        let surface = vp_width(200) + vp_height(20);
        let mut tree = crate::tui::modal::conversation_tree::ConversationTreeComponent::new();
        let ops = render(&mut state, &mut tree, surface);
        let mut pipeline = render_pipeline!();
        pipeline.push(ZOrder::High, ops);
        let screen = crate::tui::widgets::test_support::Screen::compose(&pipeline, surface);
        let cell = |row: u16, col: usize| screen.0[row as usize][col];
        for (row, col) in [(5, 100), (0, 100), (19, 199), (5, 101)] {
            let PixelChar::PlainText {
                display_char,
                style,
            } = cell(row, col)
            else {
                panic!("the panel fills ({row}, {col})");
            };
            assert_eq!(display_char, ' ');
            assert_eq!(style.color_bg, state.theme.ui.overlay.tui());
        }
        let PixelChar::PlainText { style, .. } = cell(19, 150) else {
            panic!("the panel fills its last row");
        };
        assert_eq!(style.color_bg, state.theme.ui.overlay.tui());
        assert!(
            matches!(cell(5, 99), PixelChar::Spacer),
            "the first column is not covered"
        );
        assert_eq!(state.modal_area.map(|area| area.width), Some(100));
    }

    #[test]
    fn tab_and_shift_tab_switch_between_the_lists() {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, mut tree) = open_panel();
        assert_eq!(state.tree_mode, TreeMode::Conversations);
        send(&mut state, &mut tree, key(SpecialKey::Tab));
        assert_eq!(state.tree_mode, TreeMode::Todo);
        assert_eq!(state.modal, Some(Modal::ConversationTree));
        assert_eq!(ConversationTreeComponent::title(&state), "Todo");

        send(&mut state, &mut tree, key(SpecialKey::BackTab));
        assert_eq!(state.tree_mode, TreeMode::Conversations);
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }

    #[test]
    fn each_opener_shows_its_own_list_whatever_the_last_mode_was() {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, mut tree) = open_panel();
        send(&mut state, &mut tree, key(SpecialKey::Tab));
        assert_eq!(state.tree_mode, TreeMode::Todo);
        send(&mut state, &mut tree, key(SpecialKey::Esc));

        open(&mut state, TreeMode::Conversations);
        assert_eq!(state.tree_mode, TreeMode::Conversations);
        send(&mut state, &mut tree, key(SpecialKey::Esc));

        open(&mut state, TreeMode::Todo);
        assert_eq!(state.tree_mode, TreeMode::Todo);
    }

    #[test]
    fn tab_does_not_switch_while_the_search_input_is_open() {
        use crate::tui::modal::conversation_tree::state::TreeMode;
        let (mut state, mut tree) = open_panel();
        send(&mut state, &mut tree, key(SpecialKey::Tab));
        send(
            &mut state,
            &mut tree,
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('/'),
            }),
        );
        assert!(state.todo_view.list.search_active);
        send(&mut state, &mut tree, key(SpecialKey::Tab));
        assert_eq!(state.tree_mode, TreeMode::Todo);
        assert_eq!(state.modal, Some(Modal::ConversationTree));
    }
}
