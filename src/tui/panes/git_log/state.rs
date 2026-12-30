//! A git log window's state, kept in `AppState` by window id.

use std::fmt::Debug;
use std::sync::Arc;

/// What a git log window shows the history of. A commit source points the walk at
/// that commit, so the newest entry is the commit itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogSource {
    #[default]
    Head,
    Branch(String),
    Commit(String),
}

impl LogSource {
    /// The revision the walk starts at; `None` is HEAD.
    pub fn rev(&self) -> Option<&str> {
        match self {
            Self::Head => None,
            Self::Branch(name) | Self::Commit(name) => Some(name),
        }
    }
}

/// What a click on a git log's header block last copied, and when it did.
#[derive(Clone, Copy, Debug)]
pub struct CopyFlash {
    /// The commit whose header the copy came from, so the mark goes when the selection is
    /// on another: it must never sit on a value nothing was copied from.
    pub commit: [u8; 20],
    /// The row of the block it copied from.
    pub row: usize,
    /// The ref run beside the hash it copied, when it copied a ref rather than the row's own
    /// value.
    pub ref_run: Option<usize>,
    /// When it was copied: the copy is painted as a selection until the moment passes.
    pub at: std::time::Instant,
}

/// A git log window: the history of a branch or a commit, and, under it, the header of the
/// commit the selection points at.
#[derive(Clone, Default)]
pub struct GitLogWindowState {
    /// The newest commits of the source, what the list shows again once the filter clears.
    pub list: Option<Arc<crate::git::log::LogHistory>>,
    /// The whole history, walked when a `/` filter needs to look past the newest commits.
    /// Dropped whenever the history moves: a filter never searches a history that aged.
    pub index: Option<crate::tui::state::CommitLoad<Arc<crate::git::log::LogHistory>>>,
    /// Counts the index walks this window started. A walk landing under another count
    /// than the window's was dropped while it ran, and its history is the stale one.
    pub index_walk: u64,
    pub error: Option<String>,
    pub selected: usize,
    pub query: crate::tui::widgets::input_line::InputLine,
    /// Whether the `/` input is open in the title bar.
    pub search_active: bool,
    /// Some = query active: the entries the query kept, best match first.
    pub filtered: Option<Vec<usize>>,
    /// Where the history walk starts.
    pub source: LogSource,
    /// Whether the detail area holds the shortcuts instead of the commit.
    pub help: bool,
    /// The selected commit's body under the header: its first shown row, and its row count
    /// and the rows the detail area gave it in the last frame, which the pane manager does
    /// not track for it.
    pub detail: crate::tui::widgets::scrollbar::Scroll,
    /// The markdown of a commit's body as last laid out, kept with the window rather than
    /// the pane slot, so a window moved to another slot is not laid out again.
    pub(crate) body_cache: Option<crate::tui::widgets::markdown::Rendered>,
    /// What a click last copied out of the header block: that value, or the ref run beside
    /// the hash, is painted as a selection until the moment passes.
    pub copied: Option<CopyFlash>,
    /// What the help page says pushing would do, and why it cannot, as git answered when
    /// the page opened: asking again on every frame would run `git config` on each repaint.
    pub push_row: Option<(String, Option<String>)>,
    /// Why the last action the user asked for did not happen: the title bar says so for a
    /// moment, since an action that refuses changes nothing else on screen.
    pub notice: Option<crate::tui::notice::Notice>,
}

impl GitLogWindowState {
    /// The history the window is drawn from: the newest commits, or the whole history once
    /// a `/` filter looked past their end. Every index kept in here points into it.
    pub fn shown(&self) -> Option<&Arc<crate::git::log::LogHistory>> {
        use crate::tui::state::CommitLoad;
        match &self.index {
            Some(CommitLoad::Ready(index)) if self.filtered.is_some() => Some(index),
            _ => self.list.as_ref(),
        }
    }

    /// Forgets the whole history this window walked, and the walk still in flight with it:
    /// a walk that lands after this names a history the window no longer shows.
    pub fn drop_index(&mut self) {
        self.index = None;
        self.index_walk += 1;
    }
}
