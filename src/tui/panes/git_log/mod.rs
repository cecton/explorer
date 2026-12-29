//! A git log window: the history of a branch or a commit on top, and under it the header
//! of the commit the selection points at — its hash, its signatures, its trailer block and
//! its subject in a fixed block, and the rest of its message as markdown under that.
//!
//! The list holds the newest commits of the source, not the whole history: a reader picks
//! a recent commit, and everything older is found by filtering. The first `/` therefore
//! walks the whole history into `index`, and a filter ranks that instead of the list.
//!
//! The fixed block never scrolls, so what the commit is can be read while its description
//! moves, and it is cut from the bottom when the area is too short rather than pushing the
//! hash out of sight. The description is selectable: the byte offsets the markdown renderer
//! keeps on every span are what a drag and a copy work in.
//!
//! The diff of a commit is a window of its own (`commit_diff_pane`), because a diff is long
//! and wide and the log above it needs its rows back. `?` turns the detail area into the
//! list of keys this window takes, with the reason an action refuses, worked out then.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

use std::sync::Arc;

pub(crate) mod actions;
pub(crate) mod events;
pub(crate) mod header;
pub(crate) mod layout;
pub(crate) mod list;
pub(crate) mod render;
pub(crate) mod state;
#[cfg(test)]
pub(crate) mod test_support;

/// How long a field row is painted as selected after a click copied its value: long enough
/// to see, short enough not to be mistaken for the selection.
pub(crate) const COPIED_FLASH: std::time::Duration = std::time::Duration::from_millis(200);

/// How long the title bar says why an action did not happen: an action that refuses changes
/// nothing on screen, so the reason has to be said somewhere and then go away by itself.
pub(crate) const NOTICE_SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(3);

/// The commits the list holds. Stepping back further is what the `/` filter is for: it
/// walks the whole history, so a reader is never more than a query away from an old commit.
pub(crate) const LOG_LIST_LIMIT: usize = 50;

/// The widest the labels of the header block are allowed to be, so a long trailer token
/// does not push every value to the right of the pane.
pub(crate) const LABEL_COLUMNS: usize = 16;

/// The row under its label starts its date at this share of the pane's width.
pub(crate) const DATE_COLUMN_PERCENT: usize = 50;

pub struct GitLogPaneComponent {
    id: FlexBoxId,
    /// Where the pane's content starts on screen: every row and column the fields below
    /// hold is counted from here, and every mouse position is moved into that frame before
    /// it is compared. Its size goes with the origin, so a pointer outside the content is
    /// nothing at all.
    content_origin_row: usize,
    content_origin_col: usize,
    content_rows: usize,
    content_cols: usize,
    /// The `/` filter's query, kept so a frame reuses its matcher instead of making one.
    log_query: crate::util::fuzzy::Query,
    /// Rows the list got in the last frame; a click below them is not on a row of it.
    list_rows: usize,
    /// The pane row the header block starts at, and the rows it painted: a click there
    /// copies the field under it.
    block_origin_row: usize,
    block: Vec<crate::tui::panes::git_log::header::HeaderRow>,
    /// Where the refs of the `commit` row landed in the last frame: a click on one copies
    /// its name rather than the hash beside it.
    ref_spans: Vec<crate::tui::panes::git_log::list::RefSpan>,
    /// The pane rows of the help page and the actions they run.
    help_rows: Vec<(usize, crate::tui::panes::git_log::actions::LogAction)>,
    /// Where the body was painted, over how many rows and columns, and how far it was
    /// scrolled: a drag there selects its text, and a click needs all of it to map back.
    /// `body_side` is the padding left of the body and right of its scrollbar; the block
    /// above it spans the whole pane.
    body_origin_row: usize,
    body_rows: usize,
    body_side: usize,
    body_width: usize,
    body_scroll: usize,
    /// The drag over the body in progress.
    drag: Option<BodyDrag>,
}

/// One drag over a commit's body: where it began, where it is, and the commit it began in,
/// since its points are byte offsets into that commit's body and nothing else.
#[derive(Clone, Copy, Debug)]
struct BodyDrag {
    commit: [u8; 20],
    anchor: usize,
    cursor: usize,
}

impl GitLogPaneComponent {
    pub fn new(id: FlexBoxId) -> Self {
        use crate::util::fuzzy::Kind;
        Self {
            id,
            content_origin_row: 0,
            content_origin_col: 0,
            content_rows: 0,
            content_cols: 0,
            log_query: crate::util::fuzzy::Query::new(Kind::Plain),
            list_rows: 0,
            block_origin_row: 0,
            block: Vec::new(),
            ref_spans: Vec::new(),
            help_rows: Vec::new(),
            body_origin_row: 0,
            body_rows: 0,
            body_side: 0,
            body_width: 0,
            body_scroll: 0,
            drag: None,
        }
    }

    /// The git log this pane slot shows, read from the window stack.
    fn window_id(&self, state: &crate::tui::state::AppState) -> Option<usize> {
        use crate::tui::pane_manager::Window;
        let slot = crate::tui::pane_component::pane_slot(self.id)?;
        match state.pane_manager.slot_window(slot)? {
            Window::GitLog(id) => Some(id),
            _ => None,
        }
    }

    /// Opens a new git log window on the checked-out branch. A log of the branch holds its
    /// history when HEAD moves off it; a detached HEAD has no branch to hold on to, so its
    /// log follows HEAD instead and shows the commits made there.
    pub(crate) fn open_head(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::git_log::state::GitLogWindowState;
        use crate::tui::panes::git_log::state::LogSource;
        let source = match state.repo.as_ref().and_then(crate::git::log::head_branch) {
            Some(branch) => LogSource::Branch(branch),
            None => LogSource::Head,
        };
        let id = state.next_id();
        state.git_logs.insert(
            id,
            GitLogWindowState {
                source: source.clone(),
                ..Default::default()
            },
        );
        crate::tui::focus::focus_window(state, Window::GitLog(id));
        Self::reload_log(state.repo.clone(), main_tx, id, &source);
    }

    /// Opens a git log window showing the history starting at `hash`: a new one, unless a
    /// window already sits on that exact commit, which is focused and, when the view does not
    /// show it, brought beside the focused column with its content untouched.
    pub(crate) fn open_log_at_commit(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        hash: String,
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::git_log::state::GitLogWindowState;
        use crate::tui::panes::git_log::state::LogSource;
        let existing = state
            .git_logs
            .iter()
            .find(
                |(_, win)| matches!(&win.source, LogSource::Commit(existing) if existing == &hash),
            )
            .map(|(id, _)| *id);
        let mut fresh = None;
        let id = match existing {
            Some(id) => id,
            None => {
                let id = state.next_id();
                let source = LogSource::Commit(hash);
                state.git_logs.insert(
                    id,
                    GitLogWindowState {
                        source: source.clone(),
                        ..Default::default()
                    },
                );
                fresh = Some(source);
                id
            }
        };
        crate::tui::focus::focus_window(state, Window::GitLog(id));
        if let Some(source) = fresh {
            Self::reload_log(state.repo.clone(), main_tx, id, &source);
        }
    }

    pub(crate) fn reload_log(
        repo: Option<gix::ThreadSafeRepository>,
        main_tx: crate::signal::MainTx,
        id: usize,
        source: &crate::tui::panes::git_log::state::LogSource,
    ) {
        use crate::signal::AppSignal;
        use crate::tui::panes::git_log::state::LogSource;
        let arg = match source {
            LogSource::Head => None,
            LogSource::Branch(name) | LogSource::Commit(name) => Some(name.clone()),
        };
        match repo {
            Some(repo) => {
                tokio::task::spawn_blocking(move || {
                    let result = crate::git::log::load_log(&repo, arg.as_deref(), LOG_LIST_LIMIT)
                        .map(Arc::new);
                    crate::signal::send(&main_tx, AppSignal::GitLogLoaded { id, result });
                });
            }
            None => {
                crate::signal::send(
                    &main_tx,
                    AppSignal::GitLogLoaded {
                        id,
                        result: Err("open repository: not a git repository".to_string()),
                    },
                );
            }
        }
    }

    /// Walks the whole history of `source` into the window's `index`, which is what a `/`
    /// filter ranks. Asked for once, by the first `/`, and dropped when the history moves.
    pub(crate) fn load_index(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: usize,
        source: &crate::tui::panes::git_log::state::LogSource,
    ) {
        use crate::signal::AppSignal;
        use crate::tui::panes::git_log::state::LogSource;
        use crate::tui::state::CommitLoad;
        let Some(win) = state.git_logs.get_mut(&id) else {
            return;
        };
        if win.index.is_some() {
            return;
        }
        win.index = Some(CommitLoad::Loading);
        let walk = win.index_walk;
        let arg = match source {
            LogSource::Head => None,
            LogSource::Branch(name) | LogSource::Commit(name) => Some(name.clone()),
        };
        match state.repo.clone() {
            Some(repo) => {
                tokio::task::spawn_blocking(move || {
                    let result = crate::git::log::load_log(
                        &repo,
                        arg.as_deref(),
                        crate::git::log::MAX_LOG_ENTRIES,
                    )
                    .map(Arc::new);
                    crate::signal::send(
                        &main_tx,
                        AppSignal::GitLogIndexLoaded { id, walk, result },
                    );
                });
            }
            None => {
                crate::signal::send(
                    &main_tx,
                    AppSignal::GitLogIndexLoaded {
                        id,
                        walk,
                        result: Err("open repository: not a git repository".to_string()),
                    },
                );
            }
        }
    }

    fn move_selection(
        win: &mut crate::tui::panes::git_log::state::GitLogWindowState,
        target: usize,
        count: usize,
    ) -> bool {
        if count == 0 {
            return false;
        }
        let clamped = target.min(count - 1);
        if clamped != win.selected {
            win.selected = clamped;
            // The body is another commit's: its rows start again from the top, and a
            // selection over it names bytes that commit no longer has.
            win.detail.offset = 0;
            return true;
        }
        false
    }

    /// Drops the body drag in progress, when this pane stops showing the log it began in.
    pub(crate) fn cancel_drag(&mut self, state: &mut crate::tui::state::AppState) {
        if self.drag.take().is_some() {
            state.text_selection = None;
            state.mouse_drag_active = false;
        }
    }

    /// The rows a page of the body is: the rows it got in the last frame.
    fn body_page(&self) -> usize {
        self.body_rows
    }

    /// The first content row under the list and the fixed header: where the scrollbar of
    /// the description starts.
    pub(crate) fn body_first_row(&self) -> usize {
        self.body_origin_row
    }

    /// The rows the description got in the last frame: the stretch its scrollbar covers.
    pub(crate) fn body_rows(&self) -> usize {
        self.body_rows
    }

    pub(crate) fn body_side(&self) -> usize {
        self.body_side
    }

    /// The header field painted on pane row `row`, when the row is one of the fixed block's.
    fn field_at(&self, row: usize) -> Option<crate::tui::panes::git_log::header::HeaderRow> {
        let index = row.checked_sub(self.block_origin_row)?;
        self.block.get(index).copied()
    }

    /// The ref name under pane row `row` and column `col`, and its run in the labels beside
    /// the hash: a click there copies the name, not the hash.
    fn ref_at(&self, row: usize, col: usize) -> Option<(usize, String)> {
        use crate::tui::panes::git_log::header::HeaderRow;
        if self.field_at(row) != Some(HeaderRow::Commit) {
            return None;
        }
        self.ref_spans
            .iter()
            .enumerate()
            .find(|(_, span)| span.start <= col && col < span.end)
            .map(|(run, span)| (run, span.name.clone()))
    }

    /// The pane row and column a mouse position names, from the screen position the event
    /// carries: `None` when the pointer is above, left of or outside the pane, so no hit
    /// test below can be reached from the frame's edges or a neighbouring pane.
    fn local(&self, pos: VPPos) -> Option<(usize, usize)> {
        let row = pos
            .row_index
            .as_usize()
            .checked_sub(self.content_origin_row)?;
        let col = pos
            .col_index
            .as_usize()
            .checked_sub(self.content_origin_col)?;
        (row < self.content_rows && col < self.content_cols).then_some((row, col))
    }

    /// Whether pane row `row` is one of the description's: the wheel scrolls it there, over
    /// its padding too.
    fn on_body_rows(&self, row: usize) -> bool {
        row >= self.body_origin_row && row < self.body_origin_row + self.body_rows
    }

    /// Whether pane row `row` and column `col` are on the body of the selected commit.
    fn on_body(&self, row: usize, col: usize) -> bool {
        self.on_body_rows(row) && col >= self.body_side && col < self.body_side + self.body_width
    }

    /// The byte offset in the selected commit's body under pane row `row` and column `col`.
    fn body_offset(
        &self,
        win: &crate::tui::panes::git_log::state::GitLogWindowState,
        row: usize,
        col: usize,
    ) -> Option<usize> {
        let lines = win.body_cache.as_ref()?.lines.as_slice();
        let index = self.body_scroll + row.checked_sub(self.body_origin_row)?;
        let line = lines.get(index)?;
        crate::tui::widgets::markdown::offset_at(&line.spans, col.checked_sub(self.body_side)?)
    }

    /// The body text a drag covers, and the offsets it spans.
    fn selected_text(&self, state: &crate::tui::state::AppState) -> Option<String> {
        use crate::tui::state::CommitLoad;
        let drag = self.drag?;
        let (lo, hi) = (drag.anchor.min(drag.cursor), drag.anchor.max(drag.cursor));
        if lo == hi {
            return None;
        }
        let body = state
            .commit_headers
            .get(drag.commit)
            .and_then(|load| match load {
                CommitLoad::Ready(header) => {
                    Some(crate::git::message::split_message(&header.message).body)
                }
                _ => None,
            })?;
        body.get(lo..hi)
            .filter(|selected| !selected.is_empty())
            .map(str::to_string)
    }

    /// Takes a mouse event while a body drag is open: it extends the drag on each move and
    /// copies what it covers when the button comes up.
    fn drag_event(
        &mut self,
        state: &mut crate::tui::state::AppState,
        window_id: usize,
        mouse: &MouseInput,
    ) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        // A drag that leaves the pane keeps selecting: both coordinates are clamped into the
        // body below, so the pointer is moved into pane coordinates rather than refused.
        let row = mouse
            .pos
            .row_index
            .as_usize()
            .saturating_sub(self.content_origin_row);
        let col = mouse
            .pos
            .col_index
            .as_usize()
            .saturating_sub(self.content_origin_col);
        match mouse.kind {
            MouseInputKind::MouseDrag(Button::Left) => {
                let Some(win) = state.git_logs.get(&window_id) else {
                    return true;
                };
                let row = row.clamp(
                    self.body_origin_row,
                    self.body_origin_row + self.body_rows.saturating_sub(1),
                );
                let col = col.clamp(
                    self.body_side,
                    self.body_side + self.body_width.saturating_sub(1),
                );
                if let Some(offset) = self.body_offset(win, row, col) {
                    self.drag = Some(BodyDrag {
                        cursor: offset,
                        ..drag
                    });
                }
                true
            }
            MouseInputKind::MouseUp(Button::Left) => {
                if let Some(text) = self.selected_text(state) {
                    crate::util::clipboard::copy(text);
                }
                self.drag = None;
                state.mouse_drag_active = false;
                let _ = window_id;
                true
            }
            // The drag holds the mouse until the button comes up. A wheel in between is
            // none of its business, and a scroll would move the description the open
            // selection is read against, so it is swallowed here.
            MouseInputKind::ScrollUp | MouseInputKind::ScrollDown => true,
            _ => false,
        }
    }
}

impl GitLogPaneComponent {
    /// What the title bar says: the window, and the reason its last action refused, which is
    /// the only place that reason can appear, since a refused action changes nothing else.
    pub(crate) fn title(win: &crate::tui::panes::git_log::state::GitLogWindowState) -> String {
        use crate::tui::panes::git_log::state::LogSource;
        if let Some(notice) = crate::tui::panes::git_log::actions::live_notice(win) {
            return notice.to_string();
        }
        let mut title = match &win.source {
            LogSource::Head => "Logs".to_string(),
            LogSource::Branch(branch) => format!("Logs ({branch})"),
            LogSource::Commit(hash) => {
                format!("Logs ({})", hash.chars().take(7).collect::<String>())
            }
        };
        // The list always stops short of a long history; only a filter that searched an
        // index cut at the cap is worth saying so about.
        if win.filtered.is_some()
            && win
                .index
                .as_ref()
                .is_some_and(crate::tui::panes::git_log::list::index_truncated)
        {
            title.push_str(&format!(" ({}+)", crate::git::log::MAX_LOG_ENTRIES));
        }
        if !win.query.text().is_empty() {
            title.push_str(&format!(" — {}", win.query.text()));
        }
        title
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
        let Some(win) = state.git_logs.get_mut(&window_id) else {
            return 0;
        };
        if win.search_active {
            crate::tui::widgets::title_row::render_input_title(
                ops,
                pane_box,
                &mut win.query,
                "/",
                focused,
                crate::tui::widgets::title_row::BarColors::in_pane(focused, theme),
                1,
            )
        } else {
            // A notice is the window's answer to a key, not its name: it wears the error
            // colors a title bar turns to when the window has something to report.
            let notice = crate::tui::panes::git_log::actions::live_notice(win).is_some();
            crate::tui::widgets::title_row::render_pane_title(
                ops,
                pane_box,
                &Self::title(win),
                notice,
                theme,
                focused,
            );
            1
        }
    }
}

impl Component<crate::tui::state::AppState, crate::signal::AppSignal> for GitLogPaneComponent {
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
        self.handle_input(global_data, input_event, has_focus)
    }

    fn render(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        current_box: FlexBox,
        surface_bounds: VPBoundingBox,
        has_focus: &mut HasFocus,
    ) -> CommonResult {
        self.render_pane(global_data, current_box, surface_bounds, has_focus)
    }
}

impl GitLogPaneComponent {
    /// The byte range of the body the drag in progress covers, when it is still over the
    /// commit on screen: its offsets name that body's bytes and no other's.
    fn selection_range(&self, selected: Option<[u8; 20]>) -> Option<(usize, usize)> {
        let drag = self.drag?;
        (selected == Some(drag.commit))
            .then(|| (drag.anchor.min(drag.cursor), drag.anchor.max(drag.cursor)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pane_manager::Side;
    use crate::tui::panes::git_log::header::HeaderRow;
    use crate::tui::panes::git_log::test_support::*;
    use crate::tui::test_support::frame_box;
    use crate::tui::test_support::key;

    #[test]
    fn title_shows_the_branch_commit_or_head() {
        use crate::tui::panes::git_log::state::LogSource;
        let title = |win: &crate::tui::panes::git_log::state::GitLogWindowState| {
            GitLogPaneComponent::title(win)
        };
        assert_eq!(title(&window_with_source(LogSource::Head)), "Logs");
        assert_eq!(
            title(&window_with_source(LogSource::Branch("origin/main".into()))),
            "Logs (origin/main)"
        );
        assert_eq!(
            title(&window_with_source(LogSource::Commit(
                "0123456789abcdef".into()
            ))),
            "Logs (0123456)"
        );
    }

    /// The description is laid out from the header that arrived, never from the empty body a
    /// loading header would leave cached under the commit's key.
    #[tokio::test]
    async fn the_body_is_laid_out_once_its_header_arrives() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        state
            .pane_manager
            .push_window(Window::GitLog(0), Side::After);
        state.pane_manager.set_focus(Window::GitLog(0));
        // The log has to point at the commit whose header the test loads.
        let mut win = window_of(&["feat: one"]);
        let id = [7u8; 20];
        win.list = Some(Arc::new(crate::git::log::LogHistory {
            entries: vec![crate::git::log::LogEntry {
                id,
                summary: "feat: one".to_string(),
                date: crate::util::time::format_log_time(0, 0),
            }],
            truncated: false,
            refs: std::collections::HashMap::new(),
            head: None,
        }));
        state.git_logs.insert(0, win);
        let mut global = crate::tui::test_support::global_data(state);
        let mut component = GitLogPaneComponent::new(crate::tui::pane_component::pane_id(0));
        let render =
            |component: &mut GitLogPaneComponent,
             global: &mut crate::tui::test_support::GlobalDataForTests| {
                component
                    .render(
                        global,
                        frame_box(60, 20),
                        VPBoundingBox::new(vp_col(0) + vp_row(0), vp_width(60) + vp_height(20)),
                        &mut HasFocus::default(),
                    )
                    .unwrap();
            };
        // The header is still loading: nothing is laid out, so nothing empty is cached.
        render(&mut component, &mut global);
        assert!(global.state.git_logs[&0].body_cache.is_none());
        assert_eq!(
            component.body_rows(),
            0,
            "no scrollbar track without a header"
        );

        global.state.commit_headers.finish(
            id,
            Ok(Arc::new(header_with(
                signature("Test", "test@example.com", (0, 0)),
                "feat: one\n\nA body line.\n",
            ))),
        );
        render(&mut component, &mut global);
        let body = global.state.git_logs[&0]
            .body_cache
            .as_ref()
            .expect("the body is laid out once its header is there");
        let text: String = body
            .lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.text.as_str())
            .collect();
        assert!(text.contains("A body line."), "{text}");
        assert!(component.body_rows() > 0);
    }

    /// Enter closes a `/` query rather than opening a window over the one being typed in.
    #[tokio::test]
    async fn enter_closes_a_search_before_it_opens_a_diff() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, _) = log_in_a_frame();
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
        assert!(!global.state.git_logs[&0].search_active);
        assert!(
            global
                .state
                .pane_manager
                .window_stack
                .iter()
                .all(|window| !matches!(window, Window::CommitDiff(_))),
            "no diff window was opened by the key that closed the query"
        );
    }

    /// The pane's content starts where the pane is, not at the screen's top left: a click
    /// names a screen position, and the row it lands on must be read against that origin.
    /// Ten rows and a hundred columns away, a click on the `commit` row copies the hash and
    /// no other field.
    #[tokio::test]
    async fn a_click_past_the_screen_origin_copies_the_row_it_landed_on() {
        let (mut global, mut component, _) = log_in_a_frame();
        let origin = (100u16, 7u16);
        let mut has_focus = HasFocus::default();
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box_at(origin.0, origin.1, 60, 24),
                VPBoundingBox::new(
                    vp_col(origin.0) + vp_row(origin.1),
                    vp_width(60) + vp_height(24),
                ),
                &mut has_focus,
            )
            .unwrap();
        let list_rows = component.list_rows;
        assert_eq!(list_rows, 9, "40% of the two dozen rows the pane has");

        // The block opens on the `commit` row, one row under the list it begins after.
        for (offset, expected) in [(0, HeaderRow::Commit), (1, HeaderRow::Author)] {
            let click = InputEvent::Mouse(MouseInput {
                pos: vp_col(origin.0 + 2) + vp_row(origin.1 + (list_rows + offset) as u16),
                kind: MouseInputKind::MouseDown(Button::Left),
                maybe_modifier_keys: None,
            });
            component
                .handle_event(&mut global, click, &mut has_focus)
                .unwrap();
            let copied = global.state.git_logs[&0].copied;
            assert_eq!(
                copied.map(|copied| copied.row),
                Some(offset),
                "{expected:?} is the row the click landed on"
            );
            assert!(
                crate::util::clipboard::last().is_some(),
                "the row copied its value"
            );
        }
    }

    /// The refs beside the hash are clickable each on its own: a click on one copies its
    /// name and marks that ref run, while a click left of the labels still copies the hash.
    #[tokio::test]
    async fn a_click_on_a_ref_copies_its_name_not_the_hash() {
        use crate::git::log::RefKind;
        let (mut global, mut component, id) = log_with_refs_in_a_frame(&[
            git_ref(RefKind::Branch, "main"),
            git_ref(RefKind::Tag, "v1.0"),
        ]);
        let origin = (100u16, 7u16);
        let mut has_focus = HasFocus::default();
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box_at(origin.0, origin.1, 60, 24),
                VPBoundingBox::new(
                    vp_col(origin.0) + vp_row(origin.1),
                    vp_width(60) + vp_height(24),
                ),
                &mut has_focus,
            )
            .unwrap();
        // The hash takes the first forty-seven of the sixty columns, so the labels sit at
        // its right edge: `main` in columns 51..55, `v1.0` in 56..60.
        let commit_row = origin.1 + component.list_rows as u16;
        let click_at = |col: u16| {
            InputEvent::Mouse(MouseInput {
                pos: vp_col(origin.0 + col) + vp_row(commit_row),
                kind: MouseInputKind::MouseDown(Button::Left),
                maybe_modifier_keys: None,
            })
        };
        for (col, run, name) in [(51u16, 0usize, "main"), (56, 1, "v1.0")] {
            component
                .handle_event(&mut global, click_at(col), &mut has_focus)
                .unwrap();
            assert_eq!(
                crate::util::clipboard::last().as_deref(),
                Some(name),
                "the ref under column {col} copied its name"
            );
            assert_eq!(
                global.state.git_logs[&0]
                    .copied
                    .map(|copied| (copied.row, copied.ref_run)),
                Some((0, Some(run))),
                "the flash is on the copied ref run"
            );
        }
        component
            .handle_event(&mut global, click_at(2), &mut has_focus)
            .unwrap();
        assert_eq!(
            crate::util::clipboard::last().as_deref(),
            Some(hex::encode(id).as_str()),
            "left of the labels the row copies its own value"
        );
        assert_eq!(
            global.state.git_logs[&0]
                .copied
                .map(|copied| (copied.row, copied.ref_run)),
            Some((0, None))
        );
    }

    /// The hit tests work in pane coordinates, and a pointer outside the pane is nothing at
    /// all: with the block cut to the rows the detail area holds, a click one row under the
    /// content must not copy the unpainted row it would name.
    #[tokio::test]
    async fn a_click_outside_the_pane_copies_nothing() {
        let (mut global, mut component, id) = log_in_a_frame();
        global.state.commit_headers.finish(
            id,
            Ok(std::sync::Arc::new(header_with(
                signature("Test", "test@example.com", (0, 0)),
                "feat: one\n\nBody.\n\nSigned-off-by: A\nSigned-off-by: B\nSigned-off-by: C\n",
            ))),
        );
        let mut has_focus = HasFocus::default();
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box(60, 8),
                VPBoundingBox::new(vp_col(0) + vp_row(0), vp_width(60) + vp_height(8)),
                &mut has_focus,
            )
            .unwrap();
        let list_rows = component.list_rows;
        assert_eq!(list_rows, 3, "40% of the eight rows the pane has");
        // Six block rows in a five-row detail area: the subject is cut off, and the pane row
        // it would take is one under the content.
        assert_eq!(
            component.field_at(list_rows + 5),
            None,
            "the cut row names no field, whatever reaches the lookup"
        );
        let click = |row: u16| {
            InputEvent::Mouse(MouseInput {
                pos: vp_col(2) + vp_row(row),
                kind: MouseInputKind::MouseDown(Button::Left),
                maybe_modifier_keys: None,
            })
        };
        component
            .handle_event(&mut global, click(list_rows as u16 + 5), &mut has_focus)
            .unwrap();
        assert!(
            global.state.git_logs[&0].copied.is_none(),
            "the unpainted row under the content is nothing at all"
        );
        assert_eq!(crate::util::clipboard::last(), None, "nothing was copied");
        // The rows the pane does hold still copy: the `commit` row is the first of them.
        component
            .handle_event(&mut global, click(list_rows as u16), &mut has_focus)
            .unwrap();
        assert_eq!(
            crate::util::clipboard::last().as_deref(),
            Some(hex::encode(id).as_str())
        );
    }

    /// The flash of a copy goes when the selection moves to another commit: the mark must
    /// never sit on a value nothing was copied from.
    #[tokio::test]
    async fn the_copy_flash_does_not_follow_the_selection() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        state
            .pane_manager
            .push_window(Window::GitLog(0), Side::After);
        state.pane_manager.set_focus(Window::GitLog(0));
        state.git_logs.insert(0, two_named_commits());
        state.commit_headers.finish(
            [1u8; 20],
            Ok(std::sync::Arc::new(header_with(
                signature("Test", "test@example.com", (0, 0)),
                "docs: one\n",
            ))),
        );
        let mut global = crate::tui::test_support::global_data(state);
        let mut component = GitLogPaneComponent::new(crate::tui::pane_component::pane_id(0));
        let mut has_focus = HasFocus::default();
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box(60, 20),
                VPBoundingBox::new(vp_col(0) + vp_row(0), vp_width(60) + vp_height(20)),
                &mut has_focus,
            )
            .unwrap();
        // Copy the author row of the selected commit: its value flashes.
        let click = InputEvent::Mouse(MouseInput {
            pos: vp_col(2) + vp_row((component.list_rows + 1) as u16),
            kind: MouseInputKind::MouseDown(Button::Left),
            maybe_modifier_keys: None,
        });
        component
            .handle_event(&mut global, click, &mut has_focus)
            .unwrap();
        assert!(
            global.state.git_logs[&0].copied.is_some(),
            "the click flashed"
        );
        // The selection walks to the other commit before the flash ends on its own clock.
        component
            .handle_event(
                &mut global,
                key(Key::SpecialKey(SpecialKey::Down)),
                &mut has_focus,
            )
            .unwrap();
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box(60, 20),
                VPBoundingBox::new(vp_col(0) + vp_row(0), vp_width(60) + vp_height(20)),
                &mut has_focus,
            )
            .unwrap();
        assert!(
            global.state.git_logs[&0].copied.is_none(),
            "the flash went with the commit it came from"
        );
    }

    /// The wheel walks the list only over the pane: events reach the focused pane wherever
    /// the pointer stands, so outside the content it is nothing at all, like a click.
    #[tokio::test]
    async fn the_wheel_outside_the_pane_walks_nothing() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        state
            .pane_manager
            .push_window(Window::GitLog(0), Side::After);
        state.pane_manager.set_focus(Window::GitLog(0));
        state.git_logs.insert(0, two_named_commits());
        let mut global = crate::tui::test_support::global_data(state);
        let mut component = GitLogPaneComponent::new(crate::tui::pane_component::pane_id(0));
        let mut has_focus = HasFocus::default();
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box(60, 20),
                VPBoundingBox::new(vp_col(0) + vp_row(0), vp_width(60) + vp_height(20)),
                &mut has_focus,
            )
            .unwrap();
        let wheel = |row: u16, kind: MouseInputKind| {
            InputEvent::Mouse(MouseInput {
                pos: vp_col(2) + vp_row(row),
                kind,
                maybe_modifier_keys: None,
            })
        };
        component
            .handle_event(
                &mut global,
                wheel(25, MouseInputKind::ScrollDown),
                &mut has_focus,
            )
            .unwrap();
        assert_eq!(
            global.state.git_logs[&0].selected, 0,
            "the wheel was under the pane"
        );
        component
            .handle_event(
                &mut global,
                wheel(0, MouseInputKind::ScrollDown),
                &mut has_focus,
            )
            .unwrap();
        assert_eq!(
            global.state.git_logs[&0].selected, 1,
            "over a list row it walks"
        );
        component
            .handle_event(
                &mut global,
                wheel(25, MouseInputKind::ScrollUp),
                &mut has_focus,
            )
            .unwrap();
        assert_eq!(
            global.state.git_logs[&0].selected, 1,
            "outside the pane nothing scrolled"
        );
    }

    /// A wheel over the pane is the pane's to consume even at the ends of the list: it
    /// walks nothing there but is consumed all the same, so nothing above the pane in the
    /// route acts on it as well.
    #[tokio::test]
    async fn a_wheel_that_walks_nothing_is_still_consumed() {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        state
            .pane_manager
            .push_window(Window::GitLog(0), Side::After);
        state.pane_manager.set_focus(Window::GitLog(0));
        state.git_logs.insert(0, two_named_commits());
        let mut global = crate::tui::test_support::global_data(state);
        let mut component = GitLogPaneComponent::new(crate::tui::pane_component::pane_id(0));
        let mut has_focus = HasFocus::default();
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box(60, 20),
                VPBoundingBox::new(vp_col(0) + vp_row(0), vp_width(60) + vp_height(20)),
                &mut has_focus,
            )
            .unwrap();
        let wheel = |kind: MouseInputKind| {
            InputEvent::Mouse(MouseInput {
                pos: vp_col(2) + vp_row(0),
                kind,
                maybe_modifier_keys: None,
            })
        };
        // The selection starts on the first commit: the wheel up has nothing to walk.
        let result = component
            .handle_event(&mut global, wheel(MouseInputKind::ScrollUp), &mut has_focus)
            .unwrap();
        assert_eq!(result, EventPropagation::Consumed);
        assert_eq!(global.state.git_logs[&0].selected, 0);
        // The wheel down walks to the last commit; another one has nothing left to walk.
        let result = component
            .handle_event(
                &mut global,
                wheel(MouseInputKind::ScrollDown),
                &mut has_focus,
            )
            .unwrap();
        assert_eq!(result, EventPropagation::ConsumedRender);
        assert_eq!(global.state.git_logs[&0].selected, 1);
        let result = component
            .handle_event(
                &mut global,
                wheel(MouseInputKind::ScrollDown),
                &mut has_focus,
            )
            .unwrap();
        assert_eq!(result, EventPropagation::Consumed);
        assert_eq!(global.state.git_logs[&0].selected, 1);
    }

    /// The drag holds the mouse until the button comes up: the wheel in between is not its
    /// to act on, and must not move the description the open selection is read against.
    #[tokio::test]
    async fn a_wheel_during_a_body_drag_scrolls_nothing() {
        let (mut global, mut component, origin) = long_body_frame(false).await;
        let mut has_focus = HasFocus::default();
        let body_row = component.body_origin_row;
        let at = |kind: MouseInputKind| {
            InputEvent::Mouse(MouseInput {
                pos: vp_col(origin.0 + 2) + vp_row(origin.1 + body_row as u16),
                kind,
                maybe_modifier_keys: None,
            })
        };
        component
            .handle_event(
                &mut global,
                at(MouseInputKind::MouseDown(Button::Left)),
                &mut has_focus,
            )
            .unwrap();
        let result = component
            .handle_event(&mut global, at(MouseInputKind::ScrollDown), &mut has_focus)
            .unwrap();
        assert!(
            matches!(
                result,
                EventPropagation::Consumed | EventPropagation::ConsumedRender
            ),
            "the drag holds the mouse"
        );
        assert_eq!(
            global.state.git_logs[&0].detail.offset, 0,
            "the description did not move under the open selection"
        );
        // The button coming up still ends the drag.
        component
            .handle_event(
                &mut global,
                at(MouseInputKind::MouseUp(Button::Left)),
                &mut has_focus,
            )
            .unwrap();
        assert!(component.drag.is_none(), "the drag ended with the button");
    }

    /// The list is clicked in the same frame as everything else: a row of it under the
    /// window's title bar selects the commit it shows, not the one above it.
    #[tokio::test]
    async fn a_click_on_a_list_row_selects_the_commit_after_the_origin() {
        let (mut global, mut component, _) = log_in_a_frame();
        let origin = (100u16, 7u16);
        let mut has_focus = HasFocus::default();
        // The list starts at the pane's content, so a click on its first row is at the
        // origin itself, which is a row the header block never holds.
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box_at(origin.0, origin.1, 60, 24),
                VPBoundingBox::new(
                    vp_col(origin.0) + vp_row(origin.1),
                    vp_width(60) + vp_height(24),
                ),
                &mut has_focus,
            )
            .unwrap();
        let click = InputEvent::Mouse(MouseInput {
            pos: vp_col(origin.0 + 2) + vp_row(origin.1),
            kind: MouseInputKind::MouseDown(Button::Left),
            maybe_modifier_keys: None,
        });
        component
            .handle_event(&mut global, click, &mut has_focus)
            .unwrap();
        assert!(
            global.state.git_logs[&0].copied.is_none(),
            "the first list row is not a header field"
        );
    }

    /// The wheel over the description scrolls it, and the same wheel over the list walks the
    /// selection: both read the pointer against the pane's own origin.
    #[tokio::test]
    async fn the_wheel_over_the_body_scrolls_the_description_not_the_list() {
        // The wheel stops at the last page, so the description must be longer than one.
        let (mut global, mut component, origin) = long_body_frame(false).await;
        let mut has_focus = HasFocus::default();
        let body_row = component.body_origin_row;
        assert!(component.body_rows > 0, "the description has rows");
        global
            .state
            .git_logs
            .get_mut(&0)
            .expect("the window")
            .detail
            .offset = 0;
        let wheel = InputEvent::Mouse(MouseInput {
            pos: vp_col(origin.0 + 2) + vp_row(origin.1 + body_row as u16),
            kind: MouseInputKind::ScrollDown,
            maybe_modifier_keys: None,
        });
        component
            .handle_event(&mut global, wheel, &mut has_focus)
            .unwrap();
        let win = &global.state.git_logs[&0];
        assert_eq!(
            win.detail.offset,
            crate::tui::pane_manager::WHEEL_STEP,
            "the description moved"
        );
        assert_eq!(win.selected, 0, "the commit under it did not");
    }

    /// Only the description is inset by the side padding, under a full-width header block
    /// and a row of padding; a click maps from the inset text, and one in the padding does
    /// not start a drag.
    #[tokio::test]
    async fn the_description_is_padded_under_its_header() {
        let (mut global, mut component, origin) = long_body_frame(false).await;
        assert_eq!(
            component.body_origin_row,
            component.list_rows + component.block.len() + 1,
            "a gap under the block"
        );
        assert_eq!(component.body_side, 2);
        assert_eq!(component.body_width, 60 - 2 * 2 - 1);
        let mut has_focus = HasFocus::default();
        let press = |col: u16| {
            InputEvent::Mouse(MouseInput {
                pos: vp_col(origin.0 + col) + vp_row(origin.1 + component.body_origin_row as u16),
                kind: MouseInputKind::MouseDown(Button::Left),
                maybe_modifier_keys: None,
            })
        };
        let (in_padding, on_text) = (press(1), press(2 + 5));
        component
            .handle_event(&mut global, in_padding, &mut has_focus)
            .unwrap();
        assert!(component.drag.is_none(), "the padding starts no drag");
        component
            .handle_event(&mut global, on_text, &mut has_focus)
            .unwrap();
        assert_eq!(
            component.drag.map(|drag| drag.anchor),
            Some(5),
            "the drag starts on the sixth byte of the body"
        );
    }

    /// Renders one frame of a log whose commit has a description far longer than the pane.
    async fn long_body_frame(
        help: bool,
    ) -> (
        crate::tui::test_support::GlobalDataForTests,
        GitLogPaneComponent,
        (u16, u16),
    ) {
        let (mut global, mut component, id) = log_in_a_frame();
        let body = (0..60)
            .map(|i| format!("Line {i} of the description."))
            .collect::<Vec<_>>()
            .join("\n\n");
        global.state.commit_headers.finish(
            id,
            Ok(std::sync::Arc::new(header_with(
                signature("Test", "test@example.com", (0, 0)),
                &format!("feat: one\n\n{body}\n"),
            ))),
        );
        global.state.git_logs.get_mut(&0).expect("the window").help = help;
        let origin = (100u16, 7u16);
        component
            .render(
                &mut global,
                crate::tui::test_support::frame_box_at(origin.0, origin.1, 60, 24),
                VPBoundingBox::new(
                    vp_col(origin.0) + vp_row(origin.1),
                    vp_width(60) + vp_height(24),
                ),
                &mut HasFocus::default(),
            )
            .unwrap();
        (global, component, origin)
    }

    /// The page keys and Shift+arrows stop at the last page on the spot, like the wheel.
    #[tokio::test]
    async fn the_page_keys_stop_at_the_last_page() {
        let (mut global, mut component, _) = long_body_frame(false).await;
        let mut has_focus = HasFocus::default();
        let last = {
            let detail = global.state.git_logs[&0].detail;
            assert!(
                detail.scroll_max > detail.page_size,
                "the body is longer than a page"
            );
            detail.max_offset()
        };
        for _ in 0..100 {
            component
                .handle_event(
                    &mut global,
                    InputEvent::Keyboard(KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::PageDown),
                    }),
                    &mut has_focus,
                )
                .unwrap();
        }
        assert_eq!(global.state.git_logs[&0].detail.offset, last);
        let shift_down = InputEvent::Keyboard(KeyPress::WithModifiers {
            key: Key::SpecialKey(SpecialKey::Down),
            mask: ModifierKeysMask {
                shift_key_state: KeyState::Pressed,
                ..ModifierKeysMask::default()
            },
        });
        component
            .handle_event(&mut global, shift_down, &mut has_focus)
            .unwrap();
        assert_eq!(global.state.git_logs[&0].detail.offset, last);
    }

    /// The help page hides the description, but the sizes the page keys clamp against are
    /// still those of the current frame.
    #[tokio::test]
    async fn the_description_sizes_are_stored_while_help_is_open() {
        let (global, _, _) = long_body_frame(true).await;
        let detail = global.state.git_logs[&0].detail;
        assert!(detail.scroll_max > 0 && detail.page_size > 1, "{detail:?}");
    }

    /// Erasing the query one character at a time ends with an empty query, which is the
    /// keystroke one a reader erases with: it keeps the commit they picked rather than
    /// starting the newest-50 list again from row 0.
    #[tokio::test]
    async fn erasing_the_query_keeps_the_commit_of_the_selection() {
        use crate::tui::pane_manager::Window;
        let mut state = crate::tui::state::AppState::blank_for_test();
        state
            .pane_manager
            .push_window(Window::GitLog(0), Side::After);
        state.pane_manager.set_focus(Window::GitLog(0));
        let win = two_named_commits();
        state.git_logs.insert(
            0,
            crate::tui::panes::git_log::state::GitLogWindowState {
                search_active: true,
                ..win
            },
        );
        let mut global = crate::tui::test_support::global_data(state);
        let mut component = GitLogPaneComponent::new(crate::tui::pane_component::pane_id(0));
        component
            .handle_event(
                &mut global,
                key(Key::Character('f')),
                &mut HasFocus::default(),
            )
            .unwrap();
        component
            .handle_event(
                &mut global,
                key(Key::Character('e')),
                &mut HasFocus::default(),
            )
            .unwrap();
        let win = &global.state.git_logs[&0];
        assert_eq!(win.query.text(), "fe");
        assert_eq!(win.selected, 0);
        for _ in 0..2 {
            component
                .handle_event(
                    &mut global,
                    key(Key::SpecialKey(SpecialKey::Backspace)),
                    &mut HasFocus::default(),
                )
                .unwrap();
        }
        let win = &global.state.git_logs[&0];
        assert!(win.query.text().is_empty());
        assert!(win.filtered.is_none());
        assert_eq!(
            win.selected, 1,
            "back on the commit, not on the row the ranking put it on"
        );
    }

    /// A cursor key inside the query leaves the list alone: the reader who walked down to a
    /// match corrects their typo with Left and Right without losing the row they picked.
    /// The arrows that walk the matches (Up, Down, Home, End) are the log's, not the query's.
    #[tokio::test]
    async fn a_cursor_key_in_the_query_keeps_the_selection_off_the_top() {
        use crate::tui::pane_manager::Window;
        let mut state = crate::tui::state::AppState::blank_for_test();
        state
            .pane_manager
            .push_window(Window::GitLog(0), Side::After);
        state.pane_manager.set_focus(Window::GitLog(0));
        let win = two_named_commits();
        state.git_logs.insert(
            0,
            crate::tui::panes::git_log::state::GitLogWindowState {
                search_active: true,
                ..win
            },
        );
        let mut global = crate::tui::test_support::global_data(state);
        let mut component = GitLogPaneComponent::new(crate::tui::pane_component::pane_id(0));
        // The one letter both summaries hold: two matches, so there is a second row to walk to.
        component
            .handle_event(
                &mut global,
                key(Key::Character('o')),
                &mut HasFocus::default(),
            )
            .unwrap();
        let win = global.state.git_logs.get_mut(&0).expect("the window");
        assert_eq!(win.filtered, Some(vec![0, 1]));
        assert_eq!(win.selected, 0, "the keystroke takes the top match");
        win.selected = 1;

        for cursor in [
            Key::SpecialKey(SpecialKey::Left),
            Key::SpecialKey(SpecialKey::Right),
        ] {
            component
                .handle_event(&mut global, key(cursor), &mut HasFocus::default())
                .unwrap();
            let win = &global.state.git_logs[&0];
            assert_eq!(win.query.text(), "o", "the cursor key left the text alone");
            assert_eq!(win.selected, 1, "the row the reader walked to");
        }
    }

    /// Each pane reads the window of its own slot out of the stack, so two git logs in two
    /// slots and a discussion in a third each see their own, never a neighbour's.
    #[test]
    fn each_pane_names_its_own_window() {
        use crate::tui::pane_component::pane_id;
        use crate::tui::pane_manager::PaneManager;
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::git_log::GitLogPaneComponent;
        use crate::tui::state::AppState;
        let mut state = AppState {
            pane_manager: PaneManager::new(),
            ..Default::default()
        };
        state
            .pane_manager
            .push_window(Window::GitLog(7), Side::After);
        state
            .pane_manager
            .push_window(Window::GitLog(3), Side::After);
        state
            .pane_manager
            .push_window(Window::Report(0), Side::After);
        state
            .pane_manager
            .push_window(Window::Discussion(5), Side::After);
        let named: Vec<Option<usize>> = (0..4)
            .map(|slot| GitLogPaneComponent::new(pane_id(slot)).window_id(&state))
            .collect();
        assert_eq!(named, vec![None, None, Some(3), Some(7)]);
        // A pane draws whatever its slot holds, not the window it was created for.
        let second = GitLogPaneComponent::new(pane_id(2));
        state.pane_manager.send_to_back(&Window::Report(0));
        assert_eq!(
            second.window_id(&state),
            Some(7),
            "slot 2 now shows the git log that trailed the conversation tree"
        );
    }
}
