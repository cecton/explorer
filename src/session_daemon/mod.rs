//! One background session per repository: a process owns a pty that runs the app, and
//! each `explorer` started in the repository attaches to it, taking it over from the
//! terminal that had it. The app itself knows nothing of this and sees a normal terminal.

pub(crate) mod client;
mod daemon;
mod protocol;

/// What the app prints to ask the daemon to detach its client: an OSC with a private number,
/// which a terminal that sees it anyway ignores. The daemon removes it from the stream.
pub(crate) const DETACH_SEQUENCE: &[u8] = b"\x1b]5379;detach\x07";

pub(crate) struct Paths {
    pub(crate) socket: std::path::PathBuf,
    pub(crate) lock: std::path::PathBuf,
    /// The app's pid, so `--replace` can end a session whatever build speaks for it.
    pub(crate) pid: std::path::PathBuf,
    /// The arguments the running session was started with, for the client's notice.
    pub(crate) args: std::path::PathBuf,
    /// The daemon's stderr: its own failures, which no terminal shows.
    pub(crate) log: std::path::PathBuf,
}

const SOCKET_SUFFIX: usize = 40;

/// A hash names the session: a path can outgrow a socket address.
pub(crate) fn paths(root: &camino::Utf8Path) -> Result<Paths, String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    // SAFETY: plain syscall.
    let uid = unsafe { libc::getuid() };
    // A terminal without the variable (a bare ssh command, some launchers) must still reach
    // the session another terminal started, so the usual systemd directory is the fallback.
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(format!("/run/user/{uid}"))));
    let base = crate::util::socket::base(runtime, std::env::temp_dir(), SOCKET_SUFFIX);
    // A shared temp dir is the fallback, so the directory is one per user.
    let dir = base.join(format!("explorer-{uid}"));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .and_then(|()| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)))
        .map_err(|e| format!("could not make {}: {e}", dir.display()))?;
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

pub(crate) fn run_daemon(args: &[std::ffi::OsString]) -> ! {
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
    let args = encode_args(&forwarded);
    let mut command = vec![exe.as_str().into()];
    command.extend(forwarded);
    command.push("--inner".into());
    std::process::exit(daemon::serve(daemon::Config {
        socket: paths.socket,
        pid_file: paths.pid,
        args_file: paths.args,
        args,
        command,
        cwd: root.into_std_path_buf(),
        cols,
        rows,
        build_id,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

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
