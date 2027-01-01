//! Which added line a removed line became, and the words that changed between them. A block of
//! removed lines followed by added ones is matched by the words its lines share, in order, so
//! that a line inserted in the middle does not shift every line after it away from the one it
//! replaces.
//!
//! The work is bounded twice, since the lines of a block bound the comparisons but not what
//! each of them costs: a pair of minified files is two lines. Past either limit no line of
//! the block has a partner.
//!
//! Changed white space is left out of the changed words, unless nothing else differs: the two
//! lines would then look the same.

const MAX_LINE_COMBINATIONS: usize = 2500;
const MAX_WORD_COMBINATIONS: usize = 100_000_000;
const MIN_SIMILARITY: f64 = 0.5;

/// Partners are indices into the whole of `lines`; those before `start` are left alone.
pub fn mark_changes(lines: &mut [crate::git::diff::DiffLine], start: usize) {
    use crate::git::diff::DiffKind;
    let mut at = start;
    while at < lines.len() {
        if lines[at].kind != DiffKind::Del {
            at += 1;
            continue;
        }
        let run_end = |from: usize, kind: DiffKind| {
            (from..lines.len())
                .find(|line| lines[*line].kind != kind)
                .unwrap_or(lines.len())
        };
        let added = run_end(at, DiffKind::Del);
        let end = run_end(added, DiffKind::Add);
        for rewrite in rewrites(&lines[at..added], &lines[added..end]) {
            let (old, new) = (at + rewrite.old, added + rewrite.new);
            lines[old].partner = Some(new);
            lines[old].changed = rewrite.old_changed;
            lines[new].partner = Some(old);
            lines[new].changed = rewrite.new_changed;
        }
        at = end;
    }
}

struct Rewrite {
    old: usize,
    new: usize,
    old_changed: Vec<std::ops::Range<usize>>,
    new_changed: Vec<std::ops::Range<usize>>,
}

struct Words<'a> {
    words: Vec<&'a str>,
    tokens: Vec<gix::diff::blob::Token>,
    size: usize,
}

impl<'a> Words<'a> {
    fn of(
        line: &'a crate::git::diff::DiffLine,
        interner: &mut gix::diff::blob::Interner<&'a str>,
    ) -> Self {
        let words = split_words(&line.text[1..]);
        Self {
            tokens: words.iter().map(|word| interner.intern(*word)).collect(),
            size: words.iter().map(|word| visible_size(word)).sum(),
            words,
        }
    }
}

/// Cut by grapheme, not by char, so that no word ends between a letter and its accent.
fn split_words(text: &str) -> Vec<&str> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut words = Vec::new();
    let mut word_start = None;
    for (at, grapheme) in text.grapheme_indices(true) {
        if grapheme.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            word_start.get_or_insert(at);
            continue;
        }
        if let Some(start) = word_start.take() {
            words.push(&text[start..at]);
        }
        words.push(grapheme);
    }
    if let Some(start) = word_start {
        words.push(&text[start..]);
    }
    words
}

fn visible_size(word: &str) -> usize {
    if word.trim().is_empty() {
        0
    } else {
        word.len()
    }
}

fn rewrites(
    old: &[crate::git::diff::DiffLine],
    new: &[crate::git::diff::DiffLine],
) -> Vec<Rewrite> {
    let combinations = old.len() * new.len();
    if combinations == 0 || combinations > MAX_LINE_COMBINATIONS {
        return Vec::new();
    }
    let mut interner = gix::diff::blob::Interner::new(0);
    let old: Vec<Words<'_>> = old
        .iter()
        .map(|line| Words::of(line, &mut interner))
        .collect();
    let new: Vec<Words<'_>> = new
        .iter()
        .map(|line| Words::of(line, &mut interner))
        .collect();
    let count = |side: &[Words<'_>]| side.iter().map(|line| line.words.len()).sum::<usize>();
    if count(&old).saturating_mul(count(&new)) > MAX_WORD_COMBINATIONS {
        return Vec::new();
    }

    let mut diff = gix::diff::blob::Diff::default();
    let similar: Vec<Vec<Option<f64>>> = old
        .iter()
        .map(|old| {
            new.iter()
                .map(|new| similarity(old, new, &mut diff, interner.num_tokens()))
                .collect()
        })
        .collect();
    // `best[i][j]` is the total of the best matching of the lines from `i` and `j` on.
    let mut best = vec![vec![0.0_f64; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            let paired = similar[i][j].map_or(0.0, |similar| similar + best[i + 1][j + 1]);
            best[i][j] = paired.max(best[i + 1][j]).max(best[i][j + 1]);
        }
    }
    let mut found = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        if similar[i][j].is_some_and(|similar| similar + best[i + 1][j + 1] >= best[i][j]) {
            let (old_changed, new_changed) =
                changed_words(&old[i], &new[j], &mut diff, interner.num_tokens());
            found.push(Rewrite {
                old: i,
                new: j,
                old_changed,
                new_changed,
            });
            i += 1;
            j += 1;
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    found
}

fn similarity(
    old: &Words<'_>,
    new: &Words<'_>,
    diff: &mut gix::diff::blob::Diff,
    num_tokens: u32,
) -> Option<f64> {
    let total = old.size + new.size;
    let share = |common: usize| {
        (total > 0)
            .then(|| (2 * common) as f64 / total as f64)
            .filter(|share| *share >= MIN_SIMILARITY)
    };
    // The sizes alone rule most pairs out, without the cost of a diff.
    share(old.size.min(new.size))?;
    diff.compute_with(
        gix::diff::blob::Algorithm::Myers,
        &old.tokens,
        &new.tokens,
        num_tokens,
    );
    let kept = (0..)
        .zip(&old.words)
        .filter(|(index, _)| !diff.is_removed(*index))
        .map(|(_, word)| visible_size(word))
        .sum();
    share(kept)
}

fn changed_words(
    old: &Words<'_>,
    new: &Words<'_>,
    diff: &mut gix::diff::blob::Diff,
    num_tokens: u32,
) -> (Vec<std::ops::Range<usize>>, Vec<std::ops::Range<usize>>) {
    diff.compute_with(
        gix::diff::blob::Algorithm::Myers,
        &old.tokens,
        &new.tokens,
        num_tokens,
    );
    let removed = |index| diff.is_removed(index);
    let added = |index| diff.is_added(index);
    let visible = |words: &[&str], changed: &dyn Fn(u32) -> bool| {
        (0..)
            .zip(words)
            .any(|(index, word)| changed(index) && visible_size(word) > 0)
    };
    let only_space = !visible(&old.words, &removed) && !visible(&new.words, &added);
    (
        changed_ranges(&old.words, only_space, removed),
        changed_ranges(&new.words, only_space, added),
    )
}

fn changed_ranges(
    words: &[&str],
    mark_space: bool,
    changed: impl Fn(u32) -> bool,
) -> Vec<std::ops::Range<usize>> {
    const SIGN: usize = 1;
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    let mut start = SIGN;
    let mut joins = false;
    for (index, word) in (0..).zip(words) {
        let end = start + word.len();
        let space = visible_size(word) == 0;
        if changed(index) && (mark_space || !space) {
            match ranges.last_mut() {
                Some(last) if joins => last.end = end,
                _ => ranges.push(start..end),
            }
            joins = true;
        } else if !space {
            joins = false;
        }
        start = end;
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(text: &str) -> Vec<crate::git::diff::DiffLine> {
        let mut lines = crate::git::diff::classify_diff(text);
        mark_changes(&mut lines, 0);
        lines
    }

    fn partners_of(text: &str) -> Vec<Option<usize>> {
        marked(text).iter().map(|line| line.partner).collect()
    }

    #[test]
    fn a_line_inserted_in_a_block_leaves_the_others_with_their_partners() {
        assert_eq!(
            partners_of(
                "@@ -1,2 +1,3 @@\n\
                 -let a = foo(x);\n\
                 -let b = bar(y);\n\
                 +let a = foo(zed);\n\
                 +// new\n\
                 +let b = bar(w, y);\n"
            ),
            [None, Some(3), Some(5), Some(1), None, Some(2)]
        );
    }

    #[test]
    fn lines_with_little_in_common_are_not_partners() {
        assert_eq!(
            partners_of("@@ -1 +1 @@\n-return None;\n+let total = count(lines);\n"),
            [None; 3]
        );
        assert_eq!(
            partners_of("@@ -1 +1 @@\n-  \n+\n"),
            [None; 3],
            "blank lines share nothing"
        );
    }

    #[test]
    fn the_best_total_wins_over_the_first_similar_line() {
        assert_eq!(
            partners_of("@@ -1 +1,2 @@\n-call(one, two)\n+call(one, six)\n+call(one, two);\n"),
            [None, Some(3), None, Some(1)]
        );
    }

    #[test]
    fn partners_are_counted_from_the_first_line_of_the_list() {
        let text = "@@ -1 +1 @@\n-foo(a)\n+foo(b)\n";
        let mut lines = crate::git::diff::classify_diff(text);
        lines.extend(crate::git::diff::classify_diff(text));
        mark_changes(&mut lines, 3);
        let partners: Vec<_> = lines.iter().map(|line| line.partner).collect();
        assert_eq!(partners, [None, None, None, None, Some(5), Some(4)]);
    }

    #[test]
    fn a_block_of_too_many_lines_has_no_partners() {
        let block = |removed: usize, added: usize| {
            format!(
                "@@ -1 +1 @@\n{}{}",
                "-same\n".repeat(removed),
                "+same\n".repeat(added)
            )
        };
        let paired = |text: &str| partners_of(text).iter().flatten().count();
        assert_eq!(paired(&block(50, 50)), 100);
        assert_eq!(paired(&block(51, 50)), 0);
    }

    #[test]
    fn a_block_of_too_many_words_has_no_partners() {
        let block = |words: usize| {
            let line = ",".repeat(words);
            format!("@@ -1 +1 @@\n-{line}\n+{line}\n")
        };
        assert_eq!(partners_of(&block(10_000)), [None, Some(2), Some(1)]);
        assert_eq!(partners_of(&block(10_001)), [None; 3]);
    }

    fn changed_of(old: &str, new: &str) -> [Vec<String>; 2] {
        let lines = marked(&format!("@@ -1 +1 @@\n-{old}\n+{new}\n"));
        assert_eq!(lines[1].partner, Some(2), "{old:?} became {new:?}");
        [1, 2].map(|line| {
            let line = &lines[line];
            line.changed
                .iter()
                .map(|range| line.text[range.clone()].to_string())
                .collect()
        })
    }

    #[test]
    fn only_the_words_that_differ_are_marked() {
        assert_eq!(
            changed_of("let a = foo(x);", "let a = foo(zed);"),
            [["x"], ["zed"]]
        );
        assert_eq!(
            changed_of("call(a, b, first)", "call(c, b, second)"),
            [["a", "first"], ["c", "second"]]
        );
    }

    #[test]
    fn an_insertion_marks_nothing_on_the_old_line() {
        assert_eq!(
            changed_of("let b = bar(y);", "let b = bar(w, y);"),
            [vec![], vec!["w,".to_string()]]
        );
    }

    #[test]
    fn changed_words_with_only_white_space_between_them_are_one_range() {
        assert_eq!(
            changed_of("the quick fox jumps over", "the slow  cat jumps over"),
            [["quick fox"], ["slow  cat"]]
        );
    }

    #[test]
    fn white_space_is_marked_only_when_nothing_else_differs() {
        assert_eq!(
            changed_of("    foo(a)", "        foo(a)"),
            [vec![], vec!["    ".to_string()]]
        );
        assert_eq!(changed_of("foo(a)  ", "foo(a)"), [vec!["  "], vec![]]);
        assert_eq!(changed_of("  foo(a)", "    foo(b)"), [["a"], ["b"]]);
        assert_eq!(
            changed_of("foo(a)\r", "foo(a)"),
            [Vec::<String>::new(), vec![]],
            "the loader drops the carriage return"
        );
    }

    #[test]
    fn ranges_count_the_sign_expanded_tabs_and_wide_characters() {
        let lines = marked("@@ -1 +1 @@\n-\tlog(\"日本\", a)\n+\tlog(\"日本\", b)\n");
        assert_eq!(lines[2].text, "+    log(\"日本\", b)");
        for line in &lines[1..] {
            assert_eq!(
                line.changed,
                std::slice::from_ref(&(19..20)),
                "{}",
                line.text
            );
        }
    }

    #[test]
    fn a_word_keeps_its_combining_characters() {
        assert_eq!(
            split_words("cafe\u{301}_1 = +\u{301}x"),
            ["cafe\u{301}_1", " ", "=", " ", "+\u{301}", "x"]
        );
    }
}
