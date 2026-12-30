//! The conversation panel's state: its two lists, conversations and todos, and the change
//! a todo row is waiting on.

use std::collections::HashSet;
use std::fmt::Debug;

/// View state of the conversation tree panel.
#[derive(Clone, Default)]
pub struct TreeViewState {
    pub selected: Option<RowTarget>,
    /// Roots and forks whose children are shown; everything else is collapsed.
    pub expanded: HashSet<crate::conversation::NodeId>,
    /// Node a first `d` marked for deletion; a second one on it deletes.
    pub armed_delete: Option<crate::conversation::NodeId>,
    /// The `/` filter: while it holds a word, the window lists the matching nodes flat.
    pub query: crate::tui::widgets::input_line::InputLine,
    /// Whether the `/` input is open in the title bar.
    pub search_active: bool,
    /// Row selected when `/` was opened, given back when the filter matches nothing.
    pub before_search: Option<RowTarget>,
    /// Nodes whose title and summary are being asked again after the cursor landed on them.
    pub retitling: HashSet<crate::conversation::NodeId>,
    pub scroll: crate::tui::widgets::scrollbar::Scroll,
    /// Applied by the next paint with rows: only that paint knows where the rows fall.
    pub center_selection: bool,
}

impl TreeViewState {
    pub fn filtering(&self) -> bool {
        !self.query.text().trim().is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TreeMode {
    #[default]
    Conversations,
    Todo,
}

impl TreeMode {
    pub fn other(self) -> Self {
        match self {
            Self::Conversations => Self::Todo,
            Self::Todo => Self::Conversations,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoChange {
    Status(crate::todo::Status),
    Priority(crate::todo::Priority),
}

#[derive(Clone)]
pub enum TodoPending {
    /// Choosing among `Status::ALL`, at this index.
    Status(usize),
    /// Choosing among `Priority::ALL`, at this index.
    Priority(usize),
    Reason {
        change: TodoChange,
        input: crate::tui::widgets::input_line::InputLine,
    },
}

impl TodoPending {
    /// The status picker, or the priority one, open on the value `item` has.
    pub(crate) fn for_item(item: &crate::todo::Item, status: bool) -> Option<Self> {
        use crate::todo::Priority;
        use crate::todo::Status;
        if status {
            Status::ALL
                .iter()
                .position(|each| *each == item.status)
                .map(Self::Status)
        } else {
            Priority::ALL
                .iter()
                .position(|each| *each == item.priority)
                .map(Self::Priority)
        }
    }
}

#[derive(Clone, Default)]
pub struct TodoViewState {
    pub selected: Option<crate::todo::TodoId>,
    /// Items whose children are hidden; every other one shows them.
    pub collapsed: HashSet<crate::todo::TodoId>,
    pub query: crate::tui::widgets::input_line::InputLine,
    pub search_active: bool,
    /// Item selected when `/` was opened, given back when the filter matches nothing.
    pub before_search: Option<crate::todo::TodoId>,
    pub pending: Option<TodoPending>,
    /// Item a first `d` marked; a second one on it deletes it with its sub-items.
    pub armed_delete: Option<crate::todo::TodoId>,
    pub scroll: crate::tui::widgets::scrollbar::Scroll,
    /// Selection as of the last render; a change re-anchors the scroll onto it.
    pub shown: Option<crate::todo::TodoId>,
}

impl TodoViewState {
    pub fn filtering(&self) -> bool {
        !self.query.text().trim().is_empty()
    }
}

/// What a Conversation Tree row points at: a node, or a queued prompt not yet a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowTarget {
    Node(crate::conversation::NodeId),
    /// A prompt waiting in the queue, by the window that holds it. `position` is its
    /// place in the queue, shown in the gutter.
    Queued {
        window: usize,
        position: usize,
    },
}

impl RowTarget {
    /// The node this row shows, when it has one.
    pub fn node(&self) -> Option<&crate::conversation::NodeId> {
        match self {
            Self::Node(id) => Some(id),
            Self::Queued { .. } => None,
        }
    }
}
