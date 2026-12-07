#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// What the window's keys do to the selected commit. The key and the action are one thing,
/// so the key the help page prints and the one a press runs cannot drift apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LogAction {
    Diff,
    Detach,
    Return,
    Push,
    Help,
}

impl LogAction {
    /// The key that runs the action, as the help page spells it: Enter is a key rather than
    /// a char, so nothing here is a char to compare a press against.
    pub(crate) fn label(self) -> &'static str {
        match self {
            LogAction::Diff => "Enter",
            LogAction::Detach => "d",
            LogAction::Return => "D",
            LogAction::Push => "P",
            LogAction::Help => "?",
        }
    }

    /// The action a plain key press runs, when it is one of the window's.
    pub(crate) fn from_char(key: char) -> Option<Self> {
        match key {
            'd' => Some(LogAction::Detach),
            'D' => Some(LogAction::Return),
            'P' => Some(LogAction::Push),
            '?' => Some(LogAction::Help),
            _ => None,
        }
    }
}

/// Why the window's last action did not happen, while the title bar still says so.
pub(crate) fn live_notice(win: &crate::tui::state::GitLogWindowState) -> Option<&str> {
    win.notice
        .as_ref()
        .filter(|(_, at)| at.elapsed() < crate::tui::panes::git_log::NOTICE_SHOWN_FOR)
        .map(|(text, _)| text.as_str())
}

/// Asks for the frame that drops the notice once it has run out: the tick that would
/// repaint for it is a whole second away, and the notice would outlive its moment.
pub(crate) fn repaint_when_notice_expires(
    main_tx: &crate::signal::MainTx,
    after: std::time::Duration,
) {
    use crate::signal::AppSignal;
    let main_tx = main_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        crate::signal::try_send(&main_tx, AppSignal::Redraw);
    });
}

/// One line of the help page.
pub(crate) struct ActionRow {
    /// The action the line runs and the key that runs it; `None` for a line that only
    /// explains a key the window takes.
    action: Option<LogAction>,
    label: String,
    /// Why it cannot run right now, when it cannot; the row says so instead of running.
    note: Option<String>,
}

pub(crate) const BUSY: &str = "a turn is working in the repository";
pub(crate) const DIRTY: &str = "the worktree has changes";

/// What the help page says: the keys this window takes, and, for the three that act on the
/// commit, whether they can run right now and why not.
pub(crate) fn help_actions(
    state: &crate::tui::state::AppState,
    id: Option<[u8; 20]>,
    window_id: &usize,
) -> Vec<ActionRow> {
    use crate::agent::turn::Claim;
    let busy = state
        .running_turns
        .values()
        .any(|turn| matches!(turn.claim(), Claim::Exclusive | Claim::Copying));
    let note = |own: Option<&str>| {
        own.map(str::to_string).or_else(|| {
            if busy {
                Some(BUSY.to_string())
            } else if state.repo_status.changes {
                Some(DIRTY.to_string())
            } else {
                None
            }
        })
    };
    let detach = ActionRow {
        action: Some(LogAction::Detach),
        label: match id {
            Some(id) => format!("detach to {}", crate::git::short_id(&id)),
            None => "detach".to_string(),
        },
        note: note(id.is_none().then_some("no commit selected")),
    };
    let mut rows = vec![ActionRow {
        action: Some(LogAction::Diff),
        label: "open the diff of this commit in a window".to_string(),
        note: id.is_none().then(|| "no commit selected".to_string()),
    }];
    rows.push(detach);
    if let Some(branch) = &state.detached_from {
        rows.push(ActionRow {
            action: Some(LogAction::Return),
            label: format!("return to {branch}, losing what the detour left"),
            note: if busy { Some(BUSY.to_string()) } else { None },
        });
    }
    let pushed = state
        .git_logs
        .get(window_id)
        .and_then(|win| win.push_row.clone());
    let (label, push_note) =
        pushed.unwrap_or_else(|| ("push".to_string(), Some("not worked out yet".to_string())));
    rows.push(ActionRow {
        action: Some(LogAction::Push),
        label,
        note: if busy {
            Some(BUSY.to_string())
        } else {
            push_note
        },
    });
    rows.push(ActionRow {
        action: Some(LogAction::Help),
        label: "close these shortcuts".to_string(),
        note: None,
    });
    rows.push(ActionRow {
        action: None,
        label: "↑↓: select  /: search all history  b: branch".to_string(),
        note: None,
    });
    rows.push(ActionRow {
        action: None,
        label: "PageUp/PageDown, Shift+↑/↓: scroll the description".to_string(),
        note: None,
    });
    if let Some(notice) = state.git_logs.get(window_id).and_then(live_notice) {
        rows.push(ActionRow {
            action: None,
            label: notice.to_string(),
            note: None,
        });
    }
    rows
}

/// Paints the help page and answers the pane rows its actions landed on.
pub(crate) fn paint_help(
    render_ops: &mut RenderOpIRVec,
    theme: &crate::tui::theme::HelixTheme,
    origin: VPPos,
    first_row: usize,
    rows: usize,
    pane_width: usize,
    actions: &[ActionRow],
) -> Vec<(usize, LogAction)> {
    let bg = theme.ui.background;
    let bg_style = theme.ui.text.on(bg);
    let muted = theme.color_for_scope("comment").on(bg);
    let mut painted = Vec::new();
    let mut row = first_row;
    for action in actions.iter().take(rows) {
        let mut runs: Vec<(String, TuiStyle)> = Vec::new();
        match action.action {
            Some(run) => runs.push((format!("{}  ", run.label()), theme.ui.cursor.on_bold(bg))),
            None => runs.push(("   ".to_string(), muted)),
        }
        match &action.note {
            Some(note) => {
                runs.push((action.label.clone(), muted));
                runs.push((format!("  — {note}"), muted));
            }
            None => runs.push((action.label.clone(), theme.ui.text.on(bg))),
        }
        crate::tui::widgets::text_row::paint_row(
            render_ops, origin, row, pane_width, bg_style, &runs,
        );
        if let Some(run) = action.action {
            painted.push((row, run));
        }
        row += 1;
    }
    while row < first_row + rows {
        crate::tui::widgets::text_row::paint_row(
            render_ops,
            origin,
            row,
            pane_width,
            bg_style,
            &[],
        );
        row += 1;
    }
    painted
}

/// Why the worktree may not be moved right now, when it may not: a turn that works in the
/// repository itself, or a copy still being made.
pub(crate) fn move_refusal(state: &crate::tui::state::AppState) -> Option<String> {
    use crate::agent::turn::Claim;
    if state
        .running_turns
        .values()
        .any(|turn| matches!(turn.claim(), Claim::Exclusive | Claim::Copying))
    {
        return Some(BUSY.to_string());
    }
    None
}

/// Runs one of the window's actions and answers what went wrong, for the page to say.
pub(crate) fn run_action(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    action: LogAction,
    id: Option<[u8; 20]>,
    source: &crate::tui::state::LogSource,
    window_id: usize,
) -> Option<String> {
    match action {
        LogAction::Diff => {
            let summary = state
                .git_logs
                .get(&window_id)
                .and_then(crate::tui::panes::git_log::list::selected_summary);
            if let Some((id, summary)) = id.zip(summary) {
                crate::tui::panes::commit_diff_pane::CommitDiffPaneComponent::open(
                    state, main_tx, id, summary,
                );
            }
            None
        }
        LogAction::Detach => detach_to(state, main_tx, id),
        LogAction::Return => match state.detached_from.clone() {
            Some(branch) => return_from_detached(state, main_tx, &branch),
            None => Some("no branch to return to".to_string()),
        },
        LogAction::Push => push(state, main_tx, id, source),
        LogAction::Help => {
            let open = {
                let win = state.git_logs.get_mut(&window_id)?;
                win.help = !win.help;
                win.help
            };
            if open {
                // Pushing needs git's own answer about the branch's upstream: asked once,
                // when the page opens, so no frame has to run `git config` to paint it.
                let row = push_row(state, id, source);
                if let Some(win) = state.git_logs.get_mut(&window_id) {
                    win.push_row = Some((row.label, row.note));
                }
            }
            None
        }
    }
}

/// The branch a push moves on the remote: the one the log is of, or the one this run
/// detached from. A log of a commit pushes nothing.
pub(crate) fn push_branch(
    state: &crate::tui::state::AppState,
    source: &crate::tui::state::LogSource,
) -> Option<String> {
    use crate::tui::state::LogSource;
    match source {
        LogSource::Commit(_) => None,
        LogSource::Branch(branch) => Some(branch.clone()),
        LogSource::Head => state
            .detached_from
            .clone()
            .or_else(|| state.repo.as_ref().and_then(crate::git::head_branch)),
    }
}

/// What pushing would do, or why it cannot. Asks git, so only a press works it out.
pub(crate) fn push_row(
    state: &crate::tui::state::AppState,
    id: Option<[u8; 20]>,
    source: &crate::tui::state::LogSource,
) -> ActionRow {
    let mut row = ActionRow {
        action: Some(LogAction::Push),
        label: "push".to_string(),
        note: id.is_none().then(|| "no commit selected".to_string()),
    };
    if id.is_none() {
        return row;
    }
    let Some(branch) = push_branch(state, source) else {
        row.note = Some("a log of a commit has no branch to push".to_string());
        return row;
    };
    match crate::git::push_target(&state.root, &branch) {
        Ok(Some((remote, remote_branch))) => {
            row.label = format!("push to {remote}/{remote_branch}");
        }
        Ok(None) => {
            row.label = format!("push {branch}");
            row.note = Some("no upstream".to_string());
        }
        Err(error) => {
            row.label = format!("push {branch}");
            row.note = Some(error);
        }
    }
    row
}

/// Runs one push in a terminal of its own. Nothing here fetches or moves the local
/// branch: a push is one operation, and the terminal is what a prompt from git is for.
pub(crate) fn push(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    id: Option<[u8; 20]>,
    source: &crate::tui::state::LogSource,
) -> Option<String> {
    use crate::signal::AppSignal;
    let Some(id) = id else {
        return Some("no commit selected".to_string());
    };
    let Some(branch) = push_branch(state, source) else {
        return Some("a log of a commit has no branch to push".to_string());
    };
    let (remote, remote_branch) = match crate::git::push_target(&state.root, &branch) {
        Ok(Some(target)) => target,
        Ok(None) => return Some("no upstream".to_string()),
        Err(error) => return Some(error),
    };
    let cmd = push_script(&remote, &remote_branch, &hex::encode(id));
    crate::signal::send(
        &main_tx,
        AppSignal::RunTransientCommand {
            cmd,
            cwd: state.root.clone(),
        },
    );
    None
}

/// One value as a shell word: single-quoted, with the quotes inside it spelled the only
/// way a shell accepts.
pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The script that runs one push. A plain push first; git's own prompts for a credential
/// or a passphrase go to the terminal, and only its porcelain answer is read here. A
/// rejection is the only thing that earns a question, and the two rejections earn
/// different kinds of force: one rewrites a tip this repository has, the other destroys
/// commits it has never seen.
pub(crate) fn push_script(remote: &str, branch: &str, sha: &str) -> String {
    let remote = shell_quote(remote);
    let refspec = shell_quote(&format!("{sha}:refs/heads/{branch}"));
    let rewrite = shell_quote(
        "This commit is behind or off the remote: force-push it back, overwriting the tip?",
    );
    let destroy = shell_quote(
        "The remote has commits this repository never fetched: they will be destroyed. Force-push anyway?",
    );
    format!(
        r#"out=$(git push --porcelain {remote} {refspec})
printf '%s\n' "$out"
case "$out" in
  *'[rejected] (non-fast-forward)'*)
    printf '\033[31m%s [y/n] \033[0m' {rewrite}
    read -r answer
    [ "$answer" = y ] && git push --force-with-lease {remote} {refspec} ;;
  *'[rejected] (fetch first)'*)
    printf '\033[31m%s [y/n] \033[0m' {destroy}
    read -r answer
    [ "$answer" = y ] && git push --force {remote} {refspec} ;;
esac
printf '\n%s' 'Press ENTER to close'
read -r _
"#
    )
}

/// Detaches the worktree to `id`, keeping the branch it was on as the one to come back to.
/// Detaching again from a commit already detached to is allowed: the origin is the first
/// one, and stepping through old commits is what detaching is for.
pub(crate) fn detach_to(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    id: Option<[u8; 20]>,
) -> Option<String> {
    if let Some(why) = move_refusal(state) {
        return Some(why);
    }
    match crate::git::status_short(&state.root) {
        Ok(short) if short.is_empty() => {}
        Ok(_) => return Some(DIRTY.to_string()),
        Err(error) => return Some(error),
    }
    let Some(id) = id else {
        return Some("no commit selected".to_string());
    };
    // A detach made outside Explorer has no branch to come back to: asking again here would
    // remember the detached commit as if it were one.
    let detached = match crate::git::head_is_detached(&state.root) {
        Ok(detached) => detached,
        Err(error) => return Some(error),
    };
    if detached && state.detached_from.is_none() {
        return Some("HEAD is detached outside Explorer".to_string());
    }
    let origin = match state.repo.as_ref() {
        Some(repo) => crate::git::head_branch(repo),
        None => None,
    };
    if let Err(error) = crate::git::detach(&state.root, &hex::encode(id)) {
        return Some(error);
    }
    if state.detached_from.is_none() {
        state.detached_from = origin;
    }
    state.mark_session_dirty();
    if let Err(error) = crate::tui::session::save_session(state) {
        return Some(format!("detached, but the session was not saved: {error}"));
    }
    state.spawn_status_check(main_tx);
    None
}

/// Goes back to the branch this run detached from, dropping whatever the detour left. No
/// change is lost by accident: the tree is cleaned before the switch, not refused for
/// being dirty, because coming back is how a detour ends.
pub(crate) fn return_from_detached(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    branch: &str,
) -> Option<String> {
    if let Some(why) = move_refusal(state) {
        return Some(why);
    }
    // A branch switched to in a terminal leaves an origin that names a detour already over:
    // forgetting it here is what keeps the next `D` from discarding a tree it never made.
    let detached = match crate::git::head_is_detached(&state.root) {
        Ok(detached) => detached,
        Err(error) => return Some(error),
    };
    if !detached {
        state.detached_from = None;
        state.mark_session_dirty();
        if let Err(error) = crate::tui::session::save_session(state) {
            return Some(format!("the session was not saved: {error}"));
        }
        return Some("already back on a branch".to_string());
    }
    let left = state
        .repo
        .as_ref()
        .and_then(crate::git::head_commit_id)
        .map(hex::encode);
    // The tree is cleaned first: a switch with changes in it fails, and the changes are
    // exactly what coming back is meant to drop.
    if let Err(error) = crate::git::discard_worktree(&state.root) {
        return Some(error);
    }
    if let Err(error) = crate::git::switch_to(&state.root, branch) {
        return Some(error);
    }
    state.detached_from = None;
    state.mark_session_dirty();
    if let Err(error) = crate::tui::session::save_session(state) {
        return Some(format!(
            "back on {branch}, but the session was not saved: {error}"
        ));
    }
    // Commits made while detached are not in the branch: show where they went instead of
    // letting them look lost.
    if let Some(left) = left
        && crate::git::is_ancestor(&state.root, &left, branch) != Ok(true)
    {
        crate::tui::panes::git_log::GitLogPaneComponent::open_log_at_commit(
            state,
            main_tx.clone(),
            left,
        );
    }
    state.spawn_status_check(main_tx);
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::panes::git_log::test_support::*;
    use crate::tui::test_support::key;

    /// `d`, `D`, `P` and `?` are letters, so a `/` query being typed takes them as text: a
    /// filter must not detach a worktree on the way through.
    #[tokio::test]
    async fn the_letter_keys_go_into_a_search_query_instead_of_running() {
        let (mut global, mut component, _) = log_in_a_frame();
        let slash = key(Key::Character('/'));
        component
            .handle_event(&mut global, slash, &mut HasFocus::default())
            .unwrap();
        assert!(global.state.git_logs[&0].search_active);

        for letter in ['d', 'D', 'P', '?'] {
            component
                .handle_event(
                    &mut global,
                    key(Key::Character(letter)),
                    &mut HasFocus::default(),
                )
                .unwrap();
        }
        let win = &global.state.git_logs[&0];
        assert_eq!(win.query.text(), "dDP?");
        assert!(!win.help, "the query did not open the help page");
        assert!(
            global.state.detached_from.is_none(),
            "the query did not detach the worktree"
        );
    }

    /// `?` opens the help page in place of the commit, and closes it again.
    #[tokio::test]
    async fn the_question_mark_toggles_the_help_page() {
        let (mut global, mut component, _) = log_in_a_frame();
        let question = key(Key::Character('?'));
        component
            .handle_event(&mut global, question.clone(), &mut HasFocus::default())
            .unwrap();
        assert!(global.state.git_logs[&0].help);
        assert!(
            global.state.git_logs[&0].push_row.is_some(),
            "the crate::tui::panes::git_log::actions::push row is worked out when the page opens, not by the frame that paints it"
        );
        component
            .handle_event(&mut global, question, &mut HasFocus::default())
            .unwrap();
        assert!(!global.state.git_logs[&0].help);
    }

    /// The help page spells its keys as a reader would press them: Enter is a word, not the
    /// newline its key char is, and every action's label runs that very action.
    #[test]
    fn the_help_page_spells_the_key_that_runs_each_action() {
        assert_eq!(LogAction::Diff.label(), "Enter");
        for action in [
            LogAction::Detach,
            LogAction::Return,
            LogAction::Push,
            LogAction::Help,
        ] {
            let label = action.label();
            assert_eq!(label.chars().count(), 1, "{label:?} is one key");
            assert_eq!(
                LogAction::from_char(label.chars().next().expect("one char")),
                Some(action),
                "the label runs the action it names"
            );
        }
    }

    /// Enter on a commit opens its diff in a window of its own, titled with the summary the
    /// log already knew so the window has a name before the diff is computed.
    #[tokio::test]
    async fn enter_opens_the_diff_of_the_selected_commit() {
        use crate::tui::pane_manager::Window;
        let (mut global, mut component, id) = log_in_a_frame();
        component
            .handle_event(
                &mut global,
                key(Key::SpecialKey(SpecialKey::Enter)),
                &mut HasFocus::default(),
            )
            .unwrap();
        assert!(
            global
                .state
                .pane_manager
                .window_stack
                .contains(&Window::CommitDiff(id))
        );
        assert_eq!(
            global.state.pane_manager.focused_window(),
            Some(Window::CommitDiff(id))
        );
    }
    /// A refused action says why in the title bar: it changes nothing else on screen, so
    /// nothing else would say it.
    #[tokio::test]
    async fn a_refused_detach_says_why_in_the_title_bar() {
        let (mut global, mut component, _tmp) = log_in_a_dirty_repo();
        component
            .handle_event(
                &mut global,
                key(Key::Character('d')),
                &mut HasFocus::default(),
            )
            .unwrap();
        let win = &global.state.git_logs[&0];
        assert!(
            crate::tui::panes::git_log::actions::live_notice(win).is_some(),
            "the refusal is shown"
        );
        let title = crate::tui::panes::git_log::GitLogPaneComponent::title(win);
        assert_eq!(title, DIRTY, "the title bar carries the reason");
    }
}
