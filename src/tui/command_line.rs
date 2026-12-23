#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

const PROMPT: &str = ":";
const PLACEHOLDER: &str = "<shell command>";
/// The name of the command that marks lines of the file in focus: the file preview's `:` opens
/// the line with it typed.
pub(crate) const HIGHLIGHT: &str = "highlight";
const MAX_ROWS: usize = 10;
const MAX_LIST_ROWS: usize = 5;

/// A command of the line. Everything the line knows about it lives here: the palette lists
/// it and `run` is what the line does with what follows its name.
pub(crate) struct Command {
    pub(crate) name: &'static str,
    /// What the command expects after its name, as the palette spells it out.
    argument: &'static str,
    /// One line, used by the palette and by the placeholder of the command typed alone.
    description: &'static str,
    /// Whether a trailing `!` (`:restart!`) is accepted: any other command refuses it, so a
    /// typo such as `:scan!` does not pass silently.
    forceable: bool,
    run: fn(&mut CommandRun<'_>) -> Result<(), String>,
}

/// What a command is handed: the state it acts on, its argument, and the ways out.
struct CommandRun<'a> {
    state: &'a mut crate::tui::state::AppState,
    /// The text after the command's name, trimmed.
    argument: &'a str,
    /// The name was typed with a trailing `!`.
    force: bool,
    /// The file in focus, for the `%` placeholders.
    file: Option<&'a camino::Utf8Path>,
    /// The window focused when the line opened.
    origin: Option<crate::tui::pane_manager::Window>,
    /// The main thread's channel, which an MCP server reports its status through.
    main_tx: crate::signal::MainTx,
    /// The terminal a command asks for, applied once the line has closed.
    signal: Option<crate::signal::AppSignal>,
}

/// Every command the line runs, in the order the palette lists it.
const COMMANDS: [Command; 13] = [
    Command {
        name: crate::tui::after_agents::NAME,
        argument: "[shell command]",
        description: "run a shell command once the agents are done",
        forceable: false,
        run: run_after_agents,
    },
    Command {
        name: "alias",
        argument: "[name] [shell command]",
        description: "set, replace or remove a project alias",
        forceable: false,
        run: run_alias,
    },
    Command {
        name: "all-features",
        argument: "",
        description: "analyze every Cargo feature with rust-analyzer",
        forceable: false,
        run: run_all_features,
    },
    Command {
        name: "default-features",
        argument: "",
        description: "analyze the default Cargo features with rust-analyzer",
        forceable: false,
        run: run_default_features,
    },
    Command {
        name: "env",
        argument: "[auto | none | shell command]",
        description: "how the session loads this repository's environment",
        forceable: false,
        run: run_env,
    },
    Command {
        name: "features",
        argument: "[no-default] [feature...]",
        description: "choose the Cargo features rust-analyzer analyzes",
        forceable: false,
        run: run_features,
    },
    Command {
        name: HIGHLIGHT,
        argument: "[lines]",
        description: "mark lines of the file in focus: 12, 3-7, 1-3,8; bare clears",
        forceable: false,
        run: run_highlight,
    },
    Command {
        name: "mcp",
        argument: "[add <name> <program> | remove <name>]",
        description: "MCP servers of this repository",
        forceable: false,
        run: run_mcp,
    },
    Command {
        name: "restart",
        argument: "",
        description: "start the session's app again, with its environment loaded again; \
                      ! even while agent turns run",
        forceable: true,
        run: run_restart,
    },
    Command {
        name: "scan",
        argument: "",
        description: "read the repository for instructions aimed at an agent",
        forceable: false,
        run: run_scan,
    },
    Command {
        name: "theme",
        argument: "",
        description: "choose the color theme",
        forceable: false,
        run: run_theme,
    },
    Command {
        name: "trust",
        argument: "",
        description: "allow agent turns in this repository",
        forceable: false,
        run: run_trust,
    },
    Command {
        name: "untrust",
        argument: "",
        description: "forbid agent turns in this repository",
        forceable: false,
        run: run_untrust,
    },
];

/// An alias the palette offers: a name typed on the line, which opens its command in a
/// terminal. Aliases belong to the session, so they are only ever what the palette lists.
pub(crate) struct AliasRow {
    name: String,
    command: String,
    from_config: bool,
}

impl AliasRow {
    /// What the row says after the name: `= command`, marked when the config defines it.
    fn detail(&self) -> String {
        let origin = if self.from_config { " (config)" } else { "" };
        format!("= {}{origin}", self.command)
    }
}

/// One row of the palette, whatever it came from.
pub(crate) enum Entry {
    Command(&'static Command),
    Alias(AliasRow),
    Form { form: &'static Form, deferred: bool },
}

/// Expansion and completion both read this table, so a form cannot run without being
/// listed, nor be listed without running.
pub(crate) struct Form {
    typed: &'static str,
    short: Option<&'static str>,
    expansion: Expansion,
    description: &'static str,
}

enum Expansion {
    Literal,
    Project,
    File,
    Dir,
    Ancestor(&'static str),
}

impl Form {
    fn name(&self) -> &'static str {
        &self.typed[1..]
    }

    fn names(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.name()).chain(self.short.map(|short| &short[1..]))
    }

    fn needs_file(&self) -> bool {
        !matches!(self.expansion, Expansion::Literal | Expansion::Project)
    }
}

static FORMS: [Form; 6] = [
    Form {
        typed: "%",
        short: None,
        expansion: Expansion::File,
        description: "the file in focus",
    },
    Form {
        typed: "%dir",
        short: Some("%d"),
        expansion: Expansion::Dir,
        description: "the directory of the file in focus",
    },
    Form {
        typed: "%crate",
        short: Some("%c"),
        expansion: Expansion::Ancestor("Cargo.toml"),
        description: "the nearest directory holding Cargo.toml",
    },
    Form {
        typed: "%repo",
        short: Some("%r"),
        expansion: Expansion::Ancestor(crate::loader::GIT_DIR),
        description: "the nearest directory holding .git",
    },
    Form {
        typed: "%project",
        short: None,
        expansion: Expansion::Project,
        description: "the name of the repository directory",
    },
    Form {
        typed: "%%",
        short: None,
        expansion: Expansion::Literal,
        description: "a literal %",
    },
];

/// The form `s` starts with, whole, and the name it is typed as there: `%crate` is never
/// `%c` followed by `rate`. `%%` is the escape; a `%` no name follows is no form of its
/// own, and stands for the file.
fn form_at(s: &str) -> Option<(&'static Form, &'static str)> {
    FORMS.iter().find_map(|form| {
        form.names()
            .find(|name| !name.is_empty() && s.starts_with(name) && is_word_end(&s[name.len()..]))
            .map(|name| (form, name))
    })
}

struct TypedForm {
    start: usize,
    prefix: String,
}

/// The form the cursor is in: the `%` before it, and the name characters between. A `%`
/// that a preceding one escapes is not one, and neither is a bare `%` the `%` after the
/// cursor pairs with. A name holding anything but lowercase letters and `_` ends the form
/// instead of opening the palette on it, and so does a word character after the cursor:
/// the expansion would not read the token as a form either, so taking one would rewrite it.
fn typed_form(text: &str, cursor: usize) -> Option<TypedForm> {
    let is_name = |c: char| c.is_ascii_lowercase() || c == '_';
    let before = text.get(..cursor)?;
    let start = before.rfind('%')?;
    let name = before.get(start + 1..)?;
    if !name.chars().all(is_name) {
        return None;
    }
    let escaped = before[..start]
        .chars()
        .rev()
        .take_while(|c| *c == '%')
        .count()
        % 2
        == 1;
    let after = text.get(cursor..)?;
    if escaped || !is_word_end(after) || (name.is_empty() && after.starts_with('%')) {
        return None;
    }
    Some(TypedForm {
        start,
        prefix: name.to_string(),
    })
}

/// Whether the line hands its command on to run later: an alias is expanded where it runs,
/// not where it is typed, so the preview in focus now says nothing about its forms.
fn alias_definition(typed: &str) -> bool {
    let Some(rest) = typed.trim_start().strip_prefix("alias") else {
        return false;
    };
    rest.starts_with(char::is_whitespace)
        && rest.trim_start().split_once(char::is_whitespace).is_some()
}

/// Whether the line runs a shell command, the only place a form expands.
fn shell_context(typed: &str, state: &crate::tui::state::AppState) -> bool {
    let typed = typed.trim_start();
    if typed.starts_with('!') || alias_definition(typed) {
        return true;
    }
    let Some((word, _rest)) = typed.split_once(char::is_whitespace) else {
        return false;
    };
    if word == crate::tui::after_agents::NAME {
        return true;
    }
    // A command of the same name runs instead of the alias, so its argument is no shell command.
    !COMMANDS.iter().any(|command| command.name == word) && is_alias(state, word)
}

/// The file the line stands for: the one in the preview it was opened from, which is the
/// one expanding reads, however focus moves meanwhile.
fn preview_file(
    state: &crate::tui::state::AppState,
    origin: Option<crate::tui::pane_manager::Window>,
) -> Option<camino::Utf8PathBuf> {
    use crate::tui::pane_manager::Window;
    match origin? {
        Window::FilePreview(key) => state.files.load().get(key.0).map(|file| file.path.clone()),
        _ => None,
    }
}

fn form_entries(
    text: &str,
    cursor: usize,
    origin: Option<crate::tui::pane_manager::Window>,
    state: &crate::tui::state::AppState,
) -> Vec<Entry> {
    let Some(form) = typed_form(text, cursor) else {
        return Vec::new();
    };
    let deferred = alias_definition(text);
    let has_file = preview_file(state, origin).is_some();
    let mut forms: Vec<&'static Form> = FORMS
        .iter()
        .filter(|candidate| {
            candidate
                .names()
                .any(|name| name.starts_with(form.prefix.as_str()))
        })
        .filter(|candidate| deferred || has_file || !candidate.needs_file())
        .collect();
    // A form typed whole stays listed, since `%d` begins `%dir` too, but comes first: the
    // highlight starts on what is typed, so Enter runs it.
    forms.sort_by_key(|candidate| !candidate.names().any(|name| name == form.prefix));
    forms
        .into_iter()
        .map(|form| Entry::Form { form, deferred })
        .collect()
}

fn completion_entries(line: &CommandLine, state: &crate::tui::state::AppState) -> Vec<Entry> {
    let text = line.input.text();
    let cursor = line.input.cursor_byte();
    if shell_context(text, state) && typed_form(text, cursor).is_some() {
        form_entries(text, cursor, line.origin, state)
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

/// The aliases of the repository, project ones first, the config's shadowed by them.
fn alias_rows(state: &crate::tui::state::AppState) -> Vec<AliasRow> {
    state
        .project_aliases
        .iter()
        .map(|alias| AliasRow {
            name: alias.name.clone(),
            command: alias.command.clone(),
            from_config: false,
        })
        .chain(
            state
                .config_aliases
                .iter()
                .filter(|alias| {
                    !state
                        .project_aliases
                        .iter()
                        .any(|own| own.name == alias.name)
                })
                .map(|alias| AliasRow {
                    name: alias.name.clone(),
                    command: alias.command.clone(),
                    from_config: true,
                }),
        )
        .collect()
}

/// Whether `word` names a project or config alias.
fn is_alias(state: &crate::tui::state::AppState, word: &str) -> bool {
    state
        .project_aliases
        .iter()
        .chain(&state.config_aliases)
        .any(|alias| alias.name == word)
}

/// The palette's entries for the first word `typed`: the commands, then the aliases, whose
/// names are prefix-matched too since typing one is how it runs. Only while that word is
/// being typed — once it is followed by a space the line takes an argument, and once it
/// names something exactly the line's own hint says more than a one-line description.
fn palette_entries(typed: &str, state: &crate::tui::state::AppState) -> Vec<Entry> {
    if typed.contains(char::is_whitespace) || typed.starts_with('!') {
        return Vec::new();
    }
    if COMMANDS.iter().any(|command| command.name == typed) || is_alias(state, typed) {
        return Vec::new();
    }
    let mut entries: Vec<Entry> = COMMANDS
        .iter()
        .filter(|command| command.name.starts_with(typed))
        .map(Entry::Command)
        .collect();
    entries.extend(
        alias_rows(state)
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
                let Some(typed) = typed_form(self.input.text(), cursor) else {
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
                typed_form(self.input.text(), cursor).is_some_and(|typed| {
                    if self.touched {
                        form.name() == typed.prefix
                    } else {
                        typed.prefix.is_empty() || form.names().any(|name| name == typed.prefix)
                    }
                })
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
            global_data.state.mouse_drag_active = false;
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
        // Only the keys that walk or take the palette look for its entries: a mouse move
        // over the line repaints it, and matching every command and alias for that is
        // work a frame does not need.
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
                    crate::tui::command_line::run_command_line(global_data);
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
                    global_data.state.mouse_drag_active = command_line.input.selecting();
                    return true;
                }
                // A mouse event the input does not take means its release was lost.
                if command_line.input.selecting() {
                    command_line.input.cancel_select();
                    global_data.state.mouse_drag_active = false;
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

/// Runs the typed command: the command line closes, or stays open with the error.
fn run_command_line(
    global_data: &mut GlobalData<crate::tui::state::AppState, crate::signal::AppSignal>,
) {
    let main_tx = global_data.main_thread_channel_sender.clone();
    let state = &mut global_data.state;
    let Some(command_line) = state.command_line.as_ref() else {
        return;
    };
    let text = command_line.input.text().to_string();
    if text.trim().is_empty() {
        state.command_line = None;
        return;
    }
    let origin = command_line.origin;
    let file = preview_file(state, origin);
    let word = text.split_whitespace().next().unwrap_or_default();
    let argument = text
        .trim_start()
        .strip_prefix(word)
        .unwrap_or_default()
        .trim();
    let mut run = CommandRun {
        state,
        argument,
        force: false,
        file: file.as_deref(),
        origin,
        main_tx,
        signal: None,
    };
    let outcome = match find_command(word) {
        Some((command, true)) if !command.forceable => {
            Err(format!("{} does not take !", command.name))
        }
        Some((command, force)) => {
            run.force = force;
            (command.run)(&mut run)
        }
        None if word.starts_with('!') => shell_signal(
            text.trim().trim_start_matches('!'),
            file.as_deref(),
            run.state,
        )
        .map(|signal| run.signal = Some(signal)),
        // A name the palette lists as an alias opens its command in a terminal: typing the
        // name is how it runs, so the palette must not offer what the line would refuse.
        None if is_alias(run.state, word) => {
            shell_signal(&text, file.as_deref(), run.state).map(|signal| run.signal = Some(signal))
        }
        None => Err(format!(
            "unknown command: {}",
            text.trim().lines().next().unwrap_or_default()
        )),
    };
    match outcome {
        Ok(()) => {
            let signal = run.signal.take();
            state.command_line = None;
            if let Some(signal) = signal {
                crate::signal::send(&global_data.main_thread_channel_sender, signal);
            }
        }
        Err(error) => {
            if let Some(command_line) = state.command_line.as_mut() {
                command_line.error = Some(error);
            }
        }
    }
}

/// The command a word names, and whether it ends with the `!` that forces it. A leading `!`
/// is a shell command, never a name.
fn find_command(word: &str) -> Option<(&'static Command, bool)> {
    if let Some(command) = COMMANDS.iter().find(|command| command.name == word) {
        return Some((command, false));
    }
    let name = word.strip_suffix('!')?;
    COMMANDS
        .iter()
        .find(|command| command.name == name)
        .map(|command| (command, true))
}

fn run_after_agents(run: &mut CommandRun<'_>) -> Result<(), String> {
    use crate::tui::after_agents::AfterAgents;
    if run.argument.is_empty() {
        run.state.after_agents = None;
        return Ok(());
    }
    let (scope, argument) = after_agents_scope(run.argument)?;
    let command = resolve_alias(run.state, argument);
    let expanded = expand_placeholders(&command, run.file, &run.state.root)?;
    run.state.after_agents = Some(AfterAgents::Pending {
        command: expanded,
        scope,
        seen_busy: false,
    });
    Ok(())
}

/// A leading `--here` limits the command to this session's turns.
fn after_agents_scope(argument: &str) -> Result<(crate::tui::after_agents::Scope, &str), String> {
    use crate::tui::after_agents::Scope;
    let Some(rest) = argument.strip_prefix("--here") else {
        return Ok((Scope::All, argument));
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return Ok((Scope::All, argument));
    }
    match rest.trim() {
        "" => Err("after-agents --here needs a command".to_string()),
        command => Ok((Scope::Here, command)),
    }
}

fn run_alias(run: &mut CommandRun<'_>) -> Result<(), String> {
    set_alias(run.state, run.argument)
}

/// Marks lines of the file preview the line opened from, and scrolls to them.
fn run_highlight(run: &mut CommandRun<'_>) -> Result<(), String> {
    use crate::tui::pane_manager::Window;
    let Some(Window::FilePreview(key)) = run.origin else {
        return Err("highlight needs a file preview in focus".to_string());
    };
    if run.argument.is_empty() {
        if !run.state.highlights(key).lines.is_empty() {
            run.state.set_highlights(key, Vec::new());
            run.state.mark_session_dirty();
        }
        return Ok(());
    }
    let max = crate::tui::panes::preview::line_count(run.state, key);
    let ranges = parse_line_ranges(run.argument, max)
        .ok_or_else(|| "highlight: expected lines like 12, 3-7 or 1-3,8".to_string())?;
    crate::tui::panes::preview::scroll_to_ranges(run.state, key, &ranges);
    run.state.set_highlights(key, ranges);
    run.state.mark_session_dirty();
    Ok(())
}

/// The ranges `text` names, comma-separated lines (`12`) or ranges (`3-7`) of a file of
/// `max` lines; a range ending past the last line is cut to it, one starting past it is
/// skipped, and what is not a line number is skipped. `None` when nothing
/// is left.
fn parse_line_ranges(
    text: &str,
    max: usize,
) -> Option<Vec<crate::tui::file_highlights::LineRange>> {
    if max == 0 {
        return None;
    }
    let mut ranges = Vec::new();
    for spec in text.split(',').map(str::trim) {
        if let Some((start, end)) = spec.split_once('-') {
            let (Ok(start), Ok(end)) = (start.trim().parse::<usize>(), end.trim().parse::<usize>())
            else {
                continue;
            };
            let (low, high) = (start.min(end), start.max(end));
            if low > 0 && low <= max {
                ranges.push((low, high.min(max)).into());
            }
        } else if let Ok(line) = spec.parse::<usize>()
            && line > 0
            && line <= max
        {
            ranges.push((line, line).into());
        }
    }
    (!ranges.is_empty()).then_some(ranges)
}

fn run_all_features(run: &mut CommandRun<'_>) -> Result<(), String> {
    use crate::lsp::CargoFeatureSelection;
    select_features(run, CargoFeatureSelection::All)
}

fn run_default_features(run: &mut CommandRun<'_>) -> Result<(), String> {
    use crate::lsp::CargoFeatureSelection;
    select_features(run, CargoFeatureSelection::Default)
}

fn run_features(run: &mut CommandRun<'_>) -> Result<(), String> {
    use crate::lsp::CargoFeatureSelection;
    let mut tokens = run.argument.split_whitespace().peekable();
    let no_default_features = tokens.next_if_eq(&"no-default").is_some();
    let features: Vec<String> = tokens.map(str::to_string).collect();
    if features.is_empty() && !no_default_features {
        return Err("features: expected at least one feature (or `no-default`)".to_string());
    }
    select_features(
        run,
        CargoFeatureSelection::Explicit {
            no_default_features,
            features,
        },
    )
}

/// Asks for rust-analyzer to restart with `selection`, once the line has closed.
fn select_features(
    run: &mut CommandRun<'_>,
    selection: crate::lsp::CargoFeatureSelection,
) -> Result<(), String> {
    use crate::signal::AppSignal;
    if crate::lsp::disabled() {
        return Err("rust-analyzer is disabled (EXPLORER_NO_LSP)".to_string());
    }
    run.signal = Some(AppSignal::SetCargoFeatures(selection));
    Ok(())
}

/// Failures are the line's error; a started server is reported in the tree's notice.
fn run_mcp(run: &mut CommandRun<'_>) -> Result<(), String> {
    use crate::agent::mcp::McpServerDecl;
    let words: Vec<&str> = run.argument.split_whitespace().collect();
    match words.as_slice() {
        ["add", name, program] => {
            check_server_name(name, &run.state.mcp_servers)?;
            let decl = McpServerDecl {
                name: name.to_string(),
                program: program.to_string(),
            };
            let notify = crate::agent::mcp::notify(run.main_tx.clone());
            run.state.mcp.start(&decl, notify);
            run.state.mcp_servers.push(decl);
            run.state
                .tree_view
                .announced_starts
                .insert(name.to_string());
            run.state.tree_view.notice = Some(format!("{name}: starting"));
            run.state.mark_session_dirty();
            Ok(())
        }
        ["add", ..] => Err("usage: mcp add <name> <program>".to_string()),
        ["remove", name] => {
            if !run
                .state
                .mcp_servers
                .iter()
                .any(|server| server.name == *name)
            {
                return Err(format!("{name}: no such server"));
            }
            run.state.mcp_servers.retain(|server| server.name != *name);
            run.state.mcp.remove(name);
            run.state.tree_view.announced_starts.remove(*name);
            run.state.tree_view.notice = Some(format!("{name}: removed"));
            run.state.mark_session_dirty();
            Ok(())
        }
        ["remove", ..] => Err("usage: mcp remove <name>".to_string()),
        _ => Err("usage: mcp add <name> <program> | mcp remove <name>".to_string()),
    }
}

/// Why `name` cannot name a new MCP server: its tools are `mcp__<name>__<tool>`.
fn check_server_name(
    name: &str,
    servers: &[crate::agent::mcp::McpServerDecl],
) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !name.chars().all(allowed) || name.contains("__") {
        return Err(format!(
            "{name}: a server name holds only letters, digits, `_` and `-`, and no `__`"
        ));
    }
    if servers.iter().any(|server| server.name == name) {
        return Err(format!("{name}: a server has this name already"));
    }
    Ok(())
}

fn run_env(run: &mut CommandRun<'_>) -> Result<(), String> {
    set_environment(run.state, run.argument)
}

/// Shows the setting, or changes it. The daemon reads it before it starts the app, so the
/// running session keeps the environment it has.
fn set_environment(state: &mut crate::tui::state::AppState, argument: &str) -> Result<(), String> {
    use crate::environment::EnvironmentOverride;
    let wanted = match argument {
        "" => {
            state.tree_view.notice = Some(format!("environment: {}", state.environment));
            return Ok(());
        }
        "auto" => EnvironmentOverride::Auto,
        "none" => EnvironmentOverride::None,
        command => EnvironmentOverride::Command(command.to_string()),
    };
    if state.environment == wanted {
        return Err(format!("the environment is already {wanted}"));
    }
    state.environment = wanted;
    state.mark_session_dirty();
    state.tree_view.notice = Some(format!(
        "environment: {}; applies after :restart",
        state.environment
    ));
    Ok(())
}

/// Asks the daemon for a new app: it loads the environment again and starts it on a fresh
/// pty, so the terminal stays attached. Everything the app holds goes with it, except what
/// its session file records.
fn run_restart(run: &mut CommandRun<'_>) -> Result<(), String> {
    if !crate::cli::in_session() {
        return Err("not in a session: nothing to restart".to_string());
    }
    if !run.force
        && let Some(blockers) = restart_blockers(run.state)
    {
        return Err(format!("{blockers}; :restart! to restart anyway"));
    }
    restart(run.state, &run.main_tx);
    Ok(())
}

/// What a restart would end: running agent turns, recorded as cut short, and queued prompts,
/// which go back to being drafts of their windows. Terminal panes do not count, since the
/// session reopens each of them in its directory.
fn restart_blockers(state: &crate::tui::state::AppState) -> Option<String> {
    let running = match state.running_turns.len() {
        0 => None,
        1 => Some("1 agent turn running".to_string()),
        turns => Some(format!("{turns} agent turns running")),
    };
    let queued = match state.queued_turns.len() {
        0 => None,
        1 => Some("1 prompt queued".to_string()),
        prompts => Some(format!("{prompts} prompts queued")),
    };
    let blockers: Vec<String> = running.into_iter().chain(queued).collect();
    (!blockers.is_empty()).then(|| blockers.join(", "))
}

/// Leaves the main loop for a restart, which saves the session on its way out. Only in a
/// session: outside one there is no daemon to start the app again.
fn restart(state: &mut crate::tui::state::AppState, main_tx: &crate::signal::MainTx) {
    state.restart_requested = true;
    let main_tx = main_tx.clone();
    tokio::spawn(async move {
        let _ = main_tx
            .send(r3bl_tui::TerminalWindowMainThreadSignal::Exit)
            .await;
    });
}

fn run_scan(run: &mut CommandRun<'_>) -> Result<(), String> {
    scan_into_report(run.state);
    Ok(())
}

/// The picker is a modal of its own, so it outlives the line closing behind it.
fn run_theme(run: &mut CommandRun<'_>) -> Result<(), String> {
    crate::tui::modal::theme_picker::open(run.state);
    Ok(())
}

fn run_trust(run: &mut CommandRun<'_>) -> Result<(), String> {
    set_trust(run.state, true)?;
    // Trusting is what lets the flake load, and the daemon reads the flag only when it starts
    // the app.
    if flake_is_auto(run.state) {
        match trust_outcome(run.state, crate::cli::in_session()) {
            TrustOutcome::Restart => restart(run.state, &run.main_tx),
            TrustOutcome::Notice(notice) => run.state.tree_view.notice = Some(notice.to_string()),
        }
    }
    Ok(())
}

fn run_untrust(run: &mut CommandRun<'_>) -> Result<(), String> {
    set_trust(run.state, false)?;
    if flake_is_auto(run.state) {
        run.state.tree_view.notice =
            Some("untrusted; flake.nix stays loaded until the session restarts".to_string());
    }
    Ok(())
}

/// Whether the session file's `auto` would load this repository's flake: the one setting
/// that a trust change moves.
fn flake_is_auto(state: &crate::tui::state::AppState) -> bool {
    use crate::environment::EnvironmentOverride;
    state.environment == EnvironmentOverride::Auto && state.root.join("flake.nix").is_file()
}

/// What trusting does to a running session.
#[derive(Debug, PartialEq, Eq)]
enum TrustOutcome {
    /// Start the app again, which loads the flake this time.
    Restart,
    /// A restart would end work (`restart_blockers`), so it waits for `:restart`. A turn
    /// started before an `:untrust` still runs, so turns count too, and so do queued prompts,
    /// which would lose their place in the queue.
    Notice(&'static str),
}

/// A separate instance has no daemon to start the app again, so it says when the flake loads
/// instead.
fn trust_outcome(state: &crate::tui::state::AppState, in_session: bool) -> TrustOutcome {
    match (in_session, restart_blockers(state).is_some()) {
        (false, _) => TrustOutcome::Notice("trusted; flake.nix loads at the next session start"),
        (true, true) => TrustOutcome::Notice("trusted; flake.nix loads after :restart"),
        (true, false) => TrustOutcome::Restart,
    }
}

/// Scans the repository and shows what it found in a report window. Runs in place: a scan
/// of a large repository takes a fraction of a second, and nothing is written anywhere.
fn scan_into_report(state: &mut crate::tui::state::AppState) {
    use crate::scan::Severity;
    use crate::tui::panes::report_pane::ReportComponent;
    let report = crate::scan::scan(&state.root);
    let danger = report.count(Severity::Danger);
    let title = match danger {
        0 => "Repository scan: nothing hidden found".to_string(),
        1 => "Repository scan: 1 danger finding".to_string(),
        count => format!("Repository scan: {count} danger findings"),
    };
    ReportComponent::show(state, title, report.to_markdown());
}

/// Allows or forbids agent turns in this repository, for the session this writes.
fn set_trust(state: &mut crate::tui::state::AppState, trusted: bool) -> Result<(), String> {
    if state.trusted == trusted {
        return Err(if trusted {
            "this repository is already trusted".to_string()
        } else {
            "this repository is not trusted".to_string()
        });
    }
    state.trusted = trusted;
    state.mark_session_dirty();
    Ok(())
}

/// Sets, replaces or (with no command) removes a project alias.
fn set_alias(state: &mut crate::tui::state::AppState, argument: &str) -> Result<(), String> {
    use crate::config::Alias;
    let Some((name, command)) = argument
        .split_once(char::is_whitespace)
        .map(|(name, command)| (name, command.trim()))
        .or((!argument.is_empty()).then_some((argument, "")))
    else {
        return Ok(());
    };
    if command.is_empty() {
        if state.project_aliases.iter().any(|alias| alias.name == name) {
            state.project_aliases.retain(|alias| alias.name != name);
        } else if state.config_aliases.iter().any(|alias| alias.name == name) {
            return Err(format!("{name} is defined in config.kdl"));
        } else {
            return Err(format!("no alias {name}"));
        }
    } else if let Some(alias) = state
        .project_aliases
        .iter_mut()
        .find(|alias| alias.name == name)
    {
        alias.command = command.to_string();
    } else {
        state.project_aliases.push(Alias {
            name: name.to_string(),
            command: command.to_string(),
        });
    }
    state.mark_session_dirty();
    Ok(())
}

/// `text` with its first word replaced by the alias it names, the project's before the
/// config's; the rest is appended as typed. A miss returns `text` unchanged.
fn resolve_alias(state: &crate::tui::state::AppState, text: &str) -> String {
    let trimmed = text.trim_start();
    let (word, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((word, rest)) => (word, rest.trim_start()),
        None => (trimmed, ""),
    };
    let alias = state
        .project_aliases
        .iter()
        .chain(&state.config_aliases)
        .find(|alias| alias.name == word);
    match alias {
        Some(alias) if rest.is_empty() => alias.command.clone(),
        Some(alias) => format!("{} {rest}", alias.command),
        None => text.to_string(),
    }
}

/// ` · aliases: a, b` for the placeholder of the commands that take a shell command.
fn aliases_suffix(state: &crate::tui::state::AppState) -> String {
    let mut names: Vec<&str> = Vec::new();
    for alias in state.project_aliases.iter().chain(&state.config_aliases) {
        if !names.contains(&alias.name.as_str()) {
            names.push(&alias.name);
        }
    }
    if names.is_empty() {
        String::new()
    } else {
        format!(" · aliases: {}", names.join(", "))
    }
}

/// The placeholder for what is typed: what a command expects, and the aliases in force.
fn command_hint(typed: &str, state: &crate::tui::state::AppState) -> Option<String> {
    use crate::tui::pane_manager::Window;
    let mut words = typed.split_whitespace();
    let hint = match (words.next()?, words.next(), words.next()) {
        ("!", None, _) if typed == "!" => {
            format!("{PLACEHOLDER}{}", aliases_suffix(state))
        }
        (crate::tui::after_agents::NAME, None, _) => format!(
            "{}{}",
            crate::tui::after_agents::hint(state.after_agents.as_ref()),
            aliases_suffix(state)
        ),
        ("alias", None, _) => {
            let entries: Vec<String> = alias_rows(state)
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
        (HIGHLIGHT, None, _) => {
            let current = match state.command_line.as_ref().and_then(|line| line.origin) {
                Some(Window::FilePreview(key)) => state.highlights(key).lines.as_slice(),
                _ => &[],
            };
            if current.is_empty() {
                "[lines] 12, 3-7, 1-3,8".to_string()
            } else {
                format!("current: {}", format_line_ranges(current))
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
        (name, None, _) => match find_command(name) {
            Some((command, _)) => command.description.to_string(),
            None => alias_rows(state)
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
    for row_idx in top..(top + rows + list_rows).min(screen_rows) {
        ops += RenderOpCommon::MoveCursorPositionAbs(vp_col(0) + vp_row(row_idx as u16));
        ops += RenderOpCommon::ApplyColors(Some(fill_style));
        ops += RenderOpIR::PaintTextWithAttributes(
            " ".repeat(width as usize).as_str().into(),
            Some(fill_style),
        );
    }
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

/// The terminal a `!` command opens: a plain shell when the command is empty.
fn shell_signal(
    shell_cmd: &str,
    file: Option<&camino::Utf8Path>,
    state: &crate::tui::state::AppState,
) -> Result<crate::signal::AppSignal, String> {
    use crate::signal::AppSignal;
    let cmd = if shell_cmd.is_empty() {
        None
    } else {
        Some(expand_placeholders(
            &resolve_alias(state, shell_cmd),
            file,
            &state.root,
        )?)
    };
    Ok(AppSignal::OpenTerminal {
        cmd,
        cwd: state.root.to_path_buf(),
    })
}

/// Wraps a string in single quotes for safe embedding in a `/bin/sh -c` command string.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Returns true if `s` does not start with an alphanumeric character or `_`,
/// i.e. the previous token ended at a word boundary.
fn is_word_end(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_alphanumeric() || c == '_')
}

/// Finds the nearest ancestor directory of `file_path` that contains `marker`.
fn find_ancestor_with(file_path: &camino::Utf8Path, marker: &str) -> Option<camino::Utf8PathBuf> {
    let mut dir = file_path.parent()?;
    loop {
        if dir.join(marker).exists() {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
}

fn expand_placeholders(
    cmd: &str,
    file: Option<&camino::Utf8Path>,
    root: &camino::Utf8Path,
) -> Result<String, String> {
    let mut result = String::with_capacity(cmd.len());
    let mut s = cmd;
    while let Some(pct) = s.find('%') {
        result.push_str(&s[..pct]);
        s = &s[pct + 1..];
        if let Some(rest) = s.strip_prefix('%') {
            result.push('%');
            s = rest;
            continue;
        }
        let Some((form, name)) = form_at(s) else {
            let file = file.ok_or_else(|| "% needs a file preview in focus".to_string())?;
            result.push_str(&sh_quote(file.strip_prefix(root).unwrap_or(file).as_str()));
            continue;
        };
        s = &s[name.len()..];
        result.push_str(&expand_form(form, file, root)?);
    }
    result.push_str(s);
    Ok(result)
}

fn expand_form(
    form: &Form,
    file: Option<&camino::Utf8Path>,
    root: &camino::Utf8Path,
) -> Result<String, String> {
    let quoted = |path: &camino::Utf8Path| sh_quote(path.as_str());
    let in_focus = || file.ok_or_else(|| "% needs a file preview in focus".to_string());
    Ok(match form.expansion {
        Expansion::Literal => "%".to_string(),
        Expansion::Project => sh_quote(root.file_name().unwrap_or_default()),
        Expansion::File => {
            let file = in_focus()?;
            quoted(file.strip_prefix(root).unwrap_or(file))
        }
        Expansion::Dir => {
            let file = in_focus()?;
            let parent = file.parent().unwrap_or(file);
            quoted(parent.strip_prefix(root).unwrap_or(parent))
        }
        Expansion::Ancestor(marker) => {
            let file = in_focus()?;
            let found = find_ancestor_with(file, marker)
                .ok_or_else(|| format!("no {marker} found (needed by {})", form.typed))?;
            quoted(&found)
        }
    })
}

/// The 1-indexed line ranges of `ranges` as the `highlight` command writes them:
/// `12`, `3-7`, `1-3, 8`.
pub(crate) fn format_line_ranges(ranges: &[crate::tui::file_highlights::LineRange]) -> String {
    ranges
        .iter()
        .map(
            |&crate::tui::file_highlights::LineRange {
                 first: lo,
                 last: hi,
             }| {
                if lo == hi {
                    lo.to_string()
                } else {
                    format!("{lo}-{hi}")
                }
            },
        )
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn here_limits_after_agents_to_this_session() {
        use crate::tui::after_agents::Scope;
        assert_eq!(after_agents_scope("git push"), Ok((Scope::All, "git push")));
        assert_eq!(
            after_agents_scope("--here  git push"),
            Ok((Scope::Here, "git push"))
        );
        assert_eq!(
            after_agents_scope("--herefoo"),
            Ok((Scope::All, "--herefoo"))
        );
        assert!(after_agents_scope("--here").is_err());
    }

    #[test]
    fn line_ranges_are_formatted_as_the_command_writes_them() {
        assert_eq!(super::format_line_ranges(&[]), "");
        assert_eq!(
            super::format_line_ranges(&[crate::tui::file_highlights::LineRange::from((12, 12))]),
            "12"
        );
        assert_eq!(
            super::format_line_ranges(&[crate::tui::file_highlights::LineRange::from((3, 7))]),
            "3-7"
        );
        assert_eq!(
            super::format_line_ranges(&[
                crate::tui::file_highlights::LineRange::from((1, 3)),
                crate::tui::file_highlights::LineRange::from((8, 8))
            ]),
            "1-3, 8"
        );
    }

    #[test]
    fn double_percent_is_a_literal_percent() {
        let root = camino::Utf8Path::new("/repo");
        let file = camino::Utf8Path::new("/repo/src/main.rs");
        assert_eq!(
            expand_placeholders("date +%%Y %", Some(file), root),
            Ok("date +%Y 'src/main.rs'".to_string())
        );
        assert_eq!(
            expand_placeholders("printf '%%s\\n' x", None, root),
            Ok("printf '%s\\n' x".to_string())
        );
    }

    #[test]
    fn project_is_the_root_directory_name_and_needs_no_file() {
        let root = camino::Utf8Path::new("/home/me/my repo");
        let file = camino::Utf8Path::new("/home/me/my repo/src/main.rs");
        assert_eq!(
            expand_placeholders("notify-send %project", None, root),
            Ok("notify-send 'my repo'".to_string())
        );
        assert_eq!(
            expand_placeholders("echo %project %", Some(file), root),
            Ok("echo 'my repo' 'src/main.rs'".to_string())
        );
    }

    fn alias(name: &str, command: &str) -> crate::config::Alias {
        use crate::config::Alias;
        Alias {
            name: name.to_string(),
            command: command.to_string(),
        }
    }

    fn state_with_aliases() -> crate::tui::state::AppState {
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

    #[test]
    fn alias_takes_the_rest_as_typed() {
        let state = state_with_aliases();
        assert_eq!(resolve_alias(&state, "poweroff"), "systemctl poweroff");
        assert_eq!(
            resolve_alias(&state, "notify  \"build done\" now "),
            "echo project \"build done\" now "
        );
        assert_eq!(resolve_alias(&state, "notifying x"), "notifying x");
        assert_eq!(resolve_alias(&state, " git push "), " git push ");
    }

    #[test]
    fn only_the_first_word_is_an_alias() {
        let state = state_with_aliases();
        assert_eq!(resolve_alias(&state, "ls && poweroff"), "ls && poweroff");
    }

    #[test]
    fn alias_sets_replaces_and_removes_a_project_alias() {
        let mut state = state_with_aliases();
        set_alias(&mut state, "triple cargo nextest run").unwrap();
        assert_eq!(state.project_aliases.len(), 3);
        assert_eq!(state.project_aliases[2].command, "cargo nextest run");
        set_alias(&mut state, "triple cargo test").unwrap();
        assert_eq!(state.project_aliases.len(), 3);
        assert_eq!(state.project_aliases[2].command, "cargo test");
        set_alias(&mut state, "triple").unwrap();
        assert_eq!(state.project_aliases.len(), 2);
        assert!(state.session_dirty);
    }

    #[test]
    fn env_shows_sets_and_refuses_the_current_setting() {
        use crate::environment::EnvironmentOverride;
        let mut state = state_with_aliases();
        set_environment(&mut state, "").unwrap();
        assert_eq!(state.tree_view.notice.as_deref(), Some("environment: auto"));
        assert!(!state.session_dirty);
        set_environment(&mut state, "direnv exec .").unwrap();
        assert_eq!(
            state.environment,
            EnvironmentOverride::Command("direnv exec .".to_string())
        );
        assert!(state.session_dirty);
        assert!(
            state
                .tree_view
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains(":restart"))
        );
        set_environment(&mut state, "none").unwrap();
        assert_eq!(state.environment, EnvironmentOverride::None);
        assert!(set_environment(&mut state, "none").is_err());
        set_environment(&mut state, "auto").unwrap();
        assert_eq!(state.environment, EnvironmentOverride::Auto);
    }

    #[test]
    fn trusting_restarts_the_session_only_when_nothing_a_restart_would_end_is_running() {
        use crate::agent::Mode;
        use crate::environment::EnvironmentOverride;
        let dir = tempfile::tempdir().unwrap();
        let root = camino::Utf8Path::from_path(dir.path()).unwrap();
        let mut state = state_with_aliases();
        state.root = root.to_owned();

        let separate = TrustOutcome::Notice("trusted; flake.nix loads at the next session start");
        assert_eq!(trust_outcome(&state, false), separate);

        std::fs::write(root.join("flake.nix"), "{}").unwrap();
        assert_eq!(trust_outcome(&state, false), separate);
        assert_eq!(trust_outcome(&state, true), TrustOutcome::Restart);

        let (pane, _rx) = crate::tui::state::TerminalPane::for_test(r3bl_tui::VPSize::default());
        state
            .terminal_panes
            .insert(1, std::sync::Arc::new(parking_lot::Mutex::new(pane)));
        assert_eq!(trust_outcome(&state, true), TrustOutcome::Restart);
        state.running_turns.insert(
            crate::conversation::NodeId::new("node"),
            crate::agent::turn::TurnHandle::for_test(Mode::Feedback, ""),
        );
        assert_eq!(
            trust_outcome(&state, true),
            TrustOutcome::Notice("trusted; flake.nix loads after :restart")
        );
        state.running_turns.clear();
        state.queued_turns.push(crate::tui::state::PendingTurn {
            window: 1,
            parent: None,
            hold_until: None,
        });
        assert_eq!(
            trust_outcome(&state, true),
            TrustOutcome::Notice("trusted; flake.nix loads after :restart")
        );

        state.environment = EnvironmentOverride::None;
        assert!(!flake_is_auto(&state));
    }

    #[test]
    fn a_restart_names_what_it_would_end() {
        use crate::agent::Mode;
        let mut state = state_with_aliases();
        assert_eq!(restart_blockers(&state), None);
        let (pane, _rx) = crate::tui::state::TerminalPane::for_test(r3bl_tui::VPSize::default());
        state
            .terminal_panes
            .insert(1, std::sync::Arc::new(parking_lot::Mutex::new(pane)));
        assert_eq!(restart_blockers(&state), None);
        state.running_turns.insert(
            crate::conversation::NodeId::new("node"),
            crate::agent::turn::TurnHandle::for_test(Mode::Commit, ""),
        );
        assert_eq!(
            restart_blockers(&state).as_deref(),
            Some("1 agent turn running")
        );
        state.running_turns.insert(
            crate::conversation::NodeId::new("other"),
            crate::agent::turn::TurnHandle::for_test(Mode::Feedback, ""),
        );
        assert_eq!(
            restart_blockers(&state).as_deref(),
            Some("2 agent turns running")
        );
        let queued = |window| crate::tui::state::PendingTurn {
            window,
            parent: None,
            hold_until: None,
        };
        state.queued_turns.push(queued(1));
        assert_eq!(
            restart_blockers(&state).as_deref(),
            Some("2 agent turns running, 1 prompt queued")
        );
        state.running_turns.clear();
        state.queued_turns.push(queued(2));
        assert_eq!(
            restart_blockers(&state).as_deref(),
            Some("2 prompts queued")
        );
    }

    #[test]
    fn only_a_forceable_command_takes_a_trailing_bang() {
        let name = |word| find_command(word).map(|(command, force)| (command.name, force));
        assert_eq!(name("restart"), Some(("restart", false)));
        assert_eq!(name("restart!"), Some(("restart", true)));
        assert_eq!(name("restart!!"), None);
        assert_eq!(name("!restart"), None);
        assert_eq!(name("!"), None);
        let (scan, force) = find_command("scan!").unwrap();
        assert!(force && !scan.forceable);
        assert!(
            COMMANDS
                .iter()
                .filter(|c| c.forceable)
                .all(|c| c.name == "restart")
        );
        let state = state_with_aliases();
        assert_eq!(
            command_hint("restart!", &state),
            command_hint("restart", &state)
        );
    }

    #[test]
    fn alias_removal_errors() {
        let mut state = state_with_aliases();
        assert_eq!(
            set_alias(&mut state, "poweroff"),
            Err("poweroff is defined in config.kdl".to_string())
        );
        assert_eq!(
            set_alias(&mut state, "nope"),
            Err("no alias nope".to_string())
        );
        assert_eq!(set_alias(&mut state, ""), Ok(()));
        assert_eq!(state.project_aliases.len(), 2);
    }

    #[test]
    fn hints_list_and_name_aliases() {
        let state = state_with_aliases();
        assert_eq!(
            command_hint("!", &state).unwrap(),
            " <shell command> · aliases: notify, ci, poweroff"
        );
        assert_eq!(
            command_hint("alias", &state).unwrap(),
            " notify = echo project · ci = cargo test · poweroff = systemctl poweroff (config)"
        );
        assert_eq!(
            command_hint("alias notify", &state).unwrap(),
            " Enter removes notify (was: echo project)"
        );
        assert_eq!(command_hint("ls", &state), None);
    }

    #[test]
    fn a_command_or_alias_typed_alone_says_what_it_does() {
        let state = state_with_aliases();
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
    fn the_table_is_what_the_line_runs_and_the_palette_lists() {
        use crate::tui::state::AppState;
        // One table, so a command cannot be listed without being runnable, nor runnable
        // without being listed and described.
        let state = AppState::default();
        let listed: Vec<String> = palette_entries("", &state)
            .iter()
            .map(|entry| entry.name().to_string())
            .collect();
        for command in &COMMANDS {
            assert!(
                listed.iter().any(|name| name == command.name),
                "{} is not listed",
                command.name
            );
            assert!(
                !command.description.is_empty(),
                "{} has no description",
                command.name
            );
            assert!(
                command.argument.is_empty() || command.argument.starts_with('['),
                "{} spells its argument oddly: {}",
                command.name,
                command.argument
            );
        }
        let mut names: Vec<&str> = COMMANDS.iter().map(|command| command.name).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "two commands share a name");
    }

    #[test]
    fn palette_lists_commands_then_aliases_by_prefix() {
        let state = state_with_aliases();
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
        let state = state_with_aliases();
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
        let state = state_with_aliases();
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
        assert_eq!(completed("", 13), "notify ");
        assert_eq!(completed("al", 0), "alias ");
        assert_eq!(completed("sc", 0), "scan");
        assert_eq!(completed("un", 0), "untrust");
        assert_eq!(completed("alias", 0), "alias");
    }

    #[test]
    fn tab_stays_with_the_line_when_the_palette_is_empty() {
        let mut state = state_with_aliases();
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
        let state = state_with_aliases();
        let entries = palette_entries("", &state).len();
        assert_eq!(entries, 16);
        let mut line = CommandLine::new(None);
        assert!(line.move_selection(true, entries));
        assert_eq!(line.selected, 1);
        line.selected = 15;
        assert!(line.move_selection(true, entries));
        assert_eq!(line.selected, 0);
        assert!(line.move_selection(false, entries));
        assert_eq!(line.selected, 15);
        assert!(!line.move_selection(true, palette_entries("nothing", &state).len()));
    }

    #[test]
    fn moving_the_cursor_forgets_the_highlight() {
        let mut state = state_with_a_file();
        state.command_line = Some(previewed_line("!echo % && %d", &state));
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

    fn state_with_a_file() -> crate::tui::state::AppState {
        let files = vec![crate::loader::LoadedFile::stub(camino::Utf8PathBuf::from(
            "/repo/src/main.rs",
        ))];
        let mut state = crate::tui::state::AppState::for_test_with_files(files, "/repo".into());
        state.project_aliases = state_with_aliases().project_aliases;
        state.config_aliases = state_with_aliases().config_aliases;
        state
    }

    fn previewed_line(text: &str, state: &crate::tui::state::AppState) -> CommandLine {
        use crate::tui::pane_manager::Window;
        let origin = (!state.files.load().is_empty())
            .then_some(Window::FilePreview(crate::loader::FileKey(0)));
        CommandLine::prefilled(origin, text)
    }

    fn entries_of(text: &str, state: &crate::tui::state::AppState) -> Vec<String> {
        let (before, after) = text.split_once('|').unwrap_or((text, ""));
        let mut line = previewed_line(&format!("{before}{after}"), state);
        for _ in 0..after.chars().count() {
            line.input
                .handle_key(&InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::SpecialKey(SpecialKey::Left),
                }));
        }
        completion_entries(&line, state)
            .iter()
            .map(|entry| entry.name().to_string())
            .collect()
    }

    #[test]
    fn server_names_are_unique_and_fit_tool_names() {
        use crate::agent::mcp::McpServerDecl;
        let servers = vec![McpServerDecl {
            name: "egui".to_string(),
            program: "egui-mcp".to_string(),
        }];
        assert!(check_server_name("doneward", &servers).is_ok());
        assert!(check_server_name("egui", &servers).is_err());
        assert!(check_server_name("a__b", &servers).is_err());
        assert!(check_server_name("a/b", &servers).is_err());
        assert!(check_server_name("egui.v2", &servers).is_err());
        assert!(check_server_name("egui-v2_", &servers).is_ok());
    }

    #[test]
    fn line_ranges_are_clamped_and_junk_is_skipped() {
        assert_eq!(
            parse_line_ranges("12", 100),
            Some(vec![crate::tui::file_highlights::LineRange::from((12, 12))])
        );
        assert_eq!(
            parse_line_ranges("1-3, 8 ,20-25", 100),
            Some(vec![
                crate::tui::file_highlights::LineRange::from((1, 3)),
                crate::tui::file_highlights::LineRange::from((8, 8)),
                crate::tui::file_highlights::LineRange::from((20, 25))
            ])
        );
        assert_eq!(
            parse_line_ranges("9-4, 50-200", 60),
            Some(vec![
                crate::tui::file_highlights::LineRange::from((4, 9)),
                crate::tui::file_highlights::LineRange::from((50, 60))
            ])
        );
        assert_eq!(parse_line_ranges("0, 70, x, 3-", 60), None);
        // A range that starts past the last line is skipped like a line past it.
        assert_eq!(parse_line_ranges("70-80", 60), None);
        assert_eq!(parse_line_ranges("80-70", 60), None);
        assert_eq!(
            parse_line_ranges("70-80, 5", 60),
            Some(vec![crate::tui::file_highlights::LineRange::from((5, 5))])
        );
        assert_eq!(
            parse_line_ranges("x, 5", 60),
            Some(vec![crate::tui::file_highlights::LineRange::from((5, 5))])
        );
        assert_eq!(parse_line_ranges("3-7, 1", 0), None);
    }

    /// The forms are what expands and what the palette lists, so a form cannot be listed
    /// without running, nor run without being listed and described.
    #[test]
    fn the_form_table_is_what_expands_and_what_the_palette_lists() {
        let state = state_with_a_file();
        let listed = entries_of("!echo %", &state);
        for form in &FORMS {
            assert!(
                listed.iter().any(|name| name == form.typed),
                "{} is not listed",
                form.typed
            );
            assert!(
                !form.description.is_empty(),
                "{} has no description",
                form.typed
            );
            // The bare `%` is the fallback: no name follows it, so the lookup cannot find
            // it, and `expand_placeholders` gives the file instead.
            for name in form.names().filter(|name| !name.is_empty()) {
                assert_eq!(
                    form_at(name).map(|(found, typed)| (found.typed, typed)),
                    Some((form.typed, name)),
                    "%{name} is not what expands"
                );
            }
        }
        for name in ["", "dir", "d", "crate", "c", "repo", "r", "project"] {
            assert!(
                FORMS
                    .iter()
                    .any(|form| form.names().any(|known| known == name)),
                "%{name} expands without being listed"
            );
        }
        let mut names: Vec<&str> = FORMS.iter().flat_map(|form| form.names()).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "two forms share a name");
    }

    #[test]
    fn a_percent_lists_the_forms_that_expand_where_it_is_typed() {
        let file = state_with_a_file();
        assert_eq!(
            entries_of("!echo %", &file),
            ["%", "%dir", "%crate", "%repo", "%project", "%%"]
        );
        assert_eq!(entries_of("!echo %di", &file), ["%dir"]);
        assert_eq!(entries_of("!echo %d", &file), ["%dir"]);
        assert_eq!(entries_of("!echo %c", &file), ["%crate"]);
        assert_eq!(entries_of("!echo %r", &file), ["%repo"]);
        assert_eq!(entries_of("!echo %_", &file), Vec::<String>::new());
        assert_eq!(entries_of("!echo %pro_", &file), Vec::<String>::new());
        assert_eq!(entries_of("after-agents notify %cr", &file), ["%crate"]);
        assert_eq!(entries_of("notify %p", &file), ["%project"]);

        let no_file = state_with_aliases();
        assert_eq!(entries_of("!echo %", &no_file), ["%project", "%%"]);
        assert_eq!(entries_of("!echo %p", &no_file), ["%project"]);
        assert_eq!(entries_of("!echo %d", &no_file), Vec::<String>::new());
    }

    #[test]
    fn only_a_shell_command_offers_forms() {
        let state = state_with_a_file();
        assert_eq!(entries_of("!%", &state).len(), 6);
        assert!(entries_of("%", &state).is_empty());
        assert!(entries_of("scan %", &state).is_empty());
        assert!(entries_of("highlight %", &state).is_empty());
        assert!(entries_of("mcp add %", &state).is_empty());
        assert_eq!(entries_of("sc", &state), ["scan"]);
        assert!(entries_of("sc%", &state).is_empty());
        // A command of the alias's name runs instead, so its argument expands nothing.
        let mut shadowed = state_with_a_file();
        shadowed.project_aliases.push(alias("scan", "echo %"));
        assert!(entries_of("scan %", &shadowed).is_empty());
    }

    #[test]
    fn a_form_ends_where_its_name_ends() {
        let state = state_with_a_file();
        // A path, an uppercase name and an escaped `%` all end the form, so the palette does
        // not offer to rewrite what the line runs.
        assert!(entries_of("!echo %repo/src", &state).is_empty());
        assert!(entries_of("!echo %Repo", &state).is_empty());
        assert!(entries_of("!echo %%", &state).is_empty());
        assert!(entries_of("!echo %d|x", &state).is_empty());
        assert!(entries_of("!echo %d|ir", &state).is_empty());
        assert!(entries_of("!echo %d|1", &state).is_empty());
        assert!(entries_of("!echo %|%d", &state).is_empty());
        assert_eq!(entries_of("!echo %d|%", &state), ["%dir"]);
    }

    /// An alias is expanded where it runs, so the forms are all offered where it is
    /// defined, and the ones needing a file say so.
    #[test]
    fn an_alias_definition_offers_every_form() {
        let state = state_with_aliases();
        assert_eq!(entries_of("alias notify %", &state).len(), 6);
        let line = previewed_line("alias notify notify-send %", &state);
        let entries = completion_entries(&line, &state);
        let detail = |name: &str| {
            entries
                .iter()
                .find(|entry| entry.name() == name)
                .map(|entry| entry.detail())
        };
        assert_eq!(
            detail("%dir").as_deref(),
            Some("the directory of the file in focus (needs a file preview when it runs)")
        );
        assert_eq!(
            detail("%project").as_deref(),
            Some("the name of the repository directory")
        );
        assert!(entries_of("alias", &state).is_empty());
        assert!(entries_of("alias notify", &state).is_empty());
    }

    #[test]
    fn taking_a_form_rewrites_the_form_at_the_cursor() {
        let state = state_with_a_file();
        let take = |text: &str, selected: usize| {
            let (before, after) = text.split_once('|').unwrap_or((text, ""));
            let mut line = previewed_line(&format!("{before}{after}"), &state);
            for _ in 0..after.chars().count() {
                line.input
                    .handle_key(&InputEvent::Keyboard(KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::Left),
                    }));
            }
            line.selected = selected;
            let entries = completion_entries(&line, &state);
            line.accept(&entries);
            (line.input.text().to_string(), line.input.cursor_byte())
        };
        assert_eq!(
            take("!echo %p| && pwd", 0),
            ("!echo %project && pwd".into(), 14)
        );
        assert_eq!(take("!echo %| && pwd", 1), ("!echo %dir && pwd".into(), 10));
        assert_eq!(take("!echo %|", 5), ("!echo %%".into(), 8));
        assert_eq!(take("!echo %d| x", 0), ("!echo %dir x".into(), 10));
        assert_eq!(
            take("!echo %project/|src", 0),
            ("!echo %project/src".into(), 15)
        );
    }

    /// Enter runs the line whenever taking the highlighted entry would change nothing, so
    /// a bare `%` and an escape typed on purpose still run.
    #[test]
    fn enter_runs_what_the_line_already_holds() {
        let state = state_with_a_file();
        let holds = |text: &str| {
            let line = previewed_line(text, &state);
            let entries = completion_entries(&line, &state);
            let runs = entries.is_empty() || line.holds(&entries);
            (entries.len(), runs)
        };
        assert_eq!(holds("!echo %"), (6, true));
        assert_eq!(holds("scan"), (0, true));
        assert_eq!(holds("!echo %dir"), (1, true));
        assert_eq!(holds("!echo %d"), (1, true));
        assert_eq!(holds("!echo %pro"), (1, false));
        let mut line = previewed_line("!echo %", &state);
        let entries = completion_entries(&line, &state);
        assert!(line.move_selection(true, entries.len()));
        assert!(!line.holds(&entries));
        let mut line = previewed_line("!echo %d", &state);
        let entries = completion_entries(&line, &state);
        assert!(line.move_selection(true, entries.len()));
        assert!(!line.holds(&entries));
        line.accept(&entries);
        assert_eq!(line.input.text(), "!echo %dir");
        assert!(line.holds(&completion_entries(&line, &state)));
    }

    #[test]
    fn tab_steps_from_the_row_shown_when_the_list_shrank() {
        let state = state_with_a_file();
        let mut line = previewed_line("!echo %", &state);
        line.selected = 4;
        line.touched = true;
        let entries = completion_entries(&line, &state_with_aliases());
        assert_eq!(entries.len(), 2);
        assert!(line.move_selection(true, entries.len()));
        assert_eq!(line.selected, 0);
    }

    #[test]
    fn an_alias_named_with_a_percent_is_still_listed() {
        let mut state = state_with_aliases();
        state.project_aliases.push(alias("a%b", "cargo test"));
        assert_eq!(entries_of("a%", &state), ["a%b"]);
    }

    #[test]
    fn enter_takes_the_row_the_palette_shows_when_the_list_shrank() {
        let state = state_with_a_file();
        let mut line = previewed_line("!echo %", &state);
        line.selected = 5;
        line.touched = true;
        let no_file = state_with_aliases();
        let entries = completion_entries(&line, &no_file);
        assert_eq!(entries.len(), 2);
        assert!(!line.holds(&entries));
        line.accept(&entries);
        assert_eq!(line.input.text(), "!echo %%");
    }

    /// With no file the first form a bare `%` lists is `%project`: Enter must run the
    /// literal percent typed, not write that over it, unless Tab picked the row.
    #[test]
    fn enter_never_turns_a_bare_percent_into_another_form() {
        let state = state_with_aliases();
        let mut line = previewed_line("!printf 100%", &state);
        let entries = completion_entries(&line, &state);
        assert_eq!(entries.len(), 2);
        assert!(line.holds(&entries));
        assert!(line.move_selection(true, entries.len()));
        assert!(line.move_selection(true, entries.len()));
        assert!(!line.holds(&entries));
        line.accept(&entries);
        assert_eq!(line.input.text(), "!printf 100%project");
    }

    #[test]
    fn the_directory_of_the_file_is_relative_to_the_root() {
        let root = camino::Utf8Path::new("/repo");
        let file = camino::Utf8Path::new("/repo/src/main.rs");
        assert_eq!(
            expand_placeholders("echo %dir %d", Some(file), root),
            Ok("echo 'src' 'src'".to_string())
        );
    }

    #[test]
    fn placeholder_without_a_file_is_refused() {
        let root = camino::Utf8Path::new("/repo");
        assert_eq!(
            expand_placeholders("cat %", None, root),
            Err("% needs a file preview in focus".to_string())
        );
        assert_eq!(expand_placeholders("ls", None, root), Ok("ls".to_string()));
    }
}
