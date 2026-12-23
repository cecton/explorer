#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::collections::{HashMap, HashSet};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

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
    pub list: Option<Arc<crate::git::LogHistory>>,
    /// The whole history, walked when a `/` filter needs to look past the newest commits.
    /// Dropped whenever the history moves: a filter never searches a history that aged.
    pub index: Option<crate::tui::state::CommitLoad<Arc<crate::git::LogHistory>>>,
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
    /// Why the last action the user asked for did not happen, and when: the title bar says
    /// so for a moment, since nothing else on screen would.
    pub notice: Option<(String, std::time::Instant)>,
}

impl GitLogWindowState {
    /// The history the window is drawn from: the newest commits, or the whole history once
    /// a `/` filter looked past their end. Every index kept in here points into it.
    pub fn shown(&self) -> Option<&Arc<crate::git::LogHistory>> {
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

/// View state of the conversation tree panel.
#[derive(Clone, Default)]
pub struct TreeViewState {
    pub selected: Option<RowTarget>,
    /// Roots and forks whose children are shown; everything else is collapsed.
    pub expanded: HashSet<crate::conversation::NodeId>,
    /// Node a first `d` marked for deletion; a second one on it deletes.
    pub armed_delete: Option<crate::conversation::NodeId>,
    /// Last message to report in the status bar, cleared by the next key.
    pub notice: Option<String>,
    /// The `/` filter: while it holds a word, the window lists the matching nodes flat.
    pub query: crate::tui::widgets::input_line::InputLine,
    /// Whether the `/` input is open in the title bar.
    pub search_active: bool,
    /// Row selected when `/` was opened, given back when the filter matches nothing.
    pub before_search: Option<RowTarget>,
    /// MCP servers added from the command line whose start is still to be reported.
    pub announced_starts: HashSet<String>,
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

/// State of one Discussion window.
#[derive(Clone, Default)]
pub struct DiscussionState {
    /// Node shown; `None` for a new conversation whose first prompt is not sent yet.
    pub node: Option<crate::conversation::NodeId>,
    /// Item this unsent conversation investigates: the node its first send creates is
    /// linked to it, whatever the prompt was edited into.
    pub investigates: Option<crate::todo::TodoId>,
    pub prompt: String,
    pub reply: String,
    /// Work log of the node's turn: narration and tool calls, never part of the reply.
    pub work_log: Vec<String>,
    /// First work log entry of the current round; 0 again once the next render sees no running turn.
    pub log_start: usize,
    /// Thinking of the running turn, streamed dimmed; empty once the turn is over.
    pub thinking: String,
    /// Revision of the running turn's live texts the fields above were copied from; `None`
    /// when they have to be taken again, as after the texts were replaced from disk.
    pub live_revision: Option<u64>,
    /// Bumped whenever the texts are replaced as a whole (content read from disk, a
    /// prompt sent, a turn finished), which no length tells apart.
    pub content_revision: u64,
    /// False until the node's prompt and reply have been read from disk.
    pub loaded: bool,
    /// The next prompt, as typed so far.
    pub draft: crate::tui::widgets::input_line::InputLine,
    /// Model the next prompt is sent to.
    pub model: Option<crate::model_spec::ModelSpec>,
    /// Why the last send was refused; cleared by the next edit.
    pub notice: Option<String>,
    /// The document laid out from the texts above, kept with the window rather than the
    /// pane slot, so a window moved to another slot is not laid out again.
    pub(crate) doc_cache: crate::tui::panes::discussion::document::DocCache,
}

/// What a report window shows: a title and the markdown under it.
#[derive(Clone)]
pub struct ReportState {
    pub title: String,
    pub markdown: String,
    /// The markdown last laid out, kept with the window rather than the pane slot, so a
    /// window moved to another slot is not laid out again.
    pub(crate) cache: Option<crate::tui::widgets::markdown::Rendered>,
    /// Bumped whenever the text is replaced, so a drag begun on the old text is dropped.
    pub(crate) revision: u64,
}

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

/// A prompt waiting to start: for the running turns to end, or — while the quota of its
/// model is used up — until `hold_until`. Its text is not copied: it stays the draft of
/// `window`, editable until the turn starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingTurn {
    pub window: usize,
    /// Node the window showed when the prompt was queued.
    pub parent: Option<crate::conversation::NodeId>,
    /// When its quota hold lifts, epoch seconds; `None` when no quota holds it.
    pub hold_until: Option<i64>,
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

/// Highlighted byte ranges (start inclusive, end exclusive) in the prompt and the reply
/// of one node.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeHighlights {
    #[serde(default)]
    pub prompt: Vec<(usize, usize)>,
    #[serde(default)]
    pub reply: Vec<(usize, usize)>,
}

impl DiscussionState {
    /// The work log entries on screen; layout, selection and status line all read them.
    pub fn shown_work_log(&self) -> &[String] {
        &self.work_log[self.shown_log_start()..]
    }

    /// The first work log entry on screen: those of the rounds kept.
    pub fn shown_log_start(&self) -> usize {
        self.log_start.min(self.work_log.len())
    }

    /// Takes what the running turn has produced since the last frame. The texts only
    /// grow over a turn and its work-log entries are never rewritten, so the copy
    /// appends what is new instead of taking the whole texts again; a text that shrank
    /// or was rewritten is taken whole, which the layout cache has to know.
    pub fn mirror(&mut self, live: &crate::agent::turn::live::LiveTurn) {
        if self.live_revision == Some(live.revision()) {
            return;
        }
        let reply_replaced = append_str(&mut self.reply, &live.reply);
        let thinking_replaced = append_str(&mut self.thinking, &live.thinking);
        let work_log_replaced = if live.work_log.len() >= self.work_log.len()
            && live.work_log.starts_with(&self.work_log)
        {
            self.work_log
                .extend_from_slice(&live.work_log[self.work_log.len()..]);
            false
        } else {
            self.work_log.clone_from(&live.work_log);
            true
        };
        if reply_replaced || thinking_replaced || work_log_replaced {
            self.content_revision += 1;
        }
        if self.prompt != live.prompt {
            self.prompt.clone_from(&live.prompt);
        }
        self.log_start = live.log_start();
        self.live_revision = Some(live.revision());
    }

    /// Shows the node's texts read from disk; a running turn's live texts are retaken next frame.
    pub fn show_content(&mut self, prompt: String, reply: String, work_log: Vec<String>) {
        self.prompt = prompt;
        self.reply = reply;
        self.work_log = work_log;
        self.thinking.clear();
        self.log_start = 0;
        self.live_revision = None;
        self.content_revision += 1;
    }

    /// The texts a finished turn left, which the window still showed live.
    pub fn show_finished_turn(&mut self, reply: &str, work_log: &[String]) {
        self.reply.clear();
        self.reply.push_str(reply);
        self.work_log.clear();
        self.work_log.extend_from_slice(work_log);
        self.content_revision += 1;
    }
}

/// `text` takes `live` as a whole: what is new is appended, and a text that is not an
/// extension of it — a reply rewritten, a node swapped under the window — is copied and
/// reports `true`, since only a revision tells the layout cache such a change apart.
fn append_str(text: &mut String, live: &str) -> bool {
    if live.len() >= text.len() && live.starts_with(text.as_str()) {
        text.push_str(&live[text.len()..]);
        false
    } else {
        text.clear();
        text.push_str(live);
        true
    }
}

impl NodeHighlights {
    pub fn part(&self, part: crate::tui::selection::DocPart) -> &[(usize, usize)] {
        use crate::tui::selection::DocPart;
        match part {
            DocPart::Prompt => &self.prompt,
            DocPart::Reply => &self.reply,
            DocPart::WorkLog | DocPart::Thinking => &[],
        }
    }

    /// The ranges of `part`; the work log and thinking have none, highlights cover the prompt and reply.
    pub fn part_mut(
        &mut self,
        part: crate::tui::selection::DocPart,
    ) -> Option<&mut Vec<(usize, usize)>> {
        use crate::tui::selection::DocPart;
        match part {
            DocPart::Prompt => Some(&mut self.prompt),
            DocPart::Reply => Some(&mut self.reply),
            DocPart::WorkLog | DocPart::Thinking => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.prompt.is_empty() && self.reply.is_empty()
    }
}

/// What a pick in the Model Picker applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPickerPurpose {
    /// The next prompt of a Discussion window.
    Window(usize),
    /// A new sibling of this node, running the same prompt with the picked model.
    Duplicate(crate::conversation::NodeId),
}

/// Models offered by the Model Picker.
#[derive(Clone, Default)]
pub struct ModelCatalog {
    /// Result of the last `/models` fetch of each endpoint, by endpoint name.
    pub lists: HashMap<String, Result<Vec<String>, String>>,
    /// Every `endpoint × model`, in display order. No effort is listed: the picker's tag
    /// chooses it.
    pub specs: Vec<crate::model_spec::ModelSpec>,
}

impl ModelCatalog {
    pub fn set_list(
        &mut self,
        agent: &crate::agent::AgentConfig,
        endpoint: &str,
        result: Result<Vec<String>, String>,
    ) {
        use crate::model_spec::ModelSpec;
        self.lists.insert(endpoint.to_string(), result);
        self.specs.clear();
        for endpoint in &agent.endpoints {
            let Some(Ok(models)) = self.lists.get(&endpoint.name) else {
                continue;
            };
            for model in models {
                self.specs.push(ModelSpec::bare(&endpoint.name, model));
            }
        }
    }

    /// The fetch failures, as `endpoint: reason`.
    pub fn errors(&self) -> Vec<String> {
        let mut errors: Vec<String> = self
            .lists
            .iter()
            .filter_map(|(name, result)| result.as_ref().err().map(|e| format!("{name}: {e}")))
            .collect();
        errors.sort();
        errors
    }
}

/// One commit's diff, and the summary that names its window before the diff arrives.
#[derive(Clone, Debug)]
pub struct CommitDiff {
    pub summary: String,
    pub lines: Arc<Vec<crate::git::DiffLine>>,
    pub files: Vec<crate::git::DiffFile>,
}

/// One commit's data on its way in: asked for and not back yet, answered, or failed.
#[derive(Clone, Debug)]
pub enum CommitLoad<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// Loaded commit data by commit id, kept while a log selects it or a diff window shows it. A
/// scroll through a long history asks for one commit after another, so `prune_commit_caches`
/// drops the rest. The cache has no cap of its own: one would evict the diff of a window that
/// is still open, which is that diff's only reader.
#[derive(Clone)]
pub struct CommitCache<T> {
    entries: HashMap<[u8; 20], CommitLoad<T>>,
}

impl<T> Default for CommitCache<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<T> CommitCache<T> {
    pub fn get(&self, id: [u8; 20]) -> Option<&CommitLoad<T>> {
        self.entries.get(&id)
    }

    /// Records that `id` is being loaded; `false` when it is loaded or loading already.
    pub fn begin(&mut self, id: [u8; 20]) -> bool {
        use std::collections::hash_map::Entry;
        let Entry::Vacant(slot) = self.entries.entry(id) else {
            return false;
        };
        slot.insert(CommitLoad::Loading);
        true
    }

    pub fn finish(&mut self, id: [u8; 20], result: Result<T, String>) {
        let slot = self.entries.entry(id).or_insert(CommitLoad::Loading);
        *slot = match result {
            Ok(loaded) => CommitLoad::Ready(loaded),
            Err(error) => CommitLoad::Failed(error),
        };
    }

    /// Drops every commit `keep` does not name.
    pub fn retain(&mut self, keep: &HashSet<[u8; 20]>) {
        self.entries.retain(|id, _| keep.contains(id));
    }
}

pub struct TerminalPane {
    pub ofs_buf: OfsBufVT100,
    pub title: Option<String>,
    pub pty_input_tx: Arc<tokio::sync::mpsc::Sender<PtyInputEvent>>,
    pub child_killer: Option<ControlledChildTerminationHandle>,
    pub last_size: VPSize,
    /// True when this pane was opened via `!<cmd>` rather than as an interactive shell.
    /// Command panes are dismissed by Esc or Enter instead of being auto-closed on PTY exit.
    pub is_command_pane: bool,
    /// A command that belongs to one action and nothing else: never saved with the
    /// session, and gone the moment its process exits.
    pub transient: bool,
    /// Set to true when the PTY process has exited; pane stays visible until dismissed.
    pub exited: bool,
    /// Exit code of the child process, set when `exited` becomes true.
    pub exit_code: Option<u32>,
    /// Signal name (e.g. "SIGSEGV") if the process was terminated by a signal.
    pub exit_signal: Option<String>,
    /// How many lines back from the bottom of the terminal the viewport is scrolled.
    /// 0 means showing the current buffer (bottom); >0 shows scrollback history.
    pub scroll_offset: usize,
    /// Working directory of the terminal process.
    pub cwd: camino::Utf8PathBuf,
    /// Command used to start the terminal process, if any.
    pub command: Option<String>,
    /// Set by the reader task when output reached the buffer without a render signal
    /// (the flood throttle held it back); cleared by the 1s `Tick`, which then repaints
    /// so a flooding pane still shows its progress and its final state.
    pub flush_pending: Arc<AtomicBool>,
}

impl Debug for TerminalPane {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalPane")
            .field("ofs_buf", &self.ofs_buf)
            .field("title", &self.title)
            .field("pty_input_tx", &"Sender<..>")
            .field(
                "child_killer",
                &self.child_killer.as_ref().map(|_| "ChildKiller<..>"),
            )
            .field("last_size", &self.last_size)
            .field("is_command_pane", &self.is_command_pane)
            .field("exited", &self.exited)
            .field("exit_code", &self.exit_code)
            .field("exit_signal", &self.exit_signal)
            .field("scroll_offset", &self.scroll_offset)
            .field("cwd", &self.cwd)
            .field("command", &self.command)
            .finish()
    }
}

#[derive(Clone, Default)]
pub struct AppState {
    /// The repository's files, in the order the walk found them and append-only, so a
    /// `FileKey` stays valid for the life of the state. Contended by every reader that
    /// shows a file and the watcher thread, which is the only one that writes it.
    pub files: Arc<arc_swap::ArcSwap<Vec<Arc<crate::loader::LoadedFile>>>>,
    pub root: camino::Utf8PathBuf,
    /// Shared git repository handle, opened once at startup and cheaply cloned
    /// for each background git operation instead of re-opening `root` every
    /// time. `None` only if opening fails (e.g. permissions) — git.rs call
    /// sites already handle this gracefully via `Result<_, String>`.
    pub repo: Option<gix::ThreadSafeRepository>,
    /// Pane stack, sizes, layout, and focus state.
    pub pane_manager: crate::tui::pane_manager::PaneManager,
    /// Each previewed file's search, title bar input and highlights.
    pub previews: HashMap<crate::loader::FileKey, PreviewState>,
    pub leader_active: bool,
    /// The modal painted over every pane, if one is open: while it is, no pane takes input.
    pub modal: Option<crate::tui::modal::Modal>,
    /// The window that had the keyboard before the modal opened, and gets it back when the
    /// modal closes.
    pub modal_origin: Option<crate::tui::pane_manager::Window>,
    /// The box the open modal was last painted in: its list for a picker, the whole column for
    /// the conversation panel. A wheel moves it, a pointer outside it is out of reach, and its
    /// rows are the page.
    pub modal_area: Option<crate::tui::modal::ModalBox>,
    pub window_picker:
        crate::tui::widgets::fuzzy_picker::FuzzyPickerState<crate::tui::pane_manager::Window>,
    pub theme_picker: crate::tui::widgets::fuzzy_picker::FuzzyPickerState<String>,
    pub theme_picker_light: bool,
    pub theme: crate::tui::theme::HelixTheme,
    pub saved_theme: crate::tui::theme::HelixTheme,
    /// Terminal panes keyed by their unique ID.
    pub terminal_panes: HashMap<usize, Arc<parking_lot::Mutex<TerminalPane>>>,
    /// Terminal windows restored from the session that still need a PTY spawned.
    pub pending_terminals: HashMap<usize, crate::tui::session::TerminalRestoreInfo>,
    /// Git log windows keyed by their unique ID.
    pub git_logs: HashMap<usize, GitLogWindowState>,
    /// Cached flat list of all branches and tags for the branch picker.
    pub git_refs: Option<Arc<Vec<crate::git::GitRef>>>,
    /// The diff of each commit a diff window shows, keyed by commit object id.
    pub commit_diffs: CommitCache<Arc<CommitDiff>>,
    /// The search of each diff window, by commit. In memory only: a search is dropped with
    /// the window, as a file preview's is.
    pub diff_searches: HashMap<[u8; 20], DiffSearchState>,
    /// The folds of each diff window, by commit. Kept apart from `diff_searches`, which Esc
    /// drops whole; not saved with the session.
    pub diff_views: HashMap<[u8; 20], DiffViewState>,
    /// The header of each commit a log shows, keyed by commit object id.
    pub commit_headers: CommitCache<Arc<crate::git::CommitHeader>>,
    /// Maps editor terminal IDs back to the FileKey they should restore on exit.
    pub terminal_to_preview: HashMap<usize, crate::loader::FileKey>,
    /// Agent conversation tree, read at startup.
    pub conversations: Arc<parking_lot::RwLock<crate::conversation::ConversationTree>>,
    /// The repository's personal todo list, read at startup.
    pub todos: Arc<parking_lot::RwLock<crate::todo::TodoStore>>,
    pub tree_view: TreeViewState,
    /// Which list the conversation panel shows; kept between openings.
    pub tree_mode: TreeMode,
    pub todo_view: TodoViewState,
    /// Discussion windows keyed by their unique ID.
    pub discussions: HashMap<usize, DiscussionState>,
    /// Highlights of the nodes shown in Discussion windows, by node.
    pub discussion_highlights: HashMap<crate::conversation::NodeId, NodeHighlights>,
    /// Todo windows keyed by their unique ID.
    pub todo_windows: HashMap<usize, TodoWindowState>,
    /// Windows that write a new todo item, by window id; they have no `todo_windows` entry.
    pub todo_drafts: HashMap<usize, TodoDraft>,
    /// Items the summary model is reading the body of.
    pub todo_summaries: std::collections::HashSet<crate::todo::TodoId>,
    /// Highlights of the todo items shown in Todo windows, by item.
    pub todo_highlights: HashMap<crate::todo::TodoId, TodoHighlights>,
    /// Endpoints, tokens and agent settings from `config.kdl` and `auth.kdl`.
    pub agent: Arc<crate::agent::AgentConfig>,
    pub models: ModelCatalog,
    /// Last known usage of the spending behind each endpoint, by endpoint name; kept
    /// in `<data_dir>/usage.json`.
    pub usage: HashMap<String, crate::usage::Usage>,
    /// MCP servers of the repository, as saved in its session.
    pub mcp_servers: Vec<crate::agent::mcp::McpServerDecl>,
    /// The running MCP servers, shared with the turns.
    pub mcp: Arc<crate::agent::mcp::McpHost>,
    /// Markdown shown in the report windows, by window id. In memory only: a report is not
    /// saved, and leaves nothing behind when its window closes.
    pub reports: HashMap<usize, ReportState>,
    /// Next id of a terminal, git log, discussion or report window; see `next_id`.
    pub next_window_id: usize,
    /// Model last picked during this run, offered to new conversations.
    pub last_picked_model: Option<crate::model_spec::ModelSpec>,
    /// Model Picker entries are indexes into `models.specs`.
    pub model_picker: crate::tui::widgets::fuzzy_picker::FuzzyPickerState<usize>,
    pub model_picker_effort: crate::model_spec::Effort,
    /// Branch Picker rows: HEAD, or an index into `git_refs`.
    pub branch_picker: crate::tui::widgets::fuzzy_picker::FuzzyPickerState<
        crate::tui::modal::branch_picker::BranchRow,
    >,
    /// Turns in progress, by node.
    pub running_turns: HashMap<crate::conversation::NodeId, crate::agent::turn::TurnHandle>,
    /// Animation step shared by every spinner on screen; advanced by `TurnTick`.
    pub spinner_tick: u8,
    /// Prompts waiting for their turn, next to start first. Never saved with the session.
    pub queued_turns: Vec<PendingTurn>,
    /// The head of the queue left it without a turn finishing: the next tick starts what follows.
    pub release_pending: bool,
    /// The `after-agents` command, in memory only; replacing or clearing it kills a running one.
    pub after_agents: Option<crate::tui::after_agents::AfterAgents>,
    pub after_agents_grace: Duration,
    /// Other apps with turns running or queued, as of the last tick of a command that waits for them.
    pub other_busy_apps: usize,
    /// This app's turn count, published for the other apps' `after-agents`.
    pub turn_marker: Option<Arc<parking_lot::Mutex<crate::tui::turn_marker::TurnMarker>>>,
    /// Aliases from `config.kdl`.
    pub config_aliases: Vec<crate::config::Alias>,
    /// Session Picker rows: indexes into `sessions`.
    pub session_picker: crate::tui::widgets::fuzzy_picker::FuzzyPickerState<usize>,
    /// What the session picker lists, `None` until the listing thread answers.
    pub sessions: Option<Arc<Vec<crate::tui::modal::session_picker::SessionEntry>>>,
    /// The session a first Ctrl+X in the picker marked, which a second one ends.
    pub session_armed: Option<camino::Utf8PathBuf>,
    /// How this project's path, and every other, is written for the user.
    pub path_style: crate::util::path_style::PathStyle,
    /// `padding` from `config.kdl`.
    pub padding: usize,
    /// Aliases of this repository, saved in its session; they win over the config's.
    pub project_aliases: Vec<crate::config::Alias>,
    /// The user allowed agent turns in this repository, saved in its session. Until it is
    /// set, every turn is refused.
    pub trusted: bool,
    /// How the session daemon loads this repository's environment, saved in its session. Read
    /// by the daemon before it starts the app, so a change applies to the next session.
    pub environment: crate::environment::EnvironmentOverride,
    /// The `environment::flake_hash` of the flake this app was started under, taken at startup
    /// once nix has written `flake.lock`. Announcing a change to it clears this, so the notice
    /// shows once per app start; a restart is a new app. `None` from the start when `flake.nix`
    /// was edited during the evaluation, which is announced then.
    pub loaded_flake: Option<String>,
    /// `:restart` was asked for: the app saves its session and exits with
    /// `session_daemon::RESTART_CODE`, which starts a new app on a fresh pty.
    pub restart_requested: bool,
    pub next_after_agents_run: u64,
    pub mouse_drag_active: bool,
    /// Window whose input holds the mouse selection in progress.
    pub input_drag: Option<crate::tui::pane_manager::Window>,
    pub terminal_grabbed: bool,
    /// The side of the focused column `focus::focus_window` opens windows on. A backward
    /// key sets it to `Before` for the event it handles, and for the picker it opens until
    /// that picker closes: the window opens later, when a row is chosen.
    pub open_side: crate::tui::pane_manager::Side,
    pub text_selection: Option<crate::tui::selection::TextSelection>,
    pub session_dirty: bool,
    /// Whether the worktree has uncommitted changes and whether HEAD is detached,
    /// refreshed periodically by a background `git::repo_status` check.
    pub repo_status: crate::git::RepoStatus,
    /// The branch this run checked out from when it detached the worktree, which is what
    /// `git switch` goes back to. A detach made in a terminal leaves this `None`.
    pub detached_from: Option<String>,
    pub symbol_highlights: Vec<SymbolHighlightGroup>,
    pub next_palette_index: usize,
    /// The `<leader>:` command line, open over the status bar. Transient.
    pub command_line: Option<crate::tui::command_line::CommandLine>,
    /// Configurable top-level (leader + global) key bindings.
    pub keymap: crate::tui::keymap::Keymap,
    /// Which Cargo features rust-analyzer analyzes; set via `features`/`all-features`/
    /// `default-features` on the global command line, persisted per-project in the
    /// session file.
    pub cargo_features: crate::lsp::CargoFeatureSelection,
}

impl AppState {
    /// Whether key presses reach the panes: they do not while a modal or the command line is
    /// up, both of which paint over the panes and take every key themselves.
    pub fn panes_have_keyboard(&self) -> bool {
        self.modal.is_none() && self.command_line.is_none()
    }

    /// A fresh id for a terminal, git log, discussion or report window. Windows are
    /// keyed by their `Window` variant, so the kinds share one counter.
    pub fn next_id(&mut self) -> usize {
        let id = self.next_window_id;
        self.next_window_id += 1;
        id
    }

    pub fn mark_session_dirty(&mut self) {
        self.session_dirty = true;
    }

    /// The highlights of `key`, empty when it has none.
    pub fn highlights(
        &self,
        key: crate::loader::FileKey,
    ) -> &crate::tui::file_highlights::FileHighlights {
        self.previews
            .get(&key)
            .map_or(&crate::tui::file_highlights::NO_HIGHLIGHTS, |preview| {
                &preview.highlights
            })
    }

    /// The state of `key`'s preview, created empty if it has none yet.
    pub fn preview_mut(&mut self, key: crate::loader::FileKey) -> &mut PreviewState {
        self.previews.entry(key).or_default()
    }

    /// Replaces the highlighted lines of `key`; an empty `lines` clears them.
    pub fn set_highlights(
        &mut self,
        key: crate::loader::FileKey,
        lines: Vec<crate::tui::file_highlights::LineRange>,
    ) {
        self.preview_mut(key).highlights.lines = lines;
        self.prune_preview(key);
    }

    pub fn set_text_highlights(
        &mut self,
        key: crate::loader::FileKey,
        marks: Vec<crate::tui::file_highlights::TextMark>,
    ) {
        self.preview_mut(key).highlights.text = marks;
        self.prune_preview(key);
    }

    /// How `key` is drawn: the reader's choice, else what its extension suggests.
    pub fn preview_view(&self, key: crate::loader::FileKey) -> PreviewView {
        self.previews
            .get(&key)
            .and_then(|preview| preview.view)
            .unwrap_or_else(|| PreviewView::default_for(&self.files.load()[key.0].path))
    }

    pub fn shows_markdown(&self, key: crate::loader::FileKey) -> bool {
        self.preview_view(key) == PreviewView::Rendered
    }

    pub fn is_markdown(&self, key: crate::loader::FileKey) -> bool {
        PreviewView::is_markdown_path(&self.files.load()[key.0].path)
    }

    /// Replaces the search of `key`; `None` clears it.
    pub fn set_search(&mut self, key: crate::loader::FileKey, search: Option<TextSearch>) {
        self.preview_mut(key).search = search;
        self.prune_preview(key);
    }

    /// Replaces the title bar input of `key`; `None` closes it.
    pub fn set_input(&mut self, key: crate::loader::FileKey, input: Option<PreviewInput>) {
        self.preview_mut(key).input = input;
        self.prune_preview(key);
    }

    /// What closing `key`'s window drops: its search, its input, its error and its rendered
    /// layout. The highlights and the view stay.
    pub fn close_preview(&mut self, key: crate::loader::FileKey) {
        if let Some(preview) = self.previews.get_mut(&key) {
            preview.search = None;
            preview.input = None;
            preview.error = None;
            preview.rendered = None;
        }
        self.prune_preview(key);
    }

    fn prune_preview(&mut self, key: crate::loader::FileKey) {
        if self.previews.get(&key).is_some_and(PreviewState::is_empty) {
            self.previews.remove(&key);
        }
    }

    /// Rechecks the worktree's status off the main thread; the answer comes back as
    /// `RepoStatusLoaded`.
    pub fn spawn_status_check(&self, main_tx: crate::signal::MainTx) {
        use crate::signal::AppSignal;
        if self.repo.is_none() {
            return;
        }
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let result = crate::git::repo_status(&root);
            crate::signal::send(&main_tx, AppSignal::RepoStatusLoaded(result));
        });
    }

    /// The input `window` shows right now, if any.
    pub fn open_input(
        &mut self,
        window: &crate::tui::pane_manager::Window,
    ) -> Option<&mut crate::tui::widgets::input_line::InputLine> {
        use crate::tui::pane_manager::Window;
        match window {
            Window::Discussion(id) => self.discussions.get_mut(id).map(|shown| &mut shown.draft),
            Window::GitLog(id) => {
                let win = self.git_logs.get_mut(id)?;
                if win.search_active {
                    Some(&mut win.query)
                } else {
                    None
                }
            }
            Window::FilePreview(key) => self
                .previews
                .get_mut(key)
                .and_then(|preview| preview.input.as_mut())
                .map(PreviewInput::line_mut),
            Window::Terminal(_) | Window::Report(_) | Window::CommitDiff(_) | Window::Todo(_) => {
                None
            }
        }
    }

    /// Hands a mouse event to the input of `window`: true when the input took it. A
    /// selection it starts holds the mouse until the button is released.
    pub fn input_mouse(
        &mut self,
        window: crate::tui::pane_manager::Window,
        mouse: &MouseInput,
    ) -> bool {
        let Some(input) = self.open_input(&window) else {
            return false;
        };
        if !input.handle_mouse(mouse) {
            return false;
        }
        let selecting = input.selecting();
        self.input_drag = selecting.then_some(window);
        self.mouse_drag_active = selecting;
        true
    }

    /// Drops the input selection in progress, if any.
    pub fn cancel_input_drag(&mut self) {
        let Some(window) = self.input_drag.take() else {
            return;
        };
        if let Some(input) = self.open_input(&window) {
            input.cancel_select();
        }
        self.mouse_drag_active = false;
    }

    pub fn with_terminal<R>(&self, id: usize, f: impl FnOnce(&TerminalPane) -> R) -> Option<R> {
        self.terminal_panes.get(&id).map(|p| f(&p.lock()))
    }

    pub fn with_terminal_mut<R>(
        &self,
        id: usize,
        f: impl FnOnce(&mut TerminalPane) -> R,
    ) -> Option<R> {
        self.terminal_panes.get(&id).map(|p| f(&mut p.lock()))
    }
}

impl AppState {
    pub fn new(
        files: Arc<arc_swap::ArcSwap<Vec<Arc<crate::loader::LoadedFile>>>>,
        root: camino::Utf8PathBuf,
        theme: crate::tui::theme::HelixTheme,
        keymap: crate::tui::keymap::Keymap,
    ) -> Self {
        use crate::agent::mcp::McpHost;
        use crate::tui::pane_manager::PaneManager;
        let saved_theme = theme.clone();
        let pane_manager = PaneManager::new();
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).ok();
        let mcp = Arc::new(McpHost::new(root.clone()));

        Self {
            files,
            root,
            repo,
            pane_manager,
            theme,
            saved_theme,
            mcp,
            after_agents_grace: Duration::from_secs(crate::config::DEFAULT_GRACE_SECONDS),
            padding: crate::config::DEFAULT_PADDING,
            keymap,
            ..Self::default()
        }
    }
}

#[cfg(test)]
impl TerminalPane {
    /// An empty pane of `size` that no PTY backs, and the receiver of what is typed into it.
    pub(crate) fn for_test(size: VPSize) -> (Self, tokio::sync::mpsc::Receiver<PtyInputEvent>) {
        let (pty_input_tx, rx) = tokio::sync::mpsc::channel(8);
        let pane = Self {
            ofs_buf: OfsBufVT100::new_empty(size),
            title: None,
            pty_input_tx: Arc::new(pty_input_tx),
            child_killer: None,
            last_size: size,
            is_command_pane: false,
            transient: false,
            exited: false,
            exit_code: None,
            exit_signal: None,
            scroll_offset: 0,
            cwd: camino::Utf8PathBuf::from("/"),
            command: None,
            flush_pending: Default::default(),
        };
        (pane, rx)
    }
}

#[cfg(test)]
impl AppState {
    /// A state over `root` with no files, the default theme and the default keymap.
    pub(crate) fn for_test(root: camino::Utf8PathBuf) -> Self {
        Self::for_test_with_files(Vec::new(), root)
    }

    /// `for_test` over a root that does not exist.
    pub(crate) fn blank_for_test() -> Self {
        Self::for_test(camino::Utf8PathBuf::from("/tmp/nowhere"))
    }

    /// Like `for_test`, over `files`.
    pub(crate) fn for_test_with_files(
        files: Vec<Arc<crate::loader::LoadedFile>>,
        root: camino::Utf8PathBuf,
    ) -> Self {
        Self::new(
            Arc::new(arc_swap::ArcSwap::from_pointee(files)),
            root,
            crate::tui::theme::HelixTheme::bundled_default(),
            crate::tui::keymap::Keymap::default(),
        )
    }
}

impl Debug for AppState {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let count = self.files.load().len();
        write!(
            f,
            "AppState {{ files: {}, stack: {:?}, focused: {:?} }}",
            count,
            self.pane_manager.window_stack,
            self.pane_manager.focused_window()
        )
    }
}

impl Display for AppState {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "AppState[files={}]", self.files.load().len())
    }
}

#[derive(Clone, Debug)]
pub struct SymbolHighlightGroup {
    pub qualified_name: String,
    pub origin_file: crate::loader::FileKey,
    pub origin_line: u32,
    pub origin_char: u32,
    /// Word originally clicked, re-sent on rebuild so the PlainText-hover
    /// fallback synthesizes the same `parent::word` qualified name.
    pub origin_word: Option<String>,
    pub origin_byte_start: Option<usize>,
    pub origin_byte_end: Option<usize>,
    pub color: RgbValue,
    pub locations: Vec<crate::signal::SymbolRefLocation>,
    pub needs_rebuild: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum SearchDirection {
    #[default]
    Forward,
    Backward,
}

/// The search a diff window's `/` and `?` work with, and the input being typed into it.
#[derive(Clone, Default)]
pub struct DiffSearchState {
    /// The direction the input was opened in, which the title bar's prompt also names.
    pub direction: SearchDirection,
    /// The input being typed; `None` when the search bar is closed.
    pub input: Option<crate::tui::widgets::input_line::InputLine>,
    pub search: Option<TextSearch>,
    /// The last search error and when it was set, shown in the title bar for a few seconds.
    pub error: Option<(String, std::time::Instant)>,
}

impl DiffSearchState {
    /// The key that opens the search bar, as the title bar shows it.
    pub fn prompt(&self) -> &'static str {
        match self.direction {
            SearchDirection::Backward => "?",
            SearchDirection::Forward => "/",
        }
    }
}

/// Which files of a diff window are folded down to their header, by index into
/// `CommitDiff::files`, and the list of rows that leaves visible.
///
/// The rows are rebuilt only when a fold changes, so a frame and a keypress read them
/// instead of walking every diff line again.
#[derive(Clone, Debug)]
pub struct DiffViewState {
    collapsed: HashSet<usize>,
    rows: Vec<crate::tui::panes::commit_diff_pane::DiffRow>,
    /// The rows the last frame had on screen, a cut one included: a match on that cut row
    /// is still one the reader sees, so `n` goes on from it.
    shown: usize,
}

impl DiffViewState {
    pub fn new(diff: &CommitDiff) -> Self {
        let collapsed = crate::tui::panes::commit_diff_pane::default_collapsed(&diff.files);
        let rows = crate::tui::panes::commit_diff_pane::diff_rows(
            diff.lines.len(),
            &diff.files,
            &collapsed,
        );
        Self {
            collapsed,
            rows,
            shown: 0,
        }
    }

    pub fn is_folded(&self, file: usize) -> bool {
        self.collapsed.contains(&file)
    }

    pub fn collapsed(&self) -> &HashSet<usize> {
        &self.collapsed
    }

    pub fn rows(&self) -> &[crate::tui::panes::commit_diff_pane::DiffRow] {
        &self.rows
    }

    pub fn shown(&self) -> usize {
        self.shown
    }

    pub fn set_shown(&mut self, shown: usize) {
        self.shown = shown;
    }

    /// `false` when `file` already was in that state, and the rows stayed as they were.
    pub fn set_folded(&mut self, diff: &CommitDiff, file: usize, folded: bool) -> bool {
        let changed = if folded {
            self.collapsed.insert(file)
        } else {
            self.collapsed.remove(&file)
        };
        if changed {
            self.rows = crate::tui::panes::commit_diff_pane::diff_rows(
                diff.lines.len(),
                &diff.files,
                &self.collapsed,
            );
        }
        changed
    }
}

/// The state of one previewed file, kept in `AppState::previews`.
#[derive(Clone, Default)]
pub struct PreviewState {
    /// Regex search (vim-style `/` `?` `n` `N`), never saved; dropped when the window closes.
    pub search: Option<TextSearch>,
    /// The input open in the title bar; dropped when the window closes.
    pub input: Option<PreviewInput>,
    /// Saved by path; kept on close.
    pub highlights: crate::tui::file_highlights::FileHighlights,
    /// How the file is drawn once the reader has chosen; until then
    /// [`PreviewView::default_for`] decides.
    pub view: Option<PreviewView>,
    /// A markdown file laid out for the rendered view, kept with the file rather than the pane
    /// slot so a window moved to another slot is not laid out again.
    pub(crate) rendered: Option<crate::tui::widgets::markdown::Rendered>,
    /// The last search error and when it was set, shown in the title bar for a few
    /// seconds; dropped when the window closes.
    pub error: Option<(String, std::time::Instant)>,
}

impl PreviewState {
    fn is_empty(&self) -> bool {
        self.search.is_none()
            && self.input.is_none()
            && self.highlights.is_empty()
            && self.view.is_none()
            && self.error.is_none()
            && self.rendered.is_none()
    }
}

/// How a file preview draws its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewView {
    Source,
    Rendered,
}

impl PreviewView {
    pub fn is_markdown_path(path: &camino::Utf8Path) -> bool {
        path.extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
        })
    }

    pub fn default_for(path: &camino::Utf8Path) -> Self {
        if Self::is_markdown_path(path) {
            Self::Rendered
        } else {
            Self::Source
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Source => Self::Rendered,
            Self::Rendered => Self::Source,
        }
    }
}

/// The input open in a file preview's title bar: the `/` `?` search.
#[derive(Clone)]
pub enum PreviewInput {
    /// Prefilled with the file's active pattern; the direction is the key that opened it.
    Search(crate::tui::widgets::input_line::InputLine, SearchDirection),
}

impl PreviewInput {
    pub fn line(&self) -> &crate::tui::widgets::input_line::InputLine {
        match self {
            Self::Search(line, _) => line,
        }
    }

    pub fn line_mut(&mut self) -> &mut crate::tui::widgets::input_line::InputLine {
        match self {
            Self::Search(line, _) => line,
        }
    }
}

/// Active regex search over a window's text. Built on commit (`Enter`); cleared when the
/// committed pattern is empty. `regex::Regex` is `Clone` (reference-counted internally), so
/// this is fine under `AppState: Clone`.
///
/// Both the file preview and a commit's diff keep one: the matches are found in whatever
/// text the window lays out, and only the step from one match to the next is shared.
#[derive(Clone)]
pub struct TextSearch {
    pub pattern: String,
    pub regex: regex::Regex,
    pub direction: SearchDirection,
    /// The match `n`/`N` currently sits on: `(line_idx, match_start_byte_within_line)`.
    pub current: Option<(usize, usize)>,
}

impl TextSearch {
    /// The match `n`/`N` moves to out of `matches` — `(line, start, end)` per line, in
    /// document order — wrapping around. `direction` is the key's, which `N` inverts, and
    /// `scroll` is where the window sits, which is what a search with no current match
    /// counts from.
    ///
    /// Searching again from no match starts at the first one at or after the view, so a
    /// fresh `/` looks ahead of the reader instead of jumping back to the top.
    pub fn step(
        &self,
        matches: &[(usize, usize, usize)],
        scroll: usize,
        direction: SearchDirection,
    ) -> Option<(usize, usize, usize)> {
        if matches.is_empty() {
            return None;
        }
        let target = match direction {
            SearchDirection::Forward => match self.current {
                Some((line, start)) => matches
                    .iter()
                    .position(|&(l, s, _)| (l, s) > (line, start))
                    .unwrap_or(0),
                None => matches
                    .iter()
                    .position(|&(l, _, _)| l >= scroll)
                    .unwrap_or(0),
            },
            SearchDirection::Backward => match self.current {
                Some((line, start)) => matches
                    .iter()
                    .rposition(|&(l, s, _)| (l, s) < (line, start))
                    .unwrap_or(matches.len() - 1),
                None => matches
                    .iter()
                    .rposition(|&(l, _, _)| l <= scroll)
                    .unwrap_or(matches.len() - 1),
            },
        };
        matches.get(target).copied()
    }
}

pub const SYMBOL_PALETTE: [RgbValue; 8] = [
    RgbValue {
        red: 255,
        green: 100,
        blue: 100,
    },
    RgbValue {
        red: 100,
        green: 200,
        blue: 255,
    },
    RgbValue {
        red: 255,
        green: 200,
        blue: 100,
    },
    RgbValue {
        red: 150,
        green: 255,
        blue: 100,
    },
    RgbValue {
        red: 255,
        green: 150,
        blue: 255,
    },
    RgbValue {
        red: 255,
        green: 255,
        blue: 100,
    },
    RgbValue {
        red: 100,
        green: 150,
        blue: 255,
    },
    RgbValue {
        red: 200,
        green: 255,
        blue: 200,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_cache_loads_once_and_keeps_the_answer() {
        let mut cache: CommitCache<String> = CommitCache::default();
        let id = [1u8; 20];
        assert!(cache.begin(id), "the first ask starts a load");
        assert!(!cache.begin(id), "the second does not");
        cache.finish(id, Ok("loaded".to_string()));
        assert!(!cache.begin(id), "a finished commit is not loaded again");
        match cache.get(id) {
            Some(CommitLoad::Ready(value)) => assert_eq!(value, "loaded"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_commit_cache_drops_what_no_log_selects() {
        let mut cache: CommitCache<String> = CommitCache::default();
        cache.begin([1u8; 20]);
        cache.begin([2u8; 20]);
        cache.retain(&HashSet::from([[2u8; 20]]));
        assert!(cache.get([1u8; 20]).is_none());
        assert!(matches!(cache.get([2u8; 20]), Some(CommitLoad::Loading)));
    }

    #[test]
    fn a_commit_cache_keeps_every_diff_until_a_prune() {
        let mut cache: CommitCache<String> = CommitCache::default();
        for byte in 0..64u8 {
            cache.begin([byte; 20]);
        }
        for byte in 0..64u8 {
            assert!(cache.get([byte; 20]).is_some(), "{byte}");
        }
    }
}
