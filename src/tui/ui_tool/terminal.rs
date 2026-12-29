//! A terminal pane's text for the `ui` tool: its lines numbered from the first of the
//! scrollback to the last of the screen, plain or with the cells' styles re-encoded as SGR.
//!
//! The PTY reader takes the pane's lock to feed output, so a whole-scrollback walk takes it
//! one chunk at a time: a long history must not stall the terminal while it is searched.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// Lines a grep reads under one lock.
const GREP_CHUNK: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Plain,
    Styled,
}

/// Line `index` of scrollback plus screen, line 0 being the oldest of the scrollback.
fn line(buf: &OfsBufVT100, index: usize) -> Option<&[PixelChar]> {
    let history = buf.get_history_len();
    // Scrolled back so that the line is the top row, unless it is on the live screen.
    let back = history.saturating_sub(index);
    let row = u16::try_from(index + back - history).ok()?;
    buf.get_active_screen_buffer()
        .get_row_with_scrollback(vp_row(row), scrollback_amount(back))
}

/// Lines of scrollback plus screen, the blank rows under the last written one left out.
pub(crate) fn line_count(buf: &OfsBufVT100) -> usize {
    let mut count = buf.get_history_len() + buf.get_window_size().row_height.as_usize();
    while count > 0
        && line(buf, count - 1).is_none_or(|cells| render(cells, Mode::Plain).is_empty())
    {
        count -= 1;
    }
    count
}

/// The text of line `index`, empty past the end.
pub(crate) fn text(buf: &OfsBufVT100, index: usize, mode: Mode) -> String {
    line(buf, index).map_or_else(String::new, |cells| render(cells, mode))
}

/// The text of a row of cells, trailing blanks cut. A `Void` cell paints nothing: it is the
/// second column of a wide character.
pub(crate) fn render(cells: &[PixelChar], mode: Mode) -> String {
    let end = cells
        .iter()
        .rposition(|cell| match cell {
            PixelChar::PlainText { display_char, .. } => *display_char != ' ',
            PixelChar::Spacer | PixelChar::Void => false,
        })
        .map_or(0, |last| last + 1);
    let default = sgr(&TuiStyle::default());
    let mut pen = default.clone();
    let mut out = String::new();
    for cell in &cells[..end] {
        let (ch, style) = match cell {
            PixelChar::PlainText {
                display_char,
                style,
            } => (*display_char, *style),
            PixelChar::Spacer => (' ', TuiStyle::default()),
            PixelChar::Void => continue,
        };
        if mode == Mode::Styled {
            let wanted = sgr(&style);
            if wanted != pen {
                out.push_str(&wanted);
                pen = wanted;
            }
        }
        out.push(ch);
    }
    if pen != default {
        out.push_str(&default);
    }
    out
}

/// The SGR sequence that sets exactly `style` from any state: a reset, then what it adds.
fn sgr(style: &TuiStyle) -> String {
    let attribs = &style.attribs;
    let mut codes = vec!["0".to_string()];
    for (on, code) in [
        (attribs.bold.is_some(), "1"),
        (attribs.dim.is_some(), "2"),
        (attribs.italic.is_some(), "3"),
        (attribs.underline.is_some(), "4"),
        (attribs.blink.is_some(), "5"),
        (attribs.reverse.is_some(), "7"),
        (attribs.hidden.is_some(), "8"),
        (attribs.strikethrough.is_some(), "9"),
        (attribs.overline.is_some(), "53"),
    ] {
        if on {
            codes.push(code.to_string());
        }
    }
    codes.extend(style.color_fg.map(|color| color_code(color, 30, 90, 38)));
    codes.extend(style.color_bg.map(|color| color_code(color, 40, 100, 48)));
    format!("\x1b[{}m", codes.join(";"))
}

fn color_code(color: TuiColor, base: u8, bright: u8, extended: u8) -> String {
    match color {
        TuiColor::Ansi(AnsiValue { index }) if index < 8 => (base + index).to_string(),
        TuiColor::Ansi(AnsiValue { index }) if index < 16 => (bright + index - 8).to_string(),
        TuiColor::Ansi(AnsiValue { index }) => format!("{extended};5;{index}"),
        TuiColor::Rgb(RgbValue { red, green, blue }) => {
            format!("{extended};2;{red};{green};{blue}")
        }
    }
}

/// One line about the pane for `windows`.
pub(crate) fn describe(
    pane: &crate::tui::panes::terminal::state::TerminalPane,
    grabbed: bool,
) -> String {
    let buf = &pane.ofs_buf;
    let mut out = format!("terminal in {}", pane.cwd);
    if let Some(title) = &pane.title {
        out.push_str(&format!(", titled {title:?}"));
    }
    match &pane.command {
        Some(command) => out.push_str(&format!(", command `{command}`")),
        None => out.push_str(", interactive shell"),
    }
    match (pane.exited, pane.exit_code, &pane.exit_signal) {
        (false, _, _) => out.push_str(", running"),
        (true, _, Some(signal)) => out.push_str(&format!(", killed by {signal}")),
        (true, Some(code), None) => out.push_str(&format!(", exited with code {code}")),
        (true, None, None) => out.push_str(", exited"),
    }
    out.push_str(&format!("; {} lines", line_count(buf)));
    if buf.get_terminal_mode().active_screen_buffer == ActiveScreenBuffer::Alternate {
        out.push_str(", full-screen program (alternate screen, no scrollback)");
    }
    let back = pane.scroll_offset.min(buf.get_history_len());
    if back > 0 {
        out.push_str(&format!(", scrolled back {back} lines"));
    }
    if grabbed {
        out.push_str(", keyboard grabbed");
    }
    out
}

/// The rows the pane shows, scrolled back as far as the user scrolled it.
pub(crate) fn screen(
    pane: &crate::tui::panes::terminal::state::TerminalPane,
    mode: Mode,
) -> String {
    let buf = &pane.ofs_buf;
    let history = buf.get_history_len();
    let back = pane.scroll_offset.min(history);
    let top = history - back;
    let height = buf.get_window_size().row_height.as_usize();
    let mut rows: Vec<String> = (top..top + height).map(|i| text(buf, i, mode)).collect();
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    let total = line_count(buf);
    if rows.is_empty() {
        return format!("[the screen is blank; {total} lines in all]\n");
    }
    let mut out = format!("[screen: lines {}-{} of {total}", top + 1, top + rows.len());
    if back > 0 {
        out.push_str(&format!(", scrolled back {back} lines from the bottom"));
    }
    out.push_str("]\n");
    for (i, row) in rows.iter().enumerate() {
        out.push_str(&format!("{}\t{row}\n", top + i + 1));
    }
    out
}

/// Where the regex matched in one terminal.
pub(crate) struct Hits {
    /// The line indices that matched, at most the cap the search was given.
    pub(crate) lines: Vec<usize>,
    /// Whether matches past the cap were left out.
    pub(crate) more: bool,
}

/// The lines of `pane` that `regex` matches, at most `cap`. The text is copied a chunk at a
/// time under the lock and searched outside it.
pub(crate) fn search(
    pane: &parking_lot::Mutex<crate::tui::panes::terminal::state::TerminalPane>,
    regex: &regex::Regex,
    cap: usize,
) -> Hits {
    let total = line_count(&pane.lock().ofs_buf);
    let mut lines = Vec::new();
    let mut start = 0;
    while start < total {
        let end = (start + GREP_CHUNK).min(total);
        let chunk: Vec<String> = {
            let pane = pane.lock();
            (start..end)
                .map(|i| text(&pane.ofs_buf, i, Mode::Plain))
                .collect()
        };
        for (offset, line) in chunk.iter().enumerate() {
            if regex.is_match(line) {
                if lines.len() == cap {
                    return Hits { lines, more: true };
                }
                lines.push(start + offset);
            }
        }
        start = end;
    }
    Hits { lines, more: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::panes::terminal::state::TerminalPane;

    fn pane(rows: u16, bytes: &str) -> TerminalPane {
        let (mut pane, _rx) = TerminalPane::for_test(vp_width(20) + vp_height(rows));
        let _unused = pane.ofs_buf.apply_ansi_bytes(bytes);
        pane
    }

    fn numbered(count: usize) -> String {
        (1..=count)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\r\n")
    }

    #[test]
    fn lines_are_numbered_from_the_oldest_of_the_scrollback_to_the_screen() {
        let pane = pane(3, &numbered(10));
        let buf = &pane.ofs_buf;
        assert_eq!(buf.get_history_len(), 7);
        assert_eq!(line_count(buf), 10);
        let all: Vec<String> = (0..10).map(|i| text(buf, i, Mode::Plain)).collect();
        assert_eq!(
            all,
            (1..=10).map(|n| format!("line {n}")).collect::<Vec<_>>()
        );
        assert_eq!(text(buf, 10, Mode::Plain), "");
    }

    #[test]
    fn blank_rows_under_the_last_written_one_are_not_counted() {
        let written = pane(5, "one\r\ntwo");
        assert_eq!(line_count(&written.ofs_buf), 2);
        let empty = pane(5, "");
        assert_eq!(line_count(&empty.ofs_buf), 0);
    }

    #[test]
    fn the_screen_is_what_the_user_sees_scrolled_back_or_not() {
        let mut pane = pane(3, &numbered(10));
        assert_eq!(
            screen(&pane, Mode::Plain),
            "[screen: lines 8-10 of 10]\n8\tline 8\n9\tline 9\n10\tline 10\n"
        );
        pane.scroll_offset = 5;
        assert_eq!(
            screen(&pane, Mode::Plain),
            "[screen: lines 3-5 of 10, scrolled back 5 lines from the bottom]\n\
             3\tline 3\n4\tline 4\n5\tline 5\n"
        );
    }

    #[test]
    fn styled_text_sets_each_style_once_and_resets_at_the_end_of_the_line() {
        let pane = pane(2, "a\x1b[1;31mbc\x1b[0m d\x1b[38;2;1;2;3mé\x1b[0m");
        assert_eq!(text(&pane.ofs_buf, 0, Mode::Plain), "abc dé");
        assert_eq!(
            text(&pane.ofs_buf, 0, Mode::Styled),
            "a\x1b[0;1;31mbc\x1b[0m d\x1b[0;38;2;1;2;3mé\x1b[0m"
        );
    }

    #[test]
    fn extended_and_bright_colors_are_spelled_as_a_terminal_reads_them() {
        let pane = pane(2, "\x1b[92;44mx\x1b[38;5;200;48;5;9my\x1b[0m");
        assert_eq!(
            text(&pane.ofs_buf, 0, Mode::Styled),
            "\x1b[0;92;44mx\x1b[0;38;5;200;101my\x1b[0m"
        );
    }

    #[test]
    fn a_search_finds_lines_across_chunks_and_stops_at_its_cap() {
        let pane = parking_lot::Mutex::new(pane(3, &numbered(2500)));
        let regex = regex::Regex::new(r"^line \d*5$").unwrap();
        let hits = search(&pane, &regex, 1000);
        assert_eq!(hits.lines.len(), 250);
        assert!(!hits.more);
        assert_eq!(hits.lines[0], 4);
        assert_eq!(hits.lines[249], 2494);
        let capped = search(&pane, &regex, 3);
        assert_eq!(capped.lines, vec![4, 14, 24]);
        assert!(capped.more);
    }

    #[test]
    fn the_description_says_what_runs_and_where_the_view_is() {
        let mut pane = pane(3, &numbered(10));
        pane.command = Some("cargo build".to_string());
        pane.scroll_offset = 2;
        let described = describe(&pane, true);
        assert!(
            described.contains("command `cargo build`, running; 10 lines"),
            "{described}"
        );
        assert!(described.contains("scrolled back 2 lines"), "{described}");
        assert!(described.ends_with("keyboard grabbed"), "{described}");
        pane.exited = true;
        pane.exit_code = Some(101);
        assert!(describe(&pane, false).contains("exited with code 101"));
    }
}
