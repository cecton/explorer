#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct InputLine {
    text: String,
    cursor: usize,
    /// First visible row when the text is taller than the rows it is given.
    scroll: usize,
    /// Where the input was last painted; drives `Up`/`Down` and the mouse.
    painted: Option<Painted>,
    selection: Option<Selection>,
    /// Presses by grapheme, to recognize a double click.
    clicks: crate::tui::widgets::multi_click::MultiClick<usize>,
}

/// The cells an input was painted on: its first one, prompt included, and its size.
#[derive(Clone, Copy, Debug)]
struct Painted {
    row: usize,
    col: usize,
    prompt_width: usize,
    width: usize,
    rows: usize,
}

impl Painted {
    /// Display columns that fit on one row.
    fn capacity(&self) -> usize {
        self.width.saturating_sub(self.prompt_width).max(1)
    }
}

/// A mouse selection in progress, in bytes of the text.
#[derive(Clone, Copy, Debug)]
struct Selection {
    /// Byte under the press, and the word around it.
    anchor: usize,
    word: (usize, usize),
    range: (usize, usize),
}

/// One screen row of a soft-wrapped input: a run of graphemes of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VisualRow {
    start: usize,
    len: usize,
}

/// Splits `text` into screen rows of at most `capacity` display columns, a row ending
/// where the next grapheme would not fit (a grapheme wider than a row stands alone). A row
/// that is exactly full is followed by another one, possibly empty, where the cursor can sit.
fn visual_rows(text: &str, capacity: usize) -> Vec<VisualRow> {
    use unicode_segmentation::UnicodeSegmentation;
    let capacity = capacity.max(1);
    let mut rows = Vec::new();
    let mut offset = 0;
    for line in text.split('\n') {
        let mut start = 0;
        let mut len = 0;
        let mut used = 0;
        for grapheme in line.graphemes(true) {
            let width = crate::tui::widgets::text_layout::display_width(grapheme);
            if len > 0 && used + width > capacity {
                rows.push(VisualRow {
                    start: offset + start,
                    len,
                });
                start += len;
                len = 0;
                used = 0;
            }
            len += 1;
            used += width;
        }
        rows.push(VisualRow {
            start: offset + start,
            len,
        });
        if len > 0 && used >= capacity {
            rows.push(VisualRow {
                start: offset + start + len,
                len: 0,
            });
        }
        offset += start + len + 1;
    }
    rows
}

/// The index, among `graphemes`, of the one whose columns hold display column `column`;
/// their count when it is past the last one.
fn grapheme_at_column<'a>(graphemes: impl Iterator<Item = &'a str>, column: usize) -> usize {
    let mut used = 0;
    let mut count = 0;
    for grapheme in graphemes {
        let width = crate::tui::widgets::text_layout::display_width(grapheme);
        if column < used + width {
            return count;
        }
        used += width;
        count += 1;
    }
    count
}

/// The index, in the text, of the grapheme that display column `column` of `rows[index]`
/// puts the cursor on. Inside the row's `capacity` but past its graphemes, a row a soft wrap
/// ends is held on its last grapheme: the position after it is the next row's start, which
/// would put the cursor one row further down.
fn cursor_in_row(
    text: &str,
    rows: &[VisualRow],
    index: usize,
    column: usize,
    capacity: usize,
) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let row = rows[index];
    let at = grapheme_at_column(text.graphemes(true).skip(row.start).take(row.len), column);
    let wrapped = rows
        .get(index + 1)
        .is_some_and(|next| next.start == row.start + row.len);
    if at == row.len && wrapped && column < capacity {
        row.start + row.len.saturating_sub(1)
    } else {
        row.start + at
    }
}

fn row_of_cursor(rows: &[VisualRow], cursor: usize) -> usize {
    rows.iter()
        .rposition(|row| row.start <= cursor)
        .unwrap_or(0)
}

impl InputLine {
    pub fn new() -> Self {
        Self::default()
    }

    /// An input holding `text`, with the cursor at its end.
    pub fn with_text(text: impl Into<String>) -> Self {
        let mut input = Self::new();
        input.set_text(text);
        input
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor_byte(&self) -> usize {
        grapheme_byte_offset(&self.text, self.cursor)
    }

    pub fn replace_range(&mut self, range: std::ops::Range<usize>, text: &str) {
        use unicode_segmentation::UnicodeSegmentation;
        self.text.replace_range(range.clone(), text);
        self.cursor = self.text[..range.start + text.len()]
            .graphemes(true)
            .count();
        self.selection = None;
    }

    /// Replaces the text and puts the cursor at its end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        use unicode_segmentation::UnicodeSegmentation;
        self.text = text.into();
        self.cursor = self.text.graphemes(true).count();
        self.selection = None;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.selection = None;
    }

    /// The grapheme a screen position puts the cursor on, and the one it points at:
    /// they differ past the end of a row. `None` outside the cells the input was last
    /// painted on, unless `clamp` brings the position back into them.
    fn locate(&self, pos: VPPos, clamp: bool) -> Option<(usize, usize)> {
        use unicode_segmentation::UnicodeSegmentation;
        let painted = self.painted?;
        let (row, col) = (pos.row_index.as_usize(), pos.col_index.as_usize());
        let inside = (painted.row..painted.row + painted.rows).contains(&row)
            && (painted.col..painted.col + painted.width).contains(&col);
        if !inside && !clamp {
            return None;
        }
        let screen_row = row
            .saturating_sub(painted.row)
            .min(painted.rows.saturating_sub(1));
        let column = col.saturating_sub(painted.col + painted.prompt_width);
        let capacity = painted.capacity();
        let rows = visual_rows(&self.text, capacity);
        let index = self.scroll + screen_row;
        Some(match rows.get(index) {
            Some(row) => {
                let cursor = cursor_in_row(&self.text, &rows, index, column, capacity);
                (cursor, cursor.min(row.start + row.len.saturating_sub(1)))
            }
            None => {
                let end = self.text.graphemes(true).count();
                (end, end)
            }
        })
    }

    /// Puts the cursor under the mouse and anchors a selection on the word there; a
    /// second press on the same grapheme selects that word. False outside the input.
    fn press(&mut self, pos: VPPos, now: Instant) -> bool {
        let Some((cursor, pointed)) = self.locate(pos, false) else {
            return false;
        };
        self.cursor = cursor;
        let anchor = grapheme_byte_offset(&self.text, pointed);
        let word = if anchor < self.text.len() {
            crate::util::text::word_bounds(&self.text, anchor)
        } else {
            (anchor, anchor)
        };
        let double = self.clicks.press(pointed, now) >= 2;
        self.selection = Some(Selection {
            anchor,
            word,
            range: if double { word } else { (anchor, anchor) },
        });
        true
    }

    /// Extends the selection to the word under the mouse, whatever the rows in between.
    /// A position outside the input stands for the nearest cell of it.
    fn drag(&mut self, pos: VPPos) {
        let (Some(selection), Some((_, pointed))) = (self.selection, self.locate(pos, true)) else {
            return;
        };
        let cursor = grapheme_byte_offset(&self.text, pointed);
        let range = if cursor < self.text.len() {
            crate::util::text::drag_range(&self.text, selection.anchor, selection.word, cursor)
        } else {
            (selection.word.0, self.text.len())
        };
        self.selection = Some(Selection { range, ..selection });
    }

    /// Ends the selection and returns its text, if it holds any.
    fn release(&mut self) -> Option<String> {
        let (lo, hi) = self.selection.take()?.range;
        self.text
            .get(lo..hi)
            .filter(|selected| !selected.is_empty())
            .map(str::to_string)
    }

    /// Whether a mouse selection is in progress.
    pub fn selecting(&self) -> bool {
        self.selection.is_some()
    }

    pub fn cancel_select(&mut self) {
        self.selection = None;
    }

    /// Takes the mouse events that are the input's: a press on it places the cursor, a
    /// drag from there selects whole words, and the release copies them to the
    /// clipboard. Returns false for any other event.
    pub fn handle_mouse(&mut self, mouse: &MouseInput) -> bool {
        match mouse {
            MouseInput {
                kind: MouseInputKind::MouseDown(Button::Left),
                pos,
                ..
            } => self.press(*pos, Instant::now()),
            MouseInput {
                kind: MouseInputKind::MouseDrag(Button::Left),
                pos,
                ..
            } if self.selection.is_some() => {
                self.drag(*pos);
                true
            }
            MouseInput {
                kind: MouseInputKind::MouseUp(Button::Left),
                ..
            } if self.selection.is_some() => {
                if let Some(selected) = self.release() {
                    crate::util::clipboard::copy(selected);
                }
                true
            }
            _ => false,
        }
    }

    /// Moves the cursor one screen row up or down, keeping its column. Returns false at
    /// the first or last row so the caller can use the key for something else.
    fn move_vertically(&mut self, down: bool) -> bool {
        use unicode_segmentation::UnicodeSegmentation;
        let capacity = self
            .painted
            .map_or(usize::MAX, |painted| painted.capacity());
        let rows = visual_rows(&self.text, capacity);
        let current = row_of_cursor(&rows, self.cursor);
        let target = if down {
            current + 1
        } else {
            match current.checked_sub(1) {
                Some(target) => target,
                None => return false,
            }
        };
        if target >= rows.len() {
            return false;
        }
        let column: usize = self
            .text
            .graphemes(true)
            .skip(rows[current].start)
            .take(self.cursor - rows[current].start)
            .map(crate::tui::widgets::text_layout::display_width)
            .sum();
        self.cursor = cursor_in_row(&self.text, &rows, target, column, capacity);
        true
    }

    /// The line the cursor is on, from one newline to the next, however many rows it wraps over.
    fn current_line(&self) -> VisualRow {
        let rows = visual_rows(&self.text, usize::MAX);
        rows[row_of_cursor(&rows, self.cursor)]
    }

    pub fn handle_key(&mut self, input_event: &InputEvent) -> bool {
        use unicode_segmentation::UnicodeSegmentation;
        let grapheme_count = self.text.graphemes(true).count();
        self.cursor = self.cursor.min(grapheme_count);

        let (key, ctrl, alt, shift) = match input_event {
            InputEvent::Keyboard(KeyPress::Plain { key }) => (key, false, false, false),
            InputEvent::Keyboard(KeyPress::WithModifiers { key, mask }) => (
                key,
                mask.ctrl_key_state == KeyState::Pressed,
                mask.alt_key_state == KeyState::Pressed,
                mask.shift_key_state == KeyState::Pressed,
            ),
            InputEvent::BracketedPaste(text) => return self.paste(text),
            _ => return false,
        };
        match (key, ctrl, alt, shift) {
            (Key::Character('a'), true, false, false) => {
                self.cursor = self.current_line().start;
                true
            }
            (Key::Character('e'), true, false, false) => {
                let line = self.current_line();
                self.cursor = line.start + line.len;
                true
            }
            (Key::Character('d'), true, false, false)
            | (Key::SpecialKey(SpecialKey::Delete), false, false, false) => self.delete_grapheme(),
            (Key::Character('b'), true, false, false)
            | (Key::SpecialKey(SpecialKey::Left), false, false, false) => {
                self.cursor_to(self.cursor.saturating_sub(1))
            }
            (Key::Character('f'), true, false, false)
            | (Key::SpecialKey(SpecialKey::Right), false, false, false) => {
                self.cursor_to((self.cursor + 1).min(grapheme_count))
            }
            (Key::Character('k'), true, false, false) => self.kill_to_end(),
            (Key::Character('c'), true, false, false) => {
                self.clear();
                true
            }
            (Key::Character('u'), true, false, false) => self.kill_to_start(),
            (Key::Character('w'), true, false, false)
            | (Key::SpecialKey(SpecialKey::Backspace), false, true, false) => {
                self.kill_word_backward()
            }
            (Key::SpecialKey(SpecialKey::Left), true, false, false)
            | (Key::Character('b'), false, true, false) => self.cursor_prev_word(),
            (Key::SpecialKey(SpecialKey::Right), true, false, false)
            | (Key::Character('f'), false, true, false) => self.cursor_next_word(),
            (Key::Character('d'), false, true, false) => self.kill_word_forward(),
            (Key::SpecialKey(SpecialKey::Enter), false, false, true) => self.insert_char('\n'),
            (Key::Character(ch), false, false, _) => !ch.is_control() && self.insert_char(*ch),
            (Key::SpecialKey(SpecialKey::Backspace), false, false, false) => {
                self.backspace_grapheme()
            }
            (Key::SpecialKey(SpecialKey::Home), false, false, false) => self.cursor_to(0),
            (Key::SpecialKey(SpecialKey::End), false, false, false) => {
                self.cursor_to(grapheme_count)
            }
            (Key::SpecialKey(SpecialKey::Up), false, false, false) => self.move_vertically(false),
            (Key::SpecialKey(SpecialKey::Down), false, false, false) => self.move_vertically(true),
            _ => false,
        }
    }

    /// Moves the cursor to `target`; false when it was already there.
    fn cursor_to(&mut self, target: usize) -> bool {
        let moved = target != self.cursor;
        self.cursor = target;
        moved
    }

    fn insert_char(&mut self, ch: char) -> bool {
        let byte_pos = grapheme_byte_offset(&self.text, self.cursor);
        self.text.insert(byte_pos, ch);
        self.cursor += 1;
        true
    }

    fn paste(&mut self, text: &str) -> bool {
        use unicode_segmentation::UnicodeSegmentation;
        if text.is_empty() {
            return false;
        }
        let byte_pos = grapheme_byte_offset(&self.text, self.cursor);
        self.text.insert_str(byte_pos, text);
        self.cursor += text.graphemes(true).count();
        true
    }

    fn backspace_grapheme(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let target = self.cursor - 1;
        let start = grapheme_byte_offset(&self.text, target);
        let end = grapheme_byte_offset(&self.text, self.cursor);
        self.text.replace_range(start..end, "");
        self.cursor = target;
        true
    }

    fn delete_grapheme(&mut self) -> bool {
        let start = grapheme_byte_offset(&self.text, self.cursor);
        if start == self.text.len() {
            return false;
        }
        let end = grapheme_byte_offset(&self.text, self.cursor + 1);
        self.text.replace_range(start..end, "");
        true
    }

    fn kill_to_end(&mut self) -> bool {
        let line = self.current_line();
        let line_end = line.start + line.len;
        let end = if self.cursor == line_end {
            line_end + 1
        } else {
            line_end
        };
        let start_byte = grapheme_byte_offset(&self.text, self.cursor);
        let end_byte = grapheme_byte_offset(&self.text, end);
        if start_byte == end_byte {
            return false;
        }
        self.text.replace_range(start_byte..end_byte, "");
        true
    }

    fn kill_to_start(&mut self) -> bool {
        let start = self.current_line().start;
        if self.cursor == start {
            return false;
        }
        let start_byte = grapheme_byte_offset(&self.text, start);
        let end_byte = grapheme_byte_offset(&self.text, self.cursor);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor = start;
        true
    }

    fn kill_word_backward(&mut self) -> bool {
        let word_start = self.prev_word_start();
        if word_start >= self.cursor {
            return false;
        }
        let start_byte = grapheme_byte_offset(&self.text, word_start);
        let end_byte = grapheme_byte_offset(&self.text, self.cursor);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor = word_start;
        true
    }

    fn cursor_prev_word(&mut self) -> bool {
        let new = self.prev_word_start();
        if new == self.cursor {
            return false;
        }
        self.cursor = new;
        true
    }

    fn cursor_next_word(&mut self) -> bool {
        let new = self.next_word_start();
        if new == self.cursor {
            return false;
        }
        self.cursor = new;
        true
    }

    fn is_word_boundary(grapheme: &str) -> bool {
        grapheme
            .chars()
            .all(|c| c.is_whitespace() || c.is_ascii_punctuation())
    }

    fn prev_word_start(&self) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        let graphemes: Vec<(usize, &str)> = self.text.grapheme_indices(true).collect();
        let count = graphemes.len();
        if count == 0 || self.cursor == 0 {
            return 0;
        }
        let mut idx = self.cursor.saturating_sub(1).min(count - 1);
        while idx > 0 && Self::is_word_boundary(graphemes[idx].1) {
            idx -= 1;
        }
        if idx == 0 && Self::is_word_boundary(graphemes[0].1) {
            return 0;
        }
        while idx > 0 && !Self::is_word_boundary(graphemes[idx].1) {
            idx -= 1;
        }
        if idx > 0 && Self::is_word_boundary(graphemes[idx].1) {
            idx += 1;
        }
        idx
    }

    fn next_word_start(&self) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        let graphemes: Vec<(usize, &str)> = self.text.grapheme_indices(true).collect();
        let count = graphemes.len();
        if count == 0 {
            return 0;
        }
        if self.cursor >= count {
            return count;
        }
        let mut idx = self.cursor;
        while idx < count && !Self::is_word_boundary(graphemes[idx].1) {
            idx += 1;
        }
        if idx >= count {
            return count;
        }
        while idx < count && Self::is_word_boundary(graphemes[idx].1) {
            idx += 1;
        }
        idx
    }

    fn next_word_end(&self) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        let graphemes: Vec<(usize, &str)> = self.text.grapheme_indices(true).collect();
        let count = graphemes.len();
        if count == 0 {
            return 0;
        }
        if self.cursor >= count {
            return count;
        }
        let mut idx = self.cursor;
        while idx < count && Self::is_word_boundary(graphemes[idx].1) {
            idx += 1;
        }
        if idx >= count {
            return count;
        }
        while idx < count && !Self::is_word_boundary(graphemes[idx].1) {
            idx += 1;
        }
        idx
    }

    fn kill_word_forward(&mut self) -> bool {
        let word_end = self.next_word_end();
        if word_end <= self.cursor {
            return false;
        }
        let start_byte = grapheme_byte_offset(&self.text, self.cursor);
        let end_byte = grapheme_byte_offset(&self.text, word_end);
        self.text.replace_range(start_byte..end_byte, "");
        true
    }

    /// Rows the input occupies once soft-wrapped to `width`, at most `max_rows`. The
    /// placeholder counts as text that follows the typed one.
    pub fn height(
        &self,
        placeholder: Option<&str>,
        prompt: &str,
        width: u16,
        max_rows: usize,
    ) -> usize {
        let capacity = (width as usize)
            .saturating_sub(crate::tui::widgets::text_layout::display_width(prompt));
        let shown = format!("{}{}", self.text, placeholder.unwrap_or_default());
        visual_rows(&shown, capacity).len().min(max_rows).max(1)
    }

    /// Paints the input soft-wrapped to `width` on at most `max_rows` rows, scrolling
    /// inside them so the cursor row stays visible. The prompt stays on the first row
    /// shown and every row starts after it. The placeholder is laid out as text that
    /// follows the typed text, in its own color; the cursor never enters it. `colors`
    /// are the background, the text and the background of a mouse selection.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        mut ops: &mut RenderOpIRVec,
        placeholder: Option<(&str, crate::tui::theme::Color)>,
        prompt: &str,
        origin: VPPos,
        width: u16,
        max_rows: usize,
        focused: bool,
        colors: (
            crate::tui::theme::Color,
            crate::tui::theme::Color,
            crate::tui::theme::Color,
        ),
    ) {
        use unicode_segmentation::UnicodeSegmentation;
        let prompt_width = crate::tui::widgets::text_layout::display_width(prompt);
        let capacity = (width as usize).saturating_sub(prompt_width).max(1);
        let (color_bg, color_text, color_selection) = colors;
        let text_style = color_text.on(color_bg);
        // The compositor takes a painted cell's *colors* from the current pen
        // (`ApplyColors`/`SetBgColor`), not from the style handed to
        // `PaintTextWithAttributes` — so we set the pen explicitly instead of relying on
        // whatever the previously rendered pane left behind. The cursor is a solid block:
        // the text's colors with the `reverse` attribute, which the terminal swaps even
        // where one of them is its own default color, unknown to Explorer. A bare
        // `reverse` with no pen set would inherit a stale one and could vanish.
        let mut cursor_style = text_style;
        cursor_style.attribs.reverse = Some(tui_style_attrib::Reverse);
        let selection_style = color_text.on(color_selection);
        ops += RenderOpCommon::ApplyColors(Some(text_style));

        let typed = self.text.graphemes(true).count();
        let (placeholder, placeholder_style) = match placeholder {
            Some((text, color)) => (text, color.on(color_bg)),
            None => ("", text_style),
        };
        let shown = format!("{}{placeholder}", self.text);
        let graphemes: Vec<&str> = shown.graphemes(true).collect();
        let cursor = self.cursor.min(typed);
        let selected = self.selection.map_or(0..0, |selection| {
            let index = |byte| {
                use unicode_segmentation::UnicodeSegmentation;
                self.text
                    .grapheme_indices(true)
                    .take_while(|(at, _)| *at < byte)
                    .count()
            };
            index(selection.range.0)..index(selection.range.1)
        });
        let style_at = |index: usize| {
            if focused && index == cursor {
                cursor_style
            } else if selected.contains(&index) {
                selection_style
            } else if index < typed {
                text_style
            } else {
                placeholder_style
            }
        };
        let rows = visual_rows(&shown, capacity);
        let cursor_row = row_of_cursor(&rows, cursor);
        let max_rows = max_rows.max(1);

        let mut scroll = self.scroll.min(rows.len().saturating_sub(max_rows));
        if cursor_row < scroll {
            scroll = cursor_row;
        } else if cursor_row >= scroll + max_rows {
            scroll = cursor_row + 1 - max_rows;
        }
        self.scroll = scroll;
        self.painted = Some(Painted {
            row: origin.row_index.as_usize(),
            col: origin.col_index.as_usize(),
            prompt_width,
            width: width as usize,
            rows: (rows.len() - scroll).min(max_rows),
        });

        if prompt_width > 0 {
            ops += RenderOpCommon::MoveCursorPositionRelTo(origin, vp_col(0) + vp_row(0));
            ops += RenderOpIR::PaintTextWithAttributes(prompt.into(), Some(text_style));
        }

        for (screen_row, (row_idx, visual)) in rows
            .iter()
            .enumerate()
            .skip(scroll)
            .take(max_rows)
            .enumerate()
        {
            ops += RenderOpCommon::MoveCursorPositionRelTo(
                origin,
                vp_col(prompt_width as u16) + vp_row(screen_row as u16),
            );
            let mut pen = None;
            let mut run = String::new();
            let mut run_style = None;
            for (column, gr) in graphemes[visual.start..visual.start + visual.len]
                .iter()
                .enumerate()
            {
                let style = style_at(visual.start + column);
                if Some(style) != run_style {
                    if let Some(style) = run_style {
                        paint_run(ops, &mut run, style, &mut pen);
                    }
                    run_style = Some(style);
                }
                // Measured as one column, and a terminal would jump to its own stop.
                run.push_str(if *gr == "\t" { " " } else { gr });
            }
            if let Some(style) = run_style {
                paint_run(ops, &mut run, style, &mut pen);
            }
            if focused && row_idx == cursor_row && cursor == visual.start + visual.len {
                let row_width: usize = graphemes[visual.start..visual.start + visual.len]
                    .iter()
                    .map(|gr| crate::tui::widgets::text_layout::display_width(gr))
                    .sum();
                ops += RenderOpCommon::MoveCursorPositionRelTo(
                    origin,
                    vp_col((prompt_width + row_width) as u16) + vp_row(screen_row as u16),
                );
                ops += RenderOpCommon::ApplyColors(Some(cursor_style));
                ops += RenderOpIR::PaintTextWithAttributes(" ".into(), Some(cursor_style));
                ops += RenderOpCommon::ApplyColors(Some(text_style));
            }
        }
    }
}

/// A frame is composed op by op, so one op per run of one style rather than one per
/// grapheme is what keeps a long input cheap to paint.
fn paint_run(
    ops: &mut RenderOpIRVec,
    run: &mut String,
    style: TuiStyle,
    pen: &mut Option<TuiStyle>,
) {
    if *pen != Some(style) {
        *ops += RenderOpCommon::ApplyColors(Some(style));
        *pen = Some(style);
    }
    *ops += RenderOpIR::PaintTextWithAttributes(std::mem::take(run).into(), Some(style));
}

fn grapheme_byte_offset(text: &str, grapheme_idx: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    text.grapheme_indices(true)
        .nth(grapheme_idx)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

#[cfg(test)]
mod cursor_render_tests {
    use super::*;
    use crate::tui::theme::Color;

    fn selection() -> Color {
        Color::from_u8(90, 60, 20)
    }

    fn colors() -> (Color, Color) {
        // (color_bg, color_text)
        (Color::from_u8(50, 50, 90), Color::from_u8(220, 220, 255))
    }

    /// The pen in force when the first op painted from `needle` runs. One op may carry a
    /// whole run of graphemes, so the needle is looked for inside each op's text.
    fn pen_before_paint(ops: &RenderOpIRVec, needle: &str) -> Option<TuiStyle> {
        let mut pen = None;
        for op in ops.iter() {
            match op {
                RenderOpIR::Common(RenderOpCommon::ApplyColors(Some(style))) => pen = Some(*style),
                RenderOpIR::PaintTextWithAttributes(text, _) if text.as_str().contains(needle) => {
                    return pen;
                }
                _ => {}
            }
        }
        None
    }

    // The cursor cell must be preceded by an explicit `ApplyColors` that sets the pen to
    // the text's colors, reversed (a block cursor). The compositor reads a painted cell's
    // colors from the current pen, not from the style handed to the paint op, so without
    // this the cursor inherits whatever the previously rendered pane left behind and can
    // vanish in non-top / non-left panes.
    #[test]
    fn end_of_line_cursor_sets_reversed_pen() {
        let (color_bg, color_text) = colors();
        let mut input = InputLine::new();
        let mut ops = RenderOpIRVec::new();
        input.render(
            &mut ops,
            None,
            "",
            vp_col(0) + vp_row(0),
            20,
            1,
            true,
            (color_bg, color_text, selection()),
        );

        let pen = pen_before_paint(&ops, " ").expect("cursor space must set the pen");
        assert_eq!(pen.color_fg, color_text.tui());
        assert_eq!(pen.color_bg, color_bg.tui());
        assert!(pen.attribs.reverse.is_some());
    }

    /// Text and foreground of every painted cell as the terminal shows it, in order: an
    /// op may paint a run of graphemes at one style, so it is split back into them, and a
    /// reversed cell shows its background in front.
    fn painted(ops: &RenderOpIRVec) -> Vec<(String, Option<TuiColor>)> {
        use unicode_segmentation::UnicodeSegmentation;
        let mut cells = Vec::new();
        for op in ops.iter() {
            if let RenderOpIR::PaintTextWithAttributes(text, style) = op {
                let fg = style.and_then(|style| match style.attribs.reverse {
                    Some(_) => style.color_bg,
                    None => style.color_fg,
                });
                for gr in text.as_str().graphemes(true) {
                    cells.push((gr.to_string(), fg));
                }
            }
        }
        cells
    }

    #[test]
    fn placeholder_follows_the_text_in_its_own_color_over_several_rows() {
        let (color_bg, color_text) = colors();
        let weak = Color::from_u8(90, 90, 90);
        let placeholder = " <ref>\nSquash the commits since a ref";
        let mut input = InputLine::new();
        input.set_text("/squash");
        let mut ops = RenderOpIRVec::new();
        input.render(
            &mut ops,
            Some((placeholder, weak)),
            "",
            vp_col(0) + vp_row(0),
            20,
            4,
            true,
            (color_bg, color_text, selection()),
        );

        let painted = painted(&ops);
        let text: String = painted.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(text, "/squash <ref>Squash the commits since a ref");
        assert_eq!(painted[6], ("h".to_string(), color_text.tui()));
        // The cursor sits on the first cell of the placeholder.
        assert_eq!(painted[7], (" ".to_string(), color_bg.tui()));
        assert_eq!(painted[8], ("<".to_string(), weak.tui()));
        assert_eq!(painted.last().map(|(_, color)| *color), Some(weak.tui()));
        let pen = pen_before_paint(&ops, "<").expect("the placeholder must set the pen");
        assert_eq!(pen.color_fg, weak.tui());
        assert_eq!(pen.color_bg, color_bg.tui());

        assert_eq!(input.height(Some(placeholder), "", 20, 4), 3);
        assert_eq!(input.height(Some(placeholder), "", 20, 2), 2);
        assert_eq!(input.height(None, "", 20, 4), 1);
    }

    #[test]
    fn a_tab_is_painted_as_one_space_and_stays_in_the_text() {
        let (color_bg, color_text) = colors();
        let mut input = InputLine::with_text("a\tb");
        let mut ops = RenderOpIRVec::new();
        input.render(
            &mut ops,
            None,
            "",
            vp_col(0) + vp_row(0),
            20,
            1,
            false,
            (color_bg, color_text, selection()),
        );
        let text: String = painted(&ops).into_iter().map(|(text, _)| text).collect();
        assert_eq!(text, "a b");
        assert_eq!(input.text(), "a\tb");
    }

    #[test]
    fn cursor_and_keys_ignore_the_placeholder() {
        let (color_bg, color_text) = colors();
        let weak = Color::from_u8(90, 90, 90);
        let mut input = InputLine::new();
        input.set_text("/squash");
        let mut ops = RenderOpIRVec::new();
        input.render(
            &mut ops,
            Some(("\nSquash the commits", weak)),
            "",
            vp_col(0) + vp_row(0),
            20,
            4,
            true,
            (color_bg, color_text, selection()),
        );

        // The cursor ends the typed row; the placeholder starts on the next one.
        let painted = painted(&ops);
        assert_eq!(painted[7], (" ".to_string(), color_bg.tui()));
        assert_eq!(painted[8], ("S".to_string(), weak.tui()));
        let down = InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Down),
        });
        assert!(!input.handle_key(&down));
        assert_eq!(input.cursor, 7);
        assert_eq!(input.text(), "/squash");
    }

    #[test]
    fn mid_line_cursor_grapheme_sets_reversed_pen() {
        let (color_bg, color_text) = colors();
        let mut input = InputLine::new();
        input.set_text("ab");
        input.cursor = 0;
        let mut ops = RenderOpIRVec::new();
        input.render(
            &mut ops,
            None,
            "",
            vp_col(0) + vp_row(0),
            20,
            1,
            true,
            (color_bg, color_text, selection()),
        );

        let pen = pen_before_paint(&ops, "a").expect("cursor grapheme must set the pen");
        assert_eq!(pen.color_fg, color_text.tui());
        assert_eq!(pen.color_bg, color_bg.tui());
        assert!(pen.attribs.reverse.is_some());
    }

    #[test]
    fn unfocused_input_paints_no_cursor_cell() {
        let (color_bg, color_text) = colors();
        let mut input = InputLine::new();
        let mut ops = RenderOpIRVec::new();
        input.render(
            &mut ops,
            None,
            "",
            vp_col(0) + vp_row(0),
            20,
            1,
            false,
            (color_bg, color_text, selection()),
        );

        assert!(
            !ops.iter().any(|op| matches!(
                op,
                RenderOpIR::PaintTextWithAttributes(s, _) if s.as_str() == " "
            )),
            "an unfocused input must not paint a cursor cell",
        );
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::*;
    use crate::tui::theme::Color;

    fn down() -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Down),
        })
    }

    fn up() -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Up),
        })
    }

    fn spans(text: &str, capacity: usize) -> Vec<(usize, usize)> {
        visual_rows(text, capacity)
            .iter()
            .map(|row| (row.start, row.len))
            .collect()
    }

    #[test]
    fn replacing_the_text_moves_the_cursor_to_its_end() {
        let mut input = InputLine::with_text("abc");
        input.cursor = 1;
        input.set_text("héllo\nyou");
        assert_eq!(input.cursor, 9);
        input.cursor = 4;
        input.clear();
        assert_eq!((input.text(), input.cursor), ("", 0));
        let copy = InputLine::with_text("ab").clone();
        assert_eq!((copy.text(), copy.cursor), ("ab", 2));
    }

    #[test]
    fn rows_wrap_at_capacity_and_follow_newlines() {
        assert_eq!(spans("", 4), [(0, 0)]);
        assert_eq!(spans("abcdef", 4), [(0, 4), (4, 2)]);
        assert_eq!(spans("ab\ncd", 4), [(0, 2), (3, 2)]);
    }

    #[test]
    fn a_full_row_is_followed_by_a_row_for_the_cursor() {
        assert_eq!(spans("abcd", 4), [(0, 4), (4, 0)]);
        assert_eq!(spans("abcd\nef", 4), [(0, 4), (4, 0), (5, 2)]);
    }

    /// Wide graphemes are two columns: a row ends where the next one would not fit.
    #[test]
    fn rows_wrap_by_display_columns() {
        // 4 columns: two wide chars, then the third moves down.
        assert_eq!(spans("日本語", 4), [(0, 2), (2, 1)]);
        // 5 columns: two wide chars and a column left that the third cannot use.
        assert_eq!(spans("日本語", 5), [(0, 2), (2, 1)]);
        // Exactly full by columns, so the cursor gets a row of its own.
        assert_eq!(spans("日本", 4), [(0, 2), (2, 0)]);
        // A grapheme wider than the row stands alone.
        assert_eq!(spans("日", 1), [(0, 1), (1, 0)]);
        // Mixed width: "a日b" at 3 columns is a, 日 | b.
        assert_eq!(spans("a日b", 3), [(0, 2), (2, 1)]);
    }

    #[test]
    fn the_vertical_keys_keep_the_column_in_display_columns() {
        let mut input = InputLine::new();
        input.set_text("日a\nxyz");
        input.cursor = 1;
        assert!(input.handle_key(&down()));
        // The cursor was 2 columns in: under the "z" of "xyz", not the "y".
        assert_eq!(input.cursor, 5);
        assert!(input.handle_key(&up()));
        assert_eq!(input.cursor, 1);
    }

    /// The cursor block after wide text sits past its columns, not past its graphemes.
    #[test]
    fn the_cursor_after_wide_text_sits_past_its_columns() {
        let mut input = InputLine::with_text("日本");
        let mut ops = RenderOpIRVec::new();
        input.render(
            &mut ops,
            None,
            "> ",
            vp_col(0) + vp_row(0),
            10,
            2,
            true,
            (
                Color::from_u8(0, 0, 0),
                Color::from_u8(255, 255, 255),
                Color::from_u8(9, 9, 9),
            ),
        );
        let list: Vec<_> = ops.iter().collect();
        let block = list
            .iter()
            .position(
                |op| matches!(op, RenderOpIR::PaintTextWithAttributes(t, _) if t.as_str() == " "),
            )
            .expect("a cursor block");
        // The prompt is 2 columns and the text 4: the block is at column 6.
        assert!(
            matches!(
                list[block - 2],
                RenderOpIR::Common(RenderOpCommon::MoveCursorPositionRelTo(_, pos))
                    if pos.col_index.as_usize() == 6
            ),
            "{:?}",
            list[block - 2]
        );
    }

    #[test]
    fn height_counts_wrapped_rows_and_respects_the_cap() {
        let mut input = InputLine::new();
        assert_eq!(input.height(None, "> ", 10, 5), 1);
        input.set_text("abcdefghij");
        assert_eq!(input.height(None, "> ", 10, 5), 2);
        input.set_text("a\nb\nc\nd");
        assert_eq!(input.height(None, "", 10, 3), 3);
    }

    #[test]
    fn vertical_keys_are_not_consumed_on_a_single_row() {
        let mut input = InputLine::new();
        input.set_text("abc");
        assert!(!input.handle_key(&up()));
        assert!(!input.handle_key(&down()));
    }

    #[test]
    fn vertical_keys_move_between_rows_keeping_the_column() {
        let mut input = InputLine::new();
        input.set_text("abcdef\ngh\nijkl");
        input.cursor = 5;
        assert!(input.handle_key(&down()));
        assert_eq!(input.cursor, 9, "clamped to the end of the shorter row");
        assert!(input.handle_key(&down()));
        assert_eq!(input.cursor, 12);
        assert!(!input.handle_key(&down()));
        assert!(input.handle_key(&up()));
        assert!(input.handle_key(&up()));
        assert_eq!(input.cursor, 2);
        assert!(!input.handle_key(&up()));
    }

    fn ctrl(ch: char) -> InputEvent {
        InputEvent::Keyboard(KeyPress::WithModifiers {
            key: Key::Character(ch),
            mask: ModifierKeysMask::new().with_ctrl(),
        })
    }

    fn plain(key: SpecialKey) -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(key),
        })
    }

    #[test]
    fn ctrl_a_and_ctrl_e_stay_on_the_line_of_the_cursor() {
        let mut input = InputLine::new();
        input.set_text("abcdef\ngh\n\nijkl");
        input.cursor = 8;
        assert!(input.handle_key(&ctrl('a')));
        assert_eq!(input.cursor, 7);
        assert!(input.handle_key(&ctrl('e')));
        assert_eq!(input.cursor, 9);
        input.cursor = 10;
        assert!(input.handle_key(&ctrl('a')));
        assert_eq!(input.cursor, 10, "an empty line starts at the cursor");
        assert!(input.handle_key(&ctrl('e')));
        assert_eq!(input.cursor, 10);
        assert_eq!(input.text(), "abcdef\ngh\n\nijkl");
    }

    #[test]
    fn ctrl_a_and_ctrl_e_ignore_soft_wrapping() {
        let mut input = InputLine::new();
        input.set_text("abcdefgh\nij");
        input.painted = Some(Painted {
            row: 0,
            col: 0,
            prompt_width: 0,
            width: 4,
            rows: 1,
        });
        input.cursor = 6;
        assert!(input.handle_key(&ctrl('a')));
        assert_eq!(input.cursor, 0);
        input.cursor = 1;
        assert!(input.handle_key(&ctrl('e')));
        assert_eq!(input.cursor, 8);
    }

    #[test]
    fn ctrl_k_kills_to_the_end_of_the_line_then_joins_the_next_one() {
        let mut input = InputLine::new();
        input.set_text("abcdef\ngh\nijkl");
        input.cursor = 2;
        assert!(input.handle_key(&ctrl('k')));
        assert_eq!(input.text(), "ab\ngh\nijkl");
        assert_eq!(input.cursor, 2);
        assert!(input.handle_key(&ctrl('k')));
        assert_eq!(input.text(), "abgh\nijkl");
        assert_eq!(input.cursor, 2);
        input.cursor = 9;
        assert!(!input.handle_key(&ctrl('k')));
        assert_eq!(input.text(), "abgh\nijkl");
    }

    #[test]
    fn ctrl_u_kills_to_the_start_of_the_line_only() {
        let mut input = InputLine::new();
        input.set_text("abcdef\ngh\nijkl");
        input.cursor = 12;
        assert!(input.handle_key(&ctrl('u')));
        assert_eq!(input.text(), "abcdef\ngh\nkl");
        assert_eq!(input.cursor, 10);
        assert!(!input.handle_key(&ctrl('u')));
        assert_eq!(input.text(), "abcdef\ngh\nkl");
    }

    #[test]
    fn ctrl_k_and_ctrl_u_ignore_soft_wrapping() {
        let mut input = InputLine::new();
        input.set_text("abcdefgh\nij");
        input.painted = Some(Painted {
            row: 0,
            col: 0,
            prompt_width: 0,
            width: 4,
            rows: 1,
        });
        input.cursor = 6;
        assert!(input.handle_key(&ctrl('u')));
        assert_eq!(input.text(), "gh\nij");
        input.set_text("abcdefgh\nij");
        input.cursor = 1;
        assert!(input.handle_key(&ctrl('k')));
        assert_eq!(input.text(), "a\nij");
    }

    #[test]
    fn home_and_end_span_the_whole_text() {
        let mut input = InputLine::new();
        input.set_text("abcdef\ngh\nijkl");
        input.cursor = 8;
        assert!(input.handle_key(&plain(SpecialKey::Home)));
        assert_eq!(input.cursor, 0);
        input.cursor = 8;
        assert!(input.handle_key(&plain(SpecialKey::End)));
        assert_eq!(input.cursor, 14);
    }

    #[test]
    fn vertical_keys_follow_soft_wrapping_after_a_render() {
        let mut input = InputLine::new();
        input.set_text("abcdefgh");
        let mut ops = RenderOpIRVec::new();
        let colors = (
            Color::from_u8(0, 0, 0),
            Color::from_u8(255, 255, 255),
            Color::from_u8(90, 60, 20),
        );
        input.render(
            &mut ops,
            None,
            "",
            vp_col(0) + vp_row(0),
            4,
            3,
            true,
            colors,
        );
        input.cursor = 1;
        assert!(input.handle_key(&down()));
        assert_eq!(input.cursor, 5);
    }

    #[test]
    fn render_scrolls_to_keep_the_cursor_row_visible() {
        let mut input = InputLine::new();
        input.set_text("a\nb\nc\nd");
        let mut ops = RenderOpIRVec::new();
        let colors = (
            Color::from_u8(0, 0, 0),
            Color::from_u8(255, 255, 255),
            Color::from_u8(90, 60, 20),
        );
        input.render(
            &mut ops,
            None,
            "",
            vp_col(0) + vp_row(0),
            10,
            2,
            false,
            colors,
        );
        let painted: Vec<&str> = ops
            .iter()
            .filter_map(|op| match op {
                RenderOpIR::PaintTextWithAttributes(text, _) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(painted, ["c", "d"]);
    }
}

#[cfg(test)]
mod binding_tests {
    use super::*;

    fn press(key: Key, mask: ModifierKeysMask) -> InputEvent {
        InputEvent::Keyboard(KeyPress::WithModifiers { key, mask })
    }

    fn ctrl(ch: char) -> InputEvent {
        press(Key::Character(ch), ModifierKeysMask::new().with_ctrl())
    }

    fn alt(ch: char) -> InputEvent {
        press(Key::Character(ch), ModifierKeysMask::new().with_alt())
    }

    fn special(key: SpecialKey) -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(key),
        })
    }

    fn with(text: &str, cursor: usize) -> InputLine {
        let mut input = InputLine::new();
        input.set_text(text);
        input.cursor = cursor;
        input
    }

    #[test]
    fn ctrl_b_and_ctrl_f_move_one_grapheme_like_the_arrows() {
        let mut input = with("ae\u{301}b", 1);
        assert!(input.handle_key(&ctrl('f')));
        assert_eq!(input.cursor, 2);
        assert!(input.handle_key(&ctrl('b')));
        assert!(input.handle_key(&ctrl('b')));
        assert_eq!(input.cursor, 0);
        assert!(!input.handle_key(&ctrl('b')));
        input.cursor = 3;
        assert!(!input.handle_key(&ctrl('f')));
        assert!(input.handle_key(&special(SpecialKey::Left)));
        assert_eq!(input.cursor, 2);
        assert!(input.handle_key(&special(SpecialKey::Right)));
        assert_eq!(input.cursor, 3);
        assert!(!input.handle_key(&special(SpecialKey::Right)));
    }

    #[test]
    fn ctrl_d_and_delete_remove_the_grapheme_under_the_cursor() {
        let mut input = with("ae\u{301}b", 1);
        assert!(input.handle_key(&ctrl('d')));
        assert_eq!(input.text(), "ab");
        assert_eq!(input.cursor, 1);
        assert!(input.handle_key(&special(SpecialKey::Delete)));
        assert_eq!(input.text(), "a");
        assert!(!input.handle_key(&special(SpecialKey::Delete)));
        assert!(!input.handle_key(&ctrl('d')));
        assert_eq!(input.text(), "a");
    }

    #[test]
    fn backspace_removes_the_grapheme_before_the_cursor() {
        let mut input = with("ae\u{301}b", 2);
        assert!(input.handle_key(&special(SpecialKey::Backspace)));
        assert_eq!(input.text(), "ab");
        assert_eq!(input.cursor, 1);
        input.cursor = 2;
        assert!(input.handle_key(&special(SpecialKey::Backspace)));
        assert_eq!(input.text(), "a");
        input.cursor = 0;
        assert!(!input.handle_key(&special(SpecialKey::Backspace)));
    }

    #[test]
    fn ctrl_c_clears_the_input() {
        let mut input = with("abc\ndef", 5);
        input.selection = Some(Selection {
            anchor: 0,
            word: (0, 3),
            range: (0, 3),
        });
        assert!(input.handle_key(&ctrl('c')));
        assert_eq!(input.text(), "");
        assert_eq!(input.cursor, 0);
        assert!(
            input.selection.is_none(),
            "a cleared input keeps no selection"
        );
    }

    #[test]
    fn words_are_walked_with_ctrl_arrows_and_alt_b_f() {
        let ctrl_left = press(
            Key::SpecialKey(SpecialKey::Left),
            ModifierKeysMask::new().with_ctrl(),
        );
        let ctrl_right = press(
            Key::SpecialKey(SpecialKey::Right),
            ModifierKeysMask::new().with_ctrl(),
        );
        for (back, forward) in [(&ctrl_left, &ctrl_right), (&alt('b'), &alt('f'))] {
            let mut input = with("foo bar baz", 7);
            assert!(input.handle_key(back));
            assert_eq!(input.cursor, 4);
            assert!(input.handle_key(back));
            assert_eq!(input.cursor, 0);
            assert!(!input.handle_key(back));
            assert!(input.handle_key(forward));
            assert_eq!(input.cursor, 4);
            input.cursor = 8;
            assert!(input.handle_key(forward));
            assert_eq!(input.cursor, 11);
            assert!(!input.handle_key(forward));
            assert_eq!(input.text(), "foo bar baz");
        }
    }

    #[test]
    fn ctrl_w_and_alt_backspace_kill_the_word_before_the_cursor() {
        let alt_backspace = press(
            Key::SpecialKey(SpecialKey::Backspace),
            ModifierKeysMask::new().with_alt(),
        );
        for event in [ctrl('w'), alt_backspace] {
            let mut input = with("foo bar baz", 7);
            assert!(input.handle_key(&event));
            assert_eq!(input.text(), "foo  baz");
            assert_eq!(input.cursor, 4);
            input.cursor = 0;
            assert!(!input.handle_key(&event));
            let mut input = with("foo bar", 7);
            assert!(input.handle_key(&event));
            assert_eq!(input.text(), "foo ");
            assert_eq!(input.cursor, 4);
        }
    }

    #[test]
    fn alt_d_kills_the_word_after_the_cursor() {
        let mut input = with("foo bar baz", 4);
        assert!(input.handle_key(&alt('d')));
        assert_eq!(input.text(), "foo  baz");
        assert_eq!(input.cursor, 4);
        let mut input = with("foo bar", 5);
        assert!(input.handle_key(&alt('d')));
        assert_eq!(input.text(), "foo b");
        input.cursor = 5;
        assert!(!input.handle_key(&alt('d')));
    }

    #[test]
    fn shift_enter_inserts_a_newline_and_plain_enter_is_left_alone() {
        let mut input = with("ab", 1);
        let shift_enter = press(
            Key::SpecialKey(SpecialKey::Enter),
            ModifierKeysMask::new().with_shift(),
        );
        assert!(input.handle_key(&shift_enter));
        assert_eq!(input.text(), "a\nb");
        assert_eq!(input.cursor, 2);
        assert!(!input.handle_key(&special(SpecialKey::Enter)));
        assert_eq!(input.text(), "a\nb");
    }

    #[test]
    fn characters_are_inserted_at_the_cursor_with_or_without_shift() {
        let mut input = with("ac", 1);
        let plain = InputEvent::Keyboard(KeyPress::Plain {
            key: Key::Character('b'),
        });
        assert!(input.handle_key(&plain));
        let shifted = press(Key::Character('X'), ModifierKeysMask::new().with_shift());
        assert!(input.handle_key(&shifted));
        assert_eq!(input.text(), "abXc");
        assert_eq!(input.cursor, 3);
        let control = InputEvent::Keyboard(KeyPress::Plain {
            key: Key::Character('\u{7}'),
        });
        assert!(!input.handle_key(&control));
        assert_eq!(input.text(), "abXc");
    }

    #[test]
    fn unbound_chords_are_not_consumed() {
        let mut input = with("abc", 1);
        assert!(!input.handle_key(&ctrl('x')));
        assert!(!input.handle_key(&alt('x')));
        let ctrl_alt = press(
            Key::Character('a'),
            ModifierKeysMask::new().with_ctrl().with_alt(),
        );
        assert!(!input.handle_key(&ctrl_alt));
        let ctrl_shift = press(
            Key::Character('a'),
            ModifierKeysMask::new().with_ctrl().with_shift(),
        );
        assert!(!input.handle_key(&ctrl_shift));
        assert!(!input.handle_key(&special(SpecialKey::Tab)));
        assert_eq!(input.text(), "abc");
        assert_eq!(input.cursor, 1);
    }

    #[test]
    fn a_paste_is_inserted_at_the_cursor_and_an_empty_one_is_refused() {
        let mut input = with("ad", 1);
        assert!(input.handle_key(&InputEvent::BracketedPaste("b\nc".to_string())));
        assert_eq!(input.text(), "ab\ncd");
        assert_eq!(input.cursor, 4);
        assert!(!input.handle_key(&InputEvent::BracketedPaste(String::new())));
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use crate::tui::theme::Color;

    fn colors() -> (Color, Color, Color) {
        (
            Color::from_u8(0, 0, 0),
            Color::from_u8(255, 255, 255),
            Color::from_u8(90, 60, 20),
        )
    }

    /// An input holding `text`, painted with `prompt` at row 5 and column 3.
    fn painted(text: &str, prompt: &str, width: u16, max_rows: usize) -> InputLine {
        let mut input = InputLine::with_text(text);
        let mut ops = RenderOpIRVec::new();
        let origin = vp_col(3) + vp_row(5);
        input.render(
            &mut ops,
            None,
            prompt,
            origin,
            width,
            max_rows,
            true,
            colors(),
        );
        input
    }

    fn at(row_index: u16, col_index: u16) -> VPPos {
        vp_col(col_index) + vp_row(row_index)
    }

    /// Background of the pen in force when each grapheme of the text is painted.
    fn backgrounds(input: &mut InputLine) -> Vec<(String, Option<TuiColor>)> {
        let mut ops = RenderOpIRVec::new();
        input.render(
            &mut ops,
            None,
            "",
            vp_col(3) + vp_row(5),
            20,
            3,
            false,
            colors(),
        );
        let mut pen = None;
        let mut cells = Vec::new();
        for op in ops.iter() {
            match op {
                RenderOpIR::Common(RenderOpCommon::ApplyColors(Some(style))) => {
                    pen = style.color_bg;
                }
                RenderOpIR::PaintTextWithAttributes(text, _) => {
                    use unicode_segmentation::UnicodeSegmentation;
                    for gr in text.as_str().graphemes(true) {
                        cells.push((gr.to_string(), pen));
                    }
                }
                _ => {}
            }
        }
        cells
    }

    #[test]
    fn a_press_puts_the_cursor_under_the_mouse_after_the_prompt() {
        let mut input = painted("abcdef\ngh", "> ", 12, 3);
        let now = Instant::now();
        assert!(input.press(at(5, 9), now));
        assert_eq!(input.cursor, 4);
        assert!(input.press(at(5, 3), now), "on the prompt");
        assert_eq!(input.cursor, 0);
        assert!(input.press(at(6, 14), now), "past the end of a row");
        assert_eq!(input.cursor, 9);
        assert!(!input.press(at(4, 9), now), "above the input");
        assert!(!input.press(at(7, 9), now), "below its rows");
        assert!(!input.press(at(5, 15), now), "past its width");
        assert_eq!(input.cursor, 9);
    }

    #[test]
    fn a_press_follows_soft_wrapping_and_the_scroll() {
        let mut input = painted("abcdefgh", "", 4, 3);
        assert!(input.press(at(6, 4), Instant::now()));
        assert_eq!(input.cursor, 5);

        let mut input = painted("a\nb\nc\nd", "", 10, 2);
        assert!(input.press(at(5, 3), Instant::now()));
        assert_eq!(input.cursor, 4, "the first row shown is the third one");
        assert!(!input.press(at(7, 3), Instant::now()));
    }

    /// A wide char that does not fit leaves its row short: a click in the columns it leaves
    /// stays on that row, and so does a vertical move onto it.
    #[test]
    fn a_column_a_wide_char_leaves_empty_stays_on_its_row() {
        // 5 columns: "abcde" fills the first row, "日本" leaves one of the second one short.
        let mut input = painted("abcde日本語z", "", 5, 4);
        let now = Instant::now();
        // The input is painted from column 3: column 4 of the second row.
        assert!(input.press(at(6, 7), now));
        assert_eq!(input.cursor, 6, "本, the last char of the row");
        input.cursor = 4;
        let down = InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Down),
        });
        assert!(input.handle_key(&down));
        assert_eq!(input.cursor, 6, "the second row, not the third");
    }

    /// A press on a wide char, in either of its two columns, puts the cursor on it.
    #[test]
    fn a_press_on_wide_text_lands_on_the_grapheme_under_it() {
        let mut input = painted("日本語", "", 4, 3);
        let now = Instant::now();
        // The input is painted from column 3.
        assert!(input.press(at(5, 5), now));
        assert_eq!(input.cursor, 1, "the first column of 本");
        assert!(input.press(at(5, 6), now));
        assert_eq!(input.cursor, 1, "its second column");
        assert!(input.press(at(6, 4), now));
        assert_eq!(input.cursor, 2, "語 on the second row");
    }

    #[test]
    fn a_drag_selects_whole_words_across_lines_in_both_directions() {
        let mut input = painted("one two\nthree four", "", 20, 3);
        let now = Instant::now();
        assert!(input.press(at(5, 8), now));
        input.drag(at(6, 4));
        assert_eq!(input.release().as_deref(), Some("two\nthree"));
        assert!(!input.selecting());

        assert!(input.press(at(6, 4), now));
        input.drag(at(5, 4));
        assert_eq!(input.release().as_deref(), Some("one two\nthree"));

        assert!(input.press(at(5, 8), now));
        input.drag(at(9, 40));
        assert_eq!(input.release().as_deref(), Some("two\nthree four"));
        assert!(input.press(at(6, 4), now));
        input.drag(at(0, 0));
        assert_eq!(input.release().as_deref(), Some("one two\nthree"));
    }

    #[test]
    fn a_click_copies_nothing_and_a_double_click_takes_the_word() {
        let mut input = painted("one two", "", 20, 1);
        let now = Instant::now();
        assert!(input.press(at(5, 8), now));
        assert_eq!(input.release(), None);
        assert!(input.press(at(5, 8), now + std::time::Duration::from_millis(100)));
        assert_eq!(input.release().as_deref(), Some("two"));
        assert!(input.press(at(5, 8), now + std::time::Duration::from_secs(2)));
        assert_eq!(input.release(), None);
    }

    #[test]
    fn a_press_at_the_end_of_the_text_selects_backwards_only() {
        let mut input = painted("one two", "", 20, 1);
        assert!(input.press(at(5, 15), Instant::now()));
        assert_eq!(input.cursor, 7);
        input.drag(at(5, 4));
        assert_eq!(input.release().as_deref(), Some("one two"));

        let mut empty = painted("", "", 20, 1);
        assert!(empty.press(at(5, 3), Instant::now()));
        empty.drag(at(5, 9));
        assert_eq!(empty.release(), None);
    }

    #[test]
    fn the_selection_is_painted_on_its_own_background() {
        let (color_bg, _, color_selection) = colors();
        let mut input = painted("one two", "", 20, 1);
        assert!(input.press(at(5, 3), Instant::now()));
        input.drag(at(5, 4));
        let cells = backgrounds(&mut input);
        let selected: String = cells
            .iter()
            .filter(|(_, bg)| *bg == color_selection.tui())
            .map(|(text, _)| text.as_str())
            .collect();
        assert_eq!(selected, "one");
        assert_eq!(cells[3], (" ".to_string(), color_bg.tui()));
    }

    #[test]
    fn replacing_the_text_drops_the_selection() {
        let mut input = painted("one two", "", 20, 1);
        assert!(input.press(at(5, 3), Instant::now()));
        input.set_text("x");
        assert!(!input.selecting());
        assert!(input.press(at(5, 3), Instant::now()));
        input.clear();
        assert!(!input.selecting());
        assert!(input.press(at(5, 3), Instant::now()));
        input.cancel_select();
        assert_eq!(input.release(), None);
    }

    #[test]
    fn the_mouse_is_the_inputs_only_on_its_cells_or_while_it_selects() {
        let mut input = painted("one two", "", 20, 1);
        let mouse = |kind, pos| MouseInput {
            pos,
            kind,
            maybe_modifier_keys: None,
        };
        let left = Button::Left;
        assert!(!input.handle_mouse(&mouse(MouseInputKind::MouseDrag(left), at(5, 4))));
        assert!(!input.handle_mouse(&mouse(MouseInputKind::MouseUp(left), at(5, 4))));
        assert!(!input.handle_mouse(&mouse(MouseInputKind::MouseDown(left), at(9, 4))));
        assert!(input.handle_mouse(&mouse(MouseInputKind::MouseDown(left), at(5, 4))));
        assert!(input.selecting());
        assert!(input.handle_mouse(&mouse(MouseInputKind::MouseUp(left), at(9, 40))));
        assert!(!input.selecting());
    }
}
