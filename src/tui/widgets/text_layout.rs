pub(crate) fn display_width(text: &str) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    if text.is_ascii() {
        return text.len();
    }
    text.graphemes(true)
        .map(unicode_width::UnicodeWidthStr::width)
        .sum()
}

/// The columns `text` takes when it starts at `column` of its row, tabs reaching their stops.
pub(crate) fn width_at(text: &str, column: usize) -> usize {
    text.split('\t')
        .enumerate()
        .fold(column, |at, (index, piece)| {
            let tab = if index > 0 {
                crate::util::text::tab_columns(at)
            } else {
                0
            };
            at + tab + display_width(piece)
        })
        - column
}

/// `text` with its tabs as spaces, starting at `column` of its row, and the column it ends at.
/// A terminal moves over a tab without painting the cells it skips, so what the last frame had
/// there would show through.
pub(crate) fn expand_tabs(text: &str, column: usize) -> (std::borrow::Cow<'_, str>, usize) {
    use std::borrow::Cow;
    if !text.contains('\t') {
        return (Cow::Borrowed(text), column + display_width(text));
    }
    let mut expanded = String::with_capacity(text.len());
    let mut at = column;
    for (index, piece) in text.split('\t').enumerate() {
        if index > 0 {
            let spaces = crate::util::text::tab_columns(at);
            expanded.extend(std::iter::repeat_n(' ', spaces));
            at += spaces;
        }
        expanded.push_str(piece);
        at += display_width(piece);
    }
    (Cow::Owned(expanded), at)
}

/// Cuts `text` to at most `width` display columns, on a grapheme boundary.
pub(crate) fn truncate(text: &str, width: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if text.is_ascii() {
        let mut end = width.min(text.len());
        // CRLF is one grapheme cluster, two columns: never cut between the two bytes.
        if end > 0 && text.as_bytes()[end - 1] == b'\r' && text.as_bytes().get(end) == Some(&b'\n')
        {
            end -= 1;
        }
        return text[..end].to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        let w = display_width(grapheme);
        if used + w > width {
            break;
        }
        used += w;
        out.push_str(grapheme);
    }
    out
}

/// `path` cut to `width` columns from the left, as git cuts it: the end of a path names
/// the file, the start only the directories it is in.
pub(crate) fn fit_path(path: &str, width: usize) -> String {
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

/// The byte offset where the run of whole graphemes of `text` starting at byte `start` ends
/// once it fills `width` display columns. A grapheme wider than `width` is taken alone, so
/// a row always moves forward.
pub(crate) fn fit_end(text: &str, start: usize, width: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let mut used = 0;
    for (offset, grapheme) in text[start..].grapheme_indices(true) {
        let w = width_at(grapheme, used);
        if used + w > width && offset > 0 {
            return start + offset;
        }
        used += w;
    }
    text.len()
}

/// Word-wraps `text` to `width` display columns. Explicit newlines are kept, and a word
/// longer than a whole line is split on grapheme boundaries. Each line comes with the
/// byte offset in `text` where it starts; it is a slice of `text` from there.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<(usize, &str)> {
    wrap_rows(text, width, width)
}

/// `wrap`, with the first line of the whole text `first` columns wide and every other line
/// `rest`, those after an explicit newline included: a caller that indents its
/// continuation rows asks for the room they have left.
pub(crate) fn wrap_rows(text: &str, first: usize, rest: usize) -> Vec<(usize, &str)> {
    let mut lines = Vec::new();
    let width_of = |lines: &[(usize, &str)]| if lines.is_empty() { first } else { rest }.max(1);
    let mut base = 0;
    use unicode_segmentation::UnicodeSegmentation;
    for paragraph in text.split('\n') {
        let rows_before = lines.len();
        let mut start = base;
        let mut end = base;
        let mut used = 0;
        for (index, word) in paragraph.split_word_bound_indices() {
            let offset = base + index;
            let word_width = width_at(word, used);
            if used + word_width <= width_of(&lines) {
                if end == start {
                    start = offset;
                }
                end = offset + word.len();
                used += word_width;
                continue;
            }
            if word.trim().is_empty() {
                // Zero-width text keeps `used` at 0 yet still belongs to the row; spaces do
                // not.
                let row = text[start..end].trim_end();
                if !row.is_empty() {
                    lines.push((start, row));
                }
                start = offset + word.len();
                end = start;
                used = 0;
                continue;
            }
            if used > 0 {
                // A space run the next word does not fit after leaves no row of its own.
                let row = text[start..end].trim_end();
                if !row.is_empty() {
                    lines.push((start, row));
                }
                end = start;
                used = 0;
            }
            for (at, grapheme) in word.grapheme_indices(true) {
                if used + width_at(grapheme, used) > width_of(&lines) && used > 0 {
                    let row = text[start..end].trim_end();
                    if !row.is_empty() {
                        lines.push((start, row));
                    }
                    end = start;
                    used = 0;
                }
                if end == start {
                    start = offset + at;
                }
                end = offset + at + grapheme.len();
                used += width_at(grapheme, used);
            }
        }
        let row = text[start..end].trim_end();
        // A blank or all-space paragraph is a line the reader meant: it keeps its one row.
        if !row.is_empty() || lines.len() == rows_before {
            lines.push((start, row));
        }
        base += paragraph.len() + 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3bl_tui::GCStringOwned;

    fn gc(text: &str) -> usize {
        GCStringOwned::from(text).display_width().as_usize()
    }

    fn texts(text: &str, width: usize) -> Vec<&str> {
        wrap(text, width)
            .into_iter()
            .map(|(_, line)| line)
            .collect()
    }

    #[test]
    fn display_width_matches_gc_string() {
        let samples = [
            "",
            "hello",
            "héllo wörld",
            "日本語のテキスト",
            "👨‍👩‍👧‍👦 family",
            "e\u{0301}cole",
            "🇧🇪🇫🇷",
            "a\tb",
            "\u{200b}zero width space",
            "❤️ heart",
            "ﾊﾝｶｸ halfwidth",
            "ÀÉÎÕÜ",
            "\u{1b}[31mred",
            "trailing\n",
            " combining \u{0301}",
            "\u{00a0}nbsp",
        ];
        for sample in samples {
            assert_eq!(display_width(sample), gc(sample), "{sample:?}");
            use unicode_segmentation::UnicodeSegmentation;
            for grapheme in sample.graphemes(true) {
                assert_eq!(display_width(grapheme), gc(grapheme), "{grapheme:?}");
            }
        }
    }

    #[test]
    fn display_width_counts_ascii_controls_as_one_column() {
        for sample in ["\t", "\u{0}", "\u{7f}", "a\tb", "\u{1b}[0m"] {
            assert_eq!(display_width(sample), gc(sample), "{sample:?}");
        }
    }

    #[test]
    fn wrap_breaks_on_word_boundaries() {
        assert_eq!(texts("the quick brown fox", 10), ["the quick", "brown fox"]);
    }

    #[test]
    fn wrap_rows_gives_the_first_line_its_own_width() {
        let rows: Vec<&str> = wrap_rows("aaa bbb ccc ddd", 7, 3)
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        assert_eq!(rows, ["aaa bbb", "ccc", "ddd"]);
    }

    #[test]
    fn a_tab_reaches_the_next_stop_from_the_column_it_starts_at() {
        assert_eq!(expand_tabs("a\tb", 0), ("a   b".into(), 5));
        assert_eq!(expand_tabs("\t\tx", 3), ("     x".into(), 9));
        assert_eq!(expand_tabs("日\té", 0), ("日  é".into(), 5));
        assert_eq!(expand_tabs("ab", 3), ("ab".into(), 5));
        for text in ["a\tb", "\t\tx", "日\té", "ab", "", "\t\u{301}"] {
            for column in 0..5 {
                let (expanded, end) = expand_tabs(text, column);
                assert_eq!(width_at(text, column), end - column, "{text:?} at {column}");
                assert_eq!(
                    display_width(&expanded),
                    end - column,
                    "{text:?} at {column}"
                );
            }
        }
    }

    #[test]
    fn wrap_measures_a_tab_up_to_its_stop() {
        assert_eq!(texts("\tab cd", 6), ["\tab", "cd"]);
        assert_eq!(texts("a\tbc", 6), ["a\tbc"]);
        assert_eq!(texts("a\tbc", 5), ["a", "bc"]);
    }

    #[test]
    fn wrap_keeps_explicit_newlines_and_blank_lines() {
        assert_eq!(texts("one\n\ntwo", 10), ["one", "", "two"]);
    }

    #[test]
    fn wrap_gives_no_empty_row_to_spaces_wider_than_a_line() {
        assert_eq!(texts("a          b", 3), ["a", "b"]);
        assert_eq!(texts("          b", 3), ["b"]);
        assert_eq!(texts("          ", 3), [""]);
    }

    #[test]
    fn wrap_gives_no_empty_row_to_spaces_at_a_row_edge() {
        fn rows(text: &str) -> Vec<&str> {
            wrap_rows(text, 3, 3)
                .into_iter()
                .map(|(_, line)| line)
                .collect()
        }
        assert_eq!(rows("ab   "), ["ab"]);
        assert_eq!(rows("  abcde"), ["abc", "de"]);
        assert_eq!(rows("   "), [""]);
        assert_eq!(rows("a\n\nb"), ["a", "", "b"]);
    }

    #[test]
    fn wrap_trims_every_row_and_drops_nothing_but_whitespace() {
        let without_whitespace = |text: &str| {
            text.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
        };
        for text in [
            "a \u{200b}  b",
            "a   \u{200b}   ",
            "\u{200b}          b",
            "ab   ",
            "  abcde",
            "a\n \nb",
            "   ",
            "a \t",
            "\u{a0} ",
            " \t",
            "a\u{a0}b c",
        ] {
            for width in 1..=8 {
                let rows = wrap_rows(text, width, width);
                let kept: String = rows.iter().map(|(_, row)| *row).collect();
                for (start, row) in &rows {
                    assert_eq!(
                        *row,
                        row.trim_end(),
                        "{text:?} at width {width}, row at {start}"
                    );
                }
                assert_eq!(
                    without_whitespace(&kept),
                    without_whitespace(text),
                    "{text:?} at width {width}"
                );
            }
        }
    }

    #[test]
    fn wrap_keeps_zero_width_text_before_spaces_wider_than_a_line() {
        assert_eq!(texts("\u{200b}          b", 3), ["\u{200b}", "b"]);
    }

    #[test]
    fn wrap_splits_words_longer_than_a_line() {
        assert_eq!(texts("abcdefgh ij", 3), ["abc", "def", "gh", "ij"]);
    }

    #[test]
    fn wrap_never_exceeds_the_width() {
        for line in texts("a mix of short and extraordinarily long words, wrapped", 7) {
            assert!(display_width(line) <= 7, "{line:?}");
        }
    }

    #[test]
    fn wrap_lines_are_slices_of_the_text_at_their_offset() {
        let text = "  the quick  brown\n\nextraordinarily héllo wörld, wrapped   ";
        for width in 1..=20 {
            for (start, line) in wrap(text, width) {
                assert_eq!(&text[start..start + line.len()], line, "width {width}");
            }
        }
    }

    #[test]
    fn truncate_cuts_on_grapheme_boundaries() {
        assert_eq!(truncate("héllo wörld", 4), "héll");
        assert_eq!(truncate("abc", 10), "abc");
        assert_eq!(truncate("abcdef", 3), "abc");
        assert_eq!(truncate("\u{1b}[31m", 2), "\u{1b}[");
        assert_eq!(truncate("日本語", 4), "日本");
        assert_eq!(truncate("日本語", 0), "");
        assert_eq!(truncate("\r\n", 1), "");
        assert_eq!(truncate("a\r\nb", 2), "a");
    }

    #[test]
    fn a_path_is_cut_on_grapheme_boundaries() {
        // The accent is a second char of its grapheme: cut between them, it would start
        // the path's end with a lone combining mark.
        assert_eq!(fit_path("cafe\u{301}.rs", 6), "....rs");
    }
}
