//! Copying text to the system clipboard.
//!
//! Every copy in Explorer goes through [`copy`], so that a test never touches the real
//! clipboard: `SystemClipboard` on X11 forks a process that keeps the selection alive
//! after the copy, and a fork inside a test binary inherits the runner's output pipe and
//! holds it open, which makes `cargo test` wait for the test run to end forever.
//!
//! Under `cfg(test)` a copy is recorded instead, and [`last`] reads it back.

/// Puts `text` on the system clipboard, or records it when testing.
#[cfg(not(test))]
pub(crate) fn copy(text: impl Into<String>) {
    let mut clipboard = r3bl_tui::SystemClipboard;
    if let Err(error) =
        r3bl_tui::ClipboardService::try_to_put_content_into_clipboard(&mut clipboard, text.into())
    {
        tracing::warn!(%error, "text not copied to the clipboard");
    }
}

#[cfg(test)]
std::thread_local! {
    /// What this test thread last copied. A copy is made on the thread that handles the
    /// event, and a test reads it back on the thread that ran the handler.
    static COPIED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Puts `text` on the system clipboard, or records it when testing.
#[cfg(test)]
pub(crate) fn copy(text: impl Into<String>) {
    COPIED.with(|copied| *copied.borrow_mut() = Some(text.into()));
}

/// What the running test last copied, taken so that each read sees a fresh copy.
#[cfg(test)]
pub(crate) fn last() -> Option<String> {
    COPIED.with(|copied| copied.borrow_mut().take())
}
