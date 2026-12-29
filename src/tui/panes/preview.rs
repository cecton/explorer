#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

const GUTTER_GAP: &str = "  ";

/// Two clicks on the same cell in under this make a double click.
const MULTI_CLICK: Duration = Duration::from_millis(300);

/// Counts the clicks that follow each other on one cell.
#[derive(Default)]
struct ClickTracker {
    last: Option<(Instant, VPPos)>,
    count: u8,
}

impl ClickTracker {
    /// Notes a click at `pos` and answers its place in the run of quick clicks on that cell.
    fn register(&mut self, pos: VPPos, now: Instant) -> u8 {
        let repeated = self
            .last
            .is_some_and(|(at, last_pos)| last_pos == pos && now.duration_since(at) < MULTI_CLICK);
        self.count = if repeated {
            self.count.saturating_add(1)
        } else {
            1
        };
        self.last = Some((now, pos));
        self.count
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

pub struct FilePreviewComponent {
    id: FlexBoxId,
    /// Highlights of the file when the current range drag started; empty when none is active.
    drag_snapshot: Vec<crate::tui::file_highlights::LineRange>,
    drag_start_line: Option<usize>,
    drag_modifier: Option<crate::tui::selection::DragModifier>,
    /// Cached geometry of the content area at last render, used for mouse event handling.
    content_origin_row: usize,
    content_origin_col: usize,
    content_col_count: usize,
    content_row_count: usize,
    /// A drag that moves a highlight range, started with `Shift` or `Ctrl`.
    preview_drag_active: bool,
    text_drag_active: bool,
    clicks: ClickTracker,
    markdown: crate::tui::panes::markdown_view::MarkdownView,
}

/// Search-match highlight background (teal) and the brighter variant for the current `n`/`N` match.
/// Both are distinct from `ui.selection` and every `SYMBOL_PALETTE` color.
const SEARCH_MATCH: RgbValue = RgbValue {
    red: 0,
    green: 140,
    blue: 150,
};
const SEARCH_CURRENT: RgbValue = RgbValue {
    red: 40,
    green: 205,
    blue: 220,
};
/// Manually-set foreground for search-match text (bypasses `ensure_readable_fg`). Inverted between
/// the two states so the current match is unmistakable: near-white text on the teal matches,
/// near-black text on the brighter-teal current match.
const SEARCH_MATCH_FG: RgbValue = RgbValue {
    red: 235,
    green: 235,
    blue: 235,
};
const SEARCH_CURRENT_FG: RgbValue = RgbValue {
    red: 20,
    green: 20,
    blue: 20,
};

/// How long an error or notice of the file preview's title bar stays up.
const ERROR_SHOWN_FOR: Duration = Duration::from_secs(3);

impl FilePreviewComponent {
    pub fn new(id: FlexBoxId) -> Self {
        Self {
            id,
            drag_snapshot: Vec::new(),
            drag_start_line: None,
            drag_modifier: None,
            content_origin_row: 0,
            content_origin_col: 0,
            content_col_count: 0,
            content_row_count: 0,
            preview_drag_active: false,
            text_drag_active: false,
            clicks: ClickTracker::default(),
            markdown: crate::tui::panes::markdown_view::MarkdownView::default(),
        }
    }

    /// Repaints once the error just set for `key` has expired. The 1s `Tick` repaints only
    /// on change, so nothing else would take the message off the title bar.
    fn repaint_when_error_expires(
        global_data: &GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        key: crate::loader::FileKey,
    ) {
        use crate::signal::AppSignal;
        if global_data
            .state
            .previews
            .get(&key)
            .is_none_or(|preview| preview.error.is_none())
        {
            return;
        }
        let main_tx = global_data.main_thread_channel_sender.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ERROR_SHOWN_FOR).await;
            crate::signal::try_send(&main_tx, AppSignal::Redraw);
        });
    }

    /// The file's path in the title, and whether the file was deleted: what comes before the
    /// highlight ranges.
    fn base_title(
        state: &crate::tui::state::AppState,
        key: crate::loader::FileKey,
    ) -> (String, bool) {
        let snapshot = state.files.load();
        let file = &snapshot[key.0];
        let removed = file.removed.load(std::sync::atomic::Ordering::Relaxed);
        let rel = file.path.strip_prefix(&state.root).unwrap_or(&file.path);
        let base = if removed {
            format!("[deleted] {rel}")
        } else {
            rel.as_str().to_string()
        };
        (base, removed)
    }

    /// `base` followed by the highlight ranges: `app/x.rs  [3-5, 9]`, or `base` alone. With
    /// `marks`, the rendered view's, the count of text marks follows the ranges:
    /// `a.md  [3-5 · 2 marks, 1 lost]`.
    fn title_with_ranges(
        base: &str,
        ranges: &[crate::tui::file_highlights::LineRange],
        marks: Option<&[crate::tui::file_highlights::TextMark]>,
    ) -> String {
        let mut parts = Vec::new();
        if !ranges.is_empty() {
            parts.push(crate::tui::file_highlights::format_line_ranges(ranges));
        }
        if let Some(marks) = marks.filter(|marks| !marks.is_empty()) {
            let noun = if marks.len() == 1 { "mark" } else { "marks" };
            let lost = marks.iter().filter(|mark| mark.at.is_none()).count();
            parts.push(match lost {
                0 => format!("{} {noun}", marks.len()),
                lost => format!("{} {noun}, {lost} lost", marks.len()),
            });
        }
        if parts.is_empty() {
            return base.to_string();
        }
        format!("{base}  [{}]", parts.join(" · "))
    }

    fn titled_marks(
        state: &crate::tui::state::AppState,
        key: crate::loader::FileKey,
    ) -> Option<&[crate::tui::file_highlights::TextMark]> {
        state
            .shows_markdown(key)
            .then(|| &state.highlights(key).text[..])
    }

    /// The search error the title bar shows instead of the path, while it is fresh.
    fn shown_error(
        state: &crate::tui::state::AppState,
        key: crate::loader::FileKey,
    ) -> Option<&str> {
        state
            .previews
            .get(&key)
            .and_then(|p| p.error.as_ref())
            .filter(|(_, set_at)| set_at.elapsed() < ERROR_SHOWN_FOR)
            .map(|(msg, _)| msg.as_str())
    }

    /// Whether the title bar shows the highlight ranges: not while an error or the search input
    /// takes its place.
    fn shows_ranges(state: &crate::tui::state::AppState, key: crate::loader::FileKey) -> bool {
        Self::shown_error(state, key).is_none()
            && state.previews.get(&key).is_none_or(|p| p.input.is_none())
    }

    fn title_text_render(
        state: &crate::tui::state::AppState,
        key: crate::loader::FileKey,
    ) -> (String, bool) {
        if let Some(msg) = Self::shown_error(state, key) {
            return (msg.to_string(), false);
        }
        let (base, removed) = Self::base_title(state, key);
        let title = Self::title_with_ranges(
            &base,
            &state.highlights(key).lines,
            Self::titled_marks(state, key),
        );
        (title, removed)
    }

    /// Returns the highlight range (lo, hi) at the given column within the title bar,
    /// or None if no range is at that column, the title is truncated, or the title shows
    /// an error or the search input instead of the ranges.
    pub fn range_at_title_col(
        &self,
        state: &crate::tui::state::AppState,
        col: usize,
        pane_width: usize,
    ) -> Option<(usize, usize)> {
        let key = self.file_key(state)?;
        let ranges = &state.highlights(key).lines;
        if ranges.is_empty() || !Self::shows_ranges(state, key) {
            return None;
        }

        let (base, _) = Self::base_title(state, key);
        let title = Self::title_with_ranges(&base, ranges, Self::titled_marks(state, key));
        let padded = format!(" {title} ");
        if crate::tui::widgets::text_layout::display_width(&padded) > pane_width {
            return None;
        }

        // The last `[` opens the ranges: the path may hold one (`app/[id]/page.tsx`).
        let bracket_pos = padded.rfind('[')?;
        let mut current_col =
            crate::tui::widgets::text_layout::display_width(&padded[..bracket_pos]) + 1;
        for &crate::tui::file_highlights::LineRange {
            first: lo,
            last: hi,
        } in ranges.iter()
        {
            let text = if lo == hi {
                lo.to_string()
            } else {
                format!("{lo}-{hi}")
            };
            let start = current_col;
            let end = current_col + text.len();
            if col >= start && col < end {
                return Some((lo, hi));
            }
            current_col = end + 2; // ", "
        }
        None
    }

    /// Commits the in-progress search input for `key`. An empty pattern clears the active search;
    /// an invalid regex shows a transient error and leaves any prior search intact; a valid pattern
    /// becomes the active search and jumps to the first match in the search direction.
    fn commit_search(
        &mut self,
        state: &mut crate::tui::state::AppState,
        key: crate::loader::FileKey,
    ) {
        use crate::tui::panes::preview::PreviewInput;
        use crate::tui::state::TextSearch;
        let Some(PreviewInput::Search(input, direction)) =
            state.previews.get(&key).and_then(|p| p.input.as_ref())
        else {
            return;
        };
        let (pattern, direction) = (input.text().to_string(), *direction);
        if pattern.is_empty() {
            state.set_search(key, None);
            return;
        }
        match regex::Regex::new(&pattern) {
            Ok(regex) => {
                state.preview_mut(key).search = Some(TextSearch {
                    pattern,
                    regex,
                    direction,
                    current: None,
                });
                Self::goto_match(state, key, direction);
            }
            Err(e) => {
                state.preview_mut(key).error = Some((format!("bad regex: {e}"), Instant::now()));
            }
        }
    }

    /// Moves the active search for `key` to the next match in `direction`, wrapping around, and
    /// scrolls it into view. Match positions are collected on demand (only on a keypress).
    fn goto_match(
        state: &mut crate::tui::state::AppState,
        key: crate::loader::FileKey,
        direction: crate::tui::state::SearchDirection,
    ) {
        use crate::tui::pane_manager::Window;
        // Collect non-empty matches in document order: (line_idx, start_byte, end_byte) per line.
        let matches: Vec<(usize, usize, usize)> = {
            let Some(search) = state.previews.get(&key).and_then(|p| p.search.as_ref()) else {
                return;
            };
            let snapshot = state.files.load();
            let data = snapshot[key.0].data.read();
            let total_lines = data.line_starts.len();
            let mut acc = Vec::new();
            for line_idx in 0..total_lines {
                let line = data.line(line_idx);
                for m in search.regex.find_iter(line) {
                    if m.start() < m.end() {
                        acc.push((line_idx, m.start(), m.end()));
                    }
                }
            }
            acc
        };

        if matches.is_empty() {
            if let Some(search) = state.previews.get_mut(&key).and_then(|p| p.search.as_mut()) {
                search.current = None;
            }
            state.preview_mut(key).error = Some(("no matches".to_string(), Instant::now()));
            return;
        }

        let window = Window::FilePreview(key);
        let scroll = state.pane_manager.window_scroll(&window);
        let Some(search) = state.previews.get(&key).and_then(|p| p.search.as_ref()) else {
            return;
        };
        let Some((line_idx, start, _end)) = search.step(&matches, scroll, direction) else {
            return;
        };

        if let Some(search) = state.previews.get_mut(&key).and_then(|p| p.search.as_mut()) {
            search.current = Some((line_idx, start));
        }
        scroll_to_ranges(state, key, &[(line_idx + 1, line_idx + 1).into()]);
        state.mark_session_dirty();
    }

    fn is_line_highlighted(
        state: &crate::tui::state::AppState,
        file_key: crate::loader::FileKey,
        line_1_indexed: usize,
    ) -> bool {
        state
            .highlights(file_key)
            .lines
            .iter()
            .any(|range| (range.first..=range.last).contains(&line_1_indexed))
    }

    /// Returns the `FileKey` this pane slot should render, or `None` if the slot holds a
    /// non-preview window or the stack has no entry for this slot.
    pub(super) fn file_key(
        &self,
        state: &crate::tui::state::AppState,
    ) -> Option<crate::loader::FileKey> {
        use crate::tui::pane_manager::Window;
        let slot = crate::tui::pane_component::pane_slot(self.id)?;
        let Window::FilePreview(key) = state.pane_manager.slot_window(slot)? else {
            return None;
        };
        Some(key)
    }

    pub fn start_drag(
        &mut self,
        state: &crate::tui::state::AppState,
        key: crate::loader::FileKey,
        line: usize,
        modifier: crate::tui::selection::DragModifier,
    ) {
        self.drag_snapshot.clear();
        self.drag_snapshot
            .extend_from_slice(&state.highlights(key).lines);
        self.drag_start_line = Some(line);
        self.drag_modifier = Some(modifier);
    }

    pub fn update_drag(
        &mut self,
        state: &mut crate::tui::state::AppState,
        key: crate::loader::FileKey,
        current_line: usize,
    ) {
        use crate::tui::selection::DragModifier;
        let Some(start) = self.drag_start_line else {
            return;
        };
        let Some(modifier) = self.drag_modifier else {
            return;
        };
        let snapshot = self.drag_snapshot.as_slice();
        let lo = start.min(current_line);
        let hi = start.max(current_line);
        let new_ranges = match modifier {
            DragModifier::Shift => union_ranges(snapshot, lo, hi),
            DragModifier::Ctrl => subtract_ranges(snapshot, lo, hi),
        };
        state.set_highlights(key, new_ranges);
    }

    pub fn end_drag(&mut self) {
        self.drag_snapshot.clear();
        self.drag_start_line = None;
        self.drag_modifier = None;
    }

    /// Takes the mouse on the content of file `key`: selection, symbol highlights, range drags.
    pub(crate) fn handle_mouse(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        mouse: MouseInput,
        key: crate::loader::FileKey,
    ) -> bool {
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::SelPoint;
        use crate::tui::selection::TextSelection;
        let col = mouse.pos.col_index.as_usize();
        let row = mouse.pos.row_index.as_usize();
        let origin_row = self.content_origin_row;
        let origin_col = self.content_origin_col;
        let col_count = self.content_col_count;
        let row_count = self.content_row_count;

        if global_data.state.shows_markdown(key) {
            return self.markdown_mouse(&mut global_data.state, mouse, key);
        }

        let in_content_rows = row >= origin_row && row < origin_row + row_count;
        let in_content_cols = col >= origin_col && col < origin_col + col_count;

        match mouse.kind {
            MouseInputKind::MouseDown(Button::Left) if in_content_rows && in_content_cols => {
                if let Some(modifier) = crate::tui::selection::drag_modifier_from_mouse(&mouse) {
                    let state = &mut global_data.state;
                    let line = self.line_at_row(state, key, row);

                    self.preview_drag_active = true;
                    self.start_drag(state, key, line, modifier);
                    state.drag.active = true;
                    return true;
                } else {
                    let state = &mut global_data.state;
                    let consecutive_clicks = self.clicks.register(mouse.pos, Instant::now());

                    let files = Arc::clone(&state.files);
                    let snapshot = files.load();
                    let file = &snapshot[key.0];
                    let data = file.data.read();
                    let (line_idx, _char_idx, cursor_byte) =
                        self.screen_pos_to_line_char(state, row, col, key, &data);

                    match consecutive_clicks {
                        1 => {
                            let bounds = data.word_bounds(cursor_byte);
                            state.text_selection = Some(TextSelection {
                                window: Window::FilePreview(key),
                                start: SelPoint::Preview { offset: bounds.0 },
                                end: SelPoint::Preview { offset: bounds.0 },
                                click_anchor: Some(SelPoint::Preview {
                                    offset: cursor_byte,
                                }),
                                click_word: Some((
                                    SelPoint::Preview { offset: bounds.0 },
                                    SelPoint::Preview { offset: bounds.1 },
                                )),
                            });
                            self.text_drag_active = true;
                            state.drag.active = true;
                        }
                        2 => {
                            let line = data.line(line_idx);
                            let byte_in_line = cursor_byte - data.line_starts[line_idx];
                            let character = crate::lsp::byte_to_utf16(line, byte_in_line);

                            let hit = crate::tui::symbols::group_at(
                                &state.symbol_highlights,
                                key,
                                cursor_byte,
                            );

                            if let Some(idx) = hit {
                                state.symbol_highlights.remove(idx);
                                state.mark_session_dirty();
                            } else {
                                let bounds = data.word_bounds(cursor_byte);
                                let word = data.content[bounds.0..bounds.1].to_string();
                                crate::lsp::send_symbol_request(
                                    key.0,
                                    line_idx as u32,
                                    character,
                                    Some(word),
                                    None,
                                );
                            }
                        }
                        3 => {
                            let bounds = data.line_bounds(line_idx);
                            state.text_selection = Some(TextSelection {
                                window: Window::FilePreview(key),
                                start: SelPoint::Preview { offset: bounds.0 },
                                end: SelPoint::Preview { offset: bounds.1 },
                                click_anchor: None,
                                click_word: None,
                            });
                            self.text_drag_active = true;
                            state.drag.active = true;
                        }
                        _ => {}
                    }
                    return true;
                }
            }
            MouseInputKind::MouseDrag(Button::Left) if self.text_drag_active => {
                let state = &mut global_data.state;
                let files = Arc::clone(&state.files);
                let snapshot = files.load();
                let file = &snapshot[key.0];
                let data = file.data.read();
                let (line_idx, _char_idx, cursor_byte) =
                    self.screen_pos_to_line_char(state, row, col, key, &data);

                let Some(ref mut sel) = state.text_selection else {
                    return true;
                };
                if sel.window != Window::FilePreview(key) {
                    return true;
                }

                if let (
                    Some(SelPoint::Preview {
                        offset: anchor_byte,
                    }),
                    Some((
                        SelPoint::Preview { offset: word_start },
                        SelPoint::Preview { offset: word_end },
                    )),
                ) = (sel.click_anchor, sel.click_word)
                    && data.line_of(anchor_byte) == line_idx
                {
                    let cur = data.word_bounds(cursor_byte);
                    if cursor_byte >= anchor_byte {
                        sel.start = SelPoint::Preview { offset: word_start };
                        sel.end = SelPoint::Preview { offset: cur.1 };
                    } else {
                        sel.start = SelPoint::Preview { offset: cur.0 };
                        sel.end = SelPoint::Preview { offset: word_end };
                    }
                    return true;
                }

                sel.end = SelPoint::Preview {
                    offset: cursor_byte,
                };
                return true;
            }
            MouseInputKind::MouseDrag(Button::Left) if self.preview_drag_active => {
                let state = &mut global_data.state;
                let line = self.line_at_row(state, key, row);

                let before = state.highlights(key).lines.clone();
                self.update_drag(state, key, line);
                if before != state.highlights(key).lines {
                    state.mark_session_dirty();
                }
                return true;
            }
            MouseInputKind::MouseUp(Button::Left) if self.text_drag_active => {
                let state = &mut global_data.state;
                if let Some(sel) = &state.text_selection
                    && sel.window == Window::FilePreview(key)
                    && let Some(text) = crate::tui::selection::text_of(state, sel)
                {
                    crate::util::clipboard::copy(text);
                }
                state.text_selection = None;
                self.text_drag_active = false;
                state.drag.active = false;
                return true;
            }
            MouseInputKind::MouseUp(Button::Left) if self.preview_drag_active => {
                self.preview_drag_active = false;
                self.end_drag();
                global_data.state.drag.active = false;
                return true;
            }
            _ => {}
        }
        false
    }

    /// Drops the drags in progress, for a pane that stopped showing a preview.
    pub(crate) fn cancel_drag(&mut self, state: &mut crate::tui::state::AppState) {
        if self.markdown.dragging() {
            self.markdown.cancel(&mut state.text_selection);
            state.drag.active = false;
        }
        if self.preview_drag_active {
            self.preview_drag_active = false;
            self.end_drag();
            state.drag.active = false;
        }
        if self.text_drag_active {
            self.text_drag_active = false;
            state.text_selection = None;
            state.drag.active = false;
            self.clicks.clear();
        }
    }

    /// The 1-based file line the content row `row` of the screen lands on, clamped to the file.
    fn line_at_row(
        &self,
        state: &crate::tui::state::AppState,
        key: crate::loader::FileKey,
        row: usize,
    ) -> usize {
        use crate::tui::pane_manager::Window;
        let scroll = state.pane_manager.window_scroll(&Window::FilePreview(key));
        let rel_y = row.saturating_sub(self.content_origin_row);
        (scroll + rel_y + 1).clamp(1, line_count(state, key).max(1))
    }

    /// Maps a screen position relative to the preview content origin to a
    /// `(line_idx_0_based, char_idx, cursor_byte)` tuple. `cursor_byte` is the
    /// absolute byte offset within `FileData.content`. Accounts for line wrapping.
    fn screen_pos_to_line_char(
        &self,
        state: &crate::tui::state::AppState,
        row: usize,
        col: usize,
        key: crate::loader::FileKey,
        data: &parking_lot::RwLockReadGuard<'_, crate::loader::FileData>,
    ) -> (usize, usize, usize) {
        use crate::tui::pane_manager::Window;
        use unicode_segmentation::UnicodeSegmentation;
        let window = Window::FilePreview(key);
        let scroll = state.pane_manager.window_scroll(&window);

        let total_lines = data.line_starts.len();
        let (content_start_col, content_width) = text_columns(self.content_col_count, total_lines);
        let rel_y = row.saturating_sub(self.content_origin_row);
        let rel_x = col.saturating_sub(self.content_origin_col + content_start_col);

        let mut rendered = 0usize;
        for line_idx in scroll..total_lines {
            let line = data.line(line_idx);
            let segments = line_segments(line, content_width);
            if rel_y < rendered + segments.len() {
                let (start, end) = segments[rel_y - rendered];
                // The grapheme whose columns hold `rel_x`. Past the row: the end of the line on
                // its last row, else the row's last grapheme (`end` is the next row's first).
                let is_last_row = rel_y - rendered + 1 == segments.len();
                let mut used = 0;
                let mut byte = end;
                for (offset, grapheme) in line[start..end].grapheme_indices(true) {
                    let width = crate::tui::widgets::text_layout::display_width(grapheme);
                    if rel_x < used + width {
                        byte = start + offset;
                        break;
                    }
                    if !is_last_row {
                        byte = start + offset;
                    }
                    used += width;
                }
                let char_idx = line[..byte].chars().count();
                let cursor_byte = data.line_starts[line_idx] + byte;
                return (line_idx, char_idx, cursor_byte);
            }
            rendered += segments.len();
            if rendered >= self.content_row_count {
                break;
            }
        }
        let last_line = total_lines.saturating_sub(1);
        let line = data.line(last_line);
        let cursor_byte = data.line_starts[last_line] + line.len();
        (last_line, line.chars().count(), cursor_byte)
    }
}

impl Component<crate::tui::state::AppState, crate::signal::AppSignal> for FilePreviewComponent {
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
        use crate::signal::AppSignal;
        use crate::tui::command_line::CommandLine;
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::preview::PreviewInput;
        use crate::tui::state::SearchDirection;
        use crate::tui::widgets::input_line::InputLine;
        throws_with_return!({
            let Some(key) = self.file_key(&global_data.state) else {
                return Ok(EventPropagation::Propagate);
            };
            let window = Window::FilePreview(key);

            if let Some(PreviewInput::Search(..)) = global_data
                .state
                .previews
                .get(&key)
                .and_then(|p| p.input.as_ref())
            {
                match input_event {
                    InputEvent::Keyboard(KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::Enter),
                    }) => {
                        self.commit_search(&mut global_data.state, key);
                        global_data.state.set_input(key, None);
                        Self::repaint_when_error_expires(global_data, key);
                        return Ok(EventPropagation::ConsumedRender);
                    }
                    InputEvent::Keyboard(KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::Esc),
                    }) => {
                        global_data.state.set_search(key, None);
                        global_data.state.set_input(key, None);
                        return Ok(EventPropagation::ConsumedRender);
                    }
                    InputEvent::Keyboard(KeyPress::WithModifiers {
                        key: Key::Character('c'),
                        mask,
                    }) if mask == ModifierKeysMask::new().with_ctrl() => {
                        if let Some(input) = global_data.state.preview_mut(key).input.as_mut() {
                            input.line_mut().clear();
                        }
                        return Ok(EventPropagation::ConsumedRender);
                    }
                    InputEvent::Keyboard(KeyPress::WithModifiers {
                        key: Key::Character('d'),
                        mask,
                    }) if mask == ModifierKeysMask::new().with_ctrl()
                        && global_data
                            .state
                            .previews
                            .get(&key)
                            .and_then(|p| p.input.as_ref())
                            .is_some_and(|input| input.line().text().is_empty()) =>
                    {
                        global_data.state.set_input(key, None);
                        return Ok(EventPropagation::ConsumedRender);
                    }
                    _ => {
                        if let Some(input) = global_data.state.preview_mut(key).input.as_mut() {
                            input.line_mut().handle_key(&input_event);
                        }
                        return Ok(EventPropagation::ConsumedRender);
                    }
                }
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character(':'),
            }) = input_event
            {
                // The highlights are typed on the global command line, which knows this file.
                global_data.state.command_line = Some(CommandLine::prefilled(
                    Some(window),
                    format!("{} ", crate::tui::command_line::HIGHLIGHT),
                ));
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character(c @ ('/' | '?')),
            }) = input_event
            {
                let direction = if c == '/' {
                    SearchDirection::Forward
                } else {
                    SearchDirection::Backward
                };
                // Matches are found in the source text, so that is where they are shown.
                self.show_source(&mut global_data.state, key);
                let preview = global_data.state.preview_mut(key);
                let prefill = preview
                    .search
                    .as_ref()
                    .map(|s| s.pattern.clone())
                    .unwrap_or_default();
                preview.input = Some(PreviewInput::Search(
                    InputLine::with_text(prefill),
                    direction,
                ));
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character(c @ ('n' | 'N')),
            }) = input_event
                && let Some(stored) = global_data
                    .state
                    .previews
                    .get(&key)
                    .and_then(|p| p.search.as_ref())
                    .map(|s| s.direction)
            {
                let direction = if c == 'n' {
                    stored
                } else {
                    match stored {
                        SearchDirection::Forward => SearchDirection::Backward,
                        SearchDirection::Backward => SearchDirection::Forward,
                    }
                };
                self.show_source(&mut global_data.state, key);
                Self::goto_match(&mut global_data.state, key, direction);
                Self::repaint_when_error_expires(global_data, key);
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('m'),
            }) = input_event
                && global_data.state.is_markdown(key)
            {
                let shown = global_data.state.preview_view(key);
                self.set_view(&mut global_data.state, key, shown.other());
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::Character('e'),
            }) = input_event
            {
                let file_path = {
                    let snapshot = global_data.state.files.load();
                    snapshot[key.0].path.clone()
                };
                let cwd = global_data.state.root.clone();
                let editor = std::env::var("VISUAL")
                    .or_else(|_| std::env::var("EDITOR"))
                    .unwrap_or_else(|_| "nvim".into());
                let editor_cmd = format!(
                    "{} {}",
                    editor,
                    crate::util::text::shell_quote(file_path.as_str())
                );
                crate::signal::send(
                    &global_data.main_thread_channel_sender,
                    AppSignal::OpenEditor {
                        cmd: editor_cmd,
                        cwd,
                        file_key: key,
                    },
                );
                return Ok(EventPropagation::ConsumedRender);
            }

            if let InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Backspace),
            }) = input_event
            {
                crate::tui::focus::send_to_back(&mut global_data.state, window);
                return Ok(EventPropagation::ConsumedRender);
            }

            let state = &mut global_data.state;
            if state.pane_manager.scroll_for_input(&window, &input_event) {
                state.mark_session_dirty();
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
        use crate::tui::theme::Color;
        throws!({
            let origin = current_box.style_adjusted_bounds.origin_pos;
            let bounds = current_box.style_adjusted_bounds.bounds_size;
            let visible_rows = bounds.row_height.as_usize();

            self.content_origin_row = origin.row_index.as_usize();
            self.content_origin_col = origin.col_index.as_usize();
            self.content_col_count = bounds.col_width.as_usize();
            self.content_row_count = visible_rows;

            let Some(file_key) = self.file_key(&global_data.state) else {
                return Ok(());
            };

            let window = Window::FilePreview(file_key);
            global_data
                .state
                .pane_manager
                .set_window_page_size(&window, visible_rows);
            global_data
                .state
                .pane_manager
                .set_window_page_width(&window, bounds.col_width.as_usize());

            if global_data.state.shows_markdown(file_key) {
                self.render_markdown(global_data, current_box, file_key);
                return Ok(());
            }

            let total_lines = {
                let snapshot = global_data.state.files.load();
                let file = &snapshot[file_key.0];
                let data = file.data.read();
                data.line_starts.len()
            };
            global_data.state.pane_manager.set_window_scroll_max(
                &window,
                crate::tui::pane_manager::scroll_extent(total_lines, visible_rows),
            );
            global_data.state.pane_manager.clamp_scroll(&window);

            let state = &global_data.state;
            let mut render_ops = RenderOpIRVec::new();

            let snapshot = state.files.load();
            let file = &snapshot[file_key.0];

            let data = file.data.read();
            let scroll = state.pane_manager.window_scroll(&window);
            let colored_guard = file.colored_lines.lock();

            let ui = &state.theme.ui;
            let pane_bg = ui.background;
            let pane_width = bounds.col_width.as_usize();
            let bg_style = ui.text.on(pane_bg);
            let hl_rgb = ui.selection;
            let hl_bg_style = ui.text.on(hl_rgb);
            // The rendered view's color, so a highlight looks the same in both views.
            let mark_rgb = crate::tui::theme::marker_bg(&state.theme);
            let mark_bg_style = ui.text.on(mark_rgb);
            let (content_start_col, content_width) = text_columns(pane_width, total_lines);
            let line_num_width = content_start_col - GUTTER_GAP.len();
            let line_num_style = ui.line_number.on(pane_bg);
            let hl_line_num_style = ui.selection_fg.on(ui.line_number_bg);

            let selected = selected_lines(state, &window, &data);

            // The symbol highlight ranges of this file, once per frame rather than once per
            // wrapped sub-row: absolute byte ranges with the colour of their group.
            let symbol_ranges: Vec<(usize, usize, Color)> = state
                .symbol_highlights
                .iter()
                .flat_map(|group| {
                    group
                        .locations
                        .iter()
                        .filter(|loc| loc.file_key == file_key)
                        .map(move |loc| (loc.start_byte, loc.end_byte, Color::Rgb(group.color)))
                })
                .collect();

            // A selection in progress hides the highlights, as it does the lined ones.
            let text_ranges: Vec<(usize, usize, Color)> = if selected.is_none() {
                state
                    .highlights(file_key)
                    .text_ranges()
                    .into_iter()
                    .map(|(start, end)| (start, end, mark_rgb))
                    .collect()
            } else {
                Vec::new()
            };

            let ranges: Vec<(usize, usize, Color)> =
                text_ranges.into_iter().chain(symbol_ranges).collect();

            let mut overlays: Vec<Overlay> = Vec::new();
            let mut intervals: Vec<Overlay> = Vec::with_capacity(8);
            let mut rendered = 0usize;
            'rendered: for line_idx in scroll..total_lines {
                let line = data.line(line_idx);
                let line_byte_start = data.line_starts[line_idx];
                let is_text_drag_multi = selected.is_some_and(|sel| sel.covers_whole(line_idx));
                let is_hl =
                    selected.is_none() && Self::is_line_highlighted(state, file_key, line_idx + 1);
                let row_bg_style = if is_text_drag_multi {
                    hl_bg_style
                } else if is_hl {
                    mark_bg_style
                } else {
                    bg_style
                };
                let row_ln_style = if is_text_drag_multi || is_hl {
                    hl_line_num_style
                } else {
                    line_num_style
                };
                let content_bg = if is_text_drag_multi {
                    hl_rgb
                } else if is_hl {
                    mark_rgb
                } else {
                    pane_bg
                };

                // Once per line; a fully selected row gets none, so its background stays uniform.
                overlays.clear();
                if !is_text_drag_multi {
                    line_overlays(
                        &mut overlays,
                        line,
                        line_idx,
                        line_byte_start,
                        &ranges,
                        state
                            .previews
                            .get(&file_key)
                            .and_then(|preview| preview.search.as_ref()),
                        selected
                            .and_then(|sel| sel.bytes_in(line_idx))
                            .map(|(lo, hi)| (lo, hi, hl_rgb)),
                    );
                }

                let mut seg_start = 0usize;
                let line_is_ascii = line.is_ascii();
                loop {
                    let seg_end = segment_end(line, seg_start, content_width, line_is_ascii);
                    let is_first_sub = seg_start == 0;

                    render_ops += RenderOpCommon::MoveCursorPositionRelTo(
                        origin,
                        vp_col(0) + vp_row(rendered),
                    );
                    render_ops += RenderOpCommon::ApplyColors(Some(row_bg_style));
                    render_ops += RenderOpIR::PaintTextWithAttributes(
                        " ".repeat(pane_width).as_str().into(),
                        Some(row_bg_style),
                    );

                    if is_first_sub {
                        let line_num = line_idx + 1;
                        render_ops += RenderOpCommon::MoveCursorPositionRelTo(
                            origin,
                            vp_col(0) + vp_row(rendered),
                        );
                        render_ops += RenderOpCommon::ApplyColors(Some(row_ln_style));
                        let line_num_str =
                            format!("{:>width$}{GUTTER_GAP}", line_num, width = line_num_width);
                        render_ops += RenderOpIR::PaintTextWithAttributes(
                            line_num_str.as_str().into(),
                            Some(row_ln_style),
                        );
                    } else {
                        render_ops += RenderOpCommon::MoveCursorPositionRelTo(
                            origin,
                            vp_col(0) + vp_row(rendered),
                        );
                        render_ops += RenderOpCommon::ApplyColors(Some(row_ln_style));
                        render_ops += RenderOpIR::PaintTextWithAttributes(
                            " ".repeat(line_num_width + GUTTER_GAP.len())
                                .as_str()
                                .into(),
                            Some(row_bg_style),
                        );
                    }

                    render_ops += RenderOpCommon::MoveCursorPositionRelTo(
                        origin,
                        vp_col(content_start_col) + vp_row(rendered),
                    );
                    // Each interval is (start, end, bg_color, fg_override), in line-local bytes.
                    // A `Some` fg_override paints a fixed foreground (search matches); `None`
                    // defers to syntax colors via `ensure_readable_fg`. The overlays land in the
                    // order built above, so the later ones win.
                    intervals.clear();
                    intervals.push((seg_start, seg_end, content_bg, None));
                    for &(lo, hi, color, fg) in &overlays {
                        overlay_interval(
                            &mut intervals,
                            seg_start.max(lo),
                            seg_end.min(hi),
                            color,
                            fg,
                        );
                    }

                    for &(i_lo, i_hi, bg_color, fg_override) in &intervals {
                        if i_lo >= i_hi {
                            continue;
                        }
                        paint_line_segment(
                            &mut render_ops,
                            &data,
                            &colored_guard,
                            line_idx,
                            (i_lo, i_hi),
                            &state.theme,
                            bg_color,
                            fg_override,
                        );
                    }

                    rendered += 1;
                    if rendered >= visible_rows {
                        break 'rendered;
                    }
                    seg_start = seg_end;
                    if seg_start >= line.len() {
                        break;
                    }
                }
            }

            global_data.pipeline.push(ZOrder::Normal, render_ops);
        });
    }
}

fn first_src(line: &crate::tui::widgets::markdown::MdLine) -> Option<usize> {
    line.spans.iter().find_map(|span| span.src)
}

fn rendered_row_of(lines: &[crate::tui::widgets::markdown::MdLine], byte: usize) -> Option<usize> {
    lines
        .iter()
        .rposition(|line| first_src(line).is_some_and(|src| src <= byte))
}

impl FilePreviewComponent {
    /// Draws `key` as `view`, keeping the top of the window on the same text. A drag in
    /// progress is dropped, since it belongs to the view it began in.
    fn set_view(
        &mut self,
        state: &mut crate::tui::state::AppState,
        key: crate::loader::FileKey,
        view: crate::tui::panes::preview::PreviewView,
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::preview::PreviewView;
        let window = Window::FilePreview(key);
        self.cancel_drag(state);
        if view == PreviewView::Rendered {
            let width = state.pane_manager.window_page_width(&window);
            Self::layout_rendered(state, key, width);
        }
        let scroll = state.pane_manager.window_scroll(&window);
        let files = state.files.load();
        let data = files[key.0].data.read();
        let lines = state
            .previews
            .get(&key)
            .and_then(|preview| preview.rendered.as_ref())
            .map(|rendered| &rendered.lines[..]);
        let target = match (view, lines) {
            // Past the last line (End, or a scroll into the blank rows) stays on the last line.
            (PreviewView::Rendered, Some(lines)) => data
                .line_starts
                .get(scroll)
                .or_else(|| data.line_starts.last())
                .and_then(|&byte| rendered_row_of(lines, byte))
                .unwrap_or(0),
            (PreviewView::Source, Some(lines)) => lines
                .iter()
                .skip(scroll)
                .find_map(first_src)
                .or_else(|| lines.iter().rev().find_map(first_src))
                .map_or(0, |byte| data.line_of(byte)),
            (_, None) => 0,
        };
        // The default is left unset, so a preview holding nothing else can be dropped.
        let chosen = (view != PreviewView::default_for(&files[key.0].path)).then_some(view);
        drop(data);
        state.preview_mut(key).view = chosen;
        state.text_selection = None;
        state.pane_manager.set_window_scroll(&window, target);
        state.mark_session_dirty();
    }

    fn show_source(
        &mut self,
        state: &mut crate::tui::state::AppState,
        key: crate::loader::FileKey,
    ) {
        use crate::tui::panes::preview::PreviewView;
        if state.shows_markdown(key) {
            self.set_view(state, key, PreviewView::Source);
        }
    }

    fn layout_rendered(
        state: &mut crate::tui::state::AppState,
        key: crate::loader::FileKey,
        width: usize,
    ) -> usize {
        if width == 0 {
            return 0;
        }
        let files = Arc::clone(&state.files);
        let snapshot = files.load();
        let file = &snapshot[key.0];
        let data = file.data.read();
        let identity = format!("{}@{}", file.path, data.revision);
        let preview = state.previews.entry(key).or_default();
        crate::tui::widgets::markdown::Rendered::of(
            &mut preview.rendered,
            &identity,
            &data.content,
            &state.theme,
            width,
        )
        .len()
    }

    fn rendered_marks(
        data: &crate::loader::FileData,
        highlights: &crate::tui::file_highlights::FileHighlights,
    ) -> Vec<(usize, usize)> {
        let mut ranges = highlights.text_ranges();
        for range in &highlights.lines {
            let (first, last) = (range.first.saturating_sub(1), range.last.saturating_sub(1));
            if let Some(&start) = data.line_starts.get(first) {
                ranges.push((start, data.line_bounds(last).1));
            }
        }
        ranges
    }

    fn render_markdown(
        &mut self,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
        current_box: FlexBox,
        key: crate::loader::FileKey,
    ) {
        use crate::tui::pane_manager::Window;
        let origin = current_box.style_adjusted_bounds.origin_pos;
        let bounds = current_box.style_adjusted_bounds.bounds_size;
        let (rows, width) = (bounds.row_height.as_usize(), bounds.col_width.as_usize());
        if rows == 0 || width == 0 {
            return;
        }
        let state = &mut global_data.state;
        let window = Window::FilePreview(key);
        let line_count = Self::layout_rendered(state, key, width);
        let files = Arc::clone(&state.files);
        let snapshot = files.load();
        let file = &snapshot[key.0];
        let data = file.data.read();
        let marks = Self::rendered_marks(&data, state.highlights(key));
        state
            .pane_manager
            .set_window_scroll_max(&window, line_count);
        state.pane_manager.clamp_scroll(&window);
        let scroll = state.pane_manager.window_scroll(&window);
        self.markdown.set_geometry(origin, rows, width);

        let theme = &state.theme;
        let Some(source) = Self::source_of(&state.previews, key, &data, scroll) else {
            return;
        };
        let mut ops = RenderOpIRVec::new();
        crate::tui::panes::markdown_view::paint(
            &mut ops,
            &crate::tui::panes::markdown_view::Paint {
                origin,
                rows,
                width,
                scroll,
                lines: source.lines,
                fg: theme.ui.text,
                bg: theme.ui.background,
                selection: crate::tui::panes::markdown_view::MarkdownView::selected(
                    &state.text_selection,
                    &source,
                ),
                selection_bg: theme.ui.selection,
                highlights: &marks,
                highlight_bg: crate::tui::theme::marker_bg(theme),
            },
        );
        global_data.pipeline.push(ZOrder::Normal, ops);
    }

    /// Takes the mouse on the rendered text: a drag selects by word, and with Shift or Ctrl
    /// adds to or removes from the text marks. The marks are saved by the byte ranges the
    /// drag covers, so a view change keeps them.
    fn markdown_mouse(
        &mut self,
        state: &mut crate::tui::state::AppState,
        mouse: MouseInput,
        key: crate::loader::FileKey,
    ) -> bool {
        use crate::tui::pane_manager::Window;
        let scroll = state.pane_manager.window_scroll(&Window::FilePreview(key));
        // A file changed since the last frame has a stale layout until that frame: the offsets
        // of this press must name the text as it is now.
        let width = state
            .pane_manager
            .window_page_width(&Window::FilePreview(key));
        Self::layout_rendered(state, key, width);
        let files = Arc::clone(&state.files);
        let snapshot = files.load();
        let data = snapshot[key.0].data.read();
        let snapshot_marks = state.highlights(key).text_ranges();
        let Some(source) = Self::source_of(&state.previews, key, &data, scroll) else {
            return false;
        };
        let outcome = self.markdown.mouse(
            &mut state.text_selection,
            &source,
            &mouse,
            Some(&snapshot_marks),
        );
        if outcome.taken {
            state.drag.active = self.markdown.dragging();
        }
        if let Some(ranges) = outcome.edited {
            let marks = state
                .highlights(key)
                .text_after_drag(&ranges, &data.content);
            if marks != state.highlights(key).text {
                state.set_text_highlights(key, marks);
                state.mark_session_dirty();
            }
        }
        if let Some(text) = outcome.copied {
            crate::util::clipboard::copy(text);
        }
        outcome.taken
    }

    fn source_of<'a>(
        previews: &'a std::collections::HashMap<
            crate::loader::FileKey,
            crate::tui::panes::preview::PreviewState,
        >,
        key: crate::loader::FileKey,
        data: &'a crate::loader::FileData,
        scroll: usize,
    ) -> Option<crate::tui::panes::markdown_view::Source<'a>> {
        use crate::tui::pane_manager::Window;
        Some(crate::tui::panes::markdown_view::Source {
            window: Window::FilePreview(key),
            lines: &previews.get(&key)?.rendered.as_ref()?.lines,
            text: &data.content,
            scroll,
            revision: data.revision,
        })
    }
}

/// A line-local byte span painted over the background: start, end, background, fixed foreground.
type Overlay = (
    usize,
    usize,
    crate::tui::theme::Color,
    Option<crate::tui::theme::Color>,
);

/// The lines the text selection of a window spans, in file order.
#[derive(Clone, Copy)]
struct SelectedLines {
    first: usize,
    last: usize,
    /// The absolute bytes of a selection inside one line.
    within_line: Option<(usize, usize)>,
}

impl SelectedLines {
    /// Whether `line_idx` is selected end to end, as a line of a selection over several.
    fn covers_whole(self, line_idx: usize) -> bool {
        self.within_line.is_none() && (self.first..=self.last).contains(&line_idx)
    }

    /// The absolute bytes selected on `line_idx`, when the selection sits inside that line.
    fn bytes_in(self, line_idx: usize) -> Option<(usize, usize)> {
        self.within_line.filter(|_| self.first == line_idx)
    }
}

/// The lines selected in `window`, or `None` when the text selection is not a source
/// selection of that window.
fn selected_lines(
    state: &crate::tui::state::AppState,
    window: &crate::tui::pane_manager::Window,
    data: &crate::loader::FileData,
) -> Option<SelectedLines> {
    use crate::tui::selection::SelPoint;
    let selection = state
        .text_selection
        .as_ref()
        .filter(|selection| selection.window == *window)?;
    let (start, end) = match (selection.start, selection.end) {
        (SelPoint::Preview { offset: start }, SelPoint::Preview { offset: end }) => {
            (start.min(end), start.max(end))
        }
        _ => return None,
    };
    let (first, last) = (data.line_of(start), data.line_of(end));
    Some(SelectedLines {
        first,
        last,
        within_line: (first == last).then_some((start, end)),
    })
}

/// Pushes what `line` paints over its background: `ranges` in order (text marks, then
/// symbols), search matches, then `selected`.
fn line_overlays(
    overlays: &mut Vec<Overlay>,
    line: &str,
    line_idx: usize,
    line_byte_start: usize,
    ranges: &[(usize, usize, crate::tui::theme::Color)],
    search: Option<&crate::tui::state::TextSearch>,
    selected: Option<(usize, usize, crate::tui::theme::Color)>,
) {
    use crate::tui::theme::Color;
    let line_byte_end = line_byte_start + line.len();
    for &(start, end, color) in ranges {
        if end <= line_byte_start || start >= line_byte_end {
            continue;
        }
        overlays.push((
            start.max(line_byte_start) - line_byte_start,
            end.min(line_byte_end) - line_byte_start,
            color,
            None,
        ));
    }
    if let Some(search) = search {
        for found in search.regex.find_iter(line) {
            if found.start() >= found.end() {
                continue;
            }
            let is_current = search.current == Some((line_idx, found.start()));
            let (bg, fg) = if is_current {
                (SEARCH_CURRENT, SEARCH_CURRENT_FG)
            } else {
                (SEARCH_MATCH, SEARCH_MATCH_FG)
            };
            overlays.push((
                found.start(),
                found.end(),
                Color::Rgb(bg),
                Some(Color::Rgb(fg)),
            ));
        }
    }
    if let Some((lo, hi, color)) = selected {
        overlays.push((
            lo.saturating_sub(line_byte_start),
            hi.saturating_sub(line_byte_start),
            color,
            None,
        ));
    }
}

/// The gutter and text columns the painter wraps at, so mouse hits and jumps agree with it.
fn text_columns(pane_width: usize, total_lines: usize) -> (usize, usize) {
    let digits = total_lines.max(1).ilog10() as usize + 1;
    let gutter = digits + GUTTER_GAP.len();
    (gutter, pane_width.saturating_sub(gutter).max(1))
}

/// Scrolls the preview of `key` to show `ranges`, measured in rows at the painted width.
pub(crate) fn scroll_to_ranges(
    state: &mut crate::tui::state::AppState,
    key: crate::loader::FileKey,
    ranges: &[crate::tui::file_highlights::LineRange],
) {
    use crate::tui::pane_manager::Window;
    let window = Window::FilePreview(key);
    let page_size = state.pane_manager.window_page_size(&window);
    let page_width = state.pane_manager.window_page_width(&window);
    if state.shows_markdown(key) {
        let files = state.files.load();
        let byte = ranges.first().and_then(|range| {
            let data = files[key.0].data.read();
            data.line_starts.get(range.first.saturating_sub(1)).copied()
        });
        FilePreviewComponent::layout_rendered(state, key, page_width);
        let row = byte.and_then(|byte| {
            let lines = &state.previews.get(&key)?.rendered.as_ref()?.lines;
            rendered_row_of(lines, byte)
        });
        state
            .pane_manager
            .set_window_scroll(&window, row.unwrap_or(0).saturating_sub(page_size / 5));
        state.pane_manager.clamp_scroll(&window);
        return;
    }
    let target = {
        let files = state.files.load();
        let data = files[key.0].data.read();
        let (_, width) = text_columns(page_width, data.line_starts.len());
        wrapped_ranges_scroll(
            |i| line_segments(data.line(i), width).len(),
            ranges,
            page_size,
        )
    };
    state.pane_manager.set_window_scroll(&window, target);
    state.pane_manager.clamp_scroll(&window);
}

/// The first line to show for `ranges`: their whole span if its rows fit the page, else the first.
fn wrapped_ranges_scroll(
    rows: impl Fn(usize) -> usize,
    ranges: &[crate::tui::file_highlights::LineRange],
    page_size: usize,
) -> usize {
    let Some(first) = ranges.first() else {
        return 0;
    };
    let (first_lo, first_hi) = (first.first, first.last);
    let lo = ranges
        .iter()
        .map(|range| range.first)
        .min()
        .unwrap_or(first_lo);
    let hi = ranges
        .iter()
        .map(|range| range.last)
        .max()
        .unwrap_or(first_hi);
    let span: usize = (lo.saturating_sub(1)..hi).map(&rows).sum();
    if span <= page_size {
        wrapped_block_scroll(rows, lo, hi, page_size)
    } else {
        wrapped_block_scroll(rows, first_lo, first_hi, page_size)
    }
}

/// The first line to show so that lines `lo..=hi` (1-indexed) sit centred on a page of
/// `page_size` screen rows, a fifth from the top when they do not fit; `rows(i)` is how
/// many rows line `i` (0-indexed) wraps to. The block is placed by rows, not by lines, so
/// long lines above it cannot push it off the page.
fn wrapped_block_scroll(
    rows: impl Fn(usize) -> usize,
    lo: usize,
    hi: usize,
    page_size: usize,
) -> usize {
    let first = lo.saturating_sub(1);
    let block: usize = (first..hi).map(&rows).sum();
    let mut above = if block <= page_size {
        (page_size - block) / 2
    } else {
        page_size / 5
    };
    let mut scroll = first;
    while scroll > 0 && rows(scroll - 1) <= above {
        above -= rows(scroll - 1);
        scroll -= 1;
    }
    scroll
}

/// The number of lines of the file `key`. The preview's scroll extent is not one: it
/// counts the blank rows after the file (see `pane_manager::scroll_extent`).
pub(crate) fn line_count(
    state: &crate::tui::state::AppState,
    key: crate::loader::FileKey,
) -> usize {
    state.files.load()[key.0].data.read().line_starts.len()
}

/// Merge `lo..=hi` with `snapshot`, combining overlapping or adjacent ranges.
fn union_ranges(
    snapshot: &[crate::tui::file_highlights::LineRange],
    lo: usize,
    hi: usize,
) -> Vec<crate::tui::file_highlights::LineRange> {
    debug_assert!(lo <= hi, "range must be well-formed (lo <= hi)");
    let mut ranges = snapshot.to_vec();
    ranges.push((lo, hi).into());
    ranges.sort_by_key(|range| range.first);
    let mut merged: Vec<crate::tui::file_highlights::LineRange> = Vec::new();
    for &range in &ranges {
        if let Some(last) = merged.last_mut()
            && range.first <= last.last.saturating_add(1)
        {
            last.last = last.last.max(range.last);
            continue;
        }
        merged.push(range);
    }
    merged
}

/// Remove `lo..=hi` from `snapshot`, splitting partially overlapped ranges.
fn subtract_ranges(
    snapshot: &[crate::tui::file_highlights::LineRange],
    lo: usize,
    hi: usize,
) -> Vec<crate::tui::file_highlights::LineRange> {
    debug_assert!(lo <= hi, "range must be well-formed (lo <= hi)");
    let mut result = Vec::new();
    for &crate::tui::file_highlights::LineRange {
        first: r_lo,
        last: r_hi,
    } in snapshot
    {
        if r_hi < lo || r_lo > hi {
            result.push((r_lo, r_hi).into());
        } else if lo <= r_lo && hi >= r_hi {
            // fully covered, drop
        } else if lo <= r_lo && hi < r_hi {
            result.push((hi + 1, r_hi).into());
        } else if lo > r_lo && hi >= r_hi {
            result.push((r_lo, lo - 1).into());
        } else {
            // splits
            result.push((r_lo, lo - 1).into());
            result.push((hi + 1, r_hi).into());
        }
    }
    result
}

impl FilePreviewComponent {
    pub(crate) fn render_title_row(
        &self,
        ops: &mut RenderOpIRVec,
        pane_box: &FlexBox,
        focused: bool,
        state: &mut crate::tui::state::AppState,
    ) -> usize {
        use crate::tui::panes::preview::PreviewInput;
        use crate::tui::state::SearchDirection;
        let theme = &state.theme;
        let input = self
            .file_key(state)
            .and_then(|key| state.previews.get_mut(&key))
            .and_then(|p| p.input.as_mut());
        if let Some(input) = input {
            let prompt = match input {
                PreviewInput::Search(_, SearchDirection::Forward) => "/",
                PreviewInput::Search(_, SearchDirection::Backward) => "?",
            };
            crate::tui::widgets::title_row::render_input_title(
                ops,
                pane_box,
                input.line_mut(),
                prompt,
                focused,
                crate::tui::widgets::title_row::BarColors::in_pane(focused, theme),
                crate::tui::widgets::title_row::half_height(pane_box),
            )
        } else {
            let (title, removed) = self
                .file_key(state)
                .map(|key| Self::title_text_render(state, key))
                .unwrap_or_else(|| (String::new(), false));
            crate::tui::widgets::title_row::render_pane_title(
                ops, pane_box, &title, removed, theme, focused,
            );
            1
        }
    }
}

#[allow(clippy::too_many_arguments)] // cohesive per-line paint context; single call site
fn paint_line_segment(
    render_ops: &mut RenderOpIRVec,
    data: &crate::loader::FileData,
    colored_guard: &[crate::highlight::ColoredLine],
    line_idx: usize,
    (seg_start_byte, seg_end_byte): (usize, usize),
    theme: &crate::tui::theme::HelixTheme,
    pane_bg: crate::tui::theme::Color,
    fg_override: Option<crate::tui::theme::Color>,
) {
    if seg_start_byte >= seg_end_byte {
        return;
    }
    let line_content = data.line(line_idx);
    // An offset can outlive the content it was computed against: a highlight of a file an
    // external editor just rewrote reaches this frame still holding the old bytes. Clamping to
    // the line's length is not enough, a stale offset can land inside a character.
    let seg_start_byte = line_content.floor_char_boundary(seg_start_byte);
    let seg_end_byte = line_content.ceil_char_boundary(seg_end_byte);
    if seg_start_byte >= seg_end_byte {
        return;
    }
    let default_fg = theme.ui.text;

    // A fixed foreground (search matches) paints the whole segment as one run, ignoring syntax
    // spans and the `ensure_readable_fg` auto-contrast so the match text color is uniform.
    if let Some(fg_rgb) = fg_override {
        let text = &line_content[seg_start_byte..seg_end_byte];
        let style = fg_rgb.on(pane_bg);
        *render_ops += RenderOpCommon::ApplyColors(Some(style));
        *render_ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
        return;
    }

    if let Some(spans) = colored_guard.get(line_idx) {
        for span in spans {
            let overlap_start = line_content.floor_char_boundary(span.start.max(seg_start_byte));
            let overlap_end = line_content.ceil_char_boundary(span.end.min(seg_end_byte));
            if overlap_start >= overlap_end {
                continue;
            }
            let text = &line_content[overlap_start..overlap_end];
            let fg_rgb = theme.token_color(span.kind).unwrap_or(default_fg);
            let fg_rgb = crate::tui::widgets::contrast::ensure_readable_fg(fg_rgb, pane_bg);
            let style = fg_rgb.on(pane_bg);
            *render_ops += RenderOpCommon::ApplyColors(Some(style));
            *render_ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
        }
        return;
    }

    let text = &line_content[seg_start_byte..seg_end_byte];
    let fg_rgb = crate::tui::widgets::contrast::ensure_readable_fg(default_fg, pane_bg);
    let style = fg_rgb.on(pane_bg);
    *render_ops += RenderOpCommon::ApplyColors(Some(style));
    *render_ops += RenderOpIR::PaintTextWithAttributes(text.into(), Some(style));
}

/// Where the sub-row starting at the byte offset `start` of `line` ends: `width` cells on,
/// by bytes on an ASCII line and by whole graphemes of that many display columns
/// otherwise, clamped to the line. The caller
/// passes the answer to `line.is_ascii()`, which is linear in the line and so must not be
/// asked once per sub-row of a long one.
fn segment_end(line: &str, start: usize, width: usize, line_is_ascii: bool) -> usize {
    if line_is_ascii {
        (start + width).min(line.len())
    } else {
        crate::tui::widgets::text_layout::fit_end(line, start, width)
    }
}

/// The byte ranges a line is painted in, one per screen row, at `width` display columns.
fn line_segments(line: &str, width: usize) -> Vec<(usize, usize)> {
    let line_is_ascii = line.is_ascii();
    let mut segments = Vec::new();
    let mut start = 0;
    loop {
        let end = segment_end(line, start, width, line_is_ascii);
        segments.push((start, end));
        if end >= line.len() {
            return segments;
        }
        start = end;
    }
}

/// Repaints `o_lo..o_hi` in `intervals` with `color`, splitting partially
/// overlapped pieces. No-op when the range is empty.
fn overlay_interval(
    intervals: &mut Vec<(
        usize,
        usize,
        crate::tui::theme::Color,
        Option<crate::tui::theme::Color>,
    )>,
    o_lo: usize,
    o_hi: usize,
    color: crate::tui::theme::Color,
    fg: Option<crate::tui::theme::Color>,
) {
    if o_lo >= o_hi {
        return;
    }
    let mut result = Vec::with_capacity(intervals.len() + 2);
    for &(i_lo, i_hi, i_color, i_fg) in intervals.iter() {
        if i_hi <= o_lo || i_lo >= o_hi {
            result.push((i_lo, i_hi, i_color, i_fg));
        } else {
            if i_lo < o_lo {
                result.push((i_lo, o_lo, i_color, i_fg));
            }
            let lo = i_lo.max(o_lo);
            let hi = i_hi.min(o_hi);
            if lo < hi {
                result.push((lo, hi, color, fg));
            }
            if i_hi > o_hi {
                result.push((o_hi, i_hi, i_color, i_fg));
            }
        }
    }
    *intervals = result;
}

/// The state of one previewed file, kept in `AppState::previews`.
#[derive(Clone, Default)]
pub struct PreviewState {
    /// Regex search (vim-style `/` `?` `n` `N`), never saved; dropped when the window closes.
    pub search: Option<crate::tui::state::TextSearch>,
    /// The input open in the title bar; dropped when the window closes.
    pub input: Option<PreviewInput>,
    /// Saved by path; kept on close.
    pub highlights: crate::tui::file_highlights::FileHighlights,
    /// How the file is drawn once the reader has chosen; until then
    /// [`PreviewView::default_for`] decides.
    pub view: Option<PreviewView>,
    /// A markdown file laid out for the rendered view, kept with the file rather than the pane
    /// slot so a window moved to another slot is not laid out again.
    pub(crate) rendered: Option<crate::tui::widgets::markdown::Rendered>,
    /// The last search error and when it was set, shown in the title bar for a few
    /// seconds; dropped when the window closes.
    pub error: Option<(String, std::time::Instant)>,
}

impl PreviewState {
    pub(crate) fn is_empty(&self) -> bool {
        self.search.is_none()
            && self.input.is_none()
            && self.highlights.is_empty()
            && self.view.is_none()
            && self.error.is_none()
            && self.rendered.is_none()
    }
}

/// How a file preview draws its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewView {
    Source,
    Rendered,
}

impl PreviewView {
    pub fn is_markdown_path(path: &camino::Utf8Path) -> bool {
        path.extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
        })
    }

    pub fn default_for(path: &camino::Utf8Path) -> Self {
        if Self::is_markdown_path(path) {
            Self::Rendered
        } else {
            Self::Source
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Source => Self::Rendered,
            Self::Rendered => Self::Source,
        }
    }
}

/// The input open in a file preview's title bar: the `/` `?` search.
#[derive(Clone)]
pub enum PreviewInput {
    /// Prefilled with the file's active pattern; the direction is the key that opened it.
    Search(
        crate::tui::widgets::input_line::InputLine,
        crate::tui::state::SearchDirection,
    ),
}

impl PreviewInput {
    pub fn line(&self) -> &crate::tui::widgets::input_line::InputLine {
        match self {
            Self::Search(line, _) => line,
        }
    }

    pub fn line_mut(&mut self) -> &mut crate::tui::widgets::input_line::InputLine {
        match self {
            Self::Search(line, _) => line,
        }
    }
}

#[cfg(test)]
mod segment_tests {
    use super::*;
    use crate::tui::theme::Color;

    const LINES: [&str; 7] = [
        "plain ascii line",
        "héllo wörld ünicode",
        "日本語のテキストです",
        "e\u{301} combining accent",
        "👨‍👩‍👧‍👦 family emoji and more",
        "",
        "x",
    ];

    #[test]
    fn segments_partition_the_line_and_never_split_a_char() {
        for line in LINES {
            for width in [1, 2, 3, 5, 7, 80] {
                let segments = line_segments(line, width);
                assert_eq!(
                    segments.first().map(|s| s.0),
                    Some(0),
                    "{line:?} at {width}"
                );
                assert_eq!(
                    segments.last().map(|s| s.1),
                    Some(line.len()),
                    "{line:?} at {width}"
                );
                for window in segments.windows(2) {
                    assert_eq!(window[0].1, window[1].0, "{line:?} at {width}: a gap");
                }
                for &(start, end) in &segments {
                    assert!(
                        start <= end,
                        "{line:?} at {width}: {start}..{end} is backwards"
                    );
                    assert!(
                        start < end || line.is_empty(),
                        "{line:?} at {width}: {start}..{end} is empty"
                    );
                    assert!(line.is_char_boundary(start), "{line:?} at {width}: {start}");
                    assert!(line.is_char_boundary(end), "{line:?} at {width}: {end}");
                }
            }
        }
    }

    /// A row never holds more display columns than the pane gives it, wide chars or not.
    #[test]
    fn segments_fit_the_columns_they_are_painted_in() {
        use crate::tui::widgets::text_layout::display_width;
        for line in LINES {
            for width in [2, 3, 5, 7, 80] {
                for &(start, end) in &line_segments(line, width) {
                    assert!(
                        display_width(&line[start..end]) <= width,
                        "{line:?} at {width}: {start}..{end}"
                    );
                }
            }
        }
        // 5 wide chars are 10 columns: 3 rows at 4 columns, never 2 chars + 1 column.
        assert_eq!(
            line_segments("日本語のテ", 4),
            vec![(0, 6), (6, 12), (12, 15)]
        );
    }

    #[test]
    fn a_char_wider_than_the_pane_is_painted_alone() {
        assert_eq!(line_segments("日本", 1), vec![(0, 3), (3, 6)]);
    }

    #[test]
    fn a_width_past_the_line_paints_it_in_one_segment() {
        for line in LINES {
            assert_eq!(line_segments(line, 200), vec![(0, line.len())], "{line:?}");
        }
    }

    #[test]
    fn a_segment_of_a_multibyte_line_holds_whole_chars() {
        let line = "héllo wörld";
        for &(start, end) in &line_segments(line, 3) {
            let text = &line[start..end];
            assert!(
                !text.is_empty() || line.is_empty(),
                "{start}..{end} of {line:?} is empty"
            );
            // a split char would have made the slice panic above; this pins the widths
            assert!(
                line[start..end].chars().count() <= 3,
                "{line:?}: {start}..{end}"
            );
        }
    }

    #[test]
    fn an_overlay_splits_the_segment_it_lands_in() {
        let marked = Color::from_u8(1, 2, 3);
        let plain = Color::from_u8(0, 0, 0);
        let mut intervals = vec![(4, 9, plain, None)];
        overlay_interval(&mut intervals, 6, 20, marked, None);
        assert_eq!(intervals, vec![(4, 6, plain, None), (6, 9, marked, None)]);
    }

    #[test]
    fn an_overlay_that_misses_the_segment_leaves_it_alone() {
        let marked = Color::from_u8(1, 2, 3);
        let plain = Color::from_u8(0, 0, 0);
        let mut intervals = vec![(0, 4, plain, None)];
        overlay_interval(&mut intervals, 4, 9, marked, None);
        assert_eq!(intervals, vec![(0, 4, plain, None)]);
    }

    #[test]
    fn a_later_overlay_wins_over_an_earlier_one() {
        let symbol = Color::from_u8(1, 2, 3);
        let search = Color::from_u8(4, 5, 6);
        let plain = Color::from_u8(0, 0, 0);
        let mut intervals = vec![(0, 10, plain, None)];
        overlay_interval(&mut intervals, 2, 8, symbol, None);
        overlay_interval(&mut intervals, 4, 6, search, Some(search));
        assert_eq!(
            intervals,
            vec![
                (0, 2, plain, None),
                (2, 4, symbol, None),
                (4, 6, search, Some(search)),
                (6, 8, symbol, None),
                (8, 10, plain, None),
            ]
        );
    }
}
#[cfg(test)]
mod paint_tests {
    use super::*;
    use crate::tui::theme::Color;

    fn data(content: &str) -> crate::loader::FileData {
        let mut line_starts = vec![0usize];
        for (i, &byte) in content.as_bytes().iter().enumerate() {
            if byte == b'\n' && i + 1 < content.len() {
                line_starts.push(i + 1);
            }
        }
        crate::loader::FileData {
            content: content.to_string(),
            line_starts,
            revision: 0,
        }
    }

    #[test]
    fn a_multibyte_segment_paints_whole_chars_and_their_text() {
        let file = data("héllo wörld ünicode");
        let theme = crate::tui::theme::HelixTheme::bundled_default();
        let mut ops = RenderOpIRVec::new();
        // the segments the render loop cuts at width 5, painted one after the other
        let line = file.line(0);
        let line_is_ascii = line.is_ascii();
        let mut start = 0usize;
        while start < line.len() {
            let end = segment_end(line, start, 5, line_is_ascii);
            paint_line_segment(
                &mut ops,
                &file,
                &[],
                0,
                (start, end),
                &theme,
                Color::from_u8(0, 0, 0),
                None,
            );
            start = end;
        }
        let text = crate::tui::widgets::test_support::painted_texts(&ops).concat();
        assert_eq!(text, "héllo wörld ünicode");
    }

    #[test]
    fn a_search_match_paints_its_text_in_one_run() {
        let file = data("fn main() { target(); }");
        let theme = crate::tui::theme::HelixTheme::bundled_default();
        let mut ops = RenderOpIRVec::new();
        let before = "fn main() { ".len();
        paint_line_segment(
            &mut ops,
            &file,
            &[],
            0,
            (0, before),
            &theme,
            Color::from_u8(0, 0, 0),
            None,
        );
        paint_line_segment(
            &mut ops,
            &file,
            &[],
            0,
            (before, before + "target".len()),
            &theme,
            Color::from_u8(0, 0, 0),
            Some(Color::from_u8(255, 255, 0)),
        );
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops).concat(),
            "fn main() { target"
        );
        // the match is one run, the plain text another
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops).len(),
            2
        );
    }

    #[test]
    fn an_empty_segment_paints_nothing() {
        let file = data("some text");
        let theme = crate::tui::theme::HelixTheme::bundled_default();
        let mut ops = RenderOpIRVec::new();
        paint_line_segment(
            &mut ops,
            &file,
            &[],
            0,
            (3, 3),
            &theme,
            Color::from_u8(0, 0, 0),
            None,
        );
        assert!(ops.list.is_empty());
    }

    /// A highlight computed against an older content of the line reaches the frame holding
    /// offsets that no longer name character boundaries. Painting has to cut at one rather
    /// than panic: this is what an external edit does to a highlighted file, and 1..2 are
    /// both inside the three bytes of an em dash.
    #[test]
    fn an_offset_inside_a_character_paints_rather_than_panicking() {
        use crate::highlight::TokenKind;
        let file = data("— dash");
        let theme = crate::tui::theme::HelixTheme::bundled_default();

        let mut ops = RenderOpIRVec::new();
        paint_line_segment(
            &mut ops,
            &file,
            &[],
            0,
            (0, 1),
            &theme,
            Color::from_u8(0, 0, 0),
            None,
        );
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops).concat(),
            "—"
        );

        let mut ops = RenderOpIRVec::new();
        paint_line_segment(
            &mut ops,
            &file,
            &[],
            0,
            (1, 2),
            &theme,
            Color::from_u8(0, 0, 0),
            None,
        );
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops).concat(),
            "—"
        );

        // a search match, which paints its segment as one fixed-foreground run
        let mut ops = RenderOpIRVec::new();
        paint_line_segment(
            &mut ops,
            &file,
            &[],
            0,
            (0, 1),
            &theme,
            Color::from_u8(0, 0, 0),
            Some(Color::from_u8(255, 255, 0)),
        );
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops).concat(),
            "—"
        );

        // a syntax span whose offsets came from the server for an older content
        let spans = [vec![crate::highlight::ColoredSpan {
            start: 1,
            end: 2,
            kind: TokenKind::Keyword,
        }]];
        let mut ops = RenderOpIRVec::new();
        paint_line_segment(
            &mut ops,
            &file,
            &spans,
            0,
            (0, file.content.len()),
            &theme,
            Color::from_u8(0, 0, 0),
            None,
        );
        assert_eq!(
            crate::tui::widgets::test_support::painted_texts(&ops).concat(),
            "—"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pane_manager::Side;

    /// A match is centred by screen rows: wrapped lines above it take their full height.
    #[test]
    fn wrapped_block_scroll_centres_by_rows() {
        assert_eq!(wrapped_block_scroll(|_| 3, 50, 50, 21), 46);
        assert_eq!(wrapped_block_scroll(|_| 1, 50, 50, 21), 39);
        assert_eq!(wrapped_block_scroll(|_| 1, 2, 2, 21), 0);
        // The block is the whole page: it starts at the top.
        assert_eq!(wrapped_block_scroll(|_| 1, 30, 49, 20), 29);
        // A block taller than the page starts a fifth down.
        assert_eq!(wrapped_block_scroll(|_| 1, 30, 129, 20), 25);
        // The first line cannot scroll above 0.
        assert_eq!(wrapped_block_scroll(|_| 1, 1, 100, 20), 0);
    }

    /// Several ranges are shown together when their rows fit the page, else the first.
    #[test]
    fn wrapped_ranges_scroll_picks_the_block_by_rows() {
        assert_eq!(wrapped_ranges_scroll(|_| 1, &[], 20), 0);
        assert_eq!(wrapped_ranges_scroll(|_| 1, &[(30, 39).into()], 20), 24);
        assert_eq!(
            wrapped_ranges_scroll(|_| 1, &[(30, 32).into(), (40, 41).into()], 20),
            25
        );
        assert_eq!(
            wrapped_ranges_scroll(|_| 1, &[(30, 32).into(), (300, 301).into()], 20),
            21
        );
        // 2-row lines: 30-41 span 24 rows, more than the page, so the first range is centred.
        assert_eq!(
            wrapped_ranges_scroll(|_| 2, &[(30, 32).into(), (40, 41).into()], 20),
            26
        );
    }

    /// The gutter is as wide as the largest line number, plus the gap.
    #[test]
    fn text_columns_fit_the_largest_line_number() {
        let gap = GUTTER_GAP.len();
        assert_eq!(text_columns(80, 0), (1 + gap, 80 - 1 - gap));
        assert_eq!(text_columns(80, 9).0, 1 + gap);
        assert_eq!(text_columns(80, 10).0, 2 + gap);
        assert_eq!(text_columns(80, 999).0, 3 + gap);
        assert_eq!(text_columns(80, 1000).0, 4 + gap);
        assert_eq!(text_columns(2, 1000).1, 1);
    }

    /// A preview of `rel` under a temp root, highlighted on lines 3-5 and 9.
    fn highlighted_preview(
        rel: &str,
    ) -> (
        tempfile::TempDir,
        FilePreviewComponent,
        crate::tui::state::AppState,
    ) {
        use crate::tui::pane_manager::Window;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "one\n").unwrap();
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();
        let file =
            crate::loader::LoadedFile::load(camino::Utf8PathBuf::from_path_buf(path).unwrap())
                .unwrap();
        let mut state = crate::tui::state::AppState::for_test_with_files(vec![file], root);
        let key = crate::loader::FileKey(0);
        state
            .pane_manager
            .push_window(Window::FilePreview(key), Side::After);
        state.preview_mut(key).highlights.lines = vec![(3, 5).into(), (9, 9).into()];
        let component = FilePreviewComponent::new(crate::tui::pane_component::pane_id(0));
        (dir, component, state)
    }

    /// The title is ` <path>  [3-5, 9] `; a click lands on the range whose text is under it.
    fn assert_title_ranges(rel: &str, removed: bool, prefix_width: usize) {
        let (_dir, component, state) = highlighted_preview(rel);
        if removed {
            state.files.load()[0]
                .removed
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let at = |col| component.range_at_title_col(&state, col, 200);
        assert_eq!(at(prefix_width), Some((3, 5)), "{rel}: the 3 of 3-5");
        assert_eq!(at(prefix_width + 2), Some((3, 5)), "{rel}: the 5 of 3-5");
        assert_eq!(at(prefix_width + 5), Some((9, 9)), "{rel}: the 9");
        assert_eq!(at(prefix_width - 1), None, "{rel}: the bracket");
        assert_eq!(at(prefix_width + 3), None, "{rel}: the comma");
    }

    /// A click on a wrapped line of wide chars lands on the char whose columns it hits: the
    /// rows are cut where the painter cuts them, at display columns.
    #[test]
    fn a_click_on_wide_text_lands_on_the_char_under_it() {
        use crate::tui::pane_manager::Window;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.txt");
        std::fs::write(&path, "日本語のテキスト\nab\n").unwrap();
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();
        let file =
            crate::loader::LoadedFile::load(camino::Utf8PathBuf::from_path_buf(path).unwrap())
                .unwrap();
        let mut state = crate::tui::state::AppState::for_test_with_files(vec![file], root);
        let key = crate::loader::FileKey(0);
        state
            .pane_manager
            .push_window(Window::FilePreview(key), Side::After);
        let mut component = FilePreviewComponent::new(crate::tui::pane_component::pane_id(0));
        // A one-digit gutter and a gap, then 6 columns: 3 wide chars a row.
        let content_start = 1 + GUTTER_GAP.len();
        component.content_col_count = content_start + 6;
        component.content_row_count = 10;
        let snapshot = state.files.load();
        let data = snapshot[0].data.read();
        let at = |row, col| {
            let (line, char_idx, byte) =
                component.screen_pos_to_line_char(&state, row, col + content_start, key, &data);
            (line, char_idx, byte)
        };
        // Row 0 holds 日本語, row 1 のテキ, row 2 スト; each char is 3 bytes, 2 columns.
        assert_eq!(at(0, 0), (0, 0, 0));
        assert_eq!(at(0, 3), (0, 1, 3));
        assert_eq!(at(1, 2), (0, 4, 12));
        assert_eq!(at(1, 3), (0, 4, 12), "the second column of a wide char");
        assert_eq!(at(2, 0), (0, 6, 18));
        // The next line starts on the row after the last one of the wrapped line.
        assert_eq!(at(3, 1), (1, 1, 26));
    }

    /// A wide char that does not fit leaves the last column of a row unfilled: a click there
    /// stays on that row's last char, it does not land on the next row's first.
    #[test]
    fn a_click_past_the_end_of_a_wrapped_row_stays_on_the_row() {
        use crate::tui::pane_manager::Window;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gap.txt");
        std::fs::write(&path, "abcdあい\n").unwrap();
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();
        let file =
            crate::loader::LoadedFile::load(camino::Utf8PathBuf::from_path_buf(path).unwrap())
                .unwrap();
        let mut state = crate::tui::state::AppState::for_test_with_files(vec![file], root);
        let key = crate::loader::FileKey(0);
        state
            .pane_manager
            .push_window(Window::FilePreview(key), Side::After);
        let mut component = FilePreviewComponent::new(crate::tui::pane_component::pane_id(0));
        let content_start = 1 + GUTTER_GAP.len();
        component.content_col_count = content_start + 5;
        component.content_row_count = 10;
        let snapshot = state.files.load();
        let data = snapshot[0].data.read();
        let at = |row, col| {
            component.screen_pos_to_line_char(&state, row, col + content_start, key, &data)
        };
        // Row 0 holds `abcd` and a gap in column 4; row 1 holds あい.
        assert_eq!(at(0, 3), (0, 3, 3));
        assert_eq!(at(0, 4), (0, 3, 3), "the gap");
        assert_eq!(at(0, 9), (0, 3, 3), "far past the row");
        assert_eq!(at(1, 0), (0, 4, 4));
    }

    #[test]
    fn a_title_click_finds_the_range_when_the_path_holds_a_bracket() {
        // " app/[id]/page.tsx  [" is 21 wide.
        assert_title_ranges("app/[id]/page.tsx", false, 21);
    }

    #[test]
    fn a_title_click_finds_the_range_when_the_path_is_not_ascii() {
        // " café/ü.rs  [" is 13 columns wide, 15 bytes.
        assert_title_ranges("café/ü.rs", false, 13);
    }

    /// While the title shows a search error or the search input is open, no range is under a
    /// click: the ranges are not painted.
    #[test]
    fn a_title_click_finds_no_range_while_the_title_shows_something_else() {
        use crate::tui::panes::preview::PreviewInput;
        use crate::tui::state::SearchDirection;
        use crate::tui::widgets::input_line::InputLine;
        let (_dir, component, mut state) = highlighted_preview("src/main.rs");
        let key = crate::loader::FileKey(0);
        // " src/main.rs  [" is 15 wide; the 3 of 3-5 is under column 15.
        assert_eq!(component.range_at_title_col(&state, 15, 200), Some((3, 5)));
        state.preview_mut(key).error = Some(("no match".to_string(), std::time::Instant::now()));
        assert_eq!(component.range_at_title_col(&state, 15, 200), None, "error");
        state.preview_mut(key).error = Some((
            "old".to_string(),
            std::time::Instant::now() - ERROR_SHOWN_FOR - Duration::from_secs(1),
        ));
        assert_eq!(component.range_at_title_col(&state, 15, 200), Some((3, 5)));
        state.preview_mut(key).error = None;
        state.preview_mut(key).input = Some(PreviewInput::Search(
            InputLine::new(),
            SearchDirection::Forward,
        ));
        assert_eq!(component.range_at_title_col(&state, 15, 200), None, "input");
    }

    #[test]
    fn a_title_click_finds_the_range_of_a_deleted_file() {
        // " [deleted] src/main.rs  [" is 25 wide.
        assert_title_ranges("src/main.rs", true, 25);
    }

    /// The title a pane slot shows, as `render_title_row` finds it when no input is open.
    fn slot_title(
        component: &FilePreviewComponent,
        state: &crate::tui::state::AppState,
    ) -> Option<String> {
        component
            .file_key(state)
            .map(|key| FilePreviewComponent::title_text_render(state, key).0)
    }

    /// A search error belongs to the file it was typed in: after a window is pushed in
    /// front, the slot shows the new file's name and the error moves with its file.
    #[test]
    fn a_search_error_stays_with_its_file_when_the_stack_moves() {
        use crate::loader::FileKey;
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::preview::PreviewInput;
        use crate::tui::state::SearchDirection;
        use crate::tui::widgets::input_line::InputLine;
        let dir = tempfile::tempdir().unwrap();
        let files = ["a.txt", "b.txt"].map(|name| {
            let path = dir.path().join(name);
            std::fs::write(&path, "one\ntwo\n").unwrap();
            crate::loader::LoadedFile::load(camino::Utf8PathBuf::from_path_buf(path).unwrap())
                .unwrap()
        });
        let mut state = crate::tui::state::AppState::for_test_with_files(
            files.to_vec(),
            camino::Utf8PathBuf::from("/tmp/nowhere"),
        );
        let (a, b) = (FileKey(0), FileKey(1));
        state
            .pane_manager
            .push_window(Window::FilePreview(a), Side::After);
        let mut first_slot = FilePreviewComponent::new(crate::tui::pane_component::pane_id(0));
        let second_slot = FilePreviewComponent::new(crate::tui::pane_component::pane_id(1));

        state.set_input(
            a,
            Some(PreviewInput::Search(
                InputLine::with_text("("),
                SearchDirection::Forward,
            )),
        );
        first_slot.commit_search(&mut state, a);
        state.set_input(a, None);
        let error = slot_title(&first_slot, &state).unwrap();
        assert!(error.starts_with("bad regex"), "{error}");

        state
            .pane_manager
            .push_window(Window::FilePreview(b), Side::After);
        let title = slot_title(&first_slot, &state).unwrap();
        assert!(title.ends_with("b.txt"), "{title}");
        assert_eq!(slot_title(&second_slot, &state), Some(error));

        crate::tui::focus::close_window(&mut state, Window::FilePreview(a));
        assert!(
            !state.previews.contains_key(&a),
            "closing the window drops the error"
        );
    }

    #[test]
    fn clicks_count_only_while_they_repeat_on_one_cell_in_time() {
        let mut clicks = ClickTracker::default();
        let cell = vp_col(3) + vp_row(4);
        let other = vp_col(4) + vp_row(4);
        let start = Instant::now();
        assert_eq!(clicks.register(cell, start), 1);
        assert_eq!(clicks.register(cell, start + Duration::from_millis(100)), 2);
        assert_eq!(clicks.register(cell, start + Duration::from_millis(200)), 3);
        assert_eq!(
            clicks.register(other, start + Duration::from_millis(250)),
            1
        );
        assert_eq!(
            clicks.register(other, start + Duration::from_millis(700)),
            1
        );
        clicks.clear();
        assert_eq!(
            clicks.register(other, start + Duration::from_millis(710)),
            1
        );
    }

    /// A preview of `lines` lines on a page of `page_size` rows, scrolled with `End`.
    fn scroll_to_end(lines: usize, page_size: usize) -> (usize, usize) {
        use crate::tui::pane_manager::{PaneManager, Window};
        let window = Window::FilePreview(crate::loader::FileKey(0));
        let mut manager = PaneManager::new();
        manager.push_window(window, Side::After);
        manager.set_window_page_size(&window, page_size);
        manager.set_window_scroll_max(
            &window,
            crate::tui::pane_manager::scroll_extent(lines, page_size),
        );
        let end = InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::End),
        });
        manager.scroll_for_input(&window, &end);
        (
            manager.window_scroll(&window),
            manager.window_scroll_state(&window).scroll_max,
        )
    }

    #[test]
    fn end_brings_the_last_line_to_the_top_of_the_pane() {
        assert_eq!(scroll_to_end(40, 11).0, 39);
    }

    #[test]
    fn a_file_that_fits_the_page_does_not_scroll() {
        assert_eq!(scroll_to_end(5, 11).0, 0);
    }

    #[test]
    fn the_thumb_reaches_the_bottom_of_the_track_at_the_last_line() {
        use crate::tui::widgets::scrollbar::Scroll;
        let (scroll, scroll_max) = scroll_to_end(40, 11);
        let track = 11;
        let scroll = Scroll {
            offset: scroll,
            page_size: 11,
            scroll_max,
        };
        let thumb = scroll.thumb_size(track);
        assert_eq!(scroll.thumb_position(track, thumb) + thumb, track);
    }
}

#[cfg(test)]
mod mouse_tests {
    use super::*;
    use crate::loader::FileKey;
    use crate::tui::pane_manager::Side;
    use crate::tui::selection::SelPoint;

    type Data = GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>;

    /// The columns before the text of a file of fewer than ten lines: one digit and the gap.
    const TEXT_COL: usize = 1 + GUTTER_GAP.len();

    /// A preview of `content` laid out as a 60x10 pane at the terminal's top left.
    fn rig(content: &str) -> (tempfile::TempDir, FilePreviewComponent, Data) {
        use crate::loader::LoadedFile;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        use crate::tui::test_support::global_data;
        use crate::util::test_support::temp_root;
        let (dir, root) = temp_root();
        let path = root.join("f.txt");
        std::fs::write(&path, content).unwrap();
        let file = LoadedFile::load(path).unwrap();
        let mut state = AppState::for_test_with_files(vec![file], root);
        state
            .pane_manager
            .push_window(Window::FilePreview(FileKey(0)), Side::After);
        let mut component = FilePreviewComponent::new(crate::tui::pane_component::pane_id(0));
        component.content_col_count = 60;
        component.content_row_count = 10;
        (dir, component, global_data(state))
    }

    fn mouse(
        kind: MouseInputKind,
        row: usize,
        col: usize,
        modifiers: Option<(bool, bool)>,
    ) -> MouseInput {
        let state = |on| {
            if on {
                KeyState::Pressed
            } else {
                KeyState::NotPressed
            }
        };
        MouseInput {
            pos: vp_col(col) + vp_row(row),
            kind,
            maybe_modifier_keys: modifiers.map(|(shift, ctrl)| ModifierKeysMask {
                shift_key_state: state(shift),
                ctrl_key_state: state(ctrl),
                alt_key_state: KeyState::NotPressed,
            }),
        }
    }

    fn down(component: &mut FilePreviewComponent, data: &mut Data, row: usize, col: usize) -> bool {
        let event = mouse(
            MouseInputKind::MouseDown(Button::Left),
            row,
            TEXT_COL + col,
            None,
        );
        component.handle_mouse(data, event, FileKey(0))
    }

    /// A click that counts as quick however long the test took: its window cannot close.
    fn quick_down(
        component: &mut FilePreviewComponent,
        data: &mut Data,
        row: usize,
        col: usize,
    ) -> bool {
        if let Some((at, _)) = component.clicks.last.as_mut() {
            *at = Instant::now() + Duration::from_secs(60);
        }
        down(component, data, row, col)
    }

    fn selection(
        data: &Data,
    ) -> Option<(
        crate::tui::selection::SelPoint,
        crate::tui::selection::SelPoint,
    )> {
        data.state
            .text_selection
            .as_ref()
            .map(|sel| (sel.start, sel.end))
    }

    fn at(offset: usize) -> crate::tui::selection::SelPoint {
        SelPoint::Preview { offset }
    }

    /// A symbol highlight whose origin is the bytes `start..end` of the file.
    fn symbol_at(start: usize, end: usize) -> crate::tui::symbols::SymbolHighlightGroup {
        use crate::tui::symbols::SymbolHighlightGroup;
        SymbolHighlightGroup {
            qualified_name: "beta".to_string(),
            origin_file: FileKey(0),
            origin_line: 0,
            origin_char: 0,
            origin_word: None,
            origin_byte_start: Some(start),
            origin_byte_end: Some(end),
            color: RgbValue {
                red: 1,
                green: 2,
                blue: 3,
            },
            locations: Vec::new(),
            needs_rebuild: false,
        }
    }

    #[test]
    fn a_click_selects_the_word_under_it() {
        let (_dir, mut component, mut data) = rig("alpha beta\ngamma\n");
        assert!(down(&mut component, &mut data, 0, 7));
        assert_eq!(selection(&data), Some((at(6), at(6))));
        let sel = data.state.text_selection.as_ref().unwrap();
        assert_eq!(sel.click_anchor, Some(at(7)));
        assert_eq!(sel.click_word, Some((at(6), at(10))));
        assert!(component.text_drag_active);
        assert!(data.state.drag.active);
    }

    #[test]
    fn a_click_outside_the_content_is_not_taken() {
        let (_dir, mut component, mut data) = rig("alpha beta\n");
        let below = mouse(MouseInputKind::MouseDown(Button::Left), 10, TEXT_COL, None);
        assert!(!component.handle_mouse(&mut data, below, FileKey(0)));
        let right = mouse(MouseInputKind::MouseDown(Button::Left), 0, 60, None);
        assert!(!component.handle_mouse(&mut data, right, FileKey(0)));
        assert_eq!(selection(&data), None);
        assert!(!component.text_drag_active);
    }

    #[test]
    fn a_drag_inside_the_clicked_word_selects_whole_words() {
        let (_dir, mut component, mut data) = rig("alpha beta\ngamma\n");
        down(&mut component, &mut data, 0, 7);
        let drag = |col| {
            mouse(
                MouseInputKind::MouseDrag(Button::Left),
                0,
                TEXT_COL + col,
                None,
            )
        };
        assert!(component.handle_mouse(&mut data, drag(8), FileKey(0)));
        assert_eq!(selection(&data), Some((at(6), at(10))));
        // Back to the first word: it joins the clicked one.
        assert!(component.handle_mouse(&mut data, drag(1), FileKey(0)));
        assert_eq!(selection(&data), Some((at(0), at(10))));
    }

    #[test]
    fn a_drag_onto_another_line_ends_the_selection_there() {
        let (_dir, mut component, mut data) = rig("alpha beta\ngamma\n");
        down(&mut component, &mut data, 0, 7);
        let drag = mouse(
            MouseInputKind::MouseDrag(Button::Left),
            1,
            TEXT_COL + 2,
            None,
        );
        assert!(component.handle_mouse(&mut data, drag, FileKey(0)));
        assert_eq!(selection(&data), Some((at(6), at(13))));
    }

    #[test]
    fn a_drag_with_no_click_before_it_is_not_taken() {
        let (_dir, mut component, mut data) = rig("alpha beta\n");
        let drag = mouse(MouseInputKind::MouseDrag(Button::Left), 0, TEXT_COL, None);
        assert!(!component.handle_mouse(&mut data, drag, FileKey(0)));
        assert_eq!(selection(&data), None);
    }

    #[test]
    fn cancelling_the_drag_drops_the_selection() {
        let (_dir, mut component, mut data) = rig("alpha beta\n");
        down(&mut component, &mut data, 0, 7);
        component.cancel_drag(&mut data.state);
        assert_eq!(selection(&data), None);
        assert!(!component.text_drag_active);
        assert!(!data.state.drag.active);
    }

    #[test]
    fn a_double_click_on_a_highlighted_symbol_removes_it() {
        let (_dir, mut component, mut data) = rig("alpha beta\n");
        data.state.symbol_highlights.push(symbol_at(6, 10));
        assert!(down(&mut component, &mut data, 0, 7));
        assert_eq!(
            data.state.symbol_highlights.len(),
            1,
            "one click only selects"
        );
        assert!(quick_down(&mut component, &mut data, 0, 7));
        assert!(data.state.symbol_highlights.is_empty());
    }

    #[test]
    fn a_triple_click_selects_the_whole_line() {
        let (_dir, mut component, mut data) = rig("alpha beta\ngamma\n");
        // The second click removes this highlight, so no symbol request reaches the LSP.
        data.state.symbol_highlights.push(symbol_at(6, 10));
        assert!(down(&mut component, &mut data, 0, 7));
        assert!(quick_down(&mut component, &mut data, 0, 7));
        assert!(quick_down(&mut component, &mut data, 0, 7));
        assert_eq!(selection(&data), Some((at(0), at(10))));
        let sel = data.state.text_selection.as_ref().unwrap();
        assert_eq!((sel.click_anchor, sel.click_word), (None, None));
        assert!(component.text_drag_active);
    }

    #[test]
    fn a_shift_drag_marks_the_lines_it_crosses() {
        let (_dir, mut component, mut data) = rig("a\nb\nc\nd\ne\nf\n");
        let key = FileKey(0);
        let shift = Some((true, false));
        let press = mouse(MouseInputKind::MouseDown(Button::Left), 1, TEXT_COL, shift);
        assert!(component.handle_mouse(&mut data, press, key));
        assert!(component.preview_drag_active);
        assert!(data.state.drag.active);
        assert_eq!(selection(&data), None, "a marking drag selects no text");
        let drag = mouse(MouseInputKind::MouseDrag(Button::Left), 3, TEXT_COL, shift);
        assert!(component.handle_mouse(&mut data, drag, key));
        assert_eq!(data.state.highlights(key).lines, [(2, 4).into()]);
        let release = mouse(MouseInputKind::MouseUp(Button::Left), 3, TEXT_COL, shift);
        assert!(component.handle_mouse(&mut data, release, key));
        assert!(!component.preview_drag_active);
        assert!(!data.state.drag.active);
        assert_eq!(
            data.state.highlights(key).lines,
            [(2, 4).into()],
            "the marks stay"
        );
    }

    #[test]
    fn a_ctrl_drag_unmarks_the_lines_it_crosses() {
        let (_dir, mut component, mut data) = rig("a\nb\nc\nd\ne\nf\n");
        let key = FileKey(0);
        data.state.preview_mut(key).highlights.lines = vec![(1, 5).into()];
        let ctrl = Some((false, true));
        let press = mouse(MouseInputKind::MouseDown(Button::Left), 1, TEXT_COL, ctrl);
        assert!(component.handle_mouse(&mut data, press, key));
        let drag = mouse(MouseInputKind::MouseDrag(Button::Left), 2, TEXT_COL, ctrl);
        assert!(component.handle_mouse(&mut data, drag, key));
        assert_eq!(
            data.state.highlights(key).lines,
            [(1, 1).into(), (4, 5).into()]
        );
    }

    #[test]
    fn a_release_with_no_drag_is_not_taken() {
        let (_dir, mut component, mut data) = rig("alpha\n");
        let release = mouse(MouseInputKind::MouseUp(Button::Left), 0, TEXT_COL, None);
        assert!(!component.handle_mouse(&mut data, release, FileKey(0)));
    }

    /// What `render` paints: each run of text with its background.
    fn painted(
        component: &mut FilePreviewComponent,
        data: &mut Data,
    ) -> Vec<(String, Option<TuiColor>)> {
        use crate::tui::test_support::frame_box;
        let frame = frame_box(60, 10);
        component
            .render(
                data,
                frame,
                frame.style_adjusted_bounds,
                &mut HasFocus::default(),
            )
            .unwrap();
        data.pipeline
            .get(&ZOrder::Normal)
            .list
            .iter()
            .filter_map(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, style) => Some((
                    text.trim_end_matches('\n').to_string(),
                    style.as_ref().and_then(|style| style.color_bg),
                )),
                _ => None,
            })
            .collect()
    }

    fn select(
        data: &mut Data,
        start: crate::tui::selection::SelPoint,
        end: crate::tui::selection::SelPoint,
    ) {
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::TextSelection;
        data.state.text_selection = Some(TextSelection {
            window: Window::FilePreview(FileKey(0)),
            start,
            end,
            click_anchor: None,
            click_word: None,
        });
    }

    #[test]
    fn highlights_are_painted_in_the_marker_color_the_rendered_view_uses() {
        use crate::tui::file_highlights::TextMark;
        let content = "alpha beta\ngamma\n";
        let (_dir, mut component, mut data) = rig(content);
        let highlights = &mut data.state.preview_mut(FileKey(0)).highlights;
        highlights.lines = vec![(2, 2).into()];
        highlights.text = vec![TextMark::of(content, (6, 10)).unwrap()];
        let marker = crate::tui::theme::marker_bg(&data.state.theme).tui();
        let painted = painted(&mut component, &mut data);
        assert!(
            painted.contains(&("beta".to_string(), marker)),
            "{painted:?}"
        );
        assert!(
            painted.contains(&("gamma".to_string(), marker)),
            "{painted:?}"
        );
    }

    #[test]
    fn a_selection_inside_a_line_paints_just_its_text_selected() {
        let (_dir, mut component, mut data) = rig("alpha beta\ngamma\n");
        select(&mut data, at(6), at(10));
        let selected = data.state.theme.ui.selection.tui();
        let painted = painted(&mut component, &mut data);
        assert!(
            painted.contains(&("beta".to_string(), selected)),
            "{painted:?}"
        );
        assert!(
            !painted
                .iter()
                .any(|(text, bg)| *bg == selected && text.contains("alpha")),
            "{painted:?}"
        );
        assert!(
            painted
                .iter()
                .any(|(text, bg)| text == "gamma" && *bg != selected),
            "{painted:?}"
        );
    }

    #[test]
    fn a_selection_across_lines_paints_each_whole_line_selected() {
        let (_dir, mut component, mut data) = rig("alpha beta\ngamma\ndelta\n");
        select(&mut data, at(11), at(6));
        let selected = data.state.theme.ui.selection.tui();
        let painted = painted(&mut component, &mut data);
        for text in ["alpha beta", "gamma"] {
            assert!(
                painted.contains(&(text.to_string(), selected)),
                "{text}: {painted:?}"
            );
        }
        assert!(
            painted
                .iter()
                .any(|(text, bg)| text == "delta" && *bg != selected),
            "{painted:?}"
        );
    }

    #[test]
    fn a_selection_of_another_window_paints_nothing_selected() {
        use crate::tui::pane_manager::Window;
        let (_dir, mut component, mut data) = rig("alpha beta\n");
        select(&mut data, at(0), at(5));
        data.state.text_selection.as_mut().unwrap().window = Window::FilePreview(FileKey(9));
        let selected = data.state.theme.ui.selection.tui();
        let painted = painted(&mut component, &mut data);
        assert!(painted.iter().all(|(_, bg)| *bg != selected), "{painted:?}");
    }

    #[test]
    fn a_symbol_highlight_of_this_file_paints_its_bytes_in_its_color() {
        use crate::signal::SymbolRefLocation;
        use crate::tui::theme::Color;
        let (_dir, mut component, mut data) = rig("alpha beta\n");
        let mut group = symbol_at(6, 10);
        group.locations.push(SymbolRefLocation {
            file_key: FileKey(0),
            start_byte: 6,
            end_byte: 10,
        });
        let color = Color::Rgb(group.color).tui();
        data.state.symbol_highlights.push(group);
        let painted = painted(&mut component, &mut data);
        assert!(
            painted.contains(&("beta".to_string(), color)),
            "{painted:?}"
        );
    }

    fn search(pattern: &str, current: Option<(usize, usize)>) -> crate::tui::state::TextSearch {
        use crate::tui::state::{SearchDirection, TextSearch};
        TextSearch {
            pattern: pattern.to_string(),
            regex: regex::Regex::new(pattern).unwrap(),
            direction: SearchDirection::Forward,
            current,
        }
    }

    #[test]
    fn overlays_are_line_local_and_ordered_marks_then_symbols_then_matches_then_selection() {
        use crate::tui::theme::Color;
        let symbol = Color::from_u8(1, 2, 3);
        let selection = Color::from_u8(4, 5, 6);
        let mark = Color::from_u8(7, 8, 9);
        let mut overlays = Vec::new();
        // The line holds bytes 100..110 of the file; the symbol spans in from the line before.
        line_overlays(
            &mut overlays,
            "ab ab cdef",
            3,
            100,
            &[(104, 120, mark), (95, 102, symbol), (200, 210, symbol)],
            Some(&search("ab", Some((3, 3)))),
            Some((106, 108, selection)),
        );
        assert_eq!(
            overlays,
            vec![
                (4, 10, mark, None),
                (0, 2, symbol, None),
                (
                    0,
                    2,
                    Color::Rgb(SEARCH_MATCH),
                    Some(Color::Rgb(SEARCH_MATCH_FG))
                ),
                (
                    3,
                    5,
                    Color::Rgb(SEARCH_CURRENT),
                    Some(Color::Rgb(SEARCH_CURRENT_FG))
                ),
                (6, 8, selection, None),
            ]
        );
    }

    #[test]
    fn a_line_with_nothing_over_it_gets_no_overlay() {
        let mut overlays = Vec::new();
        line_overlays(&mut overlays, "plain", 0, 0, &[], None, None);
        assert!(overlays.is_empty());
    }

    #[test]
    fn the_lines_selected_are_those_between_its_ends_whichever_comes_first() {
        use crate::tui::pane_manager::Window;
        let (_dir, _component, mut data) = rig("a\nb\nc\n");
        let window = Window::FilePreview(FileKey(0));
        let files = data.state.files.load();
        let file = files[0].data.read();
        assert!(selected_lines(&data.state, &window, &file).is_none());
        select(&mut data, at(4), at(1));
        let lines = selected_lines(&data.state, &window, &file).unwrap();
        assert!(lines.covers_whole(0) && lines.covers_whole(1) && lines.covers_whole(2));
        assert!(!lines.covers_whole(3));
        assert_eq!(lines.bytes_in(0), None);
        select(&mut data, at(3), at(2));
        let lines = selected_lines(&data.state, &window, &file).unwrap();
        assert!(
            !lines.covers_whole(1),
            "a selection inside a line is not whole"
        );
        assert_eq!(lines.bytes_in(1), Some((2, 3)));
        assert_eq!(lines.bytes_in(0), None);
    }
}

#[cfg(test)]
mod markdown_tests {
    use super::*;
    use crate::loader::FileKey;
    use crate::tui::file_highlights::TextMark;
    use crate::tui::pane_manager::Side;
    use crate::tui::panes::preview::PreviewView;

    type Data = GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>;

    const CONTENT: &str = "# Title\n\nalpha beta gamma\n";

    fn rig(content: &str) -> (tempfile::TempDir, FilePreviewComponent, Data) {
        use crate::loader::LoadedFile;
        use crate::tui::pane_manager::Window;
        use crate::tui::state::AppState;
        use crate::util::test_support::temp_root;
        let (dir, root) = temp_root();
        let path = root.join("doc.md");
        std::fs::write(&path, content).unwrap();
        let file = LoadedFile::load(path).unwrap();
        let mut state = AppState::for_test_with_files(vec![file], root);
        state
            .pane_manager
            .push_window(Window::FilePreview(FileKey(0)), Side::After);
        let component = FilePreviewComponent::new(crate::tui::pane_component::pane_id(0));
        (dir, component, crate::tui::test_support::global_data(state))
    }

    fn paint(component: &mut FilePreviewComponent, data: &mut Data) {
        let frame = crate::tui::test_support::frame_box(60, 10);
        component
            .render(
                data,
                frame,
                frame.style_adjusted_bounds,
                &mut HasFocus::default(),
            )
            .unwrap();
    }

    fn renders(data: &Data) -> usize {
        data.state.previews[&FileKey(0)]
            .rendered
            .as_ref()
            .map_or(0, |rendered| rendered.renders)
    }

    fn mouse(kind: MouseInputKind, row: usize, col: usize, shift: bool) -> MouseInput {
        MouseInput {
            pos: vp_col(col) + vp_row(row),
            kind,
            maybe_modifier_keys: shift.then(|| ModifierKeysMask::new().with_shift()),
        }
    }

    fn drag_over(
        component: &mut FilePreviewComponent,
        data: &mut Data,
        row: usize,
        from: usize,
        to: usize,
        shift: bool,
    ) {
        for (kind, col) in [
            (MouseInputKind::MouseDown(Button::Left), from),
            (MouseInputKind::MouseDrag(Button::Left), to),
            (MouseInputKind::MouseUp(Button::Left), to),
        ] {
            assert!(component.handle_mouse(data, mouse(kind, row, col, shift), FileKey(0)));
        }
    }

    #[test]
    fn a_markdown_file_opens_rendered_and_is_laid_out_again_when_its_revision_changes() {
        let (_dir, mut component, mut data) = rig(CONTENT);
        assert_eq!(data.state.preview_view(FileKey(0)), PreviewView::Rendered);

        paint(&mut component, &mut data);
        paint(&mut component, &mut data);
        assert_eq!(renders(&data), 1, "a second frame keeps the layout");

        let path = data.state.files.load()[0].path.clone();
        std::fs::write(&path, "# Title\n\nrewritten text\n").unwrap();
        let reread = crate::loader::read_file_data(&path).unwrap();
        data.state.files.load()[0].replace_data(reread);
        paint(&mut component, &mut data);
        assert_eq!(
            renders(&data),
            2,
            "the new revision lays the text out again"
        );
        let lines = &data.state.previews[&FileKey(0)]
            .rendered
            .as_ref()
            .unwrap()
            .lines;
        assert!(lines.iter().any(|line| {
            line.spans
                .iter()
                .any(|span| span.text.contains("rewritten"))
        }));
    }

    #[test]
    fn a_rendered_file_ends_with_its_last_row_at_the_bottom_of_the_pane() {
        use crate::tui::pane_manager::Window;
        let content: String = (0..30).map(|i| format!("line {i}\n\n")).collect();
        let (_dir, mut component, mut data) = rig(&content);
        paint(&mut component, &mut data);
        let window = Window::FilePreview(FileKey(0));
        data.state.pane_manager.set_window_scroll(&window, 10_000);
        paint(&mut component, &mut data);
        let rows = data.state.previews[&FileKey(0)]
            .rendered
            .as_ref()
            .unwrap()
            .lines
            .len();
        assert_eq!(data.state.pane_manager.window_scroll(&window), rows - 10);
    }

    #[test]
    fn a_rendered_shift_drag_saves_a_word_bounded_mark_the_source_view_paints() {
        let (_dir, mut component, mut data) = rig(CONTENT);
        data.state.preview_mut(FileKey(0)).highlights.lines = vec![(1, 1).into()];
        paint(&mut component, &mut data);

        drag_over(&mut component, &mut data, 2, 6, 8, true);

        let highlights = data.state.highlights(FileKey(0)).clone();
        assert_eq!(
            highlights.text,
            [TextMark {
                at: Some((15, 19)),
                quote: "beta".to_string()
            }]
        );
        assert_eq!(highlights.lines, [(1, 1).into()], "lines are not edited");
        assert!(data.state.text_selection.is_none());

        let mut overlays = Vec::new();
        let color = crate::tui::theme::Color::from_u8(1, 2, 3);
        let ranges: Vec<_> = highlights
            .text_ranges()
            .into_iter()
            .map(|(start, end)| (start, end, color))
            .collect();
        line_overlays(&mut overlays, "alpha beta gamma", 2, 9, &ranges, None, None);
        assert_eq!(overlays, vec![(6, 10, color, None)]);
        component.set_view(&mut data.state, FileKey(0), PreviewView::Source);
        paint(&mut component, &mut data);
    }

    #[test]
    fn an_open_markdown_preview_on_its_default_view_keeps_its_layout() {
        let (_dir, _component, mut data) = rig("# Title\n\nalpha beta\n");
        FilePreviewComponent::layout_rendered(&mut data.state, FileKey(0), 40);
        assert!(data.state.previews[&FileKey(0)].rendered.is_some());

        data.state.set_search(FileKey(0), None);
        assert!(
            data.state.previews[&FileKey(0)].rendered.is_some(),
            "clearing the search must not drop the layout of an open window"
        );

        data.state.close_preview(FileKey(0));
        assert!(!data.state.previews.contains_key(&FileKey(0)));
    }

    #[test]
    fn a_line_highlight_is_painted_by_the_rendered_view_over_the_lines_bytes() {
        let (_dir, _component, data) = rig("# Title\n\nalpha beta gamma\nnext\n");
        let files = data.state.files.load();
        let file = files[0].data.read();
        let highlights = crate::tui::file_highlights::FileHighlights {
            lines: vec![(3, 3).into()],
            ..Default::default()
        };
        assert_eq!(
            FilePreviewComponent::rendered_marks(&file, &highlights),
            [(9, 25)]
        );
    }

    #[test]
    fn a_plain_rendered_drag_copies_the_source_and_leaves_the_marks_alone() {
        let (_dir, mut component, mut data) = rig("# T\n\nsome **bold** end\n");
        paint(&mut component, &mut data);

        drag_over(&mut component, &mut data, 2, 0, 8, false);

        assert_eq!(
            crate::util::clipboard::last().as_deref(),
            Some("some **bold")
        );
        assert!(data.state.highlights(FileKey(0)).is_empty());
    }

    #[test]
    fn m_toggles_the_view_and_search_switches_to_the_source() {
        let (_dir, mut component, mut data) = rig(CONTENT);
        paint(&mut component, &mut data);
        let press = |component: &mut FilePreviewComponent, data: &mut Data, c: char| {
            component
                .handle_event(
                    data,
                    InputEvent::Keyboard(KeyPress::Plain {
                        key: Key::Character(c),
                    }),
                    &mut HasFocus::default(),
                )
                .unwrap()
        };

        press(&mut component, &mut data, 'm');
        assert_eq!(data.state.preview_view(FileKey(0)), PreviewView::Source);
        use crate::tui::session::PaneEntry;
        let session = crate::tui::session::Session::from_state(&data.state);
        assert!(matches!(
            session.panes.first().map(|record| &record.entry),
            Some(PaneEntry::FilePreview {
                view: Some(PreviewView::Source),
                ..
            })
        ));

        press(&mut component, &mut data, 'm');
        assert_eq!(data.state.preview_view(FileKey(0)), PreviewView::Rendered);
        assert_eq!(
            data.state.previews[&FileKey(0)].view,
            None,
            "back on its default, the view is no choice to keep"
        );
        press(&mut component, &mut data, '/');
        assert_eq!(data.state.preview_view(FileKey(0)), PreviewView::Source);
        assert!(data.state.previews[&FileKey(0)].input.is_some());
    }

    #[test]
    fn the_title_counts_the_marks_in_the_rendered_view() {
        let (_dir, mut component, mut data) = rig(CONTENT);
        paint(&mut component, &mut data);
        drag_over(&mut component, &mut data, 2, 6, 8, true);
        let (title, _) = FilePreviewComponent::title_text_render(&data.state, FileKey(0));
        assert!(title.ends_with("[1 mark]"), "{title}");
    }

    #[test]
    fn the_rendered_title_lists_the_line_ranges_and_counts_the_lost_marks() {
        let (_dir, component, mut data) = rig(CONTENT);
        let lost = TextMark {
            at: None,
            quote: "gone".to_string(),
        };
        let highlights = &mut data.state.preview_mut(FileKey(0)).highlights;
        highlights.lines = vec![(3, 3).into()];
        highlights.text = vec![TextMark::of(CONTENT, (15, 19)).unwrap(), lost];

        let (title, _) = FilePreviewComponent::title_text_render(&data.state, FileKey(0));
        assert!(title.ends_with("[3 · 2 marks, 1 lost]"), "{title}");
        let col = title.find("[3").unwrap() + 2;
        assert_eq!(
            component.range_at_title_col(&data.state, col, 80),
            Some((3, 3)),
            "a range in the rendered title scrolls to it"
        );

        data.state.preview_mut(FileKey(0)).view = Some(PreviewView::Source);
        let (title, _) = FilePreviewComponent::title_text_render(&data.state, FileKey(0));
        assert!(title.ends_with("[3]"), "{title}");
    }

    #[test]
    fn a_rendered_ctrl_drag_leaves_the_unplaced_marks_alone() {
        let (_dir, mut component, mut data) = rig(CONTENT);
        let lost = TextMark {
            at: None,
            quote: "gone".to_string(),
        };
        data.state.preview_mut(FileKey(0)).highlights.text =
            vec![TextMark::of(CONTENT, (15, 19)).unwrap(), lost.clone()];
        paint(&mut component, &mut data);

        for (kind, col) in [
            (MouseInputKind::MouseDown(Button::Left), 6),
            (MouseInputKind::MouseDrag(Button::Left), 8),
            (MouseInputKind::MouseUp(Button::Left), 8),
        ] {
            let event = MouseInput {
                pos: vp_col(col) + vp_row(2),
                kind,
                maybe_modifier_keys: Some(ModifierKeysMask::new().with_ctrl()),
            };
            assert!(component.handle_mouse(&mut data, event, FileKey(0)));
        }

        assert_eq!(data.state.highlights(FileKey(0)).text, [lost]);
    }

    #[test]
    fn a_source_top_inside_a_paragraph_stays_in_it_when_rendered_before_any_layout() {
        use crate::tui::pane_manager::Window;
        let window = Window::FilePreview(FileKey(0));
        let (_dir, mut component, mut data) = rig("# Title\n\nalpha beta\ngamma delta\n");
        data.state.preview_mut(FileKey(0)).view = Some(PreviewView::Source);
        paint(&mut component, &mut data);
        data.state.pane_manager.set_window_scroll(&window, 3);

        component.set_view(&mut data.state, FileKey(0), PreviewView::Rendered);

        let lines = &data.state.previews[&FileKey(0)]
            .rendered
            .as_ref()
            .unwrap()
            .lines;
        let paragraph = lines
            .iter()
            .position(|line| line.spans.iter().any(|span| span.text.contains("alpha")))
            .unwrap();
        assert_eq!(data.state.pane_manager.window_scroll(&window), paragraph);
    }

    #[test]
    fn a_rendered_top_on_a_rule_at_the_end_moves_to_the_source_text_above_it() {
        use crate::tui::pane_manager::Window;
        let window = Window::FilePreview(FileKey(0));
        let content = format!("# Title\n\n{}---\n", "alpha beta gamma\n\n".repeat(12));
        let (_dir, mut component, mut data) = rig(&content);
        paint(&mut component, &mut data);
        let last_row = data.state.previews[&FileKey(0)]
            .rendered
            .as_ref()
            .unwrap()
            .lines
            .len()
            - 1;
        data.state.pane_manager.set_window_scroll(&window, last_row);

        component.set_view(&mut data.state, FileKey(0), PreviewView::Source);

        assert_eq!(data.state.pane_manager.window_scroll(&window), 24);
    }

    #[test]
    fn a_source_top_past_the_last_line_is_on_the_last_text_when_rendered() {
        use crate::tui::pane_manager::Window;
        let window = Window::FilePreview(FileKey(0));
        let content = format!("# Title\n\n{}alpha\n", "alpha beta gamma\n\n".repeat(12));
        let (_dir, mut component, mut data) = rig(&content);
        data.state.preview_mut(FileKey(0)).view = Some(PreviewView::Source);
        paint(&mut component, &mut data);
        data.state
            .pane_manager
            .set_window_scroll(&window, usize::MAX);
        paint(&mut component, &mut data);
        assert!(data.state.pane_manager.window_scroll(&window) > 0);

        component.set_view(&mut data.state, FileKey(0), PreviewView::Rendered);

        let lines = &data.state.previews[&FileKey(0)]
            .rendered
            .as_ref()
            .unwrap()
            .lines;
        let last_text = lines
            .iter()
            .rposition(|line| line.spans.iter().any(|span| span.text.contains("alpha")))
            .unwrap();
        assert_eq!(data.state.pane_manager.window_scroll(&window), last_text);
    }
}
