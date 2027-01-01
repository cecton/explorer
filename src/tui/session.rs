use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Session {
    #[serde(default, deserialize_with = "lenient_panes")]
    pub panes: Vec<PaneRecord>,
    #[serde(default)]
    pub highlight_ranges: HashMap<String, Vec<crate::tui::file_highlights::LineRange>>,
    #[serde(default)]
    pub text_highlights: HashMap<String, Vec<crate::tui::file_highlights::TextMark>>,
    #[serde(default)]
    pub symbol_highlights: Vec<SessionSymbolGroup>,
    /// Which Cargo features rust-analyzer analyzes for this project.
    #[serde(default)]
    pub cargo_features: crate::lsp::CargoFeatureSelection,
    /// Selected UI theme name for this project.
    #[serde(default)]
    pub theme: Option<String>,
    /// Forks and threads expanded in the Conversation Tree panel.
    #[serde(default)]
    pub conversation_expanded: Vec<String>,
    /// Filter of the Conversation Tree panel.
    #[serde(default)]
    pub conversation_query: String,
    /// Highlights in the prompts and replies of conversation nodes, by node id.
    #[serde(default)]
    pub discussion_highlights:
        HashMap<String, crate::tui::panes::discussion::state::NodeHighlights>,
    /// Highlights in the texts of todo items, by item id.
    #[serde(default)]
    pub todo_highlights: HashMap<String, crate::tui::panes::todo::state::TodoHighlights>,
    /// MCP servers of this repository, started with Explorer.
    #[serde(default)]
    pub mcp_servers: Vec<crate::agent::mcp::McpServerDecl>,
    /// Aliases of this repository.
    #[serde(default)]
    pub aliases: Vec<crate::config::Alias>,
    /// The user allowed agent turns in this repository. No turn runs without it.
    #[serde(default)]
    pub trusted: bool,
    /// How the session daemon loads this repository's environment.
    #[serde(default)]
    pub environment: crate::environment::EnvironmentOverride,
    /// How much of the host an agent turn may write.
    #[serde(default)]
    pub writes: crate::write_scope::WriteScope,
    /// The branch the worktree was on when Explorer detached it, and the one it goes back
    /// to. Never a commit: a branch is what `git switch` can restore by name.
    #[serde(default)]
    pub detached_from: Option<String>,
    /// The window the view started at (the top of its leftmost column) when the session was
    /// saved. Its kind and payload, not its index: a window that failed to restore would move
    /// every index, and the columns a surface packs change with its size.
    #[serde(default, deserialize_with = "lenient_view_start")]
    pub view_start: Option<PaneEntry>,
    /// Where the project lives, for the session picker to list it. Written from the running
    /// app's root and never loaded into the app state: a file made before it was added has none.
    #[serde(default)]
    pub root: Option<camino::Utf8PathBuf>,
}

/// A session's pane records, read one at a time: a record whose kind this build no longer
/// knows is dropped with a warning instead of failing the whole session, which would take
/// the trust flag, the aliases and every other window with it.
fn lenient_panes<'de, D>(deserializer: D) -> Result<Vec<PaneRecord>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let records = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(records
        .into_iter()
        .filter_map(|value| match serde_json::from_value::<PaneRecord>(value) {
            Ok(record) => Some(record),
            Err(error) => {
                tracing::warn!("skipping a pane record this build cannot read: {error}");
                None
            }
        })
        .collect())
}

/// A saved `view_start`, read best-effort like the pane records: a window kind this build
/// no longer knows leaves the view at the front of the stack rather than the whole session
/// lost over it.
fn lenient_view_start<'de, D>(deserializer: D) -> Result<Option<PaneEntry>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(
        value.and_then(|value| match serde_json::from_value::<PaneEntry>(value) {
            Ok(entry) => Some(entry),
            Err(error) => {
                tracing::warn!("skipping a view start this build cannot read: {error}");
                None
            }
        }),
    )
}

/// Persisted symbol-highlight identity. Byte-offset locations are never saved —
/// they go stale the moment a file changes outside the app — so restore re-queries
/// rust-analyzer via `origin_path`/`origin_line`/`origin_char`/`origin_word`, the
/// same (file, line, col) stable lookup key used for the live rebuild-on-edit path.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SessionSymbolGroup {
    pub origin_path: String,
    pub origin_line: u32,
    pub origin_char: u32,
    pub origin_word: Option<String>,
    pub qualified_name: String,
    pub color: [u8; 3],
}

/// One window of the saved stack: its size and width, and what it shows. Records are saved in stack
/// order, so a restored stack keeps the shape of the saved one.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PaneRecord {
    pub pane_size: crate::tui::pane_manager::PaneSize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wide: bool,
    #[serde(flatten)]
    pub entry: PaneEntry,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind")]
pub enum PaneEntry {
    #[serde(rename = "file_preview")]
    FilePreview {
        path: String,
        scroll: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        view: Option<crate::tui::panes::preview::PreviewView>,
    },

    #[serde(rename = "terminal")]
    Terminal {
        command: Option<String>,
        cwd: camino::Utf8PathBuf,
        is_command_pane: bool,
    },

    #[serde(rename = "git_log")]
    GitLog {
        source: crate::tui::panes::git_log::state::LogSource,
        query: String,
        scroll: usize,
    },

    #[serde(rename = "commit_diff")]
    CommitDiff {
        target: crate::git::diff::DiffTarget,
    },

    #[serde(rename = "discussion")]
    Discussion {
        /// Node shown; `None` for a new conversation not sent yet.
        node: Option<String>,
        #[serde(default)]
        draft: String,
        /// Todo item an unsent investigation links its node to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        investigates: Option<String>,
    },

    #[serde(rename = "todo")]
    Todo { todo: String },
}

#[derive(Clone, Debug)]
pub struct TerminalRestoreInfo {
    pub command: Option<String>,
    pub cwd: camino::Utf8PathBuf,
    pub is_command_pane: bool,
}

impl Session {
    pub fn from_state(state: &crate::tui::state::AppState) -> Self {
        let snapshot = state.files.load();
        let panes: Vec<PaneRecord> = state
            .pane_manager
            .window_stack
            .iter()
            .filter_map(|window| pane_record_from_window(window, &snapshot, state))
            .collect();

        let mut highlight_ranges = HashMap::new();
        let mut text_highlights = HashMap::new();
        for (key, preview) in &state.previews {
            let highlights = &preview.highlights;
            if highlights.is_empty() {
                continue;
            }
            if let Some(path) = crate::loader::path_for_file_key(&snapshot, *key)
                && let Ok(rel) = path.strip_prefix(&state.root)
            {
                if !highlights.lines.is_empty() {
                    highlight_ranges.insert(rel.to_string(), highlights.lines.clone());
                }
                if !highlights.text.is_empty() {
                    text_highlights.insert(rel.to_string(), highlights.text.clone());
                }
            }
        }

        let symbol_highlights: Vec<SessionSymbolGroup> = state
            .symbol_highlights
            .iter()
            .filter_map(|group| {
                let path = crate::loader::path_for_file_key(&snapshot, group.origin_file)?;
                let rel = path.strip_prefix(&state.root).ok()?;
                Some(SessionSymbolGroup {
                    origin_path: rel.to_string(),
                    origin_line: group.origin_line,
                    origin_char: group.origin_char,
                    origin_word: group.origin_word.clone(),
                    qualified_name: group.qualified_name.clone(),
                    color: [group.color.red, group.color.green, group.color.blue],
                })
            })
            .collect();

        let mut conversation_expanded: Vec<String> = state
            .tree_view
            .expanded
            .iter()
            .map(|id| id.as_str().to_string())
            .collect();
        conversation_expanded.sort();

        let discussion_highlights = state
            .discussion_highlights
            .iter()
            .map(|(node, highlights)| (node.as_str().to_string(), highlights.clone()))
            .collect();

        let todo_highlights = state
            .todo_highlights
            .iter()
            .map(|(todo, highlights)| (todo.as_str().to_string(), highlights.clone()))
            .collect();

        let view_start = state
            .pane_manager
            .window_stack
            .get(state.pane_manager.view_start())
            .and_then(|window| pane_entry_from_window(window, &snapshot, state));

        Self {
            panes,
            highlight_ranges,
            text_highlights,
            symbol_highlights,
            cargo_features: state.cargo_features.clone(),
            theme: Some(state.saved_theme.name().to_string()),
            conversation_expanded,
            conversation_query: state.tree_view.list.query.text().to_string(),
            discussion_highlights,
            todo_highlights,
            mcp_servers: state.mcp_servers.clone(),
            aliases: state.project_aliases.clone(),
            trusted: state.trusted,
            environment: state.environment.clone(),
            writes: state.writes.clone(),
            detached_from: state.detached_from.clone(),
            view_start,
            root: Some(state.root.clone()),
        }
    }

    // Only on a fresh AppState: previews and symbol_highlights are not cleared first.
    pub fn apply(self, state: &mut crate::tui::state::AppState) {
        use crate::conversation::NodeId;
        use crate::loader::LoadedFile;
        use crate::tui::pane_manager::Window;
        use crate::tui::pane_manager::WindowState;
        use crate::tui::panes::discussion::state::DiscussionState;
        use crate::tui::panes::git_log::state::GitLogWindowState;
        use crate::tui::symbols::SymbolHighlightGroup;
        use crate::tui::theme::HelixTheme;
        use crate::tui::widgets::input_line::InputLine;
        state.cargo_features = self.cargo_features.clone();

        if let Some(name) = &self.theme
            && let Some(theme) = HelixTheme::from_name(name)
        {
            state.theme = theme.clone();
            state.saved_theme = theme;
        }

        let mut missing_paths: Vec<camino::Utf8PathBuf> = Vec::new();
        let snapshot_before = state.files.load();
        // Marks are kept for a file with no window too, so it is stubbed as well.
        let paths = self
            .panes
            .iter()
            .filter_map(|record| match &record.entry {
                PaneEntry::FilePreview { path, .. } => Some(path),
                _ => None,
            })
            .chain(self.text_highlights.keys());
        for path in paths {
            let abs = state.root.join(path);
            if crate::loader::file_key_for_path(&snapshot_before, &abs).is_none() {
                missing_paths.push(abs);
            }
        }
        if !missing_paths.is_empty() {
            missing_paths.sort();
            missing_paths.dedup();
            let mut files: Vec<Arc<LoadedFile>> = snapshot_before.iter().map(Arc::clone).collect();
            for abs in &missing_paths {
                files.push(LoadedFile::stub(abs.clone()));
            }
            state.files.store(Arc::new(files));
        }

        let snapshot_after = state.files.load();
        let mut new_stack = Vec::new();
        let mut new_states = HashMap::new();
        // The entry each restored window came from, so the saved view can name its window
        // again: a window that failed to restore is not there to be started at.
        let mut saved_entries: HashMap<crate::tui::pane_manager::Window, PaneEntry> =
            HashMap::new();

        for PaneRecord {
            pane_size,
            wide,
            entry,
        } in self.panes
        {
            let mut window_state = WindowState {
                pane_size,
                wide,
                ..Default::default()
            };
            let saved = entry.clone();
            let window = match entry {
                PaneEntry::FilePreview { path, scroll, view } => {
                    let abs = state.root.join(&path);
                    let Some(key) = crate::loader::file_key_for_path(&snapshot_after, &abs) else {
                        continue;
                    };
                    snapshot_after[key.0]
                        .needs_full_load
                        .store(true, Ordering::Relaxed);
                    window_state.scroll.offset = scroll;
                    if view.is_some() {
                        state.preview_mut(key).view = view;
                    }
                    Window::FilePreview(key)
                }

                PaneEntry::Terminal {
                    command,
                    cwd,
                    is_command_pane,
                } => {
                    let id = state.next_id();
                    state.pending_terminals.insert(
                        id,
                        TerminalRestoreInfo {
                            command,
                            cwd,
                            is_command_pane,
                        },
                    );
                    Window::Terminal(id)
                }

                PaneEntry::GitLog {
                    source,
                    query,
                    scroll,
                } => {
                    use crate::tui::panes::git_log::list::Follow;
                    let id = state.next_id();
                    let mut win = GitLogWindowState {
                        source,
                        query: InputLine::with_text(query.as_str()),
                        ..Default::default()
                    };
                    if !query.is_empty() {
                        crate::tui::panes::git_log::list::apply_filter(&mut win, Follow::Commit);
                    }
                    state.git_logs.insert(id, win);
                    window_state.scroll.offset = scroll;
                    Window::GitLog(id)
                }

                PaneEntry::CommitDiff { target } => Window::CommitDiff(target),

                PaneEntry::Discussion {
                    node,
                    draft,
                    investigates,
                } => {
                    let id = state.next_id();
                    state.discussions.insert(
                        id,
                        DiscussionState {
                            loaded: node.is_none(),
                            node: node.as_deref().map(NodeId::new),
                            draft: InputLine::with_text(draft),
                            investigates: investigates.as_deref().map(crate::todo::TodoId::new),
                            ..Default::default()
                        },
                    );
                    Window::Discussion(id)
                }

                PaneEntry::Todo { todo } => {
                    let id = state.next_id();
                    state.todo_windows.insert(
                        id,
                        crate::tui::panes::todo::state::TodoWindowState::new(
                            crate::todo::TodoId::new(&todo),
                        ),
                    );
                    Window::Todo(id)
                }
            };
            new_stack.push(window);
            new_states.insert(window, window_state);
            saved_entries.insert(window, saved);
        }

        state.tree_view.expanded = self
            .conversation_expanded
            .iter()
            .map(|id| NodeId::new(id))
            .collect();
        state.tree_view.list.query.set_text(self.conversation_query);
        state.discussion_highlights = self
            .discussion_highlights
            .into_iter()
            .map(|(node, highlights)| (NodeId::new(&node), highlights))
            .collect();
        state.todo_highlights = self
            .todo_highlights
            .into_iter()
            .map(|(todo, highlights)| (crate::todo::TodoId::new(&todo), highlights))
            .collect();
        state.mcp_servers = self.mcp_servers;
        state.project_aliases = self.aliases;
        state.trusted = self.trusted;
        state.environment = self.environment;
        state.writes = self.writes;
        state.detached_from = self.detached_from;

        let view_start = self.view_start.as_ref().and_then(|saved| {
            new_stack
                .iter()
                .position(|window| saved_entries.get(window) == Some(saved))
        });
        if !new_stack.is_empty() {
            state.pane_manager.window_stack = new_stack;
            state.pane_manager.window_states = new_states;
            // The first layout reveals the focused window, so focus must start at the window
            // the restored view starts at: the front of the stack would scroll it away again.
            if let Some(window) = state
                .pane_manager
                .window_stack
                .get(view_start.unwrap_or(0))
                .copied()
            {
                state.pane_manager.set_focus(window);
            }
        }
        if let Some(start) = view_start {
            state.pane_manager.restore_view_start(start);
        }

        let snapshot = state.files.load();
        for (rel, ranges) in self.highlight_ranges {
            let abs = state.root.join(&rel);
            if let Some(key) = crate::loader::file_key_for_path(&snapshot, &abs) {
                state.set_highlights(key, ranges);
            }
        }
        for (rel, mut marks) in self.text_highlights {
            let abs = state.root.join(&rel);
            if let Some(key) = crate::loader::file_key_for_path(&snapshot, &abs) {
                // The file may have been edited while Explorer was closed.
                crate::tui::file_highlights::reanchor(
                    &mut marks,
                    &snapshot[key.0].data.read().content,
                );
                state.set_text_highlights(key, marks);
            }
        }

        // Locations are never restored (they'd be stale); only origin identity is
        // kept. `needs_rebuild` triggers re-resolution against a running LSP worker,
        // same as the modified-origin-file rebuild path.
        for entry in self.symbol_highlights {
            let abs = state.root.join(&entry.origin_path);
            if let Some(origin_file) = crate::loader::file_key_for_path(&snapshot, &abs) {
                state.symbol_highlights.push(SymbolHighlightGroup {
                    qualified_name: entry.qualified_name,
                    origin_file,
                    origin_line: entry.origin_line,
                    origin_char: entry.origin_char,
                    origin_word: entry.origin_word,
                    origin_byte_start: None,
                    origin_byte_end: None,
                    color: r3bl_tui::RgbValue::from_u8(
                        entry.color[0],
                        entry.color[1],
                        entry.color[2],
                    ),
                    locations: Vec::new(),
                    needs_rebuild: true,
                });
            }
        }
        state.next_palette_index =
            state.symbol_highlights.len() % crate::tui::symbols::SYMBOL_PALETTE.len();
    }
}

fn pane_record_from_window(
    window: &crate::tui::pane_manager::Window,
    files: &[Arc<crate::loader::LoadedFile>],
    state: &crate::tui::state::AppState,
) -> Option<PaneRecord> {
    let window_state = state
        .pane_manager
        .window_states
        .get(window)
        .cloned()
        .unwrap_or_default();
    Some(PaneRecord {
        pane_size: window_state.pane_size,
        wide: window_state.wide,
        entry: pane_entry_from_window(window, files, state)?,
    })
}

/// What `window` shows, as the session saves it: `None` for a window it never saves.
fn pane_entry_from_window(
    window: &crate::tui::pane_manager::Window,
    files: &[Arc<crate::loader::LoadedFile>],
    state: &crate::tui::state::AppState,
) -> Option<PaneEntry> {
    use crate::tui::pane_manager::Window;
    let root = &state.root;
    let window_state = state
        .pane_manager
        .window_states
        .get(window)
        .cloned()
        .unwrap_or_default();
    Some(match window {
        Window::FilePreview(key) => {
            let path = crate::loader::path_for_file_key(files, *key)?;
            let rel = path.strip_prefix(root).ok()?;
            PaneEntry::FilePreview {
                path: rel.to_string(),
                scroll: window_state.scroll.offset,
                view: state.previews.get(key).and_then(|preview| preview.view),
            }
        }
        // A report is read and gone: it is never part of the session.
        Window::Report(_) => {
            return None;
        }
        Window::GitLog(id) => {
            let win = state.git_logs.get(id)?;
            PaneEntry::GitLog {
                source: win.source.clone(),
                query: win.query.text().to_string(),
                scroll: window_state.scroll.offset,
            }
        }
        Window::CommitDiff(target) => PaneEntry::CommitDiff { target: *target },
        Window::Discussion(id) => {
            let discussion = state.discussions.get(id)?;
            PaneEntry::Discussion {
                node: discussion
                    .node
                    .as_ref()
                    .map(|node| node.as_str().to_string()),
                draft: discussion.draft.text().to_string(),
                investigates: discussion
                    .investigates
                    .as_ref()
                    .map(|todo| todo.as_str().to_string()),
            }
        }
        Window::Todo(id) => PaneEntry::Todo {
            todo: state.todo_windows.get(id)?.todo.as_str().to_string(),
        },
        Window::Terminal(id) => 'terminal: {
            // Editor terminals save as FilePreview so restore brings back the preview.
            if let Some(file_key) = state.terminal_to_preview.get(id)
                && let Some(path) = crate::loader::path_for_file_key(files, *file_key)
                && let Ok(rel) = path.strip_prefix(root)
            {
                break 'terminal PaneEntry::FilePreview {
                    path: rel.to_string(),
                    scroll: 0,
                    view: state
                        .previews
                        .get(file_key)
                        .and_then(|preview| preview.view),
                };
            }
            let pane = state.terminal_panes.get(id)?.lock();
            // A command that belongs to one action is gone with the action: never saved.
            if pane.exited || pane.transient {
                return None;
            }
            PaneEntry::Terminal {
                command: pane.command.clone(),
                cwd: pane.cwd.clone(),
                is_command_pane: pane.is_command_pane,
            }
        }
    })
}

/// The MCP servers a session saves, without reading the rest of it: the tools of a
/// repository are what a client outside Explorer asks for, and nothing else in the
/// session concerns it.
#[derive(Debug, Default, serde::Deserialize)]
struct McpOnly {
    #[serde(default)]
    mcp_servers: Vec<crate::agent::mcp::McpServerDecl>,
}

/// The MCP servers of the repository at `repo_root`, empty when it has no session.
pub fn session_mcp_servers(repo_root: &camino::Utf8Path) -> Vec<crate::agent::mcp::McpServerDecl> {
    let Some(path) = session_file_path(repo_root) else {
        return Vec::new();
    };
    match read_session::<McpOnly>(&path) {
        Ok(only) => only.unwrap_or_default().mcp_servers,
        Err(error) => {
            tracing::warn!("{error}");
            Vec::new()
        }
    }
}

/// The session file at `path` as a `T`; `None` when the repository has none yet.
fn read_session<T: serde::de::DeserializeOwned>(
    path: &camino::Utf8Path,
) -> Result<Option<T>, String> {
    let Some(content) = crate::util::fs::read_optional(path)
        .map_err(|error| format!("could not read {path}: {error}"))?
    else {
        return Ok(None);
    };
    serde_json::from_str(&content)
        .map(Some)
        .map_err(|error| format!("could not parse {path}: {error}"))
}

/// What the session daemon of `repo_root` needs to load its environment: the defaults when
/// the repository has no session yet.
pub fn session_environment(
    repo_root: &camino::Utf8Path,
) -> Result<crate::environment::SessionEnvironment, String> {
    let path = session_file_path(repo_root).ok_or("could not determine the session path")?;
    Ok(read_session(&path)?.unwrap_or_default())
}

pub fn load_session(repo_root: &camino::Utf8Path) -> Option<Session> {
    let path = session_file_path(repo_root)?;
    read_session(&path).unwrap_or_else(|error| {
        tracing::warn!("{error}");
        None
    })
}

/// A separate instance shares its session file with the session's own app, so it must never
/// write it.
pub fn save_session(state: &crate::tui::state::AppState) -> std::io::Result<()> {
    save_session_unless(
        crate::cli::is_separate_instance() || state.path_style.is_home(&state.root),
        state,
    )
}

fn save_session_unless(separate: bool, state: &crate::tui::state::AppState) -> std::io::Result<()> {
    if separate {
        return Ok(());
    }
    let path = session_file_path(&state.root)
        .ok_or_else(|| std::io::Error::other("could not determine session path"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let content =
        serde_json::to_string_pretty(&Session::from_state(state)).map_err(std::io::Error::other)?;
    crate::util::fs::write_atomic(&path, &content)
}

pub fn session_dir() -> Option<camino::Utf8PathBuf> {
    Some(crate::util::fs::data_dir()?.join("sessions"))
}

pub fn session_file_path(repo_root: &camino::Utf8Path) -> Option<camino::Utf8PathBuf> {
    let dir = session_dir()?;
    let prefix = crate::util::fs::repo_hash(repo_root)?;
    Some(dir.join(format!("{prefix}.json")))
}

#[derive(serde::Deserialize)]
struct SavedRoot {
    #[serde(default)]
    root: Option<camino::Utf8PathBuf>,
}

/// Roots recorded in the saved sessions. A record is trusted only when the file is named
/// after its root's hash and the directory is still there: a moved repository leaves a stale
/// file behind.
pub fn saved_roots() -> std::collections::BTreeSet<camino::Utf8PathBuf> {
    let mut roots = std::collections::BTreeSet::new();
    let Some(dir) = session_dir() else {
        return roots;
    };
    let Ok(read) = std::fs::read_dir(&dir) else {
        return roots;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let Some(stem) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|_| path.extension().is_some_and(|ext| ext == "json"))
        else {
            continue;
        };
        let Some(root) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|content| serde_json::from_str::<SavedRoot>(&content).ok())
            .and_then(|saved| saved.root)
        else {
            continue;
        };
        if root.is_dir() && crate::util::fs::repo_hash(&root).as_deref() == Some(stem) {
            roots.insert(root);
        }
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::FileKey;
    use crate::tui::pane_manager::Side;
    use crate::tui::pane_manager::{PaneSize, Window, WindowState};
    use crate::tui::panes::terminal::state::TerminalPane;
    use crate::util::test_support::temp_root;
    use camino::Utf8PathBuf;
    use parking_lot::Mutex;
    use r3bl_tui::VPSize;
    use std::sync::Arc;

    fn dummy_terminal_pane(cwd: Utf8PathBuf, command: Option<String>) -> TerminalPane {
        let (mut pane, _) = TerminalPane::for_test(VPSize::default());
        pane.is_command_pane = command.is_some();
        pane.cwd = cwd;
        pane.command = command;
        pane
    }

    #[test]
    fn session_serialization_round_trip() {
        use crate::environment::EnvironmentOverride;
        use crate::lsp::CargoFeatureSelection;
        use crate::write_scope::WriteScope;
        let session = Session {
            panes: vec![
                PaneRecord {
                    pane_size: PaneSize::Half,
                    wide: false,
                    entry: PaneEntry::FilePreview {
                        path: "src/main.rs".to_string(),
                        scroll: 5,
                        view: None,
                    },
                },
                PaneRecord {
                    pane_size: PaneSize::Quarter,
                    wide: false,
                    entry: PaneEntry::Terminal {
                        command: Some("cargo test".to_string()),
                        cwd: Utf8PathBuf::from("/tmp/repo"),
                        is_command_pane: true,
                    },
                },
            ],
            highlight_ranges: {
                let mut m = HashMap::new();
                m.insert(
                    "src/lib.rs".to_string(),
                    vec![(1, 10).into(), (20, 30).into()],
                );
                m
            },
            text_highlights: {
                let mut m = HashMap::new();
                m.insert(
                    "docs/a.md".to_string(),
                    vec![crate::tui::file_highlights::TextMark {
                        at: Some((3, 7)),
                        quote: "beta".to_string(),
                    }],
                );
                m
            },
            symbol_highlights: vec![SessionSymbolGroup {
                origin_path: "src/lib.rs".to_string(),
                origin_line: 3,
                origin_char: 7,
                origin_word: Some("add_numbers".to_string()),
                qualified_name: "crate::lib::add_numbers".to_string(),
                color: [255, 100, 100],
            }],
            cargo_features: CargoFeatureSelection::Explicit {
                no_default_features: true,
                features: vec!["foo".to_string()],
            },
            theme: None,
            conversation_expanded: Vec::new(),
            conversation_query: String::new(),
            discussion_highlights: HashMap::new(),
            todo_highlights: HashMap::new(),
            mcp_servers: Vec::new(),
            aliases: Vec::new(),
            trusted: false,
            environment: EnvironmentOverride::Command("direnv exec .".to_string()),
            writes: WriteScope::Repository(vec!["/work".into()]),
            detached_from: Some("main".to_string()),
            view_start: None,
            root: Some(Utf8PathBuf::from("/tmp/repo")),
        };

        let value = serde_json::to_value(&session).unwrap();
        let restored: Session = serde_json::from_value(value.clone()).unwrap();
        let value2 = serde_json::to_value(&restored).unwrap();
        assert_eq!(value, value2);
    }

    #[test]
    fn a_previewed_theme_is_not_saved_until_it_is_confirmed() {
        use crate::tui::state::AppState;
        use crate::tui::theme::HelixTheme;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root);
        let confirmed = state.saved_theme.name().to_string();
        let other = HelixTheme::theme_names()
            .find(|name| *name != confirmed)
            .expect("a second bundled theme");
        state.theme = HelixTheme::from_name(other).expect("bundled theme");
        assert_eq!(
            Session::from_state(&state).theme.as_deref(),
            Some(confirmed.as_str())
        );
    }

    #[test]
    fn a_session_saved_before_the_root_was_recorded_still_loads() {
        use crate::tui::state::AppState;
        let old: Session = serde_json::from_value(serde_json::json!({ "trusted": true })).unwrap();
        assert!(old.root.is_none());
        assert!(old.trusted);
        let (_dir, root) = temp_root();
        let state = AppState::for_test(root.clone());
        assert_eq!(Session::from_state(&state).root, Some(root));
    }

    #[test]
    fn session_deserializes_without_symbol_highlights_field() {
        // Older session files (or any writer that omits the field) must still load,
        // defaulting to no persisted symbol highlights.
        let json = serde_json::json!({
            "panes": [],
            "highlight_ranges": {},
        });
        let session: Session = serde_json::from_value(json).unwrap();
        assert!(session.symbol_highlights.is_empty());
    }

    #[test]
    fn session_from_state_preserves_window_stack_order() {
        use crate::loader::LoadedFile;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();

        let file_path = root.join("src/main.rs");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, "fn main() {}\n").unwrap();

        let loaded = LoadedFile::load(file_path).unwrap();
        let mut state = AppState::for_test_with_files(vec![loaded], root.clone());

        state.pane_manager.window_stack =
            vec![Window::FilePreview(FileKey(0)), Window::Terminal(1)];
        state.pane_manager.window_states.insert(
            Window::FilePreview(FileKey(0)),
            WindowState {
                scroll: crate::tui::widgets::scrollbar::Scroll {
                    offset: 3,
                    ..Default::default()
                },
                pane_size: PaneSize::Half,
                ..Default::default()
            },
        );
        state.pane_manager.window_states.insert(
            Window::Terminal(1),
            WindowState {
                pane_size: PaneSize::Quarter,
                ..Default::default()
            },
        );
        state.terminal_panes.insert(
            1,
            Arc::new(Mutex::new(dummy_terminal_pane(
                root.clone(),
                Some("cargo test".to_string()),
            ))),
        );

        let session = Session::from_state(&state);
        let kinds: Vec<_> = session
            .panes
            .iter()
            .map(|record| match record.entry {
                PaneEntry::FilePreview { .. } => "file_preview",
                PaneEntry::Terminal { .. } => "terminal",
                PaneEntry::GitLog { .. } => "git_log",
                PaneEntry::CommitDiff { .. } => "commit_diff",
                PaneEntry::Discussion { .. } => "discussion",
                PaneEntry::Todo { .. } => "todo",
            })
            .collect();
        assert_eq!(kinds, vec!["file_preview", "terminal"]);

        assert!(matches!(
            session.panes[0],
            PaneRecord {
                pane_size: PaneSize::Half,
                wide: false,
                entry: PaneEntry::FilePreview {
                    path: _,
                    scroll: 3,
                    view: None
                }
            }
        ));
        assert!(matches!(
            session.panes[1].entry,
            PaneEntry::Terminal {
                command: Some(_),
                ..
            }
        ));
    }

    /// The view comes back where it was, named by the window it started at rather than by an
    /// index: the surface may pack five windows into other columns than when it was saved.
    #[test]
    fn the_view_returns_to_the_window_it_started_at() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root);
        let session = Session {
            panes: ["a.rs", "b.rs", "c.rs"]
                .iter()
                .map(|path| PaneRecord {
                    pane_size: PaneSize::Full,
                    wide: false,
                    entry: PaneEntry::FilePreview {
                        path: (*path).to_string(),
                        scroll: 0,
                        view: None,
                    },
                })
                .collect(),
            view_start: Some(PaneEntry::FilePreview {
                path: "b.rs".to_string(),
                scroll: 0,
                view: None,
            }),
            ..Default::default()
        };

        session.apply(&mut state);

        assert_eq!(state.pane_manager.window_stack.len(), 3);
        assert_eq!(
            state.pane_manager.window_stack[state.pane_manager.view_start()],
            state.pane_manager.window_stack[1],
            "the view starts at the second window, where it was saved"
        );
    }

    /// The first layout after a restore reveals the focused window: focused at the front of
    /// the stack, it would scroll a restored view back onto the front, and the saved view
    /// would never survive the first frame. Focus lands on the window the view starts at.
    #[test]
    fn the_restored_view_survives_the_first_layout() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root);
        let session = Session {
            panes: ["a.rs", "b.rs", "c.rs"]
                .iter()
                .map(|path| PaneRecord {
                    pane_size: PaneSize::Full,
                    wide: false,
                    entry: PaneEntry::FilePreview {
                        path: (*path).to_string(),
                        scroll: 0,
                        view: None,
                    },
                })
                .collect(),
            view_start: Some(PaneEntry::FilePreview {
                path: "b.rs".to_string(),
                scroll: 0,
                view: None,
            }),
            ..Default::default()
        };

        session.apply(&mut state);
        state
            .pane_manager
            .relayout(r3bl_tui::vp_width(200) + r3bl_tui::vp_height(24));

        assert_eq!(
            state.pane_manager.view_start(),
            1,
            "the layout did not scroll the restored view back to the front"
        );
    }

    #[test]
    fn a_saved_view_start_round_trips_through_the_session() {
        use crate::loader::LoadedFile;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut files = Vec::new();
        for name in ["a.rs", "b.rs", "c.rs"] {
            let path = root.join(name);
            std::fs::write(&path, "x\n").unwrap();
            files.push(LoadedFile::load(path).unwrap());
        }
        let mut state = AppState::for_test_with_files(files, root);
        for key in 0..3 {
            state
                .pane_manager
                .push_window(Window::FilePreview(FileKey(key)), Side::After);
        }
        state.pane_manager.restore_view_start(2);

        let session = Session::from_state(&state);

        assert_eq!(
            session.view_start,
            Some(PaneEntry::FilePreview {
                path: "a.rs".to_string(),
                scroll: 0,
                view: None
            }),
            "the third push is the front of the view"
        );
    }

    /// A window that could not be restored is not in the stack to start the view at: the
    /// window that followed it does, instead of the view landing past the end.
    #[test]
    fn the_view_falls_back_when_its_saved_window_did_not_restore() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.join("nowhere"));
        let session = Session {
            panes: vec![
                PaneRecord {
                    pane_size: PaneSize::Full,
                    wide: false,
                    entry: PaneEntry::FilePreview {
                        path: "gone.rs".to_string(),
                        scroll: 0,
                        view: None,
                    },
                },
                PaneRecord {
                    pane_size: PaneSize::Full,
                    wide: false,
                    entry: PaneEntry::Discussion {
                        node: None,
                        draft: String::new(),
                        investigates: None,
                    },
                },
            ],
            view_start: Some(PaneEntry::FilePreview {
                path: "gone.rs".to_string(),
                scroll: 0,
                view: None,
            }),
            ..Default::default()
        };

        session.apply(&mut state);

        assert!(
            state.pane_manager.view_start() < state.pane_manager.window_stack.len(),
            "the view starts inside the restored stack"
        );
    }

    #[test]
    fn session_apply_creates_stubs_and_restores_highlights() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());

        let session = Session {
            panes: vec![PaneRecord {
                pane_size: PaneSize::Full,
                wide: false,
                entry: PaneEntry::FilePreview {
                    path: "missing.rs".to_string(),
                    scroll: 0,
                    view: None,
                },
            }],
            highlight_ranges: {
                let mut m = HashMap::new();
                m.insert("missing.rs".to_string(), vec![(1, 5).into()]);
                m
            },
            symbol_highlights: Vec::new(),
            ..Default::default()
        };

        session.apply(&mut state);

        assert_eq!(state.pane_manager.window_stack.len(), 1);
        assert!(matches!(
            state.pane_manager.window_stack[0],
            Window::FilePreview(FileKey(0))
        ));

        let snapshot = state.files.load();
        assert_eq!(snapshot.len(), 1);
        assert!(
            snapshot[0]
                .removed
                .load(std::sync::atomic::Ordering::Relaxed)
        );
        assert_eq!(snapshot[0].path, root.join("missing.rs"));

        assert_eq!(state.previews.len(), 1);
        assert_eq!(state.highlights(FileKey(0)).lines, [(1, 5).into()]);
    }

    /// The file can be edited while Explorer is closed: a text mark is found again by its text.
    #[test]
    fn restored_text_marks_follow_their_text_in_the_file_as_it_is_now() {
        use crate::tui::file_highlights::TextMark;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        std::fs::write(
            root.join("a.md").as_std_path(),
            "intro\n\nalpha beta gamma\n",
        )
        .expect("write");
        let file = crate::loader::LoadedFile::load(root.join("a.md")).expect("loaded");
        let mut state = AppState::for_test_with_files(vec![file], root);
        let session = Session {
            text_highlights: HashMap::from([(
                "a.md".to_string(),
                vec![
                    TextMark {
                        at: Some((3, 7)),
                        quote: "beta".to_string(),
                    },
                    TextMark {
                        at: Some((0, 4)),
                        quote: "gone".to_string(),
                    },
                ],
            )]),
            ..Default::default()
        };

        session.apply(&mut state);

        assert_eq!(
            state.highlights(FileKey(0)).text,
            [
                TextMark {
                    at: Some((13, 17)),
                    quote: "beta".to_string()
                },
                TextMark {
                    at: None,
                    quote: "gone".to_string()
                }
            ]
        );
        let saved = Session::from_state(&state);
        assert_eq!(saved.text_highlights["a.md"].len(), 2);
    }

    /// A file missing at startup is stubbed empty: its marks wait, unplaced, for it to return.
    #[test]
    fn text_marks_of_a_file_missing_at_startup_survive_and_are_saved() {
        use crate::tui::file_highlights::TextMark;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        let session = Session {
            panes: vec![PaneRecord {
                pane_size: PaneSize::Full,
                wide: false,
                entry: PaneEntry::FilePreview {
                    path: "a.md".to_string(),
                    scroll: 0,
                    view: None,
                },
            }],
            text_highlights: HashMap::from([(
                "a.md".to_string(),
                vec![TextMark {
                    at: Some((0, 4)),
                    quote: "beta".to_string(),
                }],
            )]),
            ..Default::default()
        };

        session.apply(&mut state);

        let unplaced = [TextMark {
            at: None,
            quote: "beta".to_string(),
        }];
        assert_eq!(state.highlights(FileKey(0)).text, unplaced);
        assert_eq!(
            Session::from_state(&state).text_highlights["a.md"],
            unplaced
        );
    }

    #[test]
    fn text_marks_of_a_missing_file_without_a_window_survive_too() {
        use crate::tui::file_highlights::TextMark;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        let session = Session {
            text_highlights: HashMap::from([(
                "a.md".to_string(),
                vec![TextMark {
                    at: Some((0, 4)),
                    quote: "beta".to_string(),
                }],
            )]),
            ..Default::default()
        };

        session.apply(&mut state);

        let unplaced = [TextMark {
            at: None,
            quote: "beta".to_string(),
        }];
        assert_eq!(state.highlights(FileKey(0)).text, unplaced);
        assert_eq!(
            Session::from_state(&state).text_highlights["a.md"],
            unplaced
        );
    }

    #[test]
    fn session_apply_batches_stubs_so_multiple_missing_files_get_distinct_keys() {
        use crate::loader::LoadedFile;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();

        // Create one real file so we have a non-empty files list.
        let existing_path = root.join("b.rs");
        std::fs::create_dir_all(existing_path.parent().unwrap()).unwrap();
        std::fs::write(&existing_path, "// b.rs content\n").unwrap();
        let loaded = LoadedFile::load(existing_path).unwrap();
        let mut state = AppState::for_test_with_files(vec![loaded], root.clone());

        // Session has two missing-file previews whose paths sort differently
        // from the order they appear in the session.
        let session = Session {
            panes: vec![
                PaneRecord {
                    pane_size: PaneSize::Half,
                    wide: false,
                    entry: PaneEntry::FilePreview {
                        path: "missing_x.rs".to_string(),
                        scroll: 0,
                        view: None,
                    },
                },
                PaneRecord {
                    pane_size: PaneSize::Half,
                    wide: false,
                    entry: PaneEntry::FilePreview {
                        path: "missing_a.rs".to_string(),
                        scroll: 10,
                        view: None,
                    },
                },
            ],
            ..Default::default()
        };

        session.apply(&mut state);

        assert_eq!(state.pane_manager.window_stack.len(), 2);
        // After sorting: b.rs(0), missing_a.rs(1), missing_x.rs(2).
        // Windows appear in session order (missing_x first, missing_a second).
        assert_eq!(
            state.pane_manager.window_stack[0],
            Window::FilePreview(FileKey(2)),
            "missing_x.rs should be at FileKey(2) after sorting"
        );
        assert_eq!(
            state.pane_manager.window_stack[1],
            Window::FilePreview(FileKey(1)),
            "missing_a.rs should be at FileKey(1) after sorting"
        );

        // The two FileKeys must be distinct.
        assert_ne!(
            state.pane_manager.window_stack[0],
            state.pane_manager.window_stack[1],
        );
    }

    #[test]
    fn session_apply_stores_terminal_restore_infos() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());

        let session = Session {
            panes: vec![PaneRecord {
                pane_size: PaneSize::Quarter,
                wide: false,
                entry: PaneEntry::Terminal {
                    command: Some("cargo test".to_string()),
                    cwd: root.clone(),
                    is_command_pane: true,
                },
            }],
            ..Default::default()
        };

        session.apply(&mut state);

        assert_eq!(state.pending_terminals.len(), 1);
        let pending = state.pending_terminals.get(&0).unwrap();
        assert_eq!(pending.command, Some("cargo test".to_string()));
        assert_eq!(pending.cwd, root);
        assert!(pending.is_command_pane);
    }

    #[test]
    fn session_apply_restores_symbol_groups() {
        use crate::loader::LoadedFile;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();

        let file_path = root.join("src/util.rs");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(
            &file_path,
            "fn add_numbers(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
        )
        .unwrap();
        let loaded = LoadedFile::load(file_path).unwrap();
        let mut state = AppState::for_test_with_files(vec![loaded], root.clone());

        let session = Session {
            symbol_highlights: vec![
                SessionSymbolGroup {
                    origin_path: "src/util.rs".to_string(),
                    origin_line: 0,
                    origin_char: 3,
                    origin_word: Some("add_numbers".to_string()),
                    qualified_name: "symtest::util::add_numbers".to_string(),
                    color: [255, 100, 100],
                },
                // Origin file doesn't exist in this repo: must be skipped, not
                // stubbed like a file-preview pane (the group has nothing to
                // rebuild without a real file to re-query).
                SessionSymbolGroup {
                    origin_path: "src/missing.rs".to_string(),
                    origin_line: 0,
                    origin_char: 0,
                    origin_word: None,
                    qualified_name: "symtest::missing::gone".to_string(),
                    color: [100, 200, 255],
                },
            ],
            ..Default::default()
        };

        session.apply(&mut state);

        assert_eq!(state.symbol_highlights.len(), 1);
        let group = &state.symbol_highlights[0];
        assert_eq!(group.qualified_name, "symtest::util::add_numbers");
        assert_eq!(group.origin_line, 0);
        assert_eq!(group.origin_char, 3);
        assert_eq!(group.origin_word.as_deref(), Some("add_numbers"));
        assert_eq!(group.color, r3bl_tui::RgbValue::from_u8(255, 100, 100));
        assert!(group.needs_rebuild);
        assert!(group.locations.is_empty());
        assert!(group.origin_byte_start.is_none());
        assert!(group.origin_byte_end.is_none());

        assert_eq!(state.next_palette_index, 1);
    }

    #[test]
    fn conversation_tree_round_trips_with_its_expanded_set() {
        use crate::conversation::NodeId;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        state
            .tree_view
            .expanded
            .insert(NodeId::new("2026-10-05T14-32-07Z"));

        let session = Session::from_state(&state);
        assert_eq!(session.conversation_expanded, ["2026-10-05T14-32-07Z"]);
        let json = serde_json::to_string(&session).expect("serialize session");
        let restored: Session = serde_json::from_str(&json).expect("deserialize session");

        let mut fresh = AppState::for_test(root);
        restored.apply(&mut fresh);
        assert!(
            fresh
                .tree_view
                .expanded
                .contains(&NodeId::new("2026-10-05T14-32-07Z"))
        );
    }

    #[test]
    fn conversation_tree_filter_round_trips_through_session() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        state.tree_view.list.query.set_text("queue esc");

        let session = Session::from_state(&state);
        let json = serde_json::to_string(&session).expect("serialize session");
        let restored: Session = serde_json::from_str(&json).expect("deserialize session");

        let mut fresh = AppState::for_test(root);
        restored.apply(&mut fresh);
        assert_eq!(fresh.tree_view.list.query.text(), "queue esc");
    }

    #[test]
    fn aliases_round_trip_through_session() {
        use crate::config::Alias;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        let alias = Alias {
            name: "ci".to_string(),
            command: "cargo test".to_string(),
        };
        state.project_aliases.push(alias.clone());

        let json = serde_json::to_string(&Session::from_state(&state)).expect("serialize");
        let restored: Session = serde_json::from_str(&json).expect("deserialize session");

        let mut fresh = AppState::for_test(root);
        restored.apply(&mut fresh);
        assert_eq!(fresh.project_aliases, [alias]);
    }

    #[test]
    fn trust_round_trips_through_session() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        assert!(
            !state.trusted,
            "a repository is untrusted until the user says so"
        );
        state.trusted = true;

        let json = serde_json::to_string(&Session::from_state(&state)).expect("serialize");
        let restored: Session = serde_json::from_str(&json).expect("deserialize session");

        let mut fresh = AppState::for_test(root.clone());
        restored.apply(&mut fresh);
        assert!(fresh.trusted);

        // An older session file that predates the flag loads as untrusted.
        let path = session_file_path(&root).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}").unwrap();
        let mut old = AppState::for_test(root);
        load_session(&old.root)
            .expect("an older file must load")
            .apply(&mut old);
        assert!(!old.trusted);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_write_scope_round_trips_and_an_older_file_has_none() {
        use crate::tui::state::AppState;
        use crate::write_scope::WriteScope;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        assert_eq!(state.writes, WriteScope::Anywhere);
        for writes in [
            WriteScope::Repository(Vec::new()),
            WriteScope::Projects(vec!["/work".into()]),
        ] {
            state.writes = writes.clone();
            let json = serde_json::to_string(&Session::from_state(&state)).expect("serialize");
            let restored: Session = serde_json::from_str(&json).expect("deserialize session");
            let mut fresh = AppState::for_test(root.clone());
            restored.apply(&mut fresh);
            assert_eq!(fresh.writes, writes);
        }
        let old: Session = serde_json::from_str("{}").expect("an older file must load");
        old.apply(&mut state);
        assert_eq!(state.writes, WriteScope::Anywhere);
    }

    #[test]
    fn the_environment_override_round_trips_and_the_daemon_reads_it() {
        use crate::environment::EnvironmentOverride;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        assert_eq!(state.environment, EnvironmentOverride::Auto);
        state.environment = EnvironmentOverride::Command("direnv-env".to_string());
        state.trusted = true;

        let json = serde_json::to_string(&Session::from_state(&state)).expect("serialize");
        let restored: Session = serde_json::from_str(&json).expect("deserialize session");
        let mut fresh = AppState::for_test(root.clone());
        restored.apply(&mut fresh);
        assert_eq!(fresh.environment, state.environment);

        let path = session_file_path(&root).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &json).unwrap();
        let read = session_environment(&root).expect("readable session");
        assert_eq!(read.environment, state.environment);
        assert!(read.trusted);
        std::fs::remove_file(&path).unwrap();
        let missing = session_environment(&root).expect("no session is the defaults");
        assert_eq!(missing.environment, EnvironmentOverride::Auto);
        assert!(!missing.trusted);
    }

    #[test]
    fn mcp_servers_round_trip_through_session() {
        use crate::agent::mcp::McpServerDecl;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        let egui = McpServerDecl {
            name: "egui".to_string(),
            program: "egui-mcp".to_string(),
        };
        state.mcp_servers.push(egui.clone());

        let json = serde_json::to_string(&Session::from_state(&state)).expect("serialize");
        let restored: Session = serde_json::from_str(&json).expect("deserialize session");

        let mut fresh = AppState::for_test(root);
        restored.apply(&mut fresh);
        assert_eq!(fresh.mcp_servers, [egui]);
    }

    #[test]
    fn discussion_highlights_round_trip_through_session() {
        use crate::conversation::NodeId;
        use crate::tui::panes::discussion::state::NodeHighlights;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        let node = NodeId::new("2026-10-05T14-32-07Z");
        let highlights = NodeHighlights {
            prompt: vec![(0, 4)],
            reply: vec![(3, 9), (20, 31)],
        };
        state
            .discussion_highlights
            .insert(node.clone(), highlights.clone());

        let session = Session::from_state(&state);
        let json = serde_json::to_string(&session).expect("serialize session");
        let restored: Session = serde_json::from_str(&json).expect("deserialize session");

        let mut fresh = AppState::for_test(root);
        restored.apply(&mut fresh);
        assert_eq!(fresh.discussion_highlights.len(), 1);
        assert_eq!(fresh.discussion_highlights.get(&node), Some(&highlights));
    }

    #[test]
    fn an_unsent_investigation_keeps_its_todo_link_through_the_session() {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut store = crate::todo::TodoStore::load(&root.join("todos"));
        let todo = store
            .create(
                crate::util::time::now_secs(),
                &NewItem {
                    parent: None,
                    title: "Investigated item",
                    summary: "",
                    body: "",
                    priority: Priority::P2,
                    priority_reason: None,
                },
                &Origin::user(),
            )
            .expect("create an item");
        let json = format!(
            r#"{{ "panes": [
            {{ "pane_size": "full", "kind": "discussion", "node": null,
              "draft": "Investigate", "investigates": "{}" }}
        ], "view_start": null }}"#,
            todo.as_str()
        );
        let session: Session = serde_json::from_str(&json).expect("deserialize session");
        let mut state = AppState::for_test(root.clone());
        *state.todos.write() = store;
        session.apply(&mut state);
        let discussion = state.discussions.values().next().expect("a discussion");
        assert_eq!(discussion.investigates, Some(todo.clone()));

        let saved = serde_json::to_string(&Session::from_state(&state)).expect("serialize");
        assert!(saved.contains(todo.as_str()), "{saved}");
    }

    /// A pane record whose kind this build no longer knows — the record a window kind
    /// leaves behind when it is removed from the session — is dropped, not fatal: the
    /// trust flag and the windows that can still be read come back with it.
    #[test]
    fn a_pane_record_this_build_cannot_read_is_skipped_not_fatal() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let json = r#"{ "panes": [
            { "pane_size": "half", "kind": "commit_diff", "hash": "0000" },
            { "pane_size": "full", "kind": "conversation_tree" }
        ], "view_start": { "kind": "commit_diff", "hash": "0000" }, "trusted": true }"#;
        let session: Session =
            serde_json::from_str(json).expect("a session holding an unknown pane");

        let mut state = AppState::for_test(root);
        session.apply(&mut state);

        assert!(state.trusted, "the trust flag survives the skipped record");
        assert!(state.pane_manager.window_stack.is_empty());
        assert_eq!(
            state.pane_manager.view_start(),
            0,
            "an unreadable view start falls back to the front of the stack"
        );
    }

    #[test]
    fn a_wide_window_round_trips_and_a_record_without_the_field_is_not_wide() {
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let window = Window::CommitDiff(crate::git::diff::DiffTarget::commit([7; 20]));
        let restored = |json: &str| {
            let session: Session = serde_json::from_str(json).expect("deserialize session");
            let mut state = AppState::for_test(root.clone());
            session.apply(&mut state);
            let state = &state.pane_manager.window_states[&window];
            (state.wide, state.pane_size)
        };
        for wide in [true, false] {
            let mut state = AppState::for_test(root.clone());
            state.pane_manager.window_stack = vec![window];
            let window_state = WindowState {
                pane_size: PaneSize::Half,
                wide,
                ..Default::default()
            };
            state
                .pane_manager
                .window_states
                .insert(window, window_state);
            let json = serde_json::to_string(&Session::from_state(&state)).expect("serialize");
            assert_eq!(json.contains("\"wide\""), wide, "{json}");
            assert_eq!(restored(&json), (wide, PaneSize::Half));
        }
    }

    #[test]
    fn git_log_round_trips_with_branch_and_query() {
        use crate::tui::panes::git_log::state::GitLogWindowState;
        use crate::tui::panes::git_log::state::LogSource;
        use crate::tui::state::AppState;
        use crate::tui::widgets::input_line::InputLine;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        state.pane_manager.window_stack = vec![Window::GitLog(7)];
        state.pane_manager.window_states.insert(
            Window::GitLog(7),
            WindowState {
                scroll: crate::tui::widgets::scrollbar::Scroll {
                    offset: 4,
                    ..Default::default()
                },
                pane_size: PaneSize::Third,
                ..Default::default()
            },
        );
        let win = GitLogWindowState {
            source: LogSource::Branch("origin/main".to_string()),
            query: InputLine::with_text("fix:"),
            ..Default::default()
        };
        state.git_logs.insert(7, win);

        let session = Session::from_state(&state);
        let PaneEntry::GitLog {
            source,
            query,
            scroll,
        } = &session.panes[0].entry
        else {
            panic!("expected git_log entry");
        };
        assert_eq!(source, &LogSource::Branch("origin/main".to_string()));
        assert_eq!(query, "fix:");
        assert_eq!(scroll, &4);

        let mut restored = AppState::for_test(root.clone());
        session.apply(&mut restored);
        // The window takes a fresh id: the saved one means nothing to the new run.
        assert_eq!(restored.pane_manager.window_stack, vec![Window::GitLog(0)]);
        let restored_win = restored.git_logs.get(&0).expect("window state");
        assert_eq!(
            restored_win.source,
            LogSource::Branch("origin/main".to_string())
        );
        assert_eq!(restored_win.query.text(), "fix:");
    }

    /// A diff window is part of the session like any other window: it reopens on the diff it
    /// showed, so a diff being read comes back with the log it was opened from.
    #[test]
    fn diff_windows_round_trip_through_the_session_file() {
        use crate::git::diff::DiffTarget;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();
        let mut state = AppState::for_test(root.clone());
        let range = DiffTarget::Range {
            first: [0x41u8; 20],
            last: [0x42u8; 20],
            reversed: false,
        };
        let stack = [
            DiffTarget::commit([0x42u8; 20]),
            range,
            range.reversed(),
            DiffTarget::Compare {
                from: [0x41u8; 20],
                to: [0x42u8; 20],
            },
        ]
        .map(Window::CommitDiff)
        .to_vec();
        state.pane_manager.window_stack = stack.clone();
        let json = serde_json::to_string(&Session::from_state(&state)).expect("serialize");
        assert!(json.contains(&hex::encode([0x41u8; 20])), "{json}");

        let session: Session = serde_json::from_str(&json).expect("deserialize");
        let mut restored = AppState::for_test(root);
        session.apply(&mut restored);
        assert_eq!(restored.pane_manager.window_stack, stack);
    }

    #[test]
    fn session_file_path_is_deterministic_and_under_sessions_dir() {
        let (_dir, root) = temp_root();

        let path1 = session_file_path(&root).unwrap();
        let path2 = session_file_path(&root).unwrap();
        assert_eq!(path1, path2);
        assert!(path1.starts_with(session_dir().unwrap()));

        let name = path1.file_name().unwrap();
        assert!(name.ends_with(".json"));
        assert_eq!(name, path2.file_name().unwrap());
    }

    #[test]
    fn separate_instance_saves_no_session() {
        let (_dir, root) = temp_root();
        let state = crate::tui::state::AppState::for_test_with_files(vec![], root.clone());

        save_session_unless(true, &state).unwrap();

        assert!(!session_file_path(&root).unwrap().exists());
    }

    #[test]
    fn save_session_writes_a_file() {
        use crate::loader::LoadedFile;
        use crate::tui::state::AppState;
        let (_dir, root) = temp_root();

        let file_path = root.join("src/main.rs");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, "fn main() {}\n").unwrap();

        let loaded = LoadedFile::load(file_path).unwrap();
        let mut state = AppState::for_test_with_files(vec![loaded], root.clone());
        state
            .pane_manager
            .push_window(Window::FilePreview(FileKey(0)), Side::After);

        save_session(&state).unwrap();

        let path = session_file_path(&root).unwrap();
        assert!(path.exists(), "session file should exist at {path}");
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(!content.is_empty());

        let parsed: Session = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed.panes.len(), 1);
        assert!(matches!(
            &parsed.panes[0],
            PaneRecord { entry: PaneEntry::FilePreview { path, .. }, .. } if path == "src/main.rs",
        ));

        // Clean up.
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_session_mcp_servers_are_read_without_the_rest_of_the_file() {
        let (_dir, root) = temp_root();
        let decl = crate::agent::mcp::McpServerDecl {
            name: "demo".to_string(),
            program: "/bin/demo".to_string(),
        };
        let only = serde_json::json!({"mcp_servers": [decl]});
        let path = session_file_path(&root).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, only.to_string()).unwrap();
        assert_eq!(session_mcp_servers(&root), [decl.clone()].as_slice());

        // A file this module cannot parse yields none rather than failing the caller.
        std::fs::write(&path, "{ not json").unwrap();
        assert!(session_mcp_servers(&root).is_empty());

        // A repository with no session has none either.
        std::fs::remove_file(&path).unwrap();
        assert!(session_mcp_servers(&root).is_empty());
    }
}
