/// The path this process was started from, recorded by `remember_exe` at startup.
///
/// Explorer is developed with itself: its agents run `cargo build` in the repository
/// while the TUI started from `target/<profile>/explorer` is still running, and each
/// build replaces that file. Linux then reports `current_exe()` as `<path> (deleted)`,
/// so a command built from it at turn time names a file that does not exist: Claude Code
/// fails to start the `explorer mcp-serve` server and the turn loses the `knowledge` and
/// `todo` tools. Reading the path once at startup, while the file still has its real
/// name, gives a path where the latest build now sits.
static EXE: std::sync::OnceLock<camino::Utf8PathBuf> = std::sync::OnceLock::new();

/// Must run first thing in `main`: read lazily, the first caller could come after a
/// rebuild and capture the `(deleted)` name.
pub(crate) fn remember_exe() {
    if let Some(path) = std::env::current_exe()
        .ok()
        .and_then(|path| camino::Utf8PathBuf::from_path_buf(path).ok())
    {
        let _ = EXE.set(path);
    }
}

pub(crate) fn exe() -> Option<&'static camino::Utf8Path> {
    EXE.get().map(|path| path.as_path())
}

/// Signal sent to a process group Explorer started.
pub(crate) const KILL: libc::c_int = libc::SIGKILL;

/// Sends `signal` to the process group led by `pid`. Plain syscall on a group this
/// process created; a pid that is already gone is ignored by the kernel.
pub(crate) fn kill_group(pid: u32, signal: libc::c_int) {
    // SAFETY: plain syscall on a process group this process created.
    unsafe {
        libc::killpg(pid as libc::pid_t, signal);
    }
}

/// Kills a command's process group unless disarmed: covers timeouts and a cancelled
/// turn dropping the future mid-command.
pub(crate) struct GroupGuard {
    pid: Option<u32>,
    signal: libc::c_int,
}

impl GroupGuard {
    /// A guard that sends `signal` when dropped.
    pub(crate) fn new(pid: u32, signal: libc::c_int) -> Self {
        Self {
            pid: Some(pid),
            signal,
        }
    }

    /// Disarms the guard: the command ended on its own.
    pub(crate) fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            kill_group(pid, self.signal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Above `PID_MAX_LIMIT`, so no process group can ever carry it; a pid of 0 or a
    /// negative one would name a live group (ours, or every process we may signal).
    const NOBODY: u32 = i32::MAX as u32;

    #[test]
    fn a_disarmed_guard_sends_nothing() {
        let mut guard = GroupGuard::new(NOBODY, KILL);
        guard.disarm();
        drop(guard);
    }

    #[test]
    fn dropping_a_guard_on_a_missing_group_does_not_panic() {
        drop(GroupGuard::new(NOBODY, KILL));
        drop(GroupGuard::new(NOBODY, libc::SIGTERM));
    }
}
