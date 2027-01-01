//! The changes of one commit, or of several, in a window of its own: a diff is long and
//! wide, and the log above it keeps the room it needs to stay readable.
//!
//! `<` and `>` swallow the diff window just before or after in the stack: this window then
//! shows everything both did (`DiffTarget::join`), and the neighbour closes. `r` reads the
//! diff the other way. Both change what the window is keyed by, so they replace the window in
//! its slot, and its folds and search, which name the old diff, are dropped.
//!
//! `l` opens the git log at the newest commit of the diff, `L` the same before this window.
//!
//! A line longer than the pane wraps rather than being cut, so nothing of a change is out
//! of reach, and the window scrolls a row of its list (a diff line or a file header) at a
//! time rather than a screen row, which a wrapped line would make ambiguous.
//!
//! `s` shows the old lines beside the new ones, in a window over two columns: half a column
//! would wrap too many lines. The window's state keeps the choice, and the view follows what
//! the surface allows (`PaneManager::span`), so a terminal too narrow shows the diff unified
//! until it widens.
//!
//! `/` and `?` search the changes by regular expression, `n` and `N` step between the
//! matches. The match positions are found per diff line and cut at the wrap points when
//! they are painted, so a match spanning a wrap shows whole on both of its rows. The walk is
//! in diff line order, so side by side it goes down the old lines of a change and then down
//! the new ones.
//!
//! Each file can be folded down to its header. The window paints and scrolls a list of
//! visible rows built from the files and the folds, so its scroll position is a row of that
//! list, not a diff line. Files a reader seldom reads line by line start folded: lockfiles,
//! the knowledge base and deleted files (in a reversed range, added ones; in a comparison
//! of two branches, neither). Up and Down step between the file headers, since a diff is
//! read file by file; Shift+Up/Down keep scrolling by one row, as everywhere. Space opens
//! the list of the files (`modal::diff_file_picker`), and the title bar counts the lines
//! the whole diff adds and removes.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::sync::Arc;

pub struct CommitDiffPaneComponent {
    id: FlexBoxId,
    /// What each screen row of the last frame showed, for the clicks that land on it: a
    /// wrapped line spans several screen rows, so a screen row is not a list row.
    hits: Vec<crate::tui::panes::diff_view::DiffRow>,
    content_origin: (usize, usize),
    content_width: usize,
}

impl CommitDiffPaneComponent {
    pub fn new(id: FlexBoxId) -> Self {
        Self {
            id,
            hits: Vec::new(),
            content_origin: (0, 0),
            content_width: 0,
        }
    }

    fn active_diff(
        &self,
        state: &crate::tui::state::AppState,
    ) -> Option<crate::git::diff::DiffTarget> {
        use crate::tui::pane_manager::Window;
        let slot = crate::tui::pane_component::pane_slot(self.id)?;
        match state.pane_manager.slot_window(slot)? {
            Window::CommitDiff(id) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn title(
        state: &crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
    ) -> String {
        use crate::git::diff::DiffTarget;
        use crate::tui::state::CommitLoad;
        if let Some(notice) = Self::shown_notice(state, id) {
            return notice.to_string();
        }
        let ready = match state.commit_diffs.get(id) {
            Some(CommitLoad::Ready(diff)) => Some(diff),
            _ => None,
        };
        let summary = ready
            .and_then(|diff| diff.summary.as_deref())
            .filter(|summary| !summary.is_empty());
        let mut title = id.label();
        match id {
            DiffTarget::Range {
                first,
                last,
                reversed,
            } if first == last => {
                if reversed {
                    title.push_str(" (reversed)");
                }
                if let Some(subject) = summary {
                    title.push_str(&format!(" {subject}"));
                }
            }
            DiffTarget::Range { reversed, .. } => {
                let notes: Vec<&str> = summary
                    .into_iter()
                    .chain(reversed.then_some("reversed"))
                    .collect();
                if !notes.is_empty() {
                    title.push_str(&format!(" ({})", notes.join(", ")));
                }
            }
            DiffTarget::Compare { .. } => {}
        }
        if let Some(path) = ready.and_then(|diff| Self::current_path(state, id, diff)) {
            title.push_str(&format!(" - {path}"));
        }
        if let Some(search) = state
            .diff_searches
            .get(&id)
            .and_then(|state| state.search.as_ref())
        {
            title.push_str(&format!(" - /{}", search.pattern));
        }
        title
    }

    /// The file Left and Right act on, named in the title because its header may be
    /// scrolled off. Read-only: the title is built from a shared state, so it names none
    /// until a frame has seeded the folds.
    fn current_path<'a>(
        state: &crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
        diff: &'a crate::git::diff::CommitDiff,
    ) -> Option<&'a str> {
        use crate::tui::pane_manager::Window;
        let view = state.diff_views.get(&id)?;
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        crate::tui::panes::diff_view::file_at(view.rows(), scroll)
            .map(|file| diff.files[file].path.as_str())
    }

    /// `None` with nothing to count: a diff still loading, an empty one, or one of binary
    /// files only.
    fn title_total(
        state: &crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
    ) -> Option<String> {
        use crate::tui::state::CommitLoad;
        let Some(CommitLoad::Ready(diff)) = state.commit_diffs.get(id) else {
            return None;
        };
        match crate::tui::panes::diff_view::total_counts(&diff.files) {
            (0, 0) => None,
            (added, removed) => Some(format!("+{added} -{removed}")),
        }
    }

    /// Opens the diff window of `id` — a new one, or the one already open on that diff —
    /// and starts its load. `subject` is the commit's, when the caller knows it.
    pub(crate) fn open(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: crate::git::diff::DiffTarget,
        subject: Option<String>,
    ) {
        use crate::tui::pane_manager::Window;
        Self::load(state, main_tx, id, subject);
        crate::tui::focus::focus_window(state, Window::CommitDiff(id));
    }

    /// Starts loading the diff of `id` unless it is loaded or loading already.
    pub(crate) fn load(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: crate::git::diff::DiffTarget,
        subject: Option<String>,
    ) {
        use crate::signal::AppSignal;
        if !state.commit_diffs.begin(id) {
            return;
        }
        crate::tui::state::spawn_repo_job(
            state.repo.clone(),
            main_tx,
            move |repo| crate::git::diff::load_diff(repo, id, subject).map(Arc::new),
            move |result| AppSignal::CommitDiffLoaded { id, result },
        );
    }

    /// The search error or refusal the title bar shows instead of the diff's name, the last
    /// one to come, while it is fresh.
    fn shown_notice(
        state: &crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
    ) -> Option<&str> {
        let error = state
            .diff_searches
            .get(&id)
            .and_then(|search| search.error.as_ref());
        [error, state.diff_notices.get(&id)]
            .into_iter()
            .flatten()
            .max_by_key(|notice| notice.at)
            .and_then(crate::tui::notice::Notice::live)
    }

    fn refuse(
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        id: crate::git::diff::DiffTarget,
        reason: &str,
    ) {
        use crate::tui::notice::Notice;
        // Git's own errors can take several lines, and a title is one.
        let reason = reason.lines().collect::<Vec<_>>().join(" ");
        global_data
            .state
            .diff_notices
            .insert(id, Notice::new(reason));
        crate::tui::notice::redraw_after(
            &global_data.main_thread_channel_sender,
            crate::tui::notice::SHOWN_FOR,
        );
    }

    fn swallow(
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        id: crate::git::diff::DiffTarget,
        side: crate::tui::pane_manager::Side,
    ) {
        use crate::git::diff::DiffTarget;
        use crate::tui::pane_manager::Side;
        use crate::tui::pane_manager::Window;
        let stack = &global_data.state.pane_manager.window_stack;
        let pos = stack
            .iter()
            .position(|window| *window == Window::CommitDiff(id));
        let beside = pos.and_then(|pos| match side {
            Side::Before => pos.checked_sub(1),
            Side::After => pos.checked_add(1),
        });
        let Some(Window::CommitDiff(neighbour)) = beside.and_then(|pos| stack.get(pos)).copied()
        else {
            let reason = match side {
                Side::Before => "no diff window before this one",
                Side::After => "no diff window after this one",
            };
            Self::refuse(global_data, id, reason);
            return;
        };
        let (left, right) = match side {
            Side::Before => (neighbour, id),
            Side::After => (id, neighbour),
        };
        let joined = match &global_data.state.repo {
            Some(repo) => DiffTarget::join(repo, &global_data.state.root, left, right),
            None => Err("open repository: not a git repository".to_string()),
        };
        match joined {
            Ok(joined) => {
                Self::retarget(global_data, id, joined);
                // The neighbour already showed the joined diff: its window took this slot.
                if joined != neighbour {
                    crate::tui::focus::close_window(
                        &mut global_data.state,
                        Window::CommitDiff(neighbour),
                    );
                }
            }
            Err(reason) => Self::refuse(global_data, id, &reason),
        }
    }

    fn open_log(
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        id: crate::git::diff::DiffTarget,
        side: crate::tui::pane_manager::Side,
    ) {
        use crate::tui::pane_manager::Side;
        use crate::tui::panes::git_log::GitLogPaneComponent;
        let commit = hex::encode(id.newest());
        let main_tx = global_data.main_thread_channel_sender.clone();
        let open = |state: &mut crate::tui::state::AppState| {
            GitLogPaneComponent::open_log_at_commit(state, main_tx, commit);
        };
        match side {
            Side::After => open(&mut global_data.state),
            Side::Before => crate::tui::focus::open_before(&mut global_data.state, open),
        }
    }

    /// Shows `new` in the window of `id`. A window already open on `new` moves here and keeps
    /// its scroll, a position in that very diff; the scroll of `id` means nothing in it. Its
    /// height and width are those of `id`, whose slot it takes: the pane being read must not
    /// resize.
    fn retarget(
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        id: crate::git::diff::DiffTarget,
        new: crate::git::diff::DiffTarget,
    ) {
        use crate::tui::pane_manager::Window;
        let state = &mut global_data.state;
        state.diff_notices.remove(&id);
        if new == id {
            return;
        }
        let old = Window::CommitDiff(id);
        let window = Window::CommitDiff(new);
        let was_open = state.pane_manager.window_stack.contains(&window);
        let states = &mut state.pane_manager.window_states;
        let taken = states.entry(old).or_default();
        let (pane_size, wide) = (taken.pane_size, taken.wide);
        let view_before_wide = taken.view_before_wide;
        state.pane_manager.replace_window(&old, window);
        let moved = state.pane_manager.window_states.entry(window).or_default();
        (moved.pane_size, moved.wide) = (pane_size, wide);
        moved.view_before_wide = view_before_wide;
        if !was_open {
            state.pane_manager.scroll_mut(&window).offset = 0;
        }
        crate::tui::panes::git_log::list::prune_commit_caches(state);
        Self::load(
            state,
            global_data.main_thread_channel_sender.clone(),
            new,
            None,
        );
        state.mark_session_dirty();
    }

    /// What the window's `/` and `?` work with, kept in `AppState::diff_searches`.
    fn search_mut(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
    ) -> &mut crate::tui::search_bar::SearchBar {
        state.diff_searches.entry(id).or_default()
    }

    /// Toggles what is on screen, not the stored choice: a side-by-side diff that a neighbour
    /// left one column shows unified, and `s` there asks for both columns. The stored choice
    /// stays when the surface has no second column: a change would show nothing now and
    /// surprise once the terminal widens.
    fn toggle_side_by_side(
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        id: crate::git::diff::DiffTarget,
    ) {
        use crate::tui::pane_manager::Window;
        let state = &mut global_data.state;
        if state.pane_manager.surface_column_count() < 2 {
            Self::refuse(
                global_data,
                id,
                "side by side needs a terminal at least 150 columns wide",
            );
            return;
        }
        let window = Window::CommitDiff(id);
        let wide = state.pane_manager.shown_wide(&window);
        state.pane_manager.set_wide(&window, !wide);
        state.mark_session_dirty();
    }

    /// The loaded diff of `id`, with its folds seeded on the first look and its rows listed
    /// for the mode that applies now. Every key and the frame come through here, so neither
    /// acts on the rows of the other mode after a toggle, a resize or a move of the focus.
    pub(crate) fn view(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
    ) -> Option<Arc<crate::git::diff::CommitDiff>> {
        use crate::git::diff::DiffTarget;
        use crate::git::diff::FileStatus;
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::diff_view::DiffMode;
        use crate::tui::panes::diff_view::DiffViewState;
        use crate::tui::state::CommitLoad;
        let diff = match state.commit_diffs.get(id) {
            Some(CommitLoad::Ready(diff)) => Arc::clone(diff),
            _ => return None,
        };
        let going_away = match id {
            DiffTarget::Range { reversed: true, .. } => Some(FileStatus::Added),
            DiffTarget::Range {
                reversed: false, ..
            } => Some(FileStatus::Deleted),
            DiffTarget::Compare { .. } => None,
        };
        let window = Window::CommitDiff(id);
        let mode = if state.pane_manager.shown_wide(&window) {
            DiffMode::SideBySide
        } else {
            DiffMode::Unified
        };
        let scroll = state.pane_manager.scroll(&window);
        let moved = state
            .diff_views
            .entry(id)
            .or_insert_with(|| DiffViewState::new(&diff, going_away, mode))
            .set_mode(&diff, mode, scroll.offset, scroll.page_size.max(1));
        if let Some(row) = moved {
            Self::scroll_to_row(state, id, row);
        }
        Some(diff)
    }

    fn seeded_view(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
    ) -> Option<&crate::tui::panes::diff_view::DiffViewState> {
        Self::view(state, id)?;
        state.diff_views.get(&id)
    }

    /// The extent is set here, not left to the next frame: a fold that just opened made the
    /// list longer than the last frame knew.
    fn scroll_to_row(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
        row: usize,
    ) {
        use crate::tui::pane_manager::Window;
        let window = Window::CommitDiff(id);
        let page = state.pane_manager.scroll(&window).page_size.max(1);
        let Some(view) = state.diff_views.get(&id) else {
            return;
        };
        let extent = crate::tui::panes::diff_view::diff_extent(view.rows(), page);
        state.pane_manager.scroll_mut(&window).scroll_max = extent;
        state.pane_manager.scroll_mut(&window).scroll_to(row);
    }

    fn set_folded(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
        file: usize,
        folded: bool,
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::diff_view::DiffRow;
        let Some(diff) = Self::view(state, id) else {
            return;
        };
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        let Some(view) = state.diff_views.get_mut(&id) else {
            return;
        };
        let anchor = view.rows().get(scroll).copied();
        let hidden_in = crate::tui::panes::diff_view::file_at(view.rows(), scroll);
        if !view.set_folded(&diff, file, folded) {
            return;
        }
        let after = view.rows();
        let target = anchor
            .and_then(|anchor| after.iter().position(|row| *row == anchor))
            .or_else(|| {
                let header = DiffRow::Header(hidden_in?);
                after.iter().position(|row| *row == header)
            })
            .unwrap_or(scroll);
        Self::scroll_to_row(state, id, target);
    }

    fn toggle_file(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
        file: usize,
    ) {
        let Some(folded) = Self::seeded_view(state, id).map(|view| view.is_folded(file)) else {
            return;
        };
        Self::set_folded(state, id, file, !folded);
    }

    /// Unfolds `file`, when the line is in one, and scrolls the row that shows diff line
    /// `line` to the top.
    pub(crate) fn reveal(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
        file: Option<usize>,
        line: usize,
    ) {
        use crate::tui::pane_manager::Window;
        if let Some(file) = file {
            Self::set_folded(state, id, file, false);
        }
        let Some(diff) = Self::view(state, id) else {
            return;
        };
        let Some(row) = state.diff_views.get(&id).and_then(|view| {
            crate::tui::panes::diff_view::row_of_line(view.rows(), &diff.files, line)
        }) else {
            return;
        };
        Self::scroll_to_row(state, id, row);
        let reached = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        if let Some(view) = state.diff_views.get_mut(&id) {
            view.set_anchor(reached, line);
        }
    }

    /// Steps to the next or previous file header. `false` when the diff is not
    /// there yet, or when Down has no header left below: the key then scrolls a row, so the
    /// last file can still be read.
    fn step_file(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
        forward: bool,
    ) -> bool {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::diff_view::DiffRow;
        if Self::view(state, id).is_none() {
            return false;
        }
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        let Some(view) = state.diff_views.get(&id) else {
            return false;
        };
        let rows = view.rows();
        let is_stop = |row: &DiffRow| matches!(row, DiffRow::Header(_));
        let target = if forward {
            rows.iter()
                .enumerate()
                .skip(scroll.saturating_add(1))
                .find(|(_, row)| is_stop(row))
                .map(|(index, _)| index)
        } else {
            Some(rows.iter().take(scroll).rposition(is_stop).unwrap_or(0))
        };
        let Some(target) = target else {
            return false;
        };
        Self::scroll_to_row(state, id, target);
        true
    }

    /// Whether the status bar owes the fold keys and Space: they act only where there is a
    /// file, in a diff whose load came back.
    pub(crate) fn folds_apply(
        state: &crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
    ) -> bool {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::CommitLoad;
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        matches!(state.commit_diffs.get(id), Some(CommitLoad::Ready(_)))
            && state.diff_views.get(&id).is_some_and(|view| {
                crate::tui::panes::diff_view::file_at(view.rows(), scroll).is_some()
            })
    }

    fn fold_current(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
        folded: bool,
    ) {
        use crate::tui::pane_manager::Window;
        if Self::view(state, id).is_none() {
            return;
        }
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        let Some(file) = state
            .diff_views
            .get(&id)
            .and_then(|view| crate::tui::panes::diff_view::file_at(view.rows(), scroll))
        else {
            return;
        };
        Self::set_folded(state, id, file, folded);
    }

    pub(crate) fn handle_mouse(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        mouse: MouseInput,
        id: crate::git::diff::DiffTarget,
    ) -> bool {
        use crate::tui::panes::diff_view::DiffRow;
        if !matches!(mouse.kind, MouseInputKind::MouseDown(Button::Left)) {
            return false;
        }
        let row = mouse.pos.row_index.as_usize();
        let col = mouse.pos.col_index.as_usize();
        let (origin_row, origin_col) = self.content_origin;
        if row < origin_row || col < origin_col || col >= origin_col + self.content_width {
            return false;
        }
        let state = &mut global_data.state;
        match self.hits.get(row - origin_row) {
            Some(DiffRow::Header(file)) => {
                Self::toggle_file(state, id, *file);
                true
            }
            _ => false,
        }
    }
}

/// Paints `text` centered on the pane's first row, its stripe filling every row.
fn paint_centered(
    render_ops: &mut RenderOpIRVec,
    origin: VPPos,
    pane_width: usize,
    total_rows: usize,
    text: &str,
    fg: crate::tui::theme::Color,
    bg: crate::tui::theme::Color,
) {
    let bg_style = fg.on(bg);
    for row in 0..total_rows {
        crate::tui::widgets::text_row::paint_row(
            render_ops,
            origin,
            row,
            pane_width,
            bg_style,
            &[],
        );
    }
    if total_rows == 0 {
        return;
    }
    let pad = pane_width.saturating_sub(crate::tui::widgets::text_layout::display_width(text)) / 2;
    crate::tui::widgets::text_row::paint_runs(
        render_ops,
        origin,
        0,
        pad,
        [(text, bg_style)],
        pane_width,
    );
}

impl CommitDiffPaneComponent {
    pub(crate) fn render_title_row(
        &self,
        ops: &mut RenderOpIRVec,
        pane_box: &FlexBox,
        focused: bool,
        state: &mut crate::tui::state::AppState,
    ) -> usize {
        let theme = &state.theme;
        let Some(id) = self.active_diff(state) else {
            return 0;
        };
        if let Some(entry) = state.diff_searches.get_mut(&id)
            && entry.input.is_some()
        {
            let prompt = entry.prompt();
            let input = entry.input.as_mut().expect("just checked");
            return crate::tui::widgets::title_row::render_input_title(
                ops,
                pane_box,
                input,
                prompt,
                focused,
                crate::tui::widgets::title_row::BarColors::in_pane(focused, theme),
                1,
            );
        }
        crate::tui::widgets::title_row::render_pane_title(
            ops,
            pane_box,
            &Self::title(state, id),
            Self::title_total(state, id).as_deref(),
            false,
            theme,
            focused,
        );
        1
    }
}

impl Component<crate::tui::state::AppState, crate::signal::AppSignal> for CommitDiffPaneComponent {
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
        use crate::tui::pane_manager::Side;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::SearchDirection;
        throws_with_return!({
            let Some(id) = self.active_diff(&global_data.state) else {
                return Ok(EventPropagation::Propagate);
            };
            let window = Window::CommitDiff(id);
            let state = &mut global_data.state;

            // The search input takes every key while it is open, `n` and `?` included: they
            // are text being typed into a pattern, not the keys that run it.
            if state
                .diff_searches
                .get(&id)
                .is_some_and(|search| search.input.is_some())
            {
                use crate::tui::search_bar::BarKey;
                let bar = Self::search_mut(state, id);
                if bar.handle_key(&input_event) == BarKey::Commit {
                    if let Some(direction) = bar.commit() {
                        Self::goto_match(state, id, direction);
                    }
                    Self::repaint_when_error_expires(global_data, id);
                }
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character(c @ ('/' | '?')),
            }) = input_event
            {
                Self::search_mut(state, id).open(match c {
                    '?' => SearchDirection::Backward,
                    _ => SearchDirection::Forward,
                });
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character(c @ ('n' | 'N')),
            }) = input_event
                && let Some(direction) = state
                    .diff_searches
                    .get(&id)
                    .and_then(|stored| stored.search.as_ref())
                    .map(|search| search.direction)
            {
                let direction = if c == 'n' {
                    direction
                } else {
                    direction.reversed()
                };
                Self::goto_match(state, id, direction);
                Self::repaint_when_error_expires(global_data, id);
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) = input_event
                && state
                    .diff_searches
                    .get(&id)
                    .is_some_and(|search| search.search.is_some())
            {
                state.diff_searches.remove(&id);
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Backspace),
            }) = input_event
            {
                crate::tui::focus::send_to_back(state, window);
                return Ok(EventPropagation::ConsumedRender);
            }

            match input_event {
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::SpecialKey(SpecialKey::Down),
                }) => {
                    if Self::step_file(state, id, true) {
                        return Ok(EventPropagation::ConsumedRender);
                    }
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::SpecialKey(SpecialKey::Up),
                }) => {
                    if Self::step_file(state, id, false) {
                        return Ok(EventPropagation::ConsumedRender);
                    }
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character(' '),
                }) => {
                    crate::tui::modal::diff_file_picker::open(state, id);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::SpecialKey(key @ (SpecialKey::Left | SpecialKey::Right)),
                }) => {
                    Self::fold_current(state, id, key == SpecialKey::Left);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character(c @ ('<' | '>')),
                }) => {
                    let side = if c == '<' { Side::Before } else { Side::After };
                    Self::swallow(global_data, id, side);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character('s'),
                }) => {
                    Self::toggle_side_by_side(global_data, id);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character('r'),
                }) => {
                    Self::retarget(global_data, id, id.reversed());
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character(c @ ('l' | 'L')),
                }) => {
                    let side = if c == 'l' { Side::After } else { Side::Before };
                    Self::open_log(global_data, id, side);
                    return Ok(EventPropagation::ConsumedRender);
                }
                _ => {}
            }

            // The pane's page size is the rows of its list the last frame painted, plus the
            // blank rows under its end, so the shared paging keys already move by one page.
            let consumed = state.pane_manager.scroll_for_input(&window, &input_event);
            if consumed {
                EventPropagation::ConsumedRender
            } else {
                EventPropagation::Propagate
            }
        });
    }

    fn render(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        current_box: FlexBox,
        _surface_bounds: VPBoundingBox,
        _has_focus: &mut HasFocus,
    ) -> CommonResult {
        use crate::tui::pane_manager::Window;
        throws!({
            let origin = current_box.style_adjusted_bounds.origin_pos;
            let bounds = current_box.style_adjusted_bounds.bounds_size;
            let total_rows = bounds.row_height.as_usize();
            let pane_width = bounds.col_width.as_usize();

            let Some(id) = self.active_diff(&global_data.state) else {
                return Ok(());
            };
            let window = Window::CommitDiff(id);
            let state = &mut global_data.state;

            use crate::tui::state::CommitLoad;
            let error = match state.commit_diffs.get(id) {
                Some(CommitLoad::Failed(error)) => Some(error.clone()),
                _ => None,
            };
            let diff = Self::view(state, id);
            self.content_origin = (origin.row_index.as_usize(), origin.col_index.as_usize());
            self.content_width = pane_width;
            self.hits.clear();
            state.pane_manager.scroll_mut(&window).clamp();
            let scroll = state.pane_manager.scroll(&window).offset;

            let pane_bg = state.theme.ui.background;
            let mut render_ops = RenderOpIRVec::new();
            let (painted, shown) = match (&diff, &error) {
                (_, Some(err)) if err.is_empty() => {
                    paint_centered(
                        &mut render_ops,
                        origin,
                        pane_width,
                        total_rows,
                        "Loading diff…",
                        state.theme.ui.text,
                        pane_bg,
                    );
                    (0, 0)
                }
                (_, Some(err)) => {
                    paint_centered(
                        &mut render_ops,
                        origin,
                        pane_width,
                        total_rows,
                        &format!("error: {err}"),
                        state.theme.ui.error,
                        pane_bg,
                    );
                    (0, 0)
                }
                (None, _) => {
                    paint_centered(
                        &mut render_ops,
                        origin,
                        pane_width,
                        total_rows,
                        "Loading diff…",
                        state.theme.ui.text,
                        pane_bg,
                    );
                    (0, 0)
                }
                (Some(diff), _) if diff.lines.is_empty() => {
                    paint_centered(
                        &mut render_ops,
                        origin,
                        pane_width,
                        total_rows,
                        "(no diff)",
                        state.theme.ui.text,
                        pane_bg,
                    );
                    (0, 0)
                }
                (Some(diff), _) => {
                    let search = state.diff_searches.get(&id).and_then(|s| s.search.as_ref());
                    let view = state.diff_views.get(&id).expect("seeded by `view`");
                    let frame = crate::tui::panes::diff_view::paint_diff(
                        &mut render_ops,
                        &state.theme,
                        origin,
                        total_rows,
                        pane_width,
                        &crate::tui::panes::diff_view::DiffView {
                            lines: &diff.lines,
                            files: &diff.files,
                            rows: view.rows(),
                            collapsed: view.collapsed(),
                            search,
                            scroll,
                        },
                    );
                    self.hits = frame.hits;
                    (frame.page, frame.shown)
                }
            };
            // A page is the list rows painted and the blank rows under its end, not the
            // screen rows: a wrapped line is one row of the list however many it takes, and
            // paging by screen rows would skip diff lines.
            let page_size = painted.max(1);
            let scroll_max = state.diff_views.get_mut(&id).map_or(0, |view| {
                view.set_shown(shown);
                crate::tui::panes::diff_view::diff_extent(view.rows(), page_size)
            });
            *state.pane_manager.scroll_mut(&window) = crate::tui::widgets::scrollbar::Scroll {
                offset: scroll,
                page_size,
                scroll_max,
            };

            global_data.pipeline.push(ZOrder::Normal, render_ops);
        });
    }
}

impl CommitDiffPaneComponent {
    /// Asks for the frame that turns a search error off the title bar once its time is up.
    fn repaint_when_error_expires(
        global_data: &GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        id: crate::git::diff::DiffTarget,
    ) {
        if global_data
            .state
            .diff_searches
            .get(&id)
            .is_none_or(|search| search.error.is_none())
        {
            return;
        }
        crate::tui::notice::redraw_after(
            &global_data.main_thread_channel_sender,
            crate::tui::notice::SHOWN_FOR,
        );
    }
}

impl CommitDiffPaneComponent {
    /// Moves the active search of `id` to the next match in `direction`, wrapping, and
    /// scrolls that diff line to the top of the window, opening the file it is in: a match
    /// in a folded file is still a match.
    fn goto_match(
        state: &mut crate::tui::state::AppState,
        id: crate::git::diff::DiffTarget,
        direction: crate::tui::state::SearchDirection,
    ) {
        use crate::tui::pane_manager::Window;
        let Some(diff) = Self::view(state, id) else {
            return;
        };
        let lines = Arc::clone(&diff.lines);
        let window = Window::CommitDiff(id);
        let scroll = state.pane_manager.scroll(&window).offset;
        // A match the reader has scrolled away from is not where `n` goes on from: it
        // looks ahead of the view instead, as less and vim do.
        let current_in_view = state
            .diff_searches
            .get(&id)
            .and_then(|stored| stored.search.as_ref())
            .and_then(|search| search.current)
            .is_some_and(|(line, _)| {
                state.diff_views.get(&id).is_some_and(|view| {
                    crate::tui::panes::diff_view::row_of_line(view.rows(), &diff.files, line)
                        .is_some_and(|row| (scroll..scroll + view.shown()).contains(&row))
                })
            });
        if !current_in_view
            && let Some(search) = state
                .diff_searches
                .get_mut(&id)
                .and_then(|stored| stored.search.as_mut())
        {
            search.current = None;
        }
        let Some(search) = state
            .diff_searches
            .get(&id)
            .and_then(|stored| stored.search.as_ref())
        else {
            return;
        };
        let matches = crate::tui::panes::diff_view::diff_matches(&lines, search);
        if matches.is_empty() {
            Self::search_mut(state, id).error = Some(crate::tui::notice::Notice::new("no matches"));
            if let Some(search) = state
                .diff_searches
                .get_mut(&id)
                .and_then(|stored| stored.search.as_mut())
            {
                search.current = None;
            }
            return;
        }
        let next = if search.current.is_some() {
            search
                .step(&matches, 0, direction)
                .map(|(line, start, _)| (line, start))
        } else {
            let Some(view) = state.diff_views.get(&id) else {
                return;
            };
            let placed = crate::tui::panes::diff_view::matches_by_row(
                view.rows(),
                &diff.files,
                lines.len(),
                &matches,
            );
            search
                .step(&placed, 2 * scroll, direction)
                .map(|(_, line, start)| (line, start))
        };
        let Some((line, start)) = next else {
            return;
        };
        if let Some(search) = state
            .diff_searches
            .get_mut(&id)
            .and_then(|stored| stored.search.as_mut())
        {
            search.current = Some((line, start));
        }
        let file = diff
            .files
            .iter()
            .position(|file| file.lines.contains(&line));
        Self::reveal(state, id, file, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::diff::DiffTarget;
    use crate::tui::pane_manager::Side;
    use crate::tui::panes::diff_view::DiffRow;
    use crate::tui::panes::diff_view::test_support::*;

    #[test]
    fn a_title_names_the_commit_and_its_summary_once_the_diff_is_there() {
        use crate::git::diff::CommitDiff;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        let id = DiffTarget::commit([7u8; 20]);
        let short = crate::git::short_id(&[7u8; 20]);
        assert_eq!(
            CommitDiffPaneComponent::title(&state, id),
            format!("commit {short}")
        );
        state.commit_diffs.finish(
            id,
            Ok(Arc::new(CommitDiff {
                summary: Some("fix: a bug".to_string()),
                lines: Arc::new(Vec::new()),
                files: Vec::new(),
            })),
        );
        assert_eq!(
            CommitDiffPaneComponent::title(&state, id),
            format!("commit {short} fix: a bug")
        );
    }

    /// The window shows what the shared paging keys move: its own page of logical lines.
    #[test]
    fn the_window_pages_by_the_lines_it_painted() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        let window = Window::CommitDiff(DiffTarget::commit([7u8; 20]));
        state.pane_manager.scroll_mut(&window).page_size = 4;
        state.pane_manager.scroll_mut(&window).scroll_max =
            crate::tui::pane_manager::scroll_extent(20, 4);
        assert!(state.pane_manager.scroll_for_input(
            &window,
            &crate::tui::test_support::key(Key::SpecialKey(SpecialKey::PageDown))
        ));
        assert_eq!(state.pane_manager.scroll(&window).offset, 4);
    }

    /// A diff window in slot 0 of a blank state, showing `id`, with `changes` as its diff.
    fn diff_in_a_frame(
        changes: crate::git::diff::CommitChanges,
    ) -> (
        crate::tui::test_support::GlobalDataForTests,
        CommitDiffPaneComponent,
        DiffTarget,
    ) {
        use crate::git::diff::CommitDiff;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let id = DiffTarget::commit([7u8; 20]);
        let mut state = AppState::blank_for_test();
        state
            .pane_manager
            .push_window(Window::CommitDiff(id), Side::After);
        state.pane_manager.set_focus(Window::CommitDiff(id));
        state.commit_diffs.finish(
            id,
            Ok(Arc::new(CommitDiff {
                summary: Some("feat: one".to_string()),
                lines: Arc::new(changes.lines),
                files: changes.files,
            })),
        );
        // What a rendered frame leaves behind, so a jump can move the view: the pane
        // manager holds a window's scroll extent and page, and clamps a jump to them.
        state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .page_size = 3;
        state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .scroll_max = 40;
        // The rows a frame had on screen, so `n` knows the match it left is still in view.
        CommitDiffPaneComponent::view(&mut state, id);
        if let Some(view) = state.diff_views.get_mut(&id) {
            view.set_shown(3);
        }
        let global = crate::tui::test_support::global_data(state);
        (
            global,
            CommitDiffPaneComponent::new(crate::tui::pane_component::pane_id(0)),
            id,
        )
    }

    /// `/` opens a search, Enter commits it, and `n` walks the matches: the current one
    /// moves to the diff line it sits in, and the walk wraps around at the end.
    #[tokio::test]
    async fn a_search_steps_through_the_matches_and_wraps() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame(commit_changes(&[(
            "x",
            Some("let one = 1;\ncontext\n"),
            Some("let one = 2;\ncontext\n"),
        )]));
        let send = |component: &mut CommitDiffPaneComponent,
                    global: &mut crate::tui::test_support::GlobalDataForTests,
                    event| {
            component
                .handle_event(global, event, &mut HasFocus::default())
                .unwrap();
        };
        send(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::Character('/')),
        );
        for c in "one".chars() {
            send(
                &mut component,
                &mut global,
                crate::tui::test_support::key(Key::Character(c)),
            );
        }
        send(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter)),
        );
        let search = global.state.diff_searches[&id]
            .search
            .as_ref()
            .expect("the search is set");
        assert_eq!(search.pattern, "one");
        // The two `one`s are on diff lines 4 and 5, at the byte the `let ` ends on.
        assert_eq!(search.current, Some((4, 5)));
        let window = Window::CommitDiff(id);
        // Under the header and three diff lines.
        assert_eq!(global.state.pane_manager.scroll(&window).offset, 4);

        send(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::Character('n')),
        );
        assert_eq!(
            global.state.diff_searches[&id]
                .search
                .as_ref()
                .unwrap()
                .current,
            Some((5, 5))
        );
        // Past the last match: back to the first.
        global.state.pane_manager.scroll_mut(&window).offset = 3;
        send(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::Character('n')),
        );
        assert_eq!(
            global.state.diff_searches[&id]
                .search
                .as_ref()
                .unwrap()
                .current,
            Some((4, 5))
        );
    }

    /// A pattern holding `n`, `?` or `N` is typed into the input: those are the keys that
    /// move through matches everywhere else, and the input has to win while it is open.
    #[tokio::test]
    async fn the_input_takes_the_keys_that_would_move_between_matches() {
        let (mut global, mut component, id) = diff_in_a_frame(plain_changes("+ nN?\n"));
        let event = |key| crate::tui::test_support::key(key);
        component
            .handle_event(
                &mut global,
                event(Key::Character('/')),
                &mut HasFocus::default(),
            )
            .unwrap();
        for c in ['n', 'N', '?'] {
            component
                .handle_event(
                    &mut global,
                    event(Key::Character(c)),
                    &mut HasFocus::default(),
                )
                .unwrap();
        }
        let state = &global.state.diff_searches[&id];
        assert_eq!(state.input.as_ref().map(|input| input.text()), Some("nN?"));
        assert!(state.search.is_none(), "no search ran while typing");
    }

    #[tokio::test]
    async fn esc_clears_the_search_and_leaves_the_window_open() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame(plain_changes("+ a match\n"));
        let esc = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Esc));
        component
            .handle_event(
                &mut global,
                crate::tui::test_support::key(Key::Character('/')),
                &mut HasFocus::default(),
            )
            .unwrap();
        for c in "match".chars() {
            component
                .handle_event(
                    &mut global,
                    crate::tui::test_support::key(Key::Character(c)),
                    &mut HasFocus::default(),
                )
                .unwrap();
        }
        component
            .handle_event(
                &mut global,
                crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter)),
                &mut HasFocus::default(),
            )
            .unwrap();
        assert!(global.state.diff_searches[&id].search.is_some());

        component
            .handle_event(&mut global, esc.clone(), &mut HasFocus::default())
            .unwrap();
        assert!(
            !global.state.diff_searches.contains_key(&id),
            "the search is gone"
        );
        assert!(
            global
                .state
                .pane_manager
                .window_stack
                .contains(&Window::CommitDiff(id)),
            "the window is still there"
        );

        let second = component
            .handle_event(&mut global, esc, &mut HasFocus::default())
            .unwrap();
        assert_eq!(second, EventPropagation::Propagate);
        assert!(
            global
                .state
                .pane_manager
                .window_stack
                .contains(&Window::CommitDiff(id)),
            "a second Esc leaves the window open"
        );
    }

    /// A pattern with no match says so instead of leaving the reader waiting for a jump.
    #[tokio::test]
    async fn a_pattern_that_matches_nothing_says_so() {
        let (mut global, mut component, id) = diff_in_a_frame(plain_changes("+ nothing here\n"));
        component
            .handle_event(
                &mut global,
                crate::tui::test_support::key(Key::Character('/')),
                &mut HasFocus::default(),
            )
            .unwrap();
        for c in "zzz".chars() {
            component
                .handle_event(
                    &mut global,
                    crate::tui::test_support::key(Key::Character(c)),
                    &mut HasFocus::default(),
                )
                .unwrap();
        }
        component
            .handle_event(
                &mut global,
                crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter)),
                &mut HasFocus::default(),
            )
            .unwrap();
        let state = &global.state.diff_searches[&id];
        assert_eq!(
            state.error.as_ref().map(|notice| notice.text.as_str()),
            Some("no matches")
        );
        assert!(CommitDiffPaneComponent::title(&global.state, id).contains("no matches"));
    }

    /// A bad regex leaves the previous search alone: the reader's highlights do not vanish
    /// because a half-typed pattern did not compile.
    #[tokio::test]
    async fn a_bad_regex_keeps_the_search_that_was_there() {
        let (mut global, mut component, id) = diff_in_a_frame(plain_changes("+ a match\n"));
        let commit = |component: &mut CommitDiffPaneComponent,
                      global: &mut crate::tui::test_support::GlobalDataForTests,
                      pattern: &str| {
            component
                .handle_event(
                    global,
                    crate::tui::test_support::key(Key::Character('/')),
                    &mut HasFocus::default(),
                )
                .unwrap();
            for c in pattern.chars() {
                component
                    .handle_event(
                        global,
                        crate::tui::test_support::key(Key::Character(c)),
                        &mut HasFocus::default(),
                    )
                    .unwrap();
            }
            component
                .handle_event(
                    global,
                    crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter)),
                    &mut HasFocus::default(),
                )
                .unwrap();
        };
        commit(&mut component, &mut global, "match");
        commit(&mut component, &mut global, "[");
        let state = &global.state.diff_searches[&id];
        assert_eq!(
            state.search.as_ref().map(|search| search.pattern.as_str()),
            Some("match")
        );
        assert!(
            state
                .error
                .as_ref()
                .is_some_and(|notice| notice.text.starts_with("bad regex")),
            "{:?}",
            state.error
        );
    }

    /// An empty pattern ends the search, and the message of the pattern before it goes
    /// with it: the title bar has nothing left to say once there is no search.
    #[tokio::test]
    async fn committing_an_empty_pattern_clears_the_error() {
        let (mut global, mut component, id) = diff_in_a_frame(plain_changes("+ a match\n"));
        let key = |key| crate::tui::test_support::key(key);
        component
            .handle_event(
                &mut global,
                key(Key::Character('/')),
                &mut HasFocus::default(),
            )
            .unwrap();
        component
            .handle_event(
                &mut global,
                key(Key::Character('[')),
                &mut HasFocus::default(),
            )
            .unwrap();
        component
            .handle_event(
                &mut global,
                key(Key::SpecialKey(SpecialKey::Enter)),
                &mut HasFocus::default(),
            )
            .unwrap();
        assert!(global.state.diff_searches[&id].error.is_some());

        component
            .handle_event(
                &mut global,
                key(Key::Character('/')),
                &mut HasFocus::default(),
            )
            .unwrap();
        component
            .handle_event(
                &mut global,
                key(Key::SpecialKey(SpecialKey::Enter)),
                &mut HasFocus::default(),
            )
            .unwrap();
        let state = &global.state.diff_searches[&id];
        assert!(state.search.is_none(), "the empty pattern ends the search");
        assert!(state.error.is_none(), "its error is gone with it");
        assert!(!CommitDiffPaneComponent::title(&global.state, id).contains("bad regex"));
    }

    fn scroll_of(global: &crate::tui::test_support::GlobalDataForTests, id: DiffTarget) -> usize {
        use crate::tui::pane_manager::Window;
        global
            .state
            .pane_manager
            .scroll(&Window::CommitDiff(id))
            .offset
    }

    fn press(
        component: &mut CommitDiffPaneComponent,
        global: &mut crate::tui::test_support::GlobalDataForTests,
        event: InputEvent,
    ) {
        component
            .handle_event(global, event, &mut HasFocus::default())
            .unwrap();
    }

    fn shift(key: SpecialKey) -> InputEvent {
        InputEvent::Keyboard(KeyPress::WithModifiers {
            key: Key::SpecialKey(key),
            mask: ModifierKeysMask::new().with_shift(),
        })
    }

    #[tokio::test]
    async fn up_and_down_step_between_files_and_shift_scrolls_a_row() {
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        let down = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Down));
        let up = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Up));
        // Past the last header, Down scrolls a row, so the last file can be read.
        for expected in [7, 8, 9] {
            press(&mut component, &mut global, down.clone());
            assert_eq!(scroll_of(&global, id), expected);
        }
        assert!(
            global.state.diff_views[&id].is_folded(1),
            "passing over a folded file leaves it folded"
        );
        for expected in [8, 7, 0] {
            press(&mut component, &mut global, up.clone());
            assert_eq!(scroll_of(&global, id), expected);
        }
        press(&mut component, &mut global, shift(SpecialKey::Down));
        assert_eq!(scroll_of(&global, id), 1);
        press(&mut component, &mut global, shift(SpecialKey::Up));
        assert_eq!(scroll_of(&global, id), 0);
    }

    #[tokio::test]
    async fn space_opens_the_file_picker_and_folds_nothing() {
        use crate::tui::modal::Modal;
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        let folds = global.state.diff_views[&id].collapsed().clone();
        let space = || crate::tui::test_support::key(Key::Character(' '));
        press(&mut component, &mut global, space());
        assert_eq!(global.state.modal, Some(Modal::DiffFilePicker(id)));
        assert_eq!(*global.state.diff_views[&id].collapsed(), folds);

        let (mut global, mut component, _id) = diff_in_a_frame(plain_changes(""));
        press(&mut component, &mut global, space());
        assert!(global.state.modal.is_none(), "a diff of no file");
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        global.state.commit_diffs.retain(&Default::default());
        global.state.commit_diffs.begin(id);
        press(&mut component, &mut global, space());
        assert!(global.state.modal.is_none(), "a diff still loading");
    }

    #[tokio::test]
    async fn left_folds_and_right_opens_the_current_file() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        let left = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Left));
        let right = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Right));
        let collapsed = |global: &crate::tui::test_support::GlobalDataForTests| {
            global.state.diff_views[&id].collapsed().clone()
        };

        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 3;
        press(&mut component, &mut global, right.clone());
        assert_eq!(collapsed(&global), std::collections::HashSet::from([1]));
        assert_eq!(scroll_of(&global, id), 3, "an open file stays as it is");

        press(&mut component, &mut global, left.clone());
        assert_eq!(collapsed(&global), std::collections::HashSet::from([0, 1]));
        assert_eq!(scroll_of(&global, id), 0, "the folded header is on top");

        press(&mut component, &mut global, left);
        assert_eq!(scroll_of(&global, id), 0, "a folded file stays folded");
        press(&mut component, &mut global, right);
        assert_eq!(collapsed(&global), std::collections::HashSet::from([1]));
        assert_eq!(scroll_of(&global, id), 0);
    }

    #[tokio::test]
    async fn the_title_names_the_file_the_fold_keys_act_on() {
        use crate::tui::pane_manager::Window;
        let (mut global, _component, id) = diff_in_a_frame(three_files());
        global.state.diff_views.remove(&id);
        let short = crate::git::short_id(&[7u8; 20]);
        let title = |global: &crate::tui::test_support::GlobalDataForTests| {
            CommitDiffPaneComponent::title(&global.state, id)
        };
        assert_eq!(
            title(&global),
            format!("commit {short} feat: one"),
            "no file is named before a frame has seeded the folds"
        );
        CommitDiffPaneComponent::view(&mut global.state, id);
        for (scroll, path) in [
            (0, "src/a.rs"),
            (3, "src/a.rs"),
            (7, "vendor/Cargo.lock"),
            (9, "w/b.rs"),
        ] {
            global
                .state
                .pane_manager
                .scroll_mut(&Window::CommitDiff(id))
                .offset = scroll;
            assert!(title(&global).starts_with(&format!("commit {short}")));
            assert!(
                title(&global).ends_with(&format!(" - {path}")),
                "{}",
                title(&global)
            );
        }
    }

    #[tokio::test]
    async fn the_title_bar_counts_the_whole_diff_at_its_right() {
        let bar = |global: &mut crate::tui::test_support::GlobalDataForTests,
                   component: &CommitDiffPaneComponent| {
            let mut ops = RenderOpIRVec::new();
            let pane = crate::tui::test_support::frame_box(80, 10);
            component.render_title_row(&mut ops, &pane, true, &mut global.state);
            crate::tui::widgets::test_support::Screen::of_ops(ops, vp_width(80) + vp_height(1))
                .text(0)
        };
        let (mut global, component, id) = diff_in_a_frame(three_files());
        let text = bar(&mut global, &component);
        assert!(text.ends_with(" +3 -3"), "{text:?}");

        global.state.commit_diffs.retain(&Default::default());
        global.state.commit_diffs.begin(id);
        let text = bar(&mut global, &component);
        assert!(!text.contains('+'), "loading: {text:?}");

        let binary = commit_changes(&[("logo.png", Some("a\0b"), Some("c\0d"))]);
        assert!(binary.files[0].binary);
        for changes in [binary, plain_changes("")] {
            let (mut global, component, _id) = diff_in_a_frame(changes);
            let text = bar(&mut global, &component);
            assert!(!text.contains("+0"), "nothing counted: {text:?}");
        }
    }

    /// A match inside a folded file opens it: a search must not skip what is folded.
    #[tokio::test]
    async fn a_search_opens_the_folded_file_its_match_is_in() {
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        for c in "/v2".chars() {
            press(
                &mut component,
                &mut global,
                crate::tui::test_support::key(Key::Character(c)),
            );
        }
        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter)),
        );
        assert!(!global.state.diff_views[&id].is_folded(1));
        assert_eq!(scroll_of(&global, id), 12);
    }

    /// Esc drops the search and leaves the folds beside it: they are kept apart for that.
    #[tokio::test]
    async fn esc_clears_the_search_and_keeps_the_folds() {
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::Character('/')),
        );
        for c in "old".chars() {
            press(
                &mut component,
                &mut global,
                crate::tui::test_support::key(Key::Character(c)),
            );
        }
        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter)),
        );
        let folded = global.state.diff_views[&id].collapsed().clone();
        assert_eq!(folded, std::collections::HashSet::from([1]));

        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Esc)),
        );
        assert!(!global.state.diff_searches.contains_key(&id));
        assert_eq!(*global.state.diff_views[&id].collapsed(), folded);
    }

    /// The folds go with the window, as its search does: a reopened diff starts folded
    /// the way it was first seen.
    #[test]
    fn closing_the_window_drops_its_folds() {
        use crate::tui::pane_manager::Window;
        let (mut global, _component, id) = diff_in_a_frame(three_files());
        CommitDiffPaneComponent::view(&mut global.state, id);
        assert!(global.state.diff_views.contains_key(&id));
        crate::tui::focus::close_window(&mut global.state, Window::CommitDiff(id));
        assert!(!global.state.diff_views.contains_key(&id));
    }

    #[tokio::test]
    async fn a_click_on_the_continuation_row_of_a_header_toggles_its_file() {
        let path = "a/very/long/directory/name/that/does/not/fit/file.rs";
        let changes = commit_changes(&[(path, Some("old\n"), Some("new\n"))]);
        let (mut global, mut component, id) = diff_in_a_frame(changes);
        let origin = (30u16, 4u16);
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box_at(origin.0, origin.1, 24, 24),
                VPBoundingBox::new(
                    vp_col(origin.0) + vp_row(origin.1),
                    vp_width(24) + vp_height(24),
                ),
                &mut HasFocus::default(),
            )
            .unwrap();
        let header = component
            .hits
            .iter()
            .position(|row| *row == DiffRow::Header(0))
            .expect("the header is on screen");
        assert_eq!(
            component.hits[header + 1],
            DiffRow::Header(0),
            "the header takes a second row"
        );
        let click = MouseInput {
            pos: vp_col(origin.0 + 3) + vp_row(origin.1 + header as u16 + 1),
            kind: MouseInputKind::MouseDown(Button::Left),
            maybe_modifier_keys: None,
        };
        assert!(component.handle_mouse(&mut global, click, id));
        assert!(global.state.diff_views[&id].is_folded(0));
    }

    #[test]
    fn a_page_leaves_out_the_line_the_pane_cut() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let long = "word ".repeat(30);
        let lines = lines_of(&["short", &long, "last"]);
        let (_, painted) = paint_lines(3, 10, &lines, 0, None);
        assert_eq!(painted, 1, "the long line did not fit whole");
        let (_, painted) = paint_lines(3, 10, &lines, 1, None);
        assert_eq!(painted, 1, "a line taller than the pane is still a page");

        let mut state = AppState::blank_for_test();
        let window = Window::CommitDiff(DiffTarget::commit([7u8; 20]));
        let (_, painted) = paint_lines(3, 10, &lines[..2], 0, None);
        state.pane_manager.scroll_mut(&window).page_size = painted;
        state.pane_manager.scroll_mut(&window).scroll_max =
            crate::tui::pane_manager::scroll_extent(3, painted);
        state.pane_manager.scroll_for_input(
            &window,
            &crate::tui::test_support::key(Key::SpecialKey(SpecialKey::PageDown)),
        );
        assert_eq!(
            state.pane_manager.scroll(&window).offset,
            1,
            "the cut line is the next page's first"
        );
    }

    #[tokio::test]
    async fn n_goes_on_from_the_view_once_the_reader_has_scrolled_away() {
        use crate::tui::pane_manager::Window;
        let text: String = (0..10)
            .map(|index| match index {
                0 | 3 | 5 | 8 => "+ match\n",
                _ => "+ x\n",
            })
            .collect();
        let (mut global, mut component, id) = diff_in_a_frame(plain_changes(&text));
        let key = |c| crate::tui::test_support::key(Key::Character(c));
        for c in ['/', 'm', 'a', 't', 'c', 'h'] {
            press(&mut component, &mut global, key(c));
        }
        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter)),
        );
        press(&mut component, &mut global, key('n'));
        let current = |global: &crate::tui::test_support::GlobalDataForTests| {
            global.state.diff_searches[&id]
                .search
                .as_ref()
                .and_then(|search| search.current)
        };
        assert_eq!(current(&global), Some((3, 2)));
        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 6;
        press(&mut component, &mut global, key('n'));
        assert_eq!(
            current(&global),
            Some((8, 2)),
            "the first match below the view, not the one after the old match"
        );
    }

    fn render_sized(
        component: &mut CommitDiffPaneComponent,
        global: &mut crate::tui::test_support::GlobalDataForTests,
        width: u16,
        height: u16,
    ) {
        component
            .render(
                global,
                crate::tui::test_support::frame_box_at(0, 0, width, height),
                VPBoundingBox::new(vp_col(0) + vp_row(0), vp_width(width) + vp_height(height)),
                &mut HasFocus::default(),
            )
            .unwrap();
    }

    /// A diff that fits the pane still scrolls until its last header is on top: otherwise
    /// no file of a small commit could be the one the fold keys act on.
    #[tokio::test]
    async fn every_file_of_a_diff_that_fits_can_come_to_the_top() {
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        render_sized(&mut component, &mut global, 60, 24);
        for _ in 0..2 {
            let down = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Down));
            press(&mut component, &mut global, down);
        }
        render_sized(&mut component, &mut global, 60, 24);
        assert_eq!(scroll_of(&global, id), 8, "the last header is on top");
        assert!(
            CommitDiffPaneComponent::title(&global.state, id).ends_with(" - w/b.rs"),
            "{}",
            CommitDiffPaneComponent::title(&global.state, id)
        );
    }

    /// A match on the row the bottom of the pane cut is on screen: `n` goes on from it
    /// rather than finding it again.
    #[tokio::test]
    async fn n_goes_on_from_a_match_on_the_cut_bottom_row() {
        use crate::tui::pane_manager::Window;
        let text = "+ x\n+ x\n+ match aaaa bbbb cccc dddd eeee\n+ match\n";
        let (mut global, mut component, id) = diff_in_a_frame(plain_changes(text));
        let key = |c| crate::tui::test_support::key(Key::Character(c));
        for c in ['/', 'm', 'a', 't', 'c', 'h'] {
            press(&mut component, &mut global, key(c));
        }
        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter)),
        );
        let current = |global: &crate::tui::test_support::GlobalDataForTests| {
            global.state.diff_searches[&id]
                .search
                .as_ref()
                .and_then(|search| search.current)
        };
        assert_eq!(current(&global), Some((2, 2)));
        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 0;
        render_sized(&mut component, &mut global, 10, 3);
        assert_eq!(
            global
                .state
                .pane_manager
                .scroll(&Window::CommitDiff(id))
                .page_size,
            2,
            "the match's line is cut"
        );
        press(&mut component, &mut global, key('n'));
        assert_eq!(current(&global), Some((3, 2)));
    }

    fn character(c: char) -> InputEvent {
        crate::tui::test_support::key(Key::Character(c))
    }

    fn resize(global: &mut crate::tui::test_support::GlobalDataForTests, cols: u16) {
        global
            .state
            .pane_manager
            .relayout(vp_width(cols) + vp_height(24));
    }

    fn rows_of(
        global: &mut crate::tui::test_support::GlobalDataForTests,
        id: DiffTarget,
    ) -> Vec<DiffRow> {
        CommitDiffPaneComponent::view(&mut global.state, id);
        global.state.diff_views[&id].rows().to_vec()
    }

    fn top_row(
        global: &mut crate::tui::test_support::GlobalDataForTests,
        id: DiffTarget,
    ) -> DiffRow {
        rows_of(global, id)[scroll_of(global, id)]
    }

    /// Two removed lines and two added ones on diff lines 4 to 7, then a context line.
    fn two_for_two() -> crate::git::diff::CommitChanges {
        commit_changes(&[(
            "x",
            Some("old one\nold two\nctx\n"),
            Some("new one\nnew two\nctx\n"),
        )])
    }

    const SECOND_PAIR: DiffRow = DiffRow::Pair {
        old: Some(5),
        new: Some(7),
    };

    #[tokio::test]
    async fn s_toggles_side_by_side_and_keeps_the_line_on_top() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
        let window = Window::CommitDiff(id);
        resize(&mut global, 200);
        global.state.pane_manager.scroll_mut(&window).offset = 7;
        assert_eq!(top_row(&mut global, id), DiffRow::Line(7));

        press(&mut component, &mut global, character('s'));
        assert!(global.state.session_dirty);
        resize(&mut global, 200);
        let bounds = global.state.pane_manager.visible()[0]
            .box_
            .style_adjusted_bounds;
        assert_eq!(bounds.bounds_size.col_width.as_u16(), 200);
        assert_eq!(top_row(&mut global, id), SECOND_PAIR);

        press(&mut component, &mut global, character('s'));
        assert_eq!(top_row(&mut global, id), DiffRow::Line(7));
        assert!(!global.state.pane_manager.window_states[&window].wide);
    }

    #[tokio::test]
    async fn s_after_a_scroll_goes_back_to_the_line_now_on_top() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
        let window = Window::CommitDiff(id);
        resize(&mut global, 200);
        global.state.pane_manager.scroll_mut(&window).offset = 7;
        press(&mut component, &mut global, character('s'));
        assert_eq!(top_row(&mut global, id), SECOND_PAIR);

        press(&mut component, &mut global, shift(SpecialKey::Up));
        press(&mut component, &mut global, character('s'));
        assert_eq!(top_row(&mut global, id), DiffRow::Line(4));
    }

    /// Side by side the whole diff fits the page, so the row of the line cannot be on top.
    #[tokio::test]
    async fn s_twice_keeps_the_line_when_the_paired_rows_all_fit() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
        let window = Window::CommitDiff(id);
        resize(&mut global, 200);
        let scroll = global.state.pane_manager.scroll_mut(&window);
        scroll.page_size = 7;
        scroll.offset = 7;
        press(&mut component, &mut global, character('s'));
        assert_eq!(top_row(&mut global, id), DiffRow::Header(0));
        press(&mut component, &mut global, character('s'));
        assert_eq!(top_row(&mut global, id), DiffRow::Line(7));
    }

    #[tokio::test]
    async fn a_fold_between_two_presses_of_s_forgets_the_line() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
        let window = Window::CommitDiff(id);
        resize(&mut global, 200);
        global.state.pane_manager.scroll_mut(&window).offset = 7;
        press(&mut component, &mut global, character('s'));
        let pair = top_row(&mut global, id);
        let row = scroll_of(&global, id);
        for key in [SpecialKey::Left, SpecialKey::Right] {
            let key = crate::tui::test_support::key(Key::SpecialKey(key));
            press(&mut component, &mut global, key);
        }
        global.state.pane_manager.scroll_mut(&window).offset = row;
        assert_eq!(top_row(&mut global, id), pair);
        press(&mut component, &mut global, character('s'));
        assert_eq!(top_row(&mut global, id), DiffRow::Line(5));
    }

    #[tokio::test]
    async fn a_terminal_too_narrow_shows_the_diff_unified_until_it_widens() {
        let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
        resize(&mut global, 200);
        press(&mut component, &mut global, character('s'));
        let paired = rows_of(&mut global, id);
        assert!(paired.contains(&SECOND_PAIR));
        resize(&mut global, 149);
        assert!(rows_of(&mut global, id).contains(&DiffRow::Line(7)));
        resize(&mut global, 150);
        assert_eq!(rows_of(&mut global, id), paired);
    }

    /// `diff_in_a_frame` with a terminal before the diff, on two columns, and the diff scrolled
    /// to its second added line before `s` put it side by side.
    fn side_by_side_after_a_terminal() -> (
        crate::tui::test_support::GlobalDataForTests,
        CommitDiffPaneComponent,
        DiffTarget,
    ) {
        use crate::tui::pane_manager::Window;
        let (mut global, _, id) = diff_in_a_frame(two_for_two());
        let window = Window::CommitDiff(id);
        let panes = &mut global.state.pane_manager;
        panes.window_stack.insert(0, Window::Terminal(0));
        resize(&mut global, 200);
        global.state.pane_manager.scroll_mut(&window).offset = 7;
        let slot = global.state.pane_manager.focused_slot().unwrap();
        let mut component = CommitDiffPaneComponent::new(crate::tui::pane_component::pane_id(slot));
        press(&mut component, &mut global, character('s'));
        resize(&mut global, 200);
        assert_eq!(top_row(&mut global, id), SECOND_PAIR);
        (global, component, id)
    }

    #[tokio::test]
    async fn a_side_by_side_diff_is_unified_beside_the_focused_window() {
        let (mut global, _, id) = side_by_side_after_a_terminal();
        for _ in 0..2 {
            global.state.pane_manager.focus_along(-1);
            resize(&mut global, 200);
            assert_eq!(global.state.pane_manager.visible().len(), 2);
            assert_eq!(top_row(&mut global, id), DiffRow::Line(7));
            let rows = rows_of(&mut global, id);
            assert!(!rows.iter().any(|row| matches!(row, DiffRow::Pair { .. })));

            global.state.pane_manager.focus_along(1);
            assert_eq!(top_row(&mut global, id), SECOND_PAIR, "before the layout");
            resize(&mut global, 200);
            assert_eq!(top_row(&mut global, id), SECOND_PAIR);
        }
    }

    #[tokio::test]
    async fn s_on_a_hovered_narrow_diff_widens_it_and_again_narrows_it() {
        use crate::tui::pane_manager::Window;
        let (mut global, _, id) = side_by_side_after_a_terminal();
        let window = Window::CommitDiff(id);
        global.state.pane_manager.focus_along(-1);
        resize(&mut global, 200);
        global.state.pane_manager.hover_focus(window);
        resize(&mut global, 200);
        assert_eq!(top_row(&mut global, id), DiffRow::Line(7));

        for (shown, top) in [(1, SECOND_PAIR), (2, DiffRow::Line(7))] {
            let slot = global.state.pane_manager.focused_slot().unwrap();
            let id_of_slot = crate::tui::pane_component::pane_id(slot);
            let mut component = CommitDiffPaneComponent::new(id_of_slot);
            press(&mut component, &mut global, character('s'));
            resize(&mut global, 200);
            assert_eq!(global.state.pane_manager.visible().len(), shown);
            assert_eq!(top_row(&mut global, id), top);
        }
        assert!(!global.state.pane_manager.window_states[&window].wide);
    }

    #[tokio::test]
    async fn s_on_a_narrow_surface_only_says_why() {
        use crate::tui::pane_manager::Window;
        for wide in [false, true] {
            let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
            let window = Window::CommitDiff(id);
            let states = &mut global.state.pane_manager.window_states;
            states.entry(window).or_default().wide = wide;
            resize(&mut global, 149);
            global.state.session_dirty = false;
            press(&mut component, &mut global, character('s'));
            assert_eq!(global.state.pane_manager.window_states[&window].wide, wide);
            assert!(!global.state.session_dirty);
            assert_eq!(
                CommitDiffPaneComponent::title(&global.state, id),
                "side by side needs a terminal at least 150 columns wide"
            );
        }
    }

    #[tokio::test]
    async fn n_lands_on_each_side_of_a_pair_and_moves_on() {
        let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
        resize(&mut global, 200);
        press(&mut component, &mut global, character('s'));
        for c in ['/', 't', 'w', 'o'] {
            press(&mut component, &mut global, character(c));
        }
        let enter = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter));
        press(&mut component, &mut global, enter);
        let mut landed = Vec::new();
        for _ in 0..3 {
            render_sized(&mut component, &mut global, 200, 4);
            let search = global.state.diff_searches[&id].search.as_ref().unwrap();
            landed.push(search.current.expect("a current match").0);
            assert_eq!(top_row(&mut global, id), SECOND_PAIR);
            press(&mut component, &mut global, character('n'));
        }
        assert_eq!(landed, [5, 7, 5], "old side, new side, then around");
    }

    /// The diff line `key` lands on with `row` on top and no current match.
    fn step_from(
        component: &mut CommitDiffPaneComponent,
        global: &mut crate::tui::test_support::GlobalDataForTests,
        id: DiffTarget,
        row: DiffRow,
        pattern: &str,
        key: char,
    ) -> usize {
        use crate::tui::pane_manager::Window;
        for c in format!("/{pattern}").chars() {
            press(component, global, character(c));
        }
        let enter = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter));
        press(component, global, enter);
        CommitDiffPaneComponent::search_mut(&mut global.state, id)
            .search
            .as_mut()
            .unwrap()
            .current = None;
        let rows = rows_of(global, id);
        let top = rows.iter().position(|shown| *shown == row).unwrap();
        let window = Window::CommitDiff(id);
        global.state.pane_manager.scroll_mut(&window).offset = top;
        press(component, global, character(key));
        let search = global.state.diff_searches[&id].search.as_ref().unwrap();
        search.current.expect("a current match").0
    }

    #[tokio::test]
    async fn a_search_from_the_view_goes_by_row_in_a_paired_block() {
        let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
        resize(&mut global, 200);
        press(&mut component, &mut global, character('s'));
        let first_pair = DiffRow::Pair {
            old: Some(4),
            new: Some(6),
        };
        for (row, pattern, key, line) in [
            (SECOND_PAIR, "a/x|new two", 'N', 7),
            (SECOND_PAIR, "a/x|new one", 'N', 6),
            (SECOND_PAIR, "new one|ctx", 'n', 8),
            (first_pair, "old two|a/x", 'N', 1),
        ] {
            assert_eq!(
                step_from(&mut component, &mut global, id, row, pattern, key),
                line,
                "{key} for {pattern} from {row:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_search_from_a_folded_header_opens_its_file_only_going_down() {
        for (key, line, folded) in [('n', 11, false), ('N', 4, true)] {
            let (mut global, mut component, id) = diff_in_a_frame(three_files());
            let header = DiffRow::Header(1);
            let landed = step_from(&mut component, &mut global, id, header, "old|v1", key);
            assert_eq!(landed, line, "{key}");
            assert_eq!(global.state.diff_views[&id].is_folded(1), folded, "{key}");
        }
    }

    #[tokio::test]
    async fn s_after_a_jump_keeps_the_match_on_top() {
        let (mut global, mut component, id) = diff_in_a_frame(two_for_two());
        resize(&mut global, 200);
        press(&mut component, &mut global, character('s'));
        for c in ['/', 't', 'w', 'o'] {
            press(&mut component, &mut global, character(c));
        }
        let enter = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter));
        press(&mut component, &mut global, enter);
        press(&mut component, &mut global, character('n'));
        let search = global.state.diff_searches[&id].search.as_ref().unwrap();
        assert_eq!(search.current.map(|(line, _)| line), Some(7));
        assert_eq!(top_row(&mut global, id), SECOND_PAIR);

        press(&mut component, &mut global, character('s'));
        assert_eq!(top_row(&mut global, id), DiffRow::Line(7));
    }

    #[tokio::test]
    async fn folds_hold_through_a_toggle_and_work_side_by_side() {
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        resize(&mut global, 200);
        let special = |key| crate::tui::test_support::key(Key::SpecialKey(key));
        press(&mut component, &mut global, special(SpecialKey::Left));
        press(&mut component, &mut global, character('s'));
        let folded = rows_of(&mut global, id);
        assert_eq!(folded[..2], [DiffRow::Header(0), DiffRow::Header(1)]);
        press(&mut component, &mut global, special(SpecialKey::Right));
        let open = rows_of(&mut global, id);
        assert!(open.len() > folded.len());
        assert!(matches!(open[4], DiffRow::Pair { .. }), "{open:?}");
        press(&mut component, &mut global, character('s'));
        let view = rows_of(&mut global, id);
        assert!(!view.iter().any(|row| matches!(row, DiffRow::Pair { .. })));
        assert!(!global.state.diff_views[&id].is_folded(0));
        assert!(global.state.diff_views[&id].is_folded(1), "the lockfile");
    }

    #[tokio::test]
    async fn a_file_step_right_after_a_toggle_counts_from_the_line_on_top() {
        use crate::tui::pane_manager::Window;
        let long = |word: &str| format!("{word}\n").repeat(8);
        let (before, after) = (long("old"), long("new"));
        let (mut global, mut component, id) = diff_in_a_frame(commit_changes(&[
            ("a", Some(&before), Some(&after)),
            ("b", Some(&before), Some(&after)),
            ("c", Some(&before), Some(&after)),
        ]));
        resize(&mut global, 200);
        let second = rows_of(&mut global, id)
            .iter()
            .position(|row| *row == DiffRow::Header(1))
            .unwrap();
        let window = Window::CommitDiff(id);
        global.state.pane_manager.scroll_mut(&window).scroll_max = 100;
        global.state.pane_manager.scroll_mut(&window).offset = second;
        press(&mut component, &mut global, character('s'));
        let down = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Down));
        press(&mut component, &mut global, down);
        assert_eq!(top_row(&mut global, id), DiffRow::Header(2));
    }

    fn range(first: [u8; 20], last: [u8; 20]) -> DiffTarget {
        DiffTarget::Range {
            first,
            last,
            reversed: false,
        }
    }

    /// The diff windows `targets` in a stack over a repository holding `commits` commits in
    /// a line, the one at `focused` in the pane and scrolled to row 5. `targets` gets the
    /// ids, oldest first.
    fn diffs_in_a_repo(
        commits: usize,
        targets: impl FnOnce(&[[u8; 20]]) -> Vec<DiffTarget>,
        focused: usize,
    ) -> (
        crate::tui::test_support::GlobalDataForTests,
        CommitDiffPaneComponent,
        Vec<[u8; 20]>,
        tempfile::TempDir,
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let (tmp, root) = crate::util::test_support::temp_repo();
        let ids: Vec<[u8; 20]> = (0..commits)
            .map(|n| {
                let name = format!("f{n}");
                let id = crate::util::test_support::commit(&root, &name, "x\n", &name);
                <[u8; 20]>::try_from(hex::decode(id).unwrap()).unwrap()
            })
            .collect();
        let mut state = AppState::for_test(root.clone());
        state.repo = Some(gix::ThreadSafeRepository::open(root.as_std_path()).unwrap());
        let targets = targets(&ids);
        for target in &targets {
            state.commit_diffs.begin(*target);
        }
        state.pane_manager.window_stack = targets.iter().copied().map(Window::CommitDiff).collect();
        let window = Window::CommitDiff(targets[focused]);
        state.pane_manager.set_focus(window);
        state.pane_manager.restore_view_start(focused);
        state.pane_manager.scroll_mut(&window).offset = 5;
        let slot = focused - state.pane_manager.view_start();
        (
            crate::tui::test_support::global_data(state),
            CommitDiffPaneComponent::new(crate::tui::pane_component::pane_id(slot)),
            ids,
            tmp,
        )
    }

    fn stack_of(global: &crate::tui::test_support::GlobalDataForTests) -> Vec<DiffTarget> {
        use crate::tui::pane_manager::Window;
        global
            .state
            .pane_manager
            .window_stack
            .iter()
            .map(|window| match window {
                Window::CommitDiff(target) => *target,
                other => panic!("{other:?} is no diff"),
            })
            .collect()
    }

    #[tokio::test]
    async fn swallowing_a_neighbour_shows_both_diffs_in_one_window_from_the_top() {
        use crate::tui::pane_manager::Window;
        let two = |ids: &[[u8; 20]]| vec![DiffTarget::commit(ids[2]), DiffTarget::commit(ids[1])];
        for (focused, c) in [(0, '>'), (1, '<')] {
            let (mut global, mut component, ids, _tmp) = diffs_in_a_repo(3, two, focused);
            press(
                &mut component,
                &mut global,
                crate::tui::test_support::key(Key::Character(c)),
            );
            let joined = range(ids[1], ids[2]);
            assert_eq!(stack_of(&global), [joined]);
            assert_eq!(
                global.state.pane_manager.focused_window(),
                Some(Window::CommitDiff(joined))
            );
            assert_eq!(scroll_of(&global, joined), 0);
            assert!(global.state.commit_diffs.get(joined).is_some());
            assert!(global.state.session_dirty);
            for id in &ids[1..] {
                let old = global.state.commit_diffs.get(DiffTarget::commit(*id));
                assert!(old.is_none(), "the old diffs are dropped");
            }
        }
    }

    #[tokio::test]
    async fn swallowing_a_neighbour_that_covers_this_diff_leaves_the_neighbours_window() {
        use crate::tui::pane_manager::PaneSize;
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, ids, _tmp) = diffs_in_a_repo(
            4,
            |ids| vec![DiffTarget::commit(ids[2]), range(ids[1], ids[3])],
            0,
        );
        let wide = range(ids[1], ids[3]);
        let window = Window::CommitDiff(wide);
        global.state.pane_manager.scroll_mut(&window).offset = 7;
        let this = Window::CommitDiff(DiffTarget::commit(ids[2]));
        for (window, pane_size) in [(this, PaneSize::Full), (window, PaneSize::Quarter)] {
            let states = &mut global.state.pane_manager.window_states;
            states.entry(window).or_default().pane_size = pane_size;
        }
        let states = &mut global.state.pane_manager.window_states;
        let state = states.entry(this).or_default();
        state.wide = true;
        state.view_before_wide = Some(Window::Terminal(9));
        CommitDiffPaneComponent::search_mut(&mut global.state, DiffTarget::commit(ids[2]));
        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::Character('>')),
        );
        assert_eq!(stack_of(&global), [wide]);
        assert_eq!(scroll_of(&global, wide), 7, "its own position is kept");
        let kept = &global.state.pane_manager.window_states[&window];
        assert_eq!(kept.pane_size, PaneSize::Full, "the slot keeps its height");
        assert!(kept.wide, "the slot keeps its width");
        assert_eq!(kept.view_before_wide, Some(Window::Terminal(9)));
        let swallowed = DiffTarget::commit(ids[2]);
        assert!(global.state.commit_diffs.get(swallowed).is_none());
        assert!(!global.state.diff_searches.contains_key(&swallowed));
    }

    #[tokio::test]
    async fn swallowing_a_diff_already_covered_keeps_this_window_where_it_was() {
        let (mut global, mut component, ids, _tmp) = diffs_in_a_repo(
            4,
            |ids| vec![range(ids[1], ids[3]), DiffTarget::commit(ids[2])],
            0,
        );
        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::Character('>')),
        );
        let wide = range(ids[1], ids[3]);
        assert_eq!(stack_of(&global), [wide]);
        assert_eq!(scroll_of(&global, wide), 5);
    }

    #[tokio::test]
    async fn a_joined_diff_open_in_a_third_window_moves_here() {
        let (mut global, mut component, ids, _tmp) = diffs_in_a_repo(
            3,
            |ids| {
                vec![
                    DiffTarget::commit(ids[2]),
                    DiffTarget::commit(ids[1]),
                    DiffTarget::commit(ids[0]),
                    range(ids[1], ids[2]),
                ]
            },
            0,
        );
        press(
            &mut component,
            &mut global,
            crate::tui::test_support::key(Key::Character('>')),
        );
        assert_eq!(
            stack_of(&global),
            [range(ids[1], ids[2]), DiffTarget::commit(ids[0])]
        );
    }

    #[tokio::test]
    async fn a_join_that_cannot_be_says_why_in_the_title() {
        let one = |ids: &[[u8; 20]]| vec![DiffTarget::commit(ids[0])];
        for (c, reason) in [
            ('<', "no diff window before this one"),
            ('>', "no diff window after this one"),
        ] {
            let (mut global, mut component, ids, _tmp) = diffs_in_a_repo(1, one, 0);
            press(
                &mut component,
                &mut global,
                crate::tui::test_support::key(Key::Character(c)),
            );
            let id = DiffTarget::commit(ids[0]);
            assert_eq!(CommitDiffPaneComponent::title(&global.state, id), reason);
            assert_eq!(stack_of(&global), [id]);
        }
    }

    #[tokio::test]
    async fn r_reverses_the_diff_and_drops_the_diff_it_replaced() {
        let one = |ids: &[[u8; 20]]| vec![DiffTarget::commit(ids[1])];
        let (mut global, mut component, ids, _tmp) = diffs_in_a_repo(2, one, 0);
        let commit = DiffTarget::commit(ids[1]);
        let reversed = commit.reversed();
        let r = || crate::tui::test_support::key(Key::Character('r'));
        CommitDiffPaneComponent::search_mut(&mut global.state, commit);
        press(&mut component, &mut global, r());
        assert_eq!(stack_of(&global), [reversed]);
        assert_eq!(scroll_of(&global, reversed), 0);
        assert!(global.state.commit_diffs.get(commit).is_none());
        assert!(!global.state.diff_searches.contains_key(&commit));
        press(&mut component, &mut global, r());
        assert_eq!(stack_of(&global), [commit]);
        assert!(global.state.commit_diffs.get(reversed).is_none());
    }

    #[test]
    fn a_reversed_diff_starts_with_the_same_files_folded() {
        use crate::util::test_support::git;
        let (_tmp, root) = crate::util::test_support::temp_repo();
        crate::util::test_support::commit(&root, "gone", "x\n", "init");
        git(&root, &["rm", "-q", "gone"]);
        let id = crate::util::test_support::commit(&root, "new", "a\nb\n", "swap");
        let commit = DiffTarget::commit(hex::decode(id).unwrap().try_into().unwrap());
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).unwrap();
        let mut state = crate::tui::state::AppState::for_test(root);
        for target in [commit, commit.reversed()] {
            let diff = crate::git::diff::load_diff(&repo, target, None).unwrap();
            state.commit_diffs.begin(target);
            state.commit_diffs.finish(target, Ok(Arc::new(diff)));
            let diff = CommitDiffPaneComponent::view(&mut state, target).unwrap();
            let folded: Vec<&str> = state.diff_views[&target]
                .collapsed()
                .iter()
                .map(|file| diff.files[*file].path.as_str())
                .collect();
            assert_eq!(folded, ["gone"], "{target:?}");
        }
    }

    #[test]
    fn a_comparison_starts_with_nothing_folded_in_both_directions() {
        use crate::git::diff::FileStatus;
        use crate::util::test_support::commit;
        use crate::util::test_support::git;
        let (_tmp, root) = crate::util::test_support::temp_repo();
        let base = commit(&root, "base", "x\n", "base");
        let id = |hex_id: String| <[u8; 20]>::try_from(hex::decode(hex_id).unwrap()).unwrap();
        let from = id(commit(&root, "left", "a\n", "left"));
        git(&root, &["checkout", "-q", "--detach", &base]);
        let to = id(commit(&root, "right", "b\n", "right"));
        let compare = DiffTarget::Compare { from, to };
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).unwrap();
        let mut state = crate::tui::state::AppState::for_test(root);
        for (target, statuses) in [
            (compare, [FileStatus::Deleted, FileStatus::Added]),
            (compare.reversed(), [FileStatus::Added, FileStatus::Deleted]),
        ] {
            let diff = crate::git::diff::load_diff(&repo, target, None).unwrap();
            state.commit_diffs.begin(target);
            state.commit_diffs.finish(target, Ok(Arc::new(diff)));
            let diff = CommitDiffPaneComponent::view(&mut state, target).unwrap();
            let listed: Vec<FileStatus> = diff.files.iter().map(|file| file.status).collect();
            assert_eq!(listed, statuses);
            assert!(state.diff_views[&target].collapsed().is_empty());
        }
    }

    #[tokio::test]
    async fn l_opens_the_log_at_the_newest_commit_and_shift_l_opens_it_before() {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::git_log::state::LogSource;
        type Target = fn(&[[u8; 20]]) -> DiffTarget;
        let targets: [Target; 3] = [
            |ids| DiffTarget::commit(ids[2]),
            |ids| range(ids[1], ids[2]),
            |ids| range(ids[1], ids[2]).reversed(),
        ];
        for target in targets {
            for (c, log_at) in [('l', 1), ('L', 0)] {
                let (mut global, mut component, ids, _tmp) =
                    diffs_in_a_repo(3, |ids| vec![target(ids)], 0);
                press(
                    &mut component,
                    &mut global,
                    crate::tui::test_support::key(Key::Character(c)),
                );
                let state = &global.state;
                let stack = &state.pane_manager.window_stack;
                assert_eq!(stack.len(), 2);
                let Window::GitLog(log) = stack[log_at] else {
                    panic!("{c}: {stack:?}");
                };
                assert_eq!(state.pane_manager.focused_window(), Some(stack[log_at]));
                assert_eq!(
                    state.git_logs[&log].source,
                    LogSource::Commit(hex::encode(ids[2]))
                );
            }
        }
    }

    #[test]
    fn a_title_names_the_commits_of_the_diff_and_says_when_it_is_reversed() {
        use crate::git::diff::CommitDiff;
        let range = range([1u8; 20], [2u8; 20]);
        let commit = DiffTarget::commit([1u8; 20]);
        let compare = DiffTarget::Compare {
            from: [1u8; 20],
            to: [2u8; 20],
        };
        let cases = [
            (range, None, "diff 01010101^..02020202"),
            (
                range,
                Some("2 commits"),
                "diff 01010101^..02020202 (2 commits)",
            ),
            (
                range.reversed(),
                Some("2 commits"),
                "diff 01010101^..02020202 (2 commits, reversed)",
            ),
            (
                range.reversed(),
                Some(""),
                "diff 01010101^..02020202 (reversed)",
            ),
            (commit.reversed(), None, "commit 01010101 (reversed)"),
            (
                commit.reversed(),
                Some("fix: a bug"),
                "commit 01010101 (reversed) fix: a bug",
            ),
            (compare, Some(""), "diff 01010101..02020202"),
            (compare.reversed(), Some(""), "diff 02020202..01010101"),
        ];
        for (id, summary, title) in cases {
            let mut state = crate::tui::state::AppState::blank_for_test();
            if let Some(summary) = summary {
                state.commit_diffs.finish(
                    id,
                    Ok(Arc::new(CommitDiff {
                        summary: Some(summary.to_string()),
                        lines: Arc::new(Vec::new()),
                        files: Vec::new(),
                    })),
                );
            }
            assert_eq!(CommitDiffPaneComponent::title(&state, id), title);
        }
    }
}
