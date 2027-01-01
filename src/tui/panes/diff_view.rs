//! The view of one diff, apart from the window that shows it: the list of rows the files
//! and their folds make, and the painting of that list, wrapped to the pane. It knows
//! nothing of the app's state, so any diff can be shown through it.
//!
//! Side by side, a row of a hunk holds an old line and a new one. In a run of removed lines
//! and the run of added lines right after it, a line is across from its partner, the line it
//! was rewritten to. The lines between two such rows are put beside each other in order, first
//! with first, whatever they say; the longer side leaves blanks across from its end. The
//! `---` and `+++` lines name the file of each half, and an `@@` line is on both, which keeps
//! the divider unbroken. File headers and the message line of a binary file keep the whole
//! width; an added or deleted file leaves the other half blank. The caller says which mode
//! applies: this view knows neither the window nor the terminal.
//!
//! In both modes the words that differ between a line and its partner are marked, and a
//! search match covers the mark where both apply.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

const LINE_INDENT: usize = 1;
const HEADER_INDENT: usize = 2;
const DIVIDER: &str = "│";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DiffRow {
    Header(usize),
    Line(usize),
    /// Two halves, each a diff line or blank; a context or `@@` line is on both.
    Pair {
        old: Option<usize>,
        new: Option<usize>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiffMode {
    Unified,
    SideBySide,
}

/// Files a reader seldom wants line by line: generated lockfiles, the knowledge base, and
/// files that are only going away. `going_away` is the status the diff lists those under:
/// `Added` in a reversed one, and none in a comparison of two branches, where a file missing
/// on one side was not removed. A binary file is a few label lines around its `Binary files
/// differ` line; folding would hide that line and save nothing, so it stays open.
fn folded_by_default(
    file: &crate::git::diff::DiffFile,
    going_away: Option<crate::git::diff::FileStatus>,
) -> bool {
    !file.binary
        && (going_away == Some(file.status)
            || file.path.rsplit('/').next() == Some("Cargo.lock")
            || file.path.starts_with("docs/knowledge/"))
}

pub(crate) fn diff_rows(
    lines: &[crate::git::diff::DiffLine],
    files: &[crate::git::diff::DiffFile],
    collapsed: &std::collections::HashSet<usize>,
    mode: DiffMode,
) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    let mut next = 0;
    for (index, file) in files.iter().enumerate() {
        rows.extend((next..file.lines.start).map(DiffRow::Line));
        rows.push(DiffRow::Header(index));
        if !collapsed.contains(&index) {
            let body = file.lines.start + 1..file.lines.end;
            match mode {
                DiffMode::SideBySide => rows.extend(paired_rows(lines, body)),
                DiffMode::Unified => rows.extend(body.map(DiffRow::Line)),
            }
        }
        next = file.lines.end;
    }
    rows.extend((next..lines.len()).map(DiffRow::Line));
    rows
}

fn by_position(
    mut olds: std::ops::Range<usize>,
    mut news: std::ops::Range<usize>,
) -> impl Iterator<Item = DiffRow> {
    (0..olds.len().max(news.len())).map(move |_| DiffRow::Pair {
        old: olds.next(),
        new: news.next(),
    })
}

fn paired_rows(lines: &[crate::git::diff::DiffLine], body: std::ops::Range<usize>) -> Vec<DiffRow> {
    use crate::git::diff::DiffKind;
    let run_end = |start: usize, kind: DiffKind| {
        (start..body.end)
            .find(|line| lines[*line].kind != kind)
            .unwrap_or(body.end)
    };
    let mut rows = Vec::new();
    let mut in_hunk = false;
    let mut at = body.start;
    while at < body.end {
        match lines[at].kind {
            DiffKind::Del | DiffKind::Add if in_hunk => {
                let added = run_end(at, DiffKind::Del);
                let end = run_end(added, DiffKind::Add);
                let partners =
                    (at..added).filter_map(|old| lines[old].partner.map(|new| (old, new)));
                let (mut next_old, mut next_new) = (at, added);
                for (old, new) in partners {
                    rows.extend(by_position(next_old..old, next_new..new));
                    rows.push(DiffRow::Pair {
                        old: Some(old),
                        new: Some(new),
                    });
                    (next_old, next_new) = (old + 1, new + 1);
                }
                rows.extend(by_position(next_old..added, next_new..end));
                at = end;
                continue;
            }
            DiffKind::File if run_end(at, DiffKind::File) == at + 2 => {
                rows.push(DiffRow::Pair {
                    old: Some(at),
                    new: Some(at + 1),
                });
                at += 2;
                continue;
            }
            kind if in_hunk || kind == DiffKind::Hunk => {
                in_hunk = true;
                rows.push(DiffRow::Pair {
                    old: Some(at),
                    new: Some(at),
                });
            }
            _ => rows.push(DiffRow::Line(at)),
        }
        at += 1;
    }
    rows
}

pub(crate) fn default_collapsed(
    files: &[crate::git::diff::DiffFile],
    going_away: Option<crate::git::diff::FileStatus>,
) -> std::collections::HashSet<usize> {
    files
        .iter()
        .enumerate()
        .filter(|(_, file)| folded_by_default(file, going_away))
        .map(|(index, _)| index)
        .collect()
}

/// The file whose header is at or above row `at`, the one the fold keys act on.
pub(crate) fn file_at(rows: &[DiffRow], at: usize) -> Option<usize> {
    rows.iter()
        .take(at.saturating_add(1))
        .rev()
        .find_map(|row| match row {
            DiffRow::Header(file) => Some(*file),
            DiffRow::Line(_) | DiffRow::Pair { .. } => None,
        })
}

/// How far the window scrolls: as far as any content would, and at least until the last
/// file header is on top, even in a diff that fits the pane, since the file whose header is
/// on top is the one the fold keys act on.
pub(crate) fn diff_extent(rows: &[DiffRow], page: usize) -> usize {
    let extent = crate::tui::pane_manager::scroll_extent(rows.len(), page);
    rows.iter()
        .rposition(|row| matches!(row, DiffRow::Header(_)))
        .map_or(extent, |last| extent.max(last + page))
}

/// The diff line row `at` shows, the old one of two.
pub(crate) fn line_at(
    rows: &[DiffRow],
    files: &[crate::git::diff::DiffFile],
    at: usize,
) -> Option<usize> {
    rows.get(at).and_then(|row| match *row {
        DiffRow::Line(line) => Some(line),
        DiffRow::Header(file) => Some(files[file].lines.start),
        DiffRow::Pair { old, new } => old.or(new),
    })
}

/// The row that shows diff line `line`, on either side: `None` in a folded file.
pub(crate) fn row_of_line(
    rows: &[DiffRow],
    files: &[crate::git::diff::DiffFile],
    line: usize,
) -> Option<usize> {
    rows.iter().position(|row| match *row {
        DiffRow::Line(shown) => shown == line,
        DiffRow::Header(file) => files[file].lines.start == line,
        DiffRow::Pair { old, new } => old == Some(line) || new == Some(line),
    })
}

/// `matches` as `(place, line, start)`, in the order the rows show them, for a search that
/// starts from the view: an added line comes after every removed one of its block, so line
/// order does not tell which is above the view. A row's place is twice its index. A match in
/// a folded file goes just after its header, so `N` from that header does not open the file.
pub(crate) fn matches_by_row(
    rows: &[DiffRow],
    files: &[crate::git::diff::DiffFile],
    line_count: usize,
    matches: &[(usize, usize, usize)],
) -> Vec<(usize, usize, usize)> {
    let mut places = vec![0; line_count];
    for (index, row) in rows.iter().enumerate() {
        let place = 2 * index;
        match *row {
            // The rows of an open file come next and overwrite this.
            DiffRow::Header(file) => places[files[file].lines.clone()].fill(place + 1),
            DiffRow::Line(line) => places[line] = place,
            DiffRow::Pair { old, new } => {
                for line in old.into_iter().chain(new) {
                    places[line] = place;
                }
            }
        }
    }
    let mut placed: Vec<_> = matches
        .iter()
        .map(|&(line, start, _)| (places[line], line, start))
        .collect();
    placed.sort_unstable();
    placed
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

/// Share of the line's green or red in the background of its changed words.
const CHANGED_STRENGTH: f32 = 0.3;

/// The text over the tint is the theme's own: green or red on a tint of itself is too close
/// to read in most themes. A theme of terminal colors has nothing to mix a tint from.
fn changed_style(
    kind: crate::git::diff::DiffKind,
    theme: &crate::tui::theme::HelixTheme,
) -> TuiStyle {
    let color = kind_color(kind, theme);
    match crate::tui::theme::mix(theme.ui.background, color, CHANGED_STRENGTH) {
        Some(bg) => crate::tui::widgets::contrast::ensure_readable_fg(theme.ui.text, bg).on(bg),
        None => color.on(theme.ui.background) + new_style!(bold underline),
    }
}

/// `found` over `changed`, in order and apart, as `styled_runs` takes its spans.
fn overlay(
    changed: &[std::ops::Range<usize>],
    style: TuiStyle,
    found: Vec<(usize, usize, TuiStyle)>,
) -> Vec<(usize, usize, TuiStyle)> {
    let mut spans = Vec::new();
    for range in changed {
        let mut at = range.start;
        for &(start, end, _) in &found {
            if end <= at || start >= range.end {
                continue;
            }
            if at < start {
                spans.push((at, start, style));
            }
            at = end;
        }
        if at < range.end {
            spans.push((at, range.end, style));
        }
    }
    spans.extend(found);
    spans.sort_unstable_by_key(|&(start, ..)| start);
    spans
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

/// A line or header longer than the pane wraps, and its continuation rows are indented.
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
    let mut painted = 0;
    let mut cut = false;
    let mut row = 0;
    let mut index = scroll;
    while row < height {
        let Some(shown) = view.rows.get(index) else {
            break;
        };
        let current = current_file.map(DiffRow::Header) == Some(*shown);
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
            DiffRow::Pair { old, new } => pair_rows(view, old, new, pane_width, theme),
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
                let (bg, fg) = crate::tui::search_bar::match_colors(theme, current);
                (found.start(), found.end(), fg.on(bg))
            })
            .collect(),
        None => Vec::new(),
    };
    let spans = overlay(&line.changed, changed_style(line.kind, theme), found);
    let indent = indent_for(pane_width, LINE_INDENT);
    wrap_indented(&line.text, pane_width, LINE_INDENT)
        .into_iter()
        .enumerate()
        .map(|(part, (piece_start, piece))| {
            let indent = if part > 0 { indent } else { 0 };
            styled_runs(piece, piece_start, indent, &spans, style)
        })
        .collect()
}

/// The screen rows of an old line beside a new one, each wrapped to its own half: as many as
/// the taller of the two takes.
fn pair_rows(
    view: &DiffView<'_>,
    old: Option<usize>,
    new: Option<usize>,
    pane_width: usize,
    theme: &crate::tui::theme::HelixTheme,
) -> Vec<Vec<(String, TuiStyle)>> {
    let halves = pane_width.saturating_sub(1);
    let old_width = halves / 2;
    let side = |line: Option<usize>, width: usize| {
        line.map_or_else(Vec::new, |line| line_rows(view, line, width, theme))
    };
    let old = side(old, old_width);
    let new = side(new, halves - old_width);
    let blank = theme.ui.text.on(theme.ui.background);
    let divider = theme.ui.dim.on(theme.ui.background);
    let height = old.len().max(new.len());
    let (mut old, mut new) = (old.into_iter(), new.into_iter());
    (0..height)
        .map(|_| {
            let mut runs = old.next().unwrap_or_default();
            let used: usize = runs
                .iter()
                .map(|(text, _)| crate::tui::widgets::text_layout::display_width(text))
                .sum();
            runs.push((" ".repeat(old_width.saturating_sub(used)), blank));
            runs.push((DIVIDER.to_string(), divider));
            runs.extend(new.next().unwrap_or_default());
            runs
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

/// The rows `runs` fill: wrapped as one string, so a long header takes more rows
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

pub(crate) fn total_counts(files: &[crate::git::diff::DiffFile]) -> (usize, usize) {
    files.iter().fold((0, 0), |(added, removed), file| {
        (added + file.added, removed + file.removed)
    })
}

/// `N files changed, X insertions(+), Y deletions(-)`, with git's wording: a part with
/// nothing to count is left out.
pub(crate) fn total_text(files: &[crate::git::diff::DiffFile]) -> String {
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let (added, removed) = total_counts(files);
    let mut text = format!("{} changed", plural(files.len(), "file", "files"));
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

/// Which files of a diff window are folded down to their header, by index into
/// `CommitDiff::files`, and the list of rows that leaves visible in the mode they are for.
///
/// The rows are rebuilt only when a fold or the mode changes, so a frame and a keypress read
/// them instead of walking every diff line again.
#[derive(Clone, Debug)]
pub struct DiffViewState {
    collapsed: std::collections::HashSet<usize>,
    mode: crate::tui::panes::diff_view::DiffMode,
    rows: Vec<crate::tui::panes::diff_view::DiffRow>,
    /// The rows the last frame had on screen, a cut one included: a match on that cut row
    /// is still one the reader sees, so `n` goes on from it.
    shown: usize,
    /// The row the last mode change or jump (a search match, a picked file) put on top, and
    /// the diff line it was for: a pair shows two lines, so the row alone cannot tell which
    /// one the next mode change must keep.
    anchor: Option<(usize, usize)>,
}

impl DiffViewState {
    pub fn new(
        diff: &crate::git::diff::CommitDiff,
        going_away: Option<crate::git::diff::FileStatus>,
        mode: crate::tui::panes::diff_view::DiffMode,
    ) -> Self {
        let collapsed = crate::tui::panes::diff_view::default_collapsed(&diff.files, going_away);
        let rows =
            crate::tui::panes::diff_view::diff_rows(&diff.lines, &diff.files, &collapsed, mode);
        Self {
            collapsed,
            mode,
            rows,
            shown: 0,
            anchor: None,
        }
    }

    pub fn is_folded(&self, file: usize) -> bool {
        self.collapsed.contains(&file)
    }

    pub fn collapsed(&self) -> &std::collections::HashSet<usize> {
        &self.collapsed
    }

    pub fn rows(&self) -> &[crate::tui::panes::diff_view::DiffRow] {
        &self.rows
    }

    pub fn shown(&self) -> usize {
        self.shown
    }

    pub fn set_shown(&mut self, shown: usize) {
        self.shown = shown;
    }

    pub fn set_anchor(&mut self, row: usize, line: usize) {
        self.anchor = Some((row, line));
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
            self.anchor = None;
            self.rebuild(diff);
        }
        changed
    }

    /// Lists the rows for `mode`, with the folds as they are, and answers where the diff line
    /// of row `top` went, as far up as a pane of `page` rows scrolls. `None` when they already
    /// were for that mode.
    pub fn set_mode(
        &mut self,
        diff: &crate::git::diff::CommitDiff,
        mode: crate::tui::panes::diff_view::DiffMode,
        top: usize,
        page: usize,
    ) -> Option<usize> {
        if self.mode == mode {
            return None;
        }
        let line = match self.anchor {
            Some((row, line)) if row == top => Some(line),
            _ => crate::tui::panes::diff_view::line_at(&self.rows, &diff.files, top),
        };
        self.mode = mode;
        self.rebuild(diff);
        let furthest =
            crate::tui::panes::diff_view::diff_extent(&self.rows, page).saturating_sub(page);
        let row = line
            .and_then(|line| {
                crate::tui::panes::diff_view::row_of_line(&self.rows, &diff.files, line)
            })
            .unwrap_or(top)
            .min(furthest);
        self.anchor = line.map(|line| (row, line));
        Some(row)
    }

    fn rebuild(&mut self, diff: &crate::git::diff::CommitDiff) {
        self.rows = crate::tui::panes::diff_view::diff_rows(
            &diff.lines,
            &diff.files,
            &self.collapsed,
            self.mode,
        );
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    #[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
    use r3bl_tui::*;

    use crate::tui::panes::diff_view::DiffMode;
    use crate::tui::panes::diff_view::DiffView;
    use crate::tui::panes::diff_view::diff_rows;
    use crate::tui::panes::diff_view::paint_diff;

    pub(crate) fn theme() -> crate::tui::theme::HelixTheme {
        crate::tui::theme::HelixTheme::from_name("adwaita-light").expect("bundled theme")
    }

    pub(crate) fn paint_lines(
        height: usize,
        width: usize,
        lines: &[crate::git::diff::DiffLine],
        scroll: usize,
        search: Option<&crate::tui::state::TextSearch>,
    ) -> (RenderOpIRVec, usize) {
        let rows = diff_rows(
            lines,
            &[],
            &std::collections::HashSet::new(),
            DiffMode::Unified,
        );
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
    pub(crate) fn commit_changes(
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
        let diff =
            crate::git::diff::load_diff(&repo, crate::git::diff::DiffTarget::commit(bytes), None)
                .unwrap();
        crate::git::diff::CommitChanges {
            lines: std::sync::Arc::unwrap_or_clone(diff.lines),
            files: diff.files,
        }
    }

    /// Diff lines with no file behind them, for what only reads lines.
    pub(crate) fn plain_changes(text: &str) -> crate::git::diff::CommitChanges {
        crate::git::diff::CommitChanges {
            lines: crate::git::diff::classify_diff(text),
            files: Vec::new(),
        }
    }

    pub(crate) fn three_files() -> crate::git::diff::CommitChanges {
        commit_changes(&[
            ("src/a.rs", Some("old\ncontext\n"), Some("new\ncontext\n")),
            ("vendor/Cargo.lock", Some("v1\n"), Some("v2\n")),
            ("w/b.rs", Some("left\n"), Some("right\n")),
        ])
    }

    pub(crate) fn lines_of(texts: &[&str]) -> Vec<crate::git::diff::DiffLine> {
        use crate::git::diff::DiffKind;
        texts
            .iter()
            .map(|text| crate::git::diff::DiffLine::new(DiffKind::Context, (*text).to_string()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::panes::diff_view::test_support::*;

    /// The text of the rows `wrap_indented` answers for a diff line, their offsets dropped.
    fn texts(text: &str, width: usize) -> Vec<&str> {
        wrap_indented(text, width, LINE_INDENT)
            .into_iter()
            .map(|(_, row)| row)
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
        let rows = diff_rows(
            &changes.lines,
            &changes.files,
            &collapsed,
            DiffMode::Unified,
        );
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

    #[test]
    fn lockfiles_the_knowledge_base_and_deleted_files_start_folded() {
        use crate::git::diff::DiffFile;
        use crate::git::diff::FileStatus;
        let deleting = Some(FileStatus::Deleted);
        let reversing = Some(FileStatus::Added);
        let file = |path: &str, status, binary| DiffFile {
            path: path.to_string(),
            status,
            lines: 0..1,
            added: 0,
            removed: 0,
            binary,
        };
        assert!(folded_by_default(
            &file("Cargo.lock", FileStatus::Modified, false),
            deleting
        ));
        assert!(folded_by_default(
            &file("xtask/Cargo.lock", FileStatus::Modified, false),
            deleting
        ));
        assert!(folded_by_default(
            &file("docs/knowledge/tui/a.md", FileStatus::Added, false),
            deleting
        ));
        assert!(!folded_by_default(
            &file("logo.png", FileStatus::Modified, true),
            deleting
        ));
        assert!(!folded_by_default(
            &file("assets/old.png", FileStatus::Deleted, true),
            deleting
        ));
        assert!(folded_by_default(
            &file("src/gone.rs", FileStatus::Deleted, false),
            deleting
        ));
        assert!(!folded_by_default(
            &file("src/main.rs", FileStatus::Modified, false),
            deleting
        ));
        assert!(!folded_by_default(
            &file("MyCargo.lock", FileStatus::Modified, false),
            deleting
        ));
        assert!(!folded_by_default(
            &file("docs/knowledgeable.md", FileStatus::Added, false),
            deleting
        ));
        let deleted = file("src/gone.rs", FileStatus::Deleted, false);
        let added = file("src/new.rs", FileStatus::Added, false);
        assert!(!folded_by_default(&deleted, reversing));
        assert!(folded_by_default(&added, reversing));
        assert!(!folded_by_default(&added, deleting));
        let lockfile = file("Cargo.lock", FileStatus::Deleted, false);
        assert!(folded_by_default(&lockfile, reversing));
        assert!(!folded_by_default(&deleted, None));
        assert!(!folded_by_default(&added, None));
        assert!(folded_by_default(&lockfile, None));
    }

    #[test]
    fn a_folded_file_shows_only_its_header() {
        let changes = three_files();
        let collapsed = std::collections::HashSet::from([1]);
        let rows = diff_rows(
            &changes.lines,
            &changes.files,
            &collapsed,
            DiffMode::Unified,
        );
        let mut expected = vec![DiffRow::Header(0)];
        expected.extend((1..7).map(DiffRow::Line));
        expected.push(DiffRow::Header(1));
        expected.push(DiffRow::Header(2));
        expected.extend((14..19).map(DiffRow::Line));
        assert_eq!(rows, expected);
        assert_eq!(
            diff_rows(
                &changes.lines,
                &changes.files,
                &Default::default(),
                DiffMode::Unified
            )
            .len(),
            19,
            "open, every line but the `diff --git` ones is a row under its header"
        );
    }

    /// The rows of one file changed from `before` to `after`, those under its `@@` line only:
    /// they start on diff line 4.
    fn paired(before: &str, after: &str) -> Vec<(Option<usize>, Option<usize>)> {
        let changes = commit_changes(&[("a", Some(before), Some(after))]);
        let rows = diff_rows(
            &changes.lines,
            &changes.files,
            &Default::default(),
            DiffMode::SideBySide,
        );
        let head = [
            DiffRow::Header(0),
            DiffRow::Pair {
                old: Some(1),
                new: Some(2),
            },
            DiffRow::Pair {
                old: Some(3),
                new: Some(3),
            },
        ];
        assert_eq!(rows[..3], head, "each half names its file and the hunk");
        rows[3..]
            .iter()
            .map(|row| match row {
                DiffRow::Pair { old, new } => (*old, *new),
                other => panic!("{other:?} is not paired"),
            })
            .collect()
    }

    #[test]
    fn a_removed_run_is_paired_with_the_added_run_after_it() {
        assert_eq!(
            paired("a\nb\nctx\n", "x\ny\nctx\n"),
            [(Some(4), Some(6)), (Some(5), Some(7)), (Some(8), Some(8))],
            "runs of one length, then a context line on both sides"
        );
        assert_eq!(
            paired("a\nb\n", "x\n"),
            [(Some(4), Some(6)), (Some(5), None)]
        );
        assert_eq!(
            paired("a\n", "x\ny\n"),
            [(Some(4), Some(5)), (None, Some(6))]
        );
        assert_eq!(
            paired("a\nctx\n", "ctx\n"),
            [(Some(4), None), (Some(5), Some(5))]
        );
        assert_eq!(
            paired("ctx\n", "x\nctx\n"),
            [(None, Some(4)), (Some(5), Some(5))]
        );
    }

    #[test]
    fn partners_share_a_row_and_the_lines_between_them_are_put_side_by_side() {
        assert_eq!(
            paired(
                "let a = foo(x);\nlet b = bar(y);\n",
                "let a = foo(zed);\n// new\nlet b = bar(w, y);\n"
            ),
            [(Some(4), Some(6)), (None, Some(7)), (Some(5), Some(8))]
        );
        assert_eq!(
            paired(
                "one\nlet a = foo(x);\ntwo\nthree\n",
                "1\n2\nlet a = foo(y);\n3\n"
            ),
            [
                (Some(4), Some(8)),
                (None, Some(9)),
                (Some(5), Some(10)),
                (Some(6), Some(11)),
                (Some(7), None),
            ],
            "leftovers before and after a pair"
        );
    }

    #[test]
    fn a_file_on_one_side_only_leaves_the_other_half_blank() {
        let changes = commit_changes(&[
            ("gone", Some("x\n"), None),
            ("new", None, Some("x\n")),
            ("picture", Some("\0a"), Some("\0b")),
        ]);
        assert!(changes.files[2].binary);
        let rows = diff_rows(
            &changes.lines,
            &changes.files,
            &Default::default(),
            DiffMode::SideBySide,
        );
        let pair = |old, new| DiffRow::Pair { old, new };
        assert_eq!(
            rows,
            [
                DiffRow::Header(0),
                pair(Some(1), Some(2)),
                pair(Some(3), Some(3)),
                pair(Some(4), None),
                DiffRow::Header(1),
                pair(Some(6), Some(7)),
                pair(Some(8), Some(8)),
                pair(None, Some(9)),
                DiffRow::Header(2),
                pair(Some(11), Some(12)),
                DiffRow::Line(13),
            ]
        );
    }

    fn side_by_side(
        changes: &crate::git::diff::CommitChanges,
        width: u16,
        scroll: usize,
        search: Option<&crate::tui::state::TextSearch>,
    ) -> (crate::tui::widgets::test_support::Screen, PaintedDiff) {
        let collapsed = std::collections::HashSet::new();
        let rows = diff_rows(
            &changes.lines,
            &changes.files,
            &collapsed,
            DiffMode::SideBySide,
        );
        let mut ops = RenderOpIRVec::new();
        let painted = paint_diff(
            &mut ops,
            &theme(),
            vp_col(0) + vp_row(0),
            12,
            usize::from(width),
            &DiffView {
                lines: &changes.lines,
                files: &changes.files,
                rows: &rows,
                collapsed: &collapsed,
                search,
                scroll,
            },
        );
        let size = vp_width(width) + vp_height(12);
        let screen = crate::tui::widgets::test_support::Screen::of_ops(ops, size);
        (screen, painted)
    }

    #[test]
    fn a_pair_is_as_tall_as_its_taller_half() {
        let changes = commit_changes(&[(
            "a",
            Some("one two three four\nx\nctx\n"),
            Some("one\nsix seven eight nine\nctx\n"),
        )]);
        let (screen, painted) = side_by_side(&changes, 21, 3, None);
        assert_eq!(
            screen.texts()[..6],
            [
                "-one two  │+one",
                " three    │",
                " four     │",
                "-x        │+six seven",
                "          │ eight",
                "          │ nine",
            ]
        );
        assert_eq!(screen.text(6), " ctx      │ ctx");
        let pair = |old, new| DiffRow::Pair {
            old: Some(old),
            new: Some(new),
        };
        assert_eq!(painted.hits[..3], [pair(4, 6); 3]);
        assert_eq!(painted.hits[3..6], [pair(5, 7); 3]);
        assert_eq!(painted.shown, 3);
        assert_eq!(
            painted.page,
            3 + 5,
            "three rows and the blank ones under them"
        );
    }

    #[test]
    fn each_half_names_its_file_and_the_divider_is_unbroken() {
        let changes = commit_changes(&[("a", Some("x\nctx\n"), Some("y\nctx\n"))]);
        let (screen, _) = side_by_side(&changes, 41, 1, None);
        assert_eq!(
            screen.texts()[..4],
            [
                "--- a/a             │+++ b/a",
                "@@ -1,2 +1,2 @@     │@@ -1,2 +1,2 @@",
                "-x                  │+y",
                " ctx                │ ctx",
            ]
        );
    }

    #[test]
    fn a_match_on_a_context_line_shows_on_both_sides_and_counts_once() {
        use crate::tui::state::SearchDirection;
        use crate::tui::state::TextSearch;
        let changes = commit_changes(&[("a", Some("a\nctx\n"), Some("b\nctx\n"))]);
        let search = TextSearch {
            pattern: "ctx".to_string(),
            regex: regex::Regex::new("ctx").expect("regex"),
            direction: SearchDirection::Forward,
            current: None,
        };
        let (screen, _) = side_by_side(&changes, 21, 3, Some(&search));
        let matched = theme().ui.matched.tui();
        let columns: Vec<usize> = (0..21)
            .filter(|col| screen.style(1, *col).color_bg == matched)
            .collect();
        assert_eq!(columns, [1, 2, 3, 12, 13, 14]);
        assert_eq!(diff_matches(&changes.lines, &search).len(), 1);
    }

    fn texts_styled(ops: &RenderOpIRVec, wanted: TuiStyle) -> Vec<String> {
        ops.iter()
            .filter_map(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, Some(style)) if *style == wanted => {
                    Some(text.to_string())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn changed_words_are_marked_in_both_modes_and_cut_at_the_wrap_points() {
        use crate::git::diff::DiffKind;
        let changes = commit_changes(&[(
            "a",
            Some("let b = bar(y);\n"),
            Some("let b = bar(wxyzwxyz, y);\n"),
        )]);
        let added = changed_style(DiffKind::Add, &theme());
        let removed = changed_style(DiffKind::Del, &theme());
        let (ops, _) = paint_lines(8, 40, &changes.lines, 4, None);
        assert_eq!(texts_styled(&ops, added), ["wxyzwxyz,"]);
        assert!(texts_styled(&ops, removed).is_empty());
        let (ops, _) = paint_lines(12, 6, &changes.lines, 5, None);
        assert_eq!(texts_styled(&ops, added).concat(), "wxyzwxyz,");
        assert!(texts_styled(&ops, added).len() > 1);

        let (screen, _) = side_by_side(&changes, 81, 3, None);
        let marked: String = (0..81)
            .filter(|col| screen.style(0, *col).color_bg == added.color_bg)
            .map(|col| screen.text(0).chars().nth(col).expect("a painted cell"))
            .collect();
        assert_eq!(marked, "wxyzwxyz,");
    }

    #[test]
    fn a_search_match_covers_the_part_of_a_changed_word_it_is_on() {
        use crate::git::diff::DiffKind;
        use crate::tui::state::SearchDirection;
        use crate::tui::state::TextSearch;
        let changes = commit_changes(&[("a", Some("foo(a, old)\n"), Some("foo(a, renewed)\n"))]);
        let search = TextSearch {
            pattern: "new".to_string(),
            regex: regex::Regex::new("new").expect("regex"),
            direction: SearchDirection::Forward,
            current: None,
        };
        let (ops, _) = paint_lines(8, 40, &changes.lines, 5, Some(&search));
        let (bg, fg) = crate::tui::search_bar::match_colors(&theme(), false);
        assert_eq!(
            texts_styled(&ops, changed_style(DiffKind::Add, &theme())),
            ["re", "ed"]
        );
        assert_eq!(texts_styled(&ops, fg.on(bg)), ["new"]);
    }

    #[test]
    fn overlaid_spans_are_in_order_and_apart() {
        let (mark, hit) = (new_style!(bold), new_style!(underline));
        assert_eq!(
            overlay(
                &[2..6, 8..10],
                mark,
                vec![(0, 3, hit), (4, 5, hit), (5, 9, hit), (12, 13, hit)]
            ),
            [
                (0, 3, hit),
                (3, 4, mark),
                (4, 5, hit),
                (5, 9, hit),
                (9, 10, mark),
                (12, 13, hit),
            ]
        );
    }

    #[test]
    fn changed_words_are_bold_and_underlined_in_a_theme_of_terminal_colors() {
        use crate::git::diff::DiffKind;
        let theme = crate::tui::theme::HelixTheme::from_name("term16_dark").expect("bundled theme");
        for kind in [DiffKind::Add, DiffKind::Del] {
            let line = kind_color(kind, &theme).on(theme.ui.background);
            let style = changed_style(kind, &theme);
            assert_eq!(style, line + new_style!(bold underline));
            assert_ne!(style, line);
        }
    }

    #[test]
    fn the_total_counts_as_git_does() {
        let changes = three_files();
        assert_eq!(
            total_text(&changes.files),
            "3 files changed, 3 insertions(+), 3 deletions(-)"
        );
        assert_eq!(
            total_text(&changes.files[..1]),
            "1 file changed, 1 insertion(+), 1 deletion(-)"
        );
        let added = commit_changes(&[("n", None, Some("x\n"))]);
        assert_eq!(total_text(&added.files), "1 file changed, 1 insertion(+)");
    }

    #[test]
    fn the_current_file_header_is_highlighted() {
        let theme = theme();
        let changes = three_files();
        let collapsed = std::collections::HashSet::from([1]);
        let rows = diff_rows(
            &changes.lines,
            &changes.files,
            &collapsed,
            DiffMode::Unified,
        );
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
                scroll: 0,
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
    fn unified_rows_and_diff_lines_give_a_search_the_same_first_step() {
        use crate::tui::state::SearchDirection;
        use crate::tui::state::TextSearch;
        let changes = three_files();
        let (lines, files) = (&changes.lines, &changes.files);
        for pattern in ["old|v1", "new|v2", "context", "left|right", "a", "@@"] {
            let search = TextSearch {
                pattern: pattern.to_string(),
                regex: regex::Regex::new(pattern).expect("regex"),
                direction: SearchDirection::Forward,
                current: None,
            };
            let matches = diff_matches(lines, &search);
            assert!(!matches.is_empty(), "{pattern}");
            for folds in 0..1usize << files.len() {
                let collapsed = (0..files.len())
                    .filter(|file| folds & (1 << file) != 0)
                    .collect();
                let rows = diff_rows(lines, files, &collapsed, DiffMode::Unified);
                let placed = matches_by_row(&rows, files, lines.len(), &matches);
                for top in 0..rows.len() {
                    let from = line_at(&rows, files, top).expect("a row shows a line");
                    for direction in [SearchDirection::Forward, SearchDirection::Backward] {
                        assert_eq!(
                            search
                                .step(&placed, 2 * top, direction)
                                .map(|(_, line, start)| (line, start)),
                            search
                                .step(&matches, from, direction)
                                .map(|(line, start, _)| (line, start)),
                            "{pattern}, {collapsed:?}, row {top}, {direction:?}"
                        );
                    }
                }
            }
        }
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

    /// The current file's header is painted on the selection color from edge to edge, on
    /// each of the rows it wraps to.
    #[test]
    fn the_current_header_is_highlighted_across_the_pane_on_every_row() {
        let theme = theme();
        let path = "a/very/long/directory/name/that/does/not/fit/file.rs";
        let changes = commit_changes(&[(path, Some("old\n"), Some("new\n"))]);
        let collapsed = std::collections::HashSet::new();
        let rows = diff_rows(
            &changes.lines,
            &changes.files,
            &collapsed,
            DiffMode::Unified,
        );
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
}
