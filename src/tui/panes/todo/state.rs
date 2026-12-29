//! A todo window's state, its edits, and the highlights saved per item.

use std::fmt::Debug;

/// What a todo window shows: the item, and where its block cursor is.
#[derive(Clone)]
pub struct TodoWindowState {
    pub todo: crate::todo::TodoId,
    pub cursor: crate::tui::panes::todo::document::Block,
    /// The document last laid out, kept with the window rather than the pane slot.
    pub(crate) layout: Option<crate::tui::panes::todo::document::Layout>,
    pub edit: Option<TodoEdit>,
    /// The comment a first `d` is waiting to delete with a second one.
    pub armed_delete: Option<u32>,
    pub copied: Option<(usize, std::time::Instant)>,
}

impl TodoWindowState {
    pub fn new(todo: crate::todo::TodoId) -> Self {
        use crate::tui::panes::todo::document::Block;
        Self {
            todo,
            cursor: Block::Title,
            layout: None,
            edit: None,
            armed_delete: None,
            copied: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoEditTarget {
    Title,
    Body,
    Comment(u32),
    NewComment,
}

/// An edit under way: the input replaces the block it changes where that was drawn.
#[derive(Clone)]
pub struct TodoEdit {
    pub target: TodoEditTarget,
    pub input: crate::tui::widgets::input_line::InputLine,
    /// The text the edit started from, to notice another writer changing it meanwhile.
    pub original: String,
    /// The stored text changed since `original` and the user was told; the next Enter saves.
    pub warned: bool,
    /// Why the last validation was refused; cleared by the next key.
    pub error: Option<String>,
    /// The block the cursor was on when the edit began, given back when the edit ends.
    pub previous: crate::tui::panes::todo::document::Block,
}

/// A todo item being written, in a window of its own: nothing exists until it is validated.
#[derive(Clone)]
pub struct TodoDraft {
    pub parent: Option<crate::todo::TodoId>,
    pub input: crate::tui::widgets::input_line::InputLine,
    pub error: Option<String>,
}

/// Length and hash of a text, to tell whether highlights still name it. The hash is saved
/// with the session, so it must not change with the toolchain: not `DefaultHasher`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TextPrint {
    len: usize,
    hash: [u8; 32],
}

impl TextPrint {
    pub fn of(text: &str) -> Self {
        use sha2::Digest;
        Self {
            len: text.len(),
            hash: sha2::Sha256::digest(text.as_bytes()).into(),
        }
    }
}

/// The highlights of one text, with the print of the text they were made in.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PartMarks {
    #[serde(default)]
    pub print: Option<TextPrint>,
    #[serde(default)]
    pub ranges: Vec<(usize, usize)>,
}

/// Highlighted byte ranges (start inclusive, end exclusive) in the texts of one todo item.
/// Any writer can replace a text, so each part keeps a print of the text its ranges were
/// made in, and `prune` drops the ranges of a part whose text is no longer that one.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TodoHighlights {
    #[serde(default)]
    pub title: PartMarks,
    #[serde(default)]
    pub body: PartMarks,
    #[serde(default)]
    pub log: std::collections::BTreeMap<u32, PartMarks>,
}

impl TodoHighlights {
    pub fn part(&self, part: crate::tui::selection::TodoPart) -> &[(usize, usize)] {
        use crate::tui::selection::TodoPart;
        match part {
            TodoPart::Title => &self.title.ranges,
            TodoPart::Body => &self.body.ranges,
            TodoPart::Log(seq) => self.log.get(&seq).map_or(&[], |marks| &marks.ranges),
        }
    }

    /// Replaces the ranges of `part`, made in `text`.
    pub fn set(
        &mut self,
        part: crate::tui::selection::TodoPart,
        ranges: Vec<(usize, usize)>,
        text: &str,
    ) {
        use crate::tui::selection::TodoPart;
        if ranges.is_empty() {
            self.clear(part);
            return;
        }
        let marks = PartMarks {
            print: Some(TextPrint::of(text)),
            ranges,
        };
        match part {
            TodoPart::Title => self.title = marks,
            TodoPart::Body => self.body = marks,
            TodoPart::Log(seq) => {
                self.log.insert(seq, marks);
            }
        }
    }

    pub fn clear(&mut self, part: crate::tui::selection::TodoPart) {
        use crate::tui::selection::TodoPart;
        match part {
            TodoPart::Title => self.title = PartMarks::default(),
            TodoPart::Body => self.body = PartMarks::default(),
            TodoPart::Log(seq) => {
                self.log.remove(&seq);
            }
        }
    }

    /// Drops the ranges of every part for which `current` gives another text than the
    /// one they were made in, or none. Returns whether anything was dropped.
    pub fn prune(
        &mut self,
        current: impl Fn(crate::tui::selection::TodoPart) -> Option<String>,
    ) -> bool {
        use crate::tui::selection::TodoPart;
        let stale: Vec<TodoPart> = [(TodoPart::Title, &self.title), (TodoPart::Body, &self.body)]
            .into_iter()
            .chain(
                self.log
                    .iter()
                    .map(|(seq, marks)| (TodoPart::Log(*seq), marks)),
            )
            .filter(|(part, marks)| {
                !marks.ranges.is_empty()
                    && current(*part).map(|text| TextPrint::of(&text)) != marks.print
            })
            .map(|(part, _)| part)
            .collect();
        let dropped = !stale.is_empty();
        for part in stale {
            self.clear(part);
        }
        dropped
    }

    pub fn is_empty(&self) -> bool {
        self.title.ranges.is_empty() && self.body.ranges.is_empty() && self.log.is_empty()
    }
}
