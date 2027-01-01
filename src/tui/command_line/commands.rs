#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// A command of the line. Everything the line knows about it lives here: the palette lists
/// it and `run` is what the line does with what follows its name.
pub(crate) struct Command {
    pub(crate) name: &'static str,
    /// What the command expects after its name, as the palette spells it out.
    pub(crate) argument: &'static str,
    /// One line, used by the palette and by the placeholder of the command typed alone.
    pub(crate) description: &'static str,
    /// Whether a trailing `!` (`:restart!`) is accepted: any other command refuses it, so a
    /// typo such as `:scan!` does not pass silently.
    forceable: bool,
    run: fn(&mut CommandRun<'_>) -> Result<(), String>,
}

/// What a command is handed: the state it acts on, its argument, and the ways out.
struct CommandRun<'a> {
    state: &'a mut crate::tui::state::AppState,
    /// The text after the command's name, trimmed.
    pub(crate) argument: &'a str,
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
pub(crate) const COMMANDS: [Command; 14] = [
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
        name: crate::tui::command_line::HIGHLIGHT,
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
    Command {
        name: "writes",
        argument: "[anywhere | repository [dir...] | projects [dir...]]",
        description: "limit where agent turns can write, as a guard against mistakes",
        forceable: false,
        run: run_writes,
    },
];

/// Runs the typed command: the command line closes, or stays open with the error.
pub(crate) fn run_command_line(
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
    let file = crate::tui::command_line::forms::preview_file(state, origin);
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
        None if crate::tui::command_line::aliases::is_alias(run.state, word) => {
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
pub(crate) fn find_command(word: &str) -> Option<(&'static Command, bool)> {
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
        run.state.after_agents.command = None;
        return Ok(());
    }
    let (scope, argument) = after_agents_scope(run.argument)?;
    let command = crate::tui::command_line::aliases::resolve_alias(run.state, argument);
    let expanded =
        crate::tui::command_line::forms::expand_placeholders(&command, run.file, &run.state.root)?;
    run.state.after_agents.command = Some(AfterAgents::Pending {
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
    crate::tui::command_line::aliases::set_alias(run.state, run.argument)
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
    let ranges = crate::tui::file_highlights::parse_line_ranges(run.argument, max)
        .ok_or_else(|| "highlight: expected lines like 12, 3-7 or 1-3,8".to_string())?;
    crate::tui::panes::preview::scroll_to_ranges(run.state, key, &ranges);
    run.state.set_highlights(key, ranges);
    run.state.mark_session_dirty();
    Ok(())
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
            run.state.announced_starts.insert(name.to_string());
            run.state.notice = Some(format!("{name}: starting"));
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
            run.state.announced_starts.remove(*name);
            run.state.notice = Some(format!("{name}: removed"));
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
            state.notice = Some(format!("environment: {}", state.environment));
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
    state.notice = Some(format!(
        "environment: {}; applies after :restart",
        state.environment
    ));
    Ok(())
}

fn run_writes(run: &mut CommandRun<'_>) -> Result<(), String> {
    set_writes(run.state, run.argument)
}

fn set_writes(state: &mut crate::tui::state::AppState, argument: &str) -> Result<(), String> {
    use crate::write_scope::WriteScope;
    if argument.is_empty() {
        state.notice = Some(format!(
            "writes: {}",
            state
                .writes
                .describe(&state.path_style, &state.config_writable)
        ));
        return Ok(());
    }
    let wanted = WriteScope::parse(argument, &state.path_style, &state.config_writable)?;
    let described = wanted.describe(&state.path_style, &state.config_writable);
    if state.writes == wanted {
        return Err(format!("writes: already {described}"));
    }
    state.writes = wanted;
    state.mark_session_dirty();
    state.notice = Some(format!("writes: {described}; applies from the next turn"));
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
    let queued = match state.turn_queue.pending.len() {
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
            TrustOutcome::Notice(notice) => run.state.notice = Some(notice.to_string()),
        }
    }
    Ok(())
}

fn run_untrust(run: &mut CommandRun<'_>) -> Result<(), String> {
    set_trust(run.state, false)?;
    if flake_is_auto(run.state) {
        run.state.notice =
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
        Some(crate::tui::command_line::forms::expand_placeholders(
            &crate::tui::command_line::aliases::resolve_alias(state, shell_cmd),
            file,
            &state.root,
        )?)
    };
    Ok(AppSignal::OpenTerminal {
        cmd,
        cwd: state.root.to_path_buf(),
    })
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
    fn env_shows_sets_and_refuses_the_current_setting() {
        use crate::environment::EnvironmentOverride;
        let mut state = crate::tui::command_line::test_support::state_with_aliases();
        set_environment(&mut state, "").unwrap();
        assert_eq!(state.notice.as_deref(), Some("environment: auto"));
        assert!(!state.session_dirty);
        set_environment(&mut state, "direnv exec .").unwrap();
        assert_eq!(
            state.environment,
            EnvironmentOverride::Command("direnv exec .".to_string())
        );
        assert!(state.session_dirty);
        assert!(
            state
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
    fn writes_shows_sets_and_refuses_a_missing_directory() {
        use crate::util::path_style::PathStyle;
        use crate::write_scope::WriteScope;
        let (_tmp, home) = crate::util::test_support::temp_root_in_target("writes-");
        std::fs::create_dir_all(home.join("repos")).unwrap();
        let mut state = crate::tui::command_line::test_support::state_with_aliases();
        state.path_style = PathStyle::new(Some("~/repos"), Some(&home));
        set_writes(&mut state, "").unwrap();
        assert_eq!(state.notice.as_deref(), Some("writes: anywhere"));
        assert!(set_writes(&mut state, "repository ~/missing").is_err());
        assert_eq!(state.writes, WriteScope::Anywhere);
        assert!(!state.session_dirty);
        set_writes(&mut state, "projects").unwrap();
        assert_eq!(state.writes, WriteScope::Projects(Vec::new()));
        assert!(state.session_dirty);
        assert!(set_writes(&mut state, "projects").is_err());
        set_writes(&mut state, "").unwrap();
        assert_eq!(state.notice.as_deref(), Some("writes: projects (~/repos)"));
    }

    #[test]
    fn trusting_restarts_the_session_only_when_nothing_a_restart_would_end_is_running() {
        use crate::agent::Mode;
        use crate::environment::EnvironmentOverride;
        let dir = tempfile::tempdir().unwrap();
        let root = camino::Utf8Path::from_path(dir.path()).unwrap();
        let mut state = crate::tui::command_line::test_support::state_with_aliases();
        state.root = root.to_owned();

        let separate = TrustOutcome::Notice("trusted; flake.nix loads at the next session start");
        assert_eq!(trust_outcome(&state, false), separate);

        std::fs::write(root.join("flake.nix"), "{}").unwrap();
        assert_eq!(trust_outcome(&state, false), separate);
        assert_eq!(trust_outcome(&state, true), TrustOutcome::Restart);

        let (pane, _rx) =
            crate::tui::panes::terminal::state::TerminalPane::for_test(r3bl_tui::VPSize::default());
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
        state
            .turn_queue
            .pending
            .push(crate::tui::panes::discussion::state::PendingTurn {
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
        let mut state = crate::tui::command_line::test_support::state_with_aliases();
        assert_eq!(restart_blockers(&state), None);
        let (pane, _rx) =
            crate::tui::panes::terminal::state::TerminalPane::for_test(r3bl_tui::VPSize::default());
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
        let queued = |window| crate::tui::panes::discussion::state::PendingTurn {
            window,
            parent: None,
            hold_until: None,
        };
        state.turn_queue.pending.push(queued(1));
        assert_eq!(
            restart_blockers(&state).as_deref(),
            Some("2 agent turns running, 1 prompt queued")
        );
        state.running_turns.clear();
        state.turn_queue.pending.push(queued(2));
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
        let state = crate::tui::command_line::test_support::state_with_aliases();
        assert_eq!(
            crate::tui::command_line::command_hint("restart!", &state),
            crate::tui::command_line::command_hint("restart", &state)
        );
    }

    #[test]
    fn the_table_is_what_the_line_runs_and_the_palette_lists() {
        use crate::tui::state::AppState;
        // One table, so a command cannot be listed without being runnable, nor runnable
        // without being listed and described.
        let state = AppState::default();
        let listed: Vec<String> = crate::tui::command_line::palette_entries("", &state)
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
}
