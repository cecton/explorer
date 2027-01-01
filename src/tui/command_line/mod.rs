#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

mod aliases;
mod commands;
mod forms;
#[cfg(test)]
mod test_support;

const PROMPT: &str = ":";
const PLACEHOLDER: &str = "<shell command>";
/// The name of the command that marks lines of the file in focus: the file preview's `:` opens
/// the line with it typed.
pub(crate) const HIGHLIGHT: &str = "highlight";
const MAX_ROWS: usize = 10;
const MAX_LIST_ROWS: usize = 5;

/// One row of the palette, whatever it came from.
pub(crate) enum Entry {
    Command(&'static crate::tui::command_line::commands::Command),
    Alias(crate::tui::command_line::aliases::AliasRow),
    Form {
        form: &'static crate::tui::command_line::forms::Form,
        deferred: bool,
    },
}

fn completion_entries(line: &CommandLine, state: &crate::tui::state::AppState) -> Vec<Entry> {
    let text = line.input.text();
    let cursor = line.input.cursor_byte();
    if crate::tui::command_line::forms::shell_context(text, state)
        && crate::tui::command_line::forms::typed_form(text, cursor).is_some()
    {
        crate::tui::command_line::forms::form_entries(text, cursor, line.origin, state)
    } else {
        palette_entries(text, state)
    }
}

impl Entry {
    fn name(&self) -> &str {
        match self {
            Self::Command(command) => command.name,
            Self::Alias(alias) => &alias.name,
            Self::Form { form, .. } => form.typed,
        }
    }

    fn label(&self) -> String {
        use crate::tui::command_line::forms::Form;
        match self {
            Self::Form {
                form:
                    Form {
                        typed,
                        short: Some(short),
                        ..
                    },
                ..
            } => format!("{typed}  {short}"),
            _ => self.name().to_string(),
        }
    }

    /// What the row says after the name.
    fn detail(&self) -> String {
        match self {
            Self::Command(command) if command.argument.is_empty() => {
                command.description.to_string()
            }
            Self::Command(command) => format!("{}   {}", command.argument, command.description),
            Self::Alias(alias) => alias.detail(),
            Self::Form { form, deferred } => match form.needs_file() && *deferred {
                true => format!("{} (needs a file preview when it runs)", form.description),
                false => form.description.to_string(),
            },
        }
    }
}

/// The global command line opened with `<leader>:`, painted over the status bar.
#[derive(Clone)]
pub struct CommandLine {
    pub input: crate::tui::widgets::input_line::InputLine,
    /// The window focused when the command line opened: focus follows the mouse meanwhile.
    pub origin: Option<crate::tui::pane_manager::Window>,
    pub error: Option<String>,
    /// The palette's highlight, an index into its entries. Reset whenever the text or the
    /// cursor moves.
    pub selected: usize,
    /// Whether Tab or Shift+Tab moved the highlight since the text or the cursor last moved.
    /// Until then Enter runs a form typed whole, or a bare `%`, instead of writing a row over it.
    pub touched: bool,
}

impl CommandLine {
    pub fn new(origin: Option<crate::tui::pane_manager::Window>) -> Self {
        Self::prefilled(origin, "")
    }

    /// A line that opens with `text` already typed.
    pub fn prefilled(
        origin: Option<crate::tui::pane_manager::Window>,
        text: impl Into<String>,
    ) -> Self {
        use crate::tui::widgets::input_line::InputLine;
        Self {
            input: InputLine::with_text(text),
            origin,
            error: None,
            selected: 0,
            touched: false,
        }
    }
}

/// The palette's entries for the first word `typed`: the commands, then the aliases, whose
/// names are prefix-matched too since typing one is how it runs. Only while that word is
/// being typed — once it is followed by a space the line takes an argument, and once it
/// names something exactly the line's own hint says more than a one-line description.
fn palette_entries(typed: &str, state: &crate::tui::state::AppState) -> Vec<Entry> {
    if typed.contains(char::is_whitespace) || typed.starts_with('!') {
        return Vec::new();
    }
    if crate::tui::command_line::commands::COMMANDS
        .iter()
        .any(|command| command.name == typed)
        || crate::tui::command_line::aliases::is_alias(state, typed)
    {
        return Vec::new();
    }
    let mut entries: Vec<Entry> = crate::tui::command_line::commands::COMMANDS
        .iter()
        .filter(|command| command.name.starts_with(typed))
        .map(Entry::Command)
        .collect();
    entries.extend(
        crate::tui::command_line::aliases::alias_rows(state)
            .into_iter()
            .filter(|alias| alias.name.starts_with(typed))
            .map(Entry::Alias),
    );
    entries
}

/// The palette as it stands: its entries, and which of them is highlighted.
struct Palette {
    entries: Vec<Entry>,
    selected: usize,
}

impl Palette {
    /// `None` when nothing matches, so the palette has nothing to show.
    fn new(line: &CommandLine, state: &crate::tui::state::AppState) -> Option<Self> {
        let entries = completion_entries(line, state);
        let last = entries.len().checked_sub(1)?;
        Some(Self {
            entries,
            selected: line.selected.min(last),
        })
    }
}

impl CommandLine {
    /// Takes the entry at `selected`: its name into the input, or the form it holds written
    /// over the one being typed. A name the text already holds whole is not taken again, so
    /// the next Enter runs the line.
    fn accept(&mut self, entries: &[Entry]) {
        let Some(entry) = self.highlighted(entries) else {
            return;
        };
        match entry {
            Entry::Form { form, .. } => {
                let cursor = self.input.cursor_byte();
                let Some(typed) =
                    crate::tui::command_line::forms::typed_form(self.input.text(), cursor)
                else {
                    return;
                };
                self.input.replace_range(typed.start..cursor, form.typed);
            }
            Entry::Command(command) if command.argument.is_empty() => {
                self.input.set_text(command.name);
            }
            Entry::Command(command) => self.input.set_text(format!("{} ", command.name)),
            Entry::Alias(alias) => self.input.set_text(format!("{} ", alias.name)),
        }
        self.selected = 0;
        self.touched = false;
    }

    /// Whether the entry at `selected` is the text already, so taking it would change
    /// nothing and Enter has to run the line instead. Until Tab picks a row, a form typed
    /// whole under either of its names holds, and so does a bare `%`: with no file the
    /// first row is `%project`, and a literal percent must not become it. Once picked, a
    /// row holds only its long name, so Tab then Enter on `%d` writes `%dir`.
    fn holds(&self, entries: &[Entry]) -> bool {
        let Some(entry) = self.highlighted(entries) else {
            return false;
        };
        match entry {
            Entry::Form { form, .. } => {
                let cursor = self.input.cursor_byte();
                crate::tui::command_line::forms::typed_form(self.input.text(), cursor).is_some_and(
                    |typed| {
                        if self.touched {
                            form.name() == typed.prefix
                        } else {
                            typed.prefix.is_empty() || form.names().any(|name| name == typed.prefix)
                        }
                    },
                )
            }
            // The palette hides a name the text already is, so only a form can hold.
            _ => false,
        }
    }

    /// Hands an event to the line while it is open: it takes every key ahead of the leader
    /// key, `Tab`/`Shift+Tab` walking the palette and `Enter` taking what it highlights, a
    /// second `Enter` running the completed line. The arrows stay with the input, as
    /// everywhere. Returns whether the line took the event.
    pub fn handle_event(
        input_event: &InputEvent,
        global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
    ) -> bool {
        let Some(command_line) = global_data.state.command_line.as_mut() else {
            return false;
        };
        if !matches!(input_event, InputEvent::Mouse(_)) && command_line.input.selecting() {
            command_line.input.cancel_select();
            global_data.state.drag.active = false;
        }
        let entries = |global_data: &GlobalData<
            crate::tui::state::AppState,
            crate::signal::AppSignal,
        >| {
            global_data
                .state
                .command_line
                .as_ref()
                .map(|command_line| {
                    crate::tui::command_line::completion_entries(command_line, &global_data.state)
                })
                .unwrap_or_default()
        };
        match &input_event {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(key @ (SpecialKey::Tab | SpecialKey::BackTab)),
            }) => {
                let entries = entries(global_data);
                if !entries.is_empty()
                    && let Some(command_line) = global_data.state.command_line.as_mut()
                {
                    command_line.move_selection(*key == SpecialKey::Tab, entries.len());
                    command_line.error = None;
                }
                return true;
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }) => {
                let entries = entries(global_data);
                let run = global_data
                    .state
                    .command_line
                    .as_ref()
                    .is_some_and(|command_line| entries.is_empty() || command_line.holds(&entries));
                if run {
                    crate::tui::command_line::commands::run_command_line(global_data);
                } else if let Some(command_line) = global_data.state.command_line.as_mut() {
                    command_line.accept(&entries);
                }
                return true;
            }
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) => {
                global_data.state.command_line = None;
                return true;
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::Character('c'),
                mask:
                    ModifierKeysMask {
                        ctrl_key_state: KeyState::Pressed,
                        shift_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) => {
                if let Some(command_line) = global_data.state.command_line.as_mut() {
                    command_line.input.clear();
                    command_line.error = None;
                    command_line.forget_highlight();
                }
                return true;
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::Character('d'),
                mask:
                    ModifierKeysMask {
                        ctrl_key_state: KeyState::Pressed,
                        shift_key_state: KeyState::NotPressed,
                        alt_key_state: KeyState::NotPressed,
                    },
            }) if global_data
                .state
                .command_line
                .as_ref()
                .is_some_and(|command_line| command_line.input.text().is_empty()) =>
            {
                global_data.state.command_line = None;
                return true;
            }
            InputEvent::Keyboard(_) | InputEvent::BracketedPaste(_) => {
                if let Some(command_line) = global_data.state.command_line.as_mut() {
                    let before = command_line.input.text().to_string();
                    let cursor = command_line.input.cursor_byte();
                    command_line.input.handle_key(input_event);
                    command_line.error = None;
                    if command_line.input.text() != before
                        || command_line.input.cursor_byte() != cursor
                    {
                        command_line.forget_highlight();
                    }
                }
                return true;
            }
            InputEvent::Mouse(mouse) => {
                let Some(command_line) = global_data.state.command_line.as_mut() else {
                    return true;
                };
                let cursor = command_line.input.cursor_byte();
                if command_line.input.handle_mouse(mouse) {
                    if command_line.input.cursor_byte() != cursor {
                        command_line.forget_highlight();
                    }
                    global_data.state.drag.active = command_line.input.selecting();
                    return true;
                }
                // A mouse event the input does not take means its release was lost.
                if command_line.input.selecting() {
                    command_line.input.cancel_select();
                    global_data.state.drag.active = false;
                }
            }
            _ => {}
        }
        false
    }

    /// The entry the palette shows highlighted: the list can shrink under an unchanged index
    /// (the previewed file going away drops the forms that need it), and the palette clamps
    /// it, so Enter must take the same row.
    fn highlighted<'a>(&self, entries: &'a [Entry]) -> Option<&'a Entry> {
        entries.get(self.selected.min(entries.len().checked_sub(1)?))
    }

    /// The entries depend on the text and on the cursor, so an index kept across a change
    /// of either may point past the end or at another row.
    fn forget_highlight(&mut self) {
        self.selected = 0;
        self.touched = false;
    }

    /// Moves the palette's highlight, wrapping, and returns whether it moved.
    fn move_selection(&mut self, down: bool, entries: usize) -> bool {
        if entries == 0 {
            return false;
        }
        // The index may sit past the end of a list that shrank: step from the row shown.
        let current = self.selected.min(entries - 1);
        self.selected = if down {
            (current + 1) % entries
        } else {
            (current + entries - 1) % entries
        };
        self.touched = true;
        true
    }
}

/// The placeholder for what is typed: what a command expects, and the aliases in force.
fn command_hint(typed: &str, state: &crate::tui::state::AppState) -> Option<String> {
    use crate::tui::pane_manager::Window;
    let mut words = typed.split_whitespace();
    let hint = match (words.next()?, words.next(), words.next()) {
        ("!", None, _) if typed == "!" => {
            format!(
                "{PLACEHOLDER}{}",
                crate::tui::command_line::aliases::aliases_suffix(state)
            )
        }
        (crate::tui::after_agents::NAME, None, _) => format!(
            "{}{}",
            crate::tui::after_agents::hint(state.after_agents.command.as_ref()),
            crate::tui::command_line::aliases::aliases_suffix(state)
        ),
        ("alias", None, _) => {
            let entries: Vec<String> = crate::tui::command_line::aliases::alias_rows(state)
                .iter()
                .map(|alias| format!("{} {}", alias.name, alias.detail()))
                .collect();
            if entries.is_empty() {
                "no aliases · alias <name> <shell command>".to_string()
            } else {
                entries.join(" · ")
            }
        }
        ("alias", Some(name), None) => {
            match state
                .project_aliases
                .iter()
                .find(|alias| alias.name == name)
            {
                Some(alias) => format!("Enter removes {name} (was: {})", alias.command),
                None => PLACEHOLDER.to_string(),
            }
        }
        ("env", None, _) => format!(
            "current: {} · auto | none | <command prefix, e.g. direnv exec .>",
            state.environment
        ),
        ("writes", None, _) => format!(
            "current: {} · anywhere | repository [dir...] | projects [dir...]",
            state
                .writes
                .describe(&state.path_style, &state.config_writable)
        ),
        (HIGHLIGHT, None, _) => {
            let current = match state.command_line.as_ref().and_then(|line| line.origin) {
                Some(Window::FilePreview(key)) => state.highlights(key).lines.as_slice(),
                _ => &[],
            };
            if current.is_empty() {
                "[lines] 12, 3-7, 1-3,8".to_string()
            } else {
                format!(
                    "current: {}",
                    crate::tui::file_highlights::format_line_ranges(current)
                )
            }
        }
        ("mcp", None, _) => {
            let installed: Vec<String> = state
                .mcp
                .statuses()
                .iter()
                .map(|(name, status)| format!("{name} ({})", status.label()))
                .collect();
            if installed.is_empty() {
                "Installed: none".to_string()
            } else {
                format!("Installed: {}", installed.join(", "))
            }
        }
        ("mcp", Some("add"), None) => "[name] [program]".to_string(),
        ("mcp", Some("remove"), None) => {
            let statuses = state.mcp.statuses();
            if statuses.is_empty() {
                "(no server installed)".to_string()
            } else {
                let names: Vec<String> = statuses.into_iter().map(|(name, _)| name).collect();
                format!("[{}]", names.join("|"))
            }
        }
        (name, None, _) => match crate::tui::command_line::commands::find_command(name) {
            Some((command, _)) => command.description.to_string(),
            None => crate::tui::command_line::aliases::alias_rows(state)
                .into_iter()
                .find(|alias| alias.name == name)
                .map(|alias| alias.detail())?,
        },
        _ => return None,
    };
    let gap = if typed.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    Some(format!("{gap}{hint}"))
}

/// Paints over the bottom rows, growing upward: the panes are not resized while typing.
pub fn render_command_line(
    pipeline: &mut RenderPipeline,
    size: VPSize,
    state: &mut crate::tui::state::AppState,
) {
    use crate::tui::state::AppState;
    let palette = state
        .command_line
        .as_ref()
        .and_then(|command_line| Palette::new(command_line, state));
    let hint = state
        .command_line
        .as_ref()
        .and_then(|command_line| command_hint(command_line.input.text(), state));
    let AppState {
        command_line: Some(command_line),
        theme,
        ..
    } = state
    else {
        return;
    };
    let (color_bg, color_fg) = crate::tui::widgets::title_row::title_bar_colors(false, theme);
    let color_selection = crate::tui::widgets::title_row::title_selection_bg(false, theme);
    let placeholder = match &command_line.error {
        Some(error) => Some((format!("  {error}"), theme.ui.error)),
        // With the palette up, the keys that walk it are worth naming once, after whatever
        // the line itself has to say.
        None => {
            // Enter runs the line when the highlighted row is already what is typed, so the
            // hint asks `holds` rather than promising a completion that will not happen.
            let keys = palette.as_ref().map(|palette| {
                if command_line.holds(&palette.entries) {
                    "Tab/Shift+Tab:Choose  Enter:Run  Esc:Close"
                } else {
                    "Tab/Shift+Tab:Choose  Enter:Complete  Esc:Close"
                }
            });
            let hint = match (hint, keys) {
                (Some(hint), Some(keys)) => Some(format!("{hint} · {keys}")),
                (Some(hint), None) => Some(hint),
                (None, Some(keys)) => Some(format!("  {keys}")),
                (None, None) => None,
            };
            hint.map(|hint| (hint, theme.ui.dim))
        }
    };

    let width = size.col_width.as_u16();
    let screen_rows = size.row_height.as_usize();
    let max_rows = MAX_ROWS.min(screen_rows / 3).max(1);
    let rows = command_line.input.height(
        placeholder.as_ref().map(|(text, _)| text.as_str()),
        PROMPT,
        width,
        max_rows,
    );

    // The palette shares the bottom of the screen with the line, so it stays a glance: it
    // gives way before the input does, and never takes more than a third of the screen.
    let room = screen_rows
        .saturating_sub(rows)
        .min((screen_rows / 3).max(1));
    let list_rows = palette.as_ref().map_or(0, |palette| {
        palette.entries.len().min(MAX_LIST_ROWS).min(room)
    });
    let top = screen_rows.saturating_sub(rows + list_rows);

    let fill_style = color_fg.on(color_bg);
    let mut ops = RenderOpIRVec::new();
    crate::tui::widgets::text_row::fill_rows(
        &mut ops,
        vp_col(0) + vp_row(0),
        top..(top + rows + list_rows).min(screen_rows),
        width as usize,
        fill_style,
    );
    command_line.input.render(
        &mut ops,
        placeholder
            .as_ref()
            .map(|(text, color)| (text.as_str(), *color)),
        PROMPT,
        vp_col(0) + vp_row(top as u16),
        width,
        rows,
        true,
        (color_bg, color_fg, color_selection),
    );
    let Some(palette) = palette else {
        pipeline.push(ZOrder::Normal, ops);
        return;
    };
    let picked_bg = color_selection;
    // Keep the highlighted row in view when the list has to be cut short.
    let first = (palette.selected + 1).saturating_sub(list_rows);
    let lines: Vec<(bool, String)> = palette
        .entries
        .iter()
        .enumerate()
        .skip(first)
        .take(list_rows)
        .map(|(index, entry)| {
            let picked = index == palette.selected;
            let marker = if picked { " > " } else { "   " };
            (
                picked,
                format!("{marker}{}   {}", entry.label(), entry.detail()),
            )
        })
        .collect();
    for (offset, (picked, line)) in lines.iter().enumerate() {
        let bg = if *picked { picked_bg } else { color_bg };
        let style = color_fg.on(bg);
        let line = crate::tui::widgets::text_layout::truncate(line, width as usize);
        ops +=
            RenderOpCommon::MoveCursorPositionAbs(vp_col(0) + vp_row((top + rows + offset) as u16));
        ops += RenderOpCommon::ApplyColors(Some(style));
        ops += RenderOpIR::PaintTextWithAttributes(line.into(), Some(style));
    }
    pipeline.push(ZOrder::Normal, ops);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_or_alias_typed_alone_says_what_it_does() {
        let state = crate::tui::command_line::test_support::state_with_aliases();
        assert_eq!(
            command_hint("scan", &state).as_deref(),
            Some(" read the repository for instructions aimed at an agent")
        );
        assert_eq!(
            command_hint("trust", &state).as_deref(),
            Some(" allow agent turns in this repository")
        );
        assert_eq!(
            command_hint("mcp", &state).as_deref(),
            Some(" Installed: none")
        );
        assert_eq!(
            command_hint("mcp add", &state).as_deref(),
            Some(" [name] [program]")
        );
        assert_eq!(
            command_hint("mcp remove", &state).as_deref(),
            Some(" (no server installed)")
        );
        assert_eq!(command_hint("mcp add egui", &state), None);
        assert_eq!(command_hint("ci", &state).as_deref(), Some(" = cargo test"));
        assert_eq!(
            command_hint("poweroff", &state).as_deref(),
            Some(" = systemctl poweroff (config)")
        );
        assert_eq!(
            command_hint("alias foo", &state).as_deref(),
            Some(" <shell command>")
        );
    }

    #[test]
    fn palette_lists_commands_then_aliases_by_prefix() {
        let state = crate::tui::command_line::test_support::state_with_aliases();
        let names = |typed: &str| {
            palette_entries(typed, &state)
                .iter()
                .map(|entry| entry.name().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(""),
            [
                "after-agents",
                "alias",
                "all-features",
                "default-features",
                "env",
                "features",
                "highlight",
                "mcp",
                "restart",
                "scan",
                "theme",
                "trust",
                "untrust",
                "writes",
                "notify",
                "ci",
                "poweroff"
            ]
        );
        assert_eq!(names("a"), ["after-agents", "alias", "all-features"]);
        assert_eq!(names("m"), ["mcp"]);
        assert_eq!(names("t"), ["theme", "trust"]);
        assert_eq!(names("c"), ["ci"]);
        assert_eq!(names("n"), ["notify"]);
        assert_eq!(names("p"), ["poweroff"]);
        assert!(names("alias ").is_empty());
        assert!(names("!").is_empty());
        assert!(names("nothing").is_empty());
    }

    #[test]
    fn a_word_naming_an_entry_exactly_hides_the_palette() {
        let state = crate::tui::command_line::test_support::state_with_aliases();
        for typed in [
            "alias",
            "scan",
            "trust",
            "untrust",
            "after-agents",
            "notify",
            "ci",
        ] {
            assert!(palette_entries(typed, &state).is_empty(), "{typed}");
        }
    }

    #[test]
    fn tab_and_enter_complete_to_the_highlighted_entry() {
        use crate::tui::widgets::input_line::InputLine;
        let state = crate::tui::command_line::test_support::state_with_aliases();
        let completed = |text: &str, selected: usize| {
            let mut line = CommandLine {
                input: InputLine::with_text(text),
                origin: None,
                error: None,
                selected,
                touched: false,
            };
            line.accept(&palette_entries(text, &state));
            line.input.text().to_string()
        };
        assert_eq!(completed("", 0), "after-agents ");
        assert_eq!(completed("", 1), "alias ");
        assert_eq!(completed("", 4), "env ");
        assert_eq!(completed("", 6), "highlight ");
        assert_eq!(completed("", 7), "mcp ");
        assert_eq!(completed("", 14), "notify ");
        assert_eq!(completed("al", 0), "alias ");
        assert_eq!(completed("sc", 0), "scan");
        assert_eq!(completed("un", 0), "untrust");
        assert_eq!(completed("alias", 0), "alias");
    }

    #[test]
    fn tab_stays_with_the_line_when_the_palette_is_empty() {
        let mut state = crate::tui::command_line::test_support::state_with_aliases();
        state.command_line = Some(CommandLine::prefilled(None, "alias x"));
        assert!(palette_entries("alias x", &state).is_empty());
        let mut global_data = crate::tui::test_support::global_data(state);
        for key in [SpecialKey::Tab, SpecialKey::BackTab] {
            let event = InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(key),
            });
            assert!(CommandLine::handle_event(&event, &mut global_data));
        }
        assert!(global_data.state.command_line.is_some());
    }

    #[test]
    fn moving_the_highlight_wraps_over_commands_and_aliases() {
        let state = crate::tui::command_line::test_support::state_with_aliases();
        let entries = palette_entries("", &state).len();
        assert_eq!(entries, 17);
        let mut line = CommandLine::new(None);
        assert!(line.move_selection(true, entries));
        assert_eq!(line.selected, 1);
        line.selected = 16;
        assert!(line.move_selection(true, entries));
        assert_eq!(line.selected, 0);
        assert!(line.move_selection(false, entries));
        assert_eq!(line.selected, 16);
        assert!(!line.move_selection(true, palette_entries("nothing", &state).len()));
    }

    #[test]
    fn moving_the_cursor_forgets_the_highlight() {
        let mut state = crate::tui::command_line::test_support::state_with_a_file();
        state.command_line = Some(crate::tui::command_line::test_support::previewed_line(
            "!echo % && %d",
            &state,
        ));
        let mut global_data = crate::tui::test_support::global_data(state);
        let press = |key: SpecialKey| {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(key),
            })
        };
        for _ in 0..6 {
            CommandLine::handle_event(&press(SpecialKey::Left), &mut global_data);
        }
        for _ in 0..3 {
            CommandLine::handle_event(&press(SpecialKey::Tab), &mut global_data);
        }
        assert_eq!(
            global_data
                .state
                .command_line
                .as_ref()
                .map(|line| line.selected),
            Some(3)
        );
        // At the end of the line `%d` is the only form left, so index 3 would point nowhere.
        CommandLine::handle_event(&press(SpecialKey::End), &mut global_data);
        let line = global_data
            .state
            .command_line
            .as_ref()
            .expect("the line is open");
        assert_eq!((line.selected, line.touched), (0, false));
    }
}
