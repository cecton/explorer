//! The background process that owns the pty Explorer runs on and hands its bytes to the
//! attached client, if any.

/// How long a write to a client, or the wait for its `Hello`, may block: a frozen terminal
/// must not keep another one from taking the session.
const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

const DRAIN_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

const TAIL_CAPACITY: usize = 8 * 1024;

/// How long a source's output stays hidden: a cached devshell loads within it, and its
/// warnings (a dirty git tree) would otherwise flash the shell's screen at every switch.
pub(crate) const LOADING_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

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
    /// What the app's environment is loaded from; `None` leaves it the daemon's.
    pub(crate) environment: Option<Environment>,
    /// [`LOADING_DELAY`], but for a test.
    pub(crate) loading_delay: std::time::Duration,
}

/// What the daemon reads the session file with: the app's layer owns that file, and a test
/// hands it one of its own.
pub(crate) type SessionReader = std::sync::Arc<
    dyn Fn(&camino::Utf8Path) -> Result<crate::environment::SessionEnvironment, String>
        + Send
        + Sync,
>;

pub(crate) struct Environment {
    pub(crate) root: camino::Utf8PathBuf,
    /// Where the daemon reads the session file, which the app's layer owns.
    pub(crate) session: SessionReader,
    /// `--env` on the launch that started the session: it wins over the session's own, which
    /// is how a broken command in the session file can be escaped without editing it.
    pub(crate) forced: Option<crate::environment::EnvironmentOverride>,
}

enum Piece {
    Bytes(Vec<u8>),
    Detach,
    Switch(camino::Utf8PathBuf),
    Ready(u32),
    Loaded,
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
                    } else if body == crate::session_daemon::LOADED_COMMAND {
                        Some(Piece::Loaded)
                    } else {
                        crate::session_daemon::parse_switch(body)
                            .map(Piece::Switch)
                            .or_else(|| crate::session_daemon::parse_ready(body).map(Piece::Ready))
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

/// The app on the pty. A restart replaces it whole: a new pty, and an environment loaded
/// again, so a `:trust` or an `:env` change applies without leaving the terminal.
struct Pane {
    master: Box<dyn portable_pty::MasterPty + Send>,
    input: Box<dyn std::io::Write + Send>,
    /// The spawned process until the app says `ready` with its own; none before the spawn and
    /// once it is reaped.
    pid: Option<u32>,
}

/// One app's start, shared by its pump and the thread that waits for it: whether its source
/// loaded, and whether it is gone, so a `ready` read after the exit writes no pid file for a
/// dead process.
#[derive(Default)]
struct Life {
    /// The source said it had loaded: an exit from then on is the app's own.
    loaded: bool,
    exited: bool,
    /// The pid file was gone when the app exited: `--replace` removes it before its signal.
    ended: bool,
}

/// What `start_app` hands back: the app's exit code, the end of its output, and its life.
struct Started {
    exits: std::sync::mpsc::Receiver<i32>,
    drained: std::sync::mpsc::Receiver<()>,
    life: std::sync::Arc<parking_lot::Mutex<Life>>,
    /// The app ran below a source: an exit before it said it loaded is that source failing.
    sourced: bool,
}

struct Loading {
    generation: u64,
    /// The client was sent `Loading`, and gets the source's output live until `Loaded`.
    shown: bool,
}

/// A client whose write fails is shut down as a steal does, so it learns of it instead of
/// waiting on a socket nobody writes to.
fn write_client(client: &mut Option<Attached>, frame: &crate::session_daemon::protocol::ToClient) {
    let Some(attached) = client.as_mut() else {
        return;
    };
    if frame.write(&mut attached.stream).is_err() {
        let _ = attached.stream.shutdown(std::net::Shutdown::Both);
        *client = None;
    }
}

struct Shared {
    client: parking_lot::Mutex<Option<Attached>>,
    /// `None` between a restart and the app it starts.
    pane: parking_lot::Mutex<Option<Pane>>,
    /// The client's size, kept across a restart, since a client that attaches while no app
    /// runs has nothing to resize yet.
    size: parking_lot::Mutex<(u16, u16)>,
    /// The end of what the app printed, for the client to show when the app fails.
    tail: parking_lot::Mutex<Vec<u8>>,
    /// Set right after the socket is removed: an attach that gets past the socket is refused,
    /// and its client retries into a new session.
    exited: std::sync::atomic::AtomicBool,
    next_id: std::sync::atomic::AtomicU64,
    /// Whether the session's temp directory is still the one an earlier daemon left: the first
    /// app start that renews it empties it, a restart keeps what the session put there.
    stale_tmp: std::sync::atomic::AtomicBool,
    /// Moves on at each restart: a pump still reading a pty that a surviving grandchild keeps
    /// open must not write into the next app's session.
    generation: std::sync::atomic::AtomicU64,
    /// A change that implies frames is made under the client lock, with them sent there too, so
    /// an attach can never miss a `Loading` nor get one twice. `start_app` sets it before the
    /// app's pump and timer exist, so no frame follows from it.
    loading: parking_lot::Mutex<Option<Loading>>,
}

impl Shared {
    fn send(&self, frame: &crate::session_daemon::protocol::ToClient) {
        write_client(&mut self.client.lock(), frame);
    }

    /// Kept and forwarded under the client lock: `show_loading` sends the tail, and a chunk
    /// must be either in it or forwarded after it, never both.
    fn output(&self, generation: u64, bytes: Vec<u8>) {
        use crate::session_daemon::protocol::ToClient;
        let mut client = self.client.lock();
        self.remember(&bytes);
        let hidden = self
            .loading
            .lock()
            .as_ref()
            .is_some_and(|loading| loading.generation == generation && !loading.shown);
        if !hidden {
            write_client(&mut client, &ToClient::Output(bytes));
        }
    }

    fn show_loading(&self, generation: u64) {
        use crate::session_daemon::protocol::ToClient;
        let mut client = self.client.lock();
        if self.generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
            return;
        }
        {
            let mut loading = self.loading.lock();
            let Some(loading) = loading
                .as_mut()
                .filter(|loading| loading.generation == generation && !loading.shown)
            else {
                return;
            };
            loading.shown = true;
        }
        write_client(&mut client, &ToClient::Loading);
        let tail = self.tail.lock().clone();
        if !tail.is_empty() {
            write_client(&mut client, &ToClient::Output(tail));
        }
    }

    /// A pump whose app was replaced in the meantime must not end the next app's loading.
    fn end_loading(&self, generation: u64) {
        use crate::session_daemon::protocol::ToClient;
        let mut client = self.client.lock();
        let shown = {
            let mut loading = self.loading.lock();
            if !loading
                .as_ref()
                .is_some_and(|loading| loading.generation == generation)
            {
                return;
            }
            loading.take().is_some_and(|loading| loading.shown)
        };
        if shown {
            write_client(&mut client, &ToClient::Loaded);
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
        if !client.as_ref().is_some_and(|c| c.id == id) {
            return;
        }
        *self.size.lock() = (cols, rows);
        let pane = self.pane.lock();
        let Some(pane) = pane.as_ref() else {
            return;
        };
        let _ = pane.master.resize(portable_pty::PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        // The kernel signals the inner process only when the size changed, and a client that
        // attaches with the same size still needs the full repaint a resize makes.
        self.winch(pane);
    }

    fn winch(&self, pane: &Pane) {
        // Once the app is reaped its pid may belong to another process.
        if self.exited.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Some(pid) = pane.pid {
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

/// What the app is started as.
#[derive(Default)]
struct AppCommand {
    argv: Vec<std::ffi::OsString>,
    notice: Option<String>,
    /// The app runs below a source: an exit before it said it loaded is that source failing.
    sourced: bool,
    /// Only for a source, which clears it again for the app: an app run as it is would keep it.
    tmp: Option<camino::Utf8PathBuf>,
    flake_inputs: Option<(camino::Utf8PathBuf, camino::Utf8PathBuf)>,
    flake_hash: Option<String>,
}

/// `failed` is the notice of a source that just failed: the app then runs with none, so the
/// session stays, in the right repository, with the error.
fn app_command(
    config: &Config,
    failed: Option<String>,
    stale_tmp: &std::sync::atomic::AtomicBool,
) -> AppCommand {
    let Some(environment) = &config.environment else {
        return AppCommand {
            argv: config.command.clone(),
            ..AppCommand::default()
        };
    };
    let dir = per_repository_dir(&environment.root, stale_tmp);
    if let Some(notice) = failed {
        return AppCommand {
            argv: config.command.clone(),
            notice: crate::environment::with_nix_shell_notice(
                Some(notice),
                crate::environment::launched_from_nix_shell(),
            ),
            ..AppCommand::default()
        };
    }
    // Read at every start: a restart, or a `--replace` with another `--env`, must see the
    // session file as it is now, trust included.
    let mut session = match (environment.session)(&environment.root) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("environment: {error}");
            Default::default()
        }
    };
    if let Some(forced) = &environment.forced {
        session.environment = forced.clone();
    }
    // A projects directory set to the home directory still classifies it as home, so the
    // configuration is not needed here.
    use crate::environment::EnvironmentOverride;
    use crate::util::path_style::PathStyle;
    if PathStyle::from_env(None).is_home(&environment.root) {
        // The launcher only shows the session picker: a devshell would only delay it.
        session.environment = EnvironmentOverride::None;
    }
    let resolved = crate::environment::resolve(
        &session,
        environment.root.join("flake.nix").is_file(),
        dir.as_deref(),
        config.command.clone(),
    );
    // `flake.nix` alone, before the source runs: what nix evaluates is what was on disk at
    // this point, while `flake.lock` is the app's to take once nix has written it.
    use crate::environment::Source;
    let flake_hash = (resolved.source == Some(Source::Flake))
        .then(|| crate::environment::flake_nix_hash(&environment.root))
        .flatten();
    let sourced = resolved.source.is_some();
    AppCommand {
        flake_hash,
        sourced,
        argv: resolved.command,
        notice: resolved.notice,
        tmp: dir
            .as_deref()
            .filter(|_| sourced)
            .map(crate::build_dir::tmp),
        flake_inputs: resolved
            .flake_inputs
            .map(|dir| (environment.root.clone(), dir)),
    }
}

/// Explorer's per-repository directory, with its temp directory made (emptied at the session's
/// first start, or at the next one while emptying it fails). Without one, or when its temp
/// directory cannot be made, the session keeps nothing there: a `TMPDIR` naming a missing
/// directory would fail every tool that reads it.
fn per_repository_dir(
    root: &camino::Utf8Path,
    stale_tmp: &std::sync::atomic::AtomicBool,
) -> Option<camino::Utf8PathBuf> {
    let dir = match crate::build_dir::for_root(root) {
        Ok(dir) => dir,
        Err(reason) => {
            eprintln!("environment: no per-repository directory, {reason}");
            return None;
        }
    };
    // Cleared only once renewed, so a failed rename is tried again at the next start.
    let made = if stale_tmp.load(std::sync::atomic::Ordering::SeqCst) {
        crate::build_dir::renew_tmp(&dir)
            .map(|_| stale_tmp.store(false, std::sync::atomic::Ordering::SeqCst))
    } else {
        std::fs::create_dir_all(crate::build_dir::tmp(&dir))
    };
    match made {
        Ok(()) => Some(dir),
        Err(error) => {
            eprintln!(
                "environment: cannot make {}: {error}",
                crate::build_dir::tmp(&dir)
            );
            None
        }
    }
}

/// The notice of a source that failed: the last lines it printed, which are nix's or the
/// command's own error, without the escapes and progress lines a terminal would have drawn.
fn failure_notice(code: i32, tail: &[u8]) -> String {
    const LINES: usize = 3;
    const MAX: usize = 400;
    let text = strip_escapes(&String::from_utf8_lossy(tail));
    let lines: Vec<&str> = text
        .split('\n')
        // What a carriage return overwrote never showed.
        .map(|line| {
            line.rsplit('\r')
                .find(|part| !part.trim().is_empty())
                .unwrap_or("")
        })
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let mut output = lines[lines.len().saturating_sub(LINES)..].join(" / ");
    if output.chars().count() > MAX {
        let skip = output.chars().count() - MAX;
        output = format!("...{}", output.chars().skip(skip).collect::<String>());
    }
    let detail = match output.as_str() {
        "" => String::new(),
        output => format!(": {output}"),
    };
    format!("the environment failed (exit {code}){detail}; running without it, :restart once fixed")
}

fn strip_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            // A charset designation (`ESC ( B`) carries one more byte.
            Some('(' | ')') => {
                chars.next();
            }
            _ => {}
        }
    }
    out
}

/// Opens a pty running the app at `size`, resized to the client's size if that changed before
/// the pane is stored, and starts relaying its output into `shared`.
fn start_app(
    config: &Config,
    size: (u16, u16),
    shared: &std::sync::Arc<Shared>,
    failed: Option<String>,
) -> Result<Started, String> {
    use crate::session_daemon::protocol::DetachReason;
    let pair = portable_pty::native_pty_system()
        .openpty(portable_pty::PtySize {
            rows: size.1,
            cols: size.0,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| format!("could not open a pty: {error}"))?;
    let app = app_command(config, failed, &shared.stale_tmp);
    let Some((program, args)) = app.argv.split_first() else {
        return Err("no command to run".to_string());
    };
    let mut command = portable_pty::CommandBuilder::new(program);
    command.args(args);
    command.cwd(&config.cwd);
    if let Some(notice) = &app.notice {
        // Through the environment rather than a file of its own: the app runs below the
        // source that loads its environment, and this is one thing every source passes
        // through.
        command.env(crate::environment::NOTICE_VAR, notice);
    }
    if let Some(hash) = &app.flake_hash {
        command.env(crate::environment::FLAKE_HASH_VAR, hash);
    }
    // The daemon inherits it from the client, which is what keeps nested instances
    // standalone; stated here so the app never depends on how it was started.
    command.env(crate::cli::NESTED_VAR, "1");
    // For the source alone: nix makes its own scratch directory under it, and leaves it behind
    // with `--command`. `environment::wrap` clears it again for the app.
    if let Some(tmp) = &app.tmp {
        command.env("TMPDIR", tmp);
    }
    if std::env::var_os("TERM").is_none() {
        command.env("TERM", "xterm-256color");
    }
    // In place before the spawn: what a client sends before the app reads it must wait in the
    // pty, not find no pane and be dropped.
    let reader = match (pair.master.try_clone_reader(), pair.master.take_writer()) {
        (Ok(reader), Ok(writer)) => {
            let mut pane = shared.pane.lock();
            // A client that attached or resized after `serve` read the size found no pane to
            // resize: its size is only in `shared.size`.
            let current = *shared.size.lock();
            if current != size {
                let _ = pair.master.resize(portable_pty::PtySize {
                    rows: current.1,
                    cols: current.0,
                    pixel_width: 0,
                    pixel_height: 0,
                });
            }
            *pane = Some(Pane {
                pid: None,
                master: pair.master,
                input: writer,
            });
            reader
        }
        (reader, writer) => {
            let error = reader.err().or(writer.err()).map(|error| error.to_string());
            return Err(format!(
                "could not use the pty: {}",
                error.unwrap_or_else(|| "its writer is gone".to_string())
            ));
        }
    };
    let generation = shared.generation.load(std::sync::atomic::Ordering::SeqCst);
    *shared.loading.lock() = app.sourced.then_some(Loading {
        generation,
        shown: false,
    });
    let mut child = match pair.slave.spawn_command(command) {
        Ok(child) => child,
        Err(error) => {
            *shared.pane.lock() = None;
            *shared.loading.lock() = None;
            return Err(format!(
                "could not start {}: {error}",
                program.to_string_lossy()
            ));
        }
    };
    if let Some(pid) = child.process_id() {
        if let Some(pane) = shared.pane.lock().as_mut() {
            pane.pid = Some(pid);
        }
        let _ = std::fs::write(&config.pid_file, pid.to_string());
    }
    // Held open, the slave end would keep the master from ever reading end of file.
    drop(pair.slave);
    if app.sourced {
        let timer = std::sync::Arc::clone(shared);
        let delay = config.loading_delay;
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            timer.show_loading(generation);
        });
    }

    let life = std::sync::Arc::new(parking_lot::Mutex::new(Life::default()));
    // Read while nobody is attached too: a full pty buffer would block the inner process
    // in the middle of a render.
    let (drained_tx, drained_rx) = std::sync::mpsc::channel::<()>();
    let pump = std::sync::Arc::clone(shared);
    let pump_life = std::sync::Arc::clone(&life);
    let pump_pid_file = config.pid_file.clone();
    let mut flake_inputs = app.flake_inputs;
    std::thread::spawn(move || {
        use std::io::Read;
        let mut reader = reader;
        let mut buffer = vec![0u8; 16 * 1024];
        let mut scanner = CommandScanner::default();
        let mut emit = |pieces: Vec<Piece>| {
            // It keeps reading all the same, so the grandchild never blocks on a full pty.
            if pump.generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
                return;
            }
            for piece in pieces {
                match piece {
                    Piece::Bytes(bytes) => pump.output(generation, bytes),
                    Piece::Detach => pump.detach(DetachReason::Voluntary),
                    Piece::Switch(root) => pump.detach(DetachReason::Switch(root)),
                    Piece::Loaded => {
                        pump_life.lock().loaded = true;
                        pump.end_loading(generation);
                    }
                    Piece::Ready(pid) => {
                        let life = pump_life.lock();
                        if !life.exited {
                            // The pane first: whoever reads the file may ask the daemon next.
                            if let Some(pane) = pump.pane.lock().as_mut() {
                                pane.pid = Some(pid);
                            }
                            let _ = std::fs::write(&pump_pid_file, pid.to_string());
                        }
                        // Once the flake has loaded, never in its way: it is only a cache.
                        if let Some((root, dir)) = flake_inputs.take() {
                            std::thread::spawn(move || {
                                if let Err(error) =
                                    crate::environment::root_flake_inputs(&root, &dir)
                                {
                                    eprintln!("environment: flake inputs not kept: {error}");
                                }
                            });
                        }
                    }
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
    let pid_file = config.pid_file.clone();
    let waiter_life = std::sync::Arc::clone(&life);
    let waiter = std::sync::Arc::clone(shared);
    std::thread::spawn(move || {
        let code = child
            .wait()
            .map(|status| status.exit_code() as i32)
            .unwrap_or(1);
        // Before anything reads it again: a dead app's pid may be another process's by the
        // time a restart has loaded the next environment.
        let mut life = waiter_life.lock();
        life.exited = true;
        life.ended = !pid_file.exists();
        let _ = std::fs::remove_file(&pid_file);
        if let Some(pane) = waiter.pane.lock().as_mut() {
            pane.pid = None;
        }
        drop(life);
        let _ = exit_tx.send(code);
    });
    Ok(Started {
        exits: exit_rx,
        drained: drained_rx,
        life,
        sourced: app.sourced,
    })
}

pub(crate) fn serve(config: Config) -> i32 {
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

    let mut size = (config.cols, config.rows);
    let shared = std::sync::Arc::new(Shared {
        client: parking_lot::Mutex::new(None),
        pane: parking_lot::Mutex::new(None),
        size: parking_lot::Mutex::new(size),
        tail: parking_lot::Mutex::new(Vec::new()),
        exited: std::sync::atomic::AtomicBool::new(false),
        next_id: std::sync::atomic::AtomicU64::new(1),
        stale_tmp: std::sync::atomic::AtomicBool::new(true),
        generation: std::sync::atomic::AtomicU64::new(0),
        loading: parking_lot::Mutex::new(None),
    });
    // After the bind: the client connects at once and waits for its `Welcome` without a
    // deadline, so a first `nix develop` that takes minutes does not fail the start.
    let mut started = match start_app(&config, size, &shared, None) {
        Ok(started) => started,
        Err(error) => {
            eprintln!("{error}");
            remove_files(&config);
            return 1;
        }
    };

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

    loop {
        let code = started.exits.recv().unwrap_or(1);
        // The pump of that app ends its pty: what it printed is the session's tail until the
        // next app replaces it, and a `loaded` it printed is read by then.
        let _ = started.drained.recv_timeout(DRAIN_GRACE);
        let (loaded, ended) = {
            let life = started.life.lock();
            (life.loaded, life.ended)
        };
        // A source that fails before the app runs would otherwise end the session, and with it
        // the client of a picker switch: the app runs without it instead, with the error.
        let failed = (started.sourced
            && !loaded
            && !ended
            && code != 0
            && code != crate::session_daemon::RESTART_CODE)
            .then(|| failure_notice(code, &shared.tail.lock()));
        if let Some(notice) = &failed {
            eprintln!("{notice}");
        } else if code != crate::session_daemon::RESTART_CODE {
            end_session(&config, &shared, code);
            return code;
        }
        // A restart keeps the socket and the attached client: the same terminal sees the next
        // app, whose environment is loaded again and whose output replaces the old tail.
        shared.end_loading(shared.generation.load(std::sync::atomic::Ordering::SeqCst));
        shared
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *shared.pane.lock() = None;
        shared.tail.lock().clear();
        size = *shared.size.lock();
        match start_app(&config, size, &shared, failed) {
            Ok(next) => started = next,
            Err(error) => {
                eprintln!("{error}");
                end_session(&config, &shared, 1);
                return 1;
            }
        }
    }
}

/// Ends the session: the socket goes first, so a launch right after this frees it for a new
/// one, and the client learns how its app ended.
fn end_session(config: &Config, shared: &Shared, code: i32) {
    use crate::session_daemon::protocol::ToClient;
    remove_files(config);
    shared
        .exited
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Back on the app's screen first, where the client expects to be when it leaves it.
    shared.end_loading(shared.generation.load(std::sync::atomic::Ordering::SeqCst));
    let tail = match code {
        0 => Vec::new(),
        _ => shared.tail.lock().clone(),
    };
    if code != 0 {
        // A crash while nobody is attached would leave no trace otherwise.
        use std::io::Write;
        let _ = std::io::stderr().write_all(&tail);
    }
    shared.send(&ToClient::Exited { code, tail });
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
        let pid = shared.pane.lock().as_ref().and_then(|pane| pane.pid);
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
        let current = shared.generation.load(std::sync::atomic::Ordering::SeqCst);
        let shown = shared
            .loading
            .lock()
            .as_ref()
            .is_some_and(|loading| loading.generation == current && loading.shown);
        if shown {
            let tail = shared.tail.lock().clone();
            if ToClient::Loading.write(&mut writer).is_err()
                || (!tail.is_empty() && ToClient::Output(tail).write(&mut writer).is_err())
            {
                return;
            }
        }
        *client = Some(Attached { id, stream: writer });
        // Under the lock too, so a client replaced in the meantime cannot apply its size last.
        *shared.size.lock() = (cols, rows);
        // Nothing to resize while a restart has not started its app yet: `start_app` picks
        // this size up when it stores the pane.
        let pane = shared.pane.lock();
        if let Some(pane) = pane.as_ref() {
            let _ = pane.master.resize(portable_pty::PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
            shared.winch(pane);
        }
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
                // client, so the connection stays up. Between a restart and its app there is
                // nothing to write to: what was typed then has nowhere to go.
                let mut pane = shared.pane.lock();
                if let Some(pane) = pane.as_mut() {
                    let _ = pane
                        .input
                        .write_all(&bytes)
                        .and_then(|()| pane.input.flush());
                }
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
            environment: None,
            loading_delay: LOADING_DELAY,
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

    fn connect_retrying(
        socket: &std::path::Path,
    ) -> std::io::Result<std::os::unix::net::UnixStream> {
        // The socket file appears at `bind(2)`, before `listen(2)`: under load a connect can
        // fall between them.
        let mut attempts = 0;
        loop {
            match std::os::unix::net::UnixStream::connect(socket) {
                Err(error)
                    if error.kind() == std::io::ErrorKind::ConnectionRefused && attempts < 200 =>
                {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                result => return result,
            }
        }
    }

    fn connect(
        socket: &std::path::Path,
        build_id: &str,
    ) -> (std::os::unix::net::UnixStream, ToClient) {
        let mut stream = connect_retrying(socket).unwrap();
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
            environment: None,
            loading_delay: LOADING_DELAY,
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

    /// A session whose app is the script at `script`, with the environment of `session`: a
    /// restart reads the file again, so the test writes it between the two apps.
    fn start_with(
        script: &std::path::Path,
        socket: &std::path::Path,
        session: &std::path::Path,
    ) -> std::thread::JoinHandle<i32> {
        start_in(
            "/nonexistent-repo".into(),
            script,
            socket,
            session,
            NEVER_SHOWN,
        )
    }

    /// Long enough that a test reading only `Output` never sees the loading frames.
    const NEVER_SHOWN: std::time::Duration = std::time::Duration::from_secs(60);

    fn start_in(
        root: camino::Utf8PathBuf,
        script: &std::path::Path,
        socket: &std::path::Path,
        session: &std::path::Path,
        loading_delay: std::time::Duration,
    ) -> std::thread::JoinHandle<i32> {
        let file = session.to_path_buf();
        let session: SessionReader = std::sync::Arc::new(move |_: &camino::Utf8Path| {
            Ok(
                serde_json::from_str::<crate::environment::SessionEnvironment>(
                    &std::fs::read_to_string(&file).unwrap_or_default(),
                )
                .unwrap_or_default(),
            )
        });
        let config = Config {
            socket: socket.to_path_buf(),
            pid_file: socket.with_extension("pid"),
            args_file: socket.with_extension("args"),
            build_file: socket.with_extension("build"),
            args: Vec::new(),
            command: vec!["/bin/sh".into(), script.as_os_str().to_owned()],
            cwd: std::env::temp_dir(),
            cols: 100,
            rows: 30,
            build_id: "build-1".into(),
            environment: Some(Environment {
                root,
                session,
                forced: None,
            }),
            loading_delay,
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

    #[test]
    fn a_restart_runs_the_next_app_with_the_session_file_as_it_is_then() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        std::fs::write(&file, r#"{ "environment": { "command": "A=one" } }"#).unwrap();
        // The first app reports its environment and waits; then it changes the session file
        // and asks for a restart, and the second one reports what the daemon read this time.
        let script = dir.path().join("app.sh");
        let ready = dir.path().join("ready");
        std::fs::write(
            &script,
            format!(
                // Read first: output printed before a client attaches is dropped.
                "case \"$A\" in\n\
                 one) read line; echo first:$A; \
                 printf '%s' '{{ \"environment\": {{ \"command\": \"A=two\" }} }}' > '{}'; \
                 exit 75;;\n\
                 *) : > '{}'; read line; echo second:$A; exit 0;;\n\
                 esac\n",
                file.display(),
                ready.display()
            ),
        )
        .unwrap();
        let handle = start_with(&script, &socket, &file);
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        read_until(&mut stream, "first:one");
        // The restart keeps the client: the same stream carries the next app's output, which
        // is only there once the next app runs and is done reading.
        while !ready.exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        read_until(&mut stream, "second:two");
        loop {
            match ToClient::read(&mut stream).unwrap() {
                ToClient::Output(_) => {}
                other => {
                    assert!(
                        matches!(other, ToClient::Exited { code: 0, .. }),
                        "{other:?}"
                    );
                    break;
                }
            }
        }
        assert_eq!(handle.join().unwrap(), 0);
        assert!(!socket.exists());
    }

    #[test]
    fn a_restart_drops_what_the_old_app_s_survivors_print() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let marker = dir.path().join("marker");
        let ready = dir.path().join("ready");
        // The first app leaves a child that survives its hangup and still holds the old pty
        // when it prints, after the daemon has stopped waiting for that pty to drain.
        let script = format!(
            "if [ ! -e '{marker}' ]; then : > '{marker}'; read line; \
             (trap '' HUP; sleep 0.9; echo LEAK) & exit 75; fi; \
             : > '{ready}'; read line; echo second; sleep 1.5; exit 0",
            marker = marker.display(),
            ready = ready.display()
        );
        let handle = start(&script, &socket);
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        wait_for(&ready);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        let mut seen = String::new();
        loop {
            match ToClient::read(&mut stream).unwrap() {
                ToClient::Output(bytes) => seen.push_str(&String::from_utf8_lossy(&bytes)),
                other => {
                    assert!(
                        matches!(other, ToClient::Exited { code: 0, .. }),
                        "{other:?}"
                    );
                    break;
                }
            }
        }
        assert!(seen.contains("second"), "{seen:?}");
        assert!(!seen.contains("LEAK"), "{seen:?}");
        assert_eq!(handle.join().unwrap(), 0);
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
                        Piece::Switch(_) | Piece::Ready(_) | Piece::Loaded => {
                            panic!("not a switch")
                        }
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
                Piece::Ready(pid) => commands.push(format!("ready {pid}")),
                Piece::Loaded => commands.push("loaded".to_owned()),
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
        let mut ready = b"a".to_vec();
        ready.extend_from_slice(&crate::session_daemon::ready_sequence(77));
        ready.extend_from_slice(b"b");
        assert_eq!(
            scan(&[&ready]),
            (b"ab".to_vec(), vec!["ready 77".to_owned()])
        );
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
                Piece::Detach | Piece::Switch(_) | Piece::Ready(_) | Piece::Loaded => {
                    panic!("not a command")
                }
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
                Piece::Detach | Piece::Switch(_) | Piece::Ready(_) | Piece::Loaded => {
                    panic!("not a command")
                }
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
        let mut stream = connect_retrying(&socket).unwrap();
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

    fn wait_for(path: &std::path::Path) {
        while !path.exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn exit_code(stream: &mut std::os::unix::net::UnixStream) -> (i32, Vec<u8>) {
        loop {
            match ToClient::read(stream).unwrap() {
                ToClient::Output(_) => {}
                ToClient::Exited { code, tail } => return (code, tail),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn the_pid_the_app_reports_replaces_a_wrapper_that_does_not_exec() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let pid_file = socket.with_extension("pid");
        let ready = dir.path().join("ready");
        // The trailing `exit` keeps the outer shell from exec'ing the app, as a compound
        // fallback command would.
        let handle = start(
            &format!(
                "/bin/sh -c 'printf \"\\033]5379;ready;%s\\007\" $$; echo $$ > {}; \
                 exec sleep 30'; exit $?",
                ready.display()
            ),
            &socket,
        );
        wait_for(&ready);
        let app: u32 = loop {
            let text = std::fs::read_to_string(&ready).unwrap();
            if let Ok(pid) = text.trim().parse() {
                break pid;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        // The pump reads the command after the app printed it.
        let mut recorded = String::new();
        for _ in 0..500 {
            recorded = std::fs::read_to_string(&pid_file).unwrap_or_default();
            if recorded == app.to_string() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(recorded, app.to_string());
        let (_, first) = connect(&socket, "build-2");
        assert!(
            matches!(
                first,
                ToClient::Refused {
                    reason: Refusal::OtherBuild { pid: Some(pid) },
                    ..
                } if pid == app
            ),
            "{first:?}"
        );
        // SAFETY: plain syscall on the app the test started.
        unsafe {
            libc::kill(app as libc::pid_t, libc::SIGTERM);
        }
        handle.join().unwrap();
        assert!(!socket.exists());
    }

    #[test]
    fn a_failed_environment_starts_the_app_without_it_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        std::fs::write(
            &file,
            r#"{ "environment": { "command": "printf 'evaluating\\r\\033[1mbroken env\\033[0m\\n' >&2; exit 3;" } }"#,
        )
        .unwrap();
        let script = dir.path().join("app.sh");
        let ready = dir.path().join("ready");
        std::fs::write(
            &script,
            format!(
                ": > '{}'; read line; echo \"notice:$EXPLORER_ENV_NOTICE\"; exit 0\n",
                ready.display()
            ),
        )
        .unwrap();
        let handle = start_with(&script, &socket, &file);
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        wait_for(&ready);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        read_until(
            &mut stream,
            "notice:the environment failed (exit 3): broken env; running without it",
        );
        assert_eq!(exit_code(&mut stream).0, 0);
        assert_eq!(handle.join().unwrap(), 0);
    }

    #[test]
    fn an_app_that_said_ready_ends_the_session_with_its_own_code() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        std::fs::write(&file, r#"{ "environment": { "command": "A=1" } }"#).unwrap();
        let script = dir.path().join("app.sh");
        let ready = dir.path().join("ready");
        std::fs::write(
            &script,
            format!(
                "printf '\\033]5379;ready;%s\\007' $$; : > '{}'; read line; exit 4\n",
                ready.display()
            ),
        )
        .unwrap();
        let handle = start_with(&script, &socket, &file);
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        wait_for(&ready);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        assert_eq!(exit_code(&mut stream).0, 4);
        assert_eq!(handle.join().unwrap(), 4);
    }

    #[test]
    fn an_app_that_crashes_before_ready_below_a_loaded_source_ends_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        std::fs::write(&file, r#"{ "environment": { "command": "A=1" } }"#).unwrap();
        let script = dir.path().join("app.sh");
        let ready = dir.path().join("ready");
        std::fs::write(
            &script,
            format!(
                ": > '{}'; read line; echo crashed; exit 5\n",
                ready.display()
            ),
        )
        .unwrap();
        let handle = start_with(&script, &socket, &file);
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        wait_for(&ready);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        let (code, tail) = exit_code(&mut stream);
        assert_eq!(code, 5);
        let tail = String::from_utf8_lossy(&tail);
        assert!(tail.contains("crashed"), "{tail:?}");
        assert!(!tail.contains("5379"), "{tail:?}");
        assert_eq!(handle.join().unwrap(), 5);
    }

    #[test]
    fn the_wrapper_says_loaded_before_the_app_runs() {
        let output = std::process::Command::new(crate::environment::LOADED_WRAPPER[0])
            .args(&crate::environment::LOADED_WRAPPER[1..])
            .args(["printf", "app"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let mut scanner = CommandScanner::default();
        let mut pieces = scanner.feed(&output.stdout);
        pieces.extend(scanner.finish());
        assert!(matches!(
            pieces.as_slice(),
            [Piece::Loaded, Piece::Bytes(bytes)] if bytes == b"app"
        ));
    }

    #[test]
    fn a_failure_notice_keeps_the_last_lines_as_a_terminal_showed_them() {
        let tail = b"warning: one\r\n\x1b[31;1merror:\x1b[0m two\r\n\x1b]0;title\x07   \r\nfetching\rthree\x1b(B\r\n";
        assert_eq!(
            failure_notice(1, tail),
            "the environment failed (exit 1): warning: one / error: two / three; \
             running without it, :restart once fixed"
        );
        assert_eq!(
            failure_notice(2, b""),
            "the environment failed (exit 2); running without it, :restart once fixed"
        );
        let long = "x".repeat(1000);
        assert!(failure_notice(1, long.as_bytes()).contains(&format!("...{}", "x".repeat(400))));
    }

    #[test]
    fn ending_a_session_while_its_environment_loads_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        let loading = dir.path().join("loading");
        // A source that exits non-zero on SIGTERM, as nix does while it evaluates.
        std::fs::write(
            &file,
            format!(
                r#"{{ "environment": {{ "command": "trap 'exit 1' TERM; : > '{}'; while :; do sleep 0.05; done;" }} }}"#,
                loading.display()
            ),
        )
        .unwrap();
        let script = dir.path().join("app.sh");
        std::fs::write(&script, "exit 0\n").unwrap();
        let handle = start_with(&script, &socket, &file);
        wait_for(&loading);
        let paths = crate::session_daemon::Paths {
            socket: socket.clone(),
            lock: socket.with_extension("lock"),
            pid: socket.with_extension("pid"),
            args: socket.with_extension("args"),
            build: socket.with_extension("build"),
            log: socket.with_extension("log"),
        };
        crate::session_daemon::client::end_running(&paths).unwrap();
        assert_eq!(handle.join().unwrap(), 1);
    }

    #[test]
    fn only_the_source_gets_the_sessions_temp_dir_emptied_at_the_first_start() {
        let dir = tempfile::tempdir().unwrap();
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
        crate::util::test_support::init_repo(&root);
        std::fs::write(root.join(".gitignore"), "/target\n").unwrap();
        let tmp = root.join("target/explorer/tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("stale"), "").unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        // The source sees the session's TMPDIR, and the app runs without one.
        std::fs::write(
            &file,
            r#"{ "environment": { "command": "SOURCE_TMP=$TMPDIR TMPDIR=/tmp/nix-shell.x" } }"#,
        )
        .unwrap();
        let script = dir.path().join("app.sh");
        let ready = dir.path().join("ready");
        std::fs::write(
            &script,
            format!(
                ": > '{}'; read line; echo \"tmp:${{TMPDIR-unset}}:$SOURCE_TMP:\"; \
                 [ -e \"$SOURCE_TMP/stale\" ] || echo emptied; exit 0\n",
                ready.display()
            ),
        )
        .unwrap();
        let handle = start_in(root.clone(), &script, &socket, &file, NEVER_SHOWN);
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        wait_for(&ready);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        // Both lines can arrive in one pty read, so a wait for the first would swallow the second.
        let ToClient::Output(seen) = read_until(&mut stream, "emptied") else {
            unreachable!()
        };
        assert!(String::from_utf8_lossy(&seen).contains(&format!("tmp:unset:{tmp}:")));
        assert_eq!(handle.join().unwrap(), 0);
    }

    fn output_until_frame(stream: &mut std::os::unix::net::UnixStream) -> (String, ToClient) {
        let mut seen = String::new();
        loop {
            match ToClient::read(stream).unwrap() {
                ToClient::Output(bytes) => seen.push_str(&String::from_utf8_lossy(&bytes)),
                other => return (seen, other),
            }
        }
    }

    fn app_script(dir: &std::path::Path, ready: &std::path::Path) -> std::path::PathBuf {
        let script = dir.join("app.sh");
        std::fs::write(
            &script,
            format!(
                ": > '{}'; read line; echo app:$line; exit 0\n",
                ready.display()
            ),
        )
        .unwrap();
        script
    }

    #[test]
    fn a_slow_source_is_shown_off_the_app_screen_until_it_loads() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        // The last line has no line end, as a prompt has none.
        std::fs::write(
            &file,
            r#"{ "environment": { "command": "printf 'fetching\\nallow? ' >&2; sleep 1;" } }"#,
        )
        .unwrap();
        let ready = dir.path().join("ready");
        let script = app_script(dir.path(), &ready);
        let handle = start_in(
            "/nonexistent-repo".into(),
            &script,
            &socket,
            &file,
            std::time::Duration::from_millis(100),
        );
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        let (before, frame) = output_until_frame(&mut stream);
        assert_eq!(before, "");
        assert_eq!(frame, ToClient::Loading);
        let (loading, frame) = output_until_frame(&mut stream);
        assert!(loading.contains("fetching"), "{loading:?}");
        assert!(loading.contains("allow? "), "{loading:?}");
        assert_eq!(frame, ToClient::Loaded);
        wait_for(&ready);
        ToDaemon::Input(b"x\n".to_vec()).write(&mut stream).unwrap();
        let (after, frame) = output_until_frame(&mut stream);
        assert!(after.contains("app:x"), "{after:?}");
        assert!(!after.contains("fetching"), "{after:?}");
        assert!(
            matches!(frame, ToClient::Exited { code: 0, .. }),
            "{frame:?}"
        );
        assert_eq!(handle.join().unwrap(), 0);
    }

    #[test]
    fn a_quick_source_sends_neither_its_output_nor_the_loading_frames() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        let gate = dir.path().join("gate");
        // Held until the client is attached, so its output would reach it if it were sent.
        std::fs::write(
            &file,
            format!(
                r#"{{ "environment": {{ "command": "while [ ! -e '{}' ]; do sleep 0.01; done; printf 'dirty tree\\n' >&2;" }} }}"#,
                gate.display()
            ),
        )
        .unwrap();
        let ready = dir.path().join("ready");
        let script = app_script(dir.path(), &ready);
        let handle = start_with(&script, &socket, &file);
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        std::fs::write(&gate, "").unwrap();
        wait_for(&ready);
        ToDaemon::Input(b"x\n".to_vec()).write(&mut stream).unwrap();
        let (seen, frame) = output_until_frame(&mut stream);
        assert!(seen.contains("app:x"), "{seen:?}");
        assert!(!seen.contains("dirty tree"), "{seen:?}");
        assert!(
            matches!(frame, ToClient::Exited { code: 0, .. }),
            "{frame:?}"
        );
        assert_eq!(handle.join().unwrap(), 0);
    }

    #[test]
    fn a_client_attaching_during_a_shown_load_gets_it_and_what_was_printed() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        let gate = dir.path().join("gate");
        std::fs::write(
            &file,
            format!(
                r#"{{ "environment": {{ "command": "printf 'fetching\\n' >&2; while [ ! -e '{}' ]; do sleep 0.01; done;" }} }}"#,
                gate.display()
            ),
        )
        .unwrap();
        let ready = dir.path().join("ready");
        let script = app_script(dir.path(), &ready);
        let handle = start_in(
            "/nonexistent-repo".into(),
            &script,
            &socket,
            &file,
            std::time::Duration::ZERO,
        );
        let (first, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        drop(first);
        // Shown by now, and printed: the pump forwards or keeps every chunk under one lock.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        assert_eq!(ToClient::read(&mut stream).unwrap(), ToClient::Loading);
        read_until(&mut stream, "fetching");
        std::fs::write(&gate, "").unwrap();
        let (_, frame) = output_until_frame(&mut stream);
        assert_eq!(frame, ToClient::Loaded);
        wait_for(&ready);
        ToDaemon::Input(b"x\n".to_vec()).write(&mut stream).unwrap();
        read_until(&mut stream, "app:x");
        assert_eq!(exit_code(&mut stream).0, 0);
        assert_eq!(handle.join().unwrap(), 0);
    }

    #[test]
    fn a_shown_source_that_fails_goes_back_to_the_app_with_the_notice() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let file = dir.path().join("session.json");
        std::fs::write(
            &file,
            r#"{ "environment": { "command": "sleep 0.5; printf 'broken env\\n' >&2; exit 3;" } }"#,
        )
        .unwrap();
        let script = dir.path().join("app.sh");
        let ready = dir.path().join("ready");
        std::fs::write(
            &script,
            format!(
                ": > '{}'; read line; echo \"notice:$EXPLORER_ENV_NOTICE\"; exit 0\n",
                ready.display()
            ),
        )
        .unwrap();
        let handle = start_in(
            "/nonexistent-repo".into(),
            &script,
            &socket,
            &file,
            std::time::Duration::from_millis(100),
        );
        let (mut stream, welcome) = connect(&socket, "build-1");
        assert_eq!(welcome, ToClient::Welcome);
        assert_eq!(ToClient::read(&mut stream).unwrap(), ToClient::Loading);
        let (shown, frame) = output_until_frame(&mut stream);
        assert!(shown.contains("broken env"), "{shown:?}");
        assert_eq!(frame, ToClient::Loaded);
        wait_for(&ready);
        ToDaemon::Input(b"\n".to_vec()).write(&mut stream).unwrap();
        read_until(
            &mut stream,
            "notice:the environment failed (exit 3): broken env; running without it",
        );
        assert_eq!(exit_code(&mut stream).0, 0);
        assert_eq!(handle.join().unwrap(), 0);
    }
}
