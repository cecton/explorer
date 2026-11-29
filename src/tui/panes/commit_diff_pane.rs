//! One commit's changes, in a window of its own: a diff is long and wide, and the log
//! above it keeps the room it needs to stay readable.
//!
//! A line longer than the pane wraps rather than being cut, so nothing of a change is out
//! of reach, and the window scrolls a logical line at a time — the unit a diff is read in —
//! rather than a screen row, which a wrapped line would make ambiguous.
//!
//! `/` and `?` search the changes by regular expression, `n` and `N` step between the
//! matches. The match positions are found per diff line and cut at the wrap points when
//! they are painted, so a match spanning a wrap shows whole on both of its rows.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a search error stays in the title bar.
const ERROR_SHOWN_FOR: Duration = Duration::from_secs(3);

pub struct CommitDiffPaneComponent {
    id: FlexBoxId,
}

impl CommitDiffPaneComponent {
    pub fn new(id: FlexBoxId) -> Self {
        Self { id }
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
        let summary = match state.commit_diffs.get(id) {
            Some(CommitLoad::Ready(diff)) => diff.summary.as_str(),
            _ => "",
        };
        let mut title = if summary.is_empty() {
            format!("commit {short}")
        } else {
            format!("commit {short} {summary}")
        };
        if let Some(search) = state
            .diff_searches
            .get(&id)
            .and_then(|state| state.search.as_ref())
        {
            title.push_str(&format!(" — /{}", search.pattern));
        }
        title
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
        state.mark_session_dirty();
    }

    /// Starts loading the diff of `id` unless it is loaded or loading already.
    pub(crate) fn load(
        state: &mut crate::tui::state::AppState,
        main_tx: crate::signal::MainTx,
        id: [u8; 20],
        summary: String,
    ) {
        use crate::signal::AppSignal;
        use crate::tui::state::CommitDiff;
        if !state.commit_diffs.begin(id) {
            return;
        }
        match state.repo.clone() {
            Some(repo) => {
                tokio::task::spawn_blocking(move || {
                    let result = crate::git::load_commit_diff(&repo, id).map(|text| {
                        Arc::new(CommitDiff {
                            summary,
                            lines: Arc::new(crate::git::classify_diff(&text)),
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
    ) -> &mut crate::tui::state::DiffSearchState {
        state.diff_searches.entry(id).or_default()
    }

    /// The diff lines of `id`, once they are there.
    pub(crate) fn lines_of(
        state: &crate::tui::state::AppState,
        id: [u8; 20],
    ) -> Option<Arc<Vec<crate::git::DiffLine>>> {
        use crate::tui::state::CommitLoad;
        match state.commit_diffs.get(id) {
            Some(CommitLoad::Ready(diff)) => Some(Arc::clone(&diff.lines)),
            _ => None,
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

            // Esc clears the search before it closes the window: a reader who means to
            // drop the highlights must not lose the diff with them.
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
                key: Key::SpecialKey(SpecialKey::Esc),
            }) = input_event
            {
                crate::tui::focus::close_window(state, window);
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Backspace),
            }) = input_event
            {
                state.pane_manager.send_to_back(&window);
                state.mark_session_dirty();
                return Ok(EventPropagation::ConsumedRender);
            }

            // The pane's page size is the number of logical lines the last frame painted,
            // so the shared paging keys already move by one diff page.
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

            let diff = state.commit_diffs.get(id).cloned();
            use crate::tui::state::CommitLoad;
            let lines = match &diff {
                Some(CommitLoad::Ready(diff)) => Some(Arc::clone(&diff.lines)),
                _ => None,
            };
            let error = match &diff {
                Some(CommitLoad::Failed(error)) => Some(error.clone()),
                _ => None,
            };

            let line_count = lines.as_ref().map_or(0, |lines| lines.len());
            state.pane_manager.clamp_scroll(&window);
            let scroll = state.pane_manager.window_scroll(&window);

            let pane_bg = state.theme.ui.background;
            let mut render_ops = RenderOpIRVec::new();
            let painted = match (&lines, &error) {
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
                    0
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
                    0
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
                    0
                }
                (Some(lines), _) if lines.is_empty() => {
                    paint_centered(
                        &mut render_ops,
                        origin,
                        pane_width,
                        total_rows,
                        "(no diff)",
                        state.theme.ui.text,
                        pane_bg,
                    );
                    0
                }
                (Some(lines), _) => {
                    let search = state.diff_searches.get(&id).and_then(|s| s.search.as_ref());
                    paint_diff(
                        &mut render_ops,
                        &state.theme,
                        origin,
                        total_rows,
                        pane_width,
                        lines,
                        scroll,
                        search,
                    )
                }
            };
            // A page is the logical lines painted, not the rows: a wrapped line is one line
            // however many rows it takes, and paging by rows would skip diff lines.
            state
                .pane_manager
                .set_window_page_size(&window, painted.max(1));
            state.pane_manager.set_window_scroll_max(
                &window,
                crate::tui::pane_manager::scroll_extent(line_count, painted.max(1)),
            );
            state.pane_manager.set_window_scroll(&window, scroll);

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
/// being line-local so it can be cut at the wrap points when the line is painted.
pub(crate) fn diff_matches(
    lines: &[crate::git::DiffLine],
    search: &crate::tui::state::TextSearch,
) -> Vec<(usize, usize, usize)> {
    let mut found = Vec::new();
    for (index, line) in lines.iter().enumerate() {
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
    /// scrolls that diff line to the top of the window.
    fn goto_match(
        state: &mut crate::tui::state::AppState,
        id: [u8; 20],
        direction: crate::tui::state::SearchDirection,
    ) {
        use crate::tui::pane_manager::Window;
        let Some(lines) = Self::lines_of(state, id) else {
            return;
        };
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
        let window = Window::CommitDiff(id);
        let scroll = state.pane_manager.window_scroll(&window);
        let Some((line, start, _end)) = search.step(&matches, scroll, direction) else {
            return;
        };
        if let Some(search) = state
            .diff_searches
            .get_mut(&id)
            .and_then(|stored| stored.search.as_mut())
        {
            search.current = Some((line, start));
        }
        state.pane_manager.set_window_scroll(&window, line);
        state.pane_manager.clamp_scroll(&window);
    }
}

/// The colors of the diff row kinds.
fn kind_color(
    kind: crate::git::DiffKind,
    theme: &crate::tui::theme::HelixTheme,
) -> crate::tui::theme::Color {
    use crate::git::DiffKind;
    match kind {
        DiffKind::FileHeader | DiffKind::File => theme.color_for_scope("function"),
        DiffKind::Hunk => theme.color_for_scope("diff.delta"),
        DiffKind::Add => theme.color_for_scope("diff.plus"),
        DiffKind::Del => theme.color_for_scope("diff.minus"),
        DiffKind::Context => theme.ui.text,
    }
}

/// Paints a diff from `scroll` down, one logical line per row until the rows run out, and
/// answers how many logical lines it painted: one page of PageUp/PageDown. A line longer
/// than the pane wraps, and its continuation rows carry one column of indent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_diff(
    render_ops: &mut RenderOpIRVec,
    theme: &crate::tui::theme::HelixTheme,
    origin: VPPos,
    rows: usize,
    pane_width: usize,
    lines: &[crate::git::DiffLine],
    scroll: usize,
    search: Option<&crate::tui::state::TextSearch>,
) -> usize {
    let bg = theme.ui.background;
    let bg_style = theme.ui.text.on(bg);
    let match_bg = theme.ui.matched;
    let current_bg = theme.ui.selection;
    let mut painted = 0;
    let mut row = 0;
    let mut index = scroll;
    while row < rows {
        let Some(line) = lines.get(index) else {
            break;
        };
        let style = kind_color(line.kind, theme).on(bg);
        // The match ranges on this line, so a wrapped row can paint the ones it shows
        // without asking the regex again.
        let found: Vec<(usize, usize, crate::tui::theme::Color)> = match search {
            Some(search) => search
                .regex
                .find_iter(&line.text)
                .filter(|found| found.start() < found.end())
                .map(|found| {
                    let current = search.current == Some((index, found.start()));
                    let bg = if current { current_bg } else { match_bg };
                    (found.start(), found.end(), bg)
                })
                .collect(),
            None => Vec::new(),
        };
        for (part, (piece_start, piece)) in wrap_diff_line(&line.text, pane_width)
            .into_iter()
            .enumerate()
        {
            if row >= rows {
                break;
            }
            let runs = piece_runs(piece, piece_start, part, &found, style, theme);
            crate::tui::widgets::text_row::paint_row(
                render_ops, origin, row, pane_width, bg_style, &runs,
            );
            row += 1;
        }
        index += 1;
        painted += 1;
    }
    while row < rows {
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
    painted
}

/// The runs one row of a diff line is painted as: the line's own style, cut where a search
/// match begins and ends, and indented one column on a continuation row.
#[allow(clippy::too_many_arguments)]
fn piece_runs(
    piece: &str,
    piece_start: usize,
    part: usize,
    found: &[(usize, usize, crate::tui::theme::Color)],
    style: TuiStyle,
    theme: &crate::tui::theme::HelixTheme,
) -> Vec<(String, TuiStyle)> {
    let mut runs: Vec<(String, TuiStyle)> = Vec::new();
    if part > 0 {
        runs.push((" ".to_string(), style));
    }
    let piece_end = piece_start + piece.len();
    let mut at = 0;
    for &(lo, hi, mark_bg) in found {
        // A match is painted on the row its bytes fall on: one crossing a wrap point shows
        // whole on both rows, cut at the edge of each.
        let lo = lo.max(piece_start);
        let hi = hi.min(piece_end);
        if lo >= hi {
            continue;
        }
        let (local_lo, local_hi) = (lo - piece_start, hi - piece_start);
        if local_lo > at {
            runs.push((piece[at..local_lo].to_string(), style));
        }
        let marked =
            crate::tui::widgets::contrast::ensure_readable_fg(theme.ui.text, mark_bg).on(mark_bg);
        runs.push((piece[local_lo..local_hi].to_string(), marked));
        at = local_hi;
    }
    if at < piece.len() {
        runs.push((piece[at..].to_string(), style));
    }
    runs
}

/// The rows one diff line fills at `width`, each with its byte offset in the line: the
/// first as it stands, the rest indented one column and wrapped one column tighter, so a
/// wrapped add or del keeps reading as one line without losing the last column of any row.
fn wrap_diff_line(text: &str, width: usize) -> Vec<(usize, &str)> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut rest = text;
    let mut base = 0;
    let mut available = width;
    while let Some((offset, head)) = crate::tui::widgets::text_layout::wrap(rest, available)
        .into_iter()
        .next()
    {
        rows.push((base + offset, head));
        // `wrap` drops the whitespace it broke on; step over it before wrapping the rest.
        let mut next = offset + head.len();
        while let Some(c) = rest[next..].chars().next().filter(|c| c.is_whitespace()) {
            next += c.len_utf8();
        }
        rest = &rest[next..];
        base += next;
        if rest.is_empty() {
            break;
        }
        available = width - 1;
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> crate::tui::theme::HelixTheme {
        crate::tui::theme::HelixTheme::from_name("adwaita-light").expect("bundled theme")
    }

    /// The text of the rows `wrap_diff_line` answers, their offsets dropped.
    fn texts(text: &str, width: usize) -> Vec<&str> {
        wrap_diff_line(text, width)
            .into_iter()
            .map(|(_, row)| row)
            .collect()
    }

    fn lines_of(texts: &[&str]) -> Vec<crate::git::DiffLine> {
        use crate::git::DiffKind;
        texts
            .iter()
            .map(|text| crate::git::DiffLine {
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
        for width in 2..40 {
            let rows = wrap_diff_line(text, width);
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

    /// A page is the logical lines painted, so a wrapped line never costs the diff a line
    /// that paging then skips over.
    #[test]
    fn a_painted_diff_counts_the_logical_lines_it_showed_not_the_rows() {
        let theme = theme();
        let lines = lines_of(&["line 0", "line 1", "line 2", "line 3", "line 4"]);
        let area = vp_col(0) + vp_row(0);
        let mut ops = RenderOpIRVec::new();
        assert_eq!(
            paint_diff(&mut ops, &theme, area, 2, 40, &lines, 0, None),
            2,
            "two rows show two logical lines when nothing wraps"
        );
        assert_eq!(
            paint_diff(&mut ops, &theme, area, 2, 40, &lines, 4, None),
            1,
            "scrolled to the end, one logical line is left"
        );
        assert_eq!(paint_diff(&mut ops, &theme, area, 2, 40, &[], 0, None), 0);

        // One line long enough to take both rows: it is still one line, so a page of two
        // rows is a page of one line and the next page starts at the second.
        let long = lines_of(&["a line long enough to wrap in a pane two columns wide", "b"]);
        assert_eq!(paint_diff(&mut ops, &theme, area, 2, 2, &long, 0, None), 1);
    }

    #[test]
    fn a_title_names_the_commit_and_its_summary_once_the_diff_is_there() {
        use crate::tui::state::AppState;
        use crate::tui::state::CommitDiff;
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
        state.pane_manager.set_window_page_size(&window, 4);
        state
            .pane_manager
            .set_window_scroll_max(&window, crate::tui::pane_manager::scroll_extent(20, 4));
        assert!(state.pane_manager.scroll_for_input(
            &window,
            &crate::tui::test_support::key(Key::SpecialKey(SpecialKey::PageDown))
        ));
        assert_eq!(state.pane_manager.window_scroll(&window), 4);
    }

    /// A diff window in slot 0 of a blank state, showing `id`, with `text` as its diff.
    fn diff_in_a_frame(
        text: &str,
    ) -> (
        crate::tui::test_support::GlobalDataForTests,
        CommitDiffPaneComponent,
        [u8; 20],
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        use crate::tui::state::CommitDiff;
        let id = [7u8; 20];
        let mut state = AppState::blank_for_test();
        state.pane_manager.push_window(Window::CommitDiff(id));
        state.pane_manager.focused_window = Some(Window::CommitDiff(id));
        state.commit_diffs.finish(
            id,
            Ok(Arc::new(CommitDiff {
                summary: "feat: one".to_string(),
                lines: Arc::new(crate::git::classify_diff(text)),
            })),
        );
        // What a rendered frame leaves behind, so a jump can move the view: the pane
        // manager holds a window's scroll extent and page, and clamps a jump to them.
        state
            .pane_manager
            .set_window_page_size(&Window::CommitDiff(id), 3);
        state
            .pane_manager
            .set_window_scroll_max(&Window::CommitDiff(id), 40);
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
        let (mut global, mut component, id) = diff_in_a_frame(
            "diff --git a/x b/x\n@@ -1 +1 @@\n-let one = 1;\n+let one = 2;\n context\n",
        );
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
        // The two `one`s are on diff lines 2 and 3, at the byte the `let ` ends on.
        assert_eq!(search.current, Some((2, 5)));
        let window = Window::CommitDiff(id);
        assert_eq!(global.state.pane_manager.window_scroll(&window), 2);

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
            Some((3, 5))
        );
        // Past the last match: back to the first.
        global.state.pane_manager.set_window_scroll(&window, 3);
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
            Some((2, 5))
        );
    }

    /// A pattern holding `n`, `?` or `N` is typed into the input: those are the keys that
    /// move through matches everywhere else, and the input has to win while it is open.
    #[tokio::test]
    async fn the_input_takes_the_keys_that_would_move_between_matches() {
        let (mut global, mut component, id) = diff_in_a_frame("+ nN?\n");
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

    /// Esc drops the highlights first, and only closes the window once there are none.
    #[tokio::test]
    async fn esc_clears_the_search_before_it_closes_the_window() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = diff_in_a_frame("+ a match\n");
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

        component
            .handle_event(&mut global, esc, &mut HasFocus::default())
            .unwrap();
        assert!(
            !global
                .state
                .pane_manager
                .window_stack
                .contains(&Window::CommitDiff(id)),
            "the second Esc closes the window"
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
        let mut ops = RenderOpIRVec::new();
        // Four columns the first row, three the rest: `abcd`, then `efg`, then `hij`.
        paint_diff(
            &mut ops,
            &theme,
            vp_col(0) + vp_row(0),
            4,
            4,
            &lines,
            0,
            Some(&search),
        );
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
        let (mut global, mut component, id) = diff_in_a_frame("+ nothing here\n");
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
        let (mut global, mut component, id) = diff_in_a_frame("+ a match\n");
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
        let (mut global, mut component, id) = diff_in_a_frame("+ a match\n");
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
}
