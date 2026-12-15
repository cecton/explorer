//! Each app's count of running and queued turns, in the runtime directory, so `after-agents`
//! can wait for the turns of every Explorer app and not only its own.

use std::path::{Path, PathBuf};

const EXTENSION: &str = "turns";

/// This app's marker file, removed when the app drops it.
pub struct TurnMarker {
    file: PathBuf,
    written: Option<usize>,
    warned: bool,
}

impl TurnMarker {
    pub fn new(root: &camino::Utf8Path) -> Option<Self> {
        let socket = crate::session_daemon::paths(root).ok()?.socket;
        let stem = socket.file_stem()?.to_str()?;
        let file = socket
            .with_file_name(format!("{stem}-{}", std::process::id()))
            .with_extension(EXTENSION);
        Some(Self {
            file,
            written: None,
            warned: false,
        })
    }

    /// Writes `count` unless it is what the file already holds.
    pub fn record(&mut self, count: usize) {
        if self.written == Some(count) {
            return;
        }
        // A plain write truncates first, and a reader in between would count this one as idle.
        let staging = self.file.with_extension("tmp");
        let result = std::fs::write(&staging, count.to_string())
            .and_then(|()| std::fs::rename(&staging, &self.file));
        match result {
            Ok(()) => {
                self.written = Some(count);
                self.warned = false;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&staging);
                if !self.warned {
                    tracing::warn!("could not write {}: {e}", self.file.display());
                }
                self.warned = true;
            }
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.file.parent()
    }
}

impl Drop for TurnMarker {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

fn alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// How many apps other than `own_pid` have turns running or queued. A marker whose process
/// is gone was left by a crash: it is deleted. An unreadable one counts as not busy.
pub fn busy_others(dir: &Path, own_pid: u32) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut busy = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some(EXTENSION) {
            continue;
        }
        let Some(pid) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.rsplit_once('-'))
            .and_then(|(_, pid)| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == own_pid {
            continue;
        }
        if !alive(pid) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let count = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| text.trim().parse::<usize>().ok());
        if count.is_some_and(|count| count > 0) {
            busy += 1;
        }
    }
    busy
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(dir: &Path, pid: u32, content: &str) -> PathBuf {
        let path = dir.join(format!("abc-{pid}.turns"));
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn only_live_markers_with_turns_count() {
        let dir = tempfile::tempdir().unwrap();
        let own = std::process::id();
        let parent = std::os::unix::process::parent_id();
        marker(dir.path(), own, "3");
        marker(dir.path(), parent, "2");
        assert_eq!(busy_others(dir.path(), own), 1);

        std::fs::write(dir.path().join(format!("abc-{parent}.turns")), "0").unwrap();
        assert_eq!(busy_others(dir.path(), own), 0);

        std::fs::write(dir.path().join(format!("abc-{parent}.turns")), "garbage").unwrap();
        assert_eq!(busy_others(dir.path(), own), 0);
    }

    #[test]
    fn a_dead_pid_is_ignored_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let path = marker(dir.path(), pid, "4");
        assert_eq!(busy_others(dir.path(), std::process::id()), 0);
        assert!(!path.exists());
    }

    #[test]
    fn other_files_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("abc.sock");
        std::fs::write(&other, "1").unwrap();
        assert_eq!(busy_others(dir.path(), std::process::id()), 0);
        assert!(other.exists());
        assert_eq!(busy_others(&dir.path().join("missing"), 1), 0);
    }
}
