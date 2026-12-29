/// Expansion and completion both read this table, so a form cannot run without being
/// listed, nor be listed without running.
pub(crate) struct Form {
    pub(crate) typed: &'static str,
    pub(crate) short: Option<&'static str>,
    expansion: Expansion,
    pub(crate) description: &'static str,
}

enum Expansion {
    Literal,
    Project,
    File,
    Dir,
    Ancestor(&'static str),
}

impl Form {
    pub(crate) fn name(&self) -> &'static str {
        &self.typed[1..]
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.name()).chain(self.short.map(|short| &short[1..]))
    }

    pub(crate) fn needs_file(&self) -> bool {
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

pub(super) struct TypedForm {
    pub(super) start: usize,
    pub(super) prefix: String,
}

/// The form the cursor is in: the `%` before it, and the name characters between. A `%`
/// that a preceding one escapes is not one, and neither is a bare `%` the `%` after the
/// cursor pairs with. A name holding anything but lowercase letters and `_` ends the form
/// instead of opening the palette on it, and so does a word character after the cursor:
/// the expansion would not read the token as a form either, so taking one would rewrite it.
pub(super) fn typed_form(text: &str, cursor: usize) -> Option<TypedForm> {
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
pub(crate) fn shell_context(typed: &str, state: &crate::tui::state::AppState) -> bool {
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
    !crate::tui::command_line::commands::COMMANDS
        .iter()
        .any(|command| command.name == word)
        && crate::tui::command_line::aliases::is_alias(state, word)
}

/// The file the line stands for: the one in the preview it was opened from, which is the
/// one expanding reads, however focus moves meanwhile.
pub(crate) fn preview_file(
    state: &crate::tui::state::AppState,
    origin: Option<crate::tui::pane_manager::Window>,
) -> Option<camino::Utf8PathBuf> {
    use crate::tui::pane_manager::Window;
    match origin? {
        Window::FilePreview(key) => state.files.load().get(key.0).map(|file| file.path.clone()),
        _ => None,
    }
}

pub(crate) fn form_entries(
    text: &str,
    cursor: usize,
    origin: Option<crate::tui::pane_manager::Window>,
    state: &crate::tui::state::AppState,
) -> Vec<crate::tui::command_line::Entry> {
    use crate::tui::command_line::Entry;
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

pub(crate) fn expand_placeholders(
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
            result.push_str(&crate::util::text::shell_quote(
                file.strip_prefix(root).unwrap_or(file).as_str(),
            ));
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
    let quoted = |path: &camino::Utf8Path| crate::util::text::shell_quote(path.as_str());
    let in_focus = || file.ok_or_else(|| "% needs a file preview in focus".to_string());
    Ok(match form.expansion {
        Expansion::Literal => "%".to_string(),
        Expansion::Project => crate::util::text::shell_quote(root.file_name().unwrap_or_default()),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
    use r3bl_tui::*;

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

    /// The forms are what expands and what the palette lists, so a form cannot be listed
    /// without running, nor run without being listed and described.
    #[test]
    fn the_form_table_is_what_expands_and_what_the_palette_lists() {
        let state = crate::tui::command_line::test_support::state_with_a_file();
        let listed = crate::tui::command_line::test_support::entries_of("!echo %", &state);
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
        let file = crate::tui::command_line::test_support::state_with_a_file();
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %", &file),
            ["%", "%dir", "%crate", "%repo", "%project", "%%"]
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %di", &file),
            ["%dir"]
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %d", &file),
            ["%dir"]
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %c", &file),
            ["%crate"]
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %r", &file),
            ["%repo"]
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %_", &file),
            Vec::<String>::new()
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %pro_", &file),
            Vec::<String>::new()
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("after-agents notify %cr", &file),
            ["%crate"]
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("notify %p", &file),
            ["%project"]
        );

        let no_file = crate::tui::command_line::test_support::state_with_aliases();
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %", &no_file),
            ["%project", "%%"]
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %p", &no_file),
            ["%project"]
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %d", &no_file),
            Vec::<String>::new()
        );
    }

    #[test]
    fn only_a_shell_command_offers_forms() {
        let state = crate::tui::command_line::test_support::state_with_a_file();
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!%", &state).len(),
            6
        );
        assert!(crate::tui::command_line::test_support::entries_of("%", &state).is_empty());
        assert!(crate::tui::command_line::test_support::entries_of("scan %", &state).is_empty());
        assert!(
            crate::tui::command_line::test_support::entries_of("highlight %", &state).is_empty()
        );
        assert!(crate::tui::command_line::test_support::entries_of("mcp add %", &state).is_empty());
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("sc", &state),
            ["scan"]
        );
        assert!(crate::tui::command_line::test_support::entries_of("sc%", &state).is_empty());
        // A command of the alias's name runs instead, so its argument expands nothing.
        let mut shadowed = crate::tui::command_line::test_support::state_with_a_file();
        shadowed
            .project_aliases
            .push(crate::tui::command_line::test_support::alias(
                "scan", "echo %",
            ));
        assert!(crate::tui::command_line::test_support::entries_of("scan %", &shadowed).is_empty());
    }

    #[test]
    fn a_form_ends_where_its_name_ends() {
        let state = crate::tui::command_line::test_support::state_with_a_file();
        // A path, an uppercase name and an escaped `%` all end the form, so the palette does
        // not offer to rewrite what the line runs.
        assert!(
            crate::tui::command_line::test_support::entries_of("!echo %repo/src", &state)
                .is_empty()
        );
        assert!(
            crate::tui::command_line::test_support::entries_of("!echo %Repo", &state).is_empty()
        );
        assert!(crate::tui::command_line::test_support::entries_of("!echo %%", &state).is_empty());
        assert!(
            crate::tui::command_line::test_support::entries_of("!echo %d|x", &state).is_empty()
        );
        assert!(
            crate::tui::command_line::test_support::entries_of("!echo %d|ir", &state).is_empty()
        );
        assert!(
            crate::tui::command_line::test_support::entries_of("!echo %d|1", &state).is_empty()
        );
        assert!(
            crate::tui::command_line::test_support::entries_of("!echo %|%d", &state).is_empty()
        );
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("!echo %d|%", &state),
            ["%dir"]
        );
    }

    /// An alias is expanded where it runs, so the forms are all offered where it is
    /// defined, and the ones needing a file say so.
    #[test]
    fn an_alias_definition_offers_every_form() {
        let state = crate::tui::command_line::test_support::state_with_aliases();
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("alias notify %", &state).len(),
            6
        );
        let line = crate::tui::command_line::test_support::previewed_line(
            "alias notify notify-send %",
            &state,
        );
        let entries = crate::tui::command_line::completion_entries(&line, &state);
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
        assert!(crate::tui::command_line::test_support::entries_of("alias", &state).is_empty());
        assert!(
            crate::tui::command_line::test_support::entries_of("alias notify", &state).is_empty()
        );
    }

    #[test]
    fn taking_a_form_rewrites_the_form_at_the_cursor() {
        let state = crate::tui::command_line::test_support::state_with_a_file();
        let take = |text: &str, selected: usize| {
            let (before, after) = text.split_once('|').unwrap_or((text, ""));
            let mut line = crate::tui::command_line::test_support::previewed_line(
                &format!("{before}{after}"),
                &state,
            );
            for _ in 0..after.chars().count() {
                line.input
                    .handle_key(&InputEvent::Keyboard(KeyPress::Plain {
                        key: Key::SpecialKey(SpecialKey::Left),
                    }));
            }
            line.selected = selected;
            let entries = crate::tui::command_line::completion_entries(&line, &state);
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
        let state = crate::tui::command_line::test_support::state_with_a_file();
        let holds = |text: &str| {
            let line = crate::tui::command_line::test_support::previewed_line(text, &state);
            let entries = crate::tui::command_line::completion_entries(&line, &state);
            let runs = entries.is_empty() || line.holds(&entries);
            (entries.len(), runs)
        };
        assert_eq!(holds("!echo %"), (6, true));
        assert_eq!(holds("scan"), (0, true));
        assert_eq!(holds("!echo %dir"), (1, true));
        assert_eq!(holds("!echo %d"), (1, true));
        assert_eq!(holds("!echo %pro"), (1, false));
        let mut line = crate::tui::command_line::test_support::previewed_line("!echo %", &state);
        let entries = crate::tui::command_line::completion_entries(&line, &state);
        assert!(line.move_selection(true, entries.len()));
        assert!(!line.holds(&entries));
        let mut line = crate::tui::command_line::test_support::previewed_line("!echo %d", &state);
        let entries = crate::tui::command_line::completion_entries(&line, &state);
        assert!(line.move_selection(true, entries.len()));
        assert!(!line.holds(&entries));
        line.accept(&entries);
        assert_eq!(line.input.text(), "!echo %dir");
        assert!(line.holds(&crate::tui::command_line::completion_entries(&line, &state)));
    }

    #[test]
    fn tab_steps_from_the_row_shown_when_the_list_shrank() {
        let state = crate::tui::command_line::test_support::state_with_a_file();
        let mut line = crate::tui::command_line::test_support::previewed_line("!echo %", &state);
        line.selected = 4;
        line.touched = true;
        let entries = crate::tui::command_line::completion_entries(
            &line,
            &crate::tui::command_line::test_support::state_with_aliases(),
        );
        assert_eq!(entries.len(), 2);
        assert!(line.move_selection(true, entries.len()));
        assert_eq!(line.selected, 0);
    }

    #[test]
    fn enter_takes_the_row_the_palette_shows_when_the_list_shrank() {
        let state = crate::tui::command_line::test_support::state_with_a_file();
        let mut line = crate::tui::command_line::test_support::previewed_line("!echo %", &state);
        line.selected = 5;
        line.touched = true;
        let no_file = crate::tui::command_line::test_support::state_with_aliases();
        let entries = crate::tui::command_line::completion_entries(&line, &no_file);
        assert_eq!(entries.len(), 2);
        assert!(!line.holds(&entries));
        line.accept(&entries);
        assert_eq!(line.input.text(), "!echo %%");
    }

    /// With no file the first form a bare `%` lists is `%project`: Enter must run the
    /// literal percent typed, not write that over it, unless Tab picked the row.
    #[test]
    fn enter_never_turns_a_bare_percent_into_another_form() {
        let state = crate::tui::command_line::test_support::state_with_aliases();
        let mut line =
            crate::tui::command_line::test_support::previewed_line("!printf 100%", &state);
        let entries = crate::tui::command_line::completion_entries(&line, &state);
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
