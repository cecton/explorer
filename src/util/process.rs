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

/// How long a process that was told to stop has before it is killed.
const STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// How often a stop checks whether its process has gone.
const POLL: std::time::Duration = std::time::Duration::from_millis(5);

/// Whether `pid` has exited, without reaping it: its owner still holds the child.
fn exited(pid: u32) -> bool {
    // SAFETY: `info` is written by the call and `WNOWAIT` leaves the child unreaped.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let rc = libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        // An error is a child that is already reaped.
        rc != 0 || info.si_pid() != 0
    }
}

/// The process of one run: `stop` ends it and its group, a guard dropped without it kills the group.
pub(crate) struct ChildGuard {
    child: tokio::process::Child,
    pid: u32,
    reaped: bool,
}

impl ChildGuard {
    pub(crate) fn spawn_piped(
        command: &mut tokio::process::Command,
        failed: impl FnOnce(std::io::Error) -> String,
    ) -> Result<Self, String> {
        use std::process::Stdio;
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(failed)?;
        Self::new(child)
    }

    fn new(child: tokio::process::Child) -> Result<Self, String> {
        let Some(pid) = child.id() else {
            return Err("the process exited before it could be watched".to_string());
        };
        Ok(Self {
            child,
            pid,
            reaped: false,
        })
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    /// The handle itself, for the pipes of a run that reads it while it works.
    pub(crate) fn child_mut(&mut self) -> &mut tokio::process::Child {
        &mut self.child
    }

    /// Waits until the process has exited, without reaping it; whether it did in time.
    async fn wait_exit(&self, grace: std::time::Duration) -> bool {
        let deadline = tokio::time::Instant::now() + grace;
        while !exited(self.pid) {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(POLL).await;
        }
        true
    }

    /// SIGTERM if the leader runs, then SIGKILL to its group before the leader is reaped.
    pub(crate) async fn stop(&mut self) -> std::io::Result<std::process::ExitStatus> {
        if !self.reaped {
            if !exited(self.pid) {
                kill_group(self.pid, libc::SIGTERM);
                self.wait_exit(STOP_GRACE).await;
            }
            kill_group(self.pid, KILL);
        }
        let status = self.child.wait().await;
        self.reaped = true;
        status
    }

    /// Like `stop`, for a process that was told to finish: it has `STOP_GRACE` to exit alone.
    pub(crate) async fn finish(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.wait_exit(STOP_GRACE).await;
        self.stop().await
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.reaped {
            kill_group(self.pid, KILL);
            // Reaps what has already exited; tokio reaps the rest in the background.
            let _ = self.child.try_wait();
        }
    }
}

/// The first line of a child's stderr that says why it failed.
pub(crate) fn stderr_reason(stderr: &str) -> Option<&str> {
    // A panic's header names where it happened; its message is the line after.
    stderr
        .lines()
        .find(|line| !line.trim().is_empty() && !line.starts_with("thread '"))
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

    fn spawn_sh(script: &str) -> (ChildGuard, u32) {
        let child = tokio::process::Command::new("sh")
            .args(["-c", script])
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        (ChildGuard::new(child).unwrap(), pid)
    }

    /// What `pgrep` finds in the process group `pid`; empty once the group is gone.
    fn group_members(pid: u32) -> String {
        let out = std::process::Command::new("pgrep")
            .args(["-g", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[tokio::test]
    async fn stopping_the_guard_waits_for_the_process_to_stop_alone() {
        // Exits a second after SIGTERM: the stop must wait for that, not return at once.
        let (mut guard, pid) = spawn_sh("trap 'sleep 1; exit 0' TERM; sleep 300 & wait");
        // Lets the shell install its trap.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let started = std::time::Instant::now();
        guard.stop().await.unwrap();
        assert!(started.elapsed() >= std::time::Duration::from_secs(1));
        assert!(exited(pid), "the process {pid} still runs after the stop");
    }

    #[tokio::test]
    async fn stopping_the_guard_kills_what_a_finished_leader_left_in_its_group() {
        // The leader exits at once; its background `sleep` stays in the group.
        let (mut guard, pid) = spawn_sh("sleep 300 & echo $! ; exit 0");
        guard.wait_exit(STOP_GRACE).await;
        guard.stop().await.unwrap();
        let leftover = group_members(pid);
        assert!(leftover.is_empty(), "group {pid} still has {leftover}");
    }

    #[tokio::test]
    async fn dropping_the_guard_kills_the_group_without_waiting() {
        // Ignores SIGTERM: only a kill ends it, and the drop must not wait on a grace period.
        let (guard, pid) = spawn_sh("trap '' TERM; sleep 300 & wait");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let started = std::time::Instant::now();
        drop(guard);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // The leader is reaped in the background, and its `sleep` dies with the group.
        for _ in 0..200 {
            if exited(pid) && group_members(pid).is_empty() {
                return;
            }
            tokio::time::sleep(POLL).await;
        }
        panic!("group {pid} still has {}", group_members(pid));
    }
}
