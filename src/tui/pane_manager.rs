#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::collections::HashMap;

/// Maximum number of panes the layout engine may render at once.
pub const MAX_PANES: usize = 16;

/// Rows one wheel notch scrolls.
pub const WHEEL_STEP: usize = 3;

/// A pane that can appear in the window stack.
///
/// Each variant is unique: there is at most one `FilePreview`/`CommitDiff` per key
/// (file/commit id) in the stack. The pickers and the conversation tree are not
/// here: they are modals, painted over the panes and taking every event while open.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Window {
    /// Preview of the file identified by `FileKey`.
    FilePreview(crate::loader::FileKey),
    /// Embedded terminal pane identified by its session id.
    Terminal(usize),
    /// Git log pane listing first-parent history of HEAD or a chosen ref.
    /// Identified by a unique id; `<leader>g` opens additional instances.
    GitLog(usize),
    /// Unified diff of a single commit, identified by its object id.
    CommitDiff([u8; 20]),
    /// One conversation node: its prompt and reply. Identified by a window id.
    Discussion(usize),
    /// Markdown to read and nothing else: not part of the conversation, never saved.
    Report(usize),
    /// One todo item: its fields, children, linked conversations and log. Identified by a
    /// window id; the item it shows is in `AppState::todo_windows`.
    Todo(usize),
}

/// Relative height of a pane within the available vertical space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneSize {
    /// Occupies the full available vertical height.
    #[default]
    Full,
    /// Occupies half of the available vertical height.
    Half,
    /// Occupies one third of the available vertical height.
    Third,
    /// Occupies one quarter of the available vertical height.
    Quarter,
}

impl PaneSize {
    /// Fraction of available vertical rows consumed by this size.
    pub fn height_factor(&self) -> f32 {
        match self {
            PaneSize::Full => 1.0,
            PaneSize::Half => 0.5,
            PaneSize::Third => 1.0 / 3.0,
            PaneSize::Quarter => 0.25,
        }
    }

    /// Next larger size, clamped at `Full`.
    pub fn grow(self) -> Self {
        match self {
            PaneSize::Quarter => PaneSize::Third,
            PaneSize::Third => PaneSize::Half,
            PaneSize::Half => PaneSize::Full,
            PaneSize::Full => PaneSize::Full,
        }
    }

    /// Next smaller size, clamped at `Quarter`.
    pub fn shrink(self) -> Self {
        match self {
            PaneSize::Full => PaneSize::Half,
            PaneSize::Half => PaneSize::Third,
            PaneSize::Third => PaneSize::Quarter,
            PaneSize::Quarter => PaneSize::Quarter,
        }
    }
}

/// Direction in which to resize the focused pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeDelta {
    /// Increase the focused pane's vertical size.
    Grow,
    /// Decrease the focused pane's vertical size.
    Shrink,
}

/// Scroll, paging, and sizing state for a single open window.
#[derive(Clone, Debug, Default)]
pub struct WindowState {
    pub scroll: crate::tui::widgets::scrollbar::Scroll,
    /// Number of columns of the pane at its last paint.
    pub page_width: usize,
    /// Relative vertical size of the pane.
    pub pane_size: PaneSize,
}

/// Where `PaneManager::push_window` opens a window relative to the focused pane's column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    /// At the start of the column after the focused one.
    #[default]
    After,
    /// At the start of the focused column, which moves right.
    Before,
}

/// A positioned pane produced by the layout engine.
#[derive(Clone, Debug)]
pub struct PaneSlot {
    /// Zero-based position in the visible pane layout.
    pub slot: usize,
    /// Window rendered in this slot.
    pub window: Window,
    /// Computed layout box for the pane.
    pub box_: FlexBox,
}

/// Owns the ordered window stack, per-window state, and focus.
#[derive(Clone, Default)]
pub struct PaneManager {
    /// Open windows in stack order; the view shows them from `view_start`, columns at a time.
    pub window_stack: Vec<Window>,
    /// The window that currently receives keyboard input. Private so code outside this module
    /// cannot write it: focus moves through `set_focus` or the stack operations, which keep
    /// `return_focus` in step.
    focused_window: Option<Window>,
    /// Per-window scroll, page-size, and pane-size state.
    pub window_states: HashMap<Window, WindowState>,
    /// Index in `window_stack` of the window at the top of the leftmost visible column: the
    /// view scrolls over the stack by columns, as a scrolling tiling window manager does.
    /// Zero means the view shows the front of the stack.
    view_start: usize,
    /// Rows and columns of the surface the last `relayout` was asked for, so focus can be
    /// moved to a column before the next layout runs.
    surface_rows: u16,
    surface_cols: u16,
    /// The row the surface starts at: what sits above the panes.
    surface_top: u16,
    /// The pane a window was opened or brought from, as `(opened, opened_from)`, until focus
    /// moves or that pane leaves the stack. Closing `opened` while it still has the focus goes
    /// back there; a move elsewhere through `set_focus` forgets it, so a later close follows the
    /// slot rule.
    return_focus: Option<(Window, Window)>,
    /// The panes of the last `relayout`, empty until the first one.
    visible: Vec<PaneSlot>,
}

impl PaneManager {
    /// Creates a new, empty pane manager.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens `window` at the start of the column after the focused pane's column, as niri does,
    /// or with `Side::Before` at the start of the focused pane's own column.
    ///
    /// A pane opened from another one lands next to where the user is looking, and the view
    /// slides by as few columns as it takes to show both the new pane and the one it was
    /// opened from. With nothing focused it comes to `view_start`, the top of the leftmost
    /// visible column, whatever the side.
    ///
    /// A window already open that the view shows keeps its place; the caller moves focus to
    /// it. One off screen leaves its place and opens beside the focused column like a new
    /// window, keeping its state: the stack's order follows what the user asks to see, it is
    /// not preserved.
    pub fn push_window(&mut self, window: Window, side: Side) {
        if self.focused_window.as_ref() == Some(&window) && self.window_stack.contains(&window) {
            return;
        }
        if let Some(pos) = self.window_stack.iter().position(|w| w == &window) {
            let shown = self
                .drawn_range(self.view_start)
                .is_some_and(|(first, end)| first <= pos && pos < end);
            if shown {
                self.return_focus = None;
                return;
            }
            self.window_stack.remove(pos);
            if pos < self.view_start {
                self.view_start -= 1;
            }
            self.clamp_view_start();
        }
        let focused = self
            .focused_window
            .as_ref()
            .and_then(|focused| self.window_stack.iter().position(|w| w == focused));
        self.return_focus = None;
        let at = match (focused, side) {
            (Some(pos), Side::After) => self
                .columns()
                .iter()
                .find(|(start, _)| *start > pos)
                .map_or(self.window_stack.len(), |(start, _)| *start),
            (Some(pos), Side::Before) => self
                .columns()
                .iter()
                .rfind(|(start, _)| *start <= pos)
                .map_or(0, |(start, _)| *start),
            (None, _) => self.view_start,
        }
        .min(self.window_stack.len());
        self.window_stack.insert(at, window);
        if at < self.view_start {
            self.view_start += 1;
        }
        self.window_states.entry(window).or_default();
        if focused.is_some() {
            self.return_focus = self.focused_window.map(|from| (window, from));
        }
        // The insert re-packs the columns after it, so the shifted view may sit mid-column,
        // where `reveal` does nothing.
        self.clamp_view_start();
        // Revealed first so the new window's reveal keeps it on screen: opening before a
        // window at the right edge would otherwise push it out.
        if let Some(pos) = focused {
            self.reveal(if at <= pos { pos + 1 } else { pos });
        }
        self.reveal(at);
    }

    /// Moves focus to `window`, forgetting where the last opened window came from unless
    /// `window` is that opened window.
    pub fn set_focus(&mut self, window: Window) {
        if self
            .return_focus
            .is_some_and(|(opened, _)| opened != window)
        {
            self.return_focus = None;
        }
        self.focused_window = Some(window);
    }

    pub fn focused_window(&self) -> Option<Window> {
        self.focused_window
    }

    /// The index in the stack of the top of the leftmost visible column, which the session
    /// saves so the view comes back where it was.
    pub fn view_start(&self) -> usize {
        self.view_start
    }

    /// Puts the view at or before `start`, in the column that window falls in: the surface it
    /// was saved on may no longer pack the stack the same way.
    pub fn restore_view_start(&mut self, start: usize) {
        self.view_start = start;
        self.clamp_view_start();
    }

    /// Removes `window` from the stack entirely. Focus falls on the pane `window` was opened
    /// or brought from when it still has focus and focus has not moved since; otherwise on
    /// the window that takes its place rather than on the front of the stack: the front can be
    /// scrolled out of view. When focus moves, the view scrolls to show it.
    pub fn remove_window(&mut self, window: &Window) {
        let Some(pos) = self.window_stack.iter().position(|w| w == window) else {
            return;
        };
        self.window_stack.remove(pos);
        self.window_states.remove(window);
        if pos < self.view_start {
            self.view_start = self.view_start.saturating_sub(1);
        }
        let opened_from = match self.return_focus {
            Some((opened, from)) if opened == *window => {
                self.return_focus = None;
                Some(from)
            }
            // The opener can come back without `push_window` (`replace_window`), and closing
            // the opened window would then jump to it although focus left it long ago.
            Some((_, from)) if from == *window => {
                self.return_focus = None;
                None
            }
            _ => None,
        };
        let return_to = opened_from.filter(|from| {
            self.focused_window.as_ref() == Some(window) && self.window_stack.contains(from)
        });
        let was_focused = self.focused_window.as_ref() == Some(window);
        if was_focused {
            match return_to
                .or_else(|| self.window_stack.get(pos).copied())
                .or_else(|| {
                    pos.checked_sub(1)
                        .and_then(|p| self.window_stack.get(p))
                        .copied()
                }) {
                Some(next) => self.set_focus(next),
                None => self.focused_window = None,
            }
        }
        self.clamp_view_start();
        if was_focused
            && let Some(focused) = self.focused_window
            && let Some(at) = self.window_stack.iter().position(|w| *w == focused)
        {
            self.reveal(at);
        }
    }

    /// Moves `window` to the back of the stack (last position).
    pub fn send_to_back(&mut self, window: &Window) {
        let Some(pos) = self.window_stack.iter().position(|w| w == window) else {
            return;
        };
        let w = self.window_stack.remove(pos);
        self.window_stack.push(w);
        if pos < self.view_start {
            self.view_start = self.view_start.saturating_sub(1);
        }
        if self.focused_window.as_ref() == Some(window) {
            self.return_focus = None;
            // Focus the pane that took the sent pane's place.
            self.focused_window = self
                .window_stack
                .get(pos)
                .filter(|&&w| w != *window)
                .or_else(|| pos.checked_sub(1).and_then(|p| self.window_stack.get(p)))
                .copied();
        }
        self.clamp_view_start();
        // Signal handlers read the focused slot without laying out first.
        if let Some(focused) = self.focused_window
            && let Some(at) = self.window_stack.iter().position(|w| *w == focused)
        {
            self.reveal(at);
        }
    }

    /// Replaces `old` with `new` at the same position in the stack, preserving window state
    /// and focus. Does nothing if `old` is not in the stack.
    ///
    /// A terminal closing gives back the preview it replaced, and that preview can be open
    /// elsewhere in the stack: it moves into `old`'s slot and keeps its own state, where
    /// `push_window` would leave it elsewhere when the view shows it, or bring it after the
    /// focused column instead.
    pub fn replace_window(&mut self, old: &Window, new: Window) {
        let Some(pos) = self.window_stack.iter().position(|w| w == old) else {
            return;
        };
        if old == &new {
            return;
        }
        let pos = match self.window_stack.iter().position(|w| w == &new) {
            Some(elsewhere) => {
                self.window_stack.remove(elsewhere);
                if elsewhere < self.view_start {
                    self.view_start = self.view_start.saturating_sub(1);
                }
                if elsewhere < pos { pos - 1 } else { pos }
            }
            None => pos,
        };
        self.window_stack[pos] = new;
        if self.return_focus.is_some_and(|(_, from)| from == *old) {
            self.return_focus = None;
        }
        let moved = self.window_states.remove(old);
        match (moved, self.window_states.contains_key(&new)) {
            (Some(_), true) => {}
            (Some(state), false) => {
                self.window_states.insert(new, state);
            }
            (None, false) => {
                self.window_states.entry(new).or_default();
            }
            (None, true) => {}
        }
        if self.focused_window.as_ref() == Some(old) {
            self.set_focus(new);
        }
        self.clamp_view_start();
    }

    /// Swaps `window` toward index 0 (the front / left).
    pub fn move_forward(&mut self, window: &Window) {
        let pos = match self.window_stack.iter().position(|w| w == window) {
            Some(0) | None => return,
            Some(p) => p,
        };
        self.window_stack.swap(pos, pos - 1);
        self.clamp_view_start();
    }

    /// Swaps `window` toward the end (the back / right).
    pub fn move_backward(&mut self, window: &Window) {
        let pos = match self.window_stack.iter().position(|w| w == window) {
            Some(p) if p + 1 < self.window_stack.len() => p,
            _ => return,
        };
        self.window_stack.swap(pos, pos + 1);
        self.clamp_view_start();
    }

    /// Grows or shrinks the focused window's pane size, clamped at the boundaries.
    pub fn resize_focused(&mut self, delta: ResizeDelta) {
        let Some(window) = self.focused_window else {
            return;
        };
        let state = self.window_states.entry(window).or_default();
        state.pane_size = match delta {
            ResizeDelta::Grow => state.pane_size.grow(),
            ResizeDelta::Shrink => state.pane_size.shrink(),
        };
    }

    /// The panes laid out last, empty until the first `relayout`.
    pub fn visible(&self) -> &[PaneSlot] {
        &self.visible
    }

    /// The window in pane `slot`. A pane slot is `view_start` windows into the stack, so this
    /// reads the stack and not the last layout: a pane can name its window before any frame.
    pub fn slot_window(&self, slot: usize) -> Option<Window> {
        let pos = self.view_start.checked_add(slot)?;
        self.window_stack.get(pos).copied()
    }

    /// The box pane `slot` is drawn in, from the last `relayout`: only a frame asks.
    pub fn slot_box(&self, slot: usize) -> Option<&FlexBox> {
        self.visible.get(slot).map(|slot| &slot.box_)
    }

    pub fn set_surface_top(&mut self, top: u16) {
        self.surface_top = top;
    }

    pub fn surface_top(&self) -> u16 {
        self.surface_top
    }

    /// Lays the panes out for `surface_size` and keeps the answer for the frame and the
    /// events that follow: `slot_box` reads it.
    ///
    /// The view is revealed first: a focused window that fell off it, because the surface
    /// shrank or its pane was moved past the edge, scrolls back onto it before boxes exist.
    /// Should the revealed column still not fit (`MAX_PANES`, near the end of a long stack),
    /// the view moves to the nearest column that does draw focus: the rule this replaced moved
    /// focus into the frame, and this keeps the frame and moves the view.
    pub fn relayout(&mut self, surface_size: VPSize) {
        self.surface_rows = surface_size.row_height.as_u16();
        self.surface_cols = surface_size.col_width.as_u16();
        self.clamp_view_start();
        let focused = self
            .focused_window
            .and_then(|focused| self.window_stack.iter().position(|w| *w == focused));
        if let Some(pos) = focused {
            self.reveal(pos);
        }
        let mut slots = self.layout(surface_size);
        if let Some(pos) = focused
            && !slots
                .iter()
                .any(|slot| Some(slot.window) == self.focused_window)
        {
            let fitting = self
                .columns()
                .into_iter()
                .rev()
                .filter(|(start, _)| *start <= pos)
                .find(|(start, _)| {
                    self.drawn_range(*start)
                        .is_some_and(|(first, end)| first <= pos && pos < end)
                })
                .map(|(start, _)| start);
            if let Some(start) = fitting {
                self.view_start = start;
                slots = self.layout(surface_size);
            }
        }
        self.visible = slots;
    }

    /// The slot of the focused window, when the view shows it.
    pub fn focused_slot(&self) -> Option<usize> {
        let focused = self.focused_window.as_ref()?;
        let pos = self.window_stack.iter().position(|w| w == focused)?;
        let slot = pos.checked_sub(self.view_start)?;
        (slot < self.visible.len()).then_some(slot)
    }

    /// Moves focus one window along the whole stack, on screen or not, and scrolls the view
    /// by as many whole columns as it takes to show where focus landed. A move past either end
    /// of the stack does nothing.
    pub fn focus_along(&mut self, direction: i32) {
        let len = self.window_stack.len();
        if len == 0 {
            return;
        }
        let current = self
            .focused_window
            .and_then(|f| self.window_stack.iter().position(|w| *w == f))
            .unwrap_or(self.view_start);
        let next = match current.checked_add_signed(direction as isize) {
            Some(next) if next < len => next,
            _ => return,
        };
        self.set_focus(self.window_stack[next]);
        self.reveal(next);
    }

    /// Keeps `view_start` a window at the top of a column: the stack's packing changes with
    /// the surface, so a resize can leave it mid-column, and the view is placed by columns.
    fn clamp_view_start(&mut self) {
        self.view_start = match self.window_stack.len() {
            0 => return,
            len => self.view_start.min(len - 1),
        };
        let columns = self.columns();
        let aligned = columns
            .iter()
            .rposition(|(start, _)| *start <= self.view_start)
            .map(|index| columns[index].0)
            .unwrap_or(0);
        self.view_start = aligned;
    }

    /// Scrolls the view so the window at `pos` is on screen, if it is not already.
    ///
    /// A window past the right edge scrolls the view as little as it takes to draw its column,
    /// and a window past the left one puts its column at the left edge: the view slides by
    /// whole columns rather than jumping.
    fn reveal(&mut self, pos: usize) {
        let columns = self.columns();
        let Some(view) = columns
            .iter()
            .position(|(start, _)| *start == self.view_start)
        else {
            return;
        };
        let Some(target) = columns.iter().rposition(|(start, _)| *start <= pos) else {
            return;
        };
        let draws = |start: usize| {
            self.drawn_range(start)
                .is_some_and(|(first, end)| first <= pos && pos < end)
        };
        if target >= view && draws(self.view_start) {
            return;
        }
        // How many columns a view draws depends on where it starts (`MAX_PANES` counts the
        // panes from there), so the right edge is found by trying each start, nearest first.
        // The target's own column always draws it, which ends the search.
        self.view_start = if target > view {
            columns[view..=target]
                .iter()
                .map(|(start, _)| *start)
                .find(|start| draws(*start))
                .unwrap_or(columns[target].0)
        } else {
            columns[target].0
        };
    }

    /// The stack positions a view at `start` draws, from `start` to one past its last pane,
    /// under the surface's columns and `MAX_PANES`: `None` when it draws nothing.
    fn drawn_range(&self, start: usize) -> Option<(usize, usize)> {
        let cols = self.surface_column_count();
        let mut panes = 0;
        let mut drawn = 0;
        let mut end = start;
        for (column_start, count) in self
            .columns()
            .into_iter()
            .filter(|(column_start, _)| *column_start >= start)
        {
            if drawn == cols || (drawn > 0 && panes + count > MAX_PANES) {
                break;
            }
            panes += count;
            drawn += 1;
            end = column_start + count;
        }
        (drawn > 0).then_some((start, end))
    }

    /// The columns the surface is wide enough for.
    fn surface_column_count(&self) -> usize {
        column_grid(self.surface_cols).len()
    }

    /// Every column of the whole stack, as its first window and how many panes it holds.
    fn columns(&self) -> Vec<(usize, usize)> {
        let mut columns = Vec::new();
        let mut start = 0;
        while start < self.window_stack.len() {
            // A column always advances: a zero-length one would loop here forever.
            let count = self.column_at(start, self.surface_rows).len().max(1);
            columns.push((start, count));
            start += count;
        }
        columns
    }

    /// The rows `window` asks for on a surface of `surface_rows`.
    fn requested_rows(&self, window: &Window, surface_rows: u16) -> u16 {
        let pane_size = self
            .window_states
            .get(window)
            .map(|s| s.pane_size)
            .unwrap_or_default();
        ((surface_rows as f32 * pane_size.height_factor()) as u16).max(1)
    }

    /// The panes of the column that starts at `start`, with the rows each one gets: stacked
    /// top to bottom by their `PaneSize` until the next one would leave a sliver of less than
    /// a quarter, the last one absorbing the leftover.
    ///
    /// A column always holds at least one pane, even on a surface of no rows yet (before the
    /// first frame): `columns` walks the stack by column length, so an empty one would stall.
    fn column_at(&self, start: usize, surface_rows: u16) -> Vec<(Window, u16)> {
        let mut panes: Vec<(Window, u16)> = Vec::new();
        let mut used_rows: u16 = 0;
        for window in self.window_stack.get(start..).unwrap_or_default() {
            let requested_rows = self.requested_rows(window, surface_rows);
            let remaining_rows = surface_rows.saturating_sub(used_rows);
            if !panes.is_empty()
                && (remaining_rows == 0
                    || (requested_rows > remaining_rows
                        && remaining_rows * 100 / surface_rows.max(1) < 25))
            {
                break;
            }
            let actual_rows = requested_rows.min(remaining_rows);
            panes.push((*window, actual_rows));
            used_rows += actual_rows;
        }
        if let Some(last) = panes.last_mut() {
            last.1 = last
                .1
                .saturating_add(surface_rows.saturating_sub(used_rows));
        }
        panes
    }

    /// Lays the visible panes out into columns and rows, from `view_start` on.
    ///
    /// The columns are those of `column_grid`.
    /// Within each column, panes are stacked top-to-bottom using their requested
    /// `PaneSize`. The last pane in each column is stretched to fill any remaining
    /// vertical space in that column.
    fn layout(&self, surface_size: VPSize) -> Vec<PaneSlot> {
        let surface_cols = surface_size.col_width.as_u16();
        let surface_rows = surface_size.row_height.as_u16();
        if surface_rows == 0 || surface_cols == 0 {
            return Vec::new();
        }

        let grid = column_grid(surface_cols);
        let cols = grid.len();

        let mut slots: Vec<PaneSlot> = Vec::with_capacity(MAX_PANES);
        let mut start = self.view_start.min(self.window_stack.len());
        let mut col: usize = 0;
        while start < self.window_stack.len() && col < cols {
            let column = self.column_at(start, surface_rows);
            debug_assert!(!column.is_empty(), "a column always holds a pane");
            // A column is rendered whole or not at all: a column cut at `MAX_PANES` would leave
            // its bottom panes on screen with nothing drawn in their box, and a window Tab
            // reached there could never be shown.
            if !slots.is_empty() && slots.len() + column.len() > MAX_PANES {
                break;
            }
            let mut used_rows: u16 = 0;
            for (window, rows) in &column {
                let (column_start, column_width) = grid[col];
                let origin = vp_col(column_start as u16) + vp_row(self.surface_top + used_rows);
                let size = vp_width(column_width as u16) + vp_height(*rows);
                slots.push(PaneSlot {
                    slot: slots.len(),
                    window: *window,
                    box_: FlexBox {
                        style_adjusted_bounds: VPBoundingBox::new(origin, size),
                        ..FlexBox::default()
                    },
                });
                used_rows += rows;
            }
            start += column.len();
            col += 1;
        }
        slots
    }
}

impl PaneManager {
    /// Current scroll offset for `window`.
    pub fn window_scroll(&self, window: &Window) -> usize {
        self.window_states
            .get(window)
            .map(|s| s.scroll.offset)
            .unwrap_or(0)
    }

    /// The whole scroll of `window`: offset, page size and content height.
    pub fn window_scroll_state(&self, window: &Window) -> crate::tui::widgets::scrollbar::Scroll {
        self.window_states
            .get(window)
            .map(|s| s.scroll)
            .unwrap_or_default()
    }

    /// Rendered page size for `window`.
    pub fn window_page_size(&self, window: &Window) -> usize {
        self.window_states
            .get(window)
            .map(|s| s.scroll.page_size)
            .unwrap_or(0)
    }

    /// Number of columns of `window` at its last paint.
    pub fn window_page_width(&self, window: &Window) -> usize {
        self.window_states
            .get(window)
            .map(|s| s.page_width)
            .unwrap_or(0)
    }

    /// Sets the scroll offset for `window`.
    pub fn set_window_scroll(&mut self, window: &Window, scroll: usize) {
        self.window_states.entry(*window).or_default().scroll.offset = scroll;
    }

    /// Sets the rendered page size for `window`.
    pub fn set_window_page_size(&mut self, window: &Window, page_size: usize) {
        self.window_states
            .entry(*window)
            .or_default()
            .scroll
            .page_size = page_size;
    }

    /// Sets the number of columns of `window` at its last paint.
    pub fn set_window_page_width(&mut self, window: &Window, page_width: usize) {
        self.window_states.entry(*window).or_default().page_width = page_width;
    }

    /// Sets the total content height for `window`.
    pub fn set_window_scroll_max(&mut self, window: &Window, scroll_max: usize) {
        self.window_states
            .entry(*window)
            .or_default()
            .scroll
            .scroll_max = scroll_max;
    }

    #[cfg(test)]
    pub fn set_visible(&mut self, slots: Vec<PaneSlot>) {
        self.visible = slots;
    }

    /// Puts the view at the column that starts at `start`, as a run of Tabs would. The
    /// surface must be known, as it is after a first layout.
    #[cfg(test)]
    pub fn set_view_start(&mut self, start: usize) {
        self.restore_view_start(start);
    }

    /// Sets the scroll offset, total content height and rendered page size of `window`
    /// at once: what the last paint showed, for the scrollbar and the paging keys.
    #[cfg(test)]
    pub fn set_window_view(
        &mut self,
        window: &Window,
        scroll: usize,
        scroll_max: usize,
        page_size: usize,
    ) {
        let view = self.window_states.entry(*window).or_default();
        view.scroll = crate::tui::widgets::scrollbar::Scroll {
            offset: scroll,
            page_size,
            scroll_max,
        };
    }

    /// Scrolls `window` for a key or wheel event and answers whether the event was one:
    /// Up/Down and Shift+Up/Down by a row, PageUp/PageDown by a page, Home/End and Ctrl+A/Ctrl+E to the
    /// ends, the wheel by `WHEEL_STEP`.
    pub fn scroll_for_input(&mut self, window: &Window, input_event: &InputEvent) -> bool {
        let current = self.window_scroll(window);
        let page = self.window_page_size(window).max(1);
        let target = match input_event {
            InputEvent::Keyboard(KeyPress::Plain { key }) => match key {
                Key::SpecialKey(SpecialKey::Up) => current.saturating_sub(1),
                Key::SpecialKey(SpecialKey::Down) => current.saturating_add(1),
                Key::SpecialKey(SpecialKey::PageUp) => current.saturating_sub(page),
                Key::SpecialKey(SpecialKey::PageDown) => current.saturating_add(page),
                Key::SpecialKey(SpecialKey::Home) => 0,
                Key::SpecialKey(SpecialKey::End) => usize::MAX,
                _ => return false,
            },
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::Up),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => current.saturating_sub(1),
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::Down),
                mask:
                    ModifierKeysMask {
                        shift_key_state: KeyState::Pressed,
                        ctrl_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => current.saturating_add(1),
            InputEvent::Keyboard(KeyPress::WithModifiers { key, mask })
                if *mask == ModifierKeysMask::new().with_ctrl() =>
            {
                match key {
                    Key::Character('a') => 0,
                    Key::Character('e') => usize::MAX,
                    _ => return false,
                }
            }
            InputEvent::Mouse(mouse) => match mouse.kind {
                MouseInputKind::ScrollUp => current.saturating_sub(WHEEL_STEP),
                MouseInputKind::ScrollDown => current.saturating_add(WHEEL_STEP),
                _ => return false,
            },
            _ => return false,
        };
        self.set_window_scroll(window, target);
        self.clamp_scroll(window);
        true
    }

    /// Clamps `window`'s scroll offset so the visible page stays within the content.
    pub fn clamp_scroll(&mut self, window: &Window) {
        let Some(state) = self.window_states.get_mut(window) else {
            return;
        };
        state.scroll.clamp();
    }
}

/// The columns a surface `cols` cells wide packs panes into, as `(start, width)` of each:
/// `cols` over 100 rounded to the nearest, at least one, then the width split evenly between
/// them, the first `cols % count` columns one cell wider. `layout` fills these columns with
/// panes and the conversation panel stands in one of them, so an unallocated one is known to
/// both.
pub(crate) fn column_grid(cols: u16) -> Vec<(usize, usize)> {
    const TARGET_PANE_WIDTH: usize = 100;
    let cols = usize::from(cols);
    let count = ((cols + TARGET_PANE_WIDTH / 2) / TARGET_PANE_WIDTH).max(1);
    let base = cols / count;
    let remainder = cols % count;
    let mut start = 0;
    (0..count)
        .map(|column| {
            let width = base + usize::from(column < remainder);
            let entry = (start, width);
            start += width;
            entry
        })
        .collect()
}

/// How far a window that scrolls by content line goes: its last line can come up to the
/// top of the pane, so the pane holds the content followed by `page_size - 1` blank rows.
/// Content that fits the page does not scroll.
pub(crate) fn scroll_extent(total_lines: usize, page_size: usize) -> usize {
    if total_lines <= page_size {
        total_lines
    } else {
        total_lines + page_size - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_scrolls_until_its_last_line_reaches_the_top() {
        assert_eq!(scroll_extent(3, 3), 3);
        assert_eq!(scroll_extent(2, 3), 2);
        assert_eq!(scroll_extent(10, 3), 12);
        assert_eq!(scroll_extent(0, 3), 0);
    }

    fn make_manager(stack: &[Window]) -> PaneManager {
        let mut manager = PaneManager::new();
        manager.window_stack = stack.to_vec();
        for window in stack {
            manager.window_states.entry(*window).or_default();
        }
        if let Some(first) = manager.window_stack.first() {
            manager.focused_window = Some(*first);
        }
        manager
    }

    fn size(cols: u16, rows: u16) -> VPSize {
        vp_width(cols) + vp_height(rows)
    }

    #[test]
    fn panes_start_at_the_row_the_surface_starts_at() {
        let mut manager = make_manager(&[Window::GitLog(1), Window::GitLog(2)]);
        manager.set_surface_top(1);
        manager.relayout(size(100, 20));
        let rows: Vec<(u16, u16)> = manager
            .visible()
            .iter()
            .map(|slot| {
                let bounds = slot.box_.style_adjusted_bounds;
                (
                    bounds.origin_pos.row_index.as_u16(),
                    bounds.bounds_size.row_height.as_u16(),
                )
            })
            .collect();
        assert!(rows.iter().all(|(top, _)| *top >= 1), "{rows:?}");
        assert_eq!(rows.iter().map(|(top, _)| *top).min(), Some(1));
        let bottom = rows.iter().map(|(top, height)| top + height).max();
        assert_eq!(bottom, Some(21), "the surface keeps its 20 rows");
    }

    #[test]
    fn scroll_for_input_moves_by_row_page_and_end_and_clamps() {
        use crate::tui::test_support::key;
        let window = Window::GitLog(1);
        let mut manager = make_manager(&[window]);
        manager.set_window_page_size(&window, 10);
        manager.set_window_scroll_max(&window, 100);
        let wheel = |kind| {
            InputEvent::Mouse(MouseInput {
                pos: VPPos::default(),
                kind,
                maybe_modifier_keys: None,
            })
        };
        assert!(manager.scroll_for_input(&window, &key(Key::SpecialKey(SpecialKey::Down))));
        assert_eq!(manager.window_scroll(&window), 1);
        assert!(manager.scroll_for_input(&window, &key(Key::SpecialKey(SpecialKey::PageDown))));
        assert_eq!(manager.window_scroll(&window), 11);
        assert!(manager.scroll_for_input(&window, &wheel(MouseInputKind::ScrollUp)));
        assert_eq!(manager.window_scroll(&window), 11 - WHEEL_STEP);
        assert!(manager.scroll_for_input(&window, &key(Key::SpecialKey(SpecialKey::End))));
        assert_eq!(manager.window_scroll(&window), 90);
        assert!(manager.scroll_for_input(&window, &key(Key::SpecialKey(SpecialKey::Down))));
        assert_eq!(manager.window_scroll(&window), 90);
        let ctrl_a = InputEvent::Keyboard(KeyPress::WithModifiers {
            key: Key::Character('a'),
            mask: ModifierKeysMask::new().with_ctrl(),
        });
        assert!(manager.scroll_for_input(&window, &ctrl_a));
        assert_eq!(manager.window_scroll(&window), 0);
        assert!(!manager.scroll_for_input(&window, &key(Key::Character('x'))));
        let shift = |key| {
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(key),
                mask: ModifierKeysMask::new().with_shift(),
            })
        };
        assert!(manager.scroll_for_input(&window, &shift(SpecialKey::Down)));
        assert_eq!(manager.window_scroll(&window), 1);
        assert!(manager.scroll_for_input(&window, &shift(SpecialKey::Up)));
        assert!(manager.scroll_for_input(&window, &shift(SpecialKey::Up)));
        assert_eq!(manager.window_scroll(&window), 0);
        assert!(!manager.scroll_for_input(&window, &shift(SpecialKey::Left)));
        let combo = |mask| {
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::SpecialKey(SpecialKey::Down),
                mask,
            })
        };
        assert!(!manager.scroll_for_input(
            &window,
            &combo(ModifierKeysMask::new().with_shift().with_ctrl())
        ));
        assert!(!manager.scroll_for_input(
            &window,
            &combo(ModifierKeysMask::new().with_shift().with_alt())
        ));
        assert!(!manager.scroll_for_input(&window, &combo(ModifierKeysMask::new().with_alt())));
        assert_eq!(manager.window_scroll(&window), 0);
    }

    #[test]
    fn single_full_pane_uses_full_height() {
        let manager = make_manager(&[Window::Report(0)]);
        let slots = manager.layout(size(80, 24));
        assert_eq!(slots.len(), 1);
        assert_eq!(
            slots[0]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            24
        );
    }

    #[test]
    fn two_columns_for_wide_surface() {
        let manager = make_manager(&[Window::Report(0), Window::GitLog(1)]);
        let slots = manager.layout(size(240, 24));
        assert_eq!(slots.len(), 2);
        assert_eq!(
            slots[0]
                .box_
                .style_adjusted_bounds
                .origin_pos
                .col_index
                .as_u16(),
            0
        );
        assert_eq!(
            slots[1]
                .box_
                .style_adjusted_bounds
                .origin_pos
                .col_index
                .as_u16(),
            120
        );
    }

    #[test]
    fn half_panes_stack_in_one_column() {
        let mut manager = make_manager(&[Window::Report(0), Window::GitLog(1)]);
        for state in manager.window_states.values_mut() {
            state.pane_size = PaneSize::Half;
        }
        let slots = manager.layout(size(80, 24));
        assert_eq!(slots.len(), 2);
        assert_eq!(
            slots[0]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            12
        );
        assert_eq!(
            slots[1]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            12
        );
    }

    #[test]
    fn last_full_pane_shrinks_to_fill_remaining_space() {
        let mut manager =
            make_manager(&[Window::Report(0), Window::GitLog(1), Window::Terminal(0)]);
        manager
            .window_states
            .get_mut(&Window::Report(0))
            .unwrap()
            .pane_size = PaneSize::Full;
        manager
            .window_states
            .get_mut(&Window::GitLog(1))
            .unwrap()
            .pane_size = PaneSize::Half;
        manager
            .window_states
            .get_mut(&Window::Terminal(0))
            .unwrap()
            .pane_size = PaneSize::Full;
        let slots = manager.layout(size(200, 24));
        assert_eq!(slots.len(), 3);
        // First column: full height.
        assert_eq!(
            slots[0]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            24
        );
        // Second column top: half height.
        assert_eq!(
            slots[1]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            12
        );
        // Second column bottom: shrunk to remaining 12 rows.
        assert_eq!(
            slots[2]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            12
        );
        assert_eq!(
            slots[2]
                .box_
                .style_adjusted_bounds
                .origin_pos
                .row_index
                .as_u16(),
            12
        );
    }

    #[test]
    fn four_quarters_fill_column() {
        let mut manager = PaneManager::new();
        for i in 0..4 {
            manager.push_window(Window::Terminal(i), Side::After);
            manager
                .window_states
                .get_mut(&Window::Terminal(i))
                .unwrap()
                .pane_size = PaneSize::Quarter;
        }
        let slots = manager.layout(size(80, 24));
        assert_eq!(slots.len(), 4);
        for slot in &slots {
            assert_eq!(
                slot.box_
                    .style_adjusted_bounds
                    .bounds_size
                    .row_height
                    .as_u16(),
                6
            );
            assert_eq!(
                slot.box_
                    .style_adjusted_bounds
                    .origin_pos
                    .col_index
                    .as_u16(),
                0
            );
        }
    }

    #[test]
    fn quarter_and_half_leftover_absorbed_into_last_pane() {
        let mut manager = make_manager(&[Window::Report(0), Window::GitLog(1)]);
        manager
            .window_states
            .get_mut(&Window::Report(0))
            .unwrap()
            .pane_size = PaneSize::Quarter;
        manager
            .window_states
            .get_mut(&Window::GitLog(1))
            .unwrap()
            .pane_size = PaneSize::Half;
        let slots = manager.layout(size(80, 24));
        assert_eq!(slots.len(), 2);
        assert_eq!(
            slots[0]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            6
        );
        // 25% leftover (6 rows) absorbed into the last pane.
        assert_eq!(
            slots[1]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            18
        );
    }

    #[test]
    fn meaningful_leftover_stays_in_same_column() {
        let mut manager = make_manager(&[
            Window::Report(0),
            Window::GitLog(1),
            Window::Terminal(0),
            Window::Terminal(1),
        ]);
        for state in manager.window_states.values_mut() {
            state.pane_size = PaneSize::Quarter;
        }
        // 4 × 25% on a 2-column surface: all 4 panes fit in column 0 at
        // 3 rows each, leaving column 1 empty.
        let slots = manager.layout(size(200, 12));
        assert_eq!(slots.len(), 4);
        for slot in &slots {
            assert_eq!(
                slot.box_
                    .style_adjusted_bounds
                    .bounds_size
                    .row_height
                    .as_u16(),
                3
            );
            assert_eq!(
                slot.box_
                    .style_adjusted_bounds
                    .origin_pos
                    .col_index
                    .as_u16(),
                0
            );
        }
    }

    #[test]
    fn leftover_always_absorbed_into_last_pane() {
        let mut manager =
            make_manager(&[Window::Report(0), Window::GitLog(1), Window::Terminal(0)]);
        manager
            .window_states
            .get_mut(&Window::Report(0))
            .unwrap()
            .pane_size = PaneSize::Quarter;
        manager
            .window_states
            .get_mut(&Window::GitLog(1))
            .unwrap()
            .pane_size = PaneSize::Quarter;
        manager
            .window_states
            .get_mut(&Window::Terminal(0))
            .unwrap()
            .pane_size = PaneSize::Half;
        // 4% leftover (2 rows) on 47-row surface — absorbed into last pane.
        let slots = manager.layout(size(80, 47));
        assert_eq!(slots.len(), 3);
        assert_eq!(
            slots[0]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            11
        );
        assert_eq!(
            slots[1]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            11
        );
        assert_eq!(
            slots[2]
                .box_
                .style_adjusted_bounds
                .bounds_size
                .row_height
                .as_u16(),
            25
        );
    }

    #[test]
    fn grow_and_shrink_clamp() {
        assert_eq!(PaneSize::Full.grow(), PaneSize::Full);
        assert_eq!(PaneSize::Quarter.shrink(), PaneSize::Quarter);
        assert_eq!(PaneSize::Quarter.grow(), PaneSize::Third);
        assert_eq!(PaneSize::Full.shrink(), PaneSize::Half);
    }

    /// Swapping two panes re-packs the columns around them, which can take the window the
    /// view starts at off a column start: the view is snapped back onto the one it falls in.
    #[test]
    fn moving_a_pane_keeps_the_view_on_a_column_start() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
        ]);
        for (id, pane_size) in [
            PaneSize::Full,
            PaneSize::Full,
            PaneSize::Full,
            PaneSize::Half,
        ]
        .into_iter()
        .enumerate()
        {
            manager
                .window_states
                .get_mut(&Window::Terminal(id))
                .unwrap()
                .pane_size = pane_size;
        }
        // Five rows, one full pane a column: the half pane asks for two rows and starts a
        // fourth column with two rows left over.
        manager.focused_window = Some(Window::Terminal(3));
        manager.relayout(size(200, 5));
        assert_eq!(manager.columns(), [(0, 1), (1, 1), (2, 1), (3, 1)]);

        // The half pane moves left of the last full one; the two now share a column, so
        // there is no column left at 3 and a view starting there no longer starts one.
        manager.set_view_start(3);
        manager.move_forward(&Window::Terminal(3));

        let columns = manager.columns();
        assert_eq!(
            columns,
            [(0, 1), (1, 1), (2, 2)],
            "the last two share a column"
        );
        assert!(
            columns
                .iter()
                .any(|(start, _)| *start == manager.view_start()),
            "the view starts a column: {} among {columns:?}",
            manager.view_start()
        );
    }

    #[test]
    fn move_forward_and_backward() {
        let mut manager =
            make_manager(&[Window::Report(0), Window::GitLog(1), Window::Terminal(0)]);
        manager.move_backward(&Window::Report(0));
        assert_eq!(
            manager.window_stack,
            vec![Window::GitLog(1), Window::Report(0), Window::Terminal(0)]
        );
        manager.move_forward(&Window::Report(0));
        assert_eq!(
            manager.window_stack,
            vec![Window::Report(0), Window::GitLog(1), Window::Terminal(0)]
        );
    }

    fn set_all_pane_sizes(manager: &mut PaneManager, pane_size: PaneSize) {
        for state in manager.window_states.values_mut() {
            state.pane_size = pane_size;
        }
    }

    /// Tab stops at the end of the stack instead of wrapping: a move past either end does
    /// nothing, so the user can feel where the stack ends.
    #[test]
    fn focus_along_stops_at_the_end_of_the_stack() {
        let mut manager =
            make_manager(&[Window::Report(0), Window::GitLog(1), Window::Terminal(0)]);
        set_all_pane_sizes(&mut manager, PaneSize::Quarter);
        manager.relayout(size(80, 24));

        manager.focused_window = Some(Window::Terminal(0));
        manager.focus_along(1);
        assert_eq!(
            manager.focused_window,
            Some(Window::Terminal(0)),
            "the last window has nowhere to go forward"
        );

        manager.focused_window = Some(Window::Report(0));
        manager.focus_along(-1);
        assert_eq!(
            manager.focused_window,
            Some(Window::Report(0)),
            "the first window has nowhere to go back"
        );
        assert_eq!(manager.view_start(), 0, "and the view did not move");
    }

    #[test]
    fn focus_along_on_an_empty_stack_is_a_noop() {
        let mut manager = PaneManager::new();
        manager.focus_along(1);
        assert!(manager.focused_window.is_none());
    }

    #[test]
    fn focus_along_starts_from_the_view_when_nothing_is_focused() {
        let mut manager =
            make_manager(&[Window::Report(0), Window::GitLog(1), Window::Terminal(0)]);
        manager.focused_window = None;
        manager.focus_along(1);
        assert_eq!(manager.focused_window, Some(Window::GitLog(1)));
    }

    /// Four full-height windows on a 200-column surface: two columns in view, one window each,
    /// so Tab walks column by column.
    fn four_columns() -> PaneManager {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
        ]);
        set_all_pane_sizes(&mut manager, PaneSize::Full);
        manager.focused_window = Some(Window::Terminal(0));
        manager.relayout(size(200, 24));
        assert_eq!(manager.visible().len(), 2, "the view shows two columns");
        manager
    }

    fn focused_and_visible(manager: &PaneManager) -> (Option<Window>, Vec<Window>) {
        (
            manager.focused_window,
            manager.visible().iter().map(|s| s.window).collect(),
        )
    }

    /// One Tab, then the layout the app runs for the event: what the next frame shows.
    fn tab(manager: &mut PaneManager, direction: i32) {
        manager.focus_along(direction);
        manager.relayout(size(200, 24));
    }

    #[test]
    fn tab_to_a_window_right_of_the_view_scrolls_one_column() {
        let mut manager = four_columns();
        tab(&mut manager, 1);
        assert_eq!(
            focused_and_visible(&manager),
            (
                Some(Window::Terminal(1)),
                vec![Window::Terminal(0), Window::Terminal(1)]
            )
        );

        tab(&mut manager, 1);
        assert_eq!(
            focused_and_visible(&manager),
            (
                Some(Window::Terminal(2)),
                vec![Window::Terminal(1), Window::Terminal(2)]
            ),
            "the second column became the first, the third appeared with the focus"
        );
    }

    #[test]
    fn shift_tab_to_a_window_left_of_the_view_scrolls_one_column() {
        let mut manager = four_columns();
        manager.focused_window = Some(Window::Terminal(3));
        manager.set_view_start(2);
        manager.relayout(size(200, 24));
        assert_eq!(
            focused_and_visible(&manager),
            (
                Some(Window::Terminal(3)),
                vec![Window::Terminal(2), Window::Terminal(3)]
            )
        );

        tab(&mut manager, -1);
        assert_eq!(
            focused_and_visible(&manager),
            (
                Some(Window::Terminal(2)),
                vec![Window::Terminal(2), Window::Terminal(3)]
            )
        );

        tab(&mut manager, -1);
        assert_eq!(
            focused_and_visible(&manager),
            (
                Some(Window::Terminal(1)),
                vec![Window::Terminal(1), Window::Terminal(2)]
            ),
            "the column left of the view became its first"
        );
    }

    #[test]
    fn tab_at_the_last_window_does_nothing() {
        let mut manager = four_columns();
        manager.focused_window = Some(Window::Terminal(3));
        manager.set_view_start(2);
        manager.relayout(size(200, 24));

        tab(&mut manager, 1);

        assert_eq!(
            focused_and_visible(&manager),
            (
                Some(Window::Terminal(3)),
                vec![Window::Terminal(2), Window::Terminal(3)]
            ),
            "the focus and the view stay where they were"
        );
    }

    #[test]
    fn shift_tab_at_the_first_window_does_nothing() {
        let mut manager = four_columns();

        tab(&mut manager, -1);

        assert_eq!(
            focused_and_visible(&manager),
            (
                Some(Window::Terminal(0)),
                vec![Window::Terminal(0), Window::Terminal(1)]
            ),
            "the focus and the view stay where they were"
        );
    }

    /// Tab over windows that share a column moves within it first, then a whole column
    /// scrolls once focus passes the right edge.
    #[test]
    fn tab_within_a_column_does_not_scroll() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
            Window::Terminal(4),
            Window::Terminal(5),
        ]);
        set_all_pane_sizes(&mut manager, PaneSize::Half);
        manager.focused_window = Some(Window::Terminal(0));
        manager.relayout(size(200, 24));
        assert_eq!(
            manager.visible().len(),
            4,
            "three columns of two, the first two in view"
        );

        for (step, expected, view) in [(1, 1, 0), (2, 2, 0), (3, 3, 0), (4, 4, 2)] {
            manager.focus_along(1);
            assert_eq!(
                manager.focused_window,
                Some(Window::Terminal(expected)),
                "step {step}"
            );
            assert_eq!(manager.view_start(), view, "after step {step}");
            manager.relayout(size(200, 24));
        }
    }

    #[test]
    fn tab_scrolls_to_a_last_column_of_one_window() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
            Window::Terminal(4),
            Window::GitLog(1),
        ]);
        set_all_pane_sizes(&mut manager, PaneSize::Full);
        manager.focused_window = Some(Window::Terminal(0));
        manager.relayout(size(200, 24));
        for _ in 0..5 {
            manager.focus_along(1);
            manager.relayout(size(200, 24));
        }
        assert_eq!(
            focused_and_visible(&manager),
            (
                Some(Window::GitLog(1)),
                vec![Window::Terminal(4), Window::GitLog(1)]
            )
        );
        assert_eq!(manager.view_start(), 4);
    }

    /// Tab reaches every window of the stack from the first to the last, the one it lands on
    /// is always on screen, and the last Tab has nowhere left to go.
    #[test]
    fn tab_reaches_every_window_of_the_stack() {
        let mut manager = PaneManager::new();
        for i in 0..14 {
            manager.push_window(Window::Terminal(i), Side::After);
            manager
                .window_states
                .get_mut(&Window::Terminal(i))
                .unwrap()
                .pane_size = match i % 3 {
                0 => PaneSize::Half,
                1 => PaneSize::Quarter,
                _ => PaneSize::Third,
            };
        }
        let surface = size(200, 24);
        manager.focused_window = manager.window_stack.first().copied();
        manager.relayout(surface);
        let mut seen = vec![manager.focused_window.unwrap()];
        for _ in 0..13 {
            manager.focus_along(1);
            manager.relayout(surface);
            seen.push(manager.focused_window.unwrap());
            assert!(
                manager
                    .visible()
                    .iter()
                    .any(|s| Some(s.window) == manager.focused_window),
                "the focused window is on screen after Tab: {:?}",
                manager.focused_window
            );
        }

        assert_eq!(
            seen.last().copied(),
            manager.window_stack.last().copied(),
            "thirteen Tabs reached the last window"
        );
        let mut unique = seen.clone();
        unique.sort_by_key(|w| match w {
            Window::Terminal(id) => *id,
            _ => 0,
        });
        unique.dedup();
        assert_eq!(unique.len(), 14, "Tab visited every window");

        manager.focus_along(1);
        assert_eq!(
            manager.focused_window,
            manager.window_stack.last().copied(),
            "and the last Tab does nothing"
        );
    }

    #[test]
    fn resize_focused_grows_and_shrinks() {
        let mut manager = make_manager(&[Window::Report(0)]);
        manager.focused_window = Some(Window::Report(0));
        manager
            .window_states
            .get_mut(&Window::Report(0))
            .unwrap()
            .pane_size = PaneSize::Half;
        manager.resize_focused(ResizeDelta::Shrink);
        manager.resize_focused(ResizeDelta::Shrink);
        assert_eq!(
            manager
                .window_states
                .get(&Window::Report(0))
                .unwrap()
                .pane_size,
            PaneSize::Quarter
        );
        manager.resize_focused(ResizeDelta::Grow);
        manager.resize_focused(ResizeDelta::Grow);
        assert_eq!(
            manager
                .window_states
                .get(&Window::Report(0))
                .unwrap()
                .pane_size,
            PaneSize::Half
        );
    }

    #[test]
    fn resize_focused_noop_when_nothing_focused() {
        let mut manager = PaneManager::new();
        manager.resize_focused(ResizeDelta::Grow);
        assert!(manager.focused_window.is_none());
    }

    #[test]
    fn push_window_with_nothing_focused_goes_to_the_view_start() {
        let mut manager = PaneManager::new();
        manager.push_window(Window::Terminal(0), Side::After);
        manager.push_window(Window::Terminal(1), Side::After);
        manager.push_window(Window::Terminal(2), Side::After);
        let opened = vec![
            Window::Terminal(2),
            Window::Terminal(1),
            Window::Terminal(0),
        ];
        assert_eq!(manager.window_stack, opened);

        manager.relayout(size(80, 24));

        manager.push_window(Window::Terminal(2), Side::After);
        assert_eq!(
            manager.window_stack, opened,
            "a shown window keeps its place"
        );

        manager.push_window(Window::Terminal(0), Side::After);
        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(0),
                Window::Terminal(2),
                Window::Terminal(1),
            ],
            "an off-screen window comes to the view start"
        );
    }

    #[test]
    fn push_window_opens_after_the_focused_column() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        manager.focused_window = Some(Window::Terminal(1));

        manager.push_window(Window::Terminal(9), Side::After);

        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(0),
                Window::Terminal(1),
                Window::Terminal(9),
                Window::Terminal(2)
            ]
        );
    }

    /// Only the window's place in the stack moves: its `window_states` entry, scroll and size,
    /// comes along unchanged.
    #[test]
    fn push_window_keeps_the_state_of_a_brought_window() {
        let stack = [
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
        ];
        let mut manager = make_manager(&stack);
        set_all_pane_sizes(&mut manager, PaneSize::Full);
        manager.relayout(size(80, 24));
        let brought = manager.window_states.get_mut(&Window::Terminal(3)).unwrap();
        brought.scroll.offset = 7;
        brought.page_width = 42;
        brought.pane_size = PaneSize::Half;
        manager.focused_window = Some(Window::Terminal(0));

        manager.push_window(Window::Terminal(3), Side::After);

        assert_eq!(manager.window_stack[1], Window::Terminal(3));
        let state = &manager.window_states[&Window::Terminal(3)];
        assert_eq!(state.scroll.offset, 7);
        assert_eq!(state.page_width, 42);
        assert_eq!(state.pane_size, PaneSize::Half);
    }

    #[test]
    fn push_window_brings_an_off_screen_window_after_the_focused_column() {
        let stack = [
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
        ];
        let mut manager = make_manager(&stack);
        set_all_pane_sizes(&mut manager, PaneSize::Full);
        manager.relayout(size(80, 24));
        manager.set_view_start(1);
        manager.focused_window = Some(Window::Terminal(1));

        manager.push_window(Window::Terminal(3), Side::After);

        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(0),
                Window::Terminal(1),
                Window::Terminal(3),
                Window::Terminal(2),
            ]
        );
        assert_eq!(manager.view_start(), 2, "the view shows the brought window");

        manager.focused_window = Some(Window::Terminal(3));
        manager.push_window(Window::Terminal(0), Side::After);

        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(1),
                Window::Terminal(3),
                Window::Terminal(0),
                Window::Terminal(2),
            ]
        );
        assert_eq!(manager.view_start(), 2);
    }

    #[test]
    fn push_window_after_a_focused_window_hidden_left_of_the_view_reveals_it() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
        ]);
        manager.set_view_start(2);
        manager.focused_window = Some(Window::Terminal(0));

        manager.push_window(Window::Terminal(9), Side::After);

        assert_eq!(manager.window_stack[0], Window::Terminal(0));
        assert_eq!(manager.window_stack[1], Window::Terminal(9));
        assert!(
            manager.view_start() <= 1,
            "the new pane is scrolled into view"
        );
    }

    #[test]
    fn push_window_of_the_focused_window_changes_nothing() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        manager.set_view_start(1);
        manager.focused_window = Some(Window::Terminal(2));

        manager.push_window(Window::Terminal(2), Side::After);

        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(0),
                Window::Terminal(1),
                Window::Terminal(2)
            ]
        );
        assert_eq!(manager.view_start(), 1);
    }

    #[test]
    fn opening_after_a_focused_column_left_of_the_view_reveals_it_from_a_mid_column_view() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
            Window::Terminal(4),
            Window::Terminal(5),
        ]);
        let sizes = [
            PaneSize::Full,
            PaneSize::Quarter,
            PaneSize::Quarter,
            PaneSize::Half,
            PaneSize::Full,
            PaneSize::Full,
        ];
        for (id, pane_size) in sizes.into_iter().enumerate() {
            manager
                .window_states
                .get_mut(&Window::Terminal(id))
                .unwrap()
                .pane_size = pane_size;
        }
        manager.focused_window = None;
        manager.relayout(size(80, 24));
        manager.set_view_start(4);
        manager.focused_window = Some(Window::Terminal(0));
        manager
            .window_states
            .entry(Window::Terminal(9))
            .or_default()
            .pane_size = PaneSize::Half;

        manager.push_window(Window::Terminal(9), Side::After);

        assert_eq!(manager.window_stack[1], Window::Terminal(9));
        assert_eq!(
            manager.view_start(),
            1,
            "the new pane's column is a column the view starts on"
        );
    }

    /// The new window takes the focused one's column and pushes it right: when that column
    /// was the last on screen, the view slides so both still show.
    #[test]
    fn opening_before_a_focused_window_in_the_right_column_keeps_both_on_screen() {
        let mut manager = four_columns();
        manager.focused_window = Some(Window::Terminal(2));
        manager.set_view_start(1);
        manager
            .window_states
            .entry(Window::Terminal(9))
            .or_default();

        manager.push_window(Window::Terminal(9), Side::Before);
        manager.relayout(size(200, 24));

        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(0),
                Window::Terminal(1),
                Window::Terminal(9),
                Window::Terminal(2),
                Window::Terminal(3),
            ]
        );
        assert_eq!(
            focused_and_visible(&manager).1,
            vec![Window::Terminal(9), Window::Terminal(2)]
        );
    }

    #[test]
    fn opening_before_a_focused_window_at_the_left_edge_takes_the_edge() {
        let mut manager = four_columns();
        manager.focused_window = Some(Window::Terminal(1));
        manager.set_view_start(1);
        manager
            .window_states
            .entry(Window::Terminal(9))
            .or_default();

        manager.push_window(Window::Terminal(9), Side::Before);
        manager.relayout(size(200, 24));

        assert_eq!(manager.window_stack[1], Window::Terminal(9));
        assert_eq!(
            focused_and_visible(&manager).1,
            vec![Window::Terminal(9), Window::Terminal(1)]
        );
    }

    /// A window lower in a column of half-height panes opens the new one at the top of that
    /// column, and the stack re-packs into columns after it.
    #[test]
    fn opening_before_a_window_of_a_half_height_column_goes_on_top_of_it() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        set_all_pane_sizes(&mut manager, PaneSize::Half);
        manager.focused_window = Some(Window::Terminal(1));
        manager.relayout(size(200, 24));
        manager
            .window_states
            .entry(Window::Terminal(9))
            .or_default()
            .pane_size = PaneSize::Half;

        manager.push_window(Window::Terminal(9), Side::Before);

        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(9),
                Window::Terminal(0),
                Window::Terminal(1),
                Window::Terminal(2),
            ]
        );
        assert_eq!(manager.view_start(), 0);
    }

    #[test]
    fn opening_before_with_nothing_focused_goes_to_the_view_start() {
        let mut manager = four_columns();
        manager.focused_window = None;
        manager.set_view_start(2);

        manager.push_window(Window::Terminal(9), Side::Before);

        assert_eq!(manager.window_stack[2], Window::Terminal(9));
        assert_eq!(manager.view_start(), 2);
    }

    #[test]
    fn remove_window_deletes_state_and_updates_focus() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        manager.focused_window = Some(Window::Terminal(1));
        manager
            .window_states
            .get_mut(&Window::Terminal(1))
            .unwrap()
            .pane_size = PaneSize::Half;
        manager.remove_window(&Window::Terminal(1));
        assert_eq!(
            manager.window_stack,
            vec![Window::Terminal(0), Window::Terminal(2)]
        );
        assert_eq!(
            manager.focused_window,
            Some(Window::Terminal(2)),
            "focus takes the closed window's place, not the front of the stack"
        );
        assert!(!manager.window_states.contains_key(&Window::Terminal(1)));
    }

    fn opened_from_terminal_1() -> PaneManager {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        manager.relayout(size(80, 24));
        manager.focused_window = Some(Window::Terminal(1));
        manager.push_window(Window::Terminal(9), Side::After);
        manager.set_focus(Window::Terminal(9));
        manager
    }

    #[test]
    fn closing_an_opened_window_returns_to_the_pane_it_was_opened_from() {
        let mut manager = opened_from_terminal_1();

        manager.remove_window(&Window::Terminal(9));

        assert_eq!(manager.focused_window, Some(Window::Terminal(1)));
    }

    #[test]
    fn closing_an_opened_window_after_moving_focus_elsewhere_follows_the_slot() {
        let mut manager = opened_from_terminal_1();
        manager.set_focus(Window::Terminal(0));
        manager.set_focus(Window::Terminal(9));

        manager.remove_window(&Window::Terminal(9));

        assert_eq!(manager.focused_window, Some(Window::Terminal(2)));
    }

    #[test]
    fn closing_an_unrelated_window_leaves_focus_alone() {
        let mut manager = opened_from_terminal_1();

        manager.remove_window(&Window::Terminal(0));

        assert_eq!(manager.focused_window, Some(Window::Terminal(9)));
    }

    #[test]
    fn closing_an_unrelated_window_keeps_the_return_for_the_opened_one() {
        let mut manager = opened_from_terminal_1();
        manager.remove_window(&Window::Terminal(0));

        manager.remove_window(&Window::Terminal(9));

        assert_eq!(manager.focused_window, Some(Window::Terminal(1)));
    }

    #[test]
    fn closing_an_opened_window_scrolls_back_to_the_pane_it_returns_to() {
        let mut manager = opened_from_terminal_1();

        manager.remove_window(&Window::Terminal(9));

        assert_eq!(manager.focused_window, Some(Window::Terminal(1)));
        assert_eq!(
            manager.view_start(),
            1,
            "the view shows the returned-to pane"
        );
    }

    #[test]
    fn closing_a_focused_window_by_the_slot_rule_scrolls_to_the_new_focus() {
        let stack: Vec<Window> = (0..8).map(Window::Terminal).collect();
        let mut manager = make_manager(&stack);
        manager.relayout(size(80, 24));
        manager.focused_window = Some(Window::Terminal(7));

        manager.remove_window(&Window::Terminal(7));

        assert_eq!(manager.focused_window, Some(Window::Terminal(6)));
        assert!(
            manager.view_start() > 0,
            "the view follows focus to the off-screen pane"
        );
    }

    #[test]
    fn closing_a_brought_window_returns_focus_to_where_it_was_brought() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        manager.relayout(size(80, 24));
        manager.focused_window = Some(Window::Terminal(0));
        manager.push_window(Window::Terminal(1), Side::After);
        manager.set_focus(Window::Terminal(1));

        manager.remove_window(&Window::Terminal(1));

        assert_eq!(manager.focused_window, Some(Window::Terminal(0)));
    }

    #[test]
    fn focusing_a_shown_window_does_not_make_closing_it_return_focus() {
        let stack = [
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ];
        let mut manager = make_manager(&stack);
        manager.relayout(size(200, 24));
        manager.focused_window = Some(Window::Terminal(0));
        manager.push_window(Window::Terminal(1), Side::After);
        manager.set_focus(Window::Terminal(1));

        assert_eq!(manager.window_stack, stack.to_vec());

        manager.remove_window(&Window::Terminal(1));

        assert_eq!(manager.focused_window, Some(Window::Terminal(2)));
    }

    #[test]
    fn closing_an_opened_window_that_is_not_focused_leaves_the_view_alone() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
            Window::Terminal(3),
        ]);
        manager.focused_window = Some(Window::Terminal(1));
        manager.push_window(Window::Terminal(9), Side::After);
        manager.focused_window = Some(Window::Terminal(0));
        manager.set_view_start(2);

        manager.remove_window(&Window::Terminal(9));

        assert_eq!(manager.focused_window, Some(Window::Terminal(0)));
        assert_eq!(manager.view_start(), 2);
    }

    #[test]
    fn sending_an_opened_window_to_the_back_forgets_where_it_came_from() {
        let mut manager = opened_from_terminal_1();
        manager.send_to_back(&Window::Terminal(9));
        manager.set_focus(Window::Terminal(9));

        manager.remove_window(&Window::Terminal(9));

        assert_eq!(manager.focused_window, Some(Window::Terminal(2)));
    }

    #[test]
    fn closing_the_pane_a_window_was_opened_from_forgets_it() {
        let mut manager = make_manager(&[Window::Terminal(0)]);
        manager.relayout(size(80, 24));
        manager.focused_window = Some(Window::Terminal(0));
        manager.push_window(Window::Terminal(1), Side::After);
        manager.set_focus(Window::Terminal(1));
        manager.push_window(Window::Terminal(2), Side::After);

        manager.remove_window(&Window::Terminal(1));

        assert_eq!(manager.focused_window, Some(Window::Terminal(2)));
        assert_eq!(manager.return_focus, None);
    }

    #[test]
    fn replacing_the_pane_a_window_was_opened_from_forgets_it() {
        let preview = Window::FilePreview(crate::loader::FileKey(1));
        let mut manager = make_manager(&[preview, Window::Terminal(0)]);
        manager.relayout(size(80, 24));
        manager.focused_window = Some(preview);
        manager.push_window(Window::Terminal(9), Side::After);
        manager.set_focus(Window::Terminal(9));

        manager.replace_window(&preview, Window::Terminal(5));
        manager.replace_window(&Window::Terminal(5), preview);
        manager.remove_window(&Window::Terminal(9));

        assert_eq!(manager.focused_window, Some(Window::Terminal(0)));
    }

    #[test]
    fn opening_after_the_last_column_appends_and_slides_the_view_to_it() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        set_all_pane_sizes(&mut manager, PaneSize::Full);
        manager.relayout(size(80, 24));
        manager.focused_window = Some(Window::Terminal(2));

        manager.push_window(Window::Terminal(9), Side::After);

        assert_eq!(manager.window_stack.last(), Some(&Window::Terminal(9)));
        assert_eq!(manager.view_start(), 3, "the view slides to the new pane");
    }

    /// With the view scrolled, the front of the stack is off screen: focus must fall on a
    /// pane the user can see.
    #[test]
    fn closing_the_last_window_refocuses_the_one_before_it() {
        let mut manager = make_manager(&[Window::Terminal(0), Window::Terminal(1)]);
        set_all_pane_sizes(&mut manager, PaneSize::Quarter);
        manager.focused_window = Some(Window::Terminal(1));
        manager.set_view_start(1);
        manager.relayout(size(80, 24));

        manager.remove_window(&Window::Terminal(1));

        assert_eq!(manager.focused_window, Some(Window::Terminal(0)));
        assert_eq!(
            manager.view_start(),
            0,
            "the view cannot stay past the stack"
        );
    }

    #[test]
    fn closing_a_window_before_the_view_keeps_it_on_the_same_window() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        set_all_pane_sizes(&mut manager, PaneSize::Full);
        manager.focused_window = Some(Window::Terminal(2));
        manager.set_view_start(2);
        manager.relayout(size(80, 24));

        manager.remove_window(&Window::Terminal(0));

        assert_eq!(manager.view_start(), 1);
        assert_eq!(manager.visible()[0].window, Window::Terminal(2));
    }

    #[test]
    fn send_to_back_moves_window_to_end() {
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            Window::Terminal(2),
        ]);
        manager.send_to_back(&Window::Terminal(0));
        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(1),
                Window::Terminal(2),
                Window::Terminal(0)
            ]
        );
    }

    #[test]
    fn send_to_back_refocuses_next_pane() {
        use crate::loader::FileKey;
        let mut manager = PaneManager::new();
        manager.push_window(Window::Terminal(1), Side::After);
        manager.push_window(Window::Terminal(2), Side::After);
        manager.push_window(Window::FilePreview(FileKey::default()), Side::After);
        // Set the stack directly: the test needs this exact order whatever
        // push_window chose.
        manager.window_stack = vec![
            Window::Terminal(1),
            Window::Terminal(2),
            Window::FilePreview(FileKey::default()),
        ];
        manager.focused_window = Some(Window::Terminal(2));

        manager.send_to_back(&Window::Terminal(2));

        assert_eq!(
            manager.window_stack,
            vec![
                Window::Terminal(1),
                Window::FilePreview(FileKey::default()),
                Window::Terminal(2)
            ]
        );
        assert_eq!(
            manager.focused_window,
            Some(Window::FilePreview(FileKey::default()))
        );
    }

    #[test]
    fn send_to_back_scrolls_to_the_pane_that_takes_the_focus() {
        let stack: Vec<Window> = (0..6).map(Window::Report).collect();
        let mut manager = make_manager(&stack);
        set_all_pane_sizes(&mut manager, PaneSize::Full);
        manager.relayout(size(200, 24));
        manager.focused_window = Some(Window::Report(5));
        manager.set_view_start(5);

        manager.send_to_back(&Window::Report(5));

        assert_eq!(manager.focused_window, Some(Window::Report(4)));
        assert!(
            manager.focused_slot().is_some(),
            "the new focus is on screen"
        );
    }

    #[test]
    fn layout_zero_surface_returns_empty() {
        let manager = make_manager(&[Window::Report(0), Window::GitLog(1)]);
        let slots = manager.layout(size(0, 0));
        assert!(slots.is_empty());
    }

    #[test]
    fn layout_narrow_surface_uses_one_column() {
        let mut manager = make_manager(&[Window::Report(0), Window::GitLog(1)]);
        set_all_pane_sizes(&mut manager, PaneSize::Half);
        let slots = manager.layout(size(80, 24));
        assert_eq!(slots.len(), 2);
        for slot in &slots {
            assert_eq!(
                slot.box_
                    .style_adjusted_bounds
                    .origin_pos
                    .col_index
                    .as_u16(),
                0
            );
        }
    }

    #[test]
    fn layout_column_count_rounds_to_the_nearest_target_width() {
        let columns_at = |width: u16| {
            let mut manager = make_manager(&[
                Window::Terminal(0),
                Window::Terminal(1),
                Window::Terminal(2),
            ]);
            set_all_pane_sizes(&mut manager, PaneSize::Full);
            let slots = manager.layout(size(width, 24));
            let mut origins: Vec<u16> = slots
                .iter()
                .map(|s| s.box_.style_adjusted_bounds.origin_pos.col_index.as_u16())
                .collect();
            origins.sort_unstable();
            origins.dedup();
            let widths: Vec<u16> = slots
                .iter()
                .map(|s| s.box_.style_adjusted_bounds.bounds_size.col_width.as_u16())
                .collect();
            (origins.len(), widths)
        };
        assert_eq!(columns_at(149).0, 1);
        assert_eq!(columns_at(150).0, 2);
        assert_eq!(columns_at(193).0, 2);
        assert_eq!(columns_at(249).0, 2);
        assert!(columns_at(193).1.iter().all(|w| *w == 96 || *w == 97));
    }

    #[test]
    fn layout_respects_max_panes() {
        let mut manager = PaneManager::new();
        for i in 0..20 {
            manager.push_window(Window::Terminal(i), Side::After);
            manager
                .window_states
                .get_mut(&Window::Terminal(i))
                .unwrap()
                .pane_size = PaneSize::Quarter;
        }
        let slots = manager.layout(size(400, 64));
        assert_eq!(slots.len(), MAX_PANES);
    }

    /// A terminal closing gives its preview back in the place it replaced, not after the
    /// focused column where `push_window` would open it.
    #[test]
    fn replacing_a_window_puts_it_back_in_its_place() {
        let preview = Window::FilePreview(crate::loader::FileKey(1));
        let mut manager = make_manager(&[
            Window::Terminal(0),
            Window::Terminal(1),
            preview,
            Window::Terminal(2),
        ]);
        manager.set_view_start(1);

        manager.replace_window(&Window::Terminal(1), preview);

        assert_eq!(
            manager.window_stack,
            vec![Window::Terminal(0), preview, Window::Terminal(2)],
            "the other terminal was the same window and is gone, the rest keep their order"
        );
        assert_eq!(manager.view_start(), 1);
    }

    /// Every pane draws the window and the box of its own slot, so a slot that is not its
    /// index in the view would draw one window into another's box. Holds for every way
    /// `layout` can wrap, truncate or stretch panes, at every position of the view.
    #[test]
    fn a_slot_is_its_index_in_the_view() {
        let mixes = [
            vec![PaneSize::Half; 16],
            vec![PaneSize::Quarter; 16],
            vec![PaneSize::Full; 16],
            vec![
                PaneSize::Half,
                PaneSize::Half,
                PaneSize::Half,
                PaneSize::Half,
                PaneSize::Quarter,
                PaneSize::Quarter,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Quarter,
                PaneSize::Quarter,
                PaneSize::Quarter,
                PaneSize::Quarter,
                PaneSize::Third,
                PaneSize::Third,
                PaneSize::Third,
                PaneSize::Third,
            ],
            vec![
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Full,
                PaneSize::Half,
            ],
        ];
        for count in 1..=crate::tui::pane_manager::MAX_PANES {
            for sizes in &mixes {
                for rows in 5u16..90 {
                    for cols in [80u16, 240, 400, 600] {
                        let mut manager = PaneManager::new();
                        for i in 0..count {
                            manager.push_window(Window::GitLog(15 - i), Side::After);
                        }
                        for i in 0..count {
                            let window = manager.window_stack[i];
                            manager.window_states.get_mut(&window).unwrap().pane_size = sizes[i];
                        }
                        let size = VPSize {
                            col_width: vp_width(cols),
                            row_height: vp_height(rows),
                        };
                        for view in [0, count / 2, count - 1] {
                            manager.set_view_start(view);
                            manager.relayout(size);
                            let view = manager.view_start();
                            assert!(view < count, "{cols}x{rows}, {count}");
                            assert!(!manager.visible().is_empty(), "{cols}x{rows}, {count}");
                            for (idx, slot) in manager.visible().iter().enumerate() {
                                assert_eq!(slot.slot, idx, "{cols}x{rows}, {count} panes");
                                assert_eq!(manager.slot_window(idx), Some(slot.window));
                                assert_eq!(manager.window_stack[view + idx], slot.window);
                            }
                        }
                    }
                }
            }
        }
    }

    /// The visible panes fill the surface at every position of the view: the last pane of each
    /// column reaches the bottom row, so no window is left with a box a column short.
    #[test]
    fn every_visible_column_reaches_the_bottom_of_the_surface() {
        let mixes = [
            vec![PaneSize::Half; 16],
            vec![PaneSize::Quarter; 16],
            vec![PaneSize::Third; 16],
            vec![
                PaneSize::Half,
                PaneSize::Quarter,
                PaneSize::Full,
                PaneSize::Third,
                PaneSize::Half,
                PaneSize::Quarter,
                PaneSize::Third,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Quarter,
                PaneSize::Third,
                PaneSize::Full,
                PaneSize::Half,
                PaneSize::Quarter,
                PaneSize::Third,
                PaneSize::Full,
            ],
        ];
        for count in 1..=crate::tui::pane_manager::MAX_PANES {
            for sizes in &mixes {
                for rows in 5u16..90 {
                    for cols in [80u16, 170, 250, 400] {
                        let mut manager = PaneManager::new();
                        for i in 0..count {
                            manager.push_window(Window::GitLog(15 - i), Side::After);
                        }
                        for i in 0..count {
                            let window = manager.window_stack[i];
                            manager.window_states.get_mut(&window).unwrap().pane_size = sizes[i];
                        }
                        let size = VPSize {
                            col_width: vp_width(cols),
                            row_height: vp_height(rows),
                        };
                        for view in [0, count / 2, count - 1] {
                            manager.set_view_start(view);
                            manager.relayout(size);
                            let view = manager.view_start();
                            // A column is a run of slots starting in the same cell column.
                            let mut bottoms: Vec<(u16, u16)> = Vec::new();
                            for slot in manager.visible() {
                                let bounds = slot.box_.style_adjusted_bounds;
                                let col = bounds.origin_pos.col_index.as_u16();
                                let bottom = bounds.origin_pos.row_index.as_u16()
                                    + bounds.bounds_size.row_height.as_u16();
                                match bottoms.last_mut() {
                                    Some((c, b)) if *c == col => *b = bottom,
                                    _ => bottoms.push((col, bottom)),
                                }
                            }
                            for (col, bottom) in bottoms {
                                assert_eq!(
                                    bottom, rows,
                                    "{cols}x{rows}, {count} panes, view {view}, column {col}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// A column too tall for `MAX_PANES` is not rendered at all rather than cut: a cut column
    /// would leave panes on screen with nothing drawn in their boxes.
    #[test]
    fn a_column_is_rendered_whole_or_not_at_all() {
        let mut manager = PaneManager::new();
        for i in 0..18 {
            manager.push_window(Window::Terminal(i), Side::After);
            manager
                .window_states
                .get_mut(&Window::Terminal(i))
                .unwrap()
                .pane_size = PaneSize::Third;
        }
        // Six columns of three thirds: five fit in `MAX_PANES`, the sixth does not.
        let slots = manager.layout(size(600, 24));
        assert_eq!(slots.len(), MAX_PANES - 1);
        let mut columns: Vec<u16> = slots
            .iter()
            .map(|s| s.box_.style_adjusted_bounds.origin_pos.col_index.as_u16())
            .collect();
        columns.dedup();
        assert_eq!(columns.len(), 5, "five whole columns of three");
        assert!(
            manager.window_stack.len() > slots.len(),
            "the rest of the stack stays open behind the view"
        );
    }

    /// `reveal` counts the columns a view draws from the view it lands on, not from the one it
    /// leaves: quarter columns on the right fill `MAX_PANES` in fewer columns than full ones on
    /// the left, so the target column must still be drawn once the view has moved.
    #[test]
    fn reveal_draws_its_target_when_max_panes_shortens_the_new_view() {
        let stack: Vec<Window> = (0..30).map(Window::Terminal).collect();
        let mut manager = make_manager(&stack);
        set_all_pane_sizes(&mut manager, PaneSize::Quarter);
        for window in &stack[..2] {
            manager.window_states.get_mut(window).unwrap().pane_size = PaneSize::Full;
        }
        manager.relayout(size(500, 40));
        assert_eq!(manager.view_start(), 0);

        manager.reveal(18);

        let (first, end) = manager.drawn_range(manager.view_start()).unwrap();
        assert!(
            first <= 18 && 18 < end,
            "the view at {} draws {first}..{end}",
            manager.view_start()
        );
        assert_eq!(manager.view_start(), 6, "the smallest scroll that draws it");
    }

    /// `MAX_PANES` can leave the column focus is in out of a frame near the end of a long
    /// stack: the view then moves to the nearest column that does show it, rather than focus
    /// leaving the frame as it did before the view could scroll.
    #[test]
    fn focus_stays_on_screen_when_max_panes_hides_its_column() {
        let stack: Vec<Window> = (0..30).map(Window::Terminal).collect();
        let mut manager = make_manager(&stack);
        set_all_pane_sizes(&mut manager, PaneSize::Quarter);
        manager.focused_window = Some(Window::Terminal(25));
        manager.set_view_start(26);

        manager.relayout(size(100, 40));

        let shown: Vec<Window> = manager.visible().iter().map(|s| s.window).collect();
        assert!(
            shown.contains(&Window::Terminal(25)),
            "the focused window is on screen: {shown:?}"
        );
        assert_eq!(
            manager.view_start(),
            24,
            "the nearest column the frame can draw that holds it"
        );
    }
}
