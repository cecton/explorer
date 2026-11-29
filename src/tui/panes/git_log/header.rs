#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::sync::Arc;

/// One row of the fixed block above a commit's body: what the header says about the commit
/// itself, which does not scroll with it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum HeaderRow {
    /// `commit <hash>`, with the refs right-aligned: the row a `git show` opens with.
    Commit,
    Author,
    /// Only when the commit was committed by someone else, or at another time.
    Committer,
    Trailer(usize),
    Subject,
}

pub(crate) fn header_rows(
    header: &crate::git::CommitHeader,
    message: &crate::git::CommitMessage,
) -> Vec<HeaderRow> {
    let mut rows = vec![HeaderRow::Commit, HeaderRow::Author];
    // A rebase, an amend, or a patch applied by someone else, is what makes the two
    // signatures differ in name, address or time.
    if header.committer != header.author {
        rows.push(HeaderRow::Committer);
    }
    rows.extend((0..message.trailers.len()).map(HeaderRow::Trailer));
    rows.push(HeaderRow::Subject);
    rows
}

/// What clicking `row` copies.
pub(crate) fn field_value(header: &crate::git::CommitHeader, row: HeaderRow) -> Option<String> {
    let message = crate::git::split_message(&header.message);
    Some(match row {
        HeaderRow::Commit => hex::encode(header.id),
        HeaderRow::Author => format!("{} <{}>", header.author.name, header.author.email),
        HeaderRow::Committer => format!("{} <{}>", header.committer.name, header.committer.email),
        HeaderRow::Trailer(index) => message.trailers.get(index)?.1.clone(),
        HeaderRow::Subject => message.summary,
    })
}

/// Asks for the frame that turns a copy flash off: the click's own frame cannot, since the
/// flash has not started yet when it is painted.
pub(crate) fn spawn_flash_end(main_tx: crate::signal::MainTx) {
    use crate::signal::AppSignal;
    tokio::spawn(async move {
        tokio::time::sleep(crate::tui::panes::git_log::COPIED_FLASH).await;
        crate::signal::try_send(&main_tx, AppSignal::Redraw);
    });
}

/// The commit's header out of the cache, when it has arrived.
pub(crate) fn header_of(
    state: &crate::tui::state::AppState,
    id: [u8; 20],
) -> Option<Arc<crate::git::CommitHeader>> {
    use crate::tui::state::CommitLoad;
    match state.commit_headers.get(id) {
        Some(CommitLoad::Ready(header)) => Some(Arc::clone(header)),
        _ => None,
    }
}

/// What the detail area under a log's rows holds in a frame.
pub(crate) struct Detail<'a> {
    /// First pane row the detail area owns.
    pub(crate) first_row: usize,
    pub(crate) pane_width: usize,
    /// The columns the body's text may use: `pane_width` less the scrollbar's column.
    pub(crate) body_width: usize,
    pub(crate) block: &'a [HeaderRow],
    pub(crate) block_rows: usize,
    pub(crate) header: Option<&'a crate::git::CommitHeader>,
    pub(crate) message: Option<&'a crate::git::CommitMessage>,
    pub(crate) refs: &'a [crate::git::GitRef],
    pub(crate) body: &'a [crate::tui::widgets::markdown::MdLine],
    /// Rows the detail area owns.
    pub(crate) rows: usize,
    pub(crate) error: Option<&'a str>,
    /// The index in the block of the row a click last copied.
    pub(crate) copied: Option<usize>,
    pub(crate) scroll: usize,
    /// The byte range of the body a drag covers, if one is in progress.
    pub(crate) selection: Option<&'a (usize, usize)>,
}

/// What a frame painted in the detail area: where the block and the body landed, and how
/// many rows the body got.
pub(crate) struct Painted {
    pub(crate) body_row: usize,
    pub(crate) body_rows: usize,
}

pub(crate) fn paint_detail(
    render_ops: &mut RenderOpIRVec,
    theme: &crate::tui::theme::HelixTheme,
    origin: VPPos,
    detail: &Detail,
) -> Painted {
    let bg = theme.ui.background;
    let bg_style = theme.ui.text.on(bg);
    let mut row = detail.first_row;
    match (detail.header, detail.message) {
        (Some(header), Some(message)) => {
            let labels = label_width(detail.block, message);
            for (index, kind) in detail.block[..detail.block_rows].iter().enumerate() {
                let flashed = detail.copied == Some(index);
                paint_block_row(
                    render_ops,
                    theme,
                    origin,
                    row,
                    detail.pane_width,
                    header,
                    message,
                    detail.refs,
                    *kind,
                    labels,
                    flashed,
                );
                row += 1;
            }
        }
        _ => {
            if let Some(error) = detail.error {
                crate::tui::widgets::text_row::paint_row(
                    render_ops,
                    origin,
                    row,
                    detail.pane_width,
                    bg_style,
                    &[(format!("error: {error}"), theme.ui.error.on(bg))],
                );
                row += 1;
            }
        }
    }
    let body_row = row;
    // Whatever the block left of the area, up to the rows the body has.
    let body_rows = (detail.first_row + detail.rows).saturating_sub(body_row);
    let marks = match detail.selection {
        Some(range) => crate::tui::widgets::markdown::Marks {
            ranges: std::slice::from_ref(range),
            bg: theme.ui.selection,
            keep_fg: false,
        },
        None => crate::tui::widgets::markdown::Marks::none(bg),
    };
    for row_offset in 0..body_rows {
        let line = detail.body.get(detail.scroll + row_offset);
        crate::tui::widgets::markdown::paint_row(
            render_ops,
            origin,
            body_row + row_offset,
            line.map_or(&[][..], |line| &line.spans),
            &crate::tui::widgets::markdown::RowColors {
                fg: theme.ui.text,
                bg: line.and_then(|line| line.bg).unwrap_or(bg),
            },
            &marks,
            detail.body_width,
        );
    }
    // Without a header there is no description to scroll, so no scrollbar and no hit area.
    let scrollable = detail.header.is_some() && detail.message.is_some();
    Painted {
        body_row,
        body_rows: if scrollable { body_rows } else { 0 },
    }
}

/// The columns the labels of the block take: the widest one, capped, so a long trailer
/// token overflows by a space rather than pushing every value across the pane.
pub(crate) fn label_width(block: &[HeaderRow], message: &crate::git::CommitMessage) -> usize {
    let width_of = crate::tui::widgets::text_layout::display_width;
    block
        .iter()
        .map(|row| match row {
            HeaderRow::Commit => 0,
            HeaderRow::Author => width_of("Author:"),
            HeaderRow::Committer => width_of("Committer:"),
            HeaderRow::Trailer(index) => message
                .trailers
                .get(*index)
                .map_or(0, |(token, _)| width_of(token) + 1),
            HeaderRow::Subject => width_of("Subject:"),
        })
        .max()
        .unwrap_or(0)
        .min(crate::tui::panes::git_log::LABEL_COLUMNS)
}

/// `Label: name <email>` from the label column, with the date at half the pane's width.
pub(crate) fn signature_runs(
    label: &str,
    sig: &crate::git::Signature,
    labels: usize,
    pane_width: usize,
    theme: &crate::tui::theme::HelixTheme,
    bg: crate::tui::theme::Color,
    value_style: TuiStyle,
) -> Vec<(String, TuiStyle)> {
    let muted = theme.color_for_scope("comment").on(bg);
    let plain = theme.ui.text.on(bg);
    let width_of = crate::tui::widgets::text_layout::display_width;
    let value = format!("{} <{}>", sig.name, sig.email);
    let value_at = labels + 1;
    let date_at = pane_width * crate::tui::panes::git_log::DATE_COLUMN_PERCENT / 100;
    let mut runs = vec![
        (format!("{label:<labels$} ", label = label), muted),
        (value.clone(), value_style),
    ];
    let value_width = width_of(&value);
    if date_at > value_at + value_width {
        // The gap the date is pushed across is not part of the value a click copies.
        runs.push((" ".repeat(date_at - value_at - value_width), plain));
        runs.push((sig.date.clone(), muted));
    } else if date_at > value_at + 8 {
        // Too narrow for both at their own columns: the name gives way, cut with an ellipsis.
        let room = date_at - value_at;
        runs[1].0 = format!(
            "{}…",
            crate::tui::widgets::text_layout::truncate(&value, room.saturating_sub(1))
        );
        runs.push((" ".to_string(), plain));
        runs.push((sig.date.clone(), muted));
    }
    runs
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_block_row(
    render_ops: &mut RenderOpIRVec,
    theme: &crate::tui::theme::HelixTheme,
    origin: VPPos,
    row: usize,
    pane_width: usize,
    header: &crate::git::CommitHeader,
    message: &crate::git::CommitMessage,
    refs: &[crate::git::GitRef],
    kind: HeaderRow,
    labels: usize,
    flashed: bool,
) {
    // The block wears the theme's prompt stripe, so it reads as a card between the list and
    // the description — and so the row the description begins on is where the stripe ends.
    let bg = theme.ui.prompt;
    let bg_style = theme.ui.text.on(bg);
    let muted = theme.color_for_scope("comment").on(bg);
    let value_style = if flashed {
        crate::tui::widgets::contrast::ensure_readable_fg(theme.ui.text, theme.ui.selection)
            .on(theme.ui.selection)
    } else {
        theme.ui.text.on(bg)
    };
    // A copied value is marked, not its row: the stripe stays the pane's, so the refs of the
    // `commit` row are not read as copied along with the hash beside them.
    crate::tui::widgets::text_row::paint_row(render_ops, origin, row, pane_width, bg_style, &[]);
    let runs: Vec<(String, TuiStyle)> = match kind {
        HeaderRow::Commit => {
            // `commit <hash>`, with the refs at the right edge: the separator between the
            // list and the header, as `git show` opens.
            let accent = theme.ui.cursor.on(bg);
            let mut runs = vec![
                ("commit ".to_string(), muted),
                (hex::encode(header.id), accent),
            ];
            if flashed {
                runs[1].1 = value_style;
            }
            // The refs get what the hash left, so they never paint over it in a narrow pane.
            let already = crate::tui::widgets::text_layout::display_width("commit ")
                + crate::tui::widgets::text_layout::display_width(&hex::encode(header.id));
            let spare = pane_width.saturating_sub(already).saturating_sub(2);
            let labels = crate::tui::panes::git_log::list::row_labels(false, spare, refs);
            if !labels.runs().is_empty() {
                let start = pane_width.saturating_sub(labels.width());
                let right = labels.styled_runs(theme, bg);
                crate::tui::widgets::text_row::paint_runs(
                    render_ops, origin, row, start, &right, pane_width,
                );
            }
            runs
        }
        HeaderRow::Author => signature_runs(
            "Author:",
            &header.author,
            labels,
            pane_width,
            theme,
            bg,
            value_style,
        ),
        HeaderRow::Committer => signature_runs(
            "Committer:",
            &header.committer,
            labels,
            pane_width,
            theme,
            bg,
            value_style,
        ),
        HeaderRow::Trailer(index) => {
            let Some((token, value)) = message.trailers.get(index) else {
                return;
            };
            let label = format!("{token}:");
            vec![
                (format!("{label:<labels$} "), muted),
                (value.clone(), value_style),
            ]
        }
        HeaderRow::Subject => vec![
            (format!("{:<labels$} ", "Subject:"), muted),
            (
                message.summary.clone(),
                crate::tui::widgets::contrast::ensure_readable_fg(
                    theme.ui.text,
                    if flashed { theme.ui.selection } else { bg },
                )
                .on_bold(if flashed { theme.ui.selection } else { bg }),
            ),
        ],
    };
    crate::tui::widgets::text_row::paint_runs(render_ops, origin, row, 0, &runs, pane_width);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::panes::git_log::LABEL_COLUMNS;
    use crate::tui::panes::git_log::test_support::*;

    /// The `commit` row opens the block, the subject closes it, and the committer takes a row
    /// of its own only when it is someone else or another time than the author.
    #[test]
    fn the_header_block_opens_with_the_commit_row_and_ends_with_the_subject() {
        use crate::git::Signature;
        let author = signature("test", "test@example.com", (0, 0));
        let rows_of = |committer: Signature| {
            crate::tui::panes::git_log::header::header_rows(
                &crate::git::CommitHeader {
                    id: [7u8; 20],
                    author: author.clone(),
                    committer,
                    message: String::new(),
                },
                &message_with(1),
            )
        };
        let without_committer = vec![
            HeaderRow::Commit,
            HeaderRow::Author,
            HeaderRow::Trailer(0),
            HeaderRow::Subject,
        ];
        let with_committer = vec![
            HeaderRow::Commit,
            HeaderRow::Author,
            HeaderRow::Committer,
            HeaderRow::Trailer(0),
            HeaderRow::Subject,
        ];
        assert_eq!(rows_of(author.clone()), without_committer);
        assert_eq!(
            rows_of(signature("test", "test@example.com", (60, 0))),
            with_committer,
            "another time"
        );
        assert_eq!(
            rows_of(signature("other", "test@example.com", (0, 0))),
            with_committer,
            "another name"
        );
        assert_eq!(
            rows_of(signature("test", "other@example.com", (0, 0))),
            with_committer,
            "another address"
        );
    }

    #[test]
    fn the_detail_area_cuts_the_block_from_the_bottom_and_the_body_takes_the_rest() {
        // A five-row block in a six-row area: the body gets the row that is left.
        assert_eq!(
            crate::tui::panes::git_log::layout::split_detail(5, 6),
            (5, 1)
        );
        // The area cannot hold the block: it is cut, and the body gets nothing.
        assert_eq!(
            crate::tui::panes::git_log::layout::split_detail(5, 3),
            (3, 0)
        );
        assert_eq!(
            crate::tui::panes::git_log::layout::split_detail(5, 0),
            (0, 0)
        );
        // A one-line message leaves the body the rest of the area.
        assert_eq!(
            crate::tui::panes::git_log::layout::split_detail(2, 6),
            (2, 4)
        );
    }

    /// Clicking a row copies that row's value, which is what a `Co-Authored-By:` trailer
    /// wants for a signature and what `git show` prints for a hash.
    #[test]
    fn a_field_row_copies_its_own_value() {
        let header = header_with(
            signature("Test", "test@example.com", (0, 0)),
            "feat: one\n\nBody.\n\nSigned-off-by: A\n",
        );
        assert_eq!(
            crate::tui::panes::git_log::header::field_value(&header, HeaderRow::Commit).as_deref(),
            Some(hex::encode([7u8; 20]).as_str())
        );
        assert_eq!(
            crate::tui::panes::git_log::header::field_value(&header, HeaderRow::Author).as_deref(),
            Some("Test <test@example.com>")
        );
        assert_eq!(
            crate::tui::panes::git_log::header::field_value(&header, HeaderRow::Subject).as_deref(),
            Some("feat: one")
        );
        assert_eq!(
            crate::tui::panes::git_log::header::field_value(&header, HeaderRow::Trailer(0))
                .as_deref(),
            Some("A")
        );
    }

    /// The labels share one column, capped, so a long trailer token overflows by a space
    /// rather than pushing every value across the pane.
    #[test]
    fn the_label_column_is_the_longest_label_capped() {
        let header = header_with(signature("t", "t@e", (0, 0)), "feat: one\n");
        let message = crate::git::split_message(&header.message);
        let rows = crate::tui::panes::git_log::header::header_rows(&header, &message);
        assert_eq!(
            crate::tui::panes::git_log::header::label_width(&rows, &message),
            "Subject:".len()
        );
        let rows = [HeaderRow::Author, HeaderRow::Committer];
        assert_eq!(
            crate::tui::panes::git_log::header::label_width(&rows, &message),
            "Committer:".len()
        );

        let long = crate::git::CommitMessage {
            trailers: vec![("X-Enormously-Long-Token".to_string(), "v".to_string())],
            ..message.clone()
        };
        let rows = [HeaderRow::Trailer(0)];
        assert_eq!(
            crate::tui::panes::git_log::header::label_width(&rows, &long),
            LABEL_COLUMNS
        );
    }

    /// A flash marks the value a click copied and nothing else: the label, the gap before a
    /// date and the refs beside a hash stay on the pane's background, or a reader would take
    /// them for part of what was copied.
    #[test]
    fn a_copied_value_is_marked_but_its_label_and_neighbours_are_not() {
        use crate::git::RefKind;
        let theme =
            crate::tui::theme::HelixTheme::from_name("adwaita-light").expect("bundled theme");
        let header = header_with(
            signature("Test", "test@example.com", (0, 0)),
            "feat: one\n\nBody.\n\nSigned-off-by: A\n",
        );
        let message = crate::git::split_message(&header.message);
        let refs = [git_ref(RefKind::Branch, "main")];
        let styled = |kind: crate::tui::panes::git_log::header::HeaderRow, flashed: bool| {
            let mut ops = RenderOpIRVec::new();
            crate::tui::panes::git_log::header::paint_block_row(
                &mut ops,
                &theme,
                vp_col(0) + vp_row(0),
                0,
                80,
                &header,
                &message,
                &refs,
                kind,
                10,
                flashed,
            );
            let painted: Vec<(String, Option<TuiColor>)> = ops
                .iter()
                .filter_map(|op| match op {
                    RenderOpIR::PaintTextWithAttributes(text, style) => Some((
                        text.to_string(),
                        style.as_ref().and_then(|style| style.color_bg),
                    )),
                    _ => None,
                })
                .collect();
            painted
        };
        let selection = theme.ui.selection.tui();
        for kind in [
            HeaderRow::Commit,
            HeaderRow::Author,
            HeaderRow::Trailer(0),
            HeaderRow::Subject,
        ] {
            let flashed = styled(kind, true);
            let marked: Vec<&str> = flashed
                .iter()
                .filter(|(_, bg)| *bg == selection)
                .map(|(text, _)| text.as_str())
                .collect();
            assert_eq!(
                marked.len(),
                1,
                "{kind:?}: the value alone is marked: {marked:?}"
            );
            assert!(
                flashed
                    .iter()
                    .any(|(text, bg)| text.trim() == "commit" && *bg != selection)
                    || kind != HeaderRow::Commit,
                "the `commit` label is not part of the copied hash"
            );
        }
        // The refs of the `commit` row are painted on the pane's background in both.
        let commit = styled(HeaderRow::Commit, true);
        let main = commit
            .iter()
            .find(|(text, _)| text == "main")
            .expect("the ref is painted");
        assert_ne!(
            main.1, selection,
            "the refs are not part of the copied hash"
        );
    }
}
