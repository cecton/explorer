/// An alias the palette offers: a name typed on the line, which opens its command in a
/// terminal. Aliases belong to the session, so they are only ever what the palette lists.
pub(crate) struct AliasRow {
    pub(crate) name: String,
    pub(crate) command: String,
    from_config: bool,
}

impl AliasRow {
    /// What the row says after the name: `= command`, marked when the config defines it.
    pub(crate) fn detail(&self) -> String {
        let origin = if self.from_config { " (config)" } else { "" };
        format!("= {}{origin}", self.command)
    }
}

/// The aliases in force, each with whether the config defines it: the project's first, then
/// the config's, a name defined twice taking its first definition. Everything that lists,
/// recognizes or runs an alias reads this, so they all agree on which one a name means.
fn aliases(
    state: &crate::tui::state::AppState,
) -> impl Iterator<Item = (&crate::config::Alias, bool)> {
    let all = || state.project_aliases.iter().chain(&state.config_aliases);
    let project = state.project_aliases.len();
    all()
        .enumerate()
        .filter(move |(index, alias)| !all().take(*index).any(|earlier| earlier.name == alias.name))
        .map(move |(index, alias)| (alias, index >= project))
}

pub(crate) fn alias_rows(state: &crate::tui::state::AppState) -> Vec<AliasRow> {
    crate::tui::command_line::aliases::aliases(state)
        .map(|(alias, from_config)| AliasRow {
            name: alias.name.clone(),
            command: alias.command.clone(),
            from_config,
        })
        .collect()
}

pub(crate) fn is_alias(state: &crate::tui::state::AppState, word: &str) -> bool {
    crate::tui::command_line::aliases::aliases(state).any(|(alias, _)| alias.name == word)
}

/// Sets, replaces or (with no command) removes a project alias.
pub(crate) fn set_alias(
    state: &mut crate::tui::state::AppState,
    argument: &str,
) -> Result<(), String> {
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

/// `text` with its first word replaced by the alias it names; the rest is appended as typed.
/// A miss returns `text` unchanged.
pub(crate) fn resolve_alias(state: &crate::tui::state::AppState, text: &str) -> String {
    let trimmed = text.trim_start();
    let (word, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((word, rest)) => (word, rest.trim_start()),
        None => (trimmed, ""),
    };
    let alias = crate::tui::command_line::aliases::aliases(state)
        .map(|(alias, _)| alias)
        .find(|alias| alias.name == word);
    match alias {
        Some(alias) if rest.is_empty() => alias.command.clone(),
        Some(alias) => format!("{} {rest}", alias.command),
        None => text.to_string(),
    }
}

/// ` · aliases: a, b` for the placeholder of the commands that take a shell command.
pub(crate) fn aliases_suffix(state: &crate::tui::state::AppState) -> String {
    let names: Vec<&str> = crate::tui::command_line::aliases::aliases(state)
        .map(|(alias, _)| alias.name.as_str())
        .collect();
    if names.is_empty() {
        String::new()
    } else {
        format!(" · aliases: {}", names.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_takes_the_rest_as_typed() {
        let state = crate::tui::command_line::test_support::state_with_aliases();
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
        let state = crate::tui::command_line::test_support::state_with_aliases();
        assert_eq!(resolve_alias(&state, "ls && poweroff"), "ls && poweroff");
    }

    #[test]
    fn alias_sets_replaces_and_removes_a_project_alias() {
        let mut state = crate::tui::command_line::test_support::state_with_aliases();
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
    fn alias_removal_errors() {
        let mut state = crate::tui::command_line::test_support::state_with_aliases();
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
        let state = crate::tui::command_line::test_support::state_with_aliases();
        assert_eq!(
            crate::tui::command_line::command_hint("!", &state).unwrap(),
            " <shell command> · aliases: notify, ci, poweroff"
        );
        assert_eq!(
            crate::tui::command_line::command_hint("alias", &state).unwrap(),
            " notify = echo project · ci = cargo test · poweroff = systemctl poweroff (config)"
        );
        assert_eq!(
            crate::tui::command_line::command_hint("alias notify", &state).unwrap(),
            " Enter removes notify (was: echo project)"
        );
        assert_eq!(crate::tui::command_line::command_hint("ls", &state), None);
    }

    #[test]
    fn an_alias_named_with_a_percent_is_still_listed() {
        let mut state = crate::tui::command_line::test_support::state_with_aliases();
        state
            .project_aliases
            .push(crate::tui::command_line::test_support::alias(
                "a%b",
                "cargo test",
            ));
        assert_eq!(
            crate::tui::command_line::test_support::entries_of("a%", &state),
            ["a%b"]
        );
    }
}
