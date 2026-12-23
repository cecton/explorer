//! The terminal side: connects to the project's session, starting it when there is none,
//! and relays the keyboard and the screen.

const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const REPLACE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const PID_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

fn terminal_size() -> (u16, u16) {
    // SAFETY: `winsize` is plain data and TIOCGWINSZ fills it.
    let size = unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        (libc::ioctl(1, libc::TIOCGWINSZ, &mut size) == 0).then_some(size)
    };
    match size {
        Some(size) if size.ws_col > 0 && size.ws_row > 0 => (size.ws_col, size.ws_row),
        _ => (80, 24),
    }
}

fn is_terminal() -> bool {
    // SAFETY: plain syscalls on the standard descriptors.
    unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 }
}

struct Terminal {
    saved: libc::termios,
    /// Off the app's screen while a slow environment loads.
    left: bool,
}

impl Terminal {
    fn enter() -> std::io::Result<Self> {
        // SAFETY: `termios` is plain data; tcgetattr fills it before it is read.
        let saved = unsafe {
            let mut saved: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut saved) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            saved
        };
        let mut raw = saved;
        // SAFETY: both calls only touch the struct and the standard input.
        unsafe {
            libc::cfmakeraw(&mut raw);
            if libc::tcsetattr(0, libc::TCSANOW, &raw) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        let terminal = Self { saved, left: false };
        // The app sets the title itself; the shell's comes back on exit.
        write_stdout(TITLE_PUSH);
        enter_screen();
        Ok(terminal)
    }

    /// Raw all the same: the pty does the echo and line editing a prompt needs.
    fn leave(&mut self) {
        if !self.left {
            leave_screen();
            self.left = true;
        }
    }

    fn resume(&mut self) {
        if self.left {
            enter_screen();
            self.left = false;
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Left twice, the second pair of pops would take the shell's own entries.
        self.leave();
        write_stdout(TITLE_POP);
        // SAFETY: restores what `enter` read from the same descriptor.
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.saved);
        }
    }
}

/// The process on the pty switches these on once, at its own startup, and a terminal that
/// attaches later never saw them. Same calls and order as `OutputDevice::setup_full_screen_tui`.
fn enter_screen() {
    use r3bl_tui::ansi_output::{cursor_visibility, terminal_modes};
    write_stdout(
        [
            terminal_modes::enable_bracketed_paste(),
            terminal_modes::enable_mouse_tracking(),
            terminal_modes::enable_keyboard_enhancement(),
            terminal_modes::enable_modify_other_keys(),
            terminal_modes::enter_alternate_screen(),
            cursor_visibility::hide_cursor(),
        ]
        .concat()
        .as_bytes(),
    );
}

fn leave_screen() {
    use r3bl_tui::ansi_output::{color_ops, cursor_visibility, terminal_modes};
    write_stdout(
        [
            color_ops::reset_color(),
            terminal_modes::disable_modify_other_keys(),
            // Twice: the process on the pty pushed its own entry on the stack when it
            // started, and a pop on an empty stack does nothing.
            terminal_modes::disable_keyboard_enhancement(),
            terminal_modes::disable_keyboard_enhancement(),
            terminal_modes::disable_bracketed_paste(),
            terminal_modes::disable_mouse_tracking(),
            terminal_modes::exit_alternate_screen(),
            cursor_visibility::show_cursor(),
        ]
        .concat()
        .as_bytes(),
    );
}

const TITLE_PUSH: &[u8] = b"\x1b[22;0t";
const TITLE_POP: &[u8] = b"\x1b[23;0t";

fn write_stdout(bytes: &[u8]) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(bytes).and_then(|()| out.flush());
}

struct Lock {
    _file: std::fs::File,
}

impl Lock {
    fn take(path: &std::path::Path) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)?;
        Ok(Self { _file: file })
    }
}

fn start_daemon(
    paths: &crate::session_daemon::Paths,
    root: &camino::Utf8Path,
    forwarded: &[std::ffi::OsString],
) -> Result<std::os::unix::net::UnixStream, String> {
    use std::os::unix::process::CommandExt;
    let exe = crate::util::process::exe().ok_or("cannot find the explorer binary")?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&paths.log)
        .map_err(|e| format!("could not open {}: {e}", paths.log.display()))?;
    let (cols, rows) = terminal_size();
    let mut command = std::process::Command::new(exe);
    command
        .args(
            crate::session_daemon::DaemonArgs {
                root: root.to_owned(),
                cols,
                rows,
                build_id: crate::session_daemon::build_id(),
                forwarded: forwarded.to_vec(),
            }
            .to_args(),
        )
        // Not the launching shell's directory: a deleted worktree must be removable.
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log);
    // Detached before exec: a session leader cannot call `setsid`, and a Ctrl-C before the
    // daemon starts must not reach it.
    // SAFETY: `setsid` is a plain syscall, the only thing the child runs before exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start the session: {e}"))?;
    let deadline = std::time::Instant::now() + START_TIMEOUT;
    loop {
        if let Ok(stream) = std::os::unix::net::UnixStream::connect(&paths.socket) {
            return Ok(stream);
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(startup_failure(status, &paths.log));
        }
        if std::time::Instant::now() > deadline {
            return Err("the session did not start in time".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The daemon's stderr is its log, and the app's error is there: a daemon that dies
/// before accepting a connection has no other way to tell the client why.
fn startup_failure(status: std::process::ExitStatus, log: &std::path::Path) -> String {
    let headline = format!("the session exited at startup ({status})");
    let content = std::fs::read(log)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let lines: Vec<&str> = content
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return headline;
    }
    let tail = &lines[lines.len().saturating_sub(10)..];
    format!(
        "{headline}:\n{}\n(full log: {})",
        tail.join("\n"),
        log.display()
    )
}

/// The caller holds the session lock.
fn connect_or_start(
    paths: &crate::session_daemon::Paths,
    root: &camino::Utf8Path,
    forwarded: &[std::ffi::OsString],
) -> Result<(std::os::unix::net::UnixStream, bool), String> {
    match std::os::unix::net::UnixStream::connect(&paths.socket) {
        Ok(stream) => Ok((stream, false)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            // Refused: the process that made the socket is gone, and its pid with it.
            let _ = std::fs::remove_file(&paths.socket);
            let _ = std::fs::remove_file(&paths.pid);
            Ok((start_daemon(paths, root, forwarded)?, true))
        }
        Err(error) => Err(format!("could not reach the session: {error}")),
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Outcome {
    Detached(crate::session_daemon::protocol::DetachReason),
    Exited {
        code: i32,
        tail: Vec<u8>,
    },
    /// SIGTERM or SIGHUP, as the signal number.
    Signalled(i32),
    Lost,
    /// A switch that reached neither the new session nor the one it left.
    Failed(String),
}

/// Where the keyboard goes: the session being relayed, none between two sessions.
type Writer = std::sync::Arc<parking_lot::Mutex<Option<std::os::unix::net::UnixStream>>>;

struct Signals {
    terminate: tokio::signal::unix::Signal,
    hangup: tokio::signal::unix::Signal,
}

fn send(writer: &Writer, frame: &crate::session_daemon::protocol::ToDaemon) -> bool {
    match writer.lock().as_mut() {
        Some(stream) => frame.write(stream).is_ok(),
        None => true,
    }
}

/// `size` is the one the daemon was given in the `Hello`, so a resize after it is not missed.
fn relay(
    stream: std::os::unix::net::UnixStream,
    size: (u16, u16),
    root: &camino::Utf8Path,
    terminal: &mut Terminal,
    writer: &Writer,
    signals: &std::sync::Arc<tokio::sync::Mutex<Signals>>,
) -> std::io::Result<Outcome> {
    use crate::session_daemon::protocol::{ToClient, ToDaemon};
    *writer.lock() = Some(stream.try_clone()?);
    struct Release<'a>(&'a Writer);
    impl Drop for Release<'_> {
        fn drop(&mut self) {
            *self.0.lock() = None;
        }
    }
    let _release = Release(writer);

    let resizes = std::sync::Arc::clone(writer);
    let mut winch = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::window_change())?;
    let resizer = tokio::runtime::Handle::current().spawn(async move {
        let mut last = size;
        // One check before the first signal: the terminal may have changed since the `Hello`.
        loop {
            let now = terminal_size();
            if now != last {
                last = now;
                let frame = ToDaemon::Resize {
                    cols: now.0,
                    rows: now.1,
                };
                if !send(&resizes, &frame) {
                    break;
                }
            }
            if winch.recv().await.is_none() {
                break;
            }
        }
    });
    let _stop = AbortOnDrop(resizer);

    // Leaving through the read loop is what ends the relay.
    let signalled = std::sync::Arc::new(parking_lot::Mutex::new(None));
    let interrupted = std::sync::Arc::clone(&signalled);
    let closer = stream.try_clone()?;
    let signals = std::sync::Arc::clone(signals);
    let watcher = tokio::runtime::Handle::current().spawn(async move {
        let mut guard = signals.lock().await;
        let Signals { terminate, hangup } = &mut *guard;
        let signal = tokio::select! {
            _ = terminate.recv() => libc::SIGTERM,
            _ = hangup.recv() => libc::SIGHUP,
        };
        *interrupted.lock() = Some(signal);
        let _ = closer.shutdown(std::net::Shutdown::Both);
    });
    let _stop_watcher = AbortOnDrop(watcher);

    let mut stream = stream;
    loop {
        match ToClient::read(&mut stream) {
            Ok(ToClient::Output(bytes)) => write_stdout(&bytes),
            Ok(ToClient::Detached(reason)) => {
                return Ok(Outcome::Detached(reason));
            }
            Ok(ToClient::Exited { code, tail }) => {
                return Ok(Outcome::Exited { code, tail });
            }
            Ok(ToClient::Loading) => {
                terminal.leave();
                write_stdout(format!("explorer: loading the environment of {root}\r\n").as_bytes());
            }
            Ok(ToClient::Loaded) => terminal.resume(),
            Ok(ToClient::Welcome | ToClient::Refused { .. }) => {}
            Err(_) => {
                return Ok(match *signalled.lock() {
                    Some(signal) => Outcome::Signalled(signal),
                    None => Outcome::Lost,
                });
            }
        }
    }
}

fn session_pid(paths: &crate::session_daemon::Paths) -> Option<u32> {
    // Zero and a pid past `pid_t` would reach a process group through `kill`, not the app.
    std::fs::read_to_string(&paths.pid)
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|pid| *pid > 0 && *pid <= i32::MAX as u32)
}

/// The pid file is only trusted while the socket answers: a daemon that died leaves it behind.
pub(crate) fn end_running(paths: &crate::session_daemon::Paths) -> Result<(), String> {
    let answers = || std::os::unix::net::UnixStream::connect(&paths.socket).is_ok();
    if !answers() {
        return Ok(());
    }
    // The socket answers before the app's pid is written: at the daemon's start, and between
    // a restart's or a failed source's exit and the next app's spawn.
    let deadline = std::time::Instant::now() + PID_TIMEOUT;
    let pid = loop {
        if let Some(pid) = session_pid(paths) {
            break pid;
        }
        if !answers() {
            return Ok(());
        }
        if std::time::Instant::now() > deadline {
            return Err("could not find the running session's pid to end it".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    // Gone before the signal, so a daemon still loading the environment reads the source's
    // exit as an end it was asked for rather than a failure to start the app without it.
    let _ = std::fs::remove_file(&paths.pid);
    let ended = end_session(pid, &paths.socket);
    // A session still running after the failed end keeps its pid: attaches and the next
    // `--replace` read it from here.
    if ended.is_err() && paths.socket.exists() {
        let _ = std::fs::write(&paths.pid, pid.to_string());
    }
    ended
}

fn end_session(pid: u32, socket: &std::path::Path) -> Result<(), String> {
    // SAFETY: plain syscall; the pid is the app the daemon reported.
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } != 0 {
        let error = std::io::Error::last_os_error();
        // Already gone: its socket is going, which the wait below sees.
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(format!("could not end the session (pid {pid}): {error}"));
        }
    }
    let deadline = std::time::Instant::now() + REPLACE_TIMEOUT;
    while socket.exists() {
        if std::time::Instant::now() > deadline {
            return Err(format!("the session (pid {pid}) did not end in time"));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}

struct Attached {
    stream: std::os::unix::net::UnixStream,
    size: (u16, u16),
    /// This launch started the session, so its arguments are the ones the app runs with.
    started: bool,
}

fn handshake(
    paths: &crate::session_daemon::Paths,
    root: &camino::Utf8Path,
    forwarded: &[std::ffi::OsString],
    replace: bool,
) -> Result<Attached, String> {
    use crate::session_daemon::protocol::{Refusal, ToClient, ToDaemon};
    // Two launches at once would both see no session and both start one. Held until the
    // session is attached, a replace and its restart included.
    let _lock = Lock::take(&paths.lock).map_err(|e| format!("could not lock the session: {e}"))?;
    if replace {
        end_running(paths)?;
    }
    let mut retried = false;
    loop {
        let (mut stream, started) = connect_or_start(paths, root, forwarded)?;
        let (cols, rows) = terminal_size();
        ToDaemon::Hello {
            cols,
            rows,
            build_id: crate::session_daemon::build_id(),
        }
        .write(&mut stream)
        .map_err(|e| e.to_string())?;
        // A daemon of another build either cannot read this `Hello` or answers in a frame this
        // one cannot read; one that closes without answering is treated the same way.
        let reply = ToClient::read(&mut stream).map_err(|_| {
            let owner = session_pid(paths).map_or_else(String::new, |pid| format!(" (pid {pid})"));
            format!(
                "a session from an incompatible build is running{owner}; \
                 use --no-session or --replace"
            )
        })?;
        match reply {
            ToClient::Welcome => {
                return Ok(Attached {
                    stream,
                    size: (cols, rows),
                    started,
                });
            }
            // Its socket is already gone, so the retry starts a new session.
            ToClient::Refused {
                reason: Refusal::Ending,
                ..
            } if !retried => retried = true,
            ToClient::Refused { message, .. } => return Err(message),
            _ => return Err("unexpected reply from the session".into()),
        }
    }
}

/// An unreadable record counts as different: better a notice too many than a silent mismatch.
fn session_has_args(
    paths: &crate::session_daemon::Paths,
    forwarded: &[std::ffi::OsString],
) -> bool {
    std::fs::read(&paths.args)
        .is_ok_and(|recorded| recorded == crate::session_daemon::encode_args(forwarded))
}

/// Relays sessions until one ends the way a launch ends: a switch moves to the next root
/// without leaving the terminal, and falls back to the one it left when that cannot be reached.
fn relay_sessions(
    first: Attached,
    paths: &crate::session_daemon::Paths,
    root: &camino::Utf8Path,
    failures: &mut Vec<String>,
) -> std::io::Result<(Outcome, bool)> {
    use crate::session_daemon::protocol::{DetachReason, ToDaemon};
    // Before the terminal goes raw: a signal in between must not take the default action.
    let signals = std::sync::Arc::new(tokio::sync::Mutex::new(Signals {
        terminate: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?,
        hangup: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?,
    }));
    let mut terminal = Terminal::enter()?;
    let writer: Writer = std::sync::Arc::new(parking_lot::Mutex::new(None));
    // One reader for every session: a second one would swallow keys meant for the next.
    let input = std::sync::Arc::clone(&writer);
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buffer = [0u8; 4096];
        let mut stdin = std::io::stdin();
        while let Ok(n) = stdin.read(&mut buffer) {
            if n == 0 {
                break;
            }
            send(&input, &ToDaemon::Input(buffer[..n].to_vec()));
        }
    });

    let mut current = (first, paths.clone(), root.to_owned());
    let mut switched = false;
    loop {
        let (attached, current_paths, current_root) = current;
        let outcome = relay(
            attached.stream,
            attached.size,
            &current_root,
            &mut terminal,
            &writer,
            &signals,
        )?;
        let Outcome::Detached(DetachReason::Switch(target)) = outcome else {
            return Ok((outcome, switched));
        };
        switched = true;
        let reached = crate::session_daemon::paths(&target)
            .and_then(|target_paths| {
                handshake(&target_paths, &target, &[], false)
                    .map(|attached| (attached, target_paths, target.clone()))
            })
            .or_else(|to_target| {
                handshake(&current_paths, &current_root, &[], false)
                    .map(|attached| {
                        failures.push(switch_failure(&target, &to_target));
                        write_stdout(b"\x07");
                        (attached, current_paths.clone(), current_root.clone())
                    })
                    .map_err(|back| {
                        format!("{to_target}; returning to {current_root} failed too: {back}")
                    })
            });
        match reached {
            Ok(next) => current = next,
            Err(message) => return Ok((Outcome::Failed(message), switched)),
        }
    }
}

fn switch_failure(target: &camino::Utf8Path, error: &str) -> String {
    format!("could not switch to {target}: {error}")
}

pub(crate) fn attach(
    root: &camino::Utf8Path,
    forwarded: &[std::ffi::OsString],
    replace: bool,
) -> Option<i32> {
    if !is_terminal() {
        return None;
    }
    let paths = match crate::session_daemon::paths(root) {
        Ok(paths) => paths,
        Err(message) => {
            eprintln!("{message}");
            return Some(1);
        }
    };
    let first = match handshake(&paths, root, forwarded, replace) {
        Ok(attached) => attached,
        Err(message) => {
            eprintln!("{message}");
            return Some(1);
        }
    };
    use crate::session_daemon::protocol::DetachReason;
    let started = first.started;
    let mut ended = false;
    let mut failures = Vec::new();
    let relayed = relay_sessions(first, &paths, root, &mut failures);
    for failure in &failures {
        eprintln!("{failure}");
    }
    let (outcome, switched) = match relayed {
        Ok(relayed) => relayed,
        Err(error) => {
            eprintln!("could not set up the terminal: {error}");
            return Some(1);
        }
    };
    let code = match outcome {
        Outcome::Exited { code, tail } => {
            ended = true;
            if !tail.is_empty() {
                use std::io::Write;
                let _ = std::io::stderr().write_all(&tail);
            }
            code
        }
        Outcome::Detached(DetachReason::Taken) => {
            eprintln!("detached: another Explorer took this session");
            0
        }
        // `relay_sessions` consumes every switch, so `Switch` is never seen here.
        Outcome::Detached(DetachReason::Voluntary | DetachReason::Switch(_)) => {
            eprintln!("detached");
            0
        }
        Outcome::Signalled(signal) => 128 + signal,
        Outcome::Lost => {
            eprintln!("lost the connection to the session; run explorer to attach again");
            1
        }
        Outcome::Failed(message) => {
            eprintln!("{message}");
            1
        }
    };
    if !switched
        && !started
        && !ended
        && !forwarded.is_empty()
        && !session_has_args(&paths, forwarded)
    {
        eprintln!("running session kept its arguments; use --replace to restart it with yours");
    }
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_daemon::protocol::{Refusal, ToClient, ToDaemon};

    #[test]
    fn startup_failure_shows_the_end_of_the_daemon_log() {
        use std::os::unix::process::ExitStatusExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("s.log");
        let status = std::process::ExitStatus::from_raw(1 << 8);

        assert_eq!(
            startup_failure(status, &log),
            "the session exited at startup (exit status: 1)"
        );
        std::fs::write(&log, "\n  \r\n").unwrap();
        assert_eq!(
            startup_failure(status, &log),
            "the session exited at startup (exit status: 1)"
        );
        std::fs::write(&log, b"bad \xff byte\n").unwrap();
        assert_eq!(
            startup_failure(status, &log),
            format!(
                "the session exited at startup (exit status: 1):\nbad \u{fffd} byte\n(full log: {})",
                log.display()
            )
        );

        let content: String = (1..=12).map(|n| format!("line {n}\r\n\n")).collect();
        std::fs::write(&log, content).unwrap();
        let expected_tail: Vec<String> = (3..=12).map(|n| format!("line {n}")).collect();
        assert_eq!(
            startup_failure(status, &log),
            format!(
                "the session exited at startup (exit status: 1):\n{}\n(full log: {})",
                expected_tail.join("\n"),
                log.display()
            )
        );
    }

    fn paths_in(dir: &std::path::Path) -> crate::session_daemon::Paths {
        crate::session_daemon::Paths {
            socket: dir.join("s.sock"),
            pid: dir.join("s.pid"),
            args: dir.join("s.args"),
            build: dir.join("s.build"),
            lock: dir.join("s.lock"),
            log: dir.join("s.log"),
        }
    }

    fn fake_session(
        socket: &std::path::Path,
        replies: Vec<ToClient>,
    ) -> std::thread::JoinHandle<()> {
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                assert!(matches!(
                    ToDaemon::read(&mut stream).unwrap(),
                    ToDaemon::Hello { .. }
                ));
                reply.write(&mut stream).unwrap();
            }
        })
    }

    #[test]
    fn a_failed_switch_names_its_target_and_cause() {
        assert_eq!(
            switch_failure(camino::Utf8Path::new("/work/b"), "no socket"),
            "could not switch to /work/b: no socket"
        );
    }

    #[test]
    fn a_session_that_is_ending_is_retried_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        let ending = || ToClient::Refused {
            reason: Refusal::Ending,
            message: "the session is ending".into(),
        };
        let root = camino::Utf8Path::new("/");

        let session = fake_session(&paths.socket, vec![ending(), ToClient::Welcome]);
        let attached = handshake(&paths, root, &[], false).unwrap();
        assert!(!attached.started);
        session.join().unwrap();
        std::fs::remove_file(&paths.socket).unwrap();

        let session = fake_session(&paths.socket, vec![ending(), ending()]);
        let error = handshake(&paths, root, &[], false).err().unwrap();
        assert_eq!(error, "the session is ending");
        session.join().unwrap();
    }

    #[test]
    fn a_reply_this_build_cannot_read_names_the_session_to_end() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        let root = camino::Utf8Path::new("/");
        let listener = std::os::unix::net::UnixListener::bind(&paths.socket).unwrap();
        let session = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                ToDaemon::read(&mut stream).unwrap();
                stream.write_all(&[99, 0, 0, 0, 0]).unwrap();
            }
        });

        let error = handshake(&paths, root, &[], false).err().unwrap();
        assert_eq!(
            error,
            "a session from an incompatible build is running; use --no-session or --replace"
        );
        std::fs::write(&paths.pid, "4242\n").unwrap();
        let error = handshake(&paths, root, &[], false).err().unwrap();
        assert!(error.contains("running (pid 4242);"), "{error}");
        session.join().unwrap();
    }

    #[test]
    fn the_args_notice_compares_with_the_recorded_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        let theme: Vec<std::ffi::OsString> = vec!["--theme".into(), "dark".into()];
        assert!(!session_has_args(&paths, &theme));
        std::fs::write(&paths.args, crate::session_daemon::encode_args(&theme)).unwrap();
        assert!(session_has_args(&paths, &theme));
        assert!(!session_has_args(
            &paths,
            &["--theme".into(), "light".into()]
        ));
    }

    #[test]
    fn replace_ends_the_running_session_by_its_pid_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        end_running(&paths).unwrap();

        let config = crate::session_daemon::daemon::Config {
            socket: paths.socket.clone(),
            pid_file: paths.pid.clone(),
            args_file: paths.args.clone(),
            build_file: paths.build.clone(),
            args: Vec::new(),
            command: vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()],
            cwd: std::env::temp_dir(),
            cols: 80,
            rows: 24,
            build_id: "other".into(),
            environment: None,
            loading_delay: crate::session_daemon::daemon::LOADING_DELAY,
        };
        let session = std::thread::spawn(move || crate::session_daemon::daemon::serve(config));
        // The file exists before its pid is written into it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while session_pid(&paths).is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "the session wrote no pid"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        end_running(&paths).unwrap();
        session.join().unwrap();
        assert!(!paths.socket.exists());
        assert!(!paths.pid.exists());
    }

    #[test]
    fn replace_waits_for_a_pid_file_written_after_the_socket() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        let listener = std::os::unix::net::UnixListener::bind(&paths.socket).unwrap();
        let mut app = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let (pid_file, socket, pid) = (paths.pid.clone(), paths.socket.clone(), app.id());
        let session = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            std::fs::write(&pid_file, pid.to_string()).unwrap();
            app.wait().unwrap();
            drop(listener);
            std::fs::remove_file(&socket).unwrap();
        });
        end_running(&paths).unwrap();
        session.join().unwrap();
        assert!(!paths.pid.exists());
    }
}
