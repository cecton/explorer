//! Keeping an item's summary true to its body: the summary model rewrites it whenever the
//! body moved since the last one was written, whoever moved it.

/// Summaries asked of the model at once, so a list of items that never had one does not
/// become a burst of requests.
const IN_FLIGHT_MAX: usize = 4;

impl crate::tui::panes::todo::TodoComponent {
    /// Asks the summary model for every item whose summary is stale.
    pub(crate) fn refresh_summaries(
        state: &mut crate::tui::state::AppState,
        main_tx: &crate::signal::MainTx,
    ) {
        let stale = {
            let store = state.todos.read();
            if !store.is_loaded() {
                return;
            }
            store.stale_summaries()
        };
        for todo in stale {
            if state.todo_summaries.len() >= IN_FLIGHT_MAX {
                break;
            }
            Self::request_summary(state, main_tx, &todo, None);
        }
    }

    /// Starts the model on `todo`'s body, unless a request for it is in flight, no summary
    /// model is configured or the body is blank. `from_title` is the fallback title of an item
    /// the user just wrote, which the model then retitles.
    pub(crate) fn request_summary(
        state: &mut crate::tui::state::AppState,
        main_tx: &crate::signal::MainTx,
        todo: &crate::todo::TodoId,
        from_title: Option<String>,
    ) {
        if state.todo_summaries.contains(todo) {
            return;
        }
        let Some(backend) = state
            .agent
            .summary_model
            .as_ref()
            .and_then(|summary| state.agent.backend(summary))
        else {
            return;
        };
        let body = state.todos.read().body(todo);
        if body.trim().is_empty() {
            return;
        }
        state.todo_summaries.insert(todo.clone());
        let (todo, main_tx) = (todo.clone(), main_tx.clone());
        tokio::spawn(async move {
            let hash = crate::todo::body_hash(&body);
            crate::agent::turn::title::title_todo(
                &todo, from_title, hash, &body, &backend, &main_tx,
            )
            .await;
        });
    }

    /// Takes what the summary model wrote for `todo`. The summary is kept only if the body is
    /// still the one it read; the title only for a new item whose fallback title is still
    /// there, since an agent or the user may have chosen the title of any other.
    pub(crate) fn title_ready(
        state: &mut crate::tui::state::AppState,
        main_tx: &crate::signal::MainTx,
        todo: &crate::todo::TodoId,
        from_title: Option<&str>,
        body_hash: &str,
        answer: Option<&(String, String)>,
    ) {
        use crate::tui::selection::TodoPart;
        state.todo_summaries.remove(todo);
        // A blank summary would be recorded as the current one, and nothing would ask again.
        let Some((title, summary)) = answer.filter(|(_, summary)| !summary.is_empty()) else {
            return;
        };
        let retitled = {
            let mut store = state.todos.write();
            let Some(item) = store.item(todo) else {
                return;
            };
            let retitled =
                from_title.is_some_and(|from| item.title == from && item.summary.is_empty());
            let current = crate::todo::body_hash(&store.body(todo)) == body_hash;
            if current {
                let changes = crate::todo::Changes {
                    title: retitled.then_some(title.as_str()),
                    summary: Some(summary),
                    summary_of: Some(body_hash),
                    silent: true,
                    ..crate::todo::Changes::default()
                };
                if let Err(e) = store.apply(
                    todo,
                    &changes,
                    &crate::todo::Origin::agent(None),
                    crate::util::time::now_secs(),
                ) {
                    tracing::warn!("failed to label {todo}: {e}");
                    return;
                }
            }
            current && retitled
        };
        if retitled {
            Self::drop_highlights(state, todo, TodoPart::Title);
        }
        Self::refresh_summaries(state, main_tx);
    }
}
