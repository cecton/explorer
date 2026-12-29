//! The highlights of one file. A file keeps two kinds, each with the meaning of the view that
//! makes it: whole lines from the source view and `:highlight`, and word-precise stretches of
//! the text from the rendered markdown view. Both views paint both kinds, but a gesture only
//! edits the kind of its own view.

/// Lines `first..=last`, 1-indexed. They name line numbers, so an edit to the file never
/// moves them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "(usize, usize)", into = "(usize, usize)")]
pub struct LineRange {
    pub first: usize,
    pub last: usize,
}

impl From<(usize, usize)> for LineRange {
    fn from((first, last): (usize, usize)) -> Self {
        Self { first, last }
    }
}

impl From<LineRange> for (usize, usize) {
    fn from(range: LineRange) -> Self {
        (range.first, range.last)
    }
}

impl LineRange {
    /// `ranges` with lines `lo..=hi` added, merging what overlaps or touches.
    pub(crate) fn union(ranges: &[LineRange], lo: usize, hi: usize) -> Vec<LineRange> {
        Self::from_half_open(crate::tui::document::add_range(
            &Self::half_open(ranges),
            lo,
            hi + 1,
        ))
    }

    /// `ranges` with lines `lo..=hi` taken out, splitting the ranges it cuts through.
    pub(crate) fn subtract(ranges: &[LineRange], lo: usize, hi: usize) -> Vec<LineRange> {
        Self::from_half_open(crate::tui::document::remove_range(
            &Self::half_open(ranges),
            lo,
            hi + 1,
        ))
    }

    fn half_open(ranges: &[LineRange]) -> Vec<(usize, usize)> {
        ranges
            .iter()
            .map(|range| (range.first, range.last + 1))
            .collect()
    }

    fn from_half_open(ranges: Vec<(usize, usize)>) -> Vec<LineRange> {
        ranges
            .into_iter()
            .map(|(start, end)| (start, end - 1).into())
            .collect()
    }
}

/// A stretch of a file's content, byte offsets `at`. Offsets do not survive an edit above
/// them, so the marked text travels with the mark to find it again. While that text is not
/// in the file `at` is `None`: the mark waits instead of being dropped, so a branch switch
/// or an edit in progress loses no note.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TextMark {
    pub at: Option<(usize, usize)>,
    pub quote: String,
}

impl TextMark {
    pub fn of(content: &str, (start, end): (usize, usize)) -> Option<Self> {
        let quote = content.get(start..end).filter(|quote| !quote.is_empty())?;
        Some(Self {
            at: Some((start, end)),
            quote: quote.to_string(),
        })
    }

    pub fn range(&self) -> Option<(usize, usize)> {
        self.at
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileHighlights {
    pub lines: Vec<LineRange>,
    pub text: Vec<TextMark>,
}

pub static NO_HIGHLIGHTS: FileHighlights = FileHighlights {
    lines: Vec::new(),
    text: Vec::new(),
};

impl FileHighlights {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.text.is_empty()
    }

    /// The marks that `ranges` of `content` make; a range that holds no text makes none.
    pub fn marks_of(ranges: &[(usize, usize)], content: &str) -> Vec<TextMark> {
        ranges
            .iter()
            .filter_map(|&range| TextMark::of(content, range))
            .collect()
    }

    pub fn text_ranges(&self) -> Vec<(usize, usize)> {
        self.text.iter().filter_map(TextMark::range).collect()
    }

    /// The text marks a rendered drag leaves: those `ranges` make, then the unplaced marks,
    /// which a drag cannot reach and so never removes.
    pub fn text_after_drag(&self, ranges: &[(usize, usize)], content: &str) -> Vec<TextMark> {
        let mut marks = Self::marks_of(ranges, content);
        marks.extend(self.lost().cloned());
        marks
    }

    pub fn lost(&self) -> impl Iterator<Item = &TextMark> {
        self.text.iter().filter(|mark| mark.at.is_none())
    }
}

pub(crate) fn reanchor(marks: &mut Vec<TextMark>, content: &str) -> bool {
    let before = marks.clone();
    for mark in marks.iter_mut() {
        if mark
            .at
            .is_some_and(|(start, end)| content.get(start..end) == Some(mark.quote.as_str()))
        {
            continue;
        }
        let found = content.match_indices(mark.quote.as_str()).map(|(at, _)| at);
        let start = match mark.at {
            Some((near, _)) => found.min_by_key(|at| at.abs_diff(near)),
            None => found.min(),
        };
        mark.at = start.map(|start| (start, start + mark.quote.len()));
    }
    let (placed, lost): (Vec<TextMark>, Vec<TextMark>) =
        marks.drain(..).partition(|mark| mark.at.is_some());
    let ranges = placed
        .iter()
        .filter_map(TextMark::range)
        .fold(Vec::new(), |ranges, (lo, hi)| {
            crate::tui::document::add_range(&ranges, lo, hi)
        });
    *marks = FileHighlights::marks_of(&ranges, content);
    marks.extend(lost);
    *marks != before
}

pub(crate) fn files_changed(
    state: &mut crate::tui::state::AppState,
    touched: &crate::signal::FilesChanged,
) {
    let files = std::sync::Arc::clone(&state.files);
    let snapshot = files.load();
    for key in touched.modified.iter().chain(&touched.created) {
        let Some(preview) = state.previews.get(key) else {
            continue;
        };
        let mut marks = preview.highlights.text.clone();
        if marks.is_empty() {
            continue;
        }
        let data = snapshot[key.0].data.read();
        if reanchor(&mut marks, &data.content) {
            state.set_text_highlights(*key, marks);
            state.mark_session_dirty();
        }
    }
}

/// The ranges `text` names, comma-separated lines (`12`) or ranges (`3-7`) of a file of
/// `max` lines; a reversed range (`7-3`) reads as `3-7`, a range ending past the last line
/// is cut to it, one starting past it is skipped, and what is not a line number is
/// skipped. `None` when nothing is left.
pub(crate) fn parse_line_ranges(text: &str, max: usize) -> Option<Vec<LineRange>> {
    if max == 0 {
        return None;
    }
    let mut ranges = Vec::new();
    for spec in text.split(',').map(str::trim) {
        if let Some((start, end)) = spec.split_once('-') {
            let (Ok(start), Ok(end)) = (start.trim().parse::<usize>(), end.trim().parse::<usize>())
            else {
                continue;
            };
            let (low, high) = (start.min(end), start.max(end));
            if low > 0 && low <= max {
                ranges.push((low, high.min(max)).into());
            }
        } else if let Ok(line) = spec.parse::<usize>()
            && line > 0
            && line <= max
        {
            ranges.push((line, line).into());
        }
    }
    (!ranges.is_empty()).then_some(ranges)
}

/// The 1-indexed line ranges of `ranges` as the `highlight` command writes them:
/// `12`, `3-7`, `1-3, 8`.
pub(crate) fn format_line_ranges(ranges: &[LineRange]) -> String {
    ranges
        .iter()
        .map(
            |&LineRange {
                 first: lo,
                 last: hi,
             }| {
                if lo == hi {
                    lo.to_string()
                } else {
                    format!("{lo}-{hi}")
                }
            },
        )
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(ranges: &[(usize, usize)]) -> Vec<LineRange> {
        ranges.iter().map(|&range| range.into()).collect()
    }

    #[test]
    fn line_ranges_merge_when_they_touch_and_split_when_cut() {
        assert_eq!(LineRange::union(&lines(&[(1, 3)]), 4, 6), lines(&[(1, 6)]));
        assert_eq!(
            LineRange::union(&lines(&[(1, 2), (8, 9)]), 5, 5),
            lines(&[(1, 2), (5, 5), (8, 9)])
        );
        assert_eq!(
            LineRange::subtract(&lines(&[(1, 10)]), 4, 6),
            lines(&[(1, 3), (7, 10)])
        );
        assert_eq!(LineRange::subtract(&lines(&[(2, 4)]), 1, 4), lines(&[]));
        assert_eq!(
            LineRange::subtract(&lines(&[(2, 4)]), 4, 9),
            lines(&[(2, 3)])
        );
    }

    fn mark(content: &str, quote: &str) -> TextMark {
        let start = content.find(quote).expect("quoted");
        TextMark {
            at: Some((start, start + quote.len())),
            quote: quote.to_string(),
        }
    }

    fn lost(quote: &str) -> TextMark {
        TextMark {
            at: None,
            quote: quote.to_string(),
        }
    }

    #[test]
    fn a_range_over_no_text_makes_no_mark() {
        let marks = FileHighlights::marks_of(&[(2, 2), (0, 5), (3, 99)], "alpha beta");
        assert_eq!(marks, [mark("alpha beta", "alpha")]);
    }

    #[test]
    fn a_mark_still_on_its_text_stays() {
        let content = "alpha beta gamma";
        let mut marks = vec![mark(content, "beta")];
        assert!(!reanchor(&mut marks, content));
        assert_eq!(marks, [mark(content, "beta")]);
    }

    #[test]
    fn a_mark_follows_its_text_when_lines_are_inserted_above() {
        let before = "alpha beta gamma";
        let after = "new line\nalpha beta gamma";
        let mut marks = vec![mark(before, "beta")];
        assert!(reanchor(&mut marks, after));
        assert_eq!(marks, [mark(after, "beta")]);
    }

    #[test]
    fn a_mark_moves_to_the_occurrence_nearest_where_it_was() {
        let mut marks = vec![TextMark {
            at: Some((8, 11)),
            quote: "one".to_string(),
        }];
        let after = "ab one y one z";
        assert!(reanchor(&mut marks, after));
        assert_eq!(marks[0].at, Some((9, 12)));
    }

    #[test]
    fn a_mark_whose_text_is_gone_stays_unplaced_and_returns_with_its_text() {
        let content = "alpha beta gamma";
        let mut marks = vec![mark(content, "beta"), mark(content, "gamma")];
        assert!(reanchor(&mut marks, "alpha gamma"));
        assert_eq!(marks, [mark("alpha gamma", "gamma"), lost("beta")]);
        assert!(
            !reanchor(&mut marks, "alpha gamma"),
            "still lost, nothing changed"
        );

        assert!(reanchor(&mut marks, content));
        assert_eq!(marks, [mark(content, "beta"), mark(content, "gamma")]);
    }

    #[test]
    fn marks_that_come_to_overlap_are_merged_with_their_text() {
        let content = "alpha beta gamma";
        let mut marks = vec![
            TextMark {
                at: Some((0, 3)),
                quote: "beta".to_string(),
            },
            TextMark {
                at: Some((6, 8)),
                quote: "be".to_string(),
            },
            mark(content, "a gamma"),
        ];
        assert!(reanchor(&mut marks, content));
        assert_eq!(marks, [mark(content, "beta gamma")]);
    }

    #[test]
    fn two_marks_on_the_same_start_keep_the_longer_text() {
        let content = "alpha beta";
        let mut marks = vec![mark(content, "alpha beta"), mark(content, "alpha")];
        assert!(reanchor(&mut marks, content));
        assert_eq!(marks, [mark(content, "alpha beta")]);
    }

    #[test]
    fn a_drag_keeps_the_unplaced_marks() {
        let content = "alpha beta";
        let highlights = FileHighlights {
            lines: Vec::new(),
            text: vec![mark(content, "alpha"), lost("gone")],
        };
        assert_eq!(
            highlights.text_ranges(),
            [(0, 5)],
            "only placed marks are dragged"
        );
        assert_eq!(
            highlights.text_after_drag(&[], content),
            [lost("gone")],
            "a ctrl-drag over every placed mark leaves the lost one"
        );
    }

    #[test]
    fn a_file_rewritten_under_its_marks_moves_them_and_bumps_the_revision() {
        let (_dir, root) = crate::util::test_support::temp_root();
        let path = root.join("a.md");
        std::fs::write(path.as_std_path(), "alpha beta").expect("write");
        let file = crate::loader::LoadedFile::load(path.clone()).expect("load");
        let mut state = crate::tui::state::AppState::for_test_with_files(vec![file], root);
        let key = crate::loader::FileKey(0);
        state.preview_mut(key).highlights.text = vec![mark("alpha beta", "beta")];

        std::fs::write(path.as_std_path(), "one\n\nalpha beta").expect("rewrite");
        let data = crate::loader::read_file_data(&path).expect("read");
        state.files.load()[0].replace_data(data);
        assert_eq!(state.files.load()[0].data.read().revision, 1);
        files_changed(
            &mut state,
            &crate::signal::FilesChanged {
                modified: vec![key],
                ..Default::default()
            },
        );

        assert_eq!(
            state.highlights(key).text,
            [mark("one\n\nalpha beta", "beta")]
        );
        assert!(state.session_dirty);
    }

    #[test]
    fn line_ranges_are_formatted_as_the_command_writes_them() {
        assert_eq!(format_line_ranges(&[]), "");
        assert_eq!(format_line_ranges(&[LineRange::from((12, 12))]), "12");
        assert_eq!(format_line_ranges(&[LineRange::from((3, 7))]), "3-7");
        assert_eq!(
            format_line_ranges(&[LineRange::from((1, 3)), LineRange::from((8, 8))]),
            "1-3, 8"
        );
    }

    #[test]
    fn line_ranges_are_clamped_and_junk_is_skipped() {
        assert_eq!(
            parse_line_ranges("12", 100),
            Some(vec![LineRange::from((12, 12))])
        );
        assert_eq!(
            parse_line_ranges("1-3, 8 ,20-25", 100),
            Some(vec![
                LineRange::from((1, 3)),
                LineRange::from((8, 8)),
                LineRange::from((20, 25))
            ])
        );
        assert_eq!(
            parse_line_ranges("9-4, 50-200", 60),
            Some(vec![LineRange::from((4, 9)), LineRange::from((50, 60))])
        );
        assert_eq!(parse_line_ranges("0, 70, x, 3-", 60), None);
        // A range that starts past the last line is skipped like a line past it.
        assert_eq!(parse_line_ranges("70-80", 60), None);
        assert_eq!(parse_line_ranges("80-70", 60), None);
        assert_eq!(
            parse_line_ranges("70-80, 5", 60),
            Some(vec![LineRange::from((5, 5))])
        );
        assert_eq!(
            parse_line_ranges("x, 5", 60),
            Some(vec![LineRange::from((5, 5))])
        );
        assert_eq!(parse_line_ranges("3-7, 1", 0), None);
    }
}
