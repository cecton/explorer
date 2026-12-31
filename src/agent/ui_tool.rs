//! The `ui` tool: what the Explorer window that started the turn shows, so the user can say
//! "look at my terminal" and the agent can.
//!
//! The answer comes from the TUI's main loop, which this layer may not name: the TUI fills
//! `UiHandle::query` when it starts a turn, and the call reaches it through the turn's socket
//! (see `privileged`). Without that callback, as in a plain `mcp-serve`, there is no window
//! to read and the call is refused.

use std::sync::Arc;

/// Lines `read` returns by default.
pub const READ_DEFAULT_LINES: usize = 200;
/// Lines `read` returns at most.
pub const READ_MAX_LINES: usize = 2000;
/// Bytes `read` returns at most.
pub const READ_MAX_BYTES: usize = 30_000;
/// Matches `grep` returns at most.
pub const GREP_MAX_MATCHES: usize = 200;
/// Characters of a line `grep` shows.
pub const GREP_MAX_LINE_CHARS: usize = 300;
/// Context lines `grep` shows at most on each side of a match.
pub const GREP_MAX_CONTEXT: usize = 10;
/// Bytes of the selected text `windows` shows.
pub const SELECTION_MAX_BYTES: usize = 10_000;

pub type Answer = std::pin::Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;

/// How a run asks the window that started it; `None` outside one.
#[derive(Clone, Default)]
pub struct UiHandle {
    pub query: Option<Arc<dyn Fn(serde_json::Value) -> Answer + Send + Sync>>,
}

pub fn spec() -> crate::agent::llm::ToolSpec {
    crate::agent::llm::ToolSpec {
        name: "ui".into(),
        description: format!(
            "Read what the user sees in the Explorer window that started this turn: use it \
             when they point at their screen (\"check my terminal\"). The answer is a \
             snapshot taken at the call, and the call fails if Explorer does not answer \
             within 2 seconds. `windows` lists the open windows in stack order \
             with an id (`terminal:3`, `file:<path>`, `log:1`, `commit:<short hash>`, `diff:<a>^..<b>`, `diff:<x>..<y>`, \
             `discussion:2`, `report:1`, `todo:4`), whether each is visible or focused and \
             what it shows (a discussion window showing this turn is marked `<- this turn`, one \
             showing an earlier node of its branch `<- your branch`), plus any open modal and the text selection being dragged (at \
             most {SELECTION_MAX_BYTES} bytes of it). \
             `read` returns a terminal's text: `view` `screen` (default) is what the user \
             sees, scrolled back if they scrolled; `lines` reads scrollback plus screen by \
             line number, the last `limit` lines when `offset` is omitted (default \
             {READ_DEFAULT_LINES}, at most {READ_MAX_LINES} lines and {READ_MAX_BYTES} bytes). \
             `read` also returns a report window's markdown; other windows have their own \
             tools. `grep` searches the text of one terminal, or of every terminal when \
             `window` is omitted, with a regular expression (at most {GREP_MAX_MATCHES} \
             matches, lines cut at {GREP_MAX_LINE_CHARS} characters, up to \
             {GREP_MAX_CONTEXT} context lines); a match across a row the terminal wrapped \
             is missed. `mode` `styled` re-encodes the cells' colors and attributes as SGR \
             escapes, for questions about colors only: it costs far more than `plain`, the \
             default, and other escape sequences are not kept."
        ),
        schema: serde_json::json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["windows", "read", "grep"]},
                "window": {"type": "string", "description": "Window id from `windows`; required for `read`"},
                "view": {"type": "string", "enum": ["screen", "lines"], "description": "For a terminal `read` (default `screen`)"},
                "offset": {"type": "integer", "description": "First line to return, starting at 1, for `view` `lines` or a report"},
                "limit": {"type": "integer", "description": "Maximum number of lines, for `view` `lines` or a report"},
                "mode": {"type": "string", "enum": ["plain", "styled"], "description": "Terminal text with or without SGR escapes (default `plain`)"},
                "pattern": {"type": "string", "description": "Regular expression, for `grep`"},
                "context": {"type": "integer", "description": "Lines shown before and after each match, for `grep` (default 0)"}
            },
            "required": ["action"]
        }),
    }
}

pub async fn run(handle: &UiHandle, arguments: serde_json::Value) -> Result<String, String> {
    match &handle.query {
        Some(query) => query(arguments).await,
        None => Err(
            "no Explorer window to read: the ui tool answers only in a turn that \
                     Explorer started"
                .to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_run_outside_explorer_is_refused() {
        let refused = run(
            &UiHandle::default(),
            serde_json::json!({"action": "windows"}),
        )
        .await;
        assert!(refused.unwrap_err().contains("no Explorer window"));
    }

    #[tokio::test]
    async fn a_run_inside_explorer_asks_the_window() {
        let handle = UiHandle {
            query: Some(Arc::new(|arguments| {
                Box::pin(async move { Ok(format!("asked {arguments}")) })
            })),
        };
        let answer = run(&handle, serde_json::json!({"action": "windows"})).await;
        assert_eq!(answer.unwrap(), r#"asked {"action":"windows"}"#);
    }
}
