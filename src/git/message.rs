//! A commit message cut into what the header shows apart: summary, body, trailers.

const COMMIT_TYPES: &[&str] = &[
    "feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci", "chore", "revert",
];

pub fn commit_type_prefix(summary: &str) -> Option<(&'static str, usize)> {
    let colon = summary.find(':')?;
    let head = &summary[..colon];
    if head.contains(' ') {
        return None;
    }
    let head = head.strip_suffix('!').unwrap_or(head);
    if let Some(open) = head.find('(') {
        if !head.ends_with(')') {
            return None;
        }
        let ty = head.get(..open)?;
        let ty = COMMIT_TYPES.iter().find(|candidate| **candidate == ty)?;
        Some((ty, colon))
    } else {
        let ty = COMMIT_TYPES.iter().find(|candidate| **candidate == head)?;
        Some((ty, colon))
    }
}

/// A commit message cut into the parts the header shows apart: its summary line, the body
/// under it, and the trailer block at the end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitMessage {
    pub summary: String,
    /// The body, with the trailer block taken off its end.
    pub body: String,
    /// `Signed-off-by: …` and friends, in the order they stand.
    pub trailers: Vec<(String, String)>,
}

/// Splits a raw commit message. The trailer block is its last paragraph, and only when
/// every line of that paragraph is a `Token: value` pair, so a body that happens to end in
/// a sentence with a colon in it stays part of the body.
pub fn split_message(message: &str) -> CommitMessage {
    let (summary, rest) = match message.split_once('\n') {
        Some((first, rest)) => (first.trim_end_matches('\r'), rest),
        None => (message.trim_end_matches('\r'), ""),
    };
    let rest = rest.trim_end();
    let cut = trailer_block_start(rest);
    let (body, trailer_text) = rest.split_at(cut);
    CommitMessage {
        summary: summary.to_string(),
        body: body.trim_end().trim_start_matches(['\n', '\r']).to_string(),
        trailers: trailer_text.lines().filter_map(trailer).collect(),
    }
}

/// Where the trailer block of `rest` starts: the first byte of its last paragraph, when
/// every line of that paragraph is a trailer. `rest.len()` when there is none.
fn trailer_block_start(rest: &str) -> usize {
    let mut paragraph_start = rest.len();
    let mut cursor = rest.len();
    while cursor > 0 {
        let line_start = rest[..cursor].rfind('\n').map_or(0, |i| i + 1);
        let line = rest[line_start..cursor].trim_end_matches('\r');
        if line.trim().is_empty() {
            return paragraph_start;
        }
        if trailer(line).is_none() {
            return rest.len();
        }
        paragraph_start = line_start;
        if line_start == 0 {
            return 0;
        }
        // Step onto the newline that ends this line, so the search finds the one before it.
        cursor = line_start - 1;
    }
    paragraph_start
}

/// One `Token: value` trailer line, or `None` when the line is not one: the token is
/// letters, digits and dashes, and a colon and a space come right after it — the space is
/// what keeps a bare URL, whose `//` follows the colon, from reading as a trailer.
fn trailer(line: &str) -> Option<(String, String)> {
    let (token, value) = line.split_once(": ")?;
    if token.is_empty() || !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    Some((token.to_string(), value.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_message_takes_the_summary_the_body_and_the_trailers_apart() {
        let split = split_message(
            "feat: one\n\nA body line.\nA second one.\n\nSigned-off-by: A\nCo-Authored-By: B\n",
        );
        assert_eq!(split.summary, "feat: one");
        assert_eq!(split.body, "A body line.\nA second one.");
        assert_eq!(
            split.trailers,
            vec![
                ("Signed-off-by".to_string(), "A".to_string()),
                ("Co-Authored-By".to_string(), "B".to_string()),
            ]
        );
    }

    #[test]
    fn split_message_keeps_the_body_whole_when_its_last_paragraph_is_not_all_trailers() {
        let split = split_message("feat: one\n\nBody.\nNote: this is prose\n");
        assert_eq!(split.body, "Body.\nNote: this is prose");
        assert!(split.trailers.is_empty());
    }

    #[test]
    fn split_message_reads_a_summary_only_message() {
        for message in ["feat: one", "feat: one\n", "feat: one\n\n\n"] {
            let split = split_message(message);
            assert_eq!(split.summary, "feat: one", "{message:?}");
            assert_eq!(split.body, "", "{message:?}");
            assert!(split.trailers.is_empty(), "{message:?}");
        }
    }

    #[test]
    fn split_message_keeps_a_body_that_is_only_trailers_out_of_the_body() {
        let split = split_message("feat: one\n\nSigned-off-by: A\n");
        assert_eq!(split.body, "");
        assert_eq!(
            split.trailers,
            vec![("Signed-off-by".to_string(), "A".to_string())]
        );
    }

    /// A URL ends in a colon and two slashes, which a trailer's colon never does on its
    /// own: the link stays in the body instead of being read as a `https` trailer.
    #[test]
    fn split_message_leaves_a_last_paragraph_that_is_a_url_in_the_body() {
        let split = split_message("feat: one\n\nSee the notes.\n\nhttps://example.com/a\n");
        assert_eq!(split.body, "See the notes.\n\nhttps://example.com/a");
        assert!(split.trailers.is_empty(), "{:?}", split.trailers);
    }

    #[test]
    fn commit_type_prefix_parses_conventional_summaries() {
        assert_eq!(commit_type_prefix("feat: add pane"), Some(("feat", 4)));
        assert_eq!(
            commit_type_prefix("feat(tui)!: add pane"),
            Some(("feat", 10))
        );
        assert_eq!(commit_type_prefix("fix(scope): x"), Some(("fix", 10)));
        assert_eq!(commit_type_prefix("chore!: x"), Some(("chore", 6)));
        assert_eq!(commit_type_prefix("weird: x"), None);
        assert_eq!(commit_type_prefix("notatype: x"), None);
        assert_eq!(commit_type_prefix("no colon here"), None);
        assert_eq!(commit_type_prefix("feat (x): y"), None);
        assert_eq!(commit_type_prefix(": empty type"), None);
    }
}
