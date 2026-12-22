static ENV: std::sync::OnceLock<Option<crate::environment::EnvironmentOverride>> =
    std::sync::OnceLock::new();

/// The `--env` of this launch: the environment its session loads, whatever the session file
/// says. An escape hatch of its own, so a broken setting never locks a repository out.
pub fn env_override() -> Option<crate::environment::EnvironmentOverride> {
    ENV.get().and_then(Clone::clone)
}

/// Set in every Explorer process for the ones it starts: panes, agents and sandboxes run
/// standalone, since a sandbox copy is mounted at the real root path and would otherwise
/// compute the user's session socket.
pub const NESTED_VAR: &str = "EXPLORER_NESTED";

static NESTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Records whether this process was started below another Explorer, then marks it for its
/// own children. Called at the top of `main`, before any thread starts.
pub fn mark_nested() {
    let _ = NESTED.set(std::env::var_os(NESTED_VAR).is_some());
    // SAFETY: `main` calls this before it starts any thread, so nothing reads the
    // environment concurrently.
    unsafe {
        std::env::set_var(NESTED_VAR, "1");
    }
}

static INNER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static SEPARATE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Whether this process is the app a session runs on its pty, the only one whose detach
/// request the daemon reads.
pub fn in_session() -> bool {
    INNER.get().copied().unwrap_or(false)
}

/// Whether this app is a separate instance (`--no-session` or below another Explorer) rather
/// than the one a session runs: only the latter owns the repository's session file.
pub fn is_separate_instance() -> bool {
    SEPARATE.get().copied().unwrap_or(false)
}

fn is_standalone(no_session: bool, inner: bool, nested: bool) -> bool {
    no_session || inner || nested
}

/// What a later launch hands the session's daemon: this process's arguments, with the
/// ones only the client reads removed and a relative `--log-file` made absolute, since the
/// daemon runs from the repository root, not from where the command was typed.
pub fn forwarded_args() -> Vec<std::ffi::OsString> {
    let cwd = std::env::current_dir().ok();
    let absolute = |path: &std::ffi::OsStr| match &cwd {
        Some(cwd) => cwd.join(path).into_os_string(),
        None => path.to_os_string(),
    };
    forward(std::env::args_os().skip(1), absolute, env_override())
}

fn forward(
    args: impl IntoIterator<Item = std::ffi::OsString>,
    absolute: impl Fn(&std::ffi::OsStr) -> std::ffi::OsString,
    env: Option<crate::environment::EnvironmentOverride>,
) -> Vec<std::ffi::OsString> {
    let mut forwarded = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--replace" {
            continue;
        }
        if arg == "--env" {
            args.next();
            continue;
        }
        if arg.to_str().is_some_and(|arg| arg.starts_with("--env=")) {
            continue;
        }
        if arg == "--log-file" {
            forwarded.push(arg);
            if let Some(path) = args.next() {
                forwarded.push(absolute(&path));
            }
        } else if let Some(path) = arg.to_str().and_then(|a| a.strip_prefix("--log-file=")) {
            let mut joined = std::ffi::OsString::from("--log-file=");
            joined.push(absolute(std::ffi::OsStr::new(path)));
            forwarded.push(joined);
        } else {
            forwarded.push(arg);
        }
    }
    if let Some(env) = env {
        forwarded.push("--env".into());
        forwarded.push(env.to_wire().into());
    }
    forwarded
}

pub struct Args {
    pub log_file: Option<String>,
    pub log_level: tracing_core::LevelFilter,
    pub theme: Option<String>,
    /// Scan the repository, print the report and exit, without starting the UI.
    pub scan: bool,
    /// `fmt-md [paths]`: formats the markdown and exits; `Some(empty)` means the working tree.
    pub fmt_md: Option<Vec<camino::Utf8PathBuf>>,
    /// `mcp-serve [root] [options]`: Explorer's own agent tools over stdio, as an MCP server.
    pub mcp_serve: Option<McpServe>,
    /// `agent`: runs the own agent loop of the turn that started it (`src/agent/child.rs`).
    pub agent: bool,
    pub standalone: bool,
    /// End the running session, whatever build it is from, and start a new one.
    pub replace: bool,
}

/// What an `mcp-serve` subcommand was asked for.
pub struct McpServe {
    /// The repository the tools act on; `None` means the one above the working directory.
    pub root: Option<camino::Utf8PathBuf>,
    /// Serve only Explorer's own tools, without starting the repository's MCP servers:
    /// the client already has them from its own configuration.
    pub own_tools_only: bool,
    /// The turn's socket: `conversation` is asked of that turn, not read from disk.
    pub privileged_socket: Option<camino::Utf8PathBuf>,
    /// What the client's turn may do with the knowledge base; a server outside a turn may record.
    pub knowledge: crate::knowledge::Access,
}

pub fn parse_args() -> Args {
    let mut args = pico_args::Arguments::from_env();
    let subcommand = args.subcommand().unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(2);
    });
    let (fmt_md, serving) = match subcommand.as_deref() {
        Some("fmt-md") => (true, false),
        Some("mcp-serve") => (false, true),
        Some("agent") => (false, false),
        Some(other) => {
            eprintln!("unknown subcommand '{other}'");
            std::process::exit(2);
        }
        None => (false, false),
    };
    let agent = subcommand.as_deref() == Some("agent");
    let log_file: Option<String> = args
        .opt_value_from_str("--log-file")
        .expect("invalid --log-file");
    let log_level: Option<String> = args
        .opt_value_from_str("--log-level")
        .expect("invalid --log-level");
    let log_level = match log_level.as_deref() {
        Some("error") => tracing_core::LevelFilter::ERROR,
        Some("warn") => tracing_core::LevelFilter::WARN,
        Some("info") => tracing_core::LevelFilter::INFO,
        Some("debug") | None => tracing_core::LevelFilter::DEBUG,
        Some("trace") => tracing_core::LevelFilter::TRACE,
        Some(other) => {
            eprintln!("unknown log level '{other}', defaulting to debug");
            tracing_core::LevelFilter::DEBUG
        }
    };
    let theme: Option<String> = args.opt_value_from_str("--theme").expect("invalid --theme");
    let scan = args.contains("--scan");
    // `--inner` is how the session runs the app on its pty.
    let inner = args.contains("--inner");
    let _ = INNER.set(inner);
    // `contains` removes the flag from `args`, so it is read once.
    let no_session = args.contains("--no-session");
    let nested = NESTED.get().copied().unwrap_or(false);
    let standalone = is_standalone(no_session, inner, nested);
    let _ = SEPARATE.set(!inner && (no_session || nested));
    let replace = args.contains("--replace");
    let env: Option<String> = args.opt_value_from_str("--env").expect("invalid --env");
    let _ = ENV.set(env.map(|text| crate::environment::EnvironmentOverride::parse_setting(&text)));
    // Both subcommands take their own options after their name, so they are read from
    // what is left once the global ones are gone. Only `mcp-serve` knows this one.
    let own_tools_only = serving && args.contains("--own-tools-only");
    let knowledge = {
        use crate::knowledge::Access;
        match serving && args.contains("--knowledge-read-only") {
            true => Access::Read,
            false => Access::Write,
        }
    };
    let privileged_socket: Option<camino::Utf8PathBuf> = match serving {
        true => args
            .opt_value_from_str("--privileged-socket")
            .expect("invalid --privileged-socket"),
        false => None,
    };
    let rest: Vec<std::ffi::OsString> = args.finish();
    let utf8 = |arg: std::ffi::OsString| {
        camino::Utf8PathBuf::from_path_buf(arg.into()).unwrap_or_else(|arg| {
            eprintln!("{} is not valid UTF-8", arg.display());
            std::process::exit(2)
        })
    };
    let fmt_md = fmt_md.then(|| {
        rest.iter()
            // A `--` ends the options; any other option is refused, not read as a path.
            .filter(|path| path.to_str() != Some("--"))
            .map(|path| {
                if path.to_str().is_some_and(|text| text.starts_with('-')) {
                    eprintln!("unknown option {}", path.display());
                    std::process::exit(2);
                }
                utf8(path.clone())
            })
            .collect()
    });
    let mcp_serve = serving.then(|| McpServe {
        root: rest
            .into_iter()
            // Not filtered on UTF-8: `utf8` must refuse a non-UTF-8 path, not skip it.
            .find(|arg| !arg.as_encoded_bytes().starts_with(b"-"))
            .map(utf8),
        own_tools_only,
        privileged_socket,
        knowledge,
    });
    Args {
        log_file,
        log_level,
        theme,
        scan,
        fmt_md,
        mcp_serve,
        agent,
        standalone,
        replace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nesting_makes_the_run_standalone() {
        assert!(is_standalone(false, false, true));
        assert!(is_standalone(true, false, false));
        assert!(is_standalone(false, true, false));
        assert!(!is_standalone(false, false, false));
    }

    #[test]
    fn env_is_forwarded_once_in_its_wire_form() {
        use crate::environment::EnvironmentOverride;
        for args in [
            vec![
                "--env".into(),
                "direnv exec .".into(),
                "--theme".into(),
                "dark".into(),
            ],
            vec![
                "--env=direnv exec .".into(),
                "--theme".into(),
                "dark".into(),
            ],
        ] {
            let forwarded = forward(
                args,
                |path| path.to_os_string(),
                Some(EnvironmentOverride::Command("direnv exec .".into())),
            );
            assert_eq!(
                forwarded,
                ["--theme", "dark", "--env", "command:direnv exec ."].map(std::ffi::OsString::from)
            );
        }
    }

    #[test]
    fn a_log_file_is_made_absolute_and_replace_is_dropped() {
        let args = [
            "--theme",
            "x",
            "--replace",
            "--log-file",
            "a.log",
            "--log-file=b.log",
        ]
        .map(std::ffi::OsString::from);
        let forwarded = forward(
            args,
            |path| std::path::Path::new("/here").join(path).into_os_string(),
            None,
        );
        assert_eq!(
            forwarded,
            [
                "--theme",
                "x",
                "--log-file",
                "/here/a.log",
                "--log-file=/here/b.log"
            ]
            .map(std::ffi::OsString::from)
        );
    }
}
