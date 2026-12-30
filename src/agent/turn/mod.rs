//! The life of a turn, off the UI thread: `live` is what it shows and records while it
//! runs, `close` what it does to the working tree when it ends, `title` what a finished
//! node is described by, and this module what a turn is and how it runs it.

mod close;
pub(crate) mod live;
#[cfg(test)]
mod pin;
pub(crate) mod title;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How often the spinners advance one frame.
pub const SPINNER_INTERVAL: Duration = Duration::from_millis(100);
pub const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// The spinner character for the shared animation step `tick`.
pub fn spinner_char(tick: u8) -> char {
    SPINNER[tick as usize % SPINNER.len()]
}

/// How a turn holds the repository, which decides what may run beside it (`admit`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// Works in the repository itself: a commit turn, or a feedback turn planned in place.
    Exclusive,
    /// Has no tools, so touches nothing.
    Compact,
    /// A feedback turn working in a copy; the number of these is capped.
    Copy,
    /// A `Copy` whose copy is still being made: the walk over the repository reads the tree
    /// as it is, so nothing may write it until the walk ends.
    Copying,
}

impl Claim {
    pub fn of(plan: Option<&crate::agent::workspace::Plan>, compact: bool) -> Self {
        use crate::agent::workspace::Plan;
        match plan {
            Some(Plan::Copy) => Self::Copy,
            None if compact => Self::Compact,
            Some(Plan::InPlace { .. }) | None => Self::Exclusive,
        }
    }
}

/// Whether a turn with `claim` may start beside the turns `running`, or why it must wait.
pub fn admit(
    running: impl Iterator<Item = Claim>,
    claim: Claim,
    parallel_copies: u32,
) -> Result<(), String> {
    use crate::agent::turn::Claim;
    let (mut copies, mut copying) = (0_u32, 0_usize);
    for running in running {
        if running == Claim::Exclusive {
            return Err("a turn is working in the repository itself; wait for it to finish".into());
        }
        copies += u32::from(matches!(running, Claim::Copy | Claim::Copying));
        copying += usize::from(running == Claim::Copying);
    }
    match claim {
        // A copy is made by walking the repository, so nothing may write it meanwhile.
        Claim::Exclusive if copying > 0 => Err(format!(
            "{copying} feedback turn{} still copying the repository; wait for the copy to be made",
            if copying == 1 { " is" } else { "s are" }
        )),
        Claim::Exclusive => Ok(()),
        Claim::Copy | Claim::Copying if copies >= parallel_copies => Err(format!(
            "{copies} feedback turn{} already work{} in copies of the repository (parallel-copies)",
            if copies == 1 { "" } else { "s" },
            if copies == 1 { "s" } else { "" },
        )),
        _ => Ok(()),
    }
}

/// Main-thread handle on a running turn.
#[derive(Clone)]
pub struct TurnHandle {
    pub live: Arc<parking_lot::Mutex<live::LiveTurn>>,
    pub started: Instant,
    pub mode: crate::agent::Mode,
    /// The claim the turn was admitted with.
    claim: Claim,
    /// Set once the turn's copy is made, or can no longer be: until then the walk over the
    /// repository it is doing reads the tree as it is.
    copied: Arc<AtomicBool>,
    /// What a commit turn's commits are told apart from.
    pub start: crate::git::TurnStart,
    cancel: Arc<tokio::sync::watch::Sender<bool>>,
}

impl TurnHandle {
    pub fn cancel(&self) {
        let _ = self.cancel.send(true);
    }

    /// What the turn holds of the repository now.
    pub fn claim(&self) -> Claim {
        match self.claim {
            Claim::Copy if !self.copied.load(Ordering::SeqCst) => Claim::Copying,
            claim => claim,
        }
    }

    /// A handle on a turn that never ran, for a test that only needs one parked in
    /// `AppState::running_turns`.
    #[cfg(test)]
    pub(crate) fn for_test(mode: crate::agent::Mode, reply: &str) -> Self {
        let (cancel, _) = tokio::sync::watch::channel(false);
        Self {
            live: Arc::new(parking_lot::Mutex::new(live::LiveTurn::for_test(
                reply,
                &[],
                "",
                "",
            ))),
            started: Instant::now(),
            mode,
            claim: Claim::Exclusive,
            copied: Arc::new(AtomicBool::new(true)),
            start: crate::git::TurnStart::default(),
            cancel: Arc::new(cancel),
        }
    }

    /// A handle on a feedback turn in a copy, for a test that only needs one parked in
    /// `AppState::running_turns`: `made` false while its copy is still being walked.
    #[cfg(test)]
    pub(crate) fn for_test_copy(made: bool) -> Self {
        use crate::agent::Mode;
        let mut handle = Self::for_test(Mode::Feedback, "");
        handle.claim = Claim::Copy;
        handle.copied = Arc::new(AtomicBool::new(made));
        handle
    }
}

#[derive(Clone)]
pub struct TurnRequest {
    pub mode: crate::agent::Mode,
    /// False for a custom command sent without the mode's system prompt.
    pub system_prompt: bool,
    pub node: crate::conversation::NodeId,
    pub node_dir: camino::Utf8PathBuf,
    /// Directories of the ancestors to replay, root first.
    pub ancestor_dirs: Vec<camino::Utf8PathBuf>,
    /// HEAD when the parent's turn ended.
    pub parent_head: Option<String>,
    /// HEAD when this prompt was sent.
    pub head: Option<String>,
    /// The branch tips when a commit turn's prompt was sent, which its commits are told
    /// apart from; empty for any other turn.
    pub start: crate::git::TurnStart,
    pub root: camino::Utf8PathBuf,
    /// What a feedback turn with tools does about the repository; `None` for any other turn.
    pub workspace: Option<crate::agent::workspace::Plan>,
    /// What the turn can write beside the repository and `/tmp`; `None` limits nothing.
    pub writable: Option<Vec<camino::Utf8PathBuf>>,
    pub repo: Option<gix::ThreadSafeRepository>,
    pub prompt: String,
    /// `YYYY-MM-DD`, for the system prompt.
    pub date: String,
    pub backend: crate::agent::Backend,
    /// The endpoint of `backend`, whose subscription this turn spends.
    pub endpoint: crate::endpoint::Endpoint,
    /// The model this turn is sent to.
    pub spec: crate::model_spec::ModelSpec,
    /// Endpoints, roles and models the turn's sub-agents can run on.
    pub agent: Arc<crate::agent::AgentConfig>,
    /// Model that titles and summarizes the node once its turn is done.
    pub summary_backend: Option<crate::agent::Backend>,
    /// Id of the conversation's root node, sent to OpenAI-compatible servers as the
    /// session of the turn's requests; a sub-agent's requests carry it with its node and
    /// run number appended.
    pub session: String,
    /// Claude Code session of the parent node, to fork when the backend is the CLI and the
    /// turn is a feedback turn.
    pub parent_session: Option<String>,
    /// Claude Code session of the node itself, for a continue turn on it: the session
    /// holds everything its interrupted turn did.
    pub continue_session: Option<String>,
    /// Instructions of a `/compact` turn; such a turn asks for a summary instead of
    /// sending `prompt`.
    pub compact: Option<String>,
    /// A `/update` turn, never nudged to commit: the close step commits what it staged.
    pub update: bool,
    /// Directory of the parent when it is a compact node: its reply opens the context.
    pub compacted_parent: Option<camino::Utf8PathBuf>,
    /// The todo list, for the `todo` tool; `spawn` fills in how it tells the UI.
    pub todos: crate::agent::todo_tool::TodoHandle,
    /// The window that starts the turn, for the `ui` tool.
    pub ui: crate::agent::ui_tool::UiHandle,
    /// The conversation tree, for the `conversation` tool.
    pub tree: Arc<parking_lot::RwLock<crate::conversation::ConversationTree>>,
    /// The MCP servers of the repository; the turn takes the tools of those running
    /// when it starts.
    pub mcp: Arc<crate::agent::mcp::McpHost>,
}

/// What a turn of `mode` may do with the knowledge base: a feedback turn only reads it.
fn knowledge_of(mode: crate::agent::Mode) -> crate::knowledge::Access {
    use crate::agent::Mode;
    use crate::knowledge::Access;
    match mode {
        Mode::Feedback => Access::Read,
        Mode::Commit => Access::Write,
    }
}

/// The text to send for `request`: what the turn asks, preceded by the notes Explorer
/// adds. Reads files and runs git.
fn message_to_send(request: &TurnRequest, in_copy: bool) -> String {
    use crate::agent::context::{Feedback, Notes};
    // A compact turn has no tools, so the feedback note would promise a reset that never applies.
    let feedback = match request.compact {
        Some(_) => None,
        None => Feedback::of(request.mode, in_copy),
    };
    // A compact turn summarizes and does nothing under an item.
    let todos = match request.compact {
        Some(_) => Vec::new(),
        None => crate::agent::context::linked_todos(
            &request.todos.store.read(),
            &request.tree.read(),
            &request.node,
        ),
    };
    let notes = Notes {
        root: &request.root,
        head: request.head.as_deref(),
        date: &request.date,
        compacted_parent: request.compacted_parent.as_deref(),
        parent_head: request.parent_head.as_deref(),
        feedback,
        writable: request.writable.as_deref(),
        todos: &todos,
    };
    let ask = match &request.compact {
        Some(instructions) => crate::agent::context::compact_request(instructions),
        None => request.prompt.clone(),
    };
    notes.message(&ask)
}

/// Tells the UI what the spending behind `endpoint` is: what the CLI last `reported`
/// for a `claude-code` endpoint, or what OpenCode Go, Kimi Code, Cline or OpenRouter
/// answer now. Called after every turn, and for an OpenRouter key at startup and every
/// minute between turns, since its counter settles seconds after the requests that
/// spent it.
pub fn report_usage(
    endpoint: crate::endpoint::Endpoint,
    reported: Option<crate::usage::Usage>,
    main_tx: crate::signal::MainTx,
) {
    use crate::endpoint::EndpointKind;
    use crate::signal::AppSignal;
    tokio::spawn(async move {
        let usage = match &endpoint.kind {
            // The CLI pushes its own spending while it runs; there is nothing to ask.
            EndpointKind::ClaudeCode { .. } => reported,
            EndpointKind::Http {
                url,
                token,
                provider,
            } => crate::usage::fetch(*provider, url, token)
                .await
                .map_err(|e| tracing::warn!("usage of '{}' failed: {e}", endpoint.name))
                .ok()
                .flatten(),
        };
        let Some(usage) = usage else {
            return;
        };
        crate::signal::send(
            &main_tx,
            AppSignal::UsageFetched {
                endpoint: endpoint.name,
                usage,
            },
        );
    });
}

/// Starts the turn of a node already on disk; its outcome is `AppSignal::TurnFinished`.
pub fn spawn(mut request: TurnRequest, main_tx: crate::signal::MainTx) -> TurnHandle {
    use crate::agent::turn::live::LiveTurn;
    use crate::conversation::NodeStatus;
    use crate::signal::AppSignal;
    let todos_tx = main_tx.clone();
    request.todos.changed = Some(Arc::new(move || {
        crate::signal::send(&todos_tx, AppSignal::TodosChanged);
    }));
    let live = Arc::new(parking_lot::Mutex::new(LiveTurn::new()));
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let claim = Claim::of(request.workspace.as_ref(), request.compact.is_some());
    let copied = Arc::new(AtomicBool::new(claim != Claim::Copy));
    let handle = TurnHandle {
        live: Arc::clone(&live),
        started: Instant::now(),
        mode: request.mode,
        claim,
        copied: Arc::clone(&copied),
        start: request.start.clone(),
        cancel: Arc::new(cancel_tx),
    };
    // Before the handle leaves, so a window that mirrors the turn in its first frame
    // paints the prompt it was just sent, never the empty one a live turn starts with.
    {
        let mut live = live.lock();
        live.model = request.spec.to_string();
        live.prompt = request.prompt.clone();
    }

    let request_node = request.node.clone();
    let started = handle.started;
    let finished_tx = main_tx.clone();
    let outcome_sent = Arc::new(AtomicBool::new(false));
    let body_sent = Arc::clone(&outcome_sent);
    let body = tokio::spawn(async move {
        let mut recorder = live::Recorder::new(Arc::clone(&live), request.node_dir.clone());
        let (workspace, sandbox, prepared) =
            prepare(&request, &mut recorder, claim, &copied, &main_tx).await;
        let result = match prepared {
            Ok(()) => run(&request, sandbox.as_ref(), &mut recorder, cancel_rx.clone()).await,
            Err(reason) => Err(reason),
        };
        // However the run ended, a turn cancelled while it ran is cancelled.
        let cancelled = *cancel_rx.borrow();
        let outcome = finish(
            &request,
            &mut recorder,
            result,
            cancelled,
            workspace,
            sandbox,
            handle.started,
        )
        .await;
        let (status, commits) = (outcome.status, outcome.commits.clone());
        body_sent.store(true, Ordering::SeqCst);
        crate::signal::send(
            &main_tx,
            AppSignal::TurnFinished {
                node: request.node.clone(),
                outcome,
            },
        );
        let reported_usage = live.lock().usage.clone();
        report_usage(request.endpoint.clone(), reported_usage, main_tx.clone());
        let reply_blank = recorder.live.lock().reply.trim().is_empty();
        if (status == NodeStatus::Done || !reply_blank || !commits.is_empty())
            && let Some(backend) = &request.summary_backend
        {
            title::retitle(
                &request.node,
                &request.node_dir,
                &request.session,
                &request.root,
                commits,
                backend,
                &main_tx,
            )
            .await;
        }
    });
    tokio::spawn(report_panic(
        body,
        request_node,
        started,
        finished_tx,
        outcome_sent,
    ));

    handle
}

/// Runs `f` on the blocking pool; a panic in it is re-raised here, so the turn's body
/// panics and `report_panic` reports it.
async fn blocking_or_resume<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await {
        Ok(value) => value,
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

/// The workspace and sandbox the turn runs in, and whether its workspace could be made.
async fn prepare(
    request: &TurnRequest,
    recorder: &mut live::Recorder,
    claim: Claim,
    copied: &Arc<AtomicBool>,
    main_tx: &crate::signal::MainTx,
) -> (
    Option<crate::agent::workspace::Workspace>,
    Option<crate::agent::workspace::Sandbox>,
    Result<(), String>,
) {
    use crate::agent::Mode;
    use crate::agent::workspace::Sandbox;
    // Dropped however the preparation ends, a panic inside it included: the claim the
    // turn was admitted with must not hold the repository once nothing walks it.
    let preparing = CopyMade {
        copied: (claim == Claim::Copy).then(|| Arc::clone(copied)),
        main_tx: main_tx.clone(),
    };
    let (workspace, prepared) = match prepare_workspace(request, recorder).await {
        Ok(workspace) => (workspace, Ok(())),
        Err(reason) => (None, Err(reason)),
    };
    drop(preparing);
    let (root, node) = (request.root.clone(), request.node.as_str().to_string());
    // Explorer's own, so the turn's note does not name them: the output of the background
    // commands, and the log the agent process opens.
    let writable = request.writable.clone().map(|mut writable| {
        writable.push(request.node_dir.clone());
        writable.extend(crate::agent::driver::log_file().map(camino::Utf8Path::to_owned));
        writable
    });
    let (workspace, sandbox) = match workspace {
        Some(workspace) => {
            blocking_or_resume(move || {
                let sandbox = workspace.sandbox(&root, &node, writable);
                (Some(workspace), sandbox)
            })
            .await
        }
        // A commit turn's commits must land in the repository itself, so it gets no copy.
        None if request.mode == Mode::Commit && request.compact.is_none() => (
            None,
            blocking_or_resume(move || Sandbox::in_place(&root, &node, writable)).await,
        ),
        None => (None, Ok(None)),
    };
    match sandbox {
        Ok(sandbox) => (workspace, sandbox, prepared),
        Err(reason) => (workspace, None, prepared.and(Err(reason))),
    }
}

/// Closes a turn whose run returned `result`: commits an update's knowledge, resets what
/// it left, releases its workspace and sandbox, and says how it ended.
async fn finish(
    request: &TurnRequest,
    recorder: &mut live::Recorder,
    result: Result<(), String>,
    cancelled: bool,
    workspace: Option<crate::agent::workspace::Workspace>,
    sandbox: Option<crate::agent::workspace::Sandbox>,
    started: Instant,
) -> crate::conversation::metadata::TurnOutcome {
    use crate::agent::Mode;
    use crate::conversation::NodeStatus;
    let in_place = workspace
        .as_ref()
        .and_then(|workspace| workspace.in_place_reason())
        .map(str::to_string);
    let (mut status, mut error) = match result {
        _ if cancelled => (NodeStatus::Cancelled, None),
        Ok(()) => (NodeStatus::Done, None),
        Err(error) => (NodeStatus::Failed, Some(with_compact_hint(error))),
    };
    recorder.flush_reply();
    // Committed before HEAD is read, so the update's entries count as the turn's own.
    if request.update {
        let root = request.root.clone();
        let committed = tokio::task::spawn_blocking(move || close::commit_staged_knowledge(&root))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match committed {
            // A run that failed on its own keeps the reason it failed for.
            Err(failure) if status == NodeStatus::Done => {
                status = NodeStatus::Failed;
                error = Some(failure);
            }
            Err(failure) => tracing::warn!("{}: {failure}", request.node.as_str()),
            Ok(()) => {}
        }
    }
    // Only a commit turn moves HEAD, and only one runs at a time: a feedback turn records
    // the HEAD it read, so a commit landing beside it is not mistaken for its own.
    let head_after = match request.mode {
        Mode::Commit => request.repo.as_ref().and_then(crate::git::log::head_id),
        Mode::Feedback => request.head.clone(),
    };
    // Whatever a turn left uncommitted is discarded, however it ended.
    let (commits, reset) = close::close(request, head_after.clone(), workspace.as_ref()).await;
    if let Some(workspace) = workspace {
        workspace.release();
    }
    if let Some(sandbox) = sandbox {
        sandbox.release();
    }
    // A turn cut short before it said anything has nothing to show and nothing to
    // build on: it fails. One with a reply or commits stays cancelled, part of the
    // discussion.
    if status == NodeStatus::Cancelled {
        (status, error) =
            crate::conversation::metadata::cut_short_outcome(&recorder.live.lock().reply, &commits);
    }
    let live = recorder.live.lock();
    crate::conversation::metadata::TurnOutcome {
        status,
        error,
        secs: started.elapsed().as_secs(),
        head_after,
        tokens_in: live.tokens_in,
        cached_in: live.cached_in,
        commits,
        reset,
        session_id: live.session_id.clone(),
        in_place,
    }
}

/// Ends a turn whose task panicked, unless its outcome was already sent.
async fn report_panic(
    body: tokio::task::JoinHandle<()>,
    node: crate::conversation::NodeId,
    started: Instant,
    main_tx: crate::signal::MainTx,
    outcome_sent: Arc<AtomicBool>,
) {
    use crate::conversation::NodeStatus;
    use crate::conversation::metadata::TurnOutcome;
    use crate::signal::AppSignal;
    let Err(error) = body.await else { return };
    if !error.is_panic() || outcome_sent.load(Ordering::SeqCst) {
        return;
    }
    let outcome = TurnOutcome {
        status: NodeStatus::Failed,
        error: Some("the turn panicked".to_string()),
        secs: started.elapsed().as_secs(),
        head_after: None,
        tokens_in: None,
        cached_in: None,
        commits: Vec::new(),
        reset: false,
        session_id: None,
        in_place: None,
    };
    crate::signal::send(&main_tx, AppSignal::TurnFinished { node, outcome });
}

/// Marks the copy of a copy turn done however the preparation ends, a panic included, and
/// wakes the queue: the claim it was admitted with must not hold the repository once
/// nothing walks it.
struct CopyMade {
    copied: Option<Arc<AtomicBool>>,
    main_tx: crate::signal::MainTx,
}

impl Drop for CopyMade {
    fn drop(&mut self) {
        use crate::signal::AppSignal;
        let Some(copied) = &self.copied else {
            return;
        };
        copied.store(true, Ordering::SeqCst);
        crate::signal::send(&self.main_tx, AppSignal::TurnCopyMade);
    }
}

/// A failed copy fails the turn: admitted beside others, it cannot run in the repository.
async fn prepare_workspace(
    request: &TurnRequest,
    recorder: &mut live::Recorder,
) -> Result<Option<crate::agent::workspace::Workspace>, String> {
    use crate::agent::workspace::{Plan, Workspace};
    let reason = match &request.workspace {
        None => return Ok(None),
        Some(Plan::InPlace { reason, .. }) => reason.clone(),
        Some(Plan::Copy) => {
            recorder.activity(Some("preparing workspace".to_string()));
            let (root, node) = (request.root.clone(), request.node.as_str().to_string());
            let copy = tokio::task::spawn_blocking(move || Workspace::copy(&root, &node))
                .await
                .unwrap_or_else(|e| Err(format!("the copy failed: {e}")));
            recorder.activity(None);
            return match copy {
                Ok(workspace) => Ok(Some(workspace)),
                Err(reason) => {
                    crate::agent::workspace::copy_failed(&reason);
                    Err(format!(
                        "cannot copy the repository for this turn: {reason}"
                    ))
                }
            };
        }
    };
    tracing::info!("turn {} runs in place: {reason}", request.node.as_str());
    Ok(Some(Workspace::InPlace { reason }))
}

/// What both backends build their prompts from.
struct Prompts {
    in_copy: bool,
    /// The user's own prompt additions for the turn's mode.
    extra: Option<String>,
}

/// The socket a run's tools reach the turn through, for the tools only the turn can run.
fn turn_socket(
    request: &TurnRequest,
) -> Result<crate::agent::privileged::PrivilegedSocket, String> {
    use crate::agent::privileged::PrivilegedSocket;
    use crate::agent::tools::ToolContext;
    // The tools it serves read neither the node's directory nor MCP servers.
    PrivilegedSocket::start(ToolContext {
        root: request.root.clone(),
        tree: Arc::clone(&request.tree),
        node: request.node.clone(),
        node_dir: None,
        background: Arc::default(),
        mcp: Default::default(),
        privileged: None,
        todo: request.todos.clone(),
        ui: request.ui.clone(),
        knowledge: knowledge_of(request.mode),
    })
}

/// Runs the backend; cancelled, it returns early and the caller reads the cancel as the outcome.
async fn run(
    request: &TurnRequest,
    sandbox: Option<&crate::agent::workspace::Sandbox>,
    recorder: &mut live::Recorder,
    mut cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    use crate::agent::Backend;
    let mcp = tokio::select! {
        mcp = request.mcp.snapshot() => mcp,
        _ = cancel.wait_for(|cancelled| *cancelled) => return Ok(()),
    };
    let prompts = Prompts {
        // Not `sandbox.is_some()`: a turn in place is sandboxed too, but its changes land
        // in the repository and are reset there, which is what its feedback note must say.
        in_copy: sandbox.is_some_and(|sandbox| sandbox.workspace.is_some()),
        // Read once: the system prompt and the sub-agents' prompts share it, and a config
        // edited between two reads would give the parent and its sub-agents different rules.
        extra: request
            .system_prompt
            .then(|| crate::agent::fragments::block(request.mode))
            .flatten(),
    };
    match &request.backend {
        Backend::OpenAi(target) => {
            run_own_loop(request, sandbox, &mcp, target, prompts, recorder, cancel).await
        }
        Backend::ClaudeCode(target) => {
            // `run_claude_code` stops the CLI's group itself when cancelled.
            run_claude_code(
                request,
                sandbox,
                &mcp,
                target,
                prompts,
                recorder,
                &mut cancel,
            )
            .await
        }
    }
}

/// The parent session a turn forks. Only feedback turns fork: a fork replays the parent's
/// earlier user messages, which carry the feedback note.
fn fork_source(mode: crate::agent::Mode, parent_session: Option<&str>) -> Option<&str> {
    use crate::agent::Mode;
    parent_session.filter(|_| mode == Mode::Feedback)
}

/// The session a turn's first run starts from.
///
/// A continue turn starts from the node's own session, which holds its thinking and its
/// tool state. It forks rather than appending in place: two resumes of one interrupted
/// node are two independent branches of the tree, and a fork keeps them from reading each
/// other's work. Feedback turns fork the parent's session when there is one; commit turns
/// start fresh so they never see the replayed feedback history. Every fork that is gone,
/// and every fresh start, opens with the ancestors as plain text (`Run::from`).
fn start_session(request: &TurnRequest) -> crate::agent::claude_code::Resume<'_> {
    use crate::agent::claude_code::Resume;
    match &request.continue_session {
        Some(session) => Resume::Fork(session),
        None => fork_source(request.mode, request.parent_session.as_deref())
            .map_or(Resume::Fresh, Resume::Fork),
    }
}

async fn run_claude_code(
    request: &TurnRequest,
    sandbox: Option<&crate::agent::workspace::Sandbox>,
    mcp: &crate::agent::mcp::McpTools,
    target: &crate::agent::claude_code::ClaudeTarget,
    prompts: Prompts,
    recorder: &mut live::Recorder,
    cancel: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    let Prompts { in_copy, extra } = prompts;
    use crate::agent::Message;
    use crate::agent::Mode;
    use crate::agent::claude_code::Run;
    // Open until the run is over: the CLI's tool server asks it for the conversation.
    let socket = turn_socket(request)?;
    let socket_path = socket.path();
    let (system, message) = {
        let request = request.clone();
        tokio::task::spawn_blocking(move || {
            let system = crate::agent::context::claude_system_prompt(
                request.system_prompt.then_some(request.mode),
                request.agent.review_rounds,
                extra.as_deref(),
            );
            (system, message_to_send(&request, in_copy))
        })
        .await
        .map_err(|e| e.to_string())?
    };
    let run = Run {
        target,
        root: &request.root,
        system: &system,
        mcp,
        privileged_socket: Some(&socket_path),
        knowledge: knowledge_of(request.mode),
        sandbox,
        compact: request.compact.is_some(),
    };
    run.from(
        &message,
        start_session(request),
        &request.ancestor_dirs,
        recorder,
        cancel,
    )
    .await?;
    // A cancelled run ends here: the caller reads the cancel as the turn's outcome.
    if *cancel.borrow() {
        return Ok(());
    }
    if request.mode == Mode::Feedback {
        return Ok(());
    }
    // Nudges join the turn's own CLI session: a gone session fails the turn, never opens a new one.
    let mut sent = 0;
    while !request.update
        && let Some(nudge) = crate::agent::context::next_commit_nudge(&request.root, sent).await?
    {
        sent += 1;
        let Some(session) = recorder.live.lock().session_id.clone() else {
            break;
        };
        let Message::User { content: nudge, .. } = nudge else {
            break;
        };
        run.resume(&nudge, &session, recorder, cancel).await?;
        // A cancelled run returns `Ok`, so the loop must look: no nudge for a turn that is over.
        if *cancel.borrow() {
            return Ok(());
        }
    }
    Ok(())
}

async fn run_own_loop(
    request: &TurnRequest,
    sandbox: Option<&crate::agent::workspace::Sandbox>,
    mcp: &crate::agent::mcp::McpTools,
    target: &crate::agent::llm::LlmTarget,
    prompts: Prompts,
    recorder: &mut live::Recorder,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    let Prompts { in_copy, extra } = prompts;
    use crate::agent::Message;
    use crate::agent::Mode;
    use crate::agent::context::Feedback;
    use crate::agent::driver::Closing;
    use crate::agent::privileged::PrivilegedSocket;
    use crate::agent::wire::Start;
    let (system, messages) = {
        let request = request.clone();
        let extra = extra.clone();
        tokio::task::spawn_blocking(move || {
            let system = crate::agent::context::system_prompt_with(
                request.system_prompt.then_some(request.mode),
                request.agent.review_rounds,
                &request.root,
                extra.as_deref(),
            );
            let mut messages = crate::agent::context::replay(&request.ancestor_dirs, request.mode);
            messages.push(Message::User {
                content: message_to_send(&request, in_copy),
                injected: false,
            });
            (system, messages)
        })
        .await
        .map_err(|e| e.to_string())?
    };
    if let Some(sent) = messages.last() {
        recorder.message(sent);
    }
    let compact = request.compact.is_some();
    // Open until the run is over, for the agent process's tools; none if compact.
    let socket = if compact {
        None
    } else {
        Some(turn_socket(request)?)
    };
    let start = Start {
        target: target.clone(),
        session: request.session.clone(),
        system,
        messages,
        root: request.root.clone(),
        node: request.node.as_str().to_string(),
        node_dir: request.node_dir.clone(),
        mcp: mcp.decls(),
        socket: socket.as_ref().map(PrivilegedSocket::path),
        agents: (!compact).then(|| {
            crate::agent::subagent::agents(
                &request.agent,
                &request.spec,
                target,
                &request.date,
                Feedback::of(request.mode, in_copy),
                request.writable.clone(),
                extra.clone(),
            )
        }),
        repeat_limit: request.agent.repeat_limit,
        compact,
        knowledge: knowledge_of(request.mode),
    };
    // A commit turn is nudged while its tree is dirty, but an update turn's close step commits.
    let closing = Closing {
        sandbox,
        commit_root: (request.mode == Mode::Commit && !compact && !request.update)
            .then_some(request.root.as_path()),
        cancel,
    };
    crate::agent::driver::run(&start, closing, recorder).await
}

/// Points to `/compact` when an endpoint refuses a request for being too long.
fn with_compact_hint(error: String) -> String {
    let lower = error.to_lowercase();
    let too_long = lower.contains("context")
        && ["length", "window", "too long", "maximum", "exceed"]
            .iter()
            .any(|word| lower.contains(word));
    if too_long {
        format!("{error} — the conversation is too long: use /compact from the parent node")
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panicking_turn_task_still_reports_its_end() {
        use crate::conversation::NodeId;
        use crate::conversation::NodeStatus;
        use crate::signal::AppSignal;
        let (main_tx, mut main_rx) = tokio::sync::mpsc::channel(4);
        let body = tokio::spawn(async { panic!("boom") });
        let node = NodeId::new("n1");
        let sent = Arc::new(AtomicBool::new(false));
        report_panic(body, node.clone(), Instant::now(), main_tx, sent).await;
        let Some(r3bl_tui::TerminalWindowMainThreadSignal::ApplyAppSignal(
            AppSignal::TurnFinished {
                node: finished,
                outcome,
            },
        )) = main_rx.recv().await
        else {
            panic!("no TurnFinished");
        };
        assert_eq!(finished, node);
        assert_eq!(outcome.status, NodeStatus::Failed);
        assert!(outcome.error.unwrap().contains("panicked"));
    }

    #[tokio::test]
    async fn a_turn_task_that_ends_normally_reports_nothing_more() {
        use crate::conversation::NodeId;
        let (main_tx, mut main_rx) = tokio::sync::mpsc::channel(4);
        let body = tokio::spawn(async {});
        let node = NodeId::new("n1");
        let sent = Arc::new(AtomicBool::new(false));
        report_panic(body, node, Instant::now(), main_tx, sent).await;
        assert!(main_rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn a_panic_after_the_outcome_was_sent_reports_nothing_more() {
        use crate::conversation::NodeId;
        let (main_tx, mut main_rx) = tokio::sync::mpsc::channel(4);
        let sent = Arc::new(AtomicBool::new(false));
        let body_sent = Arc::clone(&sent);
        let body = tokio::spawn(async move {
            body_sent.store(true, Ordering::SeqCst);
            panic!("boom")
        });
        let node = NodeId::new("n1");
        report_panic(body, node, Instant::now(), main_tx, sent).await;
        assert!(main_rx.recv().await.is_none());
    }

    #[test]
    fn spinner_char_follows_the_tick_and_wraps() {
        assert_eq!(spinner_char(0), '⠋');
        assert_eq!(spinner_char(1), '⠙');
        assert_eq!(spinner_char(9), '⠏');
        assert_eq!(spinner_char(10), '⠋');
    }

    #[test]
    fn admission_lets_copies_overlap_and_a_repository_turn_wait_only_for_a_copy_still_made() {
        use crate::agent::turn::Claim;
        let admitted = |running: &[Claim], claim| admit(running.iter().copied(), claim, 2).is_ok();
        for claim in [
            Claim::Exclusive,
            Claim::Compact,
            Claim::Copy,
            Claim::Copying,
        ] {
            assert!(admitted(&[], claim), "{claim:?} alone");
            assert!(
                !admitted(&[Claim::Exclusive], claim),
                "{claim:?} beside exclusive"
            );
        }
        assert!(admitted(&[Claim::Copy], Claim::Copy));
        assert!(admitted(&[Claim::Copy, Claim::Compact], Claim::Compact));
        assert!(admitted(&[Claim::Compact], Claim::Copy));
        // A turn in the repository runs beside copies; those beside it still wait for it.
        assert!(admitted(&[Claim::Copy], Claim::Exclusive));
        assert!(admitted(
            &[Claim::Copy, Claim::Copy, Claim::Compact],
            Claim::Exclusive
        ));
        assert!(!admitted(&[Claim::Exclusive], Claim::Exclusive));
        assert!(!admitted(
            &[Claim::Exclusive, Claim::Copy],
            Claim::Exclusive
        ));
        assert!(!admitted(&[Claim::Exclusive], Claim::Copy));
        // A copy still being made reads the tree: nothing may write it until the walk ends.
        assert!(!admitted(&[Claim::Copying], Claim::Exclusive));
        assert!(!admitted(&[Claim::Copy, Claim::Copying], Claim::Exclusive));
    }

    #[test]
    fn admission_caps_the_copies_and_says_what_it_waits_for() {
        use crate::agent::turn::Claim;
        assert!(admit([Claim::Copy].into_iter(), Claim::Copy, 2).is_ok());
        let full = admit(
            [Claim::Copy, Claim::Compact, Claim::Copy].into_iter(),
            Claim::Copy,
            2,
        )
        .unwrap_err();
        assert!(
            full.contains("2 feedback turns") && full.contains("parallel-copies"),
            "{full}"
        );
        let one = admit([Claim::Copy].into_iter(), Claim::Copy, 1).unwrap_err();
        assert!(one.contains("1 feedback turn already works"), "{one}");
        // A copy still being made holds a slot of its own cap.
        let building = admit([Claim::Copying].into_iter(), Claim::Copy, 1).unwrap_err();
        assert!(
            building.contains("1 feedback turn already works"),
            "{building}"
        );
        assert!(
            admit(
                [Claim::Compact, Claim::Compact, Claim::Compact].into_iter(),
                Claim::Compact,
                1
            )
            .is_ok()
        );
        let building = admit(
            [Claim::Copy, Claim::Copying].into_iter(),
            Claim::Exclusive,
            4,
        )
        .unwrap_err();
        assert!(
            building.contains("1 feedback turn is still copying"),
            "{building}"
        );
        let held = admit([Claim::Exclusive].into_iter(), Claim::Copy, 4).unwrap_err();
        assert!(held.contains("repository itself"), "{held}");
    }

    #[test]
    fn the_claim_follows_the_plan_and_the_compact() {
        use crate::agent::turn::Claim;
        use crate::agent::workspace::Plan;
        let in_place = Plan::InPlace {
            reason: "no build".to_string(),
            failure: None,
        };
        assert_eq!(Claim::of(Some(&Plan::Copy), false), Claim::Copy);
        assert_eq!(Claim::of(Some(&in_place), false), Claim::Exclusive);
        assert_eq!(Claim::of(None, false), Claim::Exclusive);
        assert_eq!(Claim::of(None, true), Claim::Compact);
    }

    #[test]
    fn only_feedback_turns_fork_the_parent_session() {
        use crate::agent::Mode;
        assert_eq!(fork_source(Mode::Feedback, Some("abc")), Some("abc"));
        assert_eq!(fork_source(Mode::Commit, Some("abc")), None);
        assert_eq!(fork_source(Mode::Feedback, None), None);
        assert_eq!(fork_source(Mode::Commit, None), None);
    }

    #[test]
    fn a_continue_turn_starts_from_the_node_and_anything_else_from_its_parent() {
        use crate::agent::Backend;
        use crate::agent::Mode;
        use crate::agent::claude_code::Resume;
        use crate::conversation::NodeId;
        use crate::endpoint::Endpoint;
        use crate::endpoint::EndpointKind;
        use crate::model_spec::Effort;
        let request =
            |mode, parent_session: Option<&str>, continue_session: Option<&str>| TurnRequest {
                mode,
                system_prompt: true,
                node: NodeId::new("1"),
                node_dir: camino::Utf8PathBuf::new(),
                ancestor_dirs: Vec::new(),
                parent_head: None,
                head: None,
                start: crate::git::TurnStart::default(),
                root: camino::Utf8PathBuf::new(),
                workspace: None,
                writable: None,
                repo: None,
                prompt: "go".to_string(),
                date: "2026-11-13".to_string(),
                backend: Backend::ClaudeCode(crate::agent::claude_code::ClaudeTarget {
                    model: "opus".to_string(),
                    effort: Effort::Default,
                }),
                endpoint: Endpoint {
                    name: "claude".to_string(),
                    kind: EndpointKind::ClaudeCode { models: vec![] },
                },
                spec: crate::model_spec::ModelSpec::parse("claude/opus").unwrap(),
                agent: std::sync::Arc::new(crate::agent::AgentConfig::default()),
                summary_backend: None,
                session: "root".to_string(),
                parent_session: parent_session.map(str::to_string),
                continue_session: continue_session.map(str::to_string),
                compact: None,
                compacted_parent: None,
                update: false,
                todos: Default::default(),
                ui: Default::default(),
                tree: std::sync::Arc::new(parking_lot::RwLock::new(
                    crate::conversation::ConversationTree::default(),
                )),
                mcp: std::sync::Arc::new(crate::agent::mcp::McpHost::default()),
            };
        // A continue turn must fork its node's session: continuing it in place would make
        // two resumes of one node read each other's work.
        let forked = |resume: Resume<'_>| match resume {
            Resume::Fresh => None,
            Resume::Continue(session) => panic!("continued {session} in place"),
            Resume::Fork(session) => Some(session.to_string()),
        };

        // A continue turn replays the node's own session, whatever its parent and mode.
        let continuing = request(Mode::Feedback, Some("parent"), Some("node"));
        assert_eq!(forked(start_session(&continuing)), Some("node".to_string()));
        let continuing = request(Mode::Commit, None, Some("node"));
        assert_eq!(forked(start_session(&continuing)), Some("node".to_string()));
        // A fresh child forks its parent's session only in a feedback turn.
        let child = request(Mode::Feedback, Some("parent"), None);
        assert_eq!(forked(start_session(&child)), Some("parent".to_string()));
        let commit = request(Mode::Commit, Some("parent"), None);
        assert_eq!(forked(start_session(&commit)), None);
        let root = request(Mode::Feedback, None, None);
        assert_eq!(forked(start_session(&root)), None);
    }

    #[test]
    fn context_length_errors_suggest_compacting() {
        let hinted = with_compact_hint("This model's maximum context length is 128000".into());
        assert!(hinted.ends_with("use /compact from the parent node"));
        assert_eq!(with_compact_hint("rate limited".into()), "rate limited");
    }
}
