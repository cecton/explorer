#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::sync::Arc;

/// The area of the log's rows in a frame.
pub(crate) struct LogArea {
    pub(crate) origin: VPPos,
    pub(crate) pane_width: usize,
    pub(crate) total_rows: usize,
}

/// What a frame paints in the log's rows, one entry per row.
pub(crate) struct LogRows<'a> {
    pub(crate) history: &'a crate::git::LogHistory,
    pub(crate) scroll: usize,
    pub(crate) selected: usize,
    pub(crate) entries: &'a [usize],
    pub(crate) matches: &'a [Vec<u32>],
}

/// Blanks the area and writes `text` on its first row.
pub(crate) fn paint_log_message(
    render_ops: &mut RenderOpIRVec,
    area: &LogArea,
    text: &str,
    message_style: TuiStyle,
    bg_style: TuiStyle,
) {
    let LogArea {
        origin,
        pane_width,
        total_rows,
    } = *area;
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
    if total_rows > 0 {
        crate::tui::widgets::text_row::paint_runs(
            render_ops,
            origin,
            0,
            0,
            &[(text.to_string(), message_style)],
            pane_width,
        );
    }
}

/// Paints the log's rows: the selection stripe, the date column, the summary and the refs.
pub(crate) fn paint_log_rows(
    render_ops: &mut RenderOpIRVec,
    theme: &crate::tui::theme::HelixTheme,
    area: &LogArea,
    rows: &LogRows,
) {
    let LogArea {
        origin,
        pane_width,
        total_rows,
    } = *area;
    let LogRows {
        history,
        scroll,
        selected,
        entries: row_entries,
        matches: row_matches,
    } = *rows;
    let ui = &theme.ui;
    let bg = ui.background;
    let bg_style = ui.text.on(bg);
    let selected_bg = ui.selection;
    let normal_fg = ui.text;
    let selected_text_style = normal_fg.on(selected_bg);
    let match_fg = ui.matched;
    let linenum_bg = ui.line_number_bg;
    let linenum_selected_fg = if linenum_bg == ui.selection {
        ui.cursor
    } else {
        ui.selection_fg
    };
    let linenum_normal_style = ui.line_number.on(linenum_bg);
    let linenum_selected_style = linenum_selected_fg.on(linenum_bg);
    for row_offset in 0..total_rows {
        let vis_idx = scroll + row_offset;
        let is_selected = vis_idx == selected;
        let row_style = if is_selected {
            selected_text_style
        } else {
            bg_style
        };
        crate::tui::widgets::text_row::paint_row(
            render_ops,
            origin,
            row_offset,
            pane_width,
            row_style,
            &[],
        );
        let Some(&entry_idx) = row_entries.get(row_offset) else {
            continue;
        };
        let Some(entry) = history.entries.get(entry_idx) else {
            continue;
        };
        let matches = row_matches.get(row_offset).map_or(&[][..], Vec::as_slice);
        let (left, summary) = log_row_parts(entry, pane_width);
        let left_width = crate::tui::widgets::text_layout::display_width(&left);
        let left_style = if is_selected {
            linenum_selected_style
        } else {
            linenum_normal_style
        };
        crate::tui::widgets::text_row::paint_runs(
            render_ops,
            origin,
            row_offset,
            0,
            &[(left, left_style)],
            pane_width,
        );

        let type_span = crate::git::commit_type_prefix(&summary).map(|(ty, len)| {
            (
                summary.char_indices().take_while(|(b, _)| *b < len).count(),
                commit_type_color(theme, ty),
            )
        });

        let background = if is_selected { selected_bg } else { bg };
        let style_of = |char_i: usize| {
            let fg = match type_span.as_ref() {
                Some((len, color)) if char_i < *len => *color,
                _ if crate::tui::widgets::fuzzy::matched(matches, char_i) => match_fg,
                _ => normal_fg,
            };
            fg.on(background)
        };
        let mut summary_ops = RenderOpIRVec::new();
        crate::tui::widgets::fuzzy::paint_runs(&mut summary_ops, &summary, style_of);
        for op in summary_ops.iter() {
            match op {
                RenderOpIR::Common(RenderOpCommon::MoveCursorPositionRelTo(at, pos)) => {
                    *render_ops += RenderOpCommon::MoveCursorPositionRelTo(
                        *at,
                        vp_col(pos.col_index.as_u16() + left_width as u16) + vp_row(pos.row_index),
                    );
                }
                other => *render_ops += other.clone(),
            }
        }

        let spare = pane_width
            .saturating_sub(left_width)
            .saturating_sub(crate::tui::widgets::text_layout::display_width(&summary))
            .saturating_sub(2);
        let labels = row_labels(
            history.head == Some(entry.id),
            spare,
            history.refs.get(&entry.id).map_or(&[][..], Vec::as_slice),
        );
        if !labels.runs().is_empty() {
            let start = pane_width.saturating_sub(labels.width());
            let runs = labels.styled_runs(theme, background, None);
            crate::tui::widgets::text_row::paint_runs(
                render_ops, origin, row_offset, start, &runs, pane_width,
            );
        }
    }
}

/// The commit the window's selection points at, once its log is loaded and the selection
/// is within it.
pub(crate) fn selected_commit(win: &crate::tui::state::GitLogWindowState) -> Option<[u8; 20]> {
    let history = win.shown()?;
    let entry = selected_entry(win, history)?;
    Some(entry.id)
}

/// The summary of the commit the selection points at, which names its diff's window before
/// the diff is computed.
pub(crate) fn selected_summary(win: &crate::tui::state::GitLogWindowState) -> Option<String> {
    let history = win.shown()?;
    let entry = selected_entry(win, history)?;
    Some(entry.summary.clone())
}

pub(crate) fn selected_entry<'a>(
    win: &crate::tui::state::GitLogWindowState,
    history: &'a crate::git::LogHistory,
) -> Option<&'a crate::git::LogEntry> {
    let entry_idx = match win.filtered.as_ref() {
        Some(matches) => *matches.get(win.selected)?,
        None if win.selected < history.entries.len() => win.selected,
        None => return None,
    };
    history.entries.get(entry_idx)
}

/// Drops the commit data nothing shows any more: a scroll through a long history asks for
/// one header after another, and must not keep every commit it passed. A diff is kept while
/// its window is open, since that window is its only reader.
pub(crate) fn prune_commit_caches(state: &mut crate::tui::state::AppState) {
    use crate::tui::pane_manager::Window;
    let headers: std::collections::HashSet<[u8; 20]> = state
        .git_logs
        .values()
        .filter_map(selected_commit)
        .collect();
    let diffs: std::collections::HashSet<[u8; 20]> = state
        .pane_manager
        .window_stack
        .iter()
        .filter_map(|window| match window {
            Window::CommitDiff(id) => Some(*id),
            _ => None,
        })
        .collect();
    state.commit_headers.retain(&headers);
    state.commit_diffs.retain(&diffs);
    // A search belongs to the diff it found its matches in: with the diff gone, so is it.
    state.diff_searches.retain(|id, _| diffs.contains(id));
    state.diff_views.retain(|id, _| diffs.contains(id));
}

/// Starts loading the header of commit `id`.
pub(crate) fn spawn_header_load(
    state: &crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    id: [u8; 20],
) {
    use crate::signal::AppSignal;
    match state.repo.clone() {
        Some(repo) => {
            tokio::task::spawn_blocking(move || {
                let result = crate::git::load_commit_header(&repo, id).map(Arc::new);
                crate::signal::send(&main_tx, AppSignal::CommitHeaderLoaded { id, result });
            });
        }
        None => {
            crate::signal::send(
                &main_tx,
                AppSignal::CommitHeaderLoaded {
                    id,
                    result: Err("open repository: not a git repository".to_string()),
                },
            );
        }
    }
}

/// The entries of `entries` whose summary holds the query, best match first. Only the
/// indices: the chars a painted row highlights are matched again, for that row alone.
pub(crate) fn run_log_match(text: &str, entries: &[crate::git::LogEntry]) -> Vec<usize> {
    use crate::util::fuzzy::Kind;
    crate::util::fuzzy::ranked(
        Kind::Plain,
        text,
        entries
            .iter()
            .enumerate()
            .map(|(i, entry)| (i, &entry.summary)),
    )
    .unwrap_or_else(|| (0..entries.len()).collect())
}

/// The entries painted from `scroll` down for `rows` rows, filtered or not: a filtered
/// window paints its matches, an unfiltered one the log itself.
pub(crate) fn painted_entries(
    win: &crate::tui::state::GitLogWindowState,
    scroll: usize,
    rows: usize,
) -> Vec<usize> {
    match win.filtered.as_ref() {
        Some(matches) => matches.iter().skip(scroll).take(rows).copied().collect(),
        None => {
            let total = win.shown().map_or(0, |history| history.entries.len());
            (scroll..scroll + rows)
                .take_while(|index| *index < total)
                .collect()
        }
    }
}

/// The chars the query matched in each of `visible`, the entries a frame paints: the filter
/// ranked the whole log, only the rows on screen are matched again, and the cost follows the
/// pane's height instead of the log's length.
pub(crate) fn visible_matches(
    query: &mut crate::util::fuzzy::Query,
    win: &crate::tui::state::GitLogWindowState,
    visible: &[usize],
) -> Vec<Vec<u32>> {
    if win.filtered.is_none() {
        return Vec::new();
    }
    query.set(win.query.text());
    let mut indices = Vec::new();
    let entries = win.shown();
    visible
        .iter()
        .map(|&entry_idx| {
            let Some(entry) = entries.and_then(|history| history.entries.get(entry_idx)) else {
                return Vec::new();
            };
            query.match_indices(&entry.summary, &mut indices);
            indices.clone()
        })
        .collect()
}

/// Whether a `/` query is typed and the history it ranks is not there yet.
pub(crate) fn index_pending(win: &crate::tui::state::GitLogWindowState) -> bool {
    use crate::tui::state::CommitLoad;
    !win.query.text().is_empty() && !matches!(win.index.as_ref(), Some(CommitLoad::Ready(_)))
}

/// Whether the index stops at the cap, so an old match may sit past its end.
pub(crate) fn index_truncated(
    load: &crate::tui::state::CommitLoad<Arc<crate::git::LogHistory>>,
) -> bool {
    use crate::tui::state::CommitLoad;
    matches!(load, CommitLoad::Ready(index) if index.truncated)
}

/// What walking the whole history failed with, while a `/` query waits on it.
pub(crate) fn index_error(win: &crate::tui::state::GitLogWindowState) -> Option<&str> {
    use crate::tui::state::CommitLoad;
    match win.index.as_ref() {
        Some(CommitLoad::Failed(error)) => Some(error.as_str()),
        _ => None,
    }
}

/// What a new ranking does with the selection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Follow {
    /// The commit that was selected before, wherever the ranking put it, so clearing the
    /// query or a reload leaves the reader on the commit they picked.
    Commit,
    /// The best match: a short query matches a great many commits, and the one that was
    /// selected had no say in where the ranking puts it.
    Top,
}

pub(crate) fn apply_filter(win: &mut crate::tui::state::GitLogWindowState, follow: Follow) {
    use crate::tui::state::CommitLoad;
    // A new ranking can point the list at another commit: the body scroll no longer fits,
    // and `move_selection` only resets it when the index itself moves.
    win.detail.offset = 0;
    // A row number names a different commit in a different list, and the filter exists to
    // reach one commit: the selection follows the commit it is on, not the row it was on.
    let kept = match follow {
        Follow::Commit => selected_commit(win),
        Follow::Top => None,
    };
    if win.query.text().is_empty() {
        win.filtered = None;
        win.selected = kept.and_then(|id| row_of(win.shown(), id)).unwrap_or(0);
        return;
    }
    let Some(CommitLoad::Ready(index)) = win.index.as_ref() else {
        // The whole history is still on its way: the list says so and shows nothing
        // rather than the handful of newest commits, which would read as no match.
        win.filtered = Some(Vec::new());
        win.selected = 0;
        return;
    };
    let index = Arc::clone(index);
    let matches = run_log_match(win.query.text(), &index.entries);
    let kept_row = kept.and_then(|id| {
        matches
            .iter()
            .position(|entry| index.entries[*entry].id == id)
    });
    let kept = matches
        .into_iter()
        .take(crate::tui::panes::git_log::LOG_LIST_LIMIT)
        .collect();
    win.filtered = Some(kept);
    let visible = win.filtered.as_ref().map_or(0, Vec::len);
    win.selected = match kept_row {
        Some(row) if row < visible => row,
        _ => 0,
    };
}

/// The row `id` sits on in `history`, when it is there.
fn row_of(history: Option<&Arc<crate::git::LogHistory>>, id: [u8; 20]) -> Option<usize> {
    history?.entries.iter().position(|entry| entry.id == id)
}

/// Shows the entries a reload read, or its error; the selection follows the new list.
///
/// The list a reload brings is the newest commits only, and it drops `index` with the
/// history it walked: a `/` filter then waits, with the list saying so, for the fresh
/// walk the next frame starts.
pub(crate) fn log_loaded(
    state: &mut crate::tui::state::AppState,
    id: usize,
    result: &Result<Arc<crate::git::LogHistory>, String>,
) {
    let Some(win) = state.git_logs.get_mut(&id) else {
        return;
    };
    win.drop_index();
    match result {
        Ok(entries) => {
            win.list = Some(Arc::clone(entries));
            win.error = None;
            let count = entries.entries.len();
            if win.selected >= count {
                win.selected = count.saturating_sub(1);
            }
            if win.filtered.is_none() {
                return;
            }
            apply_filter(win, Follow::Commit);
        }
        Err(e) => win.error = Some(e.clone()),
    }
}

/// The whole history a `/` filter asked for arrived: the filter is ranked again over it.
pub(crate) fn index_loaded(
    state: &mut crate::tui::state::AppState,
    id: usize,
    walk: u64,
    result: &Result<Arc<crate::git::LogHistory>, String>,
) {
    use crate::tui::state::CommitLoad;
    let Some(win) = state.git_logs.get_mut(&id) else {
        return;
    };
    // A reload or a change of source dropped the index while this walk was in flight, and
    // the next frame started another: this one's history aged under it, and only the walk
    // the window is waiting on now may become the index a filter ranks.
    if win.index_walk != walk {
        return;
    }
    win.index = Some(match result {
        Ok(index) => CommitLoad::Ready(Arc::clone(index)),
        Err(error) => CommitLoad::Failed(error.clone()),
    });
    if win.query.text().is_empty() {
        return;
    }
    apply_filter(win, Follow::Commit);
}

/// Reloads every log window and the refs after the history or the refs moved.
pub(crate) fn history_changed(state: &crate::tui::state::AppState, main_tx: crate::signal::MainTx) {
    use crate::signal::AppSignal;
    for (id, win) in &state.git_logs {
        crate::tui::panes::git_log::GitLogPaneComponent::reload_log(
            state.repo.clone(),
            main_tx.clone(),
            *id,
            &win.source,
        );
    }
    if let Some(repo) = state.repo.clone() {
        tokio::task::spawn_blocking(move || {
            let result = crate::git::load_refs(&repo).map(Arc::new);
            crate::signal::send(&main_tx, AppSignal::GitRefsLoaded(result));
        });
    }
}

/// Keeps refs read without error, and refreshes the branch picker when it is open.
pub(crate) fn refs_loaded(
    state: &mut crate::tui::state::AppState,
    result: &Result<Arc<Vec<crate::git::GitRef>>, String>,
) {
    use crate::tui::modal::Modal;
    if let Ok(refs) = result {
        state.git_refs = Some(Arc::clone(refs));
    }
    if matches!(state.modal, Some(Modal::BranchPicker(_))) {
        crate::tui::modal::branch_picker::refresh(state);
    }
}

pub(crate) fn visible_len(win: &crate::tui::state::GitLogWindowState) -> usize {
    let total = win.shown().map_or(0, |history| history.entries.len());
    win.filtered.as_ref().map_or(total, |matches| matches.len())
}

/// The colors of a branch and a tag name: the `namespace` and `special` scopes, the tag
/// taking a fixed orange where the theme gives both one color.
pub(crate) fn ref_colors(
    theme: &crate::tui::theme::HelixTheme,
) -> (crate::tui::theme::Color, crate::tui::theme::Color) {
    use crate::tui::theme::Color;
    let branch = theme.color_for_scope("namespace");
    let tag = match theme.color_for_scope("special") {
        tag if tag != branch => tag,
        _ => Color::from_u8(255, 170, 80),
    };
    (branch, tag)
}

pub(crate) fn commit_type_color(
    theme: &crate::tui::theme::HelixTheme,
    ty: &str,
) -> crate::tui::theme::Color {
    let scope = match ty {
        "feat" => "diff.plus",
        "fix" => "diff.minus",
        "perf" => "diff.delta",
        "docs" => "comment",
        "test" => "special",
        "refactor" => "keyword",
        "style" => "attribute",
        "build" => "type",
        "ci" => "constant",
        "chore" | "revert" => "operator",
        _ => return theme.ui.text,
    };
    theme.color_for_scope(scope)
}

pub(crate) fn log_row_parts(entry: &crate::git::LogEntry, pane_width: usize) -> (String, String) {
    let gap = "   ";
    let max_width = pane_width.saturating_sub(1);
    let summary_max = max_width
        .saturating_sub(crate::tui::widgets::text_layout::display_width(&entry.date) + gap.len());
    let summary = crate::tui::widgets::text_layout::truncate(&entry.summary, summary_max);
    (format!("{}{gap}", entry.date), summary)
}

/// The `HEAD` label a log row draws ahead of the refs of the commit HEAD points at.
pub(crate) const HEAD_BADGE: &str = "HEAD";

/// What one label run is, which is what decides its colour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LabelKind {
    Head,
    Separator,
    Ref(crate::git::RefKind),
    /// The `...` standing for the refs that did not fit: styled like a ref of that kind, but
    /// separate from them, since it is not a name a click can copy.
    Ellipsis(crate::git::RefKind),
}

/// The labels a log row draws at its right edge: the `HEAD` badge when HEAD sits on that
/// commit, the refs that fit in what is left of `spare`, and an ellipsis for the rest.
pub(crate) struct Labels<'a> {
    pub(crate) head: bool,
    pub(crate) shown: Vec<&'a crate::git::GitRef>,
    pub(crate) ellipsis: Option<crate::git::RefKind>,
}

impl Labels<'_> {
    /// The runs the labels are painted as, separators included: the one place they are
    /// spelled, so the width a row right-aligns by and what it paints cannot drift apart.
    pub(crate) fn runs(&self) -> Vec<(String, LabelKind)> {
        let mut runs: Vec<(String, LabelKind)> = Vec::new();
        if self.head {
            runs.push((HEAD_BADGE.to_string(), LabelKind::Head));
        }
        for git_ref in &self.shown {
            if !runs.is_empty() {
                runs.push((" ".to_string(), LabelKind::Separator));
            }
            runs.push((git_ref.name.clone(), LabelKind::Ref(git_ref.kind)));
        }
        if let Some(kind) = self.ellipsis {
            if !runs.is_empty() {
                runs.push((" ".to_string(), LabelKind::Separator));
            }
            runs.push(("...".to_string(), LabelKind::Ellipsis(kind)));
        }
        runs
    }

    /// The columns the labels take, so a row starts them at `pane_width - width`.
    pub(crate) fn width(&self) -> usize {
        let width_of = crate::tui::widgets::text_layout::display_width;
        self.runs().iter().map(|(text, _)| width_of(text)).sum()
    }

    /// The columns each shown ref name covers on a row whose labels start at `start`, in the
    /// order of `shown`: the hit boxes a click on a ref works in. Separators and the ellipsis
    /// stand for no name and get no span.
    pub(crate) fn ref_spans(&self, start: usize) -> Vec<RefSpan> {
        let width_of = crate::tui::widgets::text_layout::display_width;
        let mut spans = Vec::new();
        let mut col = start;
        for (text, kind) in self.runs() {
            let width = width_of(&text);
            if matches!(kind, LabelKind::Ref(_)) {
                spans.push(RefSpan {
                    start: col,
                    end: col + width,
                    name: text,
                });
            }
            col += width;
        }
        spans
    }

    /// The labels as styled runs, right-aligned on `row` by the caller. `flash` names the
    /// shown ref a click last copied: its run wears the selection instead of the background.
    pub(crate) fn styled_runs(
        &self,
        theme: &crate::tui::theme::HelixTheme,
        bg: crate::tui::theme::Color,
        flash: Option<usize>,
    ) -> Vec<(String, TuiStyle)> {
        use crate::git::RefKind;
        let (branch_fg, tag_fg) = ref_colors(theme);
        let mut runs = Vec::new();
        let mut shown = 0;
        for (text, kind) in self.runs() {
            let fg = match kind {
                LabelKind::Head => theme.ui.cursor,
                LabelKind::Separator => theme.ui.text,
                LabelKind::Ref(RefKind::Tag) | LabelKind::Ellipsis(RefKind::Tag) => tag_fg,
                LabelKind::Ref(_) | LabelKind::Ellipsis(_) => branch_fg,
            };
            let style = if matches!(kind, LabelKind::Ref(_)) && flash == Some(shown) {
                crate::tui::widgets::contrast::ensure_readable_fg(fg, theme.ui.selection)
                    .on(theme.ui.selection)
            } else {
                fg.on(bg)
            };
            if matches!(kind, LabelKind::Ref(_)) {
                shown += 1;
            }
            runs.push((text, style));
        }
        runs
    }
}

/// Where one shown ref name sits on a row: the display columns it covers, and the name a
/// click there copies.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct RefSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) name: String,
}

pub(crate) fn row_labels<'a>(
    at_head: bool,
    spare: usize,
    refs: &'a [crate::git::GitRef],
) -> Labels<'a> {
    let badge_width = crate::tui::widgets::text_layout::display_width(HEAD_BADGE);
    let head = at_head && spare >= badge_width;
    // The badge is followed by a space before the first ref name, and that space is part of
    // what the labels take: reserving the badge alone would let the row paint one column
    // past `spare`, which shows up as a ref name with its last letter cut off.
    let reserved = if head { badge_width + 1 } else { 0 };
    let (shown, ellipsis) = layout_refs(spare.saturating_sub(reserved), refs);
    Labels {
        head,
        shown,
        ellipsis,
    }
}

pub(crate) fn layout_refs(
    available: usize,
    refs: &[crate::git::GitRef],
) -> (Vec<&crate::git::GitRef>, Option<crate::git::RefKind>) {
    use crate::git::GitRef;
    use crate::git::RefKind;
    if available == 0 || refs.is_empty() {
        return (Vec::new(), None);
    }
    let mut shown: Vec<&GitRef> = refs.iter().collect();
    let mut ellipsis_kind: Option<RefKind> = None;
    loop {
        let mut width = shown
            .iter()
            .map(|r| crate::tui::widgets::text_layout::display_width(&r.name))
            .sum::<usize>()
            + shown.len().saturating_sub(1);
        if ellipsis_kind.is_some() {
            width += if shown.is_empty() { 3 } else { 4 };
        }
        if width <= available {
            return (shown, ellipsis_kind);
        }
        match shown.pop() {
            Some(dropped) => {
                if ellipsis_kind.is_none() {
                    ellipsis_kind = Some(dropped.kind);
                }
            }
            None => return (Vec::new(), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::panes::git_log::LOG_LIST_LIMIT;
    use crate::tui::panes::git_log::test_support::*;

    #[test]
    fn layout_refs_shows_all_when_they_fit() {
        use crate::git::RefKind;
        let refs = [
            git_ref(RefKind::Branch, "main"),
            git_ref(RefKind::Tag, "v1.0"),
        ];
        let (shown, ellipsis) = crate::tui::panes::git_log::list::layout_refs(40, &refs);
        assert_eq!(shown.len(), 2);
        assert_eq!(ellipsis, None);
    }

    #[test]
    fn layout_refs_drops_tags_first_with_tag_ellipsis() {
        use crate::git::RefKind;
        let refs = [
            git_ref(RefKind::Branch, "main"),
            git_ref(RefKind::Tag, "v1.0"),
            git_ref(RefKind::Tag, "v0.9"),
        ];
        let (shown, ellipsis) = crate::tui::panes::git_log::list::layout_refs(10, &refs);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].name, "main");
        assert_eq!(ellipsis, Some(RefKind::Tag));
    }

    #[test]
    fn layout_refs_shows_nothing_when_ellipsis_does_not_fit() {
        use crate::git::RefKind;
        let refs = [git_ref(RefKind::Branch, "main")];
        let (shown, ellipsis) = crate::tui::panes::git_log::list::layout_refs(2, &refs);
        assert!(shown.is_empty());
        assert_eq!(ellipsis, None);
    }

    #[test]
    fn row_labels_puts_the_head_badge_before_the_refs_that_fit() {
        use crate::git::RefKind;
        let refs = [
            git_ref(RefKind::Branch, "main"),
            git_ref(RefKind::Tag, "v1.0"),
        ];
        let labels = crate::tui::panes::git_log::list::row_labels(true, 40, &refs);
        assert!(labels.head);
        assert_eq!(labels.shown.len(), 2);
        assert_eq!(
            labels.width(),
            "HEAD".len() + 1 + "main".len() + 1 + "v1.0".len()
        );
        // Every column the width counts is a column the runs paint: no separator is
        // spelled twice, which is what once cut the last ref name short.
        let painted: usize = labels
            .runs()
            .iter()
            .map(|(text, _)| crate::tui::widgets::text_layout::display_width(text))
            .sum();
        assert_eq!(painted, labels.width());
    }

    #[test]
    fn row_labels_never_take_more_columns_than_they_are_given() {
        use crate::git::RefKind;
        let refs = [
            git_ref(RefKind::Branch, "feature-a"),
            git_ref(RefKind::Tag, "v1.0"),
            git_ref(RefKind::Branch, "main"),
        ];
        for spare in 0..40 {
            for at_head in [false, true] {
                let labels = crate::tui::panes::git_log::list::row_labels(at_head, spare, &refs);
                let painted: usize = labels
                    .runs()
                    .iter()
                    .map(|(text, _)| crate::tui::widgets::text_layout::display_width(text))
                    .sum();
                assert_eq!(painted, labels.width(), "head={at_head} spare={spare}");
                assert!(
                    labels.width() <= spare,
                    "head={at_head} spare={spare} width={}",
                    labels.width()
                );
            }
        }
    }

    #[test]
    fn layout_refs_counts_columns_of_wide_names() {
        use crate::git::{GitRef, RefKind};
        let refs: Vec<GitRef> = ["抵抵抵", "抵抵"]
            .iter()
            .map(|name| GitRef {
                name: (*name).to_string(),
                kind: RefKind::Branch,
            })
            .collect();
        // 6 + 1 + 4 columns do not fit 10: the second name is dropped for an ellipsis (6 + 4).
        let (shown, ellipsis) = crate::tui::panes::git_log::list::layout_refs(10, &refs);
        assert_eq!(shown.len(), 1);
        assert!(ellipsis.is_some());
        let (shown, ellipsis) = crate::tui::panes::git_log::list::layout_refs(11, &refs);
        assert_eq!(shown.len(), 2);
        assert!(ellipsis.is_none());
    }

    /// The hit boxes of the refs line up with the runs the row paints: the separator between
    /// two names, and the ellipsis for the refs that did not fit, cover no span.
    #[test]
    fn ref_spans_cover_the_ref_names_and_nothing_between_them() {
        use crate::git::RefKind;
        let refs = [
            git_ref(RefKind::Branch, "main"),
            git_ref(RefKind::Tag, "v1.0"),
        ];
        let labels = crate::tui::panes::git_log::list::row_labels(false, 9, &refs);
        assert_eq!(
            crate::tui::panes::git_log::list::Labels::ref_spans(&labels, 10),
            vec![
                crate::tui::panes::git_log::list::RefSpan {
                    start: 10,
                    end: 14,
                    name: "main".to_string()
                },
                crate::tui::panes::git_log::list::RefSpan {
                    start: 15,
                    end: 19,
                    name: "v1.0".to_string()
                },
            ],
            "the separator between the names covers no span"
        );
        let labels = crate::tui::panes::git_log::list::row_labels(false, 8, &refs);
        let spans = crate::tui::panes::git_log::list::Labels::ref_spans(&labels, 0);
        assert_eq!(spans.len(), 1, "the ellipsis is not a name to copy");
        assert_eq!(spans[0].name, "main");
    }

    #[test]
    fn the_list_takes_forty_percent_and_a_short_window_shows_only_the_list() {
        assert_eq!(crate::tui::panes::git_log::layout::split_rows(20), (8, 12));
        assert_eq!(crate::tui::panes::git_log::layout::split_rows(10), (4, 6));
        assert_eq!(crate::tui::panes::git_log::layout::split_rows(8), (3, 5));
        // Too short for a three-row list: the detail area goes.
        assert_eq!(crate::tui::panes::git_log::layout::split_rows(7), (7, 0));
        assert_eq!(crate::tui::panes::git_log::layout::split_rows(3), (3, 0));
        assert_eq!(crate::tui::panes::git_log::layout::split_rows(0), (0, 0));
    }

    /// The list can only hold the commits there are: a pane tall enough for more gives the
    /// rows to the header and the description instead of painting empty list rows.
    #[test]
    fn the_list_stops_growing_at_the_commits_it_can_hold() {
        let (list, detail) = crate::tui::panes::git_log::layout::split_rows(200);
        assert_eq!(list, LOG_LIST_LIMIT);
        assert_eq!(detail, 200 - LOG_LIST_LIMIT);
    }

    /// The list holds the newest commits, and a filter reaches past its end: the whole
    /// history comes in through the index, and the matches are cut back to what fits.
    #[test]
    fn a_filter_looks_past_the_end_of_the_list() {
        use crate::tui::state::CommitLoad;
        let old = Arc::new(crate::git::LogHistory {
            entries: (0..3)
                .map(|i| entry_with_summary(&format!("feat: {i}")))
                .collect(),
            truncated: false,
            refs: std::collections::HashMap::new(),
            head: None,
        });
        let mut win = window_of(&["docs: one", "feat: two"]);
        win.index = Some(CommitLoad::Ready(Arc::clone(&old)));

        win.query.set_text("feat");
        crate::tui::panes::git_log::list::apply_filter(&mut win, Follow::Commit);
        // Every match in the whole history, from the index the filter ranked.
        assert_eq!(win.filtered, Some(vec![0, 1, 2]));
        assert!(Arc::ptr_eq(win.shown().expect("index"), &old));
    }

    /// Until the history arrives there is nothing to rank: the list says it is searching
    /// rather than showing the newest commits as if they were every match.
    #[test]
    fn a_filter_waiting_on_the_history_shows_nothing_yet() {
        use crate::tui::state::CommitLoad;
        let mut win = window_of(&["docs: one"]);
        win.index = Some(CommitLoad::Loading);
        win.query.set_text("feat");
        crate::tui::panes::git_log::list::apply_filter(&mut win, Follow::Commit);
        assert_eq!(win.filtered, Some(Vec::new()));
        assert!(crate::tui::panes::git_log::list::index_pending(&win));
        assert_eq!(crate::tui::panes::git_log::list::visible_len(&win), 0);
    }

    /// Clearing the query puts the newest commits back, without waiting for a reload.
    #[test]
    fn clearing_the_query_brings_the_list_back() {
        use crate::tui::state::CommitLoad;
        let old = Arc::new(crate::git::LogHistory {
            entries: vec![entry_with_summary("feat: old")],
            truncated: false,
            refs: std::collections::HashMap::new(),
            head: None,
        });
        let mut win = window_of(&["docs: one", "feat: two"]);
        win.index = Some(CommitLoad::Ready(old));

        win.query.set_text("feat");
        crate::tui::panes::git_log::list::apply_filter(&mut win, Follow::Commit);
        assert_eq!(
            crate::tui::panes::git_log::list::visible_len(&win),
            1,
            "only the old commit matches"
        );

        win.query.clear();
        crate::tui::panes::git_log::list::apply_filter(&mut win, Follow::Commit);
        assert!(win.filtered.is_none());
        assert_eq!(
            crate::tui::panes::git_log::list::visible_len(&win),
            2,
            "the list is back"
        );
        assert!(
            win.shown()
                .is_some_and(|entries| entries.entries.len() == 2
                    && entries.entries[0].summary == "docs: one"),
            "the list, not the whole history"
        );
    }

    /// A reload is the newest commits again, and it drops the index the old history built:
    /// a filter must never search a history that has moved since.
    #[test]
    fn a_reload_drops_the_index_it_replaces() {
        use crate::tui::state::CommitLoad;
        let mut win = window_of(&["docs: one"]);
        win.index = Some(CommitLoad::Ready(Arc::new(crate::git::LogHistory {
            entries: vec![entry_with_summary("feat: old")],
            truncated: false,
            refs: std::collections::HashMap::new(),
            head: None,
        })));
        win.query.set_text("feat");
        crate::tui::panes::git_log::list::apply_filter(&mut win, Follow::Commit);

        let reloaded = Arc::new(crate::git::LogHistory {
            entries: vec![entry_with_summary("feat: new")],
            truncated: false,
            refs: std::collections::HashMap::new(),
            head: None,
        });
        let mut state = crate::tui::state::AppState::blank_for_test();
        state.git_logs.insert(0, win);
        crate::tui::panes::git_log::list::log_loaded(&mut state, 0, &Ok(reloaded));
        let win = &state.git_logs[&0];
        assert!(win.index.is_none(), "the index of the old history is gone");
        assert!(
            crate::tui::panes::git_log::list::index_pending(win),
            "the filter waits for a fresh walk"
        );
        assert_eq!(win.list.as_ref().map(|l| l.entries.len()), Some(1));
        assert_eq!(win.shown().map(|l| l.entries.len()), Some(1));
    }

    /// A walk that began before a reload lands after it: its history is the one the window
    /// stopped showing, and taking it would leave the filter ranking commits that moved.
    #[test]
    fn a_walk_started_before_a_reload_does_not_become_the_index() {
        use crate::tui::state::CommitLoad;
        let mut win = window_of(&["docs: one"]);
        win.query.set_text("feat");
        // Walking, under the count the signal will carry.
        win.index = Some(CommitLoad::Loading);
        let walk = win.index_walk;

        let mut state = crate::tui::state::AppState::blank_for_test();
        state.git_logs.insert(0, win);
        crate::tui::panes::git_log::list::log_loaded(
            &mut state,
            0,
            &Ok(Arc::new(crate::git::LogHistory {
                entries: vec![entry_with_summary("feat: new")],
                truncated: false,
                refs: std::collections::HashMap::new(),
                head: None,
            })),
        );
        // The reload dropped the index, and the next frame started another walk.
        let stale = Arc::new(crate::git::LogHistory {
            entries: vec![entry_with_summary("feat: old")],
            truncated: false,
            refs: std::collections::HashMap::new(),
            head: None,
        });
        state.git_logs.get_mut(&0).expect("the window").index = Some(CommitLoad::Loading);
        crate::tui::panes::git_log::list::index_loaded(&mut state, 0, walk, &Ok(stale));

        let win = &state.git_logs[&0];
        assert!(
            matches!(win.index, Some(CommitLoad::Loading)),
            "the walk that aged is dropped, and the fresh one is still waited on"
        );
        let summaries: Vec<&str> = win
            .shown()
            .expect("the reloaded list")
            .entries
            .iter()
            .map(|entry| entry.summary.as_str())
            .collect();
        assert_eq!(
            summaries,
            ["feat: new"],
            "nothing of the history that aged is on screen"
        );
    }

    /// The walk the window is waiting on becomes the index, and a filter ranks it.
    #[test]
    fn the_walk_the_window_waits_on_becomes_the_index() {
        use crate::tui::state::CommitLoad;
        let mut win = window_of(&["docs: one"]);
        win.query.set_text("feat");
        win.index = Some(CommitLoad::Loading);
        let walk = win.index_walk;
        let mut state = crate::tui::state::AppState::blank_for_test();
        state.git_logs.insert(0, win);

        crate::tui::panes::git_log::list::index_loaded(
            &mut state,
            0,
            walk,
            &Ok(Arc::new(crate::git::LogHistory {
                entries: vec![entry_with_summary("feat: old")],
                truncated: false,
                refs: std::collections::HashMap::new(),
                head: None,
            })),
        );
        let win = &state.git_logs[&0];
        assert!(matches!(win.index, Some(CommitLoad::Ready(_))));
        assert_eq!(
            crate::tui::panes::git_log::list::visible_len(win),
            1,
            "the match from the whole history"
        );
    }

    /// Dropping the index counts a new walk, so a walk started before it cannot land as the
    /// one the window waits on.
    #[test]
    fn dropping_the_index_retires_the_walk_in_flight() {
        use crate::tui::state::CommitLoad;
        use crate::tui::state::GitLogWindowState;
        let mut win = GitLogWindowState::default();
        win.drop_index();
        let retired = win.index_walk;
        win.index = Some(CommitLoad::Loading);
        win.drop_index();
        assert_ne!(win.index_walk, retired);
    }

    #[test]
    fn log_row_parts_separates_date_with_three_spaces() {
        let entry = entry_with_summary("feat: x");
        let (left, summary) = crate::tui::panes::git_log::list::log_row_parts(&entry, 60);
        assert_eq!(left, "1970-01-01 00:00   ");
        assert_eq!(summary, "feat: x");
    }

    /// A CJK summary is two columns a char: the row stays a column short of the pane's edge.
    #[test]
    fn log_row_parts_counts_columns_of_wide_summaries() {
        let entry = entry_with_summary("抵抵抵抵抵抵抵抵抵抵抵抵抵抵抵抵抵抵抵抵");
        for pane_width in 20..60 {
            let (left, summary) =
                crate::tui::panes::git_log::list::log_row_parts(&entry, pane_width);
            assert!(
                crate::tui::widgets::text_layout::display_width(&left)
                    + crate::tui::widgets::text_layout::display_width(&summary)
                    < pane_width,
                "{pane_width}: {summary:?}"
            );
        }
    }

    #[test]
    fn run_log_match_ranks_every_match() {
        let entries = vec![
            entry_with_summary("docs: update readme"),
            entry_with_summary("feat: readme reader"),
        ];
        let results = crate::tui::panes::git_log::list::run_log_match("readme", &entries);
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn an_unfiltered_window_paints_its_own_entries_from_the_scroll() {
        let win = window_of(&["a", "b", "c", "d"]);
        assert_eq!(
            crate::tui::panes::git_log::list::painted_entries(&win, 0, 2),
            [0, 1]
        );
        assert_eq!(
            crate::tui::panes::git_log::list::painted_entries(&win, 2, 2),
            [2, 3]
        );
        // Past the end: no rows, never an index the log does not hold.
        assert_eq!(
            crate::tui::panes::git_log::list::painted_entries(&win, 3, 5),
            [3]
        );
        assert_eq!(
            crate::tui::panes::git_log::list::painted_entries(&win, 9, 5),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn a_filtered_window_paints_its_matches_not_the_log() {
        let mut win = window_of(&["docs: one", "feat: two", "docs: three"]);
        win.query.set_text("docs");
        crate::tui::panes::git_log::list::apply_filter(&mut win, Follow::Commit);
        // Only the two "docs" entries, in relevance order, at their own indices.
        assert_eq!(win.filtered, Some(vec![0, 2]));
        assert_eq!(
            crate::tui::panes::git_log::list::painted_entries(&win, 0, 5),
            [0, 2]
        );
        assert_eq!(
            crate::tui::panes::git_log::list::painted_entries(&win, 1, 5),
            [2]
        );
    }

    #[test]
    fn a_painted_row_highlights_the_chars_the_query_matched() {
        let mut win = window_of(&["docs: update readme"]);
        win.query.set_text("readme");
        crate::tui::panes::git_log::list::apply_filter(&mut win, Follow::Commit);
        let painted_rows = crate::tui::panes::git_log::list::painted_entries(&win, 0, 1);
        use crate::util::fuzzy::{Kind, Query};
        let mut query = Query::new(Kind::Plain);
        let matched =
            crate::tui::panes::git_log::list::visible_matches(&mut query, &win, &painted_rows);
        let highlighted: String = matched[0]
            .iter()
            .map(|index| "docs: update readme".chars().nth(*index as usize).unwrap())
            .collect();
        assert_eq!(highlighted, "readme");
    }
    /// A row number names another commit in another list, and a filter exists to reach one
    /// commit: clearing the query keeps the selection on the commit it was on, when that commit
    /// is in the newest ones, and otherwise starts the list again.
    #[test]
    fn clearing_the_query_keeps_the_commit_not_the_row() {
        use crate::tui::state::CommitLoad;
        let mut win = two_named_commits();
        // A history longer than the list: the commit the query matches is older than the list.
        let mut entries = win.list.as_ref().expect("the list").entries.clone();
        entries.push(crate::git::LogEntry {
            id: [9u8; 20],
            summary: "feat: old".to_string(),
            date: crate::util::time::format_log_time(0, 0),
        });
        win.index = Some(CommitLoad::Ready(std::sync::Arc::new(
            crate::git::LogHistory {
                entries,
                truncated: false,
                refs: std::collections::HashMap::new(),
                head: None,
            },
        )));
        win.query.set_text("old");
        apply_filter(&mut win, Follow::Top);
        assert_eq!(win.selected, 0);
        assert_eq!(
            selected_commit(&win),
            Some([9u8; 20]),
            "the match the filter found"
        );

        win.query.clear();
        apply_filter(&mut win, Follow::Commit);
        assert_eq!(
            win.selected, 0,
            "a commit the list does not hold starts it again"
        );
    }

    /// The other half of it: a match the list does hold keeps its commit, so clearing the query
    /// leaves the reader on the commit they picked rather than on row 0.
    #[test]
    fn clearing_the_query_keeps_the_commit_of_a_row_the_list_holds() {
        let mut win = two_named_commits();
        win.query.set_text("feat");
        apply_filter(&mut win, Follow::Commit);
        assert_eq!(win.filtered, Some(vec![1]));
        assert_eq!(win.selected, 0, "the one match is the first row");

        win.query.clear();
        apply_filter(&mut win, Follow::Commit);
        assert_eq!(win.selected, 1, "the commit, not the row it was on");
    }

    /// Typing ranks the whole history again on every character, and a short query matches a
    /// great many commits: the row the selection was on says nothing about where the best
    /// match now is, so the selection goes to the top instead of following its commit.
    #[test]
    fn typing_the_query_selects_the_best_match() {
        let mut win = two_feats();
        win.query.set_text("feat");
        apply_filter(&mut win, Follow::Top);
        // The reader moves down to the second match, on a commit of its own.
        win.selected = 1;
        assert_eq!(selected_commit(&win), Some([2u8; 20]));

        // A keystroke ranks again and goes back to the top, while the two paths that keep
        // the reader in place follow the commit they had.
        apply_filter(&mut win, Follow::Top);
        assert_eq!(win.selected, 0, "the best match, not the row it was on");
        win.selected = 1;
        apply_filter(&mut win, Follow::Commit);
        assert_eq!(win.selected, 1, "the commit it was on");
    }

    /// A reload brings a new history in and drops the index the filter ranks, so the list
    /// says it is searching and the selection has nowhere to stand until the walk lands: it
    /// starts at the top, and the commit found before is not carried across the wait.
    #[test]
    fn a_reload_while_filtering_starts_the_list_again() {
        let mut win = two_feats();
        win.query.set_text("feat");
        apply_filter(&mut win, Follow::Top);
        win.selected = 1;
        assert_eq!(selected_commit(&win), Some([2u8; 20]));

        let mut state = crate::tui::state::AppState::blank_for_test();
        let reloaded = win.list.clone().expect("the list");
        state.git_logs.insert(0, win);
        crate::tui::panes::git_log::list::log_loaded(&mut state, 0, &Ok(reloaded));

        let win = state.git_logs.get(&0).expect("the window");
        assert!(crate::tui::panes::git_log::list::index_pending(win));
        assert_eq!(win.selected, 0);
        assert_eq!(
            crate::tui::panes::git_log::list::visible_len(win),
            0,
            "the list shows no matches rather than the newest commits"
        );
    }

    #[test]
    fn a_prune_keeps_the_diff_of_every_open_window_and_drops_unselected_headers() {
        use crate::tui::pane_manager::Window;
        let mut state = crate::tui::state::AppState::blank_for_test();
        for byte in 0..40u8 {
            state
                .pane_manager
                .window_stack
                .push(Window::CommitDiff([byte; 20]));
            state.commit_diffs.begin([byte; 20]);
        }
        state.commit_headers.begin([200u8; 20]);
        prune_commit_caches(&mut state);
        for byte in 0..40u8 {
            assert!(state.commit_diffs.get([byte; 20]).is_some(), "{byte}");
        }
        assert!(state.commit_headers.get([200u8; 20]).is_none());
    }

    /// Two commits one query matches, so a ranking has a second row to put on top.
    fn two_feats() -> crate::tui::state::GitLogWindowState {
        use crate::tui::state::CommitLoad;
        let history = std::sync::Arc::new(crate::git::LogHistory {
            entries: [("feat: a", [1u8; 20]), ("feat: b", [2u8; 20])]
                .into_iter()
                .map(|(summary, id)| crate::git::LogEntry {
                    id,
                    summary: summary.to_string(),
                    date: crate::util::time::format_log_time(0, 0),
                })
                .collect(),
            truncated: false,
            refs: std::collections::HashMap::new(),
            head: None,
        });
        crate::tui::state::GitLogWindowState {
            list: Some(std::sync::Arc::clone(&history)),
            index: Some(CommitLoad::Ready(history)),
            ..crate::tui::state::GitLogWindowState::default()
        }
    }
}
