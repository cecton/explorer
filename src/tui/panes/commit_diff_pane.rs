//! One commit's changes, in a window of its own: a diff is long and wide, and the log
//! above it keeps the room it needs to stay readable.
//!
//! A line longer than the pane wraps rather than being cut, so nothing of a change is out
//! of reach, and the window scrolls a row of its list (a diff line, a file header or a stat
//! row) at a time rather than a screen row, which a wrapped line would make ambiguous.
//!
//! `/` and `?` search the changes by regular expression, `n` and `N` step between the
//! matches. The match positions are found per diff line and cut at the wrap points when
//! they are painted, so a match spanning a wrap shows whole on both of its rows.
//!
//! The diff opens on a `git diff --stat` block, which scrolls away with the rest, and each
//! file can be folded down to its header. The window paints and scrolls a list of visible
//! rows built from the files and the folds, so its scroll position is a row of that list,
//! not a diff line. Files a reader seldom reads line by line start folded: lockfiles, the
//! knowledge base and deleted files. Up and Down step between the stat rows and the file
//! headers, since a diff is read file by file, and Enter opens the file of the stat row on
//! top, as a click on it does; Shift+Up/Down keep scrolling by one row, as everywhere.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a search error stays in the title bar.
const ERROR_SHOWN_FOR: Duration = Duration::from_secs(3);

const MIN_BAR_WIDTH: usize = 10;

const LINE_INDENT: usize = 1;
const HEADER_INDENT: usize = 2;

pub struct CommitDiffPaneComponent {
    id: FlexBoxId,
    /// What each screen row of the last frame showed, for the clicks that land on it: a
    /// wrapped line spans several screen rows, so a screen row is not a list row.
    hits: Vec<DiffRow>,
    content_origin: (usize, usize),
    content_width: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DiffRow {
    Stat(usize),
    Total,
    Blank,
    Header(usize),
    Line(usize),
}

/// Files a reader seldom wants line by line: generated lockfiles, the knowledge base, and
/// files that are only going away. A binary file is a few label lines around its `Binary
/// files differ` line; folding would hide that line and save nothing, so it stays open.
fn folded_by_default(file: &crate::git::diff::DiffFile) -> bool {
    use crate::git::diff::FileStatus;
    !file.binary
        && (file.status == FileStatus::Deleted
            || file.path.rsplit('/').next() == Some("Cargo.lock")
            || file.path.starts_with("docs/knowledge/"))
}

pub(crate) fn diff_rows(
    line_count: usize,
    files: &[crate::git::diff::DiffFile],
    collapsed: &std::collections::HashSet<usize>,
) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    if !files.is_empty() {
        rows.extend((0..files.len()).map(DiffRow::Stat));
        rows.push(DiffRow::Total);
        rows.push(DiffRow::Blank);
    }
    let mut next = 0;
    for (index, file) in files.iter().enumerate() {
        rows.extend((next..file.lines.start).map(DiffRow::Line));
        rows.push(DiffRow::Header(index));
        if !collapsed.contains(&index) {
            rows.extend((file.lines.start + 1..file.lines.end).map(DiffRow::Line));
        }
        next = file.lines.end;
    }
    rows.extend((next..line_count).map(DiffRow::Line));
    rows
}

pub(crate) fn default_collapsed(
    files: &[crate::git::diff::DiffFile],
) -> std::collections::HashSet<usize> {
    files
        .iter()
        .enumerate()
        .filter(|(_, file)| folded_by_default(file))
        .map(|(index, _)| index)
        .collect()
}

pub(crate) fn file_at(rows: &[DiffRow], at: usize) -> Option<usize> {
    for row in rows.iter().take(at.saturating_add(1)).rev() {
        match row {
            DiffRow::Header(file) => return Some(*file),
            DiffRow::Line(_) => {}
            DiffRow::Stat(_) | DiffRow::Total | DiffRow::Blank => return None,
        }
    }
    None
}

/// The file the fold keys act on at row `at`: the file of a stat row, since it is shown
/// with its fold marker, else the file whose header is at or above the row.
fn fold_target(rows: &[DiffRow], at: usize) -> Option<usize> {
    match rows.get(at) {
        Some(DiffRow::Stat(file)) => Some(*file),
        _ => file_at(rows, at),
    }
}

/// How far the window scrolls: as far as any content would, and at least until the last
/// file header is on top, even in a diff that fits the pane, since the file whose header is
/// on top is the one the fold keys act on.
fn diff_extent(rows: &[DiffRow], page: usize) -> usize {
    let extent = crate::tui::pane_manager::scroll_extent(rows.len(), page);
    rows.iter()
        .rposition(|row| matches!(row, DiffRow::Header(_)))
        .map_or(extent, |last| extent.max(last + page))
}

fn line_at(rows: &[DiffRow], files: &[crate::git::diff::DiffFile], at: usize) -> Option<usize> {
    match rows.get(at)? {
        DiffRow::Line(line) => Some(*line),
        DiffRow::Header(file) => Some(files[*file].lines.start),
        DiffRow::Stat(_) | DiffRow::Total | DiffRow::Blank => None,
    }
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

    fn active_commit(&self, state: &crate::tui::state::AppState) -> Option<[u8; 20]> {
        use crate::tui::pane_manager::Window;
        let slot = crate::tui::pane_component::pane_slot(self.id)?;
        match state.pane_manager.slot_window(slot)? {
            Window::CommitDiff(id) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn title(state: &crate::tui::state::AppState, id: [u8; 20]) -> String {
        use crate::tui::state::CommitLoad;
        if let Some(error) = Self::shown_error(state, id) {
            return error.to_string();
        }
        let short = crate::git::short_id(&id);
        let ready = match state.commit_diffs.get(id) {
            Some(CommitLoad::Ready(diff)) => Some(diff),
            _ => None,
        };
        let summary = ready.map_or("", |diff| diff.summary.as_str());
        let mut title = if summary.is_empty() {
            format!("commit {short}")
        } else {
            format!("commit {short} {summary}")
        };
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

    /// The file Left, Right and Space act on, named in the title because its header may be
    /// scrolled off. Read-only: the title is built from a shared state, so it names none
    /// until a frame has seeded the folds.
    fn current_path<'a>(
        state: &crate::tui::state::AppState,
        id: [u8; 20],
        diff: &'a crate::git::diff::CommitDiff,
    ) -> Option<&'a str> {
        use crate::tui::pane_manager::Window;
        let view = state.diff_views.get(&id)?;
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        fold_target(view.rows(), scroll).map(|file| diff.files[file].path.as_str())
    }

    /// Opens the diff window of `id` — a new one, or the one already open on that commit —
    /// and starts its load. `summary` names it until the diff arrives.
    pub(crate) fn open(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: [u8; 20],
        summary: String,
    ) {
        use crate::tui::pane_manager::Window;
        Self::load(state, main_tx, id, summary);
        crate::tui::focus::focus_window(state, Window::CommitDiff(id));
    }

    /// Starts loading the diff of `id` unless it is loaded or loading already.
    pub(crate) fn load(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: [u8; 20],
        summary: String,
    ) {
        use crate::git::diff::CommitDiff;
        use crate::signal::AppSignal;
        if !state.commit_diffs.begin(id) {
            return;
        }
        match state.repo.clone() {
            Some(repo) => {
                tokio::task::spawn_blocking(move || {
                    let result = crate::git::diff::load_commit_diff(&repo, id).map(|changes| {
                        Arc::new(CommitDiff {
                            summary,
                            lines: Arc::new(changes.lines),
                            files: changes.files,
                        })
                    });
                    crate::signal::send(&main_tx, AppSignal::CommitDiffLoaded { id, result });
                });
            }
            None => {
                crate::signal::send(
                    &main_tx,
                    AppSignal::CommitDiffLoaded {
                        id,
                        result: Err("open repository: not a git repository".to_string()),
                    },
                );
            }
        }
    }

    /// The search error the title bar shows instead of the commit, while it is fresh.
    fn shown_error(state: &crate::tui::state::AppState, id: [u8; 20]) -> Option<&str> {
        state
            .diff_searches
            .get(&id)
            .and_then(|search| search.error.as_ref())
            .filter(|(_, set_at)| set_at.elapsed() < ERROR_SHOWN_FOR)
            .map(|(message, _)| message.as_str())
    }

    /// What the window's `/` and `?` work with, kept in `AppState::diff_searches`.
    fn search_mut(
        state: &mut crate::tui::state::AppState,
        id: [u8; 20],
    ) -> &mut crate::tui::panes::commit_diff_pane::DiffSearchState {
        state.diff_searches.entry(id).or_default()
    }

    /// The loaded diff of `id`, with its folds seeded on the first look.
    fn view(
        state: &mut crate::tui::state::AppState,
        id: [u8; 20],
    ) -> Option<Arc<crate::git::diff::CommitDiff>> {
        use crate::tui::panes::commit_diff_pane::DiffViewState;
        use crate::tui::state::CommitLoad;
        let diff = match state.commit_diffs.get(id) {
            Some(CommitLoad::Ready(diff)) => Arc::clone(diff),
            _ => return None,
        };
        state
            .diff_views
            .entry(id)
            .or_insert_with(|| DiffViewState::new(&diff));
        Some(diff)
    }

    fn seeded_view(
        state: &mut crate::tui::state::AppState,
        id: [u8; 20],
    ) -> Option<&crate::tui::panes::commit_diff_pane::DiffViewState> {
        Self::view(state, id)?;
        state.diff_views.get(&id)
    }

    /// The extent is set here, not left to the next frame: a fold that just opened made the
    /// list longer than the last frame knew.
    fn scroll_to_row(state: &mut crate::tui::state::AppState, id: [u8; 20], row: usize) {
        use crate::tui::pane_manager::Window;
        let window = Window::CommitDiff(id);
        let page = state.pane_manager.scroll(&window).page_size.max(1);
        let Some(view) = state.diff_views.get(&id) else {
            return;
        };
        let extent = diff_extent(view.rows(), page);
        state.pane_manager.scroll_mut(&window).scroll_max = extent;
        state.pane_manager.scroll_mut(&window).scroll_to(row);
    }

    fn set_folded(
        state: &mut crate::tui::state::AppState,
        id: [u8; 20],
        file: usize,
        folded: bool,
    ) {
        use crate::tui::pane_manager::Window;
        let Some(diff) = Self::view(state, id) else {
            return;
        };
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        let Some(view) = state.diff_views.get_mut(&id) else {
            return;
        };
        let anchor = view.rows().get(scroll).copied();
        let hidden_in = file_at(view.rows(), scroll);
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

    fn toggle_file(state: &mut crate::tui::state::AppState, id: [u8; 20], file: usize) {
        let Some(folded) = Self::seeded_view(state, id).map(|view| view.is_folded(file)) else {
            return;
        };
        Self::set_folded(state, id, file, !folded);
    }

    /// Unfolds `file`, when the row is in one, and scrolls `target` to the top.
    fn reveal(
        state: &mut crate::tui::state::AppState,
        id: [u8; 20],
        file: Option<usize>,
        target: DiffRow,
    ) {
        if let Some(file) = file {
            Self::set_folded(state, id, file, false);
        }
        let Some(row) = state
            .diff_views
            .get(&id)
            .and_then(|view| view.rows().iter().position(|row| *row == target))
        else {
            return;
        };
        Self::scroll_to_row(state, id, row);
    }

    /// Steps to the next or previous stat row or file header. `false` when the diff is not
    /// there yet, or when Down has no header left below: the key then scrolls a row, so the
    /// last file can still be read.
    fn step_file(state: &mut crate::tui::state::AppState, id: [u8; 20], forward: bool) -> bool {
        use crate::tui::pane_manager::Window;
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        let Some(view) = Self::seeded_view(state, id) else {
            return false;
        };
        let rows = view.rows();
        let is_stop = |row: &DiffRow| matches!(row, DiffRow::Header(_) | DiffRow::Stat(_));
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

    /// The file of the stat row on top, the one Enter opens.
    fn top_stat(state: &crate::tui::state::AppState, id: [u8; 20]) -> Option<usize> {
        use crate::tui::pane_manager::Window;
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        match state
            .diff_views
            .get(&id)
            .and_then(|view| view.rows().get(scroll).copied())
        {
            Some(DiffRow::Stat(file)) => Some(file),
            Some(DiffRow::Header(_))
            | Some(DiffRow::Line(_))
            | Some(DiffRow::Total)
            | Some(DiffRow::Blank)
            | None => None,
        }
    }

    /// `false` when the row on top is no stat row.
    fn open_top_stat(state: &mut crate::tui::state::AppState, id: [u8; 20]) -> bool {
        if Self::view(state, id).is_none() {
            return false;
        }
        let Some(file) = Self::top_stat(state, id) else {
            return false;
        };
        Self::reveal(state, id, Some(file), DiffRow::Header(file));
        true
    }

    /// Whether the status bar owes an `Enter:Open`: Enter opens a file only for a stat row
    /// on top of a diff whose load came back, the gate `open_top_stat` has.
    pub(crate) fn enter_opens(state: &crate::tui::state::AppState, id: [u8; 20]) -> bool {
        use crate::tui::state::CommitLoad;
        matches!(state.commit_diffs.get(id), Some(CommitLoad::Ready(_)))
            && Self::top_stat(state, id).is_some()
    }

    /// Whether the status bar owes the fold keys: they act only where a file is the target
    /// of the row on top, in a diff whose load came back.
    pub(crate) fn folds_apply(state: &crate::tui::state::AppState, id: [u8; 20]) -> bool {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::CommitLoad;
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        matches!(state.commit_diffs.get(id), Some(CommitLoad::Ready(_)))
            && state
                .diff_views
                .get(&id)
                .is_some_and(|view| fold_target(view.rows(), scroll).is_some())
    }

    fn fold_current(state: &mut crate::tui::state::AppState, id: [u8; 20], folded: Option<bool>) {
        use crate::tui::pane_manager::Window;
        let scroll = state.pane_manager.scroll(&Window::CommitDiff(id)).offset;
        let Some(file) =
            Self::seeded_view(state, id).and_then(|view| fold_target(view.rows(), scroll))
        else {
            return;
        };
        match folded {
            Some(folded) => Self::set_folded(state, id, file, folded),
            None => Self::toggle_file(state, id, file),
        }
    }

    pub(crate) fn handle_mouse(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        mouse: MouseInput,
        id: [u8; 20],
    ) -> bool {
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
            Some(DiffRow::Stat(file)) => {
                let file = *file;
                Self::reveal(state, id, Some(file), DiffRow::Header(file));
                true
            }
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
        &[(text.to_string(), bg_style)],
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
        let Some(id) = self.active_commit(state) else {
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
        use crate::tui::pane_manager::Window;
        use crate::tui::state::SearchDirection;
        throws_with_return!({
            let Some(id) = self.active_commit(&global_data.state) else {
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
                match &input_event {
                    InputEvent::Keyboard(KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::Enter),
                    }) => {
                        Self::commit_search(state, id);
                        Self::search_mut(state, id).input = None;
                        Self::repaint_when_error_expires(global_data, id);
                        return Ok(EventPropagation::ConsumedRender);
                    }
                    InputEvent::Keyboard(KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::Esc),
                    }) => {
                        Self::search_mut(state, id).input = None;
                        return Ok(EventPropagation::ConsumedRender);
                    }
                    _ => {
                        if let Some(input) = Self::search_mut(state, id).input.as_mut() {
                            input.handle_key(&input_event);
                        }
                        return Ok(EventPropagation::ConsumedRender);
                    }
                }
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character(c @ ('/' | '?')),
            }) = input_event
            {
                let search = Self::search_mut(state, id);
                let prefill = search
                    .search
                    .as_ref()
                    .map(|search| search.pattern.clone())
                    .unwrap_or_default();
                search.direction = match c {
                    '?' => SearchDirection::Backward,
                    _ => SearchDirection::Forward,
                };
                search.input = Some(crate::tui::widgets::input_line::InputLine::with_text(
                    prefill,
                ));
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
                    match direction {
                        SearchDirection::Forward => SearchDirection::Backward,
                        SearchDirection::Backward => SearchDirection::Forward,
                    }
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
                    key: Key::SpecialKey(SpecialKey::Enter),
                }) => {
                    if Self::open_top_stat(state, id) {
                        return Ok(EventPropagation::ConsumedRender);
                    }
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character(' '),
                }) => {
                    Self::fold_current(state, id, None);
                    return Ok(EventPropagation::ConsumedRender);
                }
                InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::SpecialKey(key @ (SpecialKey::Left | SpecialKey::Right)),
                }) => {
                    Self::fold_current(state, id, Some(key == SpecialKey::Left));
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

            let Some(id) = self.active_commit(&global_data.state) else {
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
                    let frame = paint_diff(
                        &mut render_ops,
                        &state.theme,
                        origin,
                        total_rows,
                        pane_width,
                        &DiffView {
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
                diff_extent(view.rows(), page_size)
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
        id: [u8; 20],
    ) {
        use crate::signal::AppSignal;
        if global_data
            .state
            .diff_searches
            .get(&id)
            .is_none_or(|search| search.error.is_none())
        {
            return;
        }
        let main_tx = global_data.main_thread_channel_sender.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ERROR_SHOWN_FOR).await;
            crate::signal::try_send(&main_tx, AppSignal::Redraw);
        });
    }
}

/// The matches of a search in a diff: `(line, start, end)` per diff line, the byte range
/// being line-local so it can be cut at the wrap points when the line is painted. A
/// `diff --git` line is shown as its file's header, not as itself, so nothing in it is a
/// match to land on.
pub(crate) fn diff_matches(
    lines: &[crate::git::diff::DiffLine],
    search: &crate::tui::state::TextSearch,
) -> Vec<(usize, usize, usize)> {
    use crate::git::diff::DiffKind;
    let mut found = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if line.kind == DiffKind::FileHeader {
            continue;
        }
        for matched in search.regex.find_iter(&line.text) {
            if matched.start() < matched.end() {
                found.push((index, matched.start(), matched.end()));
            }
        }
    }
    found
}

impl CommitDiffPaneComponent {
    /// Commits the search typed in the title bar. An empty pattern clears the search; a bad
    /// regex leaves any prior one intact and says so; a good one jumps to its first match.
    fn commit_search(state: &mut crate::tui::state::AppState, id: [u8; 20]) {
        use crate::tui::state::SearchDirection;
        use crate::tui::state::TextSearch;
        let Some(line) = state
            .diff_searches
            .get(&id)
            .and_then(|search| search.input.as_ref())
        else {
            return;
        };
        let pattern = line.text().to_string();
        let direction = state
            .diff_searches
            .get(&id)
            .map_or(SearchDirection::Forward, |search| search.direction);
        let search = Self::search_mut(state, id);
        if pattern.is_empty() {
            search.search = None;
            // The title bar shows the error of a pattern that is gone otherwise.
            search.error = None;
            return;
        }
        match regex::Regex::new(&pattern) {
            Ok(regex) => {
                search.search = Some(TextSearch {
                    pattern,
                    regex,
                    direction,
                    current: None,
                });
                search.error = None;
                Self::goto_match(state, id, direction);
            }
            Err(error) => {
                search.error = Some((format!("bad regex: {error}"), Instant::now()));
            }
        }
    }

    /// Moves the active search of `id` to the next match in `direction`, wrapping, and
    /// scrolls that diff line to the top of the window, opening the file it is in: a match
    /// in a folded file is still a match.
    fn goto_match(
        state: &mut crate::tui::state::AppState,
        id: [u8; 20],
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
                    view.rows()
                        .iter()
                        .skip(scroll)
                        .take(view.shown())
                        .any(|row| *row == DiffRow::Line(line))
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
        let matches = diff_matches(&lines, search);
        if matches.is_empty() {
            Self::search_mut(state, id).error = Some(("no matches".to_string(), Instant::now()));
            if let Some(search) = state
                .diff_searches
                .get_mut(&id)
                .and_then(|stored| stored.search.as_mut())
            {
                search.current = None;
            }
            return;
        }
        let from = state
            .diff_views
            .get(&id)
            .and_then(|view| line_at(view.rows(), &diff.files, scroll))
            .unwrap_or(0);
        let Some((line, start, _end)) = search.step(&matches, from, direction) else {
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
        Self::reveal(state, id, file, DiffRow::Line(line));
    }
}

/// The colors of the diff row kinds.
fn kind_color(
    kind: crate::git::diff::DiffKind,
    theme: &crate::tui::theme::HelixTheme,
) -> crate::tui::theme::Color {
    use crate::git::diff::DiffKind;
    match kind {
        DiffKind::FileHeader | DiffKind::File => theme.color_for_scope("function"),
        DiffKind::Hunk => theme.color_for_scope("diff.delta"),
        DiffKind::Add => theme.color_for_scope("diff.plus"),
        DiffKind::Del => theme.color_for_scope("diff.minus"),
        DiffKind::Context => theme.ui.text,
    }
}

pub(crate) struct DiffView<'a> {
    pub lines: &'a [crate::git::diff::DiffLine],
    pub files: &'a [crate::git::diff::DiffFile],
    pub rows: &'a [DiffRow],
    pub collapsed: &'a std::collections::HashSet<usize>,
    pub search: Option<&'a crate::tui::state::TextSearch>,
    pub scroll: usize,
}

pub(crate) struct PaintedDiff {
    /// The rows of the list that make one page of PageUp/PageDown: a list row cut by the
    /// bottom of the pane is left out unless it is the only one, and the blank rows under
    /// the end of the list count, so a short list still pages by the pane.
    pub page: usize,
    /// The rows of the list that are on screen, a cut one included.
    pub shown: usize,
    /// What each screen row showed.
    pub hits: Vec<DiffRow>,
}

/// A line, header or total longer than the pane wraps, and its continuation rows are
/// indented.
pub(crate) fn paint_diff(
    render_ops: &mut RenderOpIRVec,
    theme: &crate::tui::theme::HelixTheme,
    origin: VPPos,
    height: usize,
    pane_width: usize,
    view: &DiffView<'_>,
) -> PaintedDiff {
    let scroll = view.scroll;
    let mut hits = Vec::new();
    let bg = theme.ui.background;
    let bg_style = theme.ui.text.on(bg);
    let current_bg_style = theme.ui.text.on(theme.ui.selection);
    let current_file = file_at(view.rows, scroll);
    let layout = StatLayout::new(view.files, pane_width);
    let mut painted = 0;
    let mut cut = false;
    let mut row = 0;
    let mut index = scroll;
    while row < height {
        let Some(shown) = view.rows.get(index) else {
            break;
        };
        let current = match *shown {
            DiffRow::Header(file) => current_file == Some(file),
            DiffRow::Stat(_) => index == scroll,
            DiffRow::Line(_) | DiffRow::Total | DiffRow::Blank => false,
        };
        let screen_rows: Vec<Vec<(String, TuiStyle)>> = match *shown {
            DiffRow::Line(line) => line_rows(view, line, pane_width, theme),
            DiffRow::Header(file) => wrap_runs(
                &header_runs(
                    &view.files[file],
                    view.collapsed.contains(&file),
                    current,
                    theme,
                ),
                pane_width,
            ),
            DiffRow::Stat(file) => {
                vec![layout.runs(
                    &view.files[file],
                    view.collapsed.contains(&file),
                    current,
                    theme,
                )]
            }
            DiffRow::Total => wrap_runs(&[(total_text(view.files), bg_style)], pane_width),
            DiffRow::Blank => vec![Vec::new()],
        };
        let row_bg = if current { current_bg_style } else { bg_style };
        for runs in screen_rows {
            if row >= height {
                cut = true;
                break;
            }
            crate::tui::widgets::text_row::paint_row(
                render_ops, origin, row, pane_width, row_bg, &runs,
            );
            hits.push(*shown);
            row += 1;
        }
        index += 1;
        painted += 1;
    }
    let shown = painted;
    // A row of the list that did not fit whole is not part of the page: paging by it would
    // scroll past the rest of it.
    if cut && painted > 1 {
        painted -= 1;
    }
    // Without them the scrollbar takes a diff that fits for one that scrolls.
    painted += height - row;
    while row < height {
        crate::tui::widgets::text_row::paint_row(
            render_ops,
            origin,
            row,
            pane_width,
            bg_style,
            &[],
        );
        row += 1;
    }
    PaintedDiff {
        page: painted,
        shown,
        hits,
    }
}

fn line_rows(
    view: &DiffView<'_>,
    index: usize,
    pane_width: usize,
    theme: &crate::tui::theme::HelixTheme,
) -> Vec<Vec<(String, TuiStyle)>> {
    let line = &view.lines[index];
    let style = kind_color(line.kind, theme).on(theme.ui.background);
    // The match ranges on this line, so a wrapped row can paint the ones it shows without
    // asking the regex again.
    let found: Vec<(usize, usize, TuiStyle)> = match view.search {
        Some(search) => search
            .regex
            .find_iter(&line.text)
            .filter(|found| found.start() < found.end())
            .map(|found| {
                let current = search.current == Some((index, found.start()));
                let bg = if current {
                    theme.ui.selection
                } else {
                    theme.ui.matched
                };
                let marked =
                    crate::tui::widgets::contrast::ensure_readable_fg(theme.ui.text, bg).on(bg);
                (found.start(), found.end(), marked)
            })
            .collect(),
        None => Vec::new(),
    };
    let indent = indent_for(pane_width, LINE_INDENT);
    wrap_indented(&line.text, pane_width, LINE_INDENT)
        .into_iter()
        .enumerate()
        .map(|(part, (piece_start, piece))| {
            let indent = if part > 0 { indent } else { 0 };
            styled_runs(piece, piece_start, indent, &found, style)
        })
        .collect()
}

fn readable_on(
    theme: &crate::tui::theme::HelixTheme,
    current: bool,
    color: crate::tui::theme::Color,
) -> TuiStyle {
    let bg = if current {
        theme.ui.selection
    } else {
        theme.ui.background
    };
    crate::tui::widgets::contrast::ensure_readable_fg(color, bg).on(bg)
}

fn fold_marker(folded: bool) -> &'static str {
    if folded { ">" } else { "v" }
}

fn header_runs(
    file: &crate::git::diff::DiffFile,
    folded: bool,
    current: bool,
    theme: &crate::tui::theme::HelixTheme,
) -> Vec<(String, TuiStyle)> {
    use crate::git::diff::DiffKind;
    use crate::git::diff::FileStatus;
    let readable = |color| readable_on(theme, current, color);
    let name = readable(kind_color(DiffKind::FileHeader, theme)) + new_style!(bold);
    let text = readable(theme.ui.text);
    let mut runs = vec![
        (format!("{} ", fold_marker(folded)), name),
        (file.path.clone(), name),
    ];
    match file.status {
        FileStatus::Added => runs.push((" (new)".to_string(), text)),
        FileStatus::Deleted => runs.push((" (deleted)".to_string(), text)),
        FileStatus::Modified => {}
    }
    if file.binary {
        runs.push((" bin".to_string(), text));
    } else {
        runs.push((
            format!(" +{}", file.added),
            readable(theme.color_for_scope("diff.plus")),
        ));
        runs.push((
            format!(" -{}", file.removed),
            readable(theme.color_for_scope("diff.minus")),
        ));
    }
    runs
}

/// The rows `runs` fill: wrapped as one string, so a long header or total takes more rows
/// instead of pushing its counts off the edge, each cut keeping its runs' styles.
fn wrap_runs(runs: &[(String, TuiStyle)], pane_width: usize) -> Vec<Vec<(String, TuiStyle)>> {
    let text: String = runs.iter().map(|(text, _)| text.as_str()).collect();
    let mut spans = Vec::new();
    let mut at = 0;
    for (text, style) in runs {
        spans.push((at, at + text.len(), *style));
        at += text.len();
    }
    let base = runs.first().map(|(_, style)| *style).unwrap_or_default();
    let indent = indent_for(pane_width, HEADER_INDENT);
    wrap_indented(&text, pane_width, HEADER_INDENT)
        .into_iter()
        .enumerate()
        .map(|(part, (start, piece))| {
            let indent = if part > 0 { indent } else { 0 };
            styled_runs(piece, start, indent, &spans, base)
        })
        .collect()
}

/// The `N files changed, X insertions(+), Y deletions(-)` line under the stat rows, with
/// git's wording: a part with nothing to count is left out.
fn total_text(files: &[crate::git::diff::DiffFile]) -> String {
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let added: usize = files.iter().map(|file| file.added).sum();
    let removed: usize = files.iter().map(|file| file.removed).sum();
    let mut text = format!(" {} changed", plural(files.len(), "file", "files"));
    if added > 0 {
        text.push_str(&format!(
            ", {}(+)",
            plural(added, "insertion", "insertions")
        ));
    }
    if removed > 0 {
        text.push_str(&format!(
            ", {}(-)",
            plural(removed, "deletion", "deletions")
        ));
    }
    text
}

/// The columns of the stat rows, shared by all of them so their bars line up.
struct StatLayout {
    name_width: usize,
    count_width: usize,
    bar_width: usize,
    most_changed: usize,
}

impl StatLayout {
    const FIXED: usize = 2 + 3 + 1;

    fn new(files: &[crate::git::diff::DiffFile], pane_width: usize) -> Self {
        use crate::tui::widgets::text_layout::display_width;
        let most_changed = files
            .iter()
            .filter(|file| !file.binary)
            .map(|file| file.added + file.removed)
            .max()
            .unwrap_or(0);
        let mut count_width = most_changed.to_string().len();
        if files.iter().any(|file| file.binary) {
            count_width = count_width.max("bin".len());
        }
        let room = pane_width.saturating_sub(Self::FIXED + count_width);
        let longest = files
            .iter()
            .map(|file| display_width(&file.path))
            .max()
            .unwrap_or(0);
        let name_width = longest.min(room.saturating_sub(MIN_BAR_WIDTH).max(room / 2));
        Self {
            name_width,
            count_width,
            bar_width: room - name_width,
            most_changed,
        }
    }

    /// Scaled down as git does when the largest change outgrows the bar, so a change never
    /// shows as nothing.
    fn scaled(&self, count: usize) -> usize {
        if self.most_changed <= self.bar_width || count == 0 {
            count
        } else {
            1 + count * self.bar_width.saturating_sub(1) / self.most_changed
        }
    }

    /// The `+` and `-` bars split one scaled total, as git splits it, so both together never
    /// take more columns than the bar has.
    fn bars(&self, added: usize, removed: usize) -> (usize, usize) {
        let mut total = self.scaled(added + removed);
        if added > 0 && removed > 0 {
            total = total.max(2);
        }
        // Both signs want a column each, but a bar of one has only one: the larger change
        // gets it.
        total = total.min(self.bar_width);
        let smaller = |count| self.scaled(count).min(total.saturating_sub(1));
        if added < removed {
            let plus = smaller(added);
            (plus, total - plus)
        } else {
            let minus = smaller(removed);
            (total - minus, minus)
        }
    }

    /// `current`: the row is on top, where Enter opens its file.
    fn runs(
        &self,
        file: &crate::git::diff::DiffFile,
        folded: bool,
        current: bool,
        theme: &crate::tui::theme::HelixTheme,
    ) -> Vec<(String, TuiStyle)> {
        use crate::git::diff::DiffKind;
        let readable = |color| readable_on(theme, current, color);
        let text = readable(theme.ui.text);
        let name = fit_path(&file.path, self.name_width);
        let pad = self
            .name_width
            .saturating_sub(crate::tui::widgets::text_layout::display_width(&name));
        let count = if file.binary {
            "bin".to_string()
        } else {
            (file.added + file.removed).to_string()
        };
        let mut runs = vec![
            (format!("{} ", fold_marker(folded)), text),
            (name, readable(kind_color(DiffKind::FileHeader, theme))),
            (
                format!(
                    "{} | {count:>width$} ",
                    " ".repeat(pad),
                    width = self.count_width
                ),
                text,
            ),
        ];
        if !file.binary {
            let (plus, minus) = self.bars(file.added, file.removed);
            runs.push((
                "+".repeat(plus),
                readable(theme.color_for_scope("diff.plus")),
            ));
            runs.push((
                "-".repeat(minus),
                readable(theme.color_for_scope("diff.minus")),
            ));
        }
        runs
    }
}

/// `path` cut to `width` columns from the left, as git cuts it: the end of a path names
/// the file, the start only the directories it is in.
fn fit_path(path: &str, width: usize) -> String {
    use crate::tui::widgets::text_layout::display_width;
    use unicode_segmentation::UnicodeSegmentation;
    if display_width(path) <= width {
        return path.to_string();
    }
    let ellipsis = if width > 3 { "..." } else { "" };
    let mut kept = String::new();
    let mut used = display_width(ellipsis);
    for grapheme in path.graphemes(true).rev() {
        let w = display_width(grapheme);
        if used + w > width {
            break;
        }
        kept.insert_str(0, grapheme);
        used += w;
    }
    format!("{ellipsis}{kept}")
}

/// The runs one wrapped row is painted as: `base`, cut where a styled span begins and ends,
/// behind `indent` blank columns. A span crossing a wrap point shows on both rows, cut at
/// the edge of each.
fn styled_runs(
    piece: &str,
    piece_start: usize,
    indent: usize,
    spans: &[(usize, usize, TuiStyle)],
    base: TuiStyle,
) -> Vec<(String, TuiStyle)> {
    let mut runs: Vec<(String, TuiStyle)> = Vec::new();
    if indent > 0 {
        runs.push((" ".repeat(indent), base));
    }
    let piece_end = piece_start + piece.len();
    let mut at = 0;
    for &(lo, hi, style) in spans {
        let lo = lo.max(piece_start);
        let hi = hi.min(piece_end);
        if lo >= hi {
            continue;
        }
        let (local_lo, local_hi) = (lo - piece_start, hi - piece_start);
        if local_lo > at {
            runs.push((piece[at..local_lo].to_string(), base));
        }
        runs.push((piece[local_lo..local_hi].to_string(), style));
        at = local_hi;
    }
    if at < piece.len() {
        runs.push((piece[at..].to_string(), base));
    }
    runs
}

/// The rows `text` fills at `width`, each with its byte offset: the first as it stands, the
/// rest wrapped `indent` columns tighter so a continuation row keeps its indent.
fn wrap_indented(text: &str, width: usize, indent: usize) -> Vec<(usize, &str)> {
    let width = width.max(1);
    crate::tui::widgets::text_layout::wrap_rows(text, width, width.saturating_sub(indent).max(1))
}

/// A pane no wider than the indent has no room for it, and shows its text from the edge.
fn indent_for(width: usize, indent: usize) -> usize {
    if width > indent { indent } else { 0 }
}

/// The search a diff window's `/` and `?` work with, and the input being typed into it.
#[derive(Clone, Default)]
pub struct DiffSearchState {
    /// The direction the input was opened in, which the title bar's prompt also names.
    pub direction: crate::tui::state::SearchDirection,
    /// The input being typed; `None` when the search bar is closed.
    pub input: Option<crate::tui::widgets::input_line::InputLine>,
    pub search: Option<crate::tui::state::TextSearch>,
    /// The last search error and when it was set, shown in the title bar for a few seconds.
    pub error: Option<(String, std::time::Instant)>,
}

impl DiffSearchState {
    /// The key that opens the search bar, as the title bar shows it.
    pub fn prompt(&self) -> &'static str {
        use crate::tui::state::SearchDirection;
        match self.direction {
            SearchDirection::Backward => "?",
            SearchDirection::Forward => "/",
        }
    }
}

/// Which files of a diff window are folded down to their header, by index into
/// `CommitDiff::files`, and the list of rows that leaves visible.
///
/// The rows are rebuilt only when a fold changes, so a frame and a keypress read them
/// instead of walking every diff line again.
#[derive(Clone, Debug)]
pub struct DiffViewState {
    collapsed: std::collections::HashSet<usize>,
    rows: Vec<crate::tui::panes::commit_diff_pane::DiffRow>,
    /// The rows the last frame had on screen, a cut one included: a match on that cut row
    /// is still one the reader sees, so `n` goes on from it.
    shown: usize,
}

impl DiffViewState {
    pub fn new(diff: &crate::git::diff::CommitDiff) -> Self {
        let collapsed = crate::tui::panes::commit_diff_pane::default_collapsed(&diff.files);
        let rows = crate::tui::panes::commit_diff_pane::diff_rows(
            diff.lines.len(),
            &diff.files,
            &collapsed,
        );
        Self {
            collapsed,
            rows,
            shown: 0,
        }
    }

    pub fn is_folded(&self, file: usize) -> bool {
        self.collapsed.contains(&file)
    }

    pub fn collapsed(&self) -> &std::collections::HashSet<usize> {
        &self.collapsed
    }

    pub fn rows(&self) -> &[crate::tui::panes::commit_diff_pane::DiffRow] {
        &self.rows
    }

    pub fn shown(&self) -> usize {
        self.shown
    }

    pub fn set_shown(&mut self, shown: usize) {
        self.shown = shown;
    }

    /// `false` when `file` already was in that state, and the rows stayed as they were.
    pub fn set_folded(
        &mut self,
        diff: &crate::git::diff::CommitDiff,
        file: usize,
        folded: bool,
    ) -> bool {
        let changed = if folded {
            self.collapsed.insert(file)
        } else {
            self.collapsed.remove(&file)
        };
        if changed {
            self.rows = crate::tui::panes::commit_diff_pane::diff_rows(
                diff.lines.len(),
                &diff.files,
                &self.collapsed,
            );
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pane_manager::Side;

    fn theme() -> crate::tui::theme::HelixTheme {
        crate::tui::theme::HelixTheme::from_name("adwaita-light").expect("bundled theme")
    }

    /// The text of the rows `wrap_indented` answers for a diff line, their offsets dropped.
    fn texts(text: &str, width: usize) -> Vec<&str> {
        wrap_indented(text, width, LINE_INDENT)
            .into_iter()
            .map(|(_, row)| row)
            .collect()
    }

    fn paint_lines(
        height: usize,
        width: usize,
        lines: &[crate::git::diff::DiffLine],
        scroll: usize,
        search: Option<&crate::tui::state::TextSearch>,
    ) -> (RenderOpIRVec, usize) {
        let rows = diff_rows(lines.len(), &[], &std::collections::HashSet::new());
        let collapsed = std::collections::HashSet::new();
        let mut ops = RenderOpIRVec::new();
        let painted = paint_diff(
            &mut ops,
            &theme(),
            vp_col(0) + vp_row(0),
            height,
            width,
            &DiffView {
                lines,
                files: &[],
                rows: &rows,
                collapsed: &collapsed,
                search,
                scroll,
            },
        )
        .page;
        (ops, painted)
    }

    /// What loading the commit that turns each file's first content into its second
    /// (`None`: the file is absent) gives, the way the window gets it.
    fn commit_changes(
        files: &[(&str, Option<&str>, Option<&str>)],
    ) -> crate::git::diff::CommitChanges {
        use crate::util::test_support::commit;
        use crate::util::test_support::git;
        use crate::util::test_support::temp_repo;
        let (_tmp, root) = temp_repo();
        commit(&root, ".keep", "", "base");
        for (path, before, _) in files {
            if let Some(before) = before {
                let file = root.join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, before).unwrap();
            }
        }
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "before"]);
        for (path, _, after) in files {
            match after {
                Some(after) => {
                    let file = root.join(path);
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(file, after).unwrap();
                }
                None => std::fs::remove_file(root.join(path)).unwrap(),
            }
        }
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "after"]);
        let id = git(&root, &["rev-parse", "HEAD"]);
        let mut bytes = [0u8; 20];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&id[index * 2..index * 2 + 2], 16).unwrap();
        }
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).unwrap();
        crate::git::diff::load_commit_diff(&repo, bytes).unwrap()
    }

    /// Diff lines with no file behind them, for what only reads lines.
    fn plain_changes(text: &str) -> crate::git::diff::CommitChanges {
        crate::git::diff::CommitChanges {
            lines: crate::git::diff::classify_diff(text),
            files: Vec::new(),
        }
    }

    fn three_files() -> crate::git::diff::CommitChanges {
        commit_changes(&[
            ("src/a.rs", Some("old\ncontext\n"), Some("new\ncontext\n")),
            ("vendor/Cargo.lock", Some("v1\n"), Some("v2\n")),
            ("w/b.rs", Some("left\n"), Some("right\n")),
        ])
    }

    fn lines_of(texts: &[&str]) -> Vec<crate::git::diff::DiffLine> {
        use crate::git::diff::DiffKind;
        texts
            .iter()
            .map(|text| crate::git::diff::DiffLine {
                kind: DiffKind::Context,
                text: (*text).to_string(),
            })
            .collect()
    }

    #[test]
    fn a_diff_line_shorter_than_the_pane_is_one_row() {
        assert_eq!(texts("context", 40), ["context"]);
        assert_eq!(texts("", 40), [""]);
    }

    /// A wrapped line loses only the whitespace it broke on: every other character of it
    /// survives, at whatever width it is wrapped.
    #[test]
    fn wrapping_a_diff_line_keeps_every_character_of_it() {
        let text = "+ a line with several words in it and a long tail abcdef";
        for width in 1..40 {
            let rows = wrap_indented(text, width, LINE_INDENT);
            let kept: String = rows
                .iter()
                .map(|(_, text)| *text)
                .collect::<String>()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let expected: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            assert_eq!(kept, expected, "width {width}: {rows:?}");
        }
    }

    /// A continuation row is painted with one column of indent, so it is wrapped one
    /// column tighter than the first.
    #[test]
    fn a_wrapped_diff_line_indents_its_continuation_rows_one_column() {
        use crate::tui::widgets::text_layout::display_width;
        let text = "a rather long line of context that has to wrap somewhere";
        for width in 8..40 {
            let rows = texts(text, width);
            assert!(display_width(rows[0]) <= width, "width {width}");
            for row in &rows[1..] {
                assert!(display_width(row) < width, "width {width}: {row:?}");
            }
        }
    }

    /// A page is the logical lines painted and the blank rows under the end, so a wrapped
    /// line never costs the diff a line that paging then skips over.
    #[test]
    fn a_painted_diff_counts_the_logical_lines_it_showed_not_the_rows() {
        let lines = lines_of(&["line 0", "line 1", "line 2", "line 3", "line 4"]);
        assert_eq!(
            paint_lines(2, 40, &lines, 0, None).1,
            2,
            "two rows show two logical lines when nothing wraps"
        );
        assert_eq!(
            paint_lines(2, 40, &lines, 4, None).1,
            2,
            "scrolled to the end, one logical line is left and a blank row completes the page"
        );
        assert_eq!(paint_lines(2, 40, &[], 0, None).1, 2);

        // One line long enough to take both rows: it is still one line, so a page of two
        // rows is a page of one line and the next page starts at the second.
        let long = lines_of(&["a line long enough to wrap in a pane two columns wide", "b"]);
        assert_eq!(paint_lines(2, 2, &long, 0, None).1, 1);
    }

    #[test]
    fn the_page_is_the_pane_wherever_the_list_ends() {
        let changes = three_files();
        let collapsed = std::collections::HashSet::new();
        let rows = diff_rows(changes.lines.len(), &changes.files, &collapsed);
        let last_header = rows
            .iter()
            .position(|row| *row == DiffRow::Header(2))
            .expect("a header");
        for scroll in [0, last_header] {
            let mut ops = RenderOpIRVec::new();
            let frame = paint_diff(
                &mut ops,
                &theme(),
                vp_col(0) + vp_row(0),
                24,
                60,
                &DiffView {
                    lines: &changes.lines,
                    files: &changes.files,
                    rows: &rows,
                    collapsed: &collapsed,
                    search: None,
                    scroll,
                },
            );
            assert_eq!(frame.page, 24, "scroll {scroll}");
        }
    }

    #[test]
    fn a_title_names_the_commit_and_its_summary_once_the_diff_is_there() {
        use crate::git::diff::CommitDiff;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        let id = [7u8; 20];
        let short = crate::git::short_id(&id);
        assert_eq!(
            CommitDiffPaneComponent::title(&state, id),
            format!("commit {short}")
        );
        state.commit_diffs.finish(
            id,
            Ok(Arc::new(CommitDiff {
                summary: "fix: a bug".to_string(),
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
        let window = Window::CommitDiff([7u8; 20]);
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
        [u8; 20],
    ) {
        use crate::git::diff::CommitDiff;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let id = [7u8; 20];
        let mut state = AppState::blank_for_test();
        state
            .pane_manager
            .push_window(Window::CommitDiff(id), Side::After);
        state.pane_manager.set_focus(Window::CommitDiff(id));
        state.commit_diffs.finish(
            id,
            Ok(Arc::new(CommitDiff {
                summary: "feat: one".to_string(),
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
        // Under the stat row, the total, a blank, the header and three diff lines.
        assert_eq!(global.state.pane_manager.scroll(&window).offset, 7);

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

    /// A match long enough to wrap shows on both of its rows: the marker is cut at the edge
    /// of each row, not dropped from the continuation.
    #[test]
    fn a_match_spanning_a_wrap_point_is_painted_on_both_rows() {
        use crate::tui::state::SearchDirection;
        use crate::tui::state::TextSearch;
        let theme = theme();
        let lines = lines_of(&["abcdefghij"]);
        let search = TextSearch {
            pattern: "defghij".to_string(),
            regex: regex::Regex::new("defghij").expect("regex"),
            direction: SearchDirection::Forward,
            current: None,
        };
        // Four columns the first row, three the rest: `abcd`, then `efg`, then `hij`.
        let (ops, _) = paint_lines(4, 4, &lines, 0, Some(&search));
        let matched: Vec<String> = ops
            .iter()
            .filter_map(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, style)
                    if style.as_ref().and_then(|style| style.color_bg)
                        == theme.ui.matched.tui() =>
                {
                    Some(text.to_string())
                }
                _ => None,
            })
            .collect();
        // `d` ends the first row, `efg` fills the second, `hij` the third: the whole match,
        // cut at each edge, with no piece of it dropped.
        assert_eq!(matched, ["d", "efg", "hij"]);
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
            state.error.as_ref().map(|(message, _)| message.as_str()),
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
                .is_some_and(|(message, _)| message.starts_with("bad regex")),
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

    fn scroll_of(global: &crate::tui::test_support::GlobalDataForTests, id: [u8; 20]) -> usize {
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

    #[test]
    fn lockfiles_the_knowledge_base_and_deleted_files_start_folded() {
        use crate::git::diff::DiffFile;
        use crate::git::diff::FileStatus;
        let file = |path: &str, status, binary| DiffFile {
            path: path.to_string(),
            status,
            lines: 0..1,
            added: 0,
            removed: 0,
            binary,
        };
        assert!(folded_by_default(&file(
            "Cargo.lock",
            FileStatus::Modified,
            false
        )));
        assert!(folded_by_default(&file(
            "xtask/Cargo.lock",
            FileStatus::Modified,
            false
        )));
        assert!(folded_by_default(&file(
            "docs/knowledge/tui/a.md",
            FileStatus::Added,
            false
        )));
        assert!(!folded_by_default(&file(
            "logo.png",
            FileStatus::Modified,
            true
        )));
        assert!(!folded_by_default(&file(
            "assets/old.png",
            FileStatus::Deleted,
            true
        )));
        assert!(folded_by_default(&file(
            "src/gone.rs",
            FileStatus::Deleted,
            false
        )));
        assert!(!folded_by_default(&file(
            "src/main.rs",
            FileStatus::Modified,
            false
        )));
        assert!(!folded_by_default(&file(
            "MyCargo.lock",
            FileStatus::Modified,
            false
        )));
        assert!(!folded_by_default(&file(
            "docs/knowledgeable.md",
            FileStatus::Added,
            false
        )));
    }

    #[test]
    fn a_folded_file_shows_only_its_header() {
        let changes = three_files();
        let collapsed = std::collections::HashSet::from([1]);
        let rows = diff_rows(changes.lines.len(), &changes.files, &collapsed);
        let mut expected = vec![
            DiffRow::Stat(0),
            DiffRow::Stat(1),
            DiffRow::Stat(2),
            DiffRow::Total,
            DiffRow::Blank,
            DiffRow::Header(0),
        ];
        expected.extend((1..7).map(DiffRow::Line));
        expected.push(DiffRow::Header(1));
        expected.push(DiffRow::Header(2));
        expected.extend((14..19).map(DiffRow::Line));
        assert_eq!(rows, expected);
        assert_eq!(
            diff_rows(changes.lines.len(), &changes.files, &Default::default()).len(),
            5 + 19,
            "open, every line but the `diff --git` ones is a row under its header"
        );
    }

    #[test]
    fn the_total_row_counts_as_git_does() {
        let changes = three_files();
        assert_eq!(
            total_text(&changes.files),
            " 3 files changed, 3 insertions(+), 3 deletions(-)"
        );
        assert_eq!(
            total_text(&changes.files[..1]),
            " 1 file changed, 1 insertion(+), 1 deletion(-)"
        );
        let added = commit_changes(&[("n", None, Some("x\n"))]);
        assert_eq!(total_text(&added.files), " 1 file changed, 1 insertion(+)");
    }

    #[test]
    fn a_stat_row_fits_the_pane() {
        use crate::git::diff::DiffFile;
        use crate::git::diff::FileStatus;
        use crate::tui::widgets::text_layout::display_width;
        let theme = theme();
        let files = [
            DiffFile {
                path: "a/very/long/directory/name/that/goes/on/file.rs".to_string(),
                status: FileStatus::Modified,
                lines: 0..1,
                added: 300,
                removed: 100,
                binary: false,
            },
            DiffFile {
                path: "b.rs".to_string(),
                status: FileStatus::Modified,
                lines: 1..2,
                added: 0,
                removed: 1,
                binary: false,
            },
        ];
        let layout = StatLayout::new(&files, 40);
        for file in &files {
            let runs = layout.runs(file, false, false, &theme);
            let width: usize = runs.iter().map(|(text, _)| display_width(text)).sum();
            assert!(width <= 40, "{runs:?}");
        }
        let long = layout.runs(&files[0], false, false, &theme);
        assert!(
            long[1].0.starts_with("...") && long[1].0.ends_with("file.rs"),
            "{long:?}"
        );
        let short = layout.runs(&files[1], false, false, &theme);
        assert_eq!(short.last().map(|(bar, _)| bar.as_str()), Some("-"));
    }

    /// The `+` and `-` bars of a file split one scaled total, so a file at the top of the
    /// scale fills the bar and no more, and a part that changed never shows as nothing.
    #[test]
    fn the_bars_of_a_file_fill_no_more_than_the_bar() {
        let layout = StatLayout {
            name_width: 1,
            count_width: 2,
            bar_width: 10,
            most_changed: 12,
        };
        for added in 0..=12 {
            for removed in 0..=12 - added {
                let (plus, minus) = layout.bars(added, removed);
                assert!(plus + minus <= 10, "{added} {removed}: {plus} {minus}");
                assert_eq!(plus > 0, added > 0, "{added} {removed}: {plus} {minus}");
                assert_eq!(minus > 0, removed > 0, "{added} {removed}: {plus} {minus}");
            }
        }
        assert_eq!(layout.bars(4, 8), (4, 6));
    }

    #[test]
    fn a_bar_too_narrow_for_both_signs_gives_the_column_to_the_larger() {
        let layout = StatLayout {
            name_width: 1,
            count_width: 2,
            bar_width: 1,
            most_changed: 12,
        };
        assert_eq!(layout.bars(1, 5), (0, 1));
        assert_eq!(layout.bars(5, 1), (1, 0));
        for bar_width in 0..=2 {
            let narrow = StatLayout {
                bar_width,
                ..layout
            };
            for (added, removed) in [(1, 1), (1, 5), (5, 1), (3, 0), (0, 3)] {
                let (plus, minus) = narrow.bars(added, removed);
                assert!(
                    plus + minus <= bar_width,
                    "width {bar_width}, {added} {removed}: {plus} {minus}"
                );
            }
        }
    }

    #[test]
    fn a_path_is_cut_on_grapheme_boundaries() {
        // The accent is a second char of its grapheme: cut between them, it would start
        // the path's end with a lone combining mark.
        assert_eq!(fit_path("cafe\u{301}.rs", 6), "....rs");
    }

    #[tokio::test]
    async fn up_and_down_step_between_stat_rows_and_files_and_shift_scrolls_a_row() {
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        let down = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Down));
        let up = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Up));
        // Past the last header, Down scrolls a row, so the last file can be read.
        for expected in [1, 2, 5, 12, 13, 14] {
            press(&mut component, &mut global, down.clone());
            assert_eq!(scroll_of(&global, id), expected);
        }
        assert!(
            global.state.diff_views[&id].is_folded(1),
            "passing over a folded file leaves it folded"
        );
        for expected in [13, 12, 5, 2, 1, 0] {
            press(&mut component, &mut global, up.clone());
            assert_eq!(scroll_of(&global, id), expected);
        }
        press(&mut component, &mut global, shift(SpecialKey::Down));
        assert_eq!(scroll_of(&global, id), 1);
        press(&mut component, &mut global, shift(SpecialKey::Up));
        assert_eq!(scroll_of(&global, id), 0);
    }

    #[tokio::test]
    async fn space_folds_and_opens_the_current_file() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        let space = crate::tui::test_support::key(Key::Character(' '));
        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 1;
        press(&mut component, &mut global, space.clone());
        assert_eq!(
            *global.state.diff_views[&id].collapsed(),
            std::collections::HashSet::new(),
            "Space on a stat row opens its file"
        );
        assert_eq!(scroll_of(&global, id), 1, "the stat row stays on top");
        press(&mut component, &mut global, space.clone());
        assert!(global.state.diff_views[&id].is_folded(1));

        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 8;
        press(&mut component, &mut global, space.clone());
        assert!(global.state.diff_views[&id].is_folded(0));
        assert_eq!(
            scroll_of(&global, id),
            5,
            "the folded file's header is on top"
        );

        press(&mut component, &mut global, space);
        assert!(!global.state.diff_views[&id].is_folded(0));
        assert_eq!(scroll_of(&global, id), 5);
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

        press(&mut component, &mut global, left.clone());
        assert_eq!(collapsed(&global), std::collections::HashSet::from([0, 1]));
        assert_eq!(scroll_of(&global, id), 0, "the stat row stays on top");
        press(&mut component, &mut global, right.clone());
        assert_eq!(collapsed(&global), std::collections::HashSet::from([1]));

        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 3;
        press(&mut component, &mut global, left.clone());
        assert_eq!(
            collapsed(&global),
            std::collections::HashSet::from([1]),
            "the total row is no file"
        );
        assert_eq!(scroll_of(&global, id), 3);

        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 8;
        press(&mut component, &mut global, right.clone());
        assert_eq!(collapsed(&global), std::collections::HashSet::from([1]));
        assert_eq!(scroll_of(&global, id), 8, "an open file stays as it is");

        press(&mut component, &mut global, left.clone());
        assert_eq!(collapsed(&global), std::collections::HashSet::from([0, 1]));
        assert_eq!(scroll_of(&global, id), 5, "the folded header is on top");

        press(&mut component, &mut global, left);
        assert_eq!(scroll_of(&global, id), 5, "a folded file stays folded");
        press(&mut component, &mut global, right);
        assert_eq!(collapsed(&global), std::collections::HashSet::from([1]));
        assert_eq!(scroll_of(&global, id), 5);
    }

    #[tokio::test]
    async fn the_title_names_the_file_the_fold_keys_act_on() {
        use crate::tui::pane_manager::Window;
        let (mut global, _component, id) = diff_in_a_frame(three_files());
        global.state.diff_views.remove(&id);
        let short = crate::git::short_id(&id);
        let title = |global: &crate::tui::test_support::GlobalDataForTests| {
            CommitDiffPaneComponent::title(&global.state, id)
        };
        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 5;
        assert_eq!(
            title(&global),
            format!("commit {short} feat: one"),
            "no file is named before a frame has seeded the folds"
        );
        CommitDiffPaneComponent::view(&mut global.state, id);
        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 0;
        assert!(
            title(&global).ends_with(" - src/a.rs"),
            "a stat row names its file"
        );
        global
            .state
            .pane_manager
            .scroll_mut(&Window::CommitDiff(id))
            .offset = 3;
        assert!(
            !title(&global).contains(" - "),
            "the total row names no file: {}",
            title(&global)
        );
        for (scroll, path) in [
            (1, "vendor/Cargo.lock"),
            (5, "src/a.rs"),
            (8, "src/a.rs"),
            (12, "vendor/Cargo.lock"),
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
    async fn a_click_on_a_stat_row_opens_its_file_and_jumps_to_it() {
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        let origin = (30u16, 4u16);
        let render =
            |component: &mut CommitDiffPaneComponent,
             global: &mut crate::tui::test_support::GlobalDataForTests| {
                component
                    .render(
                        global,
                        crate::tui::test_support::frame_box_at(origin.0, origin.1, 60, 24),
                        VPBoundingBox::new(
                            vp_col(origin.0) + vp_row(origin.1),
                            vp_width(60) + vp_height(24),
                        ),
                        &mut HasFocus::default(),
                    )
                    .unwrap();
            };
        let click = |row: u16| MouseInput {
            pos: vp_col(origin.0 + 3) + vp_row(origin.1 + row),
            kind: MouseInputKind::MouseDown(Button::Left),
            maybe_modifier_keys: None,
        };
        render(&mut component, &mut global);
        assert!(component.handle_mouse(&mut global, click(1), id));
        assert!(!global.state.diff_views[&id].is_folded(1));
        assert_eq!(
            scroll_of(&global, id),
            12,
            "the lockfile's header is on top"
        );

        render(&mut component, &mut global);
        assert!(component.handle_mouse(&mut global, click(0), id));
        assert!(global.state.diff_views[&id].is_folded(1));
        assert_eq!(scroll_of(&global, id), 12, "the header stays where it was");
        assert!(
            !component.handle_mouse(&mut global, click(30), id),
            "below the pane is not the diff's"
        );
    }

    #[test]
    fn the_current_file_header_is_highlighted() {
        let theme = theme();
        let changes = three_files();
        let collapsed = std::collections::HashSet::from([1]);
        let rows = diff_rows(changes.lines.len(), &changes.files, &collapsed);
        let mut ops = RenderOpIRVec::new();
        let hits = paint_diff(
            &mut ops,
            &theme,
            vp_col(0) + vp_row(0),
            30,
            60,
            &DiffView {
                lines: &changes.lines,
                files: &changes.files,
                rows: &rows,
                collapsed: &collapsed,
                search: None,
                scroll: 5,
            },
        )
        .hits;
        let selected: Vec<String> = ops
            .iter()
            .filter_map(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, style)
                    if style.as_ref().and_then(|style| style.color_bg)
                        == theme.ui.selection.tui() =>
                {
                    Some(text.to_string())
                }
                _ => None,
            })
            .collect();
        assert!(
            selected.iter().any(|text| text == "src/a.rs"),
            "{selected:?}"
        );
        assert!(
            !selected.iter().any(|text| text.contains("b.rs")),
            "{selected:?}"
        );
        assert_eq!(hits[0], DiffRow::Header(0));
        assert_eq!(hits[7], DiffRow::Header(1));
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
        assert_eq!(scroll_of(&global, id), 17);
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

    #[test]
    fn matches_are_found_per_diff_line() {
        use crate::tui::state::SearchDirection;
        use crate::tui::state::TextSearch;
        let lines = lines_of(&["+ one", "+ two\n+ one"]);
        let search = TextSearch {
            pattern: "one".to_string(),
            regex: regex::Regex::new("one").expect("regex"),
            direction: SearchDirection::Forward,
            current: None,
        };
        assert_eq!(diff_matches(&lines, &search), vec![(0, 2, 5), (1, 8, 11)]);
    }

    #[test]
    fn a_long_header_wraps_and_keeps_its_counts() {
        use crate::tui::widgets::text_layout::display_width;
        let path = "a/very/long/directory/name/that/does/not/fit/file.rs";
        let changes = commit_changes(&[(path, Some("old\n"), Some("new\n"))]);
        let runs = header_runs(&changes.files[0], false, false, &theme());
        let rows = wrap_runs(&runs, 24);
        let texts: Vec<String> = rows
            .iter()
            .map(|row| row.iter().map(|(text, _)| text.as_str()).collect())
            .collect();
        assert!(texts.len() > 1, "{texts:?}");
        for text in &texts {
            assert!(display_width(text) <= 24, "{text:?}");
        }
        assert!(texts.iter().skip(1).all(|text| text.starts_with("  ")));
        let kept: String = texts
            .concat()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert_eq!(kept, format!("v{path}+1-1"));
    }

    #[tokio::test]
    async fn the_total_wraps_in_a_narrow_pane_instead_of_losing_its_deletions() {
        let changes = commit_changes(&[("a.rs", Some("old\n"), Some("new\n"))]);
        let (mut global, mut component, _id) = diff_in_a_frame(changes);
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box_at(0, 0, 24, 24),
                VPBoundingBox::new(vp_col(0) + vp_row(0), vp_width(24) + vp_height(24)),
                &mut HasFocus::default(),
            )
            .unwrap();
        let total_rows = component
            .hits
            .iter()
            .filter(|row| **row == DiffRow::Total)
            .count();
        assert!(total_rows > 1, "{:?}", component.hits);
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
        let window = Window::CommitDiff([7u8; 20]);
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
        let click = MouseInput {
            pos: vp_col(3) + vp_row(2),
            kind: MouseInputKind::MouseDown(Button::Left),
            maybe_modifier_keys: None,
        };
        assert!(component.handle_mouse(&mut global, click, id));
        render_sized(&mut component, &mut global, 60, 24);
        assert_eq!(scroll_of(&global, id), 13, "the last header is on top");
        assert!(
            CommitDiffPaneComponent::title(&global.state, id).ends_with(" - w/b.rs"),
            "{}",
            CommitDiffPaneComponent::title(&global.state, id)
        );
    }

    /// The current file's header is painted on the selection color from edge to edge, on
    /// each of the rows it wraps to.
    #[test]
    fn the_current_header_is_highlighted_across_the_pane_on_every_row() {
        let theme = theme();
        let path = "a/very/long/directory/name/that/does/not/fit/file.rs";
        let changes = commit_changes(&[(path, Some("old\n"), Some("new\n"))]);
        let collapsed = std::collections::HashSet::new();
        let rows = diff_rows(changes.lines.len(), &changes.files, &collapsed);
        let header = rows
            .iter()
            .position(|row| *row == DiffRow::Header(0))
            .expect("a header");
        let mut ops = RenderOpIRVec::new();
        let frame = paint_diff(
            &mut ops,
            &theme,
            vp_col(0) + vp_row(0),
            10,
            24,
            &DiffView {
                lines: &changes.lines,
                files: &changes.files,
                rows: &rows,
                collapsed: &collapsed,
                search: None,
                scroll: header,
            },
        );
        let header_rows = frame
            .hits
            .iter()
            .filter(|row| **row == DiffRow::Header(0))
            .count();
        assert!(header_rows > 1, "{:?}", frame.hits);
        let filled = ops
            .iter()
            .filter(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, style) => {
                    *text == " ".repeat(24)
                        && style.as_ref().and_then(|style| style.color_bg)
                            == theme.ui.selection.tui()
                }
                _ => false,
            })
            .count();
        assert_eq!(filled, header_rows);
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

    /// Enter on the stat row on top does what a click on it does: it opens the file and
    /// puts its header on top.
    #[tokio::test]
    async fn enter_opens_the_file_of_the_stat_row_on_top() {
        let (mut global, mut component, id) = diff_in_a_frame(three_files());
        let down = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Down));
        let enter = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Enter));
        press(&mut component, &mut global, down);
        assert_eq!(
            scroll_of(&global, id),
            1,
            "the lockfile's stat row is on top"
        );
        press(&mut component, &mut global, enter.clone());
        assert!(!global.state.diff_views[&id].is_folded(1));
        assert_eq!(
            scroll_of(&global, id),
            12,
            "the lockfile's header is on top"
        );

        let folds = global.state.diff_views[&id].collapsed().clone();
        press(&mut component, &mut global, enter);
        assert_eq!(scroll_of(&global, id), 12, "a header is no stat row");
        assert_eq!(*global.state.diff_views[&id].collapsed(), folds);
    }

    #[test]
    fn the_stat_row_on_top_is_highlighted_across_the_pane() {
        let theme = theme();
        let changes = three_files();
        let collapsed = std::collections::HashSet::from([1]);
        let rows = diff_rows(changes.lines.len(), &changes.files, &collapsed);
        let mut ops = RenderOpIRVec::new();
        paint_diff(
            &mut ops,
            &theme,
            vp_col(0) + vp_row(0),
            30,
            60,
            &DiffView {
                lines: &changes.lines,
                files: &changes.files,
                rows: &rows,
                collapsed: &collapsed,
                search: None,
                scroll: 1,
            },
        );
        let selected: Vec<String> = ops
            .iter()
            .filter_map(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, style)
                    if style.as_ref().and_then(|style| style.color_bg)
                        == theme.ui.selection.tui() =>
                {
                    Some(text.to_string())
                }
                _ => None,
            })
            .collect();
        assert!(selected.contains(&" ".repeat(60)), "{selected:?}");
        assert!(
            selected.iter().any(|text| text == "vendor/Cargo.lock"),
            "{selected:?}"
        );
        assert!(
            !selected.iter().any(|text| text.contains("b.rs")),
            "{selected:?}"
        );
    }
}
