//! The conversation panel's state: its two lists, conversations and todos, and the change
//! a todo row is waiting on.

use std::collections::HashSet;
use std::fmt::Debug;

/// What the panel's two lists share: the selection, the `/` filter and the scroll.
#[derive(Clone)]
pub struct PanelList<K> {
    pub selected: Option<K>,
    /// The `/` filter: while it holds a word, the list shows the matches flat.
    pub query: crate::tui::widgets::input_line::InputLine,
    /// Whether the `/` input is open in the title bar.
    pub search_active: bool,
    /// Row selected when `/` was opened, given back when the filter matches nothing.
    pub before_search: Option<K>,
    pub scroll: crate::tui::widgets::scrollbar::Scroll,
    /// Selection as of the last render; a change re-anchors the scroll onto it.
    pub shown: Option<K>,
    /// Applied by the next paint with rows: only that paint knows where the rows fall.
    pub center_selection: bool,
}

// The derive would ask `K: Default`, which neither key has.
impl<K> Default for PanelList<K> {
    fn default() -> Self {
        Self {
            selected: None,
            query: crate::tui::widgets::input_line::InputLine::default(),
            search_active: false,
            before_search: None,
            scroll: crate::tui::widgets::scrollbar::Scroll::default(),
            shown: None,
            center_selection: false,
        }
    }
}

impl<K> PanelList<K> {
    pub fn filtering(&self) -> bool {
        !self.query.text().trim().is_empty()
    }

    /// Closes the `/` input, keeping the query it holds.
    pub fn end_search(&mut self) {
        self.search_active = false;
        self.before_search = None;
    }

    /// Scrolls to the selection, painted on the lines `start..end`, when it changed or was
    /// asked to be centred. Returns whether it did.
    pub fn anchor(&mut self, selected: Option<&K>, (start, end): (usize, usize)) -> bool
    where
        K: Clone + PartialEq,
    {
        let page = self.scroll.page_size;
        if page == 0 || (!self.center_selection && self.shown.as_ref() == selected) {
            return false;
        }
        if self.center_selection {
            self.scroll
                .scroll_to(((start + end) / 2).saturating_sub(page / 2));
        } else {
            self.scroll.offset = crate::tui::widgets::scrollbar::into_view(
                self.scroll.offset,
                start,
                end - start,
                page,
            );
        }
        self.shown = selected.cloned();
        self.center_selection = false;
        true
    }
}

/// View state of the conversation tree panel.
#[derive(Clone, Default)]
pub struct TreeViewState {
    pub list: PanelList<RowTarget>,
    /// Roots and forks whose children are shown; everything else is collapsed.
    pub expanded: HashSet<crate::conversation::NodeId>,
    /// Node a first `d` marked for deletion; a second one on it deletes.
    pub armed_delete: Option<crate::conversation::NodeId>,
    /// Nodes whose title and summary are being asked again after the cursor landed on them.
    pub retitling: HashSet<crate::conversation::NodeId>,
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
    pub list: PanelList<crate::todo::TodoId>,
    /// Items whose children are hidden; every other one shows them.
    pub collapsed: HashSet<crate::todo::TodoId>,
    pub pending: Option<TodoPending>,
    /// Item a first `d` marked; a second one on it deletes it with its sub-items.
    pub armed_delete: Option<crate::todo::TodoId>,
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
