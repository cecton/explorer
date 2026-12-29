#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

pub(crate) fn alias(name: &str, command: &str) -> crate::config::Alias {
    use crate::config::Alias;
    Alias {
        name: name.to_string(),
        command: command.to_string(),
    }
}

pub(crate) fn state_with_aliases() -> crate::tui::state::AppState {
    use crate::tui::state::AppState;
    AppState {
        config_aliases: vec![
            alias("poweroff", "systemctl poweroff"),
            alias("notify", "notify-send %project"),
        ],
        project_aliases: vec![alias("notify", "echo project"), alias("ci", "cargo test")],
        ..crate::tui::state::AppState::default()
    }
}

pub(crate) fn state_with_a_file() -> crate::tui::state::AppState {
    let files = vec![crate::loader::LoadedFile::stub(camino::Utf8PathBuf::from(
        "/repo/src/main.rs",
    ))];
    let mut state = crate::tui::state::AppState::for_test_with_files(files, "/repo".into());
    state.project_aliases = state_with_aliases().project_aliases;
    state.config_aliases = state_with_aliases().config_aliases;
    state
}

pub(crate) fn previewed_line(
    text: &str,
    state: &crate::tui::state::AppState,
) -> crate::tui::command_line::CommandLine {
    use crate::tui::pane_manager::Window;
    let origin =
        (!state.files.load().is_empty()).then_some(Window::FilePreview(crate::loader::FileKey(0)));
    use crate::tui::command_line::CommandLine;
    CommandLine::prefilled(origin, text)
}

pub(crate) fn entries_of(text: &str, state: &crate::tui::state::AppState) -> Vec<String> {
    let (before, after) = text.split_once('|').unwrap_or((text, ""));
    let mut line = previewed_line(&format!("{before}{after}"), state);
    for _ in 0..after.chars().count() {
        line.input
            .handle_key(&InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Left),
            }));
    }
    crate::tui::command_line::completion_entries(&line, state)
        .iter()
        .map(|entry| entry.name().to_string())
        .collect()
}
