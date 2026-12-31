//! The TUI's half of the `ui` tool: the main loop answers a query with a snapshot of the
//! window stack, and the socket's task reads terminals and formats the answer from it.
//!
//! `AppState` lives on the main loop alone, so a query travels there as
//! `AppSignal::UiQuery`. The main loop only copies what is cheap (ids, one-line descriptions,
//! a report's markdown) and hands out `Arc`s of the terminal panes: reading or searching a
//! scrollback of any length happens off the main loop, where it cannot freeze a frame.

pub(crate) mod terminal;

use std::sync::Arc;

/// How long a call waits for the main loop before it gives up.
const ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Where the main loop sends its snapshot; taken once, by the first answer.
#[derive(Clone)]
pub struct Reply(Arc<parking_lot::Mutex<Option<tokio::sync::oneshot::Sender<Snapshot>>>>);

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reply")
    }
}

impl Reply {
    pub(crate) fn send(&self, snapshot: Snapshot) {
        if let Some(sender) = self.0.lock().take() {
            let _ = sender.send(snapshot);
        }
    }
}

/// The screen as the main loop saw it when the query arrived.
pub struct Snapshot {
    windows: Vec<Shown>,
    modal: Option<&'static str>,
    selection: Option<Selection>,
    /// The markdown of the report window the query names.
    report: Option<String>,
}

/// The window a selection is being dragged in, and the text it covers.
struct Selection {
    window: String,
    text: SelectedText,
}

/// What a selection covers: copied on the main loop, except a terminal's, which is read
/// where the answer is formatted.
enum SelectedText {
    Copied(Option<String>),
    Terminal {
        pane: Arc<parking_lot::Mutex<crate::tui::panes::terminal::state::TerminalPane>>,
        start: crate::tui::selection::SelPoint,
        end: crate::tui::selection::SelPoint,
    },
}

/// One window of the stack.
struct Shown {
    id: String,
    visible: bool,
    focused: bool,
    content: Content,
}

enum Content {
    Terminal {
        pane: Arc<parking_lot::Mutex<crate::tui::panes::terminal::state::TerminalPane>>,
        grabbed: bool,
    },
    Report {
        title: String,
        lines: usize,
    },
    /// A window another tool reads: what it shows, and that tool.
    Other {
        description: String,
        elsewhere: String,
    },
}

/// The `ui` handle the turn of `node` carries.
pub(crate) fn handle(
    main_tx: crate::signal::MainTx,
    node: crate::conversation::NodeId,
) -> crate::agent::ui_tool::UiHandle {
    crate::agent::ui_tool::UiHandle {
        query: Some(Arc::new(move |arguments| {
            Box::pin(ask(main_tx.clone(), node.clone(), arguments))
        })),
    }
}

async fn ask(
    main_tx: crate::signal::MainTx,
    node: crate::conversation::NodeId,
    arguments: serde_json::Value,
) -> Result<String, String> {
    use crate::signal::AppSignal;
    let request = Request::parse(&arguments)?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let reply = Reply(Arc::new(parking_lot::Mutex::new(Some(sender))));
    crate::signal::send(
        &main_tx,
        AppSignal::UiQuery {
            window: request.window.clone(),
            node,
            reply,
        },
    );
    let snapshot = match tokio::time::timeout(ANSWER_TIMEOUT, receiver).await {
        Ok(Ok(snapshot)) => snapshot,
        Ok(Err(_)) => return Err("Explorer dropped the query without answering".to_string()),
        Err(_) => {
            return Err(format!(
                "Explorer's main loop did not answer within {} s; try again",
                ANSWER_TIMEOUT.as_secs()
            ));
        }
    };
    tokio::task::spawn_blocking(move || request.answer(&snapshot))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Windows,
    Read,
    Grep,
}

/// A call's arguments, checked before the main loop is asked anything.
struct Request {
    action: Action,
    window: Option<String>,
    screen: bool,
    offset: Option<usize>,
    limit: Option<usize>,
    mode: crate::tui::ui_tool::terminal::Mode,
    pattern: Option<regex::Regex>,
    context: usize,
}

impl Request {
    fn parse(args: &serde_json::Value) -> Result<Self, String> {
        use crate::tui::ui_tool::terminal::Mode;
        let text = |key: &str| args.get(key).and_then(serde_json::Value::as_str);
        let number = |key: &str| {
            args.get(key)
                .and_then(serde_json::Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
        };
        let action = match text("action") {
            Some("windows") => Action::Windows,
            Some("read") => Action::Read,
            Some("grep") => Action::Grep,
            Some(other) => return Err(format!("unknown action: {other}")),
            None => return Err("missing string argument `action`".to_string()),
        };
        let window = text("window").map(str::to_string);
        if action == Action::Read && window.is_none() {
            return Err("`read` needs a `window`: `windows` lists their ids".to_string());
        }
        let screen = match text("view") {
            None | Some("screen") => true,
            Some("lines") => false,
            Some(other) => return Err(format!("unknown view: {other}")),
        };
        let mode = match text("mode") {
            None | Some("plain") => Mode::Plain,
            Some("styled") => Mode::Styled,
            Some(other) => return Err(format!("unknown mode: {other}")),
        };
        let pattern = match (action, text("pattern")) {
            (Action::Grep, Some(pattern)) => {
                Some(regex::Regex::new(pattern).map_err(|e| e.to_string())?)
            }
            (Action::Grep, None) => return Err("missing string argument `pattern`".to_string()),
            _ => None,
        };
        Ok(Self {
            action,
            window,
            screen,
            offset: number("offset"),
            limit: number("limit"),
            mode,
            pattern,
            context: number("context")
                .unwrap_or(0)
                .min(crate::agent::ui_tool::GREP_MAX_CONTEXT),
        })
    }

    fn answer(&self, snapshot: &Snapshot) -> Result<String, String> {
        match self.action {
            Action::Windows => Ok(windows(snapshot)),
            Action::Read => self.read(snapshot),
            Action::Grep => self.grep(snapshot),
        }
    }

    fn read(&self, snapshot: &Snapshot) -> Result<String, String> {
        let shown = find(snapshot, self.window.as_deref().unwrap_or_default())?;
        match &shown.content {
            Content::Terminal { pane, .. } if self.screen => Ok(
                crate::tui::ui_tool::terminal::screen(&pane.lock(), self.mode),
            ),
            Content::Terminal { pane, .. } => {
                let total = crate::tui::ui_tool::terminal::line_count(&pane.lock().ofs_buf);
                Ok(page(total, self.offset, self.limit, |i| {
                    crate::tui::ui_tool::terminal::text(&pane.lock().ofs_buf, i, self.mode)
                }))
            }
            Content::Report { .. } => {
                let markdown = snapshot.report.as_deref().unwrap_or_default();
                let lines: Vec<&str> = markdown.lines().collect();
                Ok(page(
                    lines.len(),
                    Some(self.offset.unwrap_or(1)),
                    self.limit,
                    |i| lines[i].to_string(),
                ))
            }
            Content::Other {
                description,
                elsewhere,
            } => Err(format!("{} shows {description}: {elsewhere}", shown.id)),
        }
    }

    fn grep(&self, snapshot: &Snapshot) -> Result<String, String> {
        let regex = self
            .pattern
            .as_ref()
            .ok_or("missing string argument `pattern`")?;
        let terminals = snapshot
            .windows
            .iter()
            .filter_map(|shown| match &shown.content {
                Content::Terminal { pane, .. } => Some((shown.id.as_str(), pane)),
                Content::Report { .. } | Content::Other { .. } => None,
            });
        let targets: Vec<_> = match &self.window {
            Some(id) => {
                find(snapshot, id)?;
                let named: Vec<_> = terminals.filter(|(shown, _)| shown == id).collect();
                if named.is_empty() {
                    return Err(format!("{id} is not a terminal: grep searches terminals"));
                }
                named
            }
            None => terminals.collect(),
        };
        if targets.is_empty() {
            return Ok("no terminal is open\n".to_string());
        }
        let mut out = String::new();
        let mut found = 0;
        for (id, pane) in targets {
            let hits = crate::tui::ui_tool::terminal::search(
                pane,
                regex,
                crate::agent::ui_tool::GREP_MAX_MATCHES - found,
            );
            found += hits.lines.len();
            out.push_str(&self.matches(id, pane, &hits.lines));
            if hits.more {
                out.push_str("[more matches not shown; narrow the search]\n");
                return Ok(out);
            }
        }
        if found == 0 {
            return Ok("no matches\n".to_string());
        }
        Ok(out)
    }

    /// The matching lines of one terminal as `id:line: text`, with their context lines as
    /// `id-line- text` and `--` between groups that do not touch.
    fn matches(
        &self,
        id: &str,
        pane: &parking_lot::Mutex<crate::tui::panes::terminal::state::TerminalPane>,
        hits: &[usize],
    ) -> String {
        let total = crate::tui::ui_tool::terminal::line_count(&pane.lock().ofs_buf);
        let mut out = String::new();
        let mut next = 0;
        for (n, &hit) in hits.iter().enumerate() {
            let start = hit.saturating_sub(self.context).max(next);
            if n > 0 && self.context > 0 && start > next {
                out.push_str("--\n");
            }
            let end = (hit + self.context + 1).min(total.max(hit + 1));
            let end = match hits.get(n + 1) {
                Some(&following) => end.min(following),
                None => end,
            };
            for i in start..end {
                use crate::tui::ui_tool::terminal::Mode;
                let line: String =
                    crate::tui::ui_tool::terminal::text(&pane.lock().ofs_buf, i, Mode::Plain)
                        .chars()
                        .take(crate::agent::ui_tool::GREP_MAX_LINE_CHARS)
                        .collect();
                let mark = if i == hit { ':' } else { '-' };
                out.push_str(&format!("{id}{mark}{}{mark} {line}\n", i + 1));
            }
            next = end;
        }
        out
    }
}

fn find<'a>(snapshot: &'a Snapshot, id: &str) -> Result<&'a Shown, String> {
    snapshot
        .windows
        .iter()
        .find(|shown| shown.id == id)
        .ok_or_else(|| format!("no window {id} is open: `windows` lists them"))
}

/// Lines `offset..` of `total`, or the last ones when `offset` is `None`, numbered from 1
/// and within the tool's caps, with a last line saying where the rest is.
fn page(
    total: usize,
    offset: Option<usize>,
    limit: Option<usize>,
    line: impl Fn(usize) -> String,
) -> String {
    let limit = limit
        .unwrap_or(crate::agent::ui_tool::READ_DEFAULT_LINES)
        .clamp(1, crate::agent::ui_tool::READ_MAX_LINES);
    if total == 0 {
        return "[no lines]\n".to_string();
    }
    // A row longer than the cap is cut, or the first row alone would exceed it.
    let numbered = |i: usize| {
        let text = line(i);
        let cap = crate::agent::ui_tool::READ_MAX_BYTES;
        let text = match text.len() > cap {
            true => format!(
                "{} [cut at {cap} bytes]",
                &text[..text.floor_char_boundary(cap)]
            ),
            false => text,
        };
        format!("{}\t{text}\n", i + 1)
    };
    match offset {
        Some(offset) => {
            let first = offset.max(1) - 1;
            if first >= total {
                return format!("[{total} lines; offset {} is past the end]\n", first + 1);
            }
            let mut out = String::new();
            let mut end = first;
            for i in first..(first + limit).min(total) {
                let row = numbered(i);
                if !out.is_empty() && out.len() + row.len() > crate::agent::ui_tool::READ_MAX_BYTES
                {
                    break;
                }
                out.push_str(&row);
                end = i + 1;
            }
            if end < total {
                out.push_str(&format!(
                    "[lines {}-{end} of {total}; use offset {} to read more]\n",
                    first + 1,
                    end + 1
                ));
            }
            out
        }
        None => {
            let mut rows: Vec<String> = Vec::new();
            let mut size = 0;
            for i in (total.saturating_sub(limit)..total).rev() {
                let row = numbered(i);
                if !rows.is_empty() && size + row.len() > crate::agent::ui_tool::READ_MAX_BYTES {
                    break;
                }
                size += row.len();
                rows.push(row);
            }
            let first = total - rows.len();
            let mut out = String::new();
            if first > 0 {
                out.push_str(&format!(
                    "[lines {}-{total} of {total}; earlier lines need an offset]\n",
                    first + 1
                ));
            }
            for row in rows.iter().rev() {
                out.push_str(row);
            }
            out
        }
    }
}

fn windows(snapshot: &Snapshot) -> String {
    let mut out = String::new();
    if snapshot.windows.is_empty() {
        out.push_str("No window is open.\n");
    } else {
        out.push_str("Windows in stack order:\n");
    }
    for shown in &snapshot.windows {
        let flags = match (shown.visible, shown.focused) {
            (true, true) => " (visible, focused)",
            (true, false) => " (visible)",
            (false, true) => " (focused, off screen)",
            (false, false) => "",
        };
        let description = match &shown.content {
            Content::Terminal { pane, grabbed } => {
                crate::tui::ui_tool::terminal::describe(&pane.lock(), *grabbed)
            }
            Content::Report { title, lines } => format!("report {title:?}, {lines} lines"),
            Content::Other { description, .. } => description.clone(),
        };
        out.push_str(&format!("- {}{flags}: {description}\n", shown.id));
    }
    if let Some(modal) = snapshot.modal {
        out.push_str(&format!("Open over the windows: the {modal} modal.\n"));
    }
    out.push_str(
        &snapshot
            .selection
            .as_ref()
            .map_or_else(String::new, selection_line),
    );
    out
}

fn selection_line(selection: &Selection) -> String {
    match selected_text(&selection.text) {
        Some(text) => format!("Selection being dragged in {}:\n{text}\n", selection.window),
        None => format!("Selection being dragged in {}, empty.\n", selection.window),
    }
}

/// The selected text, read here when a terminal holds it, and cut at the tool's cap.
fn selected_text(text: &SelectedText) -> Option<String> {
    let text = match text {
        SelectedText::Copied(text) => text.clone(),
        SelectedText::Terminal { pane, start, end } => {
            crate::tui::panes::terminal::extract_terminal_text(&pane.lock(), *start, *end)
        }
    };
    let cap = crate::agent::ui_tool::SELECTION_MAX_BYTES;
    text.map(|text| match text.len() > cap {
        true => format!(
            "{}\n[selection cut at {cap} bytes]",
            &text[..text.floor_char_boundary(cap)]
        ),
        false => text,
    })
}

/// What the screen shows, taken on the main loop: nothing here reads a terminal's text.
pub(crate) fn snapshot(
    state: &crate::tui::state::AppState,
    window: Option<&str>,
    node: &crate::conversation::NodeId,
) -> Snapshot {
    use crate::tui::pane_manager::Window;
    let lineage = state.conversations.read().lineage(node);
    let manager = &state.pane_manager;
    let focused = manager.focused_window();
    let mut report = None;
    let windows = manager
        .window_stack
        .iter()
        .map(|&shown| {
            let id = window_id(state, shown);
            let content = content(state, shown, focused == Some(shown), &lineage);
            match shown {
                Window::Report(report_id) if window == Some(id.as_str()) => {
                    report = state.reports.get(&report_id).map(|r| r.markdown.clone());
                }
                _ => {}
            }
            Shown {
                visible: manager.visible().iter().any(|slot| slot.window == shown),
                focused: focused == Some(shown),
                id,
                content,
            }
        })
        .collect();
    Snapshot {
        windows,
        modal: state.modal.as_ref().map(crate::tui::modal::Modal::title),
        selection: selection(state),
        report,
    }
}

fn window_id(
    state: &crate::tui::state::AppState,
    window: crate::tui::pane_manager::Window,
) -> String {
    use crate::tui::pane_manager::Window;
    match window {
        Window::FilePreview(key) => format!("file:{}", file_path(state, key)),
        Window::Terminal(id) => format!("terminal:{id}"),
        Window::GitLog(id) => format!("log:{id}"),
        Window::CommitDiff(target) => target.label().replacen(' ', ":", 1),
        Window::Discussion(id) => format!("discussion:{id}"),
        Window::Report(id) => format!("report:{id}"),
        Window::Todo(id) => format!("todo:{id}"),
    }
}

fn file_path(state: &crate::tui::state::AppState, key: crate::loader::FileKey) -> String {
    let files = state.files.load();
    match files.get(key.0) {
        Some(file) => file
            .path
            .strip_prefix(&state.root)
            .unwrap_or(&file.path)
            .to_string(),
        None => format!("#{}", key.0),
    }
}

fn content(
    state: &crate::tui::state::AppState,
    window: crate::tui::pane_manager::Window,
    focused: bool,
    lineage: &[crate::conversation::NodeId],
) -> Content {
    use crate::tui::pane_manager::Window;
    let other = |description: String, elsewhere: &str| Content::Other {
        description,
        elsewhere: elsewhere.to_string(),
    };
    match window {
        Window::Terminal(id) => match state.terminal_panes.get(&id) {
            Some(pane) => Content::Terminal {
                pane: Arc::clone(pane),
                grabbed: focused && state.terminal_grabbed,
            },
            None => other(
                "a terminal not started yet".to_string(),
                "it has no text until it starts",
            ),
        },
        Window::Report(id) => match state.reports.get(&id) {
            Some(report) => Content::Report {
                title: report.title.clone(),
                lines: report.markdown.lines().count(),
            },
            None => other("an empty report".to_string(), "it has no text"),
        },
        Window::FilePreview(key) => other(
            file_description(state, key),
            "read the file with the `read` tool",
        ),
        Window::GitLog(id) => other(
            log_description(state, id),
            "run `git log` or `git show` with the shell",
        ),
        Window::CommitDiff(target) => other(
            diff_description(state, target),
            &format!("run `{}` with the shell", diff_command(state, target)),
        ),
        Window::Discussion(id) => other(
            discussion_description(state, id, lineage),
            "read the node with the `conversation` tool",
        ),
        Window::Todo(id) => other(
            match state.todo_windows.get(&id) {
                Some(window) => {
                    let todo = &window.todo;
                    match state.todos.read().item(todo) {
                        Some(item) => format!("todo item {} {:?}", todo.as_str(), item.title),
                        None => format!("todo item {}, no longer in the list", todo.as_str()),
                    }
                }
                None => "a todo item".to_string(),
            },
            "read the item with the `todo` tool",
        ),
    }
}

fn file_description(state: &crate::tui::state::AppState, key: crate::loader::FileKey) -> String {
    use crate::tui::pane_manager::Window;
    let path = file_path(state, key);
    let files = state.files.load();
    let Some(file) = files.get(key.0) else {
        return format!("file {path}");
    };
    let total = file.data.read().line_starts.len();
    if state.shows_markdown(key) {
        return format!("file {path}, {total} lines, rendered as markdown");
    }
    let top = state.pane_manager.scroll(&Window::FilePreview(key)).offset + 1;
    format!("file {path}, {total} lines, line {top} at the top")
}

fn log_description(state: &crate::tui::state::AppState, id: usize) -> String {
    use crate::tui::panes::git_log::state::LogSource;
    let Some(log) = state.git_logs.get(&id) else {
        return "a git log".to_string();
    };
    let mut out = match &log.source {
        LogSource::Head => "git log of HEAD".to_string(),
        LogSource::Branch(branch) => format!("git log of {branch}"),
        LogSource::Commit(commit) => format!("git log from {commit}"),
    };
    if log.filtered.is_some() {
        out.push_str(&format!(", filtered by {:?}", log.query.text()));
    }
    let selected = crate::tui::panes::git_log::list::selected_commit(log);
    let summary = crate::tui::panes::git_log::list::selected_summary(log);
    match (selected, summary) {
        (Some(commit), Some(summary)) => out.push_str(&format!(
            ", commit {} selected: {summary}",
            crate::git::short_id(&commit)
        )),
        (Some(commit), None) => out.push_str(&format!(
            ", commit {} selected",
            crate::git::short_id(&commit)
        )),
        (None, _) => {}
    }
    out
}

fn diff_command(
    state: &crate::tui::state::AppState,
    target: crate::git::diff::DiffTarget,
) -> String {
    use crate::git::diff::DiffTarget;
    let full = |id: [u8; 20]| hex::encode(id);
    match target {
        DiffTarget::Range {
            first,
            last,
            reversed,
        } => {
            let reverse = if reversed { "-R " } else { "" };
            if first == last {
                format!("git show {reverse}{}", full(last))
            } else {
                let base = state
                    .repo
                    .as_ref()
                    .and_then(|repo| crate::git::diff::base_revision(repo, first).ok())
                    .unwrap_or_else(|| format!("{}^", full(first)));
                format!("git diff {reverse}{base} {}", full(last))
            }
        }
        DiffTarget::Compare { from, to } => format!("git diff {} {}", full(from), full(to)),
    }
}

fn diff_description(
    state: &crate::tui::state::AppState,
    target: crate::git::diff::DiffTarget,
) -> String {
    use crate::git::diff::DiffTarget;
    use crate::tui::pane_manager::Window;
    use crate::tui::state::CommitLoad;
    let mut out = match target {
        DiffTarget::Range { first, last, .. } if first == last => {
            let label = target.label();
            match state.commit_headers.get(last) {
                Some(CommitLoad::Ready(header)) => match header.message.lines().next() {
                    Some(subject) => format!("diff of {label} {subject:?}"),
                    None => format!("diff of {label}"),
                },
                Some(CommitLoad::Loading | CommitLoad::Failed(_)) | None => {
                    format!("diff of {label}")
                }
            }
        }
        DiffTarget::Range { .. } | DiffTarget::Compare { .. } => target.label(),
    };
    if let DiffTarget::Range { reversed: true, .. } = target {
        out.push_str(", reversed");
    }
    let scroll = state
        .pane_manager
        .scroll(&Window::CommitDiff(target))
        .offset;
    let file = match (
        state.commit_diffs.get(target),
        state.diff_views.get(&target),
    ) {
        (Some(CommitLoad::Ready(diff)), Some(view)) => {
            crate::tui::panes::diff_view::file_at(view.rows(), scroll)
                .and_then(|file| diff.files.get(file))
        }
        (Some(CommitLoad::Loading | CommitLoad::Failed(_)) | None, _) | (_, None) => None,
    };
    if let Some(file) = file {
        out.push_str(&format!(", at file {}", file.path));
    }
    out
}

/// `lineage` runs from the root to the asking turn's node; the marks are the `conversation`
/// tool's, so the agent can tie the two answers together.
fn discussion_description(
    state: &crate::tui::state::AppState,
    id: usize,
    lineage: &[crate::conversation::NodeId],
) -> String {
    let Some(node) = state.discussions.get(&id).and_then(|d| d.node.as_ref()) else {
        return "a new conversation, not sent yet".to_string();
    };
    let tree = state.conversations.read();
    let title = tree
        .node(node)
        .map_or("(unknown node)", crate::conversation::Node::display_title);
    let mut out = format!("conversation node {} {title:?}", node.as_str());
    if state.running_turns.contains_key(node) {
        out.push_str(", turn running");
    }
    match lineage.split_last() {
        Some((asking, _)) if asking == node => out.push_str(" <- this turn"),
        Some((_, ancestors)) if ancestors.contains(node) => out.push_str(" <- your branch"),
        _ => {}
    }
    out
}

/// The window a selection is being dragged in, and its text. A drag copies its text and
/// clears the selection when the button is released, so there is one only mid-drag.
fn selection(state: &crate::tui::state::AppState) -> Option<Selection> {
    use crate::tui::pane_manager::Window;
    use crate::tui::selection::SelPoint;
    let selection = state.text_selection.as_ref()?;
    let window = window_id(state, selection.window);
    let text = match (selection.window, selection.start, selection.end) {
        (
            Window::Terminal(id),
            start @ SelPoint::Terminal { .. },
            end @ SelPoint::Terminal { .. },
        ) => match state.terminal_panes.get(&id) {
            Some(pane) => SelectedText::Terminal {
                pane: Arc::clone(pane),
                start,
                end,
            },
            None => SelectedText::Copied(None),
        },
        _ => SelectedText::Copied(crate::tui::selection::text_of(state, selection)),
    };
    Some(Selection { window, text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pane_manager::Side;
    #[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
    use r3bl_tui::*;

    fn terminal(
        bytes: &str,
    ) -> Arc<parking_lot::Mutex<crate::tui::panes::terminal::state::TerminalPane>> {
        use crate::tui::panes::terminal::state::TerminalPane;
        let (mut pane, _rx) = TerminalPane::for_test(vp_width(30) + vp_height(3));
        let _unused = pane.ofs_buf.apply_ansi_bytes(bytes);
        pane.cwd = camino::Utf8PathBuf::from("/repo");
        Arc::new(parking_lot::Mutex::new(pane))
    }

    /// A state with two terminals, a report and a todo window, the first terminal focused.
    fn state() -> crate::tui::state::AppState {
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::report_pane::ReportState;
        use crate::tui::panes::todo::state::TodoWindowState;
        use crate::tui::state::AppState;
        let mut state = AppState::blank_for_test();
        state
            .terminal_panes
            .insert(1, terminal("cargo build\r\nerror: boom\r\nwarning: meh"));
        state.terminal_panes.insert(
            2,
            terminal("one\r\nerror: two\r\nthree\r\nfour\r\nerror: five"),
        );
        state.reports.insert(
            3,
            ReportState {
                title: "Notes".to_string(),
                markdown: "# Notes\n\nfirst\nsecond\n".to_string(),
                cache: None,
                revision: 0,
            },
        );
        state.todo_windows.insert(
            4,
            TodoWindowState::new(crate::todo::TodoId::new("todo-2026-12-09-10-00")),
        );
        for window in [
            Window::Todo(4),
            Window::Report(3),
            Window::Terminal(2),
            Window::Terminal(1),
        ] {
            state.pane_manager.push_window(window, Side::After);
        }
        state.pane_manager.set_focus(Window::Terminal(1));
        state.terminal_grabbed = true;
        state.pane_manager.relayout(vp_width(200) + vp_height(40));
        state
    }

    fn ask(
        state: &crate::tui::state::AppState,
        arguments: serde_json::Value,
    ) -> Result<String, String> {
        let request = Request::parse(&arguments)?;
        let asking = crate::conversation::NodeId::new("asking");
        let snapshot = snapshot(state, request.window.as_deref(), &asking);
        request.answer(&snapshot)
    }

    #[test]
    fn windows_lists_the_stack_with_what_each_window_shows() {
        let state = state();
        let listed = ask(&state, serde_json::json!({"action": "windows"})).unwrap();
        let lines: Vec<&str> = listed.lines().collect();
        assert_eq!(lines[0], "Windows in stack order:");
        let order: Vec<&str> = lines[1..]
            .iter()
            .map(|line| line.split([' ', ':']).nth(1).unwrap())
            .collect();
        let ids: Vec<String> = state
            .pane_manager
            .window_stack
            .iter()
            .map(|&window| window_id(&state, window))
            .collect();
        assert_eq!(
            order,
            ids.iter()
                .map(|id| id.split(':').next().unwrap())
                .collect::<Vec<_>>()
        );
        let line_of = |id: &str| {
            *lines
                .iter()
                .find(|line| line.starts_with(&format!("- {id}")))
                .unwrap()
        };
        let first = line_of("terminal:1");
        assert!(first.contains("(visible, focused)"), "{first}");
        assert!(first.contains("terminal in /repo"), "{first}");
        assert!(first.contains("3 lines"), "{first}");
        assert!(first.ends_with("keyboard grabbed"), "{first}");
        assert!(!line_of("terminal:2").contains("grabbed"));
        assert!(line_of("report:3").ends_with(": report \"Notes\", 4 lines"));
        assert!(
            line_of("todo:4").contains("todo item todo-2026-12-09-10-00"),
            "{listed}"
        );
    }

    #[test]
    fn a_diff_is_listed_by_its_commits_with_the_git_command_that_shows_it() {
        use crate::git::diff::DiffTarget;
        use crate::tui::pane_manager::{Side, Window};
        let commit = DiffTarget::commit([1u8; 20]);
        let range = DiffTarget::Range {
            first: [1u8; 20],
            last: [2u8; 20],
            reversed: false,
        };
        let compare = DiffTarget::Compare {
            from: [1u8; 20],
            to: [2u8; 20],
        };
        let (one, two) = ("01".repeat(20), "02".repeat(20));
        let cases = [
            (
                commit,
                "commit:01010101",
                "diff of commit 01010101",
                format!("git show {one}"),
            ),
            (
                commit.reversed(),
                "commit:01010101",
                "diff of commit 01010101, reversed",
                format!("git show -R {one}"),
            ),
            (
                range,
                "diff:01010101^..02020202",
                "diff 01010101^..02020202",
                format!("git diff {one}^ {two}"),
            ),
            (
                range.reversed(),
                "diff:01010101^..02020202",
                "diff 01010101^..02020202, reversed",
                format!("git diff -R {one}^ {two}"),
            ),
            (
                compare,
                "diff:01010101..02020202",
                "diff 01010101..02020202",
                format!("git diff {one} {two}"),
            ),
        ];
        for (target, id, description, command) in cases {
            let mut state = state();
            state
                .pane_manager
                .push_window(Window::CommitDiff(target), Side::After);
            let listed = ask(&state, serde_json::json!({"action": "windows"})).unwrap();
            let line = listed.lines().find(|line| line.contains(id)).unwrap();
            assert!(line.ends_with(&format!(": {description}")), "{line}");
            let refused = ask(&state, serde_json::json!({"action": "read", "window": id}));
            let refused = refused.unwrap_err();
            assert!(refused.contains(&format!("`{command}`")), "{refused}");
        }
    }

    #[test]
    fn the_git_command_of_a_range_down_to_the_root_commit_runs() {
        use crate::git::diff::DiffTarget;
        use crate::util::test_support::{commit, git};
        let (_tmp, root) = crate::util::test_support::temp_repo();
        let id = |hex_id: String| <[u8; 20]>::try_from(hex::decode(hex_id).unwrap()).unwrap();
        let first = id(commit(&root, "a", "x\n", "root"));
        let last = id(commit(&root, "b", "y\n", "next"));
        let mut state = state();
        state.repo = Some(gix::ThreadSafeRepository::open(root.as_std_path()).unwrap());
        let range = DiffTarget::Range {
            first,
            last,
            reversed: false,
        };
        for (target, status) in [(range, "new file"), (range.reversed(), "deleted file")] {
            let command = diff_command(&state, target);
            let args: Vec<&str> = command.split(' ').skip(1).collect();
            let shown = git(&root, &args);
            assert_eq!(shown.matches(status).count(), 2, "{command}: {shown}");
        }
    }

    #[test]
    fn windows_names_an_open_modal_and_a_selection_being_dragged() {
        use crate::tui::modal::Modal;
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::{SelPoint, TextSelection};
        let mut state = state();
        state.modal = Some(Modal::ConversationTree);
        state.text_selection = Some(TextSelection {
            window: Window::Report(3),
            start: SelPoint::Markdown { offset: 10 },
            end: SelPoint::Markdown { offset: 2 },
            click_anchor: None,
            click_word: None,
        });
        let listed = ask(&state, serde_json::json!({"action": "windows"})).unwrap();
        assert!(
            listed.contains("Open over the windows: the Conversations modal.\n"),
            "{listed}"
        );
        assert!(
            listed.ends_with("Selection being dragged in report:3:\nNotes\n\nf\n"),
            "{listed}"
        );
    }

    #[test]
    fn the_discussion_of_the_asking_turn_and_of_its_ancestors_are_marked() {
        use crate::conversation::{ConversationTree, metadata};
        use crate::tui::pane_manager::Window;
        use crate::tui::panes::discussion::state::DiscussionState;
        let (_tmp, root) = crate::util::test_support::temp_root();
        let mut tree = ConversationTree::load(&root);
        let mut create = |parent, now| {
            tree.create_node(parent, now, metadata::Metadata::default(), "p", None)
                .unwrap()
        };
        let parent = create(None, 0);
        let asking = create(Some(&parent), 1);
        let unrelated = create(None, 2);
        let mut state = crate::tui::state::AppState::blank_for_test();
        *state.conversations.write() = tree;
        for (id, node) in [(1, &asking), (2, &parent), (3, &unrelated)] {
            state.discussions.insert(
                id,
                DiscussionState {
                    node: Some(node.clone()),
                    ..Default::default()
                },
            );
            state
                .pane_manager
                .push_window(Window::Discussion(id), Side::After);
        }
        let request = Request::parse(&serde_json::json!({"action": "windows"})).unwrap();
        let listed = request.answer(&snapshot(&state, None, &asking)).unwrap();
        let line_of = |id: &str| {
            listed
                .lines()
                .find(|line| line.starts_with(&format!("- {id}")))
                .unwrap()
        };
        assert!(
            line_of("discussion:1").ends_with(" <- this turn"),
            "{listed}"
        );
        assert!(
            line_of("discussion:2").ends_with(" <- your branch"),
            "{listed}"
        );
        assert!(!line_of("discussion:3").contains(" <- "), "{listed}");
    }

    #[test]
    fn windows_says_so_when_nothing_is_open() {
        let state = crate::tui::state::AppState::blank_for_test();
        let listed = ask(&state, serde_json::json!({"action": "windows"})).unwrap();
        assert_eq!(listed, "No window is open.\n");
    }

    #[test]
    fn a_terminal_reads_as_its_screen_or_as_numbered_lines() {
        let state = state();
        let screen = ask(
            &state,
            serde_json::json!({"action": "read", "window": "terminal:2"}),
        )
        .unwrap();
        assert_eq!(
            screen,
            "[screen: lines 3-5 of 5]\n3\tthree\n4\tfour\n5\terror: five\n"
        );
        let last = ask(
            &state,
            serde_json::json!({"action": "read", "window": "terminal:2", "view": "lines", "limit": 2}),
        )
        .unwrap();
        assert_eq!(
            last,
            "[lines 4-5 of 5; earlier lines need an offset]\n4\tfour\n5\terror: five\n"
        );
        let from = ask(
            &state,
            serde_json::json!({"action": "read", "window": "terminal:2", "view": "lines", "offset": 1, "limit": 2}),
        )
        .unwrap();
        assert_eq!(
            from,
            "1\tone\n2\terror: two\n[lines 1-2 of 5; use offset 3 to read more]\n"
        );
    }

    #[test]
    fn a_report_reads_as_its_markdown() {
        let state = state();
        let read = ask(
            &state,
            serde_json::json!({"action": "read", "window": "report:3"}),
        )
        .unwrap();
        assert_eq!(read, "1\t# Notes\n2\t\n3\tfirst\n4\tsecond\n");
    }

    #[test]
    fn a_window_another_tool_reads_is_refused_with_that_tool() {
        let state = state();
        let refused = ask(
            &state,
            serde_json::json!({"action": "read", "window": "todo:4"}),
        )
        .unwrap_err();
        assert!(refused.contains("`todo` tool"), "{refused}");
        let missing = ask(
            &state,
            serde_json::json!({"action": "read", "window": "terminal:9"}),
        )
        .unwrap_err();
        assert!(missing.contains("no window terminal:9"), "{missing}");
        let not_terminal = ask(
            &state,
            serde_json::json!({"action": "grep", "window": "report:3", "pattern": "x"}),
        )
        .unwrap_err();
        assert!(not_terminal.contains("not a terminal"), "{not_terminal}");
    }

    #[test]
    fn bad_arguments_are_refused_before_the_main_loop_is_asked() {
        for (arguments, error) in [
            (serde_json::json!({}), "missing string argument `action`"),
            (
                serde_json::json!({"action": "look"}),
                "unknown action: look",
            ),
            (
                serde_json::json!({"action": "read"}),
                "`read` needs a `window`",
            ),
            (
                serde_json::json!({"action": "grep"}),
                "missing string argument `pattern`",
            ),
            (
                serde_json::json!({"action": "grep", "pattern": "("}),
                "regex parse error",
            ),
            (
                serde_json::json!({"action": "read", "window": "terminal:1", "mode": "raw"}),
                "unknown mode: raw",
            ),
        ] {
            let refused = Request::parse(&arguments).err().unwrap();
            assert!(refused.contains(error), "{arguments}: {refused}");
        }
    }

    #[test]
    fn grep_searches_every_terminal_in_stack_order_with_context_lines() {
        let state = state();
        let found = ask(
            &state,
            serde_json::json!({"action": "grep", "pattern": "^error"}),
        )
        .unwrap();
        assert_eq!(
            found,
            "terminal:1:2: error: boom\nterminal:2:2: error: two\nterminal:2:5: error: five\n"
        );
        let around = ask(
            &state,
            serde_json::json!({"action": "grep", "window": "terminal:2", "pattern": "^error", "context": 1}),
        )
        .unwrap();
        assert_eq!(
            around,
            "terminal:2-1- one\nterminal:2:2: error: two\nterminal:2-3- three\n\
             terminal:2-4- four\nterminal:2:5: error: five\n"
        );
        let apart = ask(
            &state,
            serde_json::json!({"action": "grep", "window": "terminal:2", "pattern": "^(one|four)$"}),
        )
        .unwrap();
        assert_eq!(apart, "terminal:2:1: one\nterminal:2:4: four\n");
        let separated = ask(
            &state,
            serde_json::json!({"action": "grep", "window": "terminal:2", "pattern": "^(one|error: five)$", "context": 1}),
        )
        .unwrap();
        assert_eq!(
            separated,
            "terminal:2:1: one\nterminal:2-2- error: two\n--\nterminal:2-4- four\nterminal:2:5: error: five\n"
        );
        let touching = ask(
            &state,
            serde_json::json!({"action": "grep", "window": "terminal:2", "pattern": "^(one|error: two)$", "context": 2}),
        )
        .unwrap();
        assert_eq!(
            touching,
            "terminal:2:1: one\nterminal:2:2: error: two\nterminal:2-3- three\nterminal:2-4- four\n"
        );
        let none = ask(
            &state,
            serde_json::json!({"action": "grep", "pattern": "nothing"}),
        )
        .unwrap();
        assert_eq!(none, "no matches\n");
    }

    #[test]
    fn a_page_from_the_end_keeps_the_last_lines_within_the_byte_cap() {
        let line = "x".repeat(1000);
        let paged = page(100, None, Some(2000), |_| line.clone());
        let rows: Vec<&str> = paged.lines().collect();
        assert!(rows[0].starts_with("[lines 72-100 of 100;"), "{}", rows[0]);
        assert!(rows.last().unwrap().starts_with("100\t"));
        assert!(paged.len() <= crate::agent::ui_tool::READ_MAX_BYTES + 100);
        assert_eq!(page(0, None, None, |_| String::new()), "[no lines]\n");
        assert_eq!(
            page(3, Some(9), None, |_| String::new()),
            "[3 lines; offset 9 is past the end]\n"
        );
    }

    #[test]
    fn a_row_longer_than_the_byte_cap_is_cut_so_the_cap_holds() {
        let long = "x".repeat(crate::agent::ui_tool::READ_MAX_BYTES * 2);
        let paged = page(1, Some(1), None, |_| long.clone());
        assert!(paged.contains("[cut at 30000 bytes]"), "{}", paged.len());
        assert!(paged.len() <= crate::agent::ui_tool::READ_MAX_BYTES + 100);
    }

    #[test]
    fn grep_says_matches_are_left_out_only_when_some_are() {
        use crate::tui::pane_manager::Window;
        let rows = |count: usize| {
            (1..=count)
                .map(|n| format!("row {n}"))
                .collect::<Vec<_>>()
                .join("\r\n")
        };
        for (count, left_out) in [(200, false), (201, true)] {
            let mut state = crate::tui::state::AppState::blank_for_test();
            state.terminal_panes.insert(5, terminal(&rows(count)));
            state
                .pane_manager
                .push_window(Window::Terminal(5), Side::After);
            let found = ask(
                &state,
                serde_json::json!({"action": "grep", "pattern": "^row"}),
            )
            .unwrap();
            let shown = found
                .lines()
                .filter(|l| l.starts_with("terminal:5:"))
                .count();
            assert_eq!(shown, 200, "{count}");
            assert_eq!(
                found.contains("[more matches not shown"),
                left_out,
                "{count}"
            );
        }
    }

    #[test]
    fn a_selection_in_a_terminal_is_read_when_the_answer_is_formatted() {
        use crate::tui::pane_manager::Window;
        use crate::tui::selection::{SelPoint, TextSelection};
        let mut state = state();
        state.text_selection = Some(TextSelection {
            window: Window::Terminal(1),
            start: SelPoint::Terminal {
                viewport_row: 1,
                col: 0,
            },
            end: SelPoint::Terminal {
                viewport_row: 1,
                col: 11,
            },
            click_anchor: None,
            click_word: None,
        });
        let listed = ask(&state, serde_json::json!({"action": "windows"})).unwrap();
        assert!(
            listed.contains("Selection being dragged in terminal:1:\nerror: boom\n"),
            "{listed}"
        );
    }
}
