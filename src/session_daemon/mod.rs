//! One background session per repository: a process owns a pty that runs the app, and
//! each `explorer` started in the repository attaches to it, taking it over from the
//! terminal that had it. The app sees a normal terminal and talks to the daemon through the
//! escape sequences below, its exit code and the environment the daemon starts it with.
//! `turn_marker` keeps each app's turn count in the daemon's runtime directory, for
//! `after-agents`.

pub(crate) mod client;
mod daemon;
mod protocol;
pub(crate) mod turn_marker;

/// What the app prints to talk to the daemon: an OSC with a private number, which a terminal
/// that sees it anyway ignores. The daemon removes it from the stream.
pub(crate) const COMMAND_PREFIX: &[u8] = b"\x1b]5379;";

/// Ends a command, and bounds how much the daemon holds back while waiting for it.
pub(crate) const COMMAND_END: u8 = 0x07;

pub(crate) const DETACH_SEQUENCE: &[u8] = b"\x1b]5379;detach\x07";

const SWITCH_COMMAND: &str = "switch;";

const READY_COMMAND: &str = "ready;";

/// Printed by `environment::LOADED_WRAPPER` once the source has run: an app below a source
/// that exits before it is one whose environment failed.
pub(crate) const LOADED_COMMAND: &[u8] = b"loaded";

/// What the app says once it runs, with its own pid: the process the daemon spawned may be a
/// wrapper that never execs the app (`sh -c 'cd x && nix develop ...'`), and SIGWINCH and
/// `--replace` must reach the app itself.
pub(crate) fn ready_sequence(pid: u32) -> Vec<u8> {
    let mut bytes = COMMAND_PREFIX.to_vec();
    bytes.extend_from_slice(format!("{READY_COMMAND}{pid}").as_bytes());
    bytes.push(COMMAND_END);
    bytes
}

pub(crate) fn parse_ready(body: &[u8]) -> Option<u32> {
    let digits = body.strip_prefix(READY_COMMAND.as_bytes())?;
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits)
        .ok()?
        .parse()
        .ok()
        // Past `pid_t` the kernel reads it as a process group, as `end_running` guards against.
        .filter(|pid| *pid > 0 && *pid <= i32::MAX as u32)
}

/// Asks the daemon to move its client to the session of `root`. Hex, so no path can end the
/// sequence early.
pub(crate) fn switch_sequence(root: &camino::Utf8Path) -> Vec<u8> {
    let mut bytes = COMMAND_PREFIX.to_vec();
    bytes.extend_from_slice(SWITCH_COMMAND.as_bytes());
    for byte in root.as_str().bytes() {
        bytes.extend_from_slice(format!("{byte:02x}").as_bytes());
    }
    bytes.push(COMMAND_END);
    bytes
}

/// Writes `sequence` to the terminal for the daemon to read. False outside a session: only a
/// client can act on what the app asks, so there is nobody to ask.
pub(crate) fn ask(sequence: &[u8]) -> bool {
    use std::io::Write;
    if !crate::cli::in_session() {
        return false;
    }
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(sequence).and_then(|()| out.flush());
    true
}

/// What the daemon of a root is doing, as far as another session can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionState {
    Running,
    /// Running, but started by a build this client cannot attach to.
    OtherBuild,
    Stopped,
}

/// One session the session picker can switch to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionEntry {
    pub root: camino::Utf8PathBuf,
    pub name: crate::util::path_style::ProjectPath,
    pub state: crate::session_daemon::SessionState,
    pub current: bool,
}

/// A session is running when its socket answers; its build file says whose it is.
pub(crate) fn state_of(root: &camino::Utf8Path) -> SessionState {
    let Ok(paths) = names(root) else {
        return SessionState::Stopped;
    };
    if !paths.socket.exists() || std::os::unix::net::UnixStream::connect(&paths.socket).is_err() {
        return SessionState::Stopped;
    }
    let theirs = std::fs::read_to_string(&paths.build).ok();
    if theirs.as_deref() == Some(build_id().as_str()) {
        SessionState::Running
    } else {
        SessionState::OtherBuild
    }
}

/// What the daemon told the app about its environment, once: the app removes it, so nothing
/// it starts inherits it.
pub(crate) fn take_notice() -> Option<String> {
    take_var(crate::environment::NOTICE_VAR)
}

/// The hash of the flake the daemon started the app under, taken like [`take_notice`].
pub(crate) fn take_flake_hash() -> Option<String> {
    take_var(crate::environment::FLAKE_HASH_VAR)
}

fn take_var(name: &str) -> Option<String> {
    let value = std::env::var_os(name)?;
    // SAFETY: `main` calls this before it starts any thread, so nothing reads the environment
    // concurrently.
    unsafe {
        std::env::remove_var(name);
    }
    let value = value.to_string_lossy().into_owned();
    Some(value).filter(|value| !value.is_empty())
}

/// Ends the running session of `root` and waits for it to be gone.
pub(crate) fn end(root: &camino::Utf8Path) -> Result<(), String> {
    crate::session_daemon::client::end_running(&paths(root)?)
}

/// The root of a `switch;<hex>` command body, `None` for anything else.
pub(crate) fn parse_switch(body: &[u8]) -> Option<camino::Utf8PathBuf> {
    let hex = body.strip_prefix(SWITCH_COMMAND.as_bytes())?;
    if hex.is_empty() || hex.len() % 2 != 0 {
        return None;
    }
    let bytes = hex
        .chunks(2)
        // `from_str_radix` would accept a leading sign; `to_digit` takes digits only.
        .map(|pair| {
            let nibble = |b: u8| char::from(b).to_digit(16);
            Some((nibble(pair[0])? * 16 + nibble(pair[1])?) as u8)
        })
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok().map(camino::Utf8PathBuf::from)
}

#[derive(Clone)]
pub(crate) struct Paths {
    pub(crate) socket: std::path::PathBuf,
    pub(crate) lock: std::path::PathBuf,
    /// The app's pid, so `--replace` can end a session whatever build speaks for it.
    pub(crate) pid: std::path::PathBuf,
    /// The arguments the running session was started with, for the client's notice.
    pub(crate) args: std::path::PathBuf,
    /// The build id of the running session, for a picker that must not offer what this
    /// client cannot attach to.
    pub(crate) build: std::path::PathBuf,
    /// The daemon's stderr: its own failures, which no terminal shows.
    pub(crate) log: std::path::PathBuf,
}

const SOCKET_SUFFIX: usize = 40;

/// Like `names`, after making the per-user runtime directory.
pub(crate) fn paths(root: &camino::Utf8Path) -> Result<Paths, String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = runtime_dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .and_then(|()| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)))
        .map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    names(root)
}

fn runtime_dir() -> std::path::PathBuf {
    // SAFETY: plain syscall.
    let uid = unsafe { libc::getuid() };
    // A terminal without the variable (a bare ssh command, some launchers) must still reach
    // the session another terminal started, so the usual systemd directory is the fallback.
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(format!("/run/user/{uid}"))));
    // `/tmp` rather than `TMPDIR`: every process must find every session at the same path,
    // whatever temp directory it inherited.
    let base = crate::util::socket::base(runtime, std::path::PathBuf::from("/tmp"), SOCKET_SUFFIX);
    // A shared temp dir is the fallback, so the directory is one per user.
    base.join(format!("explorer-{uid}"))
}

/// The files of a session, named by a hash: a path can outgrow a socket address. Creates
/// nothing, so a lister can ask for hundreds of roots.
pub(crate) fn names(root: &camino::Utf8Path) -> Result<Paths, String> {
    let dir = runtime_dir();
    let name = crate::util::fs::repo_hash(root)
        .ok_or_else(|| format!("could not read the repository root {root}"))?;
    let socket = dir.join(format!("{name}.sock"));
    if socket.as_os_str().len() > crate::util::socket::PATH_MAX {
        return Err(format!(
            "the session socket's path is too long: {}",
            socket.display()
        ));
    }
    Ok(Paths {
        socket,
        lock: dir.join(format!("{name}.lock")),
        pid: dir.join(format!("{name}.pid")),
        args: dir.join(format!("{name}.args")),
        build: dir.join(format!("{name}.build")),
        log: dir.join(format!("{name}.log")),
    })
}

/// The binary's path and modification time: a session started by another build is
/// not one this client should drive, whatever the repository.
pub(crate) fn build_id() -> String {
    // One answer per process: the starter's own daemon must never see a build that was
    // replaced between the two reads.
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(compute_build_id).clone()
}

fn compute_build_id() -> String {
    let exe = crate::util::process::exe().map(|path| path.as_std_path().to_path_buf());
    let modified = exe
        .as_ref()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_nanos().to_string());
    match (exe, modified) {
        (Some(exe), Some(modified)) => format!("{}:{modified}", exe.display()),
        // Unique, so two builds that cannot be told apart are never taken for the same one.
        _ => format!("unknown:{}", std::process::id()),
    }
}

/// NUL-separated, since an argument may hold anything but a NUL.
pub(crate) fn encode_args(args: &[std::ffi::OsString]) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = Vec::new();
    for arg in args {
        bytes.extend_from_slice(arg.as_bytes());
        bytes.push(0);
    }
    bytes
}

/// What a client hands the daemon it starts: one type owns both directions, so the two
/// sides cannot drift apart on argument positions.
#[derive(Debug, PartialEq)]
pub(crate) struct DaemonArgs {
    pub(crate) root: camino::Utf8PathBuf,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) build_id: String,
    pub(crate) forwarded: Vec<std::ffi::OsString>,
}

impl DaemonArgs {
    pub(crate) fn to_args(&self) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = vec![
            "session-daemon".into(),
            self.root.as_str().into(),
            self.cols.to_string().into(),
            self.rows.to_string().into(),
            self.build_id.as_str().into(),
        ];
        args.extend(self.forwarded.iter().cloned());
        args
    }

    pub(crate) fn parse(args: &[std::ffi::OsString]) -> Option<Self> {
        Some(Self {
            root: camino::Utf8PathBuf::from(args.first()?.to_str()?),
            cols: args.get(1)?.to_str()?.parse().ok()?,
            rows: args.get(2)?.to_str()?.parse().ok()?,
            build_id: args.get(3)?.to_str()?.to_owned(),
            forwarded: args[4..].to_vec(),
        })
    }
}

/// The `--env` of a launch, taken out of what the app is started with: only the daemon reads
/// it, and the app it starts must not see it.
fn take_env(
    forwarded: &mut Vec<std::ffi::OsString>,
) -> Option<crate::environment::EnvironmentOverride> {
    use crate::environment::EnvironmentOverride;
    let mut found = None;
    let mut rest = Vec::with_capacity(forwarded.len());
    let mut args = std::mem::take(forwarded).into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--env") => {
                if let Some(value) = args.next() {
                    found = EnvironmentOverride::from_wire(&value.to_string_lossy());
                }
            }
            Some(text) => match text.strip_prefix("--env=") {
                Some(value) => found = EnvironmentOverride::from_wire(value),
                None => rest.push(arg),
            },
            None => rest.push(arg),
        }
    }
    *forwarded = rest;
    found
}

/// The exit code with which the app asks for a new app in place: the daemon loads the
/// environment again and starts it on a fresh pty, so the client stays attached.
pub(crate) const RESTART_CODE: i32 = 75;

/// `session` reads the repository's session file, which belongs to the app's layer.
pub(crate) fn run_daemon(
    args: &[std::ffi::OsString],
    session: fn(&camino::Utf8Path) -> Result<crate::environment::SessionEnvironment, String>,
) -> ! {
    let Some(DaemonArgs {
        root,
        cols,
        rows,
        build_id,
        forwarded,
    }) = DaemonArgs::parse(args)
    else {
        eprintln!("usage: explorer session-daemon <root> <cols> <rows> <build_id> [args]");
        std::process::exit(2);
    };
    let paths = paths(&root).unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(1);
    });
    let Some(exe) = crate::util::process::exe() else {
        eprintln!("cannot find the explorer binary");
        std::process::exit(1);
    };
    // Recorded with `--env` in its wire form, so a later launch that names another one
    // hears that the session kept its own.
    let args = encode_args(&forwarded);
    let mut forwarded = forwarded;
    let forced = take_env(&mut forwarded);
    let mut command = vec![exe.as_str().into()];
    command.extend(forwarded);
    command.push("--inner".into());
    std::process::exit(daemon::serve(daemon::Config {
        socket: paths.socket,
        pid_file: paths.pid,
        args_file: paths.args,
        build_file: paths.build,
        args,
        command,
        cwd: root.clone().into_std_path_buf(),
        cols,
        rows,
        build_id,
        environment: Some(daemon::Environment {
            root,
            session: std::sync::Arc::new(session),
            forced,
        }),
        loading_delay: daemon::LOADING_DELAY,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_sequence_carries_the_root_in_hex() {
        let root = camino::Utf8Path::new("/repos/\u{e9}t\u{e9};x");
        let sequence = switch_sequence(root);
        assert!(sequence.starts_with(COMMAND_PREFIX));
        assert_eq!(sequence.iter().filter(|b| **b == COMMAND_END).count(), 1);
        let body = &sequence[COMMAND_PREFIX.len()..sequence.len() - 1];
        assert_eq!(parse_switch(body).as_deref(), Some(root));
        assert_eq!(parse_switch(b"switch;4"), None);
        assert_eq!(parse_switch(b"switch;zz"), None);
        assert_eq!(parse_switch(b"switch;+1"), None);
        assert_eq!(parse_switch(b"detach"), None);
    }

    #[test]
    fn a_ready_sequence_carries_the_pid() {
        let sequence = ready_sequence(4242);
        assert!(sequence.starts_with(COMMAND_PREFIX));
        let body = &sequence[COMMAND_PREFIX.len()..sequence.len() - 1];
        assert_eq!(parse_ready(body), Some(4242));
        assert_eq!(parse_ready(b"ready;"), None);
        assert_eq!(parse_ready(b"ready;0"), None);
        assert_eq!(parse_ready(b"ready;+1"), None);
        assert_eq!(parse_ready(b"ready;12x"), None);
        assert_eq!(parse_ready(b"ready;99999999999"), None);
        assert_eq!(parse_ready(b"ready;4294967295"), None);
        assert_eq!(parse_ready(b"detach"), None);
    }

    #[test]
    fn daemon_args_round_trip() {
        let args = DaemonArgs {
            root: "/repo".into(),
            cols: 120,
            rows: 40,
            build_id: "unknown:7".into(),
            forwarded: vec!["--theme".into(), "dark".into()],
        };
        assert_eq!(DaemonArgs::parse(&args.to_args()[1..]), Some(args));
    }
}
