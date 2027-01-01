#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::collections::{HashMap, HashSet};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;
use std::time::Duration;

/// A mouse selection in progress, wherever it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseDrag {
    pub active: bool,
    /// Window whose input holds the selection.
    pub input: Option<crate::tui::pane_manager::Window>,
}

/// One commit's data on its way in: asked for and not back yet, answered, or failed.
#[derive(Clone, Debug)]
pub enum CommitLoad<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// Loaded commit data by what it was asked for: a commit, or the target of a diff. Kept while
/// a log selects it or a diff window shows it. A scroll through a long history asks for one
/// commit after another, so `prune_commit_caches` drops the rest. The cache has no cap of its
/// own: one would evict the diff of a window that is still open, which is that diff's only
/// reader.
#[derive(Clone)]
pub struct CommitCache<K, T> {
    entries: HashMap<K, CommitLoad<T>>,
}

impl<K, T> Default for CommitCache<K, T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<K: Copy + Eq + std::hash::Hash, T> CommitCache<K, T> {
    pub fn get(&self, id: K) -> Option<&CommitLoad<T>> {
        self.entries.get(&id)
    }

    /// Records that `id` is being loaded; `false` when it is loaded or loading already.
    pub fn begin(&mut self, id: K) -> bool {
        use std::collections::hash_map::Entry;
        let Entry::Vacant(slot) = self.entries.entry(id) else {
            return false;
        };
        slot.insert(CommitLoad::Loading);
        true
    }

    pub fn finish(&mut self, id: K, result: Result<T, String>) {
        let slot = self.entries.entry(id).or_insert(CommitLoad::Loading);
        *slot = match result {
            Ok(loaded) => CommitLoad::Ready(loaded),
            Err(error) => CommitLoad::Failed(error),
        };
    }

    /// Drops every entry `keep` does not name.
    pub fn retain(&mut self, keep: &HashSet<K>) {
        self.entries.retain(|id, _| keep.contains(id));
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
    /// time. `None` only if opening fails (e.g. permissions) — git call
    /// sites already handle this gracefully via `Result<_, String>`.
    pub repo: Option<gix::ThreadSafeRepository>,
    /// Pane stack, sizes, layout, and focus state.
    pub pane_manager: crate::tui::pane_manager::PaneManager,
    /// Each previewed file's search, title bar input and highlights.
    pub previews: HashMap<crate::loader::FileKey, crate::tui::panes::preview::PreviewState>,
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
    pub terminal_panes:
        HashMap<usize, Arc<parking_lot::Mutex<crate::tui::panes::terminal::state::TerminalPane>>>,
    /// Terminal windows restored from the session that still need a PTY spawned.
    pub pending_terminals: HashMap<usize, crate::tui::session::TerminalRestoreInfo>,
    /// Git log windows keyed by their unique ID.
    pub git_logs: HashMap<usize, crate::tui::panes::git_log::state::GitLogWindowState>,
    /// Cached flat list of all branches and tags for the branch picker.
    pub git_refs: Option<Arc<Vec<crate::git::log::GitRef>>>,
    pub commit_diffs: CommitCache<crate::git::diff::DiffTarget, Arc<crate::git::diff::CommitDiff>>,
    /// The search of each diff window. In memory only: a search is dropped with
    /// the window, as a file preview's is.
    pub diff_searches: HashMap<crate::git::diff::DiffTarget, crate::tui::search_bar::SearchBar>,
    /// The folds of each diff window. Kept apart from `diff_searches`, which Esc
    /// drops whole; not saved with the session.
    pub diff_views:
        HashMap<crate::git::diff::DiffTarget, crate::tui::panes::diff_view::DiffViewState>,
    /// Why a diff window's last key did nothing. Kept apart from `diff_searches`, since a
    /// window without a search refuses too.
    pub diff_notices: HashMap<crate::git::diff::DiffTarget, crate::tui::notice::Notice>,
    /// The header of each commit a log shows, keyed by commit object id.
    pub commit_headers: CommitCache<[u8; 20], Arc<crate::git::log::CommitHeader>>,
    /// Maps editor terminal IDs back to the FileKey they should restore on exit.
    pub terminal_to_preview: HashMap<usize, crate::loader::FileKey>,
    /// Agent conversation tree, read at startup.
    pub conversations: Arc<parking_lot::RwLock<crate::conversation::ConversationTree>>,
    /// The repository's personal todo list, read at startup.
    pub todos: Arc<parking_lot::RwLock<crate::todo::TodoStore>>,
    pub tree_view: crate::tui::modal::conversation_tree::state::TreeViewState,
    /// Which list the conversation panel shows; kept between openings.
    pub tree_mode: crate::tui::modal::conversation_tree::state::TreeMode,
    pub todo_view: crate::tui::modal::conversation_tree::state::TodoViewState,
    /// Discussion windows keyed by their unique ID.
    pub discussions: HashMap<usize, crate::tui::panes::discussion::state::DiscussionState>,
    /// Highlights of the nodes shown in Discussion windows, by node.
    pub discussion_highlights:
        HashMap<crate::conversation::NodeId, crate::tui::panes::discussion::state::NodeHighlights>,
    /// Todo windows keyed by their unique ID.
    pub todo_windows: HashMap<usize, crate::tui::panes::todo::state::TodoWindowState>,
    /// Windows that write a new todo item, by window id; they have no `todo_windows` entry.
    pub todo_drafts: HashMap<usize, crate::tui::panes::todo::state::TodoDraft>,
    /// Items the summary model is reading the body of.
    pub todo_summaries: std::collections::HashSet<crate::todo::TodoId>,
    /// Highlights of the todo items shown in Todo windows, by item.
    pub todo_highlights:
        HashMap<crate::todo::TodoId, crate::tui::panes::todo::state::TodoHighlights>,
    /// Endpoints, tokens and agent settings from `config.kdl` and `auth.kdl`.
    pub agent: Arc<crate::agent::AgentConfig>,
    pub models: crate::tui::modal::model_picker::ModelCatalog,
    /// Last known usage of the spending behind each endpoint, by endpoint name; kept
    /// in `<data_dir>/usage.json`.
    pub usage: HashMap<String, crate::usage::Usage>,
    /// MCP servers of the repository, as saved in its session.
    pub mcp_servers: Vec<crate::agent::mcp::McpServerDecl>,
    /// The running MCP servers, shared with the turns.
    pub mcp: Arc<crate::agent::mcp::McpHost>,
    /// Markdown shown in the report windows, by window id. In memory only: a report is not
    /// saved, and leaves nothing behind when its window closes.
    pub reports: HashMap<usize, crate::tui::panes::report_pane::ReportState>,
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
    /// Diff File Picker rows: indexes into the files of the diff the modal names.
    pub diff_file_picker: crate::tui::widgets::fuzzy_picker::FuzzyPickerState<usize>,
    /// Turns in progress, by node.
    pub running_turns: HashMap<crate::conversation::NodeId, crate::agent::turn::TurnHandle>,
    /// Animation step shared by every spinner on screen; advanced by `TurnTick`.
    pub spinner_tick: u8,
    pub turn_queue: crate::tui::panes::discussion::queue::TurnQueue,
    pub after_agents: crate::tui::after_agents::AfterAgentsState,
    /// Last message to report in the status bar, cleared by the next key.
    pub notice: Option<String>,
    /// MCP servers added from the command line whose start is still to be reported.
    pub announced_starts: HashSet<String>,
    /// Aliases from `config.kdl`.
    pub config_aliases: Vec<crate::config::Alias>,
    /// Session Picker rows: indexes into `sessions`.
    pub session_picker: crate::tui::widgets::fuzzy_picker::FuzzyPickerState<usize>,
    /// What the session picker lists, `None` until the listing thread answers.
    pub sessions: Option<Arc<Vec<crate::session_daemon::SessionEntry>>>,
    /// The session a first Ctrl+X in the picker marked, which a second one ends.
    pub session_armed: Option<camino::Utf8PathBuf>,
    /// How this project's path, and every other, is written for the user.
    pub path_style: crate::util::path_style::PathStyle,
    /// `writable` from `config.kdl`, as written.
    pub config_writable: Vec<String>,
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
    /// How much of the host an agent turn may write, saved in the session.
    pub writes: crate::write_scope::WriteScope,
    /// The `environment::flake_hash` of the flake this app was started under, taken at startup
    /// once nix has written `flake.lock`. Announcing a change to it clears this, so the notice
    /// shows once per app start; a restart is a new app. `None` from the start when `flake.nix`
    /// was edited during the evaluation, which is announced then.
    pub loaded_flake: Option<String>,
    /// `:restart` was asked for: the app saves its session and exits with
    /// `session_daemon::RESTART_CODE`, which starts a new app on a fresh pty.
    pub restart_requested: bool,
    pub drag: crate::tui::state::MouseDrag,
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
    pub symbol_highlights: Vec<crate::tui::symbols::SymbolHighlightGroup>,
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
    pub fn preview_mut(
        &mut self,
        key: crate::loader::FileKey,
    ) -> &mut crate::tui::panes::preview::PreviewState {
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
    pub fn preview_view(
        &self,
        key: crate::loader::FileKey,
    ) -> crate::tui::panes::preview::PreviewView {
        self.previews
            .get(&key)
            .and_then(|preview| preview.view)
            .unwrap_or_else(|| {
                crate::tui::panes::preview::PreviewView::default_for(&self.files.load()[key.0].path)
            })
    }

    pub fn shows_markdown(&self, key: crate::loader::FileKey) -> bool {
        use crate::tui::panes::preview::PreviewView;
        self.preview_view(key) == PreviewView::Rendered
    }

    pub fn is_markdown(&self, key: crate::loader::FileKey) -> bool {
        crate::tui::panes::preview::PreviewView::is_markdown_path(&self.files.load()[key.0].path)
    }

    /// What closing `key`'s window drops: its search, its input, its error and its rendered
    /// layout. The highlights and the view stay.
    pub fn close_preview(&mut self, key: crate::loader::FileKey) {
        if let Some(preview) = self.previews.get_mut(&key) {
            preview.search_bar = crate::tui::search_bar::SearchBar::default();
            preview.rendered = None;
        }
        self.prune_preview(key);
    }

    pub(crate) fn prune_preview(&mut self, key: crate::loader::FileKey) {
        if self
            .previews
            .get(&key)
            .is_some_and(crate::tui::panes::preview::PreviewState::is_empty)
        {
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
                .and_then(|preview| preview.search_bar.input.as_mut()),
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
        self.drag.input = selecting.then_some(window);
        self.drag.active = selecting;
        true
    }

    /// Drops the input selection in progress, if any.
    pub fn cancel_input_drag(&mut self) {
        let Some(window) = self.drag.input.take() else {
            return;
        };
        if let Some(input) = self.open_input(&window) {
            input.cancel_select();
        }
        self.drag.active = false;
    }

    pub fn with_terminal<R>(
        &self,
        id: usize,
        f: impl FnOnce(&crate::tui::panes::terminal::state::TerminalPane) -> R,
    ) -> Option<R> {
        self.terminal_panes.get(&id).map(|p| f(&p.lock()))
    }

    pub fn with_terminal_mut<R>(
        &self,
        id: usize,
        f: impl FnOnce(&mut crate::tui::panes::terminal::state::TerminalPane) -> R,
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
            after_agents: crate::tui::after_agents::AfterAgentsState {
                grace: Duration::from_secs(crate::config::DEFAULT_GRACE_SECONDS),
                ..crate::tui::after_agents::AfterAgentsState::default()
            },
            padding: crate::config::DEFAULT_PADDING,
            keymap,
            ..Self::default()
        }
    }
}

/// Runs `job` on `repo` off the main thread and sends its result as `signal`; without a
/// repository, sends the error at once, so every load answers the window that asked.
pub(crate) fn spawn_repo_job<T: Send + 'static>(
    repo: Option<gix::ThreadSafeRepository>,
    main_tx: crate::signal::MainTx,
    job: impl FnOnce(&gix::ThreadSafeRepository) -> Result<T, String> + Send + 'static,
    signal: impl FnOnce(Result<T, String>) -> crate::signal::AppSignal + Send + 'static,
) {
    match repo {
        Some(repo) => {
            tokio::task::spawn_blocking(move || {
                crate::signal::send(&main_tx, signal(job(&repo)));
            });
        }
        None => crate::signal::send(
            &main_tx,
            signal(Err("open repository: not a git repository".to_string())),
        ),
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

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum SearchDirection {
    #[default]
    Forward,
    Backward,
}

impl SearchDirection {
    pub fn reversed(self) -> Self {
        match self {
            Self::Forward => Self::Backward,
            Self::Backward => Self::Forward,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_cache_loads_once_and_keeps_the_answer() {
        let mut cache: CommitCache<[u8; 20], String> = CommitCache::default();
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
        let mut cache: CommitCache<[u8; 20], String> = CommitCache::default();
        cache.begin([1u8; 20]);
        cache.begin([2u8; 20]);
        cache.retain(&HashSet::from([[2u8; 20]]));
        assert!(cache.get([1u8; 20]).is_none());
        assert!(matches!(cache.get([2u8; 20]), Some(CommitLoad::Loading)));
    }

    #[test]
    fn a_commit_cache_keeps_every_diff_until_a_prune() {
        let mut cache: CommitCache<[u8; 20], String> = CommitCache::default();
        for byte in 0..64u8 {
            cache.begin([byte; 20]);
        }
        for byte in 0..64u8 {
            assert!(cache.get([byte; 20]).is_some(), "{byte}");
        }
    }
}
