use std::collections::HashMap;

/// A name standing for a shell command; what is typed after it is appended as is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Alias {
    pub name: String,
    pub command: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Config {
    /// Fallback theme used only when a project has no session (or no session-saved
    /// theme) yet. Theme selection normally lives in the session; this can only be
    /// changed by hand-editing the config file, not from the UI.
    pub theme: Option<String>,
    /// `(action-slug, key-spec)` pairs from the `keybindings` block, applied on top of the
    /// default keymap by [`crate::tui::keymap::Keymap::apply_overrides`].
    pub keybindings: Vec<(String, String)>,
    /// The `agent { … }` block.
    pub agent: AgentSettings,
    /// The `after-agents { … }` block.
    pub after_agents: AfterAgentsConfig,
    /// The `alias <name> "<command>"` lines.
    pub aliases: Vec<Alias>,
    /// The space between a reading window's edges and its text: rows above or between its
    /// parts, twice as many columns at its sides, cells being about twice as tall as wide.
    pub padding: usize,
    /// The `projects "<dir>"` node: where the user keeps their repositories, as written.
    pub projects: Option<String>,
    /// The `writable "<dir>"...` nodes, as written: what a limited `:writes` also leaves
    /// writable, in every repository.
    pub writable: Vec<String>,
    /// The `environment { … }` block.
    pub environment: EnvironmentSettings,
}

/// How a session loads the environment of a repository without a trusted `flake.nix`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EnvironmentSettings {
    /// A command prefix the app's command line is appended to, run through `sh -c`, such as
    /// `nix develop path:/some/flake --command` or `direnv exec .`.
    pub fallback_command: Option<String>,
}

pub const DEFAULT_PADDING: usize = 1;

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: None,
            keybindings: Vec::new(),
            agent: AgentSettings::default(),
            after_agents: AfterAgentsConfig::default(),
            aliases: Vec::new(),
            padding: DEFAULT_PADDING,
            projects: None,
            writable: Vec::new(),
            environment: EnvironmentSettings::default(),
        }
    }
}

/// Settings for the `after-agents` command line command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AfterAgentsConfig {
    /// Seconds any input can still cancel the command after the agents end; 0 runs it at once.
    pub grace_seconds: u64,
}

pub const DEFAULT_GRACE_SECONDS: u64 = 5;

impl Default for AfterAgentsConfig {
    fn default() -> Self {
        Self {
            grace_seconds: DEFAULT_GRACE_SECONDS,
        }
    }
}

/// The `agent` block as written in `config.kdl`: endpoints still without their tokens.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AgentSettings {
    pub endpoints: Vec<crate::endpoint::Endpoint>,
    pub summary_model: Option<crate::model_spec::ModelSpec>,
    pub subagent_model: Option<crate::model_spec::ModelSpec>,
    pub review_rounds: Option<u32>,
    pub repeat_limit: Option<u32>,
    pub parallel_copies: Option<u32>,
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let path = config_path().ok_or("could not determine config directory")?;
        let content = match crate::util::fs::read_optional(&path) {
            Ok(Some(content)) => content,
            Ok(None) => return Ok(Self::default()),
            Err(e) => return Err(format!("error reading config file '{path}': {e}")),
        };

        parse(&content).map_err(|e| format!("{}: {e}", path))
    }
}

/// Models offered for a `claude-code` endpoint that lists none.
const CLAUDE_CODE_DEFAULT_MODELS: [&str; 3] = ["opus", "sonnet", "haiku"];

fn auth_path() -> Option<camino::Utf8PathBuf> {
    Some(crate::util::fs::data_dir()?.join("auth.kdl"))
}

/// Endpoint tokens from `<data_dir>/auth.kdl`, one `name "token"` node per endpoint.
/// A missing or unreadable file yields no token.
pub fn load_auth() -> HashMap<String, String> {
    let Some(path) = auth_path() else {
        return HashMap::new();
    };
    crate::util::fs::load_or_default(&path, parse_auth)
}

pub(crate) fn parse_auth(content: &str) -> Result<HashMap<String, String>, String> {
    let doc: kdl::KdlDocument = content.parse().map_err(|e: kdl::KdlError| e.to_string())?;
    let mut tokens = HashMap::new();
    for node in doc.nodes() {
        let name = node.name().value();
        let token = string_arg(node)
            .ok_or_else(|| format!("auth entry '{name}' must have a string token"))?;
        tokens.insert(name.to_string(), token.to_string());
    }
    Ok(tokens)
}

fn positional_arg(node: &kdl::KdlNode) -> Option<&kdl::KdlValue> {
    node.entries()
        .iter()
        .find(|e| e.name().is_none())
        .map(|e| e.value())
}

fn string_arg(node: &kdl::KdlNode) -> Option<&str> {
    positional_arg(node)?.as_string()
}

fn int_arg(node: &kdl::KdlNode) -> Option<i128> {
    positional_arg(node)?.as_integer()
}

/// The `endpoint/model/effort` argument of `summary-model` and `subagent-model`.
fn model_arg(node: &kdl::KdlNode) -> Result<crate::model_spec::ModelSpec, String> {
    let key = node.name().value();
    let value =
        string_arg(node).ok_or_else(|| format!("agent.{key} must have a string argument"))?;
    crate::model_spec::ModelSpec::parse(value)
        .ok_or_else(|| format!("{key} '{value}' is not of the form endpoint/model/effort"))
}

fn parse_agent(node: &kdl::KdlNode) -> Result<AgentSettings, String> {
    let mut settings = AgentSettings::default();
    let Some(children) = node.children() else {
        return Ok(settings);
    };
    for child in children.nodes() {
        match child.name().value() {
            "endpoint" => {
                let name = string_arg(child).ok_or("agent.endpoint must have a string name")?;
                if name.is_empty() || name.contains('/') {
                    return Err(format!(
                        "endpoint name '{name}' must be non-empty and must not contain '/'"
                    ));
                }
                let mut url = None;
                let mut kind = "openai";
                let mut models: Vec<String> = Vec::new();
                for field in child.children().map_or(&[][..], |c| c.nodes()) {
                    let values: Vec<&str> = field
                        .entries()
                        .iter()
                        .filter(|e| e.name().is_none())
                        .filter_map(|e| e.value().as_string())
                        .collect();
                    let value = values.first().copied().ok_or_else(|| {
                        format!(
                            "endpoint '{name}': {} must have a string argument",
                            field.name().value()
                        )
                    })?;
                    match field.name().value() {
                        "url" => url = Some(value.to_string()),
                        "kind" => kind = value,
                        "models" => models = values.iter().map(|v| v.to_string()).collect(),
                        _ => {}
                    }
                }
                if settings.endpoints.iter().any(|known| known.name == name) {
                    return Err(format!("endpoint '{name}' is defined twice"));
                }
                let name = name.to_string();
                use crate::endpoint::EndpointKind;
                use crate::endpoint::Provider;
                let receiver = match Provider::from_label(kind) {
                    Some(provider) => {
                        let url = match (url, provider.default_url()) {
                            (Some(url), _) => url,
                            (None, Some(default)) => default.to_string(),
                            (None, None) => {
                                return Err(format!("endpoint '{name}' must have a url"));
                            }
                        };
                        EndpointKind::Http {
                            url,
                            token: String::new(),
                            provider,
                        }
                    }
                    None if kind == crate::endpoint::CLAUDE_CODE_KIND => {
                        if models.is_empty() {
                            models = CLAUDE_CODE_DEFAULT_MODELS.map(str::to_string).to_vec();
                        }
                        EndpointKind::ClaudeCode { models }
                    }
                    None => return Err(format!("endpoint '{name}': unknown kind '{kind}'")),
                };
                settings.endpoints.push(crate::endpoint::Endpoint {
                    name,
                    kind: receiver,
                });
            }
            "summary-model" => settings.summary_model = Some(model_arg(child)?),
            "subagent-model" => settings.subagent_model = Some(model_arg(child)?),
            "review-rounds" => {
                let rounds = int_arg(child)
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n >= 1)
                    .ok_or("agent.review-rounds must have an integer argument of at least 1")?;
                settings.review_rounds = Some(rounds);
            }
            "repeat-limit" => {
                let limit = int_arg(child)
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n != 1)
                    .ok_or(
                        "agent.repeat-limit must have an integer argument of 0 (off) or at least 2",
                    )?;
                settings.repeat_limit = Some(limit);
            }
            "parallel-copies" => {
                let copies = int_arg(child)
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n >= 1)
                    .ok_or("agent.parallel-copies must have an integer argument of at least 1")?;
                settings.parallel_copies = Some(copies);
            }
            _ => {}
        }
    }
    Ok(settings)
}

pub fn config_path() -> Option<camino::Utf8PathBuf> {
    Some(crate::util::fs::config_dir()?.join("config.kdl"))
}

/// `KdlError`'s `Display` is only "Failed to parse KDL document"; where and why are in
/// its diagnostics.
fn describe_kdl_error(error: &kdl::KdlError) -> String {
    if error.diagnostics.is_empty() {
        return error.to_string();
    }
    error
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let (line, column) = line_column(&error.input, diagnostic.span.offset());
            let message = diagnostic.message.as_deref().unwrap_or("syntax error");
            match &diagnostic.help {
                Some(help) => format!("line {line}, column {column}: {message} ({help})"),
                None => format!("line {line}, column {column}: {message}"),
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// kdl documents its spans as char offsets, but they are byte offsets, as everywhere in
/// miette.
fn line_column(input: &str, offset: usize) -> (usize, usize) {
    let before = input.get(..offset.min(input.len())).unwrap_or(input);
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    (
        before.matches('\n').count() + 1,
        before[line_start..].chars().count() + 1,
    )
}

pub(crate) fn parse(content: &str) -> Result<Config, String> {
    let doc: kdl::KdlDocument = content
        .parse()
        .map_err(|e: kdl::KdlError| describe_kdl_error(&e))?;

    let mut theme = None;
    let mut keybindings = Vec::new();
    let mut agent = AgentSettings::default();
    let mut agent_seen = false;
    let mut after_agents = AfterAgentsConfig::default();
    let mut aliases: Vec<Alias> = Vec::new();
    let mut padding = DEFAULT_PADDING;
    let mut projects = None;
    let mut writable = Vec::new();
    let mut environment = EnvironmentSettings::default();

    for node in doc.nodes() {
        match node.name().value() {
            "alias" => {
                let mut arguments = node
                    .entries()
                    .iter()
                    .filter(|e| e.name().is_none())
                    .map(|e| e.value().as_string());
                let (Some(Some(name)), Some(Some(command)), None) =
                    (arguments.next(), arguments.next(), arguments.next())
                else {
                    return Err("alias must have a name and a command, both strings".to_string());
                };
                if name.is_empty() || name.contains(char::is_whitespace) {
                    return Err(format!("alias name '{name}' must be one word"));
                }
                if aliases.iter().any(|known| known.name == name) {
                    return Err(format!("alias '{name}' is defined twice"));
                }
                aliases.push(Alias {
                    name: name.to_string(),
                    command: command.to_string(),
                });
            }
            "after-agents" => {
                let Some(children) = node.children() else {
                    continue;
                };
                for child in children.nodes() {
                    if child.name().value() == "grace-seconds" {
                        after_agents.grace_seconds = int_arg(child)
                            .and_then(|seconds| u64::try_from(seconds).ok())
                            .ok_or(
                                "after-agents.grace-seconds must have a non-negative integer argument",
                            )?;
                    }
                }
            }
            "padding" => {
                padding = int_arg(node)
                    .and_then(|rows| usize::try_from(rows).ok())
                    .ok_or("padding must have a non-negative integer argument")?;
            }
            "projects" => {
                projects = Some(
                    string_arg(node)
                        .filter(|dir| !dir.is_empty())
                        .ok_or("projects must have a directory string argument")?
                        .to_string(),
                );
            }
            "writable" => {
                let dirs: Option<Vec<&str>> = node
                    .entries()
                    .iter()
                    .map(|entry| entry.value().as_string().filter(|_| entry.name().is_none()))
                    .collect();
                let dirs = dirs
                    .filter(|dirs| !dirs.is_empty() && dirs.iter().all(|dir| !dir.is_empty()))
                    .ok_or("writable must have directory string arguments")?;
                writable.extend(dirs.into_iter().map(str::to_string));
            }
            "environment" => {
                let Some(children) = node.children() else {
                    continue;
                };
                for child in children.nodes() {
                    match child.name().value() {
                        "fallback-command" => {
                            environment.fallback_command = Some(
                                string_arg(child)
                                    .filter(|command| !command.trim().is_empty())
                                    .ok_or("environment.fallback-command must have a command string argument")?
                                    .to_string(),
                            );
                        }
                        // A misspelled key would otherwise leave every session without its
                        // environment, with nothing to say why.
                        unknown => return Err(format!("environment.{unknown} is not a setting")),
                    }
                }
            }
            "agent" => {
                if std::mem::replace(&mut agent_seen, true) {
                    return Err("agent is defined twice".to_string());
                }
                agent = parse_agent(node)?;
            }
            "theme" => {
                if let Some(arg) = node.entries().iter().find(|e| e.name().is_none()) {
                    if let Some(val) = arg.value().as_string() {
                        theme = Some(val.to_string());
                    } else {
                        return Err("theme node argument must be a string".to_string());
                    }
                } else {
                    return Err("theme node must have a string argument".to_string());
                }
            }
            "keybindings" => {
                let Some(children) = node.children() else {
                    continue;
                };
                for bind in children.nodes() {
                    let slug = bind.name().value().to_string();
                    let arg = string_arg(bind).ok_or_else(|| {
                        format!("keybinding '{slug}' must have a string key argument")
                    })?;
                    keybindings.push((slug, arg.to_string()));
                }
            }
            _ => {}
        }
    }

    Ok(Config {
        theme,
        keybindings,
        agent,
        after_agents,
        aliases,
        padding,
        projects,
        writable,
        environment,
    })
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn kdl_error_names_line_and_column_of_unterminated_string() {
        let error = parse("theme \"x\"\nkeybindings {\n    quit \"Q\n}\n").unwrap_err();
        assert!(
            error.starts_with(
                "line 3, column 10: Unexpected newline in single-line quoted string ("
            ),
            "{error}"
        );
    }

    #[test]
    fn kdl_error_names_line_and_column_of_unclosed_block() {
        let error = parse("theme \"x\"\nkeybindings {\n    quit \"Q\"\n").unwrap_err();
        assert!(
            error.starts_with("line 2, column 13: No closing '}' for child block"),
            "{error}"
        );
    }

    #[test]
    fn kdl_error_column_counts_chars_not_bytes() {
        let error = parse("theme \"é\" \"\n").unwrap_err();
        assert!(error.starts_with("line 1, column 11: "), "{error}");
    }

    #[test]
    fn config_path_uses_project_dirs() {
        let path = config_path().expect("config_path should return Some");
        let file_name = path.file_name().expect("path has file name");
        assert_eq!(file_name, "config.kdl");
        assert!(path.as_str().contains("explorer"));
    }

    #[test]
    fn parses_theme_and_keybindings_block() {
        let content = r#"
            theme "night_owl"
            keybindings {
                quit "Q"
                open-terminal "enter"
                resize-grow "ctrl+down"
                leader "alt+`"
            }
        "#;
        let config = parse(content).expect("valid config");
        assert_eq!(config.theme.as_deref(), Some("night_owl"));
        assert_eq!(
            config.keybindings,
            vec![
                ("quit".to_string(), "Q".to_string()),
                ("open-terminal".to_string(), "enter".to_string()),
                ("resize-grow".to_string(), "ctrl+down".to_string()),
                ("leader".to_string(), "alt+`".to_string()),
            ]
        );
    }

    #[test]
    fn keybindings_are_empty_when_absent() {
        let config = parse("theme \"night_owl\"").expect("valid config");
        assert!(config.keybindings.is_empty());
    }

    #[test]
    fn agent_block_parses_endpoints_and_summary_model() {
        let config = parse(
            r#"
            agent {
                endpoint "kimi" {
                    url "https://api.moonshot.ai/v1"
                }
                endpoint "router" {
                    kind "openai"
                    url "https://openrouter.ai/api/v1"
                }
                summary-model "router/openai/gpt-mini/low"
                subagent-model "kimi/kimi-k2/high"
            }
        "#,
        )
        .expect("valid config");
        use crate::endpoint::EndpointKind;
        use crate::endpoint::Provider;
        let declared = |name: &str, url: &str| crate::endpoint::Endpoint {
            name: name.to_string(),
            kind: EndpointKind::Http {
                url: url.to_string(),
                token: String::new(),
                provider: Provider::OpenAi,
            },
        };
        assert_eq!(
            config.agent.endpoints,
            [
                declared("kimi", "https://api.moonshot.ai/v1"),
                declared("router", "https://openrouter.ai/api/v1"),
            ]
        );
        let summary = config.agent.summary_model.expect("summary model");
        assert_eq!(summary.to_string(), "router/openai/gpt-mini/low");
        let subagent = config.agent.subagent_model.expect("sub-agent model");
        assert_eq!(subagent.to_string(), "kimi/kimi-k2/high");
    }

    #[test]
    fn claude_code_endpoint_needs_no_url_and_has_default_models() {
        let config = parse(
            r#"
            agent {
                endpoint "claude" {
                    kind "claude-code"
                }
                endpoint "max" {
                    kind "claude-code"
                    models "opus" "fable"
                }
            }
        "#,
        )
        .expect("valid config");
        use crate::endpoint::EndpointKind;
        let claude = |name: &str, models: &[&str]| crate::endpoint::Endpoint {
            name: name.to_string(),
            kind: EndpointKind::ClaudeCode {
                models: models.iter().map(|model| model.to_string()).collect(),
            },
        };
        assert_eq!(
            config.agent.endpoints,
            [
                claude("claude", &["opus", "sonnet", "haiku"]),
                claude("max", &["opus", "fable"]),
            ]
        );
    }

    #[test]
    fn agent_block_is_empty_when_absent() {
        let config = parse("theme \"night_owl\"").expect("valid config");
        assert_eq!(config.agent, AgentSettings::default());
    }

    #[test]
    fn agent_block_rejects_malformed_entries() {
        assert!(parse("agent {\n endpoint \"a\" {\n }\n}").is_err());
        assert!(parse("agent {\n endpoint \"a/b\" {\n url \"u\"\n }\n}").is_err());
        assert!(parse("agent {\n endpoint \"a\" {\n url \"u\"\n kind \"wat\"\n }\n}").is_err());
        assert!(parse("agent {\n summary-model \"nonsense\"\n}").is_err());
        assert!(parse("agent {\n subagent-model \"a//low\"\n}").is_err());
    }

    #[test]
    fn auth_entry_without_a_token_is_an_error() {
        assert!(parse_auth("kimi").is_err());
        assert!(parse_auth("kimi 3").is_err());
    }

    #[test]
    fn keybinding_without_key_argument_is_an_error() {
        assert!(parse("keybindings {\n quit\n }").is_err());
    }

    #[test]
    fn default_config_matches_an_empty_file() {
        assert_eq!(Config::default(), parse("").unwrap());
    }

    #[test]
    fn after_agents_grace_defaults_to_five_seconds_and_must_be_an_integer() {
        assert_eq!(
            parse("").unwrap().after_agents.grace_seconds,
            DEFAULT_GRACE_SECONDS
        );
        let config = parse("after-agents { grace-seconds 0 }").unwrap();
        assert_eq!(config.after_agents.grace_seconds, 0);
        assert!(parse("after-agents { grace-seconds \"x\" }").is_err());
        assert!(parse("after-agents { grace-seconds -1 }").is_err());
    }

    #[test]
    fn an_endpoint_declared_twice_is_an_error_naming_it() {
        let config =
            "agent {\n endpoint \"a\" {\n url \"u\"\n }\n endpoint \"a\" {\n url \"v\"\n }\n}";
        assert_eq!(parse(config).unwrap_err(), "endpoint 'a' is defined twice");
    }

    #[test]
    fn an_agent_block_declared_twice_is_an_error() {
        let config = "agent {\n endpoint \"a\" {\n url \"u\"\n }\n}\nagent {\n}";
        assert_eq!(parse(config).unwrap_err(), "agent is defined twice");
    }

    #[test]
    fn projects_is_an_optional_directory_string() {
        assert_eq!(parse("").unwrap().projects, None);
        assert_eq!(
            parse("projects \"~/repos\"").unwrap().projects.as_deref(),
            Some("~/repos")
        );
        assert!(parse("projects").is_err());
        assert!(parse("projects 3").is_err());
    }

    #[test]
    fn writable_directories_add_up_and_must_be_strings() {
        assert!(parse("").unwrap().writable.is_empty());
        assert_eq!(
            parse("writable \"~/.cache\" \"/nix\"\nwritable \"~/.npm\"")
                .unwrap()
                .writable,
            ["~/.cache", "/nix", "~/.npm"]
        );
        for refused in [
            "writable",
            "writable \"\"",
            "writable 3",
            "writable dir=\"/a\"",
        ] {
            assert!(parse(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn padding_defaults_to_one_and_must_be_a_non_negative_integer() {
        assert_eq!(parse("").unwrap().padding, DEFAULT_PADDING);
        assert_eq!(Config::default().padding, DEFAULT_PADDING);
        assert_eq!(parse("padding 0").unwrap().padding, 0);
        assert_eq!(parse("padding 3").unwrap().padding, 3);
        assert!(parse("padding -1").is_err());
        assert!(parse("padding \"wide\"").is_err());
        assert!(parse("padding").is_err());
    }

    #[test]
    fn aliases_are_read_in_order() {
        let config =
            parse("alias poweroff \"systemctl poweroff\"\nalias notify \"notify-send %project\"\n")
                .unwrap();
        let alias = |name: &str, command: &str| Alias {
            name: name.to_string(),
            command: command.to_string(),
        };
        assert_eq!(
            config.aliases,
            vec![
                alias("poweroff", "systemctl poweroff"),
                alias("notify", "notify-send %project"),
            ]
        );
        assert!(parse("").unwrap().aliases.is_empty());
    }

    #[test]
    fn aliases_reject_bad_declarations() {
        assert!(parse("alias a \"x\"\nalias a \"y\"").is_err());
        assert!(parse("alias \"\" \"x\"").is_err());
        assert!(parse("alias \"a b\" \"x\"").is_err());
        assert!(parse("alias a").is_err());
        assert!(parse("alias a 3").is_err());
    }

    #[test]
    fn environment_fallback_command_is_an_optional_string() {
        assert_eq!(parse("").unwrap().environment.fallback_command, None);
        assert_eq!(
            parse("environment {\n fallback-command \"nix develop path:/g --command\"\n}")
                .unwrap()
                .environment
                .fallback_command
                .as_deref(),
            Some("nix develop path:/g --command")
        );
        assert!(parse("environment {\n fallback-command\n}").is_err());
        assert!(parse("environment {\n fallback-command \"\"\n}").is_err());
        assert!(parse("environment {\n fallback-command 3\n}").is_err());
    }

    #[test]
    fn environment_refuses_an_unknown_setting() {
        let error = parse("environment {\n fallback_command \"x\"\n}").unwrap_err();
        assert!(error.contains("fallback_command"), "{error}");
    }
}
