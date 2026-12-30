//! The document of a todo window: the item's fields, its children, its linked conversations
//! and its log, laid out as one list of sections so that selection and highlights work
//! through the same helpers as a conversation window.

pub(crate) type Doc = crate::tui::document::Doc<crate::tui::selection::TodoPart>;
type DocLine = crate::tui::document::DocLine<crate::tui::selection::TodoPart>;

/// A unit the block cursor stops on. Children and linked nodes are named by id, not by
/// position, so the cursor stays on one when the lists around it change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Title,
    Body,
    Child(crate::todo::TodoId),
    Node(crate::conversation::NodeId),
    Log(u32),
    /// The comment being written, which is not in the log yet.
    NewComment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Editing {
    pub(crate) target: crate::tui::panes::todo::state::TodoEditTarget,
    pub(crate) rows: usize,
}

/// What a layout was built from; a frame that finds the same takes the layout as it is.
#[derive(Clone, PartialEq, Eq)]
struct Key {
    todos: u64,
    conversations: u64,
    width: usize,
    theme: String,
    editing: Option<Editing>,
}

/// A long value wraps onto several rows, so it keeps one piece per row.
#[derive(Clone)]
pub(crate) struct Field {
    pub(crate) value: String,
    pub(crate) pieces: Vec<(usize, usize, String)>,
}

/// A block where the layout put it: its first row and how many rows it has.
#[derive(Clone)]
pub(crate) struct Placed {
    pub(crate) block: Block,
    pub(crate) first: usize,
    pub(crate) rows: usize,
    /// The rows that are the block's own, without the blank spacer that follows it: the
    /// cursor bar covers only those.
    own: usize,
}

#[derive(Clone)]
pub(crate) struct Layout {
    key: Key,
    pub(crate) doc: Doc,
    pub(crate) blocks: Vec<Placed>,
    /// The source text of each selectable part, as the offsets of its lines index it.
    pub(crate) texts: Vec<(crate::tui::selection::TodoPart, String)>,
    pub(crate) edit_at: Option<(usize, usize)>,
    pub(crate) fields: Vec<Field>,
}

impl Layout {
    pub(crate) fn field_at(&self, row: usize, col: usize) -> Option<usize> {
        self.fields.iter().position(|field| {
            field.pieces.iter().any(|(at, first, text)| {
                *at == row
                    && (*first..*first + crate::tui::widgets::text_layout::display_width(text))
                        .contains(&col)
            })
        })
    }

    pub(crate) fn text(&self, part: crate::tui::selection::TodoPart) -> Option<&str> {
        self.texts
            .iter()
            .find(|(candidate, _)| *candidate == part)
            .map(|(_, text)| text.as_str())
    }

    fn placed(&self, block: Block) -> Option<&Placed> {
        self.blocks.iter().find(|placed| placed.block == block)
    }

    pub(crate) fn rows_of(&self, block: Block) -> Option<(usize, usize)> {
        self.placed(block).map(|placed| (placed.first, placed.rows))
    }

    pub(crate) fn bar_of(&self, block: Block) -> Option<(usize, usize)> {
        self.placed(block).map(|placed| (placed.first, placed.own))
    }

    /// The block a row belongs to. A row between two blocks (a heading, the header card)
    /// belongs to the block below it, and rows past the last belong to it.
    pub(crate) fn block_at(&self, row: usize) -> Option<Block> {
        self.blocks
            .iter()
            .find(|placed| placed.first + placed.rows > row)
            .or(self.blocks.last())
            .map(|placed| placed.block.clone())
    }

    /// The text and source offset under `row` and `col`. The header line of a log entry
    /// shows none of its text and stands for the start of it.
    pub(crate) fn locate(
        &self,
        row: usize,
        col: usize,
    ) -> Option<(crate::tui::selection::TodoPart, usize)> {
        use crate::tui::selection::TodoPart;
        if let Some(Block::Log(seq)) = self.block_at(row)
            && self.rows_of(Block::Log(seq)).map(|(first, _)| first) == Some(row)
        {
            return Some((TodoPart::Log(seq), 0));
        }
        crate::tui::document::locate(&self.doc, row, col)
    }

    pub(crate) fn shows(
        &self,
        store: &crate::todo::TodoStore,
        tree: &crate::conversation::ConversationTree,
        width: usize,
        theme: &crate::tui::theme::HelixTheme,
        editing: Option<Editing>,
    ) -> bool {
        self.key == key(store, tree, width, theme, editing)
    }
}

fn key(
    store: &crate::todo::TodoStore,
    tree: &crate::conversation::ConversationTree,
    width: usize,
    theme: &crate::tui::theme::HelixTheme,
    editing: Option<Editing>,
) -> Key {
    Key {
        todos: store.revision(),
        conversations: tree.revision(),
        width,
        theme: theme.name().to_string(),
        editing,
    }
}

fn room(rows: usize) -> Vec<DocLine> {
    (0..rows)
        .map(|_| crate::tui::document::blank_line())
        .collect()
}

/// `YYYY-MM-DD HH:MM` on the wall clock for a stored UTC stamp; the stamp itself when it is
/// not one.
fn shown_time(stamp: &str) -> String {
    match crate::util::time::parse_utc_stamp(stamp) {
        Some(secs) => {
            crate::util::time::format_log_time(secs, crate::util::time::local_offset_secs(secs))
        }
        None => stamp.to_string(),
    }
}

struct Segment {
    text: String,
    fg: crate::tui::theme::Color,
    field: Option<usize>,
}

fn card_rows(
    segments: &[Segment],
    right: Option<&Segment>,
    width: usize,
    first_row: usize,
    bg: crate::tui::theme::Color,
    fields: &mut [Field],
) -> Vec<DocLine> {
    use crate::tui::widgets::markdown::Span;
    let full: String = segments.iter().map(|each| each.text.as_str()).collect();
    let mut bounds = Vec::new();
    let mut at = 0;
    for each in segments {
        bounds.push((at, at + each.text.len()));
        at += each.text.len();
    }
    let mut lines = Vec::new();
    for (start, text) in crate::tui::widgets::text_layout::wrap(&full, width) {
        let end = start + text.len();
        let mut spans = Vec::new();
        for (each, (from, to)) in segments.iter().zip(&bounds) {
            let (from, to) = (*from.max(&start), *to.min(&end));
            if from >= to {
                continue;
            }
            let piece = &full[from..to];
            let col = crate::tui::widgets::text_layout::display_width(&full[start..from]);
            if let Some(field) = each.field {
                fields[field]
                    .pieces
                    .push((first_row + lines.len(), col, piece.to_string()));
            }
            spans.push(Span::plain(piece, each.fg));
        }
        lines.push(DocLine {
            part: None,
            spans,
            bg: Some(bg),
        });
    }
    if lines.is_empty() {
        lines.push(DocLine {
            part: None,
            spans: Vec::new(),
            bg: Some(bg),
        });
    }
    if let Some(right) = right {
        let used = lines.last().map_or(0, |line| {
            line.spans
                .iter()
                .map(|span| crate::tui::widgets::text_layout::display_width(&span.text))
                .sum::<usize>()
        });
        let own = crate::tui::widgets::text_layout::display_width(&right.text);
        if lines.len() > 1 || used + 1 + own > width {
            lines.push(DocLine {
                part: None,
                spans: Vec::new(),
                bg: Some(bg),
            });
        }
        let last = lines.len() - 1;
        let used = lines[last]
            .spans
            .iter()
            .map(|span| crate::tui::widgets::text_layout::display_width(&span.text))
            .sum::<usize>();
        let gap = width.saturating_sub(used + own);
        lines[last]
            .spans
            .push(Span::plain(" ".repeat(gap), right.fg));
        if let Some(field) = right.field {
            fields[field]
                .pieces
                .push((first_row + last, used + gap, right.text.clone()));
        }
        lines[last].spans.push(Span::plain(&right.text, right.fg));
    }
    lines
}

/// Lines of text that is not part of a selectable source: a heading, a row of a list.
fn plain_lines(text: &str, width: usize, fg: crate::tui::theme::Color) -> Vec<DocLine> {
    use crate::tui::widgets::markdown::Span;
    crate::tui::widgets::text_layout::wrap(text, width)
        .into_iter()
        .map(|(_, text)| DocLine {
            part: None,
            spans: vec![Span::plain(text, fg)],
            bg: None,
        })
        .collect()
}

fn row_lines(
    prefix: &str,
    text: &str,
    theme: &crate::tui::theme::HelixTheme,
    width: usize,
) -> Vec<DocLine> {
    use crate::tui::widgets::markdown::Span;
    let indent = crate::tui::widgets::text_layout::display_width(prefix);
    let mut lines: Vec<DocLine> = crate::tui::widgets::markdown::render_inline(
        text,
        theme,
        width.saturating_sub(indent),
        false,
    )
    .into_iter()
    .map(|line| DocLine {
        part: None,
        spans: line.spans,
        bg: line.bg,
    })
    .collect();
    for (index, line) in lines.iter_mut().enumerate() {
        let lead = if index == 0 {
            prefix.to_string()
        } else {
            " ".repeat(indent)
        };
        line.spans.insert(0, Span::plain(lead, theme.ui.text));
        for span in &mut line.spans {
            span.src = None;
        }
    }
    lines
}

fn markdown_lines(
    text: &str,
    part: crate::tui::selection::TodoPart,
    theme: &crate::tui::theme::HelixTheme,
    width: usize,
) -> Vec<DocLine> {
    crate::tui::widgets::markdown::render(text, theme, width)
        .into_iter()
        .map(|line| DocLine {
            part: Some(part),
            spans: line.spans,
            bg: line.bg,
        })
        .collect()
}

fn selectable(
    text: &str,
    part: crate::tui::selection::TodoPart,
    width: usize,
    fg: crate::tui::theme::Color,
) -> Vec<DocLine> {
    let mut lines = Vec::new();
    crate::tui::document::push_wrapped(&mut lines, text, 0, width, part, fg);
    lines
}

/// The document of `todo` at `width`, or `None` when the item is not in the store.
pub(crate) fn build(
    store: &crate::todo::TodoStore,
    tree: &crate::conversation::ConversationTree,
    todo: &crate::todo::TodoId,
    theme: &crate::tui::theme::HelixTheme,
    width: usize,
    editing: Option<Editing>,
) -> Option<Layout> {
    use crate::todo::log::EntryKind;
    use crate::tui::panes::todo::state::TodoEditTarget;
    use crate::tui::selection::TodoPart;
    let item = store.item(todo)?;
    let (text_fg, dim_fg) = (theme.ui.text, theme.ui.dim);
    let mut doc = Doc::default();
    let mut blocks = Vec::new();
    let mut texts = Vec::new();
    let row = std::cell::Cell::new(0);
    let mut section = 0;
    let mut edit_at = None;
    let editing_rows = |target| editing.filter(|e| e.target == target).map(|e| e.rows);
    let mut push = |doc: &mut Doc, block: Option<Block>, mut lines: Vec<DocLine>, gap: bool| {
        let own = lines.len();
        if gap {
            lines.push(crate::tui::document::blank_line());
        }
        if let Some(block) = block {
            blocks.push(Placed {
                block,
                first: row.get(),
                rows: lines.len(),
                own,
            });
        }
        row.set(row.get() + lines.len());
        *doc.section_mut(section) = lines;
        section += 1;
    };

    let card = theme.ui.prompt;
    let label_fg = theme.color_for_scope("comment");
    let mut fields: Vec<Field> = Vec::new();

    texts.push((TodoPart::Title, item.title.clone()));
    let title_lines = match editing_rows(TodoEditTarget::Title) {
        Some(rows) => {
            edit_at = Some((row.get(), rows));
            room(rows)
        }
        None => crate::tui::widgets::markdown::render_inline(&item.title, theme, width, true)
            .into_iter()
            .map(|line| DocLine {
                part: Some(TodoPart::Title),
                spans: line.spans,
                bg: Some(card),
            })
            .collect(),
    };
    push(&mut doc, Some(Block::Title), title_lines, false);

    let seg = |text: &str, fg, value: Option<&str>, fields: &mut Vec<Field>| {
        let field = value.map(|value| {
            fields.push(Field {
                value: value.to_string(),
                pieces: Vec::new(),
            });
            fields.len() - 1
        });
        Segment {
            text: text.to_string(),
            fg,
            field,
        }
    };
    let (created, updated) = (shown_time(&item.created), shown_time(&item.updated));
    let id = todo.to_string();
    let mut card_lines = Vec::new();
    let dates = vec![
        seg("created ", label_fg, None, &mut fields),
        seg(&created, text_fg, Some(&created), &mut fields),
        seg("  updated ", label_fg, None, &mut fields),
        seg(&updated, text_fg, Some(&updated), &mut fields),
    ];
    let id_segment = seg(&id, theme.ui.cursor, Some(&id), &mut fields);
    card_lines.extend(card_rows(
        &dates,
        Some(&id_segment),
        width,
        row.get(),
        card,
        &mut fields,
    ));

    let mut state_row = vec![seg(
        item.status.as_str(),
        text_fg,
        Some(item.status.as_str()),
        &mut fields,
    )];
    state_row.push(seg(
        &format!("  {}", item.priority.as_str()),
        text_fg,
        None,
        &mut fields,
    ));
    if let Some(reason) = &item.priority_reason {
        state_row.push(seg(" (", text_fg, None, &mut fields));
        state_row.push(seg(reason, text_fg, Some(reason), &mut fields));
        state_row.push(seg(")", text_fg, None, &mut fields));
    }
    card_lines.extend(card_rows(
        &state_row,
        None,
        width,
        row.get() + card_lines.len(),
        card,
        &mut fields,
    ));

    if let Some(parent) = &item.parent {
        let title = store
            .item(parent)
            .map_or("", |parent| parent.title.as_str());
        let parent_id = parent.to_string();
        let parent_row = vec![
            seg("parent ", label_fg, None, &mut fields),
            seg(&parent_id, theme.ui.cursor, Some(&parent_id), &mut fields),
            seg(&format!(" {title}"), text_fg, None, &mut fields),
        ];
        card_lines.extend(card_rows(
            &parent_row,
            None,
            width,
            row.get() + card_lines.len(),
            card,
            &mut fields,
        ));
    }
    push(&mut doc, None, card_lines, true);

    let body = store.body(todo);
    let body_lines = match editing_rows(TodoEditTarget::Body) {
        Some(rows) => {
            edit_at = Some((row.get(), rows));
            room(rows)
        }
        None => markdown_lines(&body, TodoPart::Body, theme, width),
    };
    push(&mut doc, Some(Block::Body), body_lines, true);
    texts.push((TodoPart::Body, body));

    let children = store.sorted(&item.children);
    if !children.is_empty() {
        push(
            &mut doc,
            None,
            plain_lines("Children", width, dim_fg),
            false,
        );
        for (index, child) in children.iter().enumerate() {
            let lines = store.item(child).map_or_else(
                || plain_lines(&child.to_string(), width, text_fg),
                |found| {
                    let prefix = format!("{} {} ", found.priority.as_str(), found.status.as_str());
                    row_lines(&prefix, &found.title, theme, width)
                },
            );
            let last = index + 1 == children.len();
            push(&mut doc, Some(Block::Child(child.clone())), lines, last);
        }
    }

    let nodes = &item.nodes;
    if !nodes.is_empty() {
        push(
            &mut doc,
            None,
            plain_lines("Linked conversations", width, dim_fg),
            false,
        );
        for (index, node) in nodes.iter().enumerate() {
            let lines = tree.node(node).map_or_else(
                || plain_lines(&format!("{} (missing)", node.as_str()), width, text_fg),
                |found| {
                    let status = found
                        .meta
                        .status
                        .map_or("", crate::conversation::NodeStatus::as_str);
                    row_lines(&format!("{status}  "), found.display_title(), theme, width)
                },
            );
            let last = index + 1 == nodes.len();
            push(&mut doc, Some(Block::Node(node.clone())), lines, last);
        }
    }

    let log = store.log(todo);
    if !log.is_empty() {
        push(&mut doc, None, plain_lines("Log", width, dim_fg), false);
    }
    for entry in log {
        let part = TodoPart::Log(entry.seq);
        let edited = entry.edited.as_ref().map_or(String::new(), |when| {
            format!(" (edited {})", shown_time(when))
        });
        let mut lines = plain_lines(
            &format!(
                "{}  {}{edited}",
                shown_time(&entry.created),
                entry.author.as_str()
            ),
            width,
            dim_fg,
        );
        match entry.kind {
            EntryKind::Event => {
                lines.extend(selectable(&entry.text, part, width, dim_fg));
            }
            EntryKind::Comment => match editing_rows(TodoEditTarget::Comment(entry.seq)) {
                Some(rows) => {
                    edit_at = Some((row.get() + lines.len(), rows));
                    lines.extend(room(rows));
                }
                None => lines.extend(markdown_lines(&entry.text, part, theme, width)),
            },
        }
        push(&mut doc, Some(Block::Log(entry.seq)), lines, true);
        texts.push((part, entry.text));
    }
    if let Some(rows) = editing_rows(TodoEditTarget::NewComment) {
        let mut lines = plain_lines("New comment", width, dim_fg);
        edit_at = Some((row.get() + lines.len(), rows));
        lines.extend(room(rows));
        push(&mut doc, Some(Block::NewComment), lines, true);
    }

    doc.refresh();
    Some(Layout {
        key: key(store, tree, width, theme, editing),
        doc,
        blocks,
        texts,
        edit_at,
        fields,
    })
}
