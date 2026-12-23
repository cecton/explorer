#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// How far below the projects directory a repository is looked for.
const SCAN_DEPTH: usize = 3;

/// One session the picker can switch to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEntry {
    pub root: camino::Utf8PathBuf,
    pub name: crate::util::path_style::ProjectPath,
    pub state: crate::session_daemon::SessionState,
    pub current: bool,
}

/// Opens the picker; the list comes from the disk and the sockets, off the main thread.
pub fn open(state: &mut crate::tui::state::AppState, main_tx: crate::signal::MainTx) {
    use crate::tui::modal::Modal;
    state.session_picker.reset();
    state.sessions = None;
    state.session_armed = None;
    refresh(state);
    spawn_list(state, main_tx, None);
    Modal::open(state, Modal::SessionPicker);
}

/// Explorer started in the home directory exists only for the picker, so it goes with it.
fn quit_launcher(state: &crate::tui::state::AppState, main_tx: &crate::signal::MainTx) {
    if !state.path_style.is_home(&state.root) {
        return;
    }
    let main_tx = main_tx.clone();
    tokio::spawn(async move {
        let _ = main_tx.send(TerminalWindowMainThreadSignal::Exit).await;
    });
}

/// Lists again off the main thread, after ending the session of `ending` when there is one:
/// ending waits for the app to go, which can take seconds.
fn spawn_list(
    state: &crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    ending: Option<camino::Utf8PathBuf>,
) {
    use crate::signal::AppSignal;
    let style = state.path_style.clone();
    let current = state.root.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(root) = ending
            && let Err(error) = crate::session_daemon::end(&root)
        {
            tracing::warn!("could not end the session of {root}: {error}");
        }
        let entries = std::sync::Arc::new(list(&style, &current));
        crate::signal::send(&main_tx, AppSignal::SessionsLoaded(entries));
    });
}

pub fn loaded(
    state: &mut crate::tui::state::AppState,
    entries: &std::sync::Arc<Vec<SessionEntry>>,
) {
    use crate::tui::modal::Modal;
    if state.modal != Some(Modal::SessionPicker) {
        return;
    }
    state.sessions = Some(std::sync::Arc::clone(entries));
    refresh(state);
}

/// Matches the query again against the sessions there are now, and selects the best match
/// that is not the session already open.
pub fn refresh(state: &mut crate::tui::state::AppState) {
    use crate::session_daemon::SessionState;
    let entries = state.sessions.as_deref().map_or(&[][..], Vec::as_slice);
    let results = run_match(state.session_picker.query.text(), entries);
    state.session_picker.selected = results
        .iter()
        .copied()
        .find(|&index| {
            entries
                .get(index)
                .is_some_and(|e| !e.current && e.state != SessionState::OtherBuild)
        })
        .or_else(|| results.first().copied());
    state.session_picker.results = results;
    state.session_picker.scroll_offset = 0;
}

/// The entries whose name holds the query, best first; an empty query keeps the given order.
pub fn run_match(text: &str, entries: &[SessionEntry]) -> Vec<usize> {
    use crate::util::fuzzy::Kind;
    let named = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (index, entry.name.to_string()));
    crate::util::fuzzy::ranked(Kind::Paths, text, named)
        .unwrap_or_else(|| (0..entries.len()).collect())
}

/// Hands `input_event` to the session picker, the modal in front.
pub fn handle(
    state: &mut crate::tui::state::AppState,
    input_event: &InputEvent,
    main_tx: crate::signal::MainTx,
) {
    use crate::session_daemon::SessionState;
    use crate::tui::modal::Modal;
    let armed = state.session_armed.take();
    match input_event {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Esc),
        }) => {
            Modal::close(state);
            quit_launcher(state, &main_tx);
            return;
        }
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Enter),
        }) => {
            let Some(entry) = picked(state) else {
                return;
            };
            // The listing is older than this key press: the session may have been replaced since.
            if entry.state == SessionState::OtherBuild
                || (!entry.current
                    && crate::session_daemon::state_of(&entry.root) == SessionState::OtherBuild)
            {
                state.tree_view.notice = Some(
                    "another build runs this session; press Ctrl+X twice to end it".to_string(),
                );
                return;
            }
            Modal::close(state);
            if !entry.current
                && !crate::session_daemon::ask(&crate::session_daemon::switch_sequence(&entry.root))
            {
                state.tree_view.notice = Some("not in a session".to_string());
                return;
            }
            quit_launcher(state, &main_tx);
            return;
        }
        InputEvent::Keyboard(KeyPress::WithModifiers {
            key: Key::Character('x'),
            mask:
                ModifierKeysMask {
                    ctrl_key_state: KeyState::Pressed,
                    shift_key_state: KeyState::NotPressed,
                    alt_key_state: KeyState::NotPressed,
                },
        }) => {
            if let Some(entry) = picked(state)
                && !entry.current
                && entry.state != SessionState::Stopped
            {
                if armed.as_ref() == Some(&entry.root) {
                    state.tree_view.notice = Some(format!("ending {}", entry.name));
                    spawn_list(state, main_tx, Some(entry.root));
                } else {
                    state.tree_view.notice = Some(format!("Ctrl+X again ends {}", entry.name));
                    state.session_armed = Some(entry.root);
                }
            }
            return;
        }
        _ => {}
    }

    if state.session_picker.query.handle_key(input_event) {
        refresh(state);
        return;
    }
    if !crate::tui::modal::list::wheel_outside(state, input_event) {
        let page = crate::tui::modal::list::page_size(state);
        state.session_picker.navigate(input_event, page);
    }
}

fn picked(state: &crate::tui::state::AppState) -> Option<SessionEntry> {
    let index = state
        .session_picker
        .selected
        .or_else(|| state.session_picker.results.first().copied())?;
    state.sessions.as_ref()?.get(index).cloned()
}

/// Every session worth offering: the ones with a saved root, the repositories under the
/// projects directory and the one open now, never the home directory; running first, then
/// by kind and name.
pub fn list(
    style: &crate::util::path_style::PathStyle,
    current: &camino::Utf8Path,
) -> Vec<SessionEntry> {
    let mut roots = crate::tui::session::saved_roots();
    if let Some(projects) = style.projects() {
        scan_repositories(projects, SCAN_DEPTH, &mut roots);
    }
    roots.insert(current.to_owned());
    // The home directory is the launcher, never a session to switch to.
    roots.retain(|root| !style.is_home(root));
    let mut entries: Vec<SessionEntry> = roots
        .into_iter()
        .map(|root| SessionEntry {
            name: style.classify(&root),
            current: root == current,
            state: crate::session_daemon::state_of(&root),
            root,
        })
        .collect();
    sort(&mut entries);
    entries
}

fn sort(entries: &mut [SessionEntry]) {
    use crate::session_daemon::SessionState;
    entries.sort_by(|a, b| {
        (b.state != SessionState::Stopped)
            .cmp(&(a.state != SessionState::Stopped))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.root.cmp(&b.root))
    });
}

/// The git repositories below `dir`: a directory holding `.git` is one and is not entered,
/// any other is searched `depth` levels down. Hidden directories are skipped.
fn scan_repositories(
    dir: &camino::Utf8Path,
    depth: usize,
    found: &mut std::collections::BTreeSet<camino::Utf8PathBuf>,
) {
    if depth == 0 {
        return;
    }
    let Ok(read) = dir.read_dir_utf8() else {
        return;
    };
    for entry in read.flatten() {
        if entry.file_name().starts_with('.') || !entry.path().is_dir() {
            continue;
        }
        if entry.path().join(".git").exists() {
            // Canonical like the roots a session records, so the two meet in one entry.
            found.insert(
                entry
                    .path()
                    .canonicalize_utf8()
                    .unwrap_or_else(|_| entry.path().to_owned()),
            );
        } else {
            scan_repositories(entry.path(), depth - 1, found);
        }
    }
}

/// Paints the session picker's list.
pub fn render(
    state: &mut crate::tui::state::AppState,
    painter: &mut crate::tui::widgets::fuzzy_picker::FuzzyPicker,
    list: &crate::tui::modal::ModalBox,
) -> RenderOpIRVec {
    use crate::session_daemon::SessionState;
    use crate::tui::widgets::fuzzy_picker::{PickerColors, PickerRow};
    let view = crate::tui::modal::list::visible(&mut state.session_picker, list.rows);
    let running_color = state.theme.color_for_scope("string");
    let entries = state.sessions.as_deref().map_or(&[][..], Vec::as_slice);
    let rows: Vec<PickerRow> = state.session_picker.results[view.range]
        .iter()
        .map(|&index| {
            let Some(entry) = entries.get(index) else {
                return PickerRow::plain("");
            };
            let note = match (entry.current, entry.state) {
                (true, _) => "  (current)",
                (false, SessionState::OtherBuild) => "  (other build)",
                (false, _) => "",
            };
            let text = format!("{}{note}", entry.name);
            match entry.state {
                SessionState::Stopped => PickerRow::plain(text),
                SessionState::Running | SessionState::OtherBuild => {
                    PickerRow::accented(text, running_color)
                }
            }
        })
        .collect();
    let selected = if state.session_picker.results.is_empty() {
        None
    } else {
        Some(view.selected)
    };
    crate::tui::modal::list::paint_rows(
        PickerColors::in_overlay(&state.theme),
        painter,
        state.session_picker.query.text(),
        &rows,
        selected,
        list,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_daemon::SessionState;
    use crate::tui::modal::Modal;
    use crate::tui::state::AppState;
    use crate::tui::test_support::key;
    use crate::util::path_style::PathStyle;

    fn entry(name: &str, state: SessionState, current: bool) -> SessionEntry {
        let style = PathStyle::new(Some("/p"), Some(camino::Utf8Path::new("/h")));
        let root = camino::Utf8PathBuf::from(format!("/p/{name}"));
        SessionEntry {
            name: style.classify(&root),
            root,
            state,
            current,
        }
    }

    fn main_tx() -> crate::signal::MainTx {
        tokio::sync::mpsc::channel(8).0
    }

    fn opened(entries: Vec<SessionEntry>) -> AppState {
        let mut state = AppState::blank_for_test();
        Modal::open(&mut state, Modal::SessionPicker);
        loaded(&mut state, &std::sync::Arc::new(entries));
        state
    }

    #[test]
    fn the_selection_starts_on_the_first_session_that_is_not_the_current_one() {
        let state = opened(vec![
            entry("a", SessionState::Running, true),
            entry("b", SessionState::Running, false),
        ]);
        assert_eq!(state.session_picker.results, [0, 1]);
        assert_eq!(state.session_picker.selected, Some(1));
    }

    #[test]
    fn a_query_ranks_by_the_displayed_name() {
        let mut state = opened(vec![
            entry("alpha", SessionState::Stopped, false),
            entry("zeta/beta", SessionState::Stopped, false),
        ]);
        for c in "bet".chars() {
            handle(&mut state, &key(Key::Character(c)), main_tx());
        }
        assert_eq!(state.session_picker.results, [1]);
    }

    #[test]
    fn enter_on_the_current_session_does_not_switch() {
        let mut state = opened(vec![entry("c", SessionState::Running, true)]);
        handle(
            &mut state,
            &key(Key::SpecialKey(SpecialKey::Enter)),
            main_tx(),
        );
        assert!(state.modal.is_none());
        assert!(state.tree_view.notice.is_none());
    }

    #[test]
    fn enter_on_another_build_stays_open_and_says_why() {
        let mut state = opened(vec![entry("o", SessionState::OtherBuild, false)]);
        handle(
            &mut state,
            &key(Key::SpecialKey(SpecialKey::Enter)),
            main_tx(),
        );
        assert_eq!(state.modal, Some(Modal::SessionPicker), "not pickable");
        assert_eq!(
            state.tree_view.notice.as_deref(),
            Some("another build runs this session; press Ctrl+X twice to end it")
        );
    }

    #[test]
    fn enter_outside_a_session_says_so() {
        let mut state = opened(vec![entry("b", SessionState::Stopped, false)]);
        handle(
            &mut state,
            &key(Key::SpecialKey(SpecialKey::Enter)),
            main_tx(),
        );
        assert_eq!(state.tree_view.notice.as_deref(), Some("not in a session"));
    }

    #[test]
    fn repositories_are_found_until_one_is_met_and_hidden_directories_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let base = camino::Utf8PathBuf::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
        for repo in [
            "a/.git",
            "group/b/.git",
            "group/b/inner/.git",
            ".hidden/c/.git",
            "d/e/f/g/.git",
        ] {
            std::fs::create_dir_all(base.join(repo)).unwrap();
        }
        std::fs::write(base.join("wt"), "").unwrap();
        std::fs::create_dir_all(base.join("wt2")).unwrap();
        std::fs::write(base.join("wt2/.git"), "gitdir: x").unwrap();
        let mut found = std::collections::BTreeSet::new();
        scan_repositories(&base, SCAN_DEPTH, &mut found);
        let names: Vec<_> = found
            .iter()
            .map(|p| p.strip_prefix(&base).unwrap().as_str())
            .collect();
        assert_eq!(names, ["a", "group/b", "wt2"]);
    }

    #[test]
    fn running_sessions_sort_first_then_by_kind_and_name() {
        let mut entries = [
            entry("b", SessionState::Stopped, false),
            entry("a", SessionState::Stopped, false),
            entry("z", SessionState::Running, false),
        ];
        sort(&mut entries);
        let shown: Vec<String> = entries.iter().map(|e| e.name.to_string()).collect();
        assert_eq!(shown, ["z", "a", "b"]);
    }

    fn ctrl_x() -> InputEvent {
        InputEvent::Keyboard(KeyPress::WithModifiers {
            key: Key::Character('x'),
            mask: ModifierKeysMask {
                ctrl_key_state: KeyState::Pressed,
                shift_key_state: KeyState::NotPressed,
                alt_key_state: KeyState::NotPressed,
            },
        })
    }

    #[tokio::test]
    async fn ctrl_x_ends_a_session_on_the_second_press_only() {
        let mut state = opened(vec![
            entry("c", SessionState::Running, true),
            entry("a", SessionState::Running, false),
            entry("b", SessionState::Running, false),
        ]);
        handle(&mut state, &ctrl_x(), main_tx());
        assert_eq!(
            state.tree_view.notice.as_deref(),
            Some("Ctrl+X again ends a")
        );
        assert!(state.session_armed.is_some());

        handle(
            &mut state,
            &key(Key::SpecialKey(SpecialKey::Down)),
            main_tx(),
        );
        assert!(state.session_armed.is_none(), "another key disarms");
        handle(&mut state, &ctrl_x(), main_tx());
        assert_eq!(
            state.tree_view.notice.as_deref(),
            Some("Ctrl+X again ends b"),
            "a different row only arms"
        );

        handle(&mut state, &ctrl_x(), main_tx());
        assert_eq!(state.tree_view.notice.as_deref(), Some("ending b"));
    }

    #[test]
    fn ctrl_x_leaves_the_current_and_stopped_sessions_alone() {
        let mut state = opened(vec![entry("s", SessionState::Stopped, false)]);
        handle(&mut state, &ctrl_x(), main_tx());
        assert!(state.session_armed.is_none());
        assert!(state.tree_view.notice.is_none());
    }
}
