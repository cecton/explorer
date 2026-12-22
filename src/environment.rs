//! The environment a session's app runs in. The daemon runs the app inside the repository's
//! own environment rather than letting it inherit the shell that started the daemon: a
//! session opened from the picker, or restarted after its daemon died, has no shell inside
//! the project's devshell to inherit from.

/// The variables a devshell points at the scratch directory of its own run: a nix build gets
/// one, and every spelling of a temp directory names it. A session that inherited it would put
/// every temp file of every tool in a hidden per-session directory, which the sandbox's private
/// `/tmp` would then hide. `--command` leaves the directory behind too, one per start. Cleared
/// before the app starts, `TMPDIR` too: what the app starts on the host uses `/tmp`, which a
/// `cargo clean` cannot delete under it the way it would the per-repository directory.
const CLEARED: [&str; 5] = ["TMP", "TEMP", "TEMPDIR", "NIX_BUILD_TOP", "TMPDIR"];

/// The flake's devshell, kept as a nix profile in Explorer's per-repository directory: a profile
/// is a GC root, so a garbage collection with no session open keeps the toolchain. Every
/// generation is kept, so a branch on an older `flake.lock` finds its shell again.
const PROFILE: &str = "devshell";

/// One directory per `flake.lock`, holding a GC root for each of its inputs: the profile keeps
/// the shell but not the sources nix needs to evaluate the flake again.
const INPUTS: &str = "devshell-inputs";

const COMPLETE: &str = ".complete";

/// What the daemon tells the app at startup about its environment, passed this way since the
/// app runs below the command that loads that environment. The app removes it, so nothing it
/// starts inherits it.
pub const NOTICE_VAR: &str = "EXPLORER_ENV_NOTICE";

/// The [`flake_nix_hash`] of the flake the app was started under, passed and removed like
/// [`NOTICE_VAR`]: the app turns it into a baseline with [`loaded_flake`] and compares that
/// with the files on disk to say when `:restart` would load another devshell.
pub const FLAKE_HASH_VAR: &str = "EXPLORER_FLAKE_HASH";

pub const FLAKE_CHANGED_NOTICE: &str = "flake.nix changed; :restart to load it";

/// The files whose content decides the devshell, as the watcher sees them.
pub const FLAKE_FILES: [&str; 2] = ["flake.nix", "flake.lock"];

/// How the session file says this repository's environment is loaded.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentOverride {
    /// The repository's trusted `flake.nix`, else the `fallback-command` of `config.kdl`.
    #[default]
    Auto,
    /// The daemon's environment, flake or not.
    None,
    /// This command, with the app's own command line appended to it.
    Command(String),
}

impl std::fmt::Display for EnvironmentOverride {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnvironmentOverride::Auto => f.write_str("auto"),
            EnvironmentOverride::None => f.write_str("none"),
            EnvironmentOverride::Command(command) => f.write_str(command),
        }
    }
}

impl EnvironmentOverride {
    /// What `:env` and `--env` make of their argument: `auto`, `none`, or any other text as
    /// the command itself.
    pub fn parse_setting(text: &str) -> Self {
        match text {
            "auto" => EnvironmentOverride::Auto,
            "none" => EnvironmentOverride::None,
            command => EnvironmentOverride::Command(command.to_string()),
        }
    }

    /// One argument, for `--env`: a command that reads as `auto` or `none`, and that a shell
    /// line may hold, keeps its meaning through the daemon's argument list.
    pub fn to_wire(&self) -> String {
        match self {
            EnvironmentOverride::Auto => "auto".to_string(),
            EnvironmentOverride::None => "none".to_string(),
            EnvironmentOverride::Command(command) => format!("command:{command}"),
        }
    }

    pub fn from_wire(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(EnvironmentOverride::Auto),
            "none" => Some(EnvironmentOverride::None),
            text => text
                .strip_prefix("command:")
                .map(|command| EnvironmentOverride::Command(command.to_string())),
        }
    }
}

/// The part of a session file the daemon reads.
#[derive(Debug, Default, serde::Deserialize)]
pub struct SessionEnvironment {
    #[serde(default)]
    pub environment: EnvironmentOverride,
    #[serde(default)]
    pub trusted: bool,
}

/// The command the app's own command line is appended to.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    Flake,
    Command(String),
}

impl Source {
    /// A prefix, not a whole command: what follows it is the program and its arguments, so
    /// `nix develop --command` and `direnv exec .` both read as they would on a shell line.
    /// The line goes through `sh -c`, which is what makes its quoting and its own `$@` work.
    /// Only the flake's line is Explorer's to extend with a profile: a command is the user's.
    fn prefix(&self, dir: Option<&camino::Utf8Path>) -> Vec<std::ffi::OsString> {
        match (self, dir) {
            (Source::Flake, None) => words(&["nix", "develop", "--command"]),
            (Source::Flake, Some(dir)) => words(&[
                "nix",
                "develop",
                "--profile",
                dir.join(PROFILE).as_str(),
                "--command",
            ]),
            (Source::Command(line), _) => words(&["sh", "-c", &format!("{line} \"$@\""), "sh"]),
        }
    }
}

fn words(words: &[&str]) -> Vec<std::ffi::OsString> {
    words.iter().map(std::ffi::OsString::from).collect()
}

/// The source for a root, and a notice when a flake was passed over. A flake runs code from
/// the repository (its evaluation and `shellHook`), so it waits for the repository to be
/// trusted; the other commands are the user's own.
pub fn choose(
    session: &SessionEnvironment,
    has_flake: bool,
    fallback: Option<&str>,
) -> (Option<Source>, Option<String>) {
    match &session.environment {
        EnvironmentOverride::None => (None, None),
        EnvironmentOverride::Command(line) => (Some(Source::Command(line.clone())), None),
        EnvironmentOverride::Auto => {
            let fallback = fallback.map(|line| Source::Command(line.to_string()));
            match (has_flake, session.trusted) {
                (true, true) => (Some(Source::Flake), None),
                (true, false) => (
                    fallback,
                    Some("flake.nix not loaded: this repository is not trusted (:trust)".into()),
                ),
                (false, _) => (fallback, None),
            }
        }
    }
}

/// Run between the source and `env`: it tells the daemon the source has loaded, so an exit
/// after it is the app's own and not a failed environment. A source runs it only once it
/// has succeeded, and the daemon cuts the sequence out of what the terminal shows.
pub(crate) const LOADED_WRAPPER: [&str; 4] = [
    "sh",
    "-c",
    "printf '\\033]5379;loaded\\007'; exec \"$@\"",
    "sh",
];

/// The app's command line, preceded by `prefix`, by [`LOADED_WRAPPER`] and by the `env -u`
/// that clears [`CLEARED`]: the app runs after `env`, so what it clears is gone for the whole
/// session. `TMPDIR` is cleared too, so the source's scratch directory stays the source's.
///
/// `shell` is set back after the source ran: stdenv sets `SHELL` to its non-interactive bash,
/// which terminal panes would then open. Unsetting it is not enough, since panes fall back to
/// the first `bash` on `PATH`, and inside a devshell that is the same one.
fn wrap(
    prefix: Vec<std::ffi::OsString>,
    shell: Option<&std::ffi::OsStr>,
    app: Vec<std::ffi::OsString>,
) -> Vec<std::ffi::OsString> {
    let mut command = prefix;
    command.extend(words(&LOADED_WRAPPER));
    command.push("env".into());
    for name in CLEARED {
        command.push("-u".into());
        command.push(name.into());
    }
    if let Some(shell) = shell {
        let mut assignment = std::ffi::OsString::from("SHELL=");
        assignment.push(shell);
        command.push(assignment);
    }
    command.extend(app);
    command
}

/// Read by the daemon before any source runs, so it is the user's shell and not the
/// devshell's.
fn login_shell() -> Option<std::ffi::OsString> {
    login_shell_from(|name| std::env::var_os(name), passwd_shell)
}

/// Under `IN_NIX_SHELL` the daemon's launcher was inside a devshell, whose `SHELL` is stdenv's
/// bash rather than the user's.
fn login_shell_from(
    get: impl Fn(&str) -> Option<std::ffi::OsString>,
    passwd: impl FnOnce() -> Option<std::ffi::OsString>,
) -> Option<std::ffi::OsString> {
    get("IN_NIX_SHELL")
        .is_none()
        .then(|| get("SHELL"))
        .flatten()
        .filter(|shell| !shell.is_empty())
        .or_else(passwd)
}

fn passwd_shell() -> Option<std::ffi::OsString> {
    use std::os::unix::ffi::OsStrExt;
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // `getpwuid_r` rather than `getpwuid`: the daemon has other threads by now, and the
    // latter returns a static buffer.
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() || entry.pw_shell.is_null() {
        return None;
    }
    let shell = unsafe { std::ffi::CStr::from_ptr(entry.pw_shell) };
    (!shell.is_empty()).then(|| std::ffi::OsStr::from_bytes(shell.to_bytes()).to_owned())
}

/// The command line the daemon runs, and what the app is told at startup about its environment.
#[derive(Debug, Default)]
pub struct Resolved {
    pub command: Vec<std::ffi::OsString>,
    pub notice: Option<String>,
    pub flake_inputs: Option<camino::Utf8PathBuf>,
    pub source: Option<Source>,
}

/// A source that fails is never replaced by the fallback: the daemon starts the app with no
/// source and a notice instead, since the wrong toolchain loaded quietly is worse.
///
/// `dir` is Explorer's per-repository directory (`build_dir::for_root`), if there is one: the
/// flake's profile lives there.
pub fn resolve(
    session: &SessionEnvironment,
    has_flake: bool,
    dir: Option<&camino::Utf8Path>,
    app: Vec<std::ffi::OsString>,
) -> Resolved {
    resolve_with(
        session,
        has_flake,
        fallback_from_config().as_deref(),
        login_shell().as_deref(),
        launched_from_nix_shell(),
        dir,
        app,
    )
}

pub fn resolve_with(
    session: &SessionEnvironment,
    has_flake: bool,
    fallback: Option<&str>,
    shell: Option<&std::ffi::OsStr>,
    from_nix_shell: bool,
    dir: Option<&camino::Utf8Path>,
    app: Vec<std::ffi::OsString>,
) -> Resolved {
    let (source, notice) = choose(session, has_flake, fallback);
    let flake_inputs = match (&source, dir) {
        (Some(Source::Flake), Some(dir)) => Some(dir.to_owned()),
        _ => None,
    };
    let command = match &source {
        Some(source) => wrap(source.prefix(dir), shell, app),
        None => app,
    };
    Resolved {
        command,
        notice: with_nix_shell_notice(notice, from_nix_shell),
        flake_inputs,
        source,
    }
}

/// Read in the daemon, whose environment is the launcher's: no source has run in it.
pub fn launched_from_nix_shell() -> bool {
    std::env::var_os("IN_NIX_SHELL").is_some()
}

pub const NIX_SHELL_NOTICE: &str = "started from a nix shell: its variables leak into this session; start explorer from a plain shell";

/// Explorer cannot undo a devshell it was launched from: `nix develop` keeps the environment
/// it is given, and without a source it is the session's whole environment. So it is said
/// rather than scrubbed, beside whatever else the session has to say.
pub fn with_nix_shell_notice(notice: Option<String>, from_nix_shell: bool) -> Option<String> {
    if from_nix_shell {
        Some(join_notice(notice, NIX_SHELL_NOTICE))
    } else {
        notice
    }
}

/// `next` after the notice already set, so that neither hides the other.
pub fn join_notice(notice: Option<String>, next: &str) -> String {
    match notice {
        Some(notice) => format!("{notice}; {next}"),
        None => next.to_string(),
    }
}

/// A sha256 of `flake.nix` then `flake.lock` (nothing for a missing lock), `None` without a
/// readable `flake.nix`. Content rather than modification time: a save or a checkout that
/// restores the same bytes loads the same devshell.
pub fn flake_hash(root: &camino::Utf8Path) -> Option<String> {
    Some(hash_with_lock(
        root,
        &std::fs::read(root.join("flake.nix")).ok()?,
    ))
}

fn hash_with_lock(root: &camino::Utf8Path, flake_nix: &[u8]) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(flake_nix);
    if let Ok(lock) = std::fs::read(root.join("flake.lock")) {
        hasher.update(lock);
    }
    hex::encode(hasher.finalize())
}

/// A sha256 of `flake.nix` alone, `None` without a readable one. The daemon takes it before
/// nix runs, since `flake.lock` is not settled until the evaluation has written it.
pub fn flake_nix_hash(root: &camino::Utf8Path) -> Option<String> {
    Some(sha256_hex(&std::fs::read(root.join("flake.nix")).ok()?))
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoadedFlake {
    /// The [`flake_hash`] of the devshell that loaded, to compare later changes with.
    Loaded(String),
    /// `flake.nix` is no longer the one nix evaluated: the devshell is stale from the start.
    EditedDuringEvaluation,
}

/// `flake.lock` is taken now, after the evaluation, because nix creates or rewrites it then,
/// and that write belongs to the devshell that loaded; `flake.nix` is checked against the
/// [`flake_nix_hash`] the daemon took before nix ran. `flake.nix` is read once, so the check
/// and the baseline see the same bytes.
pub fn loaded_flake(root: &camino::Utf8Path, evaluated: &str) -> LoadedFlake {
    match std::fs::read(root.join("flake.nix")) {
        Ok(flake_nix) if sha256_hex(&flake_nix) == evaluated => {
            LoadedFlake::Loaded(hash_with_lock(root, &flake_nix))
        }
        _ => LoadedFlake::EditedDuringEvaluation,
    }
}

pub fn flake_changed(root: &camino::Utf8Path, loaded: &str) -> bool {
    flake_hash(root).as_deref() != Some(loaded)
}

/// Gives every input of the root's `flake.lock` a GC root under `dir`, once per lock: the
/// profile keeps the devshell, but evaluating the flake again after a garbage collection needs
/// its inputs' sources too, which nix would otherwise download again. Roots of earlier locks
/// stay, so switching back to a branch finds everything.
pub fn root_flake_inputs(root: &camino::Utf8Path, dir: &camino::Utf8Path) -> Result<(), String> {
    let lock = std::fs::read(root.join("flake.lock"))
        .map_err(|error| format!("cannot read flake.lock: {error}"))?;
    let inputs = dir.join(INPUTS);
    let target = inputs.join(sha256_hex(&lock));
    // Written last: a start cut short leaves no marker, and the next one adds the roots again
    // over what is there. The roots are made in place, since nix records each by the path of
    // its link, so a link moved after it was made roots nothing.
    let complete = target.join(COMPLETE);
    if complete.exists() {
        return Ok(());
    }
    let output = std::process::Command::new("nix")
        .args(["flake", "archive", "--json"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("cannot run nix flake archive: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "nix flake archive: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let archive: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("nix flake archive printed no JSON: {error}"))?;
    std::fs::create_dir_all(&target).map_err(|error| format!("cannot make {target}: {error}"))?;
    for (name, path) in input_roots(&archive) {
        add_root(&target.join(name), &path)?;
    }
    std::fs::write(&complete, "").map_err(|error| format!("cannot write {complete}: {error}"))
}

fn add_root(link: &camino::Utf8Path, store_path: &str) -> Result<(), String> {
    let output = std::process::Command::new("nix-store")
        .args(["--add-root", link.as_str(), "--realise", store_path])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("cannot run nix-store: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "nix-store --add-root {link}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Every input of `nix flake archive --json`, nested ones included, named by its path of input
/// names joined with dashes (`rust-overlay-nixpkgs`), with its store path. The flake's own
/// source is left out: it changes with every edit of the repository.
fn input_roots(archive: &serde_json::Value) -> Vec<(String, String)> {
    fn walk(inputs: Option<&serde_json::Value>, prefix: &str, roots: &mut Vec<(String, String)>) {
        let Some(inputs) = inputs.and_then(serde_json::Value::as_object) else {
            return;
        };
        for (name, input) in inputs {
            let name = match prefix {
                "" => name.clone(),
                prefix => format!("{prefix}-{name}"),
            };
            if let Some(path) = input.get("path").and_then(serde_json::Value::as_str) {
                roots.push((name.clone(), path.to_string()));
            }
            walk(input.get("inputs"), &name, roots);
        }
    }
    let mut roots = Vec::new();
    walk(archive.get("inputs"), "", &mut roots);
    roots
}

/// Its failure is the daemon's, which is the session log.
fn fallback_from_config() -> Option<String> {
    match crate::config::Config::load() {
        Ok(config) => config.environment.fallback_command,
        Err(error) => {
            eprintln!("environment: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(environment: EnvironmentOverride, trusted: bool) -> SessionEnvironment {
        SessionEnvironment {
            environment,
            trusted,
        }
    }

    fn app() -> Vec<std::ffi::OsString> {
        words(&["/bin/explorer", "--inner"])
    }

    #[test]
    fn the_flake_runs_the_app_inside_nix_without_the_devshells_temp_dir() {
        let command = resolve_with(
            &session(EnvironmentOverride::Auto, true),
            true,
            None,
            Some("/bin/zsh".as_ref()),
            false,
            None,
            app(),
        );
        let expected = [
            "nix",
            "develop",
            "--command",
            "sh",
            "-c",
            "printf '\\033]5379;loaded\\007'; exec \"$@\"",
            "sh",
            "env",
            "-u",
            "TMP",
            "-u",
            "TEMP",
            "-u",
            "TEMPDIR",
            "-u",
            "NIX_BUILD_TOP",
            "-u",
            "TMPDIR",
            "SHELL=/bin/zsh",
            "/bin/explorer",
            "--inner",
        ];
        assert_eq!(command.command, words(&expected));
        assert_eq!(command.notice, None);
        assert_eq!(command.flake_inputs, None);
    }

    #[test]
    fn with_a_per_repository_directory_the_flake_keeps_its_profile_there() {
        let dir = camino::Utf8Path::new("/repo/target/explorer");
        let command = resolve_with(
            &session(EnvironmentOverride::Auto, true),
            true,
            None,
            None,
            false,
            Some(dir),
            app(),
        );
        let expected = [
            "nix",
            "develop",
            "--profile",
            "/repo/target/explorer/devshell",
            "--command",
            "sh",
            "-c",
            "printf '\\033]5379;loaded\\007'; exec \"$@\"",
            "sh",
            "env",
            "-u",
            "TMP",
            "-u",
            "TEMP",
            "-u",
            "TEMPDIR",
            "-u",
            "NIX_BUILD_TOP",
            "-u",
            "TMPDIR",
            "/bin/explorer",
            "--inner",
        ];
        assert_eq!(command.command, words(&expected));
        assert_eq!(command.flake_inputs.as_deref(), Some(dir));
    }

    #[test]
    fn a_command_gets_no_profile_and_no_temp_dir() {
        let dir = camino::Utf8Path::new("/repo/target/explorer");
        let mine = EnvironmentOverride::Command("nix develop path:/g --command".into());
        let command = resolve_with(
            &session(mine, true),
            true,
            None,
            None,
            false,
            Some(dir),
            app(),
        );
        assert_eq!(
            &command.command[..4],
            words(&["sh", "-c", "nix develop path:/g --command \"$@\"", "sh"])
        );
        assert!(
            !command
                .command
                .iter()
                .any(|word| word.to_string_lossy().starts_with("TMPDIR="))
        );
        assert!(!command.command.contains(&"--profile".into()));
        assert_eq!(command.flake_inputs, None);
    }

    #[test]
    fn a_command_is_a_prefix_the_app_is_appended_to() {
        let mine = EnvironmentOverride::Command("direnv exec .".into());
        let command = resolve_with(&session(mine, false), false, None, None, false, None, app());
        let expected = [
            "sh",
            "-c",
            "direnv exec . \"$@\"",
            "sh",
            "sh",
            "-c",
            "printf '\\033]5379;loaded\\007'; exec \"$@\"",
            "sh",
            "env",
            "-u",
            "TMP",
            "-u",
            "TEMP",
            "-u",
            "TEMPDIR",
            "-u",
            "NIX_BUILD_TOP",
            "-u",
            "TMPDIR",
            "/bin/explorer",
            "--inner",
        ];
        assert_eq!(command.command, words(&expected));
    }

    #[test]
    fn a_launcher_in_a_nix_shell_is_told_beside_the_other_notice() {
        let untrusted = session(EnvironmentOverride::Auto, false);
        let resolved = resolve_with(&untrusted, true, None, None, true, None, app());
        let notice = resolved.notice.unwrap();
        assert!(notice.contains("not trusted"));
        assert!(notice.ends_with(NIX_SHELL_NOTICE));
        let none = session(EnvironmentOverride::None, false);
        let resolved = resolve_with(&none, false, None, None, true, None, app());
        assert_eq!(resolved.notice.as_deref(), Some(NIX_SHELL_NOTICE));
        let resolved = resolve_with(&none, false, None, None, false, None, app());
        assert_eq!(resolved.notice, None);
    }

    #[test]
    fn the_source_is_the_one_chosen() {
        let trusted = session(EnvironmentOverride::Auto, true);
        let resolved = resolve_with(&trusted, true, None, None, false, None, app());
        assert_eq!(resolved.source, Some(Source::Flake));
        let resolved = resolve_with(&trusted, false, None, None, false, None, app());
        assert_eq!(resolved.source, None);
    }

    #[test]
    fn a_notice_is_joined_to_the_one_already_set() {
        assert_eq!(join_notice(None, "b"), "b");
        assert_eq!(join_notice(Some("a".into()), "b"), "a; b");
    }

    #[test]
    fn a_session_that_loads_nothing_runs_the_app_as_it_is() {
        let none = session(EnvironmentOverride::None, true);
        assert_eq!(
            resolve_with(
                &none,
                true,
                Some("generic"),
                Some("/bin/zsh".as_ref()),
                false,
                Some("/repo/target/explorer".into()),
                app()
            )
            .command,
            app()
        );
        let auto = session(EnvironmentOverride::Auto, true);
        assert_eq!(
            resolve_with(
                &auto,
                false,
                None,
                Some("/bin/zsh".as_ref()),
                false,
                None,
                app()
            )
            .command,
            app()
        );
    }

    #[test]
    fn the_wrapped_app_gets_no_temp_dir_not_even_the_devshells() {
        let source =
            Source::Command("DEV=1 TMPDIR=/tmp/nix-shell.x NIX_BUILD_TOP=/tmp/nix-shell.x".into());
        let command = wrap(
            source.prefix(None),
            None,
            words(&[
                "/bin/sh",
                "-c",
                r#"printf %s/%s/%s "${TMPDIR-unset}" "${NIX_BUILD_TOP-unset}" "$DEV""#,
            ]),
        );
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "\x1b]5379;loaded\x07unset/unset/1"
        );
    }

    #[test]
    fn every_input_is_rooted_by_its_path_of_names() {
        let archive = serde_json::json!({
            "path": "/nix/store/self-source",
            "inputs": {
                "flake-utils": {
                    "path": "/nix/store/fu-source",
                    "inputs": { "systems": { "path": "/nix/store/sys-source", "inputs": {} } }
                },
                "nixpkgs": { "path": "/nix/store/np-source", "inputs": {} },
                "rust-overlay": {
                    "path": "/nix/store/ro-source",
                    "inputs": { "nixpkgs": { "path": "/nix/store/ro-np-source", "inputs": {} } }
                }
            }
        });
        let expected: Vec<(String, String)> = [
            ("flake-utils", "/nix/store/fu-source"),
            ("flake-utils-systems", "/nix/store/sys-source"),
            ("nixpkgs", "/nix/store/np-source"),
            ("rust-overlay", "/nix/store/ro-source"),
            ("rust-overlay-nixpkgs", "/nix/store/ro-np-source"),
        ]
        .iter()
        .map(|(name, path)| (name.to_string(), path.to_string()))
        .collect();
        assert_eq!(input_roots(&archive), expected);
        assert!(input_roots(&serde_json::json!({ "path": "/nix/store/x" })).is_empty());
    }

    #[test]
    fn the_wrapped_app_gets_the_daemons_shell_back_from_the_devshell() {
        let source = Source::Command("SHELL=/nix/store/x-bash/bin/bash".into());
        let command = wrap(
            source.prefix(None),
            Some("/bin/zsh".as_ref()),
            words(&["/bin/sh", "-c", r#"printf %s "$SHELL""#]),
        );
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "\x1b]5379;loaded\x07/bin/zsh"
        );
    }

    #[test]
    fn the_passwd_entry_has_a_shell() {
        assert!(passwd_shell().is_some_and(|shell| !shell.is_empty()));
    }

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into())
        }
    }

    fn passwd() -> Option<std::ffi::OsString> {
        Some("/usr/bin/fish".into())
    }

    #[test]
    fn the_login_shell_is_shell_outside_a_nix_shell() {
        assert_eq!(
            login_shell_from(vars(&[("SHELL", "/bin/zsh")]), passwd),
            Some("/bin/zsh".into())
        );
    }

    #[test]
    fn the_login_shell_ignores_a_devshells_shell() {
        let get = vars(&[
            ("SHELL", "/nix/store/x-bash/bin/bash"),
            ("IN_NIX_SHELL", "impure"),
        ]);
        assert_eq!(login_shell_from(get, passwd), passwd());
    }

    #[test]
    fn an_empty_shell_falls_back_to_the_passwd_entry() {
        assert_eq!(login_shell_from(vars(&[("SHELL", "")]), passwd), passwd());
    }

    #[test]
    fn the_session_override_comes_before_the_flake_and_the_fallback() {
        let fallback = Some("generic");
        let command = EnvironmentOverride::Command("mine".into());
        assert_eq!(
            choose(&session(command, true), true, fallback),
            (Some(Source::Command("mine".into())), None)
        );
        assert_eq!(
            choose(&session(EnvironmentOverride::None, true), true, fallback),
            (None, None)
        );
    }

    #[test]
    fn a_trusted_flake_comes_before_the_fallback() {
        let auto = |trusted| session(EnvironmentOverride::Auto, trusted);
        assert_eq!(
            choose(&auto(true), true, Some("generic")),
            (Some(Source::Flake), None)
        );
        assert_eq!(
            choose(&auto(true), false, Some("generic")),
            (Some(Source::Command("generic".into())), None)
        );
        assert_eq!(choose(&auto(true), false, None), (None, None));
    }

    #[test]
    fn an_untrusted_flake_is_not_run_and_says_so() {
        let auto = session(EnvironmentOverride::Auto, false);
        let (source, notice) = choose(&auto, true, None);
        assert_eq!(source, None);
        assert!(notice.is_some_and(|notice| notice.contains("not trusted")));
        let (source, _) = choose(&auto, true, Some("generic"));
        assert_eq!(source, Some(Source::Command("generic".into())));
    }

    #[test]
    fn a_session_without_the_fields_is_auto_and_untrusted() {
        let read: SessionEnvironment = serde_json::from_str("{}").unwrap();
        assert_eq!(read.environment, EnvironmentOverride::Auto);
        assert!(!read.trusted);
        let read: SessionEnvironment =
            serde_json::from_str(r#"{ "environment": { "command": "x" }, "trusted": true }"#)
                .unwrap();
        assert_eq!(read.environment, EnvironmentOverride::Command("x".into()));
        let read: SessionEnvironment =
            serde_json::from_str(r#"{ "environment": "none" }"#).unwrap();
        assert_eq!(read.environment, EnvironmentOverride::None);
    }

    fn flake_root() -> (tempfile::TempDir, camino::Utf8PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();
        std::fs::write(root.join("flake.nix"), "{ outputs = _: { }; }").unwrap();
        std::fs::write(root.join("flake.lock"), "{ \"version\": 7 }").unwrap();
        (dir, root)
    }

    #[test]
    fn the_same_flake_content_is_not_a_change() {
        let (_dir, root) = flake_root();
        let loaded = flake_hash(&root).unwrap();
        std::fs::write(root.join("flake.nix"), "{ outputs = _: { }; }").unwrap();
        assert!(!flake_changed(&root, &loaded));
    }

    #[test]
    fn an_edited_flake_or_lock_is_a_change() {
        let (_dir, root) = flake_root();
        let loaded = flake_hash(&root).unwrap();
        std::fs::write(root.join("flake.lock"), "{ \"version\": 8 }").unwrap();
        assert!(flake_changed(&root, &loaded));
        let loaded = flake_hash(&root).unwrap();
        std::fs::write(root.join("flake.nix"), "{ outputs = _: { x = 1; }; }").unwrap();
        assert!(flake_changed(&root, &loaded));
    }

    #[test]
    fn a_removed_lock_is_a_change_and_a_missing_one_hashes_as_empty() {
        let (_dir, root) = flake_root();
        let loaded = flake_hash(&root).unwrap();
        std::fs::remove_file(root.join("flake.lock")).unwrap();
        assert!(flake_changed(&root, &loaded));
        let unlocked = flake_hash(&root).unwrap();
        std::fs::write(root.join("flake.lock"), "").unwrap();
        assert!(!flake_changed(&root, &unlocked));
    }

    #[test]
    fn a_removed_flake_is_a_change() {
        let (_dir, root) = flake_root();
        let loaded = flake_hash(&root).unwrap();
        std::fs::remove_file(root.join("flake.nix")).unwrap();
        assert!(flake_changed(&root, &loaded));
    }

    fn assert_taken_in(root: &camino::Utf8Path, evaluated: &str) {
        let LoadedFlake::Loaded(baseline) = loaded_flake(root, evaluated) else {
            panic!("the evaluated flake.nix is on disk");
        };
        assert_eq!(Some(baseline.clone()), flake_hash(root));
        std::fs::write(root.join("flake.nix"), "{ outputs = _: { }; }").unwrap();
        assert!(!flake_changed(root, &baseline));
    }

    #[test]
    fn a_lock_created_by_the_evaluation_is_taken_in() {
        let (_dir, root) = flake_root();
        std::fs::remove_file(root.join("flake.lock")).unwrap();
        let evaluated = flake_nix_hash(&root).unwrap();
        std::fs::write(root.join("flake.lock"), "{ \"version\": 7 }").unwrap();
        assert_taken_in(&root, &evaluated);
    }

    #[test]
    fn a_lock_rewritten_by_the_evaluation_is_taken_in() {
        let (_dir, root) = flake_root();
        let evaluated = flake_nix_hash(&root).unwrap();
        std::fs::write(root.join("flake.lock"), "{ \"version\": 8 }").unwrap();
        assert_taken_in(&root, &evaluated);
    }

    #[test]
    fn a_flake_edited_during_the_evaluation_is_reported() {
        let (_dir, root) = flake_root();
        let evaluated = flake_nix_hash(&root).unwrap();
        std::fs::write(root.join("flake.nix"), "{ outputs = _: { x = 1; }; }").unwrap();
        assert_eq!(
            loaded_flake(&root, &evaluated),
            LoadedFlake::EditedDuringEvaluation
        );
    }

    #[test]
    fn a_flake_removed_during_the_evaluation_is_reported() {
        let (_dir, root) = flake_root();
        let evaluated = flake_nix_hash(&root).unwrap();
        std::fs::remove_file(root.join("flake.nix")).unwrap();
        assert_eq!(
            loaded_flake(&root, &evaluated),
            LoadedFlake::EditedDuringEvaluation
        );
    }
}
