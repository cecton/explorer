//! The view of one diff, apart from the window that shows it: the list of rows the files
//! and their folds make, the stat block, and the painting of that list, wrapped to the
//! pane. It knows nothing of the app's state, so any diff can be shown through it.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

const MIN_BAR_WIDTH: usize = 10;

const LINE_INDENT: usize = 1;
const HEADER_INDENT: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DiffRow {
    Stat(usize),
    Total,
    Blank,
    Header(usize),
    Line(usize),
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
    going_away: Option<crate::git::diff::FileStatus>,
) -> std::collections::HashSet<usize> {
    files
        .iter()
        .enumerate()
        .filter(|(_, file)| folded_by_default(file, going_away))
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
pub(crate) fn fold_target(rows: &[DiffRow], at: usize) -> Option<usize> {
    match rows.get(at) {
        Some(DiffRow::Stat(file)) => Some(*file),
        _ => file_at(rows, at),
    }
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

pub(crate) fn line_at(
    rows: &[DiffRow],
    files: &[crate::git::diff::DiffFile],
    at: usize,
) -> Option<usize> {
    match rows.get(at)? {
        DiffRow::Line(line) => Some(*line),
        DiffRow::Header(file) => Some(files[*file].lines.start),
        DiffRow::Stat(_) | DiffRow::Total | DiffRow::Blank => None,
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
                let (bg, fg) = crate::tui::search_bar::match_colors(theme, current);
                (found.start(), found.end(), fg.on(bg))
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

/// Which files of a diff window are folded down to their header, by index into
/// `CommitDiff::files`, and the list of rows that leaves visible.
///
/// The rows are rebuilt only when a fold changes, so a frame and a keypress read them
/// instead of walking every diff line again.
#[derive(Clone, Debug)]
pub struct DiffViewState {
    collapsed: std::collections::HashSet<usize>,
    rows: Vec<crate::tui::panes::diff_view::DiffRow>,
    /// The rows the last frame had on screen, a cut one included: a match on that cut row
    /// is still one the reader sees, so `n` goes on from it.
    shown: usize,
}

impl DiffViewState {
    pub fn new(
        diff: &crate::git::diff::CommitDiff,
        going_away: Option<crate::git::diff::FileStatus>,
    ) -> Self {
        let collapsed = crate::tui::panes::diff_view::default_collapsed(&diff.files, going_away);
        let rows =
            crate::tui::panes::diff_view::diff_rows(diff.lines.len(), &diff.files, &collapsed);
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

    pub fn rows(&self) -> &[crate::tui::panes::diff_view::DiffRow] {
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
            self.rows = crate::tui::panes::diff_view::diff_rows(
                diff.lines.len(),
                &diff.files,
                &self.collapsed,
            );
        }
        changed
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    #[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
    use r3bl_tui::*;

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
            .map(|text| crate::git::diff::DiffLine {
                kind: DiffKind::Context,
                text: (*text).to_string(),
            })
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
