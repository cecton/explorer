use std::sync::Arc;

/// The files a watcher batch touched, by kind, as by the keys the file list holds them
/// under: what the symbol groups check themselves against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilesChanged {
    pub modified: Vec<crate::loader::FileKey>,
    pub created: Vec<crate::loader::FileKey>,
    pub removed: Vec<crate::loader::FileKey>,
}

/// The answer to a symbol request: where a name is defined and everywhere it is used.
#[derive(Clone, Debug)]
pub struct SymbolHighlight {
    pub qualified_name: String,
    pub group_id: Option<usize>,
    pub origin: crate::loader::FileKey,
    pub origin_line: u32,
    pub origin_char: u32,
    pub origin_word: Option<String>,
    pub origin_locations: Vec<SymbolRefLocation>,
    pub reference_locations: Vec<SymbolRefLocation>,
}

/// One place a symbol appears, as byte offsets into a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolRefLocation {
    pub file_key: crate::loader::FileKey,
    pub start_byte: usize,
    pub end_byte: usize,
}

/// The channel every thread sends the main loop's signals through.
pub type MainTx = tokio::sync::mpsc::Sender<r3bl_tui::TerminalWindowMainThreadSignal<AppSignal>>;

/// Awaits the send in a task of its own, so the caller never blocks on a full channel.
pub fn send(tx: &MainTx, signal: AppSignal) {
    let tx = tx.clone();
    tokio::spawn(async move {
        let _ = tx
            .send(r3bl_tui::TerminalWindowMainThreadSignal::ApplyAppSignal(
                signal,
            ))
            .await;
    });
}

/// Drops the signal rather than wait for room: for periodic and best-effort ones.
pub fn try_send(tx: &MainTx, signal: AppSignal) {
    let _ = tx.try_send(r3bl_tui::TerminalWindowMainThreadSignal::ApplyAppSignal(
        signal,
    ));
}

#[derive(Default, Clone, Debug)]
#[non_exhaustive]
pub enum AppSignal {
    /// What a watcher batch read, for the main thread to publish: the reads happened on the
    /// watcher's own thread, and the swap-in invalidates what they made stale.
    FilesChanged(Arc<crate::loader::watch::Changes>),
    /// Open a terminal pane. `cmd = None` means an interactive shell; `cmd = Some(s)` runs
    /// `/bin/sh -c s`. `cwd` is the working directory for the child process.
    OpenTerminal {
        cmd: Option<String>,
        cwd: camino::Utf8PathBuf,
    },
    /// Run one command in a terminal of its own that belongs to one action and nothing
    /// else: it is never saved with the session, and it closes when the command exits.
    RunTransientCommand {
        cmd: String,
        cwd: camino::Utf8PathBuf,
    },
    /// Open an embedded editor terminal that replaces the FilePreview in-place.
    OpenEditor {
        cmd: String,
        cwd: camino::Utf8PathBuf,
        file_key: crate::loader::FileKey,
    },
    SymbolHighlight(SymbolHighlight),
    /// A terminal pane produced output and should be re-painted. A flooding pane drives
    /// this many times a second, so it does nothing but render.
    TerminalOutput,
    /// Change which Cargo features rust-analyzer analyzes. rust-analyzer doesn't
    /// hot-reload `cargo.*` settings, so applying this sends `LspInput::Restart` and the
    /// worker replaces its own process, keeping the old one on a failed handshake.
    SetCargoFeatures(crate::lsp::CargoFeatureSelection),
    /// Result of an async `git::log::load_log` run for git log window `id`.
    GitLogLoaded {
        id: usize,
        result: Result<Arc<crate::git::log::LogHistory>, String>,
    },
    /// Result of the whole-history walk a `/` filter needed for git log window `id`,
    /// carrying the walk number it was started under.
    GitLogIndexLoaded {
        id: usize,
        walk: u64,
        result: Result<Arc<crate::git::log::LogHistory>, String>,
    },
    /// The sessions the session picker lists, listed off the main thread.
    SessionsLoaded(Arc<Vec<crate::session_daemon::SessionEntry>>),
    /// Result of an async `git::log::load_refs` run (branch picker list).
    GitRefsLoaded(Result<Arc<Vec<crate::git::log::GitRef>>, String>),
    /// Result of an async `git::diff::load_diff` run for `id`.
    CommitDiffLoaded {
        id: crate::git::diff::DiffTarget,
        result: Result<Arc<crate::git::diff::CommitDiff>, String>,
    },
    /// Result of an async `git::log::load_commit_header` run for `id`.
    CommitHeaderLoaded {
        id: [u8; 20],
        result: Result<Arc<crate::git::log::CommitHeader>, String>,
    },
    /// Result of an async `git::repo_status` check.
    RepoStatusLoaded(Result<crate::git::RepoStatus, String>),
    /// The watcher saw `.git/HEAD`, `.git/refs/**` or `.git/packed-refs` change:
    /// the git history or the refs moved since the last knowledge of it, the git
    /// log windows and the branch picker list are stale until reloaded.
    GitHistoryChanged,
    /// An agent changed the todo list.
    TodosChanged,
    /// The `ui` tool asks what the screen shows; `window` is the window its call names, whose
    /// content the answer copies when only the main loop holds it, and `node` the asking turn's.
    UiQuery {
        window: Option<String>,
        node: crate::conversation::NodeId,
        reply: crate::tui::ui_tool::Reply,
    },
    /// Result of fetching the model list of `endpoint`.
    ModelsFetched {
        endpoint: String,
        result: Result<Vec<String>, String>,
    },
    /// How much of the spending behind `endpoint` is used: as known when a turn that
    /// spent some of it ended, or as just polled for an OpenRouter key.
    UsageFetched {
        endpoint: String,
        usage: crate::usage::Usage,
    },
    /// The shared spinner advances one frame (`SPINNER_INTERVAL`); renders only while
    /// a turn runs and the conversation panel or a Discussion is shown.
    TurnTick,
    /// The MCP server `name` started, failed or is starting again.
    McpStatus {
        name: String,
    },
    /// The `after-agents` command of run `run` ended.
    AfterAgentsExited {
        run: u64,
    },
    /// The turn of `node` ended.
    TurnFinished {
        node: crate::conversation::NodeId,
        outcome: crate::conversation::metadata::TurnOutcome,
    },
    /// The copy of a feedback turn is made: a turn working in the repository itself may
    /// start now, without waiting for the turn that works in it.
    TurnCopyMade,
    /// The summary model read the body of a todo item whose hash is `body_hash` and answered
    /// with a title and a summary, or failed (`None`). `from_title` is the first line the
    /// user's new item was titled with, so the model's title may replace it.
    TodoTitleReady {
        todo: crate::todo::TodoId,
        from_title: Option<String>,
        body_hash: String,
        answer: Option<(String, String)>,
    },
    /// `title.md` of `node` and, unless `summary` is `None`, its `summary.md`: sent after
    /// both writes, a failed one being only logged.
    NodeDescribed {
        node: crate::conversation::NodeId,
        title: String,
        summary: Option<String>,
    },
    /// The new attempt at the title and summary of `node` ended, whatever its outcome.
    NodeRetitleEnded {
        node: crate::conversation::NodeId,
    },
    /// Prompt and reply of `node`, read from disk for discussion window `window_id`.
    NodeContentLoaded {
        window_id: usize,
        node: crate::conversation::NodeId,
        prompt: String,
        reply: String,
        work_log: Vec<String>,
    },
    /// Repaint, nothing else.
    #[default]
    Redraw,
    /// Every second: ticks the `after-agents` countdown, and repaints only when the clock
    /// minute changed, a countdown is active, the other apps' busy count changed or a
    /// terminal pane has output no signal announced.
    Tick,
    /// Every 5 seconds: session save, working-tree dirty check, LSP health log. Never
    /// repaints; the results come back as their own signals.
    Housekeeping,
    /// Every minute: polls what the OpenRouter keys have spent. Never repaints.
    UsagePollDue,
}

/// The interrupt the RRT engine reaches a worker with, for the workers (the file watcher and
/// the language server) that never have to be woken early, since they poll their own sources.
#[derive(Debug)]
pub struct NoOpInterrupt;

impl r3bl_tui::RRTSoftwareInterrupt for NoOpInterrupt {
    fn trigger_software_interrupt(&self) {}
}
