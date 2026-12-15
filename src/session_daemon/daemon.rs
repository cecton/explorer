//! The background process that owns the pty Explorer runs on and hands its bytes to the
//! attached client, if any.

/// How long a write to a client, or the wait for its `Hello`, may block: a frozen terminal
/// must not keep another one from taking the session.
const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

const DRAIN_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

const TAIL_CAPACITY: usize = 8 * 1024;

pub(crate) struct Config {
    pub(crate) socket: std::path::PathBuf,
    pub(crate) pid_file: std::path::PathBuf,
    pub(crate) args_file: std::path::PathBuf,
    pub(crate) build_file: std::path::PathBuf,
    pub(crate) args: Vec<u8>,
    pub(crate) command: Vec<std::ffi::OsString>,
    pub(crate) cwd: std::path::PathBuf,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) build_id: String,
}

enum Piece {
    Bytes(Vec<u8>),
    Detach,
    Switch(camino::Utf8PathBuf),
}

/// The longest command body held back: a prefix with no end within it is plain output.
const MAX_COMMAND: usize = 8 * 1024;

/// Cuts the app's commands (see [`COMMAND_PREFIX`]) out of its output. A read may end inside
/// one, so the end of a chunk that could still become a command waits for the next chunk.
#[derive(Default)]
struct CommandScanner {
    held: Vec<u8>,
}

impl CommandScanner {
    fn feed(&mut self, chunk: &[u8]) -> Vec<Piece> {
        use crate::session_daemon::{COMMAND_END, COMMAND_PREFIX};
        let mut data = std::mem::take(&mut self.held);
        data.extend_from_slice(chunk);
        let mut pieces = Vec::new();
        let mut start = 0;
        while let Some(at) = data[start..]
            .windows(COMMAND_PREFIX.len())
            .position(|window| window == COMMAND_PREFIX)
        {
            let at = start + at;
            let body_start = at + COMMAND_PREFIX.len();
            let end = data[body_start..]
                .iter()
                .take(MAX_COMMAND + 1)
                .position(|byte| *byte == COMMAND_END);
            let flush = |pieces: &mut Vec<Piece>, to: usize| {
                if to > start {
                    pieces.push(Piece::Bytes(data[start..to].to_vec()));
                }
            };
            match end {
                Some(end) => {
                    let body = &data[body_start..body_start + end];
                    let piece = if body == b"detach" {
                        Some(Piece::Detach)
                    } else {
                        crate::session_daemon::parse_switch(body).map(Piece::Switch)
                    };
                    let after = body_start + end + 1;
                    match piece {
                        Some(piece) => {
                            flush(&mut pieces, at);
                            pieces.push(piece);
                        }
                        // Not ours: the terminal gets it as it was.
                        None => flush(&mut pieces, after),
                    }
                    start = after;
                }
                None if data.len() - body_start <= MAX_COMMAND => {
                    flush(&mut pieces, at);
                    self.held = data[at..].to_vec();
                    return pieces;
                }
                _ => {
                    flush(&mut pieces, body_start);
                    start = body_start;
                }
            }
        }
        let rest = &data[start..];
        let keep = (1..COMMAND_PREFIX.len().min(rest.len() + 1))
            .rev()
            .find(|&n| rest.ends_with(&COMMAND_PREFIX[..n]))
            .unwrap_or(0);
        if rest.len() > keep {
            pieces.push(Piece::Bytes(rest[..rest.len() - keep].to_vec()));
        }
        self.held = rest[rest.len() - keep..].to_vec();
        pieces
    }

    fn finish(&mut self) -> Vec<Piece> {
        let held = std::mem::take(&mut self.held);
        if held.is_empty() {
            Vec::new()
        } else {
            vec![Piece::Bytes(held)]
        }
    }
}

struct Attached {
    id: u64,
    stream: std::os::unix::net::UnixStream,
}

/// Shut down as well, so the client learns of it instead of waiting on a silent socket.
fn evict(mut old: Attached, reason: crate::session_daemon::protocol::DetachReason) {
    use crate::session_daemon::protocol::ToClient;
    let _ = ToClient::Detached(reason).write(&mut old.stream);
    let _ = old.stream.shutdown(std::net::Shutdown::Both);
}

struct Shared {
    client: parking_lot::Mutex<Option<Attached>>,
    master: parking_lot::Mutex<Box<dyn portable_pty::MasterPty + Send>>,
    input: parking_lot::Mutex<Box<dyn std::io::Write + Send>>,
    pid: Option<u32>,
    /// The end of what the app printed, for the client to show when the app fails.
    tail: parking_lot::Mutex<Vec<u8>>,
    /// Set right after the socket is removed: an attach that gets past the socket is refused,
    /// and its client retries into a new session.
    exited: std::sync::atomic::AtomicBool,
    next_id: std::sync::atomic::AtomicU64,
}

impl Shared {
    fn send(&self, frame: &crate::session_daemon::protocol::ToClient) {
        let mut client = self.client.lock();
        let Some(attached) = client.as_mut() else {
            return;
        };
        if frame.write(&mut attached.stream).is_err() {
            // Shut down as a steal does, so the client learns of it instead of waiting on a
            // socket nobody writes to.
            let _ = attached.stream.shutdown(std::net::Shutdown::Both);
            *client = None;
        }
    }

    fn detach(&self, reason: crate::session_daemon::protocol::DetachReason) {
        if let Some(old) = self.client.lock().take() {
            evict(old, reason);
        }
    }

    fn remember(&self, bytes: &[u8]) {
        let mut tail = self.tail.lock();
        tail.extend_from_slice(bytes);
        if tail.len() > TAIL_CAPACITY {
            let excess = tail.len() - TAIL_CAPACITY;
            tail.drain(..excess);
        }
    }

    fn is_current(&self, id: u64) -> bool {
        self.client.lock().as_ref().is_some_and(|c| c.id == id)
    }

    /// Checked and applied under the client lock, so a client that was just replaced cannot
    /// apply its size after the new one's.
    fn resize_for(&self, id: u64, cols: u16, rows: u16) {
        let client = self.client.lock();
        if client.as_ref().is_some_and(|c| c.id == id) {
            self.resize(cols, rows);
            self.winch();
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        let _ = self.master.lock().resize(portable_pty::PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// The kernel signals the inner process only when the size changed, and a client that
    /// attaches with the same size still needs the full repaint a resize makes.
    fn winch(&self) {
        // Once the app is reaped its pid may belong to another process.
        if self.exited.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Some(pid) = self.pid {
            // SAFETY: plain syscall; a pid that is gone is ignored by the kernel.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGWINCH);
            }
        }
    }
}

/// The pid file goes first: once the socket is gone a new session may write its own.
fn remove_files(config: &Config) {
    remove_session_files(
        &config.pid_file,
        &config.args_file,
        &config.build_file,
        &config.socket,
    );
}

fn remove_session_files(
    pid_file: &std::path::Path,
    args_file: &std::path::Path,
    build_file: &std::path::Path,
    socket: &std::path::Path,
) {
    let _ = std::fs::remove_file(pid_file);
    let _ = std::fs::remove_file(args_file);
    let _ = std::fs::remove_file(build_file);
    let _ = std::fs::remove_file(socket);
}

pub(crate) fn serve(config: Config) -> i32 {
    use crate::session_daemon::protocol::{DetachReason, ToClient};
    use std::os::unix::fs::PermissionsExt;
    let listener = match std::os::unix::net::UnixListener::bind(&config.socket) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("could not open {}: {error}", config.socket.display());
            return 1;
        }
    };
    let _ = std::fs::set_permissions(&config.socket, std::fs::Permissions::from_mode(0o600));
    // Before any client can be welcomed, so the one that reads it never finds it missing.
    let _ = std::fs::write(&config.args_file, &config.args);
    let _ = std::fs::write(&config.build_file, &config.build_id);

    let remove_socket = || remove_files(&config);
    let pair = match portable_pty::native_pty_system().openpty(portable_pty::PtySize {
        rows: config.rows,
        cols: config.cols,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("could not open a pty: {error}");
            remove_socket();
            return 1;
        }
    };
    let Some((program, args)) = config.command.split_first() else {
        remove_socket();
        return 1;
    };
    let mut command = portable_pty::CommandBuilder::new(program);
    command.args(args);
    command.cwd(&config.cwd);
    // The daemon inherits it from the client, which is what keeps nested instances
    // standalone; stated here so the app never depends on how it was started.
    command.env(crate::cli::NESTED_VAR, "1");
    if std::env::var_os("TERM").is_none() {
        command.env("TERM", "xterm-256color");
    }
    let mut child = match pair.slave.spawn_command(command) {
        Ok(child) => child,
        Err(error) => {
            eprintln!("could not start {}: {error}", program.to_string_lossy());
            remove_socket();
            return 1;
        }
    };
    if let Some(pid) = child.process_id() {
        let _ = std::fs::write(&config.pid_file, pid.to_string());
    }
    // Held open, the slave end would keep the master from ever reading end of file.
    drop(pair.slave);
    let (Ok(mut reader), Ok(writer)) = (pair.master.try_clone_reader(), pair.master.take_writer())
    else {
        let _ = child.kill();
        remove_socket();
        return 1;
    };
    let shared = std::sync::Arc::new(Shared {
        client: parking_lot::Mutex::new(None),
        master: parking_lot::Mutex::new(pair.master),
        input: parking_lot::Mutex::new(writer),
        pid: child.process_id(),
        tail: parking_lot::Mutex::new(Vec::new()),
        exited: std::sync::atomic::AtomicBool::new(false),
        next_id: std::sync::atomic::AtomicU64::new(1),
    });

    // Read while nobody is attached too: a full pty buffer would block the inner process
    // in the middle of a render.
    let (drained_tx, drained_rx) = std::sync::mpsc::channel::<()>();
    let pump = std::sync::Arc::clone(&shared);
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buffer = vec![0u8; 16 * 1024];
        let mut scanner = CommandScanner::default();
        let emit = |pieces: Vec<Piece>| {
            for piece in pieces {
                match piece {
                    Piece::Bytes(bytes) => {
                        pump.remember(&bytes);
                        pump.send(&ToClient::Output(bytes));
                    }
                    Piece::Detach => pump.detach(DetachReason::Voluntary),
                    Piece::Switch(root) => pump.detach(DetachReason::Switch(root)),
                }
            }
        };
        while let Ok(n) = reader.read(&mut buffer) {
            if n == 0 {
                break;
            }
            emit(scanner.feed(&buffer[..n]));
        }
        emit(scanner.finish());
        let _ = drained_tx.send(());
    });

    let (exit_tx, exit_rx) = std::sync::mpsc::channel::<i32>();
    let waiter = std::sync::Arc::clone(&shared);
    let (socket, pid_file, args_file, build_file) = (
        config.socket.clone(),
        config.pid_file.clone(),
        config.args_file.clone(),
        config.build_file.clone(),
    );
    std::thread::spawn(move || {
        let code = child
            .wait()
            .map(|status| status.exit_code() as i32)
            .unwrap_or(1);
        // Removed now rather than when this process ends: a launch right after the quit must
        // start a new session, and the one that ends here must not remove its socket later.
        remove_session_files(&pid_file, &args_file, &build_file, &socket);
        waiter
            .exited
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = drained_rx.recv_timeout(DRAIN_GRACE);
        let tail = match code {
            0 => Vec::new(),
            _ => waiter.tail.lock().clone(),
        };
        if code != 0 {
            // A crash while nobody is attached would leave no trace otherwise.
            use std::io::Write;
            let _ = std::io::stderr().write_all(&tail);
        }
        waiter.send(&ToClient::Exited { code, tail });
        let _ = exit_tx.send(code);
    });

    let build_id = config.build_id.clone();
    let acceptor = std::sync::Arc::clone(&shared);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let shared = std::sync::Arc::clone(&acceptor);
            let build_id = build_id.clone();
            std::thread::spawn(move || attach(stream, &shared, &build_id));
        }
    });

    exit_rx.recv().unwrap_or(1)
}

fn attach(mut stream: std::os::unix::net::UnixStream, shared: &Shared, build_id: &str) {
    use crate::session_daemon::protocol::{DetachReason, Refusal, ToClient, ToDaemon};
    let _ = stream.set_read_timeout(Some(WRITE_TIMEOUT));
    let (cols, rows, theirs) = match ToDaemon::read(&mut stream) {
        Ok(ToDaemon::Hello {
            cols,
            rows,
            build_id,
        }) => (cols, rows, build_id),
        _ => return,
    };
    if theirs != build_id {
        let pid = shared.pid;
        let owner = pid.map_or_else(String::new, |pid| format!(" (pid {pid})"));
        let _ = ToClient::Refused {
            reason: Refusal::OtherBuild { pid },
            message: format!(
                "a session from another build of Explorer is running here{owner}; \
                 use --no-session for a separate instance or --replace to end it"
            ),
        }
        .write(&mut stream);
        return;
    }
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let id = shared
        .next_id
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    {
        // Held across the `Welcome`, so no output reaches the client before it.
        let mut client = shared.client.lock();
        if shared.exited.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = ToClient::Refused {
                reason: Refusal::Ending,
                message: "the session is ending".into(),
            }
            .write(&mut writer);
            return;
        }
        if let Some(old) = client.take() {
            evict(old, DetachReason::Taken);
        }
        if ToClient::Welcome.write(&mut writer).is_err() {
            return;
        }
        *client = Some(Attached { id, stream: writer });
        // Under the lock too, so a client replaced in the meantime cannot apply its size last.
        shared.resize(cols, rows);
        shared.winch();
    }
    while let Ok(frame) = ToDaemon::read(&mut stream) {
        // A client that was replaced is shut down, but may still have a frame in flight.
        if !shared.is_current(id) {
            break;
        }
        match frame {
            ToDaemon::Input(bytes) => {
                use std::io::Write;
                // A write fails once the app has exited; its `Exited` must still reach this
                // client, so the connection stays up.
                let mut input = shared.input.lock();
                let _ = input.write_all(&bytes).and_then(|()| input.flush());
            }
            ToDaemon::Resize { cols, rows } => {
                shared.resize_for(id, cols, rows);
            }
            ToDaemon::Hello { .. } => {}
        }
    }
    let mut client = shared.client.lock();
    if client.as_ref().is_some_and(|c| c.id == id) {
        *client = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_daemon::protocol::{DetachReason, Refusal, ToClient, ToDaemon};

    fn start(script: &str, socket: &std::path::Path) -> std::thread::JoinHandle<i32> {
        let config = Config {
            socket: socket.to_path_buf(),
            pid_file: socket.with_extension("pid"),
            args_file: socket.with_extension("args"),
            build_file: socket.with_extension("build"),
            args: Vec::new(),
            command: vec!["/bin/sh".into(), "-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            cols: 100,
            rows: 30,
            build_id: "build-1".into(),
        };
        let handle = std::thread::spawn(move || serve(config));
        for _ in 0..200 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        handle
    }

    fn connect(
        socket: &std::path::Path,
        build_id: &str,
    ) -> (std::os::unix::net::UnixStream, ToClient) {
        let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        ToDaemon::Hello {
            cols: 100,
            rows: 30,
            build_id: build_id.into(),
        }
        .write(&mut stream)
        .unwrap();
        let first = ToClient::read(&mut stream).unwrap();
        (stream, first)
    }

    fn read_until(stream: &mut std::os::unix::net::UnixStream, needle: &str) -> ToClient {
        let mut seen = String::new();
        loop {
            match ToClient::read(stream)
                .unwrap_or_else(|e| panic!("{e}: seen {seen:?} wanted {needle:?}"))
            {
                ToClient::Output(bytes) => {
                    seen.push_str(&String::from_utf8_lossy(&bytes));
                    if seen.contains(needle) {
                        return ToClient::Output(seen.into_bytes());
                    }
                }
                other => panic!("expected {needle:?}, got {other:?} after {seen:?}"),
            }
        }
    }

    #[test]
    fn input_reaches_the_process_and_its_exit_ends_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let handle = start("read line; echo got:$line; exit 3", &socket);
        let (mut stream, first) = connect(&socket, "build-1");
        assert_eq!(first, ToClient::Welcome);
        ToDaemon::Input(b"hi\n".to_vec())
            .write(&mut stream)
            .unwrap();
        read_until(&mut stream, "got:hi");
        loop {
            match ToClient::read(&mut stream).unwrap() {
                ToClient::Exited { code, tail } => {
                    assert_eq!(code, 3);
                    assert!(String::from_utf8_lossy(&tail).contains("got:hi"));
                    break;
                }
                ToClient::Output(_) => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(handle.join().unwrap(), 3);
        assert!(!socket.exists());
    }

    #[test]
    fn another_build_is_refused_and_the_session_stays() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let handle = start("read line; exit 0", &socket);
        let (_, first) = connect(&socket, "build-2");
        assert!(matches!(
            first,
            ToClient::Refused {
                reason: Refusal::OtherBuild { pid: Some(_) },
                ..
            }
        ));
        let (mut stream, first) = connect(&socket, "build-1");
        assert_eq!(first, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn an_unknown_build_id_is_welcomed_only_for_the_same_value() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let config = Config {
            socket: socket.clone(),
            pid_file: socket.with_extension("pid"),
            args_file: socket.with_extension("args"),
            build_file: socket.with_extension("build"),
            args: Vec::new(),
            command: vec!["/bin/sh".into(), "-c".into(), "read line; exit 0".into()],
            cwd: std::env::temp_dir(),
            cols: 100,
            rows: 30,
            build_id: "unknown:1".into(),
        };
        let handle = std::thread::spawn(move || serve(config));
        for _ in 0..200 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (_, first) = connect(&socket, "unknown:2");
        assert!(matches!(
            first,
            ToClient::Refused {
                reason: Refusal::OtherBuild { .. },
                ..
            }
        ));
        let (mut stream, first) = connect(&socket, "unknown:1");
        assert_eq!(first, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn a_new_client_steals_the_session_and_forces_a_repaint() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        // The pty starts at 100x30, as both clients ask: only the explicit signal can
        // make the process report its size.
        let stop = dir.path().join("stop");
        let ready = dir.path().join("ready");
        let handle = start(
            &format!(
                "trap 'stty size' WINCH; : > '{}'; \
                 while :; do sleep 0.05; [ -e '{}' ] && exit 0; done",
                ready.display(),
                stop.display()
            ),
            &socket,
        );
        // A signal sent before the trap is set would end the shell.
        while !ready.exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (mut first, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        read_until(&mut first, "30 100");

        // A signal right behind the first one was lost by the shell in this test.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let (mut second, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        // The shell's line end after `stty size` may still be in flight.
        loop {
            match ToClient::read(&mut first).unwrap() {
                ToClient::Output(_) => {}
                other => {
                    assert_eq!(other, ToClient::Detached(DetachReason::Taken));
                    break;
                }
            }
        }
        read_until(&mut second, "30 100");

        // A signal right behind the previous one was lost by the shell in this test.
        std::thread::sleep(std::time::Duration::from_millis(300));
        ToDaemon::Resize { cols: 90, rows: 20 }
            .write(&mut second)
            .unwrap();
        read_until(&mut second, "20 90");
        std::fs::write(&stop, "").unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn the_scanner_cuts_the_sequence_wherever_a_read_splits_it() {
        let mut whole = b"ab".to_vec();
        whole.extend_from_slice(crate::session_daemon::DETACH_SEQUENCE);
        whole.extend_from_slice(b"cd\x1b[0m");
        for split in 0..=whole.len() {
            let mut scanner = CommandScanner::default();
            let mut bytes = Vec::new();
            let mut detaches = 0;
            for chunk in [&whole[..split], &whole[split..]] {
                for piece in scanner.feed(chunk) {
                    match piece {
                        Piece::Bytes(b) => bytes.extend(b),
                        Piece::Detach => detaches += 1,
                        Piece::Switch(_) => panic!("not a switch"),
                    }
                }
            }
            assert_eq!(detaches, 1, "split at {split}");
            assert_eq!(bytes, b"abcd\x1b[0m", "split at {split}");
        }
    }

    fn scan(chunks: &[&[u8]]) -> (Vec<u8>, Vec<String>) {
        let mut scanner = CommandScanner::default();
        let mut bytes = Vec::new();
        let mut commands = Vec::new();
        let mut pieces: Vec<Piece> = chunks.iter().flat_map(|c| scanner.feed(c)).collect();
        pieces.extend(scanner.finish());
        for piece in pieces {
            match piece {
                Piece::Bytes(b) => bytes.extend(b),
                Piece::Detach => commands.push("detach".to_owned()),
                Piece::Switch(root) => commands.push(format!("switch {root}")),
            }
        }
        (bytes, commands)
    }

    #[test]
    fn the_scanner_finds_a_switch_wherever_a_read_splits_it() {
        let mut whole = b"ab".to_vec();
        whole.extend_from_slice(&crate::session_daemon::switch_sequence("/repos/x".into()));
        whole.extend_from_slice(crate::session_daemon::DETACH_SEQUENCE);
        whole.extend_from_slice(b"cd");
        for split in 0..=whole.len() {
            let (bytes, commands) = scan(&[&whole[..split], &whole[split..]]);
            assert_eq!(bytes, b"abcd", "split at {split}");
            assert_eq!(commands, ["switch /repos/x", "detach"], "split at {split}");
        }
    }

    #[test]
    fn the_scanner_passes_an_unknown_or_endless_command_through() {
        let unknown = b"a\x1b]5379;other\x07b".to_vec();
        assert_eq!(scan(&[&unknown]), (unknown.clone(), Vec::new()));

        let mut endless = crate::session_daemon::COMMAND_PREFIX.to_vec();
        endless.extend(std::iter::repeat_n(b'x', MAX_COMMAND + 10));
        endless.extend_from_slice(b"\x07");
        let (bytes, commands) = scan(&[&endless[..100], &endless[100..]]);
        assert_eq!(bytes, endless);
        assert!(commands.is_empty());
    }

    #[test]
    fn the_scanner_releases_a_partial_sequence_when_the_output_ends() {
        let sequence = crate::session_daemon::DETACH_SEQUENCE;
        let mut scanner = CommandScanner::default();
        assert!(scanner.feed(&sequence[..3]).is_empty());
        let mut out = Vec::new();
        for piece in scanner.finish() {
            match piece {
                Piece::Bytes(b) => out.extend(b),
                Piece::Detach | Piece::Switch(_) => panic!("not a command"),
            }
        }
        assert_eq!(out, &sequence[..3]);
    }

    #[test]
    fn the_scanner_passes_other_escapes_through() {
        let mut scanner = CommandScanner::default();
        let mut out = Vec::new();
        for piece in scanner.feed(b"\x1b]52;c;aGk=\x07x") {
            match piece {
                Piece::Bytes(b) => out.extend(b),
                Piece::Detach | Piece::Switch(_) => panic!("not a command"),
            }
        }
        assert_eq!(out, b"\x1b]52;c;aGk=\x07x");
    }

    #[test]
    fn the_app_asking_to_detach_drops_the_client_and_the_session_survives() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let handle = start(
            "read line; printf 'before\\033]5379;detach\\007after'; read line; echo again; exit 0",
            &socket,
        );
        let (mut first, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut first).unwrap();
        loop {
            match ToClient::read(&mut first).unwrap() {
                ToClient::Output(bytes) => {
                    assert!(!String::from_utf8_lossy(&bytes).contains("5379"));
                }
                other => {
                    assert_eq!(other, ToClient::Detached(DetachReason::Voluntary));
                    break;
                }
            }
        }
        let (mut second, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut second).unwrap();
        read_until(&mut second, "again");
        handle.join().unwrap();
    }

    #[test]
    fn the_app_asking_to_switch_hands_the_client_the_root_and_the_session_survives() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let handle = start(
            "read line; printf 'before\\033]5379;switch;2f7265706f732f78\\007after'; read line; echo again; exit 0",
            &socket,
        );
        let (mut first, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut first).unwrap();
        loop {
            match ToClient::read(&mut first).unwrap() {
                ToClient::Output(bytes) => {
                    assert!(!String::from_utf8_lossy(&bytes).contains("5379"));
                }
                other => {
                    assert_eq!(
                        other,
                        ToClient::Detached(DetachReason::Switch("/repos/x".into()))
                    );
                    break;
                }
            }
        }
        let (mut second, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut second).unwrap();
        read_until(&mut second, "again");
        handle.join().unwrap();
    }

    #[test]
    fn the_app_sees_the_nesting_marker() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let handle = start("read line; echo nested:$EXPLORER_NESTED", &socket);
        let (mut stream, first) = connect(&socket, "build-1");
        assert_eq!(first, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        read_until(&mut stream, "nested:1");
        handle.join().unwrap();
    }

    #[test]
    fn the_refused_pid_is_the_app_and_ending_it_ends_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let handle = start("sleep 30", &socket);
        let (_, first) = connect(&socket, "build-2");
        let ToClient::Refused {
            reason: Refusal::OtherBuild { pid: Some(pid) },
            message,
        } = first
        else {
            panic!("expected a refusal, got {first:?}");
        };
        assert!(message.contains(&format!("pid {pid}")));
        // SAFETY: plain syscall on the process the daemon started.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        handle.join().unwrap();
        assert!(!socket.exists());
    }

    #[test]
    fn a_session_whose_app_exited_refuses_and_frees_its_socket() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        // The background process keeps the pty open, so the session drains for its whole
        // grace after the app has exited.
        let handle = start("sleep 2 & sleep 0.3; exit 0", &socket);
        let mut stream = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        while socket.exists() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        ToDaemon::Hello {
            cols: 100,
            rows: 30,
            build_id: "build-1".into(),
        }
        .write(&mut stream)
        .unwrap();
        assert!(matches!(
            ToClient::read(&mut stream).unwrap(),
            ToClient::Refused {
                reason: Refusal::Ending,
                ..
            }
        ));
        handle.join().unwrap();
    }
}
