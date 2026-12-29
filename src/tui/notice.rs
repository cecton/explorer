//! A message a pane's title bar shows for a while, in place of what it usually shows.

/// How long a notice stays up.
pub(crate) const SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(3);

#[derive(Clone, Debug)]
pub struct Notice {
    pub text: String,
    pub at: std::time::Instant,
}

impl Notice {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            at: std::time::Instant::now(),
        }
    }

    /// The text, while it is fresh.
    pub fn live(&self) -> Option<&str> {
        (self.at.elapsed() < SHOWN_FOR).then_some(self.text.as_str())
    }
}

/// Asks for a frame `after` from now: the 1 s tick repaints only on change, so nothing else
/// would take an expired notice or flash off the screen.
pub(crate) fn redraw_after(main_tx: &crate::signal::MainTx, after: std::time::Duration) {
    use crate::signal::AppSignal;
    let main_tx = main_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        crate::signal::try_send(&main_tx, AppSignal::Redraw);
    });
}
