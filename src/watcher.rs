use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

const DEBOUNCE: Duration = Duration::from_millis(50);

pub static WATCHER_RRT: r3bl_tui::RRT<WatcherWorker> = r3bl_tui::RRT::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawKind {
    Created,
    Modified,
    Removed,
}

/// A rename removes the old path and creates the new one: read as a change, the old one stays listed.
fn raw_kind(kind: &notify::EventKind, index: usize) -> Option<RawKind> {
    use notify::event::{ModifyKind, RenameMode};
    match kind {
        notify::EventKind::Create(_) => Some(RawKind::Created),
        notify::EventKind::Modify(ModifyKind::Name(RenameMode::From)) => Some(RawKind::Removed),
        notify::EventKind::Modify(ModifyKind::Name(RenameMode::To)) => Some(RawKind::Created),
        // The old path first, then the new one.
        notify::EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => Some(if index == 0 {
            RawKind::Removed
        } else {
            RawKind::Created
        }),
        notify::EventKind::Modify(_) => Some(RawKind::Modified),
        notify::EventKind::Remove(_) => Some(RawKind::Removed),
        _ => None,
    }
}

/// The files a created directory stands for: a directory moved in reports no event for its
/// files, and git decides which of them it sees.
fn created_files(
    root: &camino::Utf8Path,
    dir: &camino::Utf8Path,
) -> Result<Vec<camino::Utf8PathBuf>, String> {
    crate::loader::visible::walk_dir(root, dir)
}

/// The interrupt the RRT engine reaches a worker with, for the workers (this one and the
/// language server's) that never have to be woken early, since they poll their own sources.
#[derive(Debug)]
pub struct NoOpInterrupt;

impl r3bl_tui::RRTSoftwareInterrupt for NoOpInterrupt {
    fn trigger_software_interrupt(&self) {}
}

#[derive(Clone)]
pub struct WatcherConfig {
    pub root: camino::Utf8PathBuf,
    pub app_tx: crate::signal::MainTx,
    pub files: Arc<arc_swap::ArcSwap<Vec<Arc<crate::loader::LoadedFile>>>>,
}

impl Debug for WatcherConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatcherConfig")
            .field("root", &self.root)
            .finish()
    }
}

pub struct WatcherWorker {
    root: camino::Utf8PathBuf,
    app_tx: crate::signal::MainTx,
    files: Arc<arc_swap::ArcSwap<Vec<Arc<crate::loader::LoadedFile>>>>,
    rx: mpsc::Receiver<notify::Result<notify::Event>>,
    filter: crate::loader::visible::Filter,
    pending: HashMap<camino::Utf8PathBuf, RawKind>,
    // Set when notify reports an event-queue overflow (`need_rescan`). On the
    // next flush we re-walk the tree and reconcile, recovering dropped events.
    pending_rescan: bool,
    // A git history trigger fired since the last flush, sent as one GitHistoryChanged on it.
    pending_git: bool,
    // What git ignores may have changed since the last flush: the filter is rebuilt then,
    // once the change is complete, and the rescan reconciles what it now sees.
    pending_rules: bool,
    // Held to keep the watcher alive for the duration of the worker.
    _watcher: notify::RecommendedWatcher,
}

impl Debug for WatcherWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatcherWorker")
            .field("root", &self.root)
            .finish()
    }
}

impl r3bl_tui::RRTWorker for WatcherWorker {
    type Config = WatcherConfig;
    type Output = ();
    type Interrupt = NoOpInterrupt;

    fn create_and_register_os_sources(
        config: Self::Config,
        _receiver: tokio::sync::broadcast::Receiver<Self::Input>,
    ) -> miette::Result<(Self, Self::Interrupt)> {
        use notify::Watcher;
        let WatcherConfig {
            root,
            app_tx,
            files,
        } = config;

        let (tx, rx) = mpsc::channel();
        let mut watcher = notify::RecommendedWatcher::new(tx, notify::Config::default())
            .map_err(|e| miette::miette!("notify watcher error: {e}"))?;
        watcher
            .watch(root.as_std_path(), notify::RecursiveMode::Recursive)
            .map_err(|e| miette::miette!("notify watch error: {e}"))?;
        let filter = crate::loader::visible::Filter::open(&root).map_err(|e| miette::miette!(e))?;
        tracing::info!("watcher created: root={}", root);

        Ok((
            Self {
                root,
                app_tx,
                files,
                rx,
                filter,
                pending: HashMap::new(),
                pending_rescan: false,
                pending_git: false,
                pending_rules: false,
                _watcher: watcher,
            },
            NoOpInterrupt,
        ))
    }

    fn restart_policy() -> r3bl_tui::RestartPolicy {
        r3bl_tui::RestartPolicy::default()
    }

    fn block_until_ready_then_dispatch(
        &mut self,
        _sender: &tokio::sync::broadcast::Sender<r3bl_tui::RRTEvent<Self::Output>>,
    ) -> r3bl_tui::Continuation {
        use crate::signal::AppSignal;
        match self.rx.recv_timeout(DEBOUNCE) {
            Ok(Ok(event)) => {
                // Event-queue overflow: the kernel dropped events, so per-path
                // deltas are unreliable. Flag a full rescan on the next flush
                // instead of trying to interpret this event's paths.
                if event.need_rescan() {
                    tracing::warn!("watcher: event-queue overflow, scheduling rescan");
                    self.pending_rescan = true;
                    self.pending_git = true;
                    return r3bl_tui::Continuation::Continue;
                }
                if raw_kind(&event.kind, 0).is_none() {
                    return r3bl_tui::Continuation::Continue;
                }
                for (index, path) in event.paths.into_iter().enumerate() {
                    let Some(kind) = raw_kind(&event.kind, index) else {
                        continue;
                    };
                    let Ok(utf8) = camino::Utf8PathBuf::from_path_buf(path) else {
                        continue;
                    };
                    let Ok(rel) = utf8.strip_prefix(&self.root) else {
                        continue;
                    };
                    // Ahead of the filter, which drops everything under `.git`, where the
                    // paths that reload the git log or change the rules are.
                    if crate::loader::visible::changes_rules(rel) {
                        self.pending_rules = true;
                    }
                    if is_git_history_trigger(rel.components()) {
                        self.pending_git = true;
                        continue;
                    }
                    let is_dir = kind == RawKind::Created && utf8.is_dir();
                    // A removal is never filtered: a file the list holds may no longer be one
                    // git sees, and removing a path it does not hold changes nothing.
                    let dropped = if kind == RawKind::Removed {
                        crate::loader::visible::is_under_git_dir(rel)
                    } else {
                        !self.filter.keeps(rel, is_dir)
                    };
                    if dropped {
                        continue;
                    }
                    let paths = if is_dir {
                        match created_files(&self.root, &utf8) {
                            Ok(paths) => paths,
                            Err(e) => {
                                tracing::warn!("watcher: {e}");
                                self.pending_rescan = true;
                                Vec::new()
                            }
                        }
                    } else {
                        vec![utf8]
                    };
                    for path in paths {
                        let entry = self.pending.entry(path).or_insert(kind);
                        // Created and removed in one window is an atomic replace: Modified.
                        match (*entry, kind) {
                            (RawKind::Created, RawKind::Removed) => *entry = RawKind::Modified,
                            (RawKind::Removed, RawKind::Created) => *entry = RawKind::Modified,
                            (_, RawKind::Removed) => *entry = RawKind::Removed,
                            (RawKind::Created, RawKind::Modified) => {}
                            (RawKind::Modified, RawKind::Created) => {}
                            _ => *entry = kind,
                        }
                    }
                }
                r3bl_tui::Continuation::Continue
            }
            Ok(Err(e)) => {
                tracing::warn!("watcher: notify error: {:?}", e);
                r3bl_tui::Continuation::Restart
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                tracing::warn!("watcher: channel disconnected, restarting");
                r3bl_tui::Continuation::Restart
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if self.pending_git {
                    self.pending_git = false;
                    if self
                        .app_tx
                        .blocking_send(r3bl_tui::TerminalWindowMainThreadSignal::ApplyAppSignal(
                            AppSignal::GitHistoryChanged,
                        ))
                        .is_err()
                    {
                        tracing::warn!("watcher: app_tx closed, stopping");
                        return r3bl_tui::Continuation::Stop;
                    }
                }
                if self.pending_rules {
                    self.pending_rules = false;
                    match crate::loader::visible::Filter::open(&self.root) {
                        Ok(filter) => self.filter = filter,
                        Err(e) => tracing::warn!("watcher: keeping the old ignore rules: {e}"),
                    }
                    self.pending_rescan = true;
                }
                if self.pending.is_empty() && !self.pending_rescan {
                    return r3bl_tui::Continuation::Continue;
                }
                let mut batch = crate::loader::watch::Batch::default();
                for (path, kind) in self.pending.drain() {
                    match kind {
                        RawKind::Created => batch.created.push(path),
                        RawKind::Modified => batch.modified.push(path),
                        RawKind::Removed => batch.removed.push(path),
                    }
                }
                if self.pending_rescan {
                    self.pending_rescan = false;
                    self.reconcile_into(&mut batch);
                }
                tracing::debug!(
                    "watcher: dispatching batch: {} modified, {} created, {} removed",
                    batch.modified.len(),
                    batch.created.len(),
                    batch.removed.len()
                );
                // Read here rather than on the main thread: a checkout or a rebase rewrites
                // hundreds of files, and the UI would freeze for as long as reading them takes.
                // The reading touches nothing; publishing waits for the main thread, which
                // invalidates the offsets the new content makes stale in the same turn.
                let changes = crate::loader::watch::read(&self.files, &batch);
                let signal = AppSignal::FilesChanged(Arc::new(changes));
                if self
                    .app_tx
                    .blocking_send(r3bl_tui::TerminalWindowMainThreadSignal::ApplyAppSignal(
                        signal,
                    ))
                    .is_err()
                {
                    tracing::warn!("watcher: app_tx closed, stopping");
                    return r3bl_tui::Continuation::Stop;
                }
                r3bl_tui::Continuation::Continue
            }
        }
    }
}

impl WatcherWorker {
    /// Re-walk the tree and merge the delta versus the current file list into
    /// `batch`. Called after an inotify overflow to recover dropped events, and after the
    /// ignore rules changed: files git sees but not active in the list become `created` (the
    /// app handler resurrects a `removed` entry or appends a genuinely-new one), and active
    /// entries git no longer sees, gone or now ignored, become `removed`.
    fn reconcile_into(&self, batch: &mut crate::loader::watch::Batch) {
        // A failed walk would read as every file gone.
        let on_disk: HashSet<camino::Utf8PathBuf> = match crate::loader::visible::walk(&self.root) {
            Ok(paths) => paths.into_iter().collect(),
            Err(e) => {
                tracing::warn!("watcher: rescan skipped: {e}");
                return;
            }
        };

        let snapshot = self.files.load();

        // Paths already accounted for by this batch's coalesced events, so the
        // rescan delta doesn't duplicate them.
        let mut seen: HashSet<camino::Utf8PathBuf> = batch
            .created
            .iter()
            .chain(batch.modified.iter())
            .chain(batch.removed.iter())
            .cloned()
            .collect();

        // Active (non-removed) paths currently in the list.
        let active: HashSet<&camino::Utf8PathBuf> = snapshot
            .iter()
            .filter(|f| !f.removed.load(Ordering::Relaxed))
            .map(|f| &f.path)
            .collect();

        // On disk but not active in the list -> created (new or resurrect).
        for path in &on_disk {
            if !active.contains(path) && seen.insert(path.clone()) {
                batch.created.push(path.clone());
            }
        }

        // Active in the list but gone from disk -> removed.
        for file in snapshot.iter() {
            if file.removed.load(Ordering::Relaxed) {
                continue;
            }
            if !on_disk.contains(&file.path) && seen.insert(file.path.clone()) {
                batch.removed.push(file.path.clone());
            }
        }

        tracing::info!(
            "watcher: rescan reconciled {} on-disk files -> {} created, {} removed",
            on_disk.len(),
            batch.created.len(),
            batch.removed.len()
        );
    }
}

/// Whether a path under `.git`, relative to it, can change what the git log
/// windows show: `HEAD`, `refs/**` or `packed-refs`. Deliberately not
/// `objects/**` (written by every commit and many non-history operations, the
/// ref update is the authoritative event) and not `index` (git status rewrites
/// it for its stat cache; nothing the log renders depends on it).
fn is_git_history_trigger(components: camino::Utf8Components<'_>) -> bool {
    let mut comps = components.map(|c| c.as_os_str());
    let Some(first) = comps.next() else {
        return false;
    };
    if first != crate::loader::GIT_DIR {
        return false;
    }
    match comps.next() {
        Some(second) => second == "HEAD" || second == "packed-refs" || second == "refs",
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8Path;
    use notify::EventKind;
    use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};

    #[test]
    fn a_rename_event_removes_the_old_path_and_creates_the_new_one() {
        let name = |mode| EventKind::Modify(ModifyKind::Name(mode));
        assert_eq!(raw_kind(&name(RenameMode::From), 0), Some(RawKind::Removed));
        assert_eq!(raw_kind(&name(RenameMode::To), 0), Some(RawKind::Created));
        let both = name(RenameMode::Both);
        assert_eq!(raw_kind(&both, 0), Some(RawKind::Removed));
        assert_eq!(raw_kind(&both, 1), Some(RawKind::Created));
        // Which side a bare rename event is cannot be told: the path gets read.
        assert_eq!(raw_kind(&name(RenameMode::Any), 0), Some(RawKind::Modified));
    }

    #[test]
    fn other_events_keep_their_kinds() {
        assert_eq!(
            raw_kind(&EventKind::Create(CreateKind::File), 0),
            Some(RawKind::Created)
        );
        assert_eq!(
            raw_kind(&EventKind::Remove(RemoveKind::File), 0),
            Some(RawKind::Removed)
        );
        assert_eq!(
            raw_kind(&EventKind::Modify(ModifyKind::Any), 0),
            Some(RawKind::Modified)
        );
        assert_eq!(
            raw_kind(&EventKind::Access(notify::event::AccessKind::Any), 0),
            None
        );
    }

    #[test]
    fn a_created_directory_stands_for_the_files_git_sees_under_it() {
        let (_tmp, root) = crate::util::test_support::temp_repo();
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        std::fs::create_dir_all(root.join("moved/sub")).unwrap();
        std::fs::write(root.join("moved/a.rs"), "a").unwrap();
        std::fs::write(root.join("moved/sub/b.rs"), "b").unwrap();
        std::fs::write(root.join("moved/out.log"), "noise").unwrap();
        assert_eq!(
            created_files(&root, &root.join("moved")).unwrap(),
            [root.join("moved/a.rs"), root.join("moved/sub/b.rs")]
        );
    }

    #[test]
    fn the_git_history_trigger_is_checked_before_the_filter() {
        // The filter drops these, so only the order of the two checks in the dispatch loop
        // keeps a ref update reloading the git log instead of dropping it.
        let (_tmp, root) = crate::util::test_support::temp_repo();
        let mut filter = crate::loader::visible::Filter::open(&root).unwrap();
        for path in [".git/HEAD", ".git/refs/heads/main", ".git/packed-refs"] {
            let rel = Utf8Path::new(path);
            assert!(is_git_history_trigger(rel.components()), "{path}");
            assert!(!filter.keeps(rel, false), "{path}");
        }
    }

    #[test]
    fn git_history_trigger_matches_head_refs_and_packed_refs() {
        for path in [".git/refs", ".git/refs/heads/main", ".git/packed-refs"] {
            let rel = camino::Utf8PathBuf::from(path);
            assert!(
                is_git_history_trigger(rel.components()),
                "expected trigger: {path}"
            );
        }
        for path in [
            ".git",
            ".git/config",
            ".git/objects/ab/cdef",
            ".git/logs/HEAD",
            ".git/index",
            ".git/refs.lock",
            "src/main.rs",
        ] {
            let rel = camino::Utf8PathBuf::from(path);
            assert!(
                !is_git_history_trigger(rel.components()),
                "expected no trigger: {path}"
            );
        }
    }
}
