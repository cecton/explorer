#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// Opens the picker over the diff window of `target`, its selection on the file being read.
/// Does nothing while the diff is loading, or when it touches no file.
pub fn open(state: &mut crate::tui::state::AppState, target: crate::git::diff::DiffTarget) {
    use crate::tui::modal::Modal;
    use crate::tui::panes::commit_diff_pane::CommitDiffPaneComponent;
    let Some(diff) = CommitDiffPaneComponent::view(state, target) else {
        return;
    };
    if diff.files.is_empty() {
        return;
    }
    state.diff_file_picker.reset();
    refresh(state, target);
    Modal::open(state, Modal::DiffFilePicker(target));
}

/// The files of the diff of `target`; none once it was dropped from behind the picker.
fn files(
    state: &crate::tui::state::AppState,
    target: crate::git::diff::DiffTarget,
) -> &[crate::git::diff::DiffFile] {
    use crate::tui::state::CommitLoad;
    match state.commit_diffs.get(target) {
        Some(CommitLoad::Ready(diff)) => &diff.files,
        _ => &[],
    }
}

/// The results the picker shows: none once the diff they index is gone.
pub fn listed(
    state: &crate::tui::state::AppState,
    target: crate::git::diff::DiffTarget,
) -> &[usize] {
    if files(state, target).is_empty() {
        &[]
    } else {
        &state.diff_file_picker.results
    }
}

fn file_on_screen(
    state: &crate::tui::state::AppState,
    target: crate::git::diff::DiffTarget,
) -> Option<usize> {
    use crate::tui::pane_manager::Window;
    let scroll = state
        .pane_manager
        .scroll(&Window::CommitDiff(target))
        .offset;
    let view = state.diff_views.get(&target)?;
    crate::tui::panes::diff_view::file_at(view.rows(), scroll)
}

fn refresh(state: &mut crate::tui::state::AppState, target: crate::git::diff::DiffTarget) {
    let results = run_match(state.diff_file_picker.query.text(), files(state, target));
    state.diff_file_picker.set_results(results);
    if state.diff_file_picker.query.text().trim().is_empty()
        && let Some(file) = file_on_screen(state, target)
    {
        state.diff_file_picker.selected = Some(file);
    }
}

/// The files whose path holds the query, best first; an empty query keeps the diff's order.
fn run_match(text: &str, files: &[crate::git::diff::DiffFile]) -> Vec<usize> {
    use crate::util::fuzzy::Kind;
    let paths = files
        .iter()
        .enumerate()
        .map(|(index, file)| (index, file.path.as_str()));
    crate::util::fuzzy::ranked(Kind::Paths, text, paths)
        .unwrap_or_else(|| (0..files.len()).collect())
}

pub fn handle(
    state: &mut crate::tui::state::AppState,
    input_event: &InputEvent,
    target: crate::git::diff::DiffTarget,
) {
    use crate::tui::modal::Modal;
    match input_event {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Esc),
        }) => {
            Modal::close(state);
            return;
        }
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Enter),
        }) => {
            pick(state, target);
            return;
        }
        _ => {}
    }

    let before = state.diff_file_picker.query.text().to_string();
    if state.diff_file_picker.query.handle_key(input_event) {
        // A cursor key must not take the selection off the file being read.
        if state.diff_file_picker.query.text() != before {
            refresh(state, target);
        }
        return;
    }
    if !crate::tui::modal::list::wheel_outside(state, input_event) {
        let page = crate::tui::modal::list::page_size(state);
        state.diff_file_picker.navigate(input_event, page);
    }
}

fn pick(state: &mut crate::tui::state::AppState, target: crate::git::diff::DiffTarget) {
    use crate::tui::modal::Modal;
    use crate::tui::panes::commit_diff_pane::CommitDiffPaneComponent;
    if files(state, target).is_empty() {
        Modal::close(state);
        return;
    }
    let Some(file) = state.diff_file_picker.picked() else {
        return;
    };
    let header = files(state, target).get(file).map(|file| file.lines.start);
    Modal::close(state);
    let Some(header) = header else {
        return;
    };
    CommitDiffPaneComponent::reveal(state, target, Some(file), header);
}

/// The line under the list, in a short form when git's wording is wider than `width`. It
/// counts the whole diff, whatever the query keeps.
pub fn summary(
    state: &crate::tui::state::AppState,
    target: crate::git::diff::DiffTarget,
    width: usize,
) -> Option<String> {
    let files = files(state, target);
    if files.is_empty() {
        return None;
    }
    let full = crate::tui::panes::diff_view::total_text(files);
    if crate::tui::widgets::text_layout::display_width(&full) <= width {
        return Some(full);
    }
    let (added, removed) = crate::tui::panes::diff_view::total_counts(files);
    let count = files.len();
    let noun = if count == 1 { "file" } else { "files" };
    Some(format!("{count} {noun}, +{added} -{removed}"))
}

/// The widths of the `+` and `-` columns, sign included, as wide as the largest count of the
/// whole diff needs, so the columns stay put while the list scrolls.
struct CountColumns {
    added: usize,
    removed: usize,
}

impl CountColumns {
    const GAP: &'static str = "  ";

    fn new(files: &[crate::git::diff::DiffFile]) -> Self {
        let width = |count: fn(&crate::git::diff::DiffFile) -> usize| {
            files
                .iter()
                .filter(|file| !file.binary)
                .map(|file| 1 + count(file).to_string().len())
                .max()
                .unwrap_or(0)
        };
        Self {
            added: width(|file| file.added),
            removed: width(|file| file.removed),
        }
    }

    fn tail(
        &self,
        file: &crate::git::diff::DiffFile,
        theme: &crate::tui::theme::HelixTheme,
    ) -> crate::tui::widgets::fuzzy_picker::Tail {
        if file.binary {
            return vec![("bin".to_string(), None)];
        }
        let added = format!("+{}", file.added);
        let removed = format!("-{}", file.removed);
        vec![
            (
                format!("{added:>width$}", width = self.added),
                Some(theme.color_for_scope("diff.plus")),
            ),
            (Self::GAP.to_string(), None),
            (
                format!("{removed:>width$}", width = self.removed),
                Some(theme.color_for_scope("diff.minus")),
            ),
        ]
    }
}

pub fn render(
    state: &mut crate::tui::state::AppState,
    painter: &mut crate::tui::widgets::fuzzy_picker::FuzzyPicker,
    list: &crate::tui::modal::ModalBox,
    target: crate::git::diff::DiffTarget,
) -> RenderOpIRVec {
    use crate::tui::widgets::fuzzy_picker::{PickerColors, PickerRow};
    let view = crate::tui::modal::list::visible(&mut state.diff_file_picker, list.rows);
    let files = files(state, target);
    let columns = CountColumns::new(files);
    let rows: Vec<PickerRow> = listed(state, target)
        .get(view.range)
        .unwrap_or_default()
        .iter()
        .map(|index| {
            let file = &files[*index];
            let tail = columns.tail(file, &state.theme);
            let room = crate::tui::widgets::fuzzy_picker::text_room(&tail, list.width);
            let path = crate::tui::widgets::text_layout::fit_path(&file.path, room);
            PickerRow::plain(path).with_tail(tail)
        })
        .collect();
    crate::tui::modal::list::paint_rows(
        PickerColors::in_overlay(&state.theme),
        painter,
        state.diff_file_picker.query.text(),
        &rows,
        Some(view.selected),
        list,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::diff::{CommitDiff, DiffFile, DiffKind, DiffLine, DiffTarget, FileStatus};
    use crate::tui::modal::Modal;
    use crate::tui::modal::list::ModalComponents;
    use crate::tui::pane_manager::{PaneSlot, Window};
    use crate::tui::panes::commit_diff_pane::CommitDiffPaneComponent;
    use crate::tui::panes::diff_view::DiffRow;
    use crate::tui::state::AppState;
    use crate::tui::test_support::key;
    use crate::tui::widgets::test_support::Screen;

    const TARGET: DiffTarget = DiffTarget::Range {
        first: [7; 20],
        last: [7; 20],
        reversed: false,
    };

    /// A focused window on the diff of `files` (path, added, removed; `None` for a binary
    /// one), each three rows long, in a pane of `width` columns and `height` rows whose left
    /// edge is at column `col`.
    fn diff_window(
        files: &[(&str, Option<(usize, usize)>)],
        col: u16,
        width: u16,
        height: u16,
    ) -> AppState {
        let mut state = AppState::blank_for_test();
        let mut lines = Vec::new();
        let files = files
            .iter()
            .map(|(path, counts)| {
                let start = lines.len();
                for kind in [DiffKind::FileHeader, DiffKind::Context, DiffKind::Context] {
                    let text = path.to_string();
                    lines.push(DiffLine { kind, text });
                }
                let (added, removed) = counts.unwrap_or_default();
                DiffFile {
                    path: path.to_string(),
                    status: FileStatus::Modified,
                    lines: start..lines.len(),
                    added,
                    removed,
                    binary: counts.is_none(),
                }
            })
            .collect();
        state.commit_diffs.finish(
            TARGET,
            Ok(std::sync::Arc::new(CommitDiff {
                summary: None,
                lines: std::sync::Arc::new(lines),
                files,
            })),
        );
        let window = Window::CommitDiff(TARGET);
        crate::tui::focus::focus_window(&mut state, window);
        state.pane_manager.set_visible(vec![PaneSlot {
            window,
            box_: crate::tui::test_support::frame_box_at(col, 0, width, height),
        }]);
        CommitDiffPaneComponent::view(&mut state, TARGET);
        state
    }

    const FILES: [(&str, Option<(usize, usize)>); 4] = [
        ("Cargo.lock", Some((5, 0))),
        ("assets/logo.png", None),
        ("src/tui/pane_manager.rs", Some((148, 12))),
        ("src/tui/panes/diff_view.rs", Some((41, 96))),
    ];

    fn many() -> Vec<(&'static str, Option<(usize, usize)>)> {
        ["a", "b", "c", "d", "e", "f", "g", "h"]
            .into_iter()
            .map(|path| (path, Some((1, 1))))
            .collect()
    }

    fn paint(state: &mut AppState, cols: u16, rows: u16) -> Screen {
        let size = vp_width(cols) + vp_height(rows);
        let ops = crate::tui::modal::render(state, &mut ModalComponents::new(), size)
            .expect("the modal paints");
        Screen::of_ops(ops, size)
    }

    /// The rows of the list and what stands under it.
    fn texts(state: &mut AppState, cols: u16, rows: u16) -> Vec<String> {
        paint(state, cols, rows)
            .texts()
            .iter()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .skip(1)
            .collect()
    }

    fn type_text(state: &mut AppState, text: &str) {
        for c in text.chars() {
            handle(state, &key(Key::Character(c)), TARGET);
        }
    }

    fn special(state: &mut AppState, special: SpecialKey) {
        handle(state, &key(Key::SpecialKey(special)), TARGET);
    }

    fn scroll(state: &AppState) -> usize {
        let window = Window::CommitDiff(TARGET);
        state.pane_manager.scroll(&window).offset
    }

    #[test]
    fn it_lists_the_files_with_aligned_counts_and_the_total_under_them() {
        let mut state = diff_window(&FILES, 0, 70, 40);
        open(&mut state, TARGET);
        assert_eq!(state.modal, Some(Modal::DiffFilePicker(TARGET)));
        let shown = texts(&mut state, 70, 40);
        let row = |path: &str, counts: &str| {
            let pad = 54 - path.len() - counts.len();
            format!("{path}{}{counts}", " ".repeat(pad))
        };
        assert_eq!(
            shown,
            [
                row("Cargo.lock", "+5   -0"),
                row("assets/logo.png", "bin"),
                row("src/tui/pane_manager.rs", "+148  -12"),
                row("src/tui/panes/diff_view.rs", "+41  -96"),
                "4 files changed, 194 insertions(+), 108 deletions(-)".to_string(),
            ]
        );
    }

    #[test]
    fn the_counts_wear_the_colors_of_the_diff() {
        let mut state = diff_window(&FILES, 0, 70, 40);
        open(&mut state, TARGET);
        let screen = paint(&mut state, 70, 40);
        let row = screen
            .texts()
            .iter()
            .position(|text| text.contains("pane_manager.rs"))
            .expect("the file is listed");
        let overlay = state.theme.ui.overlay;
        for (sign, scope) in [('+', "diff.plus"), ('-', "diff.minus")] {
            let col = screen.text(row).rfind(sign).expect("a count");
            let fg = crate::tui::widgets::contrast::ensure_readable_fg(
                state.theme.color_for_scope(scope),
                overlay,
            );
            assert_eq!(screen.style(row, col), fg.on(overlay), "{sign}");
        }
    }

    #[test]
    fn the_box_sits_on_its_windows_pane() {
        let mut state = diff_window(&FILES, 60, 60, 30);
        open(&mut state, TARGET);
        paint(&mut state, 180, 30);
        let list = state.modal_area.expect("the list is placed");
        assert_eq!(list.origin.col_index.as_u16(), 60 + 4 + 4);
        assert_eq!(list.width, 60 - 16);
    }

    #[test]
    fn the_file_on_screen_is_preselected_and_a_cursor_key_leaves_it_so() {
        let mut state = diff_window(&FILES, 0, 70, 40);
        let window = Window::CommitDiff(TARGET);
        // Past the folded lockfile and the logo's two lines: the first line of the third file.
        state.pane_manager.scroll_mut(&window).offset = 5;
        open(&mut state, TARGET);
        assert_eq!(state.diff_file_picker.selected, Some(2));
        special(&mut state, SpecialKey::Home);
        assert_eq!(state.diff_file_picker.selected, Some(2));
    }

    #[test]
    fn an_erased_query_selects_the_file_on_screen_again() {
        let mut state = diff_window(&FILES, 0, 70, 40);
        let window = Window::CommitDiff(TARGET);
        state.pane_manager.scroll_mut(&window).offset = 5;
        open(&mut state, TARGET);
        type_text(&mut state, "l");
        assert_ne!(state.diff_file_picker.selected, Some(2));
        special(&mut state, SpecialKey::Backspace);
        assert_eq!(state.diff_file_picker.selected, Some(2));
    }

    #[test]
    fn enter_unfolds_the_file_and_puts_its_header_on_top() {
        let mut state = diff_window(&FILES, 0, 70, 40);
        let window = Window::CommitDiff(TARGET);
        state.pane_manager.scroll_mut(&window).offset = 5;
        assert!(state.diff_views[&TARGET].is_folded(0));
        open(&mut state, TARGET);
        type_text(&mut state, "lock");
        special(&mut state, SpecialKey::Enter);
        assert!(state.modal.is_none());
        let view = &state.diff_views[&TARGET];
        assert!(!view.is_folded(0));
        assert_eq!(view.rows()[scroll(&state)], DiffRow::Header(0));

        open(&mut state, TARGET);
        type_text(&mut state, "diff_view");
        special(&mut state, SpecialKey::Enter);
        let rows = state.diff_views[&TARGET].rows();
        assert_eq!(rows[scroll(&state)], DiffRow::Header(3));
        assert_eq!(state.pane_manager.focused_window(), Some(window));
    }

    #[test]
    fn the_box_is_centred_on_a_wide_pane() {
        let mut state = diff_window(&FILES, 0, 100, 40);
        let window = Window::CommitDiff(TARGET);
        state.pane_manager.window_stack = vec![Window::Report(1), window];
        let states = &mut state.pane_manager.window_states;
        states.entry(window).or_default().wide = true;
        let size = vp_width(300) + vp_height(40);
        state.pane_manager.relayout(size);
        open(&mut state, TARGET);
        paint(&mut state, 300, 40);
        let list = state.modal_area.expect("the list is painted");
        let centre = list.origin.col_index.as_usize() + list.width / 2;
        assert!((199..=201).contains(&centre), "{list:?}");
    }

    #[test]
    fn esc_keeps_the_scroll_and_the_folds() {
        let mut state = diff_window(&FILES, 0, 70, 40);
        let window = Window::CommitDiff(TARGET);
        state.pane_manager.scroll_mut(&window).offset = 5;
        let folds = state.diff_views[&TARGET].collapsed().clone();
        open(&mut state, TARGET);
        special(&mut state, SpecialKey::Up);
        special(&mut state, SpecialKey::Esc);
        assert!(state.modal.is_none());
        assert_eq!(scroll(&state), 5);
        assert_eq!(*state.diff_views[&TARGET].collapsed(), folds);
    }

    #[test]
    fn a_filter_keeps_the_total_of_the_whole_diff() {
        let mut state = diff_window(&FILES, 0, 70, 40);
        open(&mut state, TARGET);
        type_text(&mut state, "pane_man");
        assert_eq!(state.diff_file_picker.results, [2]);
        let shown = texts(&mut state, 70, 40);
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert!(shown[1].starts_with("4 files changed, 194 "), "{shown:?}");
    }

    #[test]
    fn a_total_wider_than_the_list_takes_its_short_form() {
        let full = "4 files changed, 194 insertions(+), 108 deletions(-)";
        let exact = full.len() as u16 + 16;
        for (width, total) in [
            (100, full),
            (exact, full),
            (exact - 1, "4 files, +194 -108"),
            (66, "4 files, +194 -108"),
        ] {
            let mut state = diff_window(&FILES, 0, width, 40);
            open(&mut state, TARGET);
            let shown = texts(&mut state, width, 40);
            assert_eq!(shown.last().map(String::as_str), Some(total), "{width}");
        }

        let mut state = diff_window(&[("a", Some((3, 0)))], 0, 40, 40);
        open(&mut state, TARGET);
        let shown = texts(&mut state, 40, 40);
        assert_eq!(shown.last().map(String::as_str), Some("1 file, +3 -0"));
    }

    #[test]
    fn a_long_path_keeps_its_name_and_its_counts_in_a_narrow_pane() {
        let path = "a/very/long/directory/name/that/goes/on/file.rs";
        let mut state = diff_window(&[(path, Some((148, 12)))], 0, 40, 40);
        open(&mut state, TARGET);
        type_text(&mut state, "very");
        assert_eq!(
            state.diff_file_picker.results,
            [0],
            "the hidden part counts"
        );
        let shown = texts(&mut state, 40, 40);
        assert!(shown[0].starts_with("..."), "{shown:?}");
        assert!(shown[0].ends_with("/file.rs  +148  -12"), "{shown:?}");
    }

    #[test]
    fn a_short_pane_lists_five_files_before_it_gives_up_the_total() {
        for (height, files, total) in [(14, 5, true), (8, 3, false)] {
            let mut state = diff_window(&many(), 0, 70, height);
            open(&mut state, TARGET);
            let shown = texts(&mut state, 70, height);
            assert_eq!(state.modal_area.map(|list| list.rows), Some(files));
            assert_eq!(shown.len(), files + usize::from(total), "{shown:?}");
            assert_eq!(
                shown.iter().any(|text| text.contains("changed")),
                total,
                "{shown:?}"
            );
        }
    }

    #[test]
    fn a_tiny_pane_keeps_the_picker_inside_it() {
        for (width, height) in [(1, 1), (2, 3), (40, 1), (40, 2), (9, 5), (18, 7), (24, 12)] {
            let mut state = diff_window(&FILES, 0, width, height);
            open(&mut state, TARGET);
            let screen = paint(&mut state, 60, 20);
            for (row, cells) in screen.0.iter().enumerate() {
                for col in 0..cells.len() {
                    let inside = row < height as usize && col < width as usize;
                    assert!(
                        inside || screen.cell(row, col).is_none(),
                        "{width}x{height}: painted at {row},{col}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_diff_gone_behind_the_picker_lists_nothing_and_enter_only_closes() {
        let mut state = diff_window(&FILES, 0, 70, 40);
        open(&mut state, TARGET);
        state.commit_diffs.retain(&Default::default());
        assert_eq!(texts(&mut state, 70, 40), ["No results"]);
        special(&mut state, SpecialKey::Enter);
        assert!(state.modal.is_none());
        assert_eq!(scroll(&state), 0);
    }
}
