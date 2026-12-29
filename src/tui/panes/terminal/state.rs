//! A terminal pane's state: the pty, its process and its screen, shared with the reader thread.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;
use std::fmt::{Debug, Formatter};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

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
