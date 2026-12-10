use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiffKind {
    FileHeader,
    File,
    Hunk,
    Add,
    Del,
    Context,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DiffFile {
    pub path: String,
    pub status: FileStatus,
    /// Its slice of the diff lines, the `diff --git` line first.
    pub lines: std::ops::Range<usize>,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct CommitChanges {
    pub lines: Vec<DiffLine>,
    pub files: Vec<DiffFile>,
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub id: [u8; 20],
    pub summary: String,
    /// The commit's own time at its own offset, as the log pane spells it. Formatted
    /// once here because the pane draws every visible row again on every frame.
    pub date: String,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum RefKind {
    Branch,
    RemoteBranch,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitRef {
    pub kind: RefKind,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct LogHistory {
    pub entries: Vec<LogEntry>,
    pub truncated: bool,
    pub refs: HashMap<[u8; 20], Vec<GitRef>>,
    /// The commit HEAD points at, wherever the walk started, so a log of a branch still
    /// marks where the worktree sits. `None` on an unborn HEAD.
    pub head: Option<[u8; 20]>,
}

/// The most commits a history index reads: a log window lists a handful, and the whole
/// history is only walked when a `/` filter needs to look past them.
pub const MAX_LOG_ENTRIES: usize = 10_000;

const COMMIT_TYPES: &[&str] = &[
    "feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci", "chore", "revert",
];

pub fn commit_type_prefix(summary: &str) -> Option<(&'static str, usize)> {
    let colon = summary.find(':')?;
    let head = &summary[..colon];
    if head.contains(' ') {
        return None;
    }
    let head = head.strip_suffix('!').unwrap_or(head);
    if let Some(open) = head.find('(') {
        if !head.ends_with(')') {
            return None;
        }
        let ty = head.get(..open)?;
        let ty = COMMIT_TYPES.iter().find(|candidate| **candidate == ty)?;
        Some((ty, colon))
    } else {
        let ty = COMMIT_TYPES.iter().find(|candidate| **candidate == head)?;
        Some((ty, colon))
    }
}

/// Classifies each line of a unified diff. `---` and `+++` are file lines only until the
/// first `@@` of a file: inside a hunk a line starting with `-` or `+` is a removed or
/// added line, even when its content makes it read `--- x` or `+++ x`. A `diff --git`
/// line starts the next file; a `Binary file` line is one of the file it stands in.
pub fn classify_diff(text: &str) -> Vec<DiffLine> {
    let mut in_hunk = false;
    text.lines()
        .map(|line| {
            let kind = if line.starts_with("diff --git ") {
                in_hunk = false;
                DiffKind::FileHeader
            } else if line.starts_with("@@") {
                in_hunk = true;
                DiffKind::Hunk
            } else if !in_hunk && (line.starts_with("+++") || line.starts_with("---")) {
                DiffKind::File
            } else if line.starts_with('+') {
                DiffKind::Add
            } else if line.starts_with('-') {
                DiffKind::Del
            } else {
                DiffKind::Context
            };
            DiffLine {
                kind,
                text: line.to_string(),
            }
        })
        .collect()
}

pub fn load_log(
    repo: &gix::ThreadSafeRepository,
    branch: Option<&str>,
    limit: usize,
) -> Result<LogHistory, String> {
    let head = head_commit_id(repo);
    let repo = repo.to_thread_local();
    let commit = match branch {
        Some(name) => repo
            .rev_parse_single(name)
            .map_err(|e| format!("resolve {name}: {e}"))?
            .object()
            .map_err(|e| format!("read {name}: {e}"))?
            .peel_to_commit()
            .map_err(|e| format!("peel {name}: {e}"))?,
        None => {
            if let Ok(head) = repo.head()
                && head.is_unborn()
            {
                return Ok(LogHistory {
                    entries: Vec::new(),
                    truncated: false,
                    refs: HashMap::new(),
                    head: None,
                });
            }
            repo.head_commit()
                .map_err(|e| format!("resolve HEAD: {e}"))?
        }
    };
    let walk = commit
        .ancestors()
        .first_parent_only()
        .all()
        .map_err(|e| format!("revision walk: {e}"))?;

    let mut entries = Vec::new();
    let mut truncated = false;
    for info in walk {
        if entries.len() == limit {
            truncated = true;
            break;
        }
        let info = info.map_err(|e| format!("revision walk: {e}"))?;
        let commit = info
            .object()
            .map_err(|e| format!("read commit {}: {e}", info.id))?;
        let time = commit
            .committer()
            .ok()
            .and_then(|sig| sig.time().ok())
            .unwrap_or_default();
        let first_line = first_message_line(commit.message_raw_sloppy());
        let mut id = [0u8; 20];
        id.copy_from_slice(info.id.as_bytes());
        entries.push(LogEntry {
            id,
            summary: String::from_utf8_lossy(first_line).into_owned(),
            date: crate::util::time::format_log_time(time.seconds, time.offset),
        });
    }
    let refs = collect_refs(&repo)?;
    Ok(LogHistory {
        entries,
        truncated,
        refs,
        head,
    })
}

fn classify_ref_name(bytes: &[u8]) -> Option<(RefKind, String)> {
    if bytes == b"HEAD" {
        return None;
    }
    if let Some(short) = bytes.strip_prefix(b"refs/heads/".as_slice()) {
        return Some((RefKind::Branch, String::from_utf8_lossy(short).into_owned()));
    }
    if let Some(short) = bytes.strip_prefix(b"refs/remotes/".as_slice()) {
        return Some((
            RefKind::RemoteBranch,
            String::from_utf8_lossy(short).into_owned(),
        ));
    }
    if let Some(short) = bytes.strip_prefix(b"refs/tags/".as_slice()) {
        return Some((RefKind::Tag, String::from_utf8_lossy(short).into_owned()));
    }
    None
}

/// Calls `visit` with every branch, remote branch and tag, in the repository's order.
fn each_ref(
    repo: &gix::Repository,
    mut visit: impl FnMut(GitRef, &mut gix::Reference<'_>),
) -> Result<(), String> {
    let platform = repo
        .references()
        .map_err(|e| format!("list references: {e}"))?;
    let iter = platform
        .all()
        .map_err(|e| format!("list references: {e}"))?;
    for reference in iter {
        let mut reference = reference.map_err(|e| format!("read reference: {e}"))?;
        if let Some((kind, name)) = classify_ref_name(reference.name().as_bstr()) {
            visit(GitRef { kind, name }, &mut reference);
        }
    }
    Ok(())
}

fn collect_refs(repo: &gix::Repository) -> Result<HashMap<[u8; 20], Vec<GitRef>>, String> {
    let mut refs: HashMap<[u8; 20], Vec<GitRef>> = HashMap::new();
    each_ref(repo, |git_ref, reference| {
        // A dangling symref (a stale origin/HEAD) must not fail the whole log.
        let Ok(id) = reference.peel_to_id() else {
            return;
        };
        if let Ok(id20) = <[u8; 20]>::try_from(id.as_bytes()) {
            refs.entry(id20).or_default().push(git_ref);
        }
    })?;
    for list in refs.values_mut() {
        list.sort();
    }
    Ok(refs)
}

pub fn load_refs(repo: &gix::ThreadSafeRepository) -> Result<Vec<GitRef>, String> {
    let mut refs = Vec::new();
    each_ref(&repo.to_thread_local(), |git_ref, _| refs.push(git_ref))?;
    refs.sort();
    Ok(refs)
}

/// Full hex id of the commit HEAD points at; `None` on an unborn branch.
pub fn head_id(repo: &gix::ThreadSafeRepository) -> Option<String> {
    repo.to_thread_local()
        .head_id()
        .ok()
        .map(|id| id.to_string())
}

/// The commit HEAD points at, wherever a walk starts; `None` on an unborn branch.
pub fn head_commit_id(repo: &gix::ThreadSafeRepository) -> Option<[u8; 20]> {
    let repo = repo.to_thread_local();
    let id = repo.head_id().ok()?;
    <[u8; 20]>::try_from(id.as_bytes()).ok()
}

/// The branch HEAD is on, by its short name; `None` when HEAD is detached, when it points
/// at something that is not a branch, or when the branch has no commit yet.
pub fn head_branch(repo: &gix::ThreadSafeRepository) -> Option<String> {
    let repo = repo.to_thread_local();
    let head = repo.head().ok()?;
    if head.is_unborn() {
        return None;
    }
    match head
        .referent_name()
        .and_then(|name| classify_ref_name(name.as_bstr()))
    {
        Some((RefKind::Branch, name)) => Some(name),
        _ => None,
    }
}

/// `<short hash> <title>` of the commits reachable from `to` and not from `from`,
/// newest first, at most `cap`. Shells out to `git`; empty on any failure.
pub fn log_oneline(root: &camino::Utf8Path, from: &str, to: &str, cap: usize) -> Vec<String> {
    let range = format!("{from}..{to}");
    git_output(
        root,
        &["log", "--format=%h %s", "-n", &cap.to_string(), &range],
    )
    .map(|out| out.lines().map(str::to_string).collect())
    .unwrap_or_default()
}

pub(crate) fn git_output(root: &camino::Utf8Path, args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {}: {}", args.join(" "), stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn has_head(root: &camino::Utf8Path) -> bool {
    git_output(root, &["rev-parse", "--verify", "HEAD"]).is_ok()
}

/// `git status --short`, untracked files included. Empty means a clean working tree.
pub fn status_short(root: &camino::Utf8Path) -> Result<String, String> {
    git_output(root, &["status", "--short", "--untracked-files=all"])
}

/// Where a commit turn starts. The turn may switch branches and commit on any of them, so
/// its commits are those that no branch and not HEAD held when it started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnStart {
    /// The branch HEAD is on; `None` when it is detached.
    pub branch: Option<String>,
    /// HEAD and the tip of every local branch, sorted.
    pub tips: Vec<String>,
}

/// The start of a commit turn whose HEAD is `head`.
pub fn turn_start(root: &camino::Utf8Path, head: Option<&str>) -> TurnStart {
    let mut tips: Vec<String> = match git_output(
        root,
        &["for-each-ref", "--format=%(objectname)", "refs/heads"],
    ) {
        Ok(listed) => listed.lines().map(str::to_string).collect(),
        Err(e) => {
            tracing::warn!("cannot list the branch tips before the turn: {e}");
            Vec::new()
        }
    };
    tips.extend(head.map(str::to_string));
    tips.sort();
    tips.dedup();
    TurnStart {
        branch: current_branch(root),
        tips,
    }
}

/// The branch HEAD is on, unborn included; `None` when it is detached.
pub fn current_branch(root: &camino::Utf8Path) -> Option<String> {
    git_output(root, &["symbolic-ref", "-q", "--short", "HEAD"])
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// The commits a turn that started at `start` made, oldest first: those reachable from a
/// local branch or from `head` (HEAD now) and from none of the starting tips. An amend's
/// new commit is one of them; a branch's older commits never are. A listing that fails
/// falls back to `head` when it is new, so a commit that exists is never lost.
pub fn commits_made(root: &camino::Utf8Path, start: &TurnStart, head: Option<&str>) -> Vec<String> {
    let Some(head) = head else {
        return Vec::new();
    };
    let mut args = vec!["rev-list", "--reverse", "--branches", head, "--not"];
    args.extend(start.tips.iter().map(String::as_str));
    match git_output(root, &args) {
        Ok(listed) => listed.lines().map(str::to_string).collect(),
        Err(e) => {
            tracing::warn!("cannot list the commits of the turn: {e}");
            match start.tips.iter().any(|tip| tip == head) {
                true => Vec::new(),
                false => vec![head.to_string()],
            }
        }
    }
}

/// `<short id> <subject>` of each of `ids`, in their order.
pub fn oneline_of(root: &camino::Utf8Path, ids: &[String]) -> Vec<String> {
    if ids.is_empty() {
        return Vec::new();
    }
    let mut args = vec!["log", "--no-walk=unsorted", "--format=%h %s"];
    args.extend(ids.iter().map(String::as_str));
    git_output(root, &args)
        .map(|out| out.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// Whether a remote-tracking branch holds `commit`: amending it would make the local branch
/// diverge from what was pushed.
pub fn is_pushed(root: &camino::Utf8Path, commit: &str) -> Result<bool, String> {
    git_output(root, &["branch", "-r", "--contains", commit]).map(|out| !out.trim().is_empty())
}

/// Repository-relative paths added, copied, modified or renamed from `before` to `after`.
pub fn files_changed_between(
    root: &camino::Utf8Path,
    before: &str,
    after: &str,
) -> Result<Vec<camino::Utf8PathBuf>, String> {
    let listed = git_output(
        root,
        &[
            "diff",
            "-z",
            "--name-only",
            "--diff-filter=ACMR",
            before,
            after,
        ],
    )?;
    Ok(nul_separated(&listed))
}

/// Paths changed since HEAD, untracked included; without a commit, the staged ones.
pub fn working_tree_changes(root: &camino::Utf8Path) -> Result<Vec<camino::Utf8PathBuf>, String> {
    let mut paths: Vec<camino::Utf8PathBuf> = Vec::new();
    if has_head(root) {
        let tracked = git_output(
            root,
            &["diff", "-z", "--name-only", "--diff-filter=d", "HEAD"],
        )?;
        paths.extend(nul_separated(&tracked));
    } else {
        let staged = git_output(root, &["ls-files", "-z", "--cached"])?;
        paths.extend(
            nul_separated(&staged)
                .into_iter()
                .filter(|path| root.join(path).is_file()),
        );
    }
    let untracked = git_output(root, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    paths.extend(nul_separated(&untracked));
    Ok(paths)
}

/// Files under a repository-relative directory (the root when empty), tracked or untracked,
/// ignored ones left out.
pub fn files_under(
    root: &camino::Utf8Path,
    directory: &camino::Utf8Path,
) -> Result<Vec<camino::Utf8PathBuf>, String> {
    // Literal, so that a directory whose name holds glob characters is not read as a pattern.
    let pathspec = if directory.as_str().is_empty() {
        ".".to_string()
    } else {
        format!(":(literal){directory}")
    };
    let listed = git_output(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            pathspec.as_str(),
        ],
    )?;
    Ok(nul_separated(&listed)
        .into_iter()
        .filter(|path| root.join(path).is_file())
        .collect())
}

/// The paths of a `-z` listing: git leaves them unquoted there, whatever their bytes.
fn nul_separated(listed: &str) -> Vec<camino::Utf8PathBuf> {
    listed
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(camino::Utf8PathBuf::from)
        .collect()
}

/// Stages every change and folds it into HEAD, keeping its message.
pub fn amend_all(root: &camino::Utf8Path) -> Result<(), String> {
    git_output(root, &["add", "-A"])?;
    git_output(root, &["commit", "--amend", "--no-edit", "--allow-empty"]).map(|_| ())
}

/// Hard-resets tracked files and removes untracked ones. Ignored files are kept.
/// Works on a repository without commits, where there is nothing to reset.
pub fn discard_worktree(root: &camino::Utf8Path) -> Result<(), String> {
    if has_head(root) {
        git_output(root, &["reset", "--hard", "HEAD"])?;
    }
    git_output(root, &["clean", "-fd"]).map(|_| ())
}

/// What the worktree looks like from outside: whether it has uncommitted changes, and
/// whether HEAD sits on a commit with no branch over it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RepoStatus {
    /// Untracked files do not count, matching `gix::Repository::is_dirty`'s definition.
    pub dirty: bool,
    pub detached: bool,
    /// Whether `git status --short` has anything in it, untracked files included: the
    /// question that decides whether the worktree may be moved under the user's feet.
    pub changes: bool,
}

/// The worktree's status. `dirty` and `detached` come from gix, so a detach made in a
/// terminal counts too; `clean` is git's own answer about untracked files as well.
pub fn repo_status(root: &camino::Utf8Path) -> Result<RepoStatus, String> {
    // The repository is opened here rather than taken from the one the UI keeps, because
    // this is asked right after the worktree moved and must not answer with what it was.
    let repo = gix::ThreadSafeRepository::open(root.as_std_path())
        .map_err(|e| format!("open repository: {e}"))?;
    let repo = repo.to_thread_local();
    Ok(RepoStatus {
        dirty: repo.is_dirty().map_err(|e| format!("check status: {e}"))?,
        detached: repo
            .head()
            .map_err(|e| format!("read HEAD: {e}"))?
            .is_detached(),
        changes: !status_short(root)?.is_empty(),
    })
}

/// The remote and the branch on it that `branch` pushes to, from `branch.<b>.remote` and
/// `branch.<b>.merge`. `None` when the branch has no upstream to push to.
pub fn push_target(
    root: &camino::Utf8Path,
    branch: &str,
) -> Result<Option<(String, String)>, String> {
    let Some(remote) = git_config(root, &format!("branch.{branch}.remote"))? else {
        return Ok(None);
    };
    let Some(merge) = git_config(root, &format!("branch.{branch}.merge"))? else {
        return Ok(None);
    };
    let Some(name) = merge.strip_prefix("refs/heads/") else {
        return Ok(None);
    };
    Ok(Some((remote, name.to_string())))
}

/// One `git config` key's value; `None` when it is not set, which `git config` reports by
/// exiting 1 rather than by failing.
fn git_config(root: &camino::Utf8Path, key: &str) -> Result<Option<String>, String> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(["config", "--get", key])
        .output()
        .map_err(|e| format!("git config: {e}"))?;
    match output.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        )),
        Some(1) => Ok(None),
        other => Err(format!("git config {key}: exit {other:?}")),
    }
}

/// The short id a commit is spelled with in a label.
pub fn short_id(id: &[u8; 20]) -> String {
    hex::encode(&id[..4])
}

/// Whether HEAD points at a commit with no branch over it, read from the worktree's own
/// HEAD rather than from the handle the UI opened, which answers with what HEAD was.
pub fn head_is_detached(root: &camino::Utf8Path) -> Result<bool, String> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(["symbolic-ref", "--quiet", "HEAD"])
        .output()
        .map_err(|e| format!("git symbolic-ref: {e}"))?;
    match output.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        other => Err(format!("git symbolic-ref HEAD: exit {other:?}")),
    }
}

/// Checks out `sha` with no branch over it, keeping the worktree's changes.
pub fn detach(root: &camino::Utf8Path, sha: &str) -> Result<(), String> {
    git_output(root, &["switch", "--detach", sha]).map(|_| ())
}

/// Checks out `branch` by name.
pub fn switch_to(root: &camino::Utf8Path, branch: &str) -> Result<(), String> {
    git_output(root, &["switch", branch]).map(|_| ())
}

/// Whether git ignores `path`, which need not exist yet.
pub fn is_ignored(root: &camino::Utf8Path, path: &str) -> Result<bool, String> {
    let code = std::process::Command::new("git")
        .current_dir(root)
        .args(["check-ignore", "-q", "--", path])
        .output()
        .map_err(|e| format!("git check-ignore: {e}"))?;
    match code.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        other => Err(format!("git check-ignore: exit {other:?}")),
    }
}

/// Whether `commit` is already in `branch`'s history.
pub fn is_ancestor(root: &camino::Utf8Path, commit: &str, branch: &str) -> Result<bool, String> {
    let code = std::process::Command::new("git")
        .current_dir(root)
        .args(["merge-base", "--is-ancestor", commit, branch])
        .output()
        .map_err(|e| format!("git merge-base: {e}"))?;
    match code.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        other => Err(format!("git merge-base --is-ancestor: exit {other:?}")),
    }
}

/// A commit's author or committer: who, and when at the time's own offset. The date is
/// formatted here because a header is repainted on every frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub date: String,
    /// The raw seconds and offset, which is what tells two times apart.
    pub when: (i64, i32),
}

/// What a commit's header holds: its ids, who made it, and its full message.
#[derive(Clone, Debug)]
pub struct CommitHeader {
    pub id: [u8; 20],
    pub author: Signature,
    pub committer: Signature,
    pub message: String,
}

fn signature(sig: gix::actor::SignatureRef<'_>) -> Signature {
    let time = sig.time().unwrap_or_default();
    Signature {
        name: String::from_utf8_lossy(sig.name.as_ref()).into_owned(),
        email: String::from_utf8_lossy(sig.email.as_ref()).into_owned(),
        date: crate::util::time::format_log_time(time.seconds, time.offset),
        when: (time.seconds, time.offset),
    }
}

/// A commit message cut into the parts the header shows apart: its summary line, the body
/// under it, and the trailer block at the end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitMessage {
    pub summary: String,
    /// The body, with the trailer block taken off its end.
    pub body: String,
    /// `Signed-off-by: …` and friends, in the order they stand.
    pub trailers: Vec<(String, String)>,
}

/// Splits a raw commit message. The trailer block is its last paragraph, and only when
/// every line of that paragraph is a `Token: value` pair, so a body that happens to end in
/// a sentence with a colon in it stays part of the body.
pub fn split_message(message: &str) -> CommitMessage {
    let (summary, rest) = match message.split_once('\n') {
        Some((first, rest)) => (first.trim_end_matches('\r'), rest),
        None => (message.trim_end_matches('\r'), ""),
    };
    let rest = rest.trim_end();
    let cut = trailer_block_start(rest);
    let (body, trailer_text) = rest.split_at(cut);
    CommitMessage {
        summary: summary.to_string(),
        body: body.trim_end().trim_start_matches(['\n', '\r']).to_string(),
        trailers: trailer_text.lines().filter_map(trailer).collect(),
    }
}

/// Where the trailer block of `rest` starts: the first byte of its last paragraph, when
/// every line of that paragraph is a trailer. `rest.len()` when there is none.
fn trailer_block_start(rest: &str) -> usize {
    let mut paragraph_start = rest.len();
    let mut cursor = rest.len();
    while cursor > 0 {
        let line_start = rest[..cursor].rfind('\n').map_or(0, |i| i + 1);
        let line = rest[line_start..cursor].trim_end_matches('\r');
        if line.trim().is_empty() {
            return paragraph_start;
        }
        if trailer(line).is_none() {
            return rest.len();
        }
        paragraph_start = line_start;
        if line_start == 0 {
            return 0;
        }
        // Step onto the newline that ends this line, so the search finds the one before it.
        cursor = line_start - 1;
    }
    paragraph_start
}

/// One `Token: value` trailer line, or `None` when the line is not one: the token is
/// letters, digits and dashes, and a colon and a space come right after it — the space is
/// what keeps a bare URL, whose `//` follows the colon, from reading as a trailer.
fn trailer(line: &str) -> Option<(String, String)> {
    let (token, value) = line.split_once(": ")?;
    if token.is_empty() || !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    Some((token.to_string(), value.trim().to_string()))
}

/// Everything above a commit's diff: who made it, and its message whole.
pub fn load_commit_header(
    repo: &gix::ThreadSafeRepository,
    id: [u8; 20],
) -> Result<CommitHeader, String> {
    let repo = repo.to_thread_local();
    let commit = repo
        .find_commit(gix::ObjectId::from(id))
        .map_err(|e| format!("find commit: {e}"))?;
    Ok(CommitHeader {
        id,
        author: signature(commit.author().map_err(|e| format!("read author: {e}"))?),
        committer: signature(
            commit
                .committer()
                .map_err(|e| format!("read committer: {e}"))?,
        ),
        message: String::from_utf8_lossy(commit.message_raw_sloppy()).into_owned(),
    })
}

/// The unified diff of commit `id` against its first parent, or against an empty tree for
/// a root commit, cut into the files it touches. The files come from the tree diff, not
/// from the text: a path holding ` b/` would split a `diff --git` line wrongly. The files
/// come in path order, compared byte by byte like `git diff`, not in the breadth-first order
/// of gix's tree walk, which lists a tree's own files before its subdirectories.
pub fn load_commit_diff(
    repo: &gix::ThreadSafeRepository,
    id: [u8; 20],
) -> Result<CommitChanges, String> {
    let repo = repo.to_thread_local();
    let commit = repo
        .find_commit(gix::ObjectId::from(id))
        .map_err(|e| format!("find commit: {e}"))?;

    let parent_tree = match commit.parent_ids().next() {
        Some(parent_id) => {
            let parent = repo
                .find_commit(parent_id)
                .map_err(|e| format!("parent tree: {e}"))?;
            parent.tree().map_err(|e| format!("parent tree: {e}"))?
        }
        None => repo.empty_tree(),
    };
    let tree = commit.tree().map_err(|e| format!("commit tree: {e}"))?;

    let mut options = gix::diff::Options::default();
    options.track_rewrites(None);
    let mut changes = repo
        .diff_tree_to_tree(Some(&parent_tree), Some(&tree), Some(options))
        .map_err(|e| format!("tree diff: {e}"))?;
    changes.sort_by(|a, b| a.location().cmp(b.location()));
    let algorithm = repo
        .diff_algorithm()
        .map_err(|e| format!("diff algorithm: {e}"))?;

    let mut out = CommitChanges::default();
    for change in changes {
        let (location, old, new) = match change {
            gix::object::tree::diff::ChangeDetached::Modification {
                location,
                previous_entry_mode,
                previous_id,
                entry_mode,
                id,
                ..
            } => (
                location,
                (previous_entry_mode, Some(previous_id)),
                (entry_mode, Some(id)),
            ),
            gix::object::tree::diff::ChangeDetached::Addition {
                location,
                entry_mode,
                id,
                ..
            } => (location, (entry_mode, None), (entry_mode, Some(id))),
            gix::object::tree::diff::ChangeDetached::Deletion {
                location,
                entry_mode,
                id,
                ..
            } => (location, (entry_mode, Some(id)), (entry_mode, None)),
            gix::object::tree::diff::ChangeDetached::Rewrite {
                location,
                source_entry_mode,
                source_id,
                entry_mode,
                id,
                ..
            } => (
                location,
                (source_entry_mode, Some(source_id)),
                (entry_mode, Some(id)),
            ),
        };
        let Some(sides) = Sides::read(&repo, old, new)? else {
            continue;
        };
        let path = String::from_utf8_lossy(&location).into_owned();
        let mut text = String::new();
        let binary = file_diff(algorithm, &path, &sides, &mut text)?;
        let start = out.lines.len();
        out.lines.extend(classify_diff(&text));
        let own = &out.lines[start..];
        out.files.push(DiffFile {
            path,
            status: sides.status(),
            lines: start..out.lines.len(),
            added: own.iter().filter(|line| line.kind == DiffKind::Add).count(),
            removed: own.iter().filter(|line| line.kind == DiffKind::Del).count(),
            binary,
        });
    }
    Ok(out)
}

struct Side {
    id: gix::ObjectId,
    data: Vec<u8>,
    /// The data is the `Subproject commit` text made up for a submodule, not an object
    /// whose size means anything.
    gitlink: bool,
}

impl Side {
    fn size(&self) -> String {
        if self.gitlink {
            "submodule".to_string()
        } else {
            format_size(self.data.len())
        }
    }
}

enum Sides {
    Added(Side),
    Deleted(Side),
    Modified(Side, Side),
}

impl Sides {
    /// A file turned into a symlink or a gitlink stays one modification.
    fn read(
        repo: &gix::Repository,
        old: (gix::objs::tree::EntryMode, Option<gix::ObjectId>),
        new: (gix::objs::tree::EntryMode, Option<gix::ObjectId>),
    ) -> Result<Option<Self>, String> {
        let side = |(mode, id): (gix::objs::tree::EntryMode, Option<gix::ObjectId>)| -> Result<Option<Side>, String> {
            use gix::objs::tree::EntryKind;
            let Some(id) = id else {
                return Ok(None);
            };
            match mode.kind() {
                EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => {
                    Ok(Some(Side {
                        id,
                        data: blob_data(repo, id)?,
                        gitlink: false,
                    }))
                }
                EntryKind::Commit => Ok(Some(Side {
                    id,
                    data: format!("Subproject commit {id}\n").into_bytes(),
                    gitlink: true,
                })),
                EntryKind::Tree => Ok(None),
            }
        };
        Ok(match (side(old)?, side(new)?) {
            (None, None) => None,
            (None, Some(new)) => Some(Self::Added(new)),
            (Some(old), None) => Some(Self::Deleted(old)),
            (Some(old), Some(new)) => Some(Self::Modified(old, new)),
        })
    }

    fn status(&self) -> FileStatus {
        match self {
            Self::Added(_) => FileStatus::Added,
            Self::Deleted(_) => FileStatus::Deleted,
            Self::Modified(..) => FileStatus::Modified,
        }
    }

    fn before(&self) -> Option<&Side> {
        match self {
            Self::Added(_) => None,
            Self::Deleted(old) | Self::Modified(old, _) => Some(old),
        }
    }

    fn after(&self) -> Option<&Side> {
        match self {
            Self::Deleted(_) => None,
            Self::Added(new) | Self::Modified(_, new) => Some(new),
        }
    }
}

fn first_message_line(message: &[u8]) -> &[u8] {
    message.split(|&b| b == b'\n').next().unwrap_or(b"")
}

fn file_diff(
    algorithm: gix::diff::blob::Algorithm,
    path: &str,
    sides: &Sides,
    out: &mut String,
) -> Result<bool, String> {
    let empty = Vec::new();
    let old_data = sides.before().map_or(&empty, |side| &side.data);
    let new_data = sides.after().map_or(&empty, |side| &side.data);

    let old_label = match sides {
        Sides::Added(_) => "/dev/null".to_string(),
        _ => format!("a/{path}"),
    };
    let new_label = match sides {
        Sides::Deleted(_) => "/dev/null".to_string(),
        _ => format!("b/{path}"),
    };
    out.push_str(&format!("diff --git a/{path} b/{path}\n"));
    out.push_str(&format!("--- {old_label}\n"));
    out.push_str(&format!("+++ {new_label}\n"));

    let binary = old_data.contains(&0)
        || new_data.contains(&0)
        || std::str::from_utf8(old_data).is_err()
        || std::str::from_utf8(new_data).is_err();
    if binary {
        out.push_str(&binary_line(sides));
        out.push('\n');
        return Ok(true);
    }

    let input = gix::diff::blob::InternedInput::new(old_data.as_slice(), new_data.as_slice());
    let diff = gix::diff::blob::diff_with_slider_heuristics(algorithm, &input);
    let unified = gix::diff::blob::UnifiedDiff::new(
        &diff,
        &input,
        gix::diff::blob::unified_diff::ConsumeBinaryHunk::new(String::new(), "\n"),
        gix::diff::blob::unified_diff::ContextSize::default(),
    );
    let hunks = unified.consume().map_err(|e| format!("render diff: {e}"))?;
    out.push_str(&hunks);
    Ok(false)
}

fn binary_line(sides: &Sides) -> String {
    let short = |id: gix::ObjectId| id.to_hex_with_len(7).to_string();
    match sides {
        Sides::Modified(old, new) => format!(
            "Binary files differ: {} -> {} ({} -> {})",
            short(old.id),
            short(new.id),
            old.size(),
            new.size()
        ),
        Sides::Added(new) => format!("Binary file (new) {} ({})", short(new.id), new.size()),
        Sides::Deleted(old) => {
            format!("Binary file (deleted) {} ({})", short(old.id), old.size())
        }
    }
}

fn format_size(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    let size = bytes as f64;
    if size < KIB {
        format!("{bytes} B")
    } else if (size / KIB * 10.0).round() < KIB * 10.0 {
        // Rounded to a tenth first, so 1023.97 KiB reads as 1.0 MiB, not 1024.0 KiB.
        format!("{:.1} KiB", size / KIB)
    } else {
        format!("{:.1} MiB", size / (KIB * KIB))
    }
}

fn blob_data(repo: &gix::Repository, id: gix::ObjectId) -> Result<Vec<u8>, String> {
    Ok(repo
        .find_object(id)
        .map_err(|e| format!("find object {id}: {e}"))?
        .try_into_blob()
        .map_err(|e| format!("load blob {id}: {e}"))?
        .detach()
        .data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support::commit;
    use crate::util::test_support::git;
    use crate::util::test_support::temp_repo;

    #[test]
    fn classify_diff_assigns_kinds_by_prefix() {
        let lines = classify_diff(
            "diff --git a/src/lib.rs b/src/lib.rs\n\
             --- a/src/lib.rs\n\
             +++ b/src/lib.rs\n\
             @@ -1,3 +1,4 @@\n\
             \x20context line\n\
             -removed line\n\
             +added line\n\
             \\ No newline at end of file\n",
        );
        let kinds: Vec<DiffKind> = lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DiffKind::FileHeader,
                DiffKind::File,
                DiffKind::File,
                DiffKind::Hunk,
                DiffKind::Context,
                DiffKind::Del,
                DiffKind::Add,
                DiffKind::Context,
            ]
        );
        assert_eq!(lines[0].text, "diff --git a/src/lib.rs b/src/lib.rs");
        assert_eq!(lines[5].text, "-removed line");
    }

    #[test]
    fn classify_diff_reads_dashes_and_pluses_inside_a_hunk_as_changes() {
        let lines = classify_diff(
            "diff --git a/q.sql b/q.sql\n\
             --- a/q.sql\n\
             +++ b/q.sql\n\
             @@ -1,2 +1,2 @@\n\
             --- comment\n\
             +++ x\n\
             \x20context\n",
        );
        let kinds: Vec<DiffKind> = lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DiffKind::FileHeader,
                DiffKind::File,
                DiffKind::File,
                DiffKind::Hunk,
                DiffKind::Del,
                DiffKind::Add,
                DiffKind::Context,
            ]
        );
    }

    #[test]
    fn classify_diff_gives_every_file_of_a_diff_its_own_header() {
        let lines = classify_diff(
            "diff --git a/a b/a\n\
             --- a/a\n\
             +++ b/a\n\
             @@ -1 +1 @@\n\
             -old\n\
             +new\n\
             diff --git a/b b/b\n\
             --- a/b\n\
             +++ b/b\n\
             @@ -1 +1 @@\n\
             --- old\n\
             +new\n",
        );
        let kinds: Vec<DiffKind> = lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DiffKind::FileHeader,
                DiffKind::File,
                DiffKind::File,
                DiffKind::Hunk,
                DiffKind::Del,
                DiffKind::Add,
                DiffKind::FileHeader,
                DiffKind::File,
                DiffKind::File,
                DiffKind::Hunk,
                DiffKind::Del,
                DiffKind::Add,
            ]
        );
    }

    #[test]
    fn format_size_rounds_to_the_unit_it_prints() {
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.0 KiB");
        assert_eq!(format_size(1_048_545), "1.0 MiB");
        assert_eq!(format_size(1024 * 1024), "1.0 MiB");
    }

    #[test]
    fn classify_diff_handles_empty_and_added_files() {
        assert!(classify_diff("").is_empty());
        let lines =
            classify_diff("diff --git a/img.png b/img.png\nBinary file (new) 1234567 (3 B)\n");
        assert_eq!(lines[0].kind, DiffKind::FileHeader);
        assert_eq!(
            lines[1].kind,
            DiffKind::Context,
            "only `diff --git` starts a file"
        );
    }

    #[test]
    fn working_tree_changes_lists_staged_files_of_a_repository_without_commits() {
        let (_tmp, root) = temp_repo();
        std::fs::write(root.join("staged.md"), "a").unwrap();
        std::fs::write(root.join("gone.md"), "b").unwrap();
        std::fs::write(root.join("loose.md"), "c").unwrap();
        git_output(&root, &["add", "staged.md", "gone.md"]).unwrap();
        std::fs::remove_file(root.join("gone.md")).unwrap();
        assert_eq!(
            working_tree_changes(&root).unwrap(),
            [
                camino::Utf8PathBuf::from("staged.md"),
                camino::Utf8PathBuf::from("loose.md")
            ]
        );
    }

    #[test]
    fn discard_worktree_restores_head_and_removes_untracked_but_not_ignored() {
        let (_tmp, root) = temp_repo();
        std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        let head = commit(&root, "a.txt", "one", "init");
        std::fs::write(root.join("a.txt"), "changed").unwrap();
        std::fs::write(root.join("scratch.txt"), "untracked").unwrap();
        std::fs::write(root.join("ignored.txt"), "build output").unwrap();

        discard_worktree(&root).unwrap();

        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "one");
        assert!(!root.join("scratch.txt").exists());
        assert!(root.join("ignored.txt").exists());
        assert_eq!(
            git_output(&root, &["rev-parse", "HEAD"]).unwrap().trim(),
            head
        );
        assert_eq!(status_short(&root).unwrap(), "");
    }

    #[test]
    fn discard_worktree_works_without_any_commit() {
        let (_tmp, root) = temp_repo();
        std::fs::write(root.join("a.txt"), "never committed").unwrap();

        discard_worktree(&root).unwrap();

        assert!(!root.join("a.txt").exists());
        assert_eq!(status_short(&root).unwrap(), "");
    }

    #[test]
    fn discard_worktree_leaves_a_clean_tree_alone() {
        let (_tmp, root) = temp_repo();
        let head = commit(&root, "a.txt", "one", "init");

        discard_worktree(&root).unwrap();

        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "one");
        assert_eq!(
            git_output(&root, &["rev-parse", "HEAD"]).unwrap().trim(),
            head
        );
    }

    #[test]
    fn load_log_walks_this_repository_head() {
        let root = camino::Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let history = load_log(&repo, None, MAX_LOG_ENTRIES).expect("load_log");
        let entries = &history.entries;
        assert!(!entries.is_empty(), "this repo has commits");
        assert!(
            entries.iter().all(|e| !e.summary.is_empty()),
            "every entry has a non-empty summary"
        );
        assert!(entries[0].id != [0u8; 20]);
    }

    #[test]
    fn load_commit_diff_renders_unified_text_for_head() {
        let root = camino::Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let history = load_log(&repo, None, MAX_LOG_ENTRIES).expect("load_log");
        let diff = load_commit_diff(&repo, history.entries[0].id).expect("load_commit_diff");
        let lines = diff.lines;
        if !lines.is_empty() {
            assert_eq!(lines[0].kind, DiffKind::FileHeader);
            assert!(lines[0].text.starts_with("diff --git"));
        }
    }

    /// Each file of a commit gets the lines that are its own and its counts, read from the
    /// change itself: a binary file has no hunks to count, and no line of it starts a file.
    #[test]
    fn load_commit_diff_cuts_the_diff_into_files_with_their_counts() {
        let (_tmp, root) = temp_repo();
        std::fs::write(root.join("gone.txt"), "bye\n").unwrap();
        commit(&root, "a.txt", "one\ntwo\n", "init");
        std::fs::write(root.join("a.txt"), "one\nthree\nfour\n").unwrap();
        std::fs::write(root.join("img.bin"), [0u8, 1, 2]).unwrap();
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        std::fs::create_dir(root.join("x b")).unwrap();
        std::fs::write(root.join("x b/y.txt"), "spaced\n").unwrap();
        std::fs::create_dir(root.join("dir")).unwrap();
        std::fs::write(root.join("dir/z.txt"), "deep\n").unwrap();
        let head = commit(&root, "new.txt", "fresh\n", "change");
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let id: [u8; 20] = gix::ObjectId::from_hex(head.as_bytes())
            .expect("hash")
            .as_bytes()
            .try_into()
            .expect("sha1");
        let diff = load_commit_diff(&repo, id).expect("load_commit_diff");
        assert_eq!(
            summary(&diff),
            [
                ("a.txt", FileStatus::Modified, 2, 1, false),
                ("dir/z.txt", FileStatus::Added, 1, 0, false),
                ("gone.txt", FileStatus::Deleted, 0, 1, false),
                ("img.bin", FileStatus::Added, 0, 0, true),
                ("new.txt", FileStatus::Added, 1, 0, false),
                ("x b/y.txt", FileStatus::Added, 1, 0, false),
            ]
        );
        let mut next = 0;
        for file in &diff.files {
            assert_eq!(
                file.lines.start, next,
                "{} follows the file before it",
                file.path
            );
            assert_eq!(diff.lines[file.lines.start].kind, DiffKind::FileHeader);
            assert_eq!(
                diff.lines[file.lines.clone()]
                    .iter()
                    .filter(|line| line.kind == DiffKind::FileHeader)
                    .count(),
                1,
                "{} has one header",
                file.path
            );
            next = file.lines.end;
        }
        assert_eq!(next, diff.lines.len(), "the files cover every line");
    }

    fn load_head(root: &camino::Utf8Path) -> CommitChanges {
        let head = git(root, &["rev-parse", "HEAD"]);
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let id: [u8; 20] = gix::ObjectId::from_hex(head.as_bytes())
            .expect("hash")
            .as_bytes()
            .try_into()
            .expect("sha1");
        load_commit_diff(&repo, id).expect("load_commit_diff")
    }

    fn summary(diff: &CommitChanges) -> Vec<(&str, FileStatus, usize, usize, bool)> {
        diff.files
            .iter()
            .map(|file| {
                (
                    file.path.as_str(),
                    file.status,
                    file.added,
                    file.removed,
                    file.binary,
                )
            })
            .collect()
    }

    #[test]
    fn a_symlink_added_is_a_file_holding_its_target() {
        let (_tmp, root) = temp_repo();
        commit(&root, "a.txt", "one\n", "init");
        std::os::unix::fs::symlink("a.txt", root.join("link")).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "link"]);
        let diff = load_head(&root);
        assert_eq!(summary(&diff), [("link", FileStatus::Added, 1, 0, false)]);
        assert!(diff.lines.iter().any(|line| line.text == "+a.txt"));
    }

    #[test]
    fn a_file_turned_into_a_symlink_is_one_modified_file() {
        let (_tmp, root) = temp_repo();
        commit(&root, "a.txt", "one\ntwo\n", "init");
        commit(&root, "b.txt", "keep\n", "second");
        std::fs::remove_file(root.join("a.txt")).unwrap();
        std::os::unix::fs::symlink("b.txt", root.join("a.txt")).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "turn into a link"]);
        let diff = load_head(&root);
        assert_eq!(
            summary(&diff),
            [("a.txt", FileStatus::Modified, 1, 2, false)]
        );
    }

    #[test]
    fn a_gitlink_is_shown_as_the_commit_it_points_at() {
        let (_tmp, root) = temp_repo();
        commit(&root, "a.txt", "one\n", "init");
        let sha = "0123456789abcdef0123456789abcdef01234567";
        git(
            &root,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{sha},sub"),
            ],
        );
        git(&root, &["commit", "-q", "-m", "submodule"]);
        let diff = load_head(&root);
        assert_eq!(summary(&diff), [("sub", FileStatus::Added, 1, 0, false)]);
        assert!(
            diff.lines
                .iter()
                .any(|line| line.text == format!("+Subproject commit {sha}"))
        );
    }

    #[test]
    fn a_gitlink_replaced_by_a_binary_file_has_no_size() {
        let (_tmp, root) = temp_repo();
        commit(&root, "a.txt", "one\n", "init");
        let sha = "0123456789abcdef0123456789abcdef01234567";
        git(
            &root,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{sha},sub"),
            ],
        );
        git(&root, &["commit", "-q", "-m", "submodule"]);
        git(&root, &["rm", "-q", "--cached", "sub"]);
        let data = vec![0u8; 3 * 1024];
        std::fs::write(root.join("sub"), &data).unwrap();
        git(&root, &["add", "sub"]);
        git(&root, &["commit", "-q", "-m", "binary"]);
        let diff = load_head(&root);
        let blob = gix::objs::compute_hash(gix::hash::Kind::Sha1, gix::objs::Kind::Blob, &data)
            .unwrap()
            .to_hex_with_len(7)
            .to_string();
        let file = &diff.files[0];
        assert!(file.binary);
        assert_eq!(
            diff.lines[file.lines.end - 1].text,
            format!("Binary files differ: 0123456 -> {blob} (submodule -> 3.0 KiB)")
        );
    }

    #[test]
    fn a_binary_file_names_its_blobs_and_sizes() {
        let (_tmp, root) = temp_repo();
        std::fs::write(root.join("mod.bin"), [0u8; 10]).unwrap();
        std::fs::write(root.join("gone.bin"), vec![0u8; 2048]).unwrap();
        commit(&root, "a.txt", "one\n", "init");
        std::fs::write(root.join("mod.bin"), vec![0u8; 3 * 1024 * 1024]).unwrap();
        std::fs::write(root.join("new.bin"), vec![0xffu8; 1536]).unwrap();
        std::fs::remove_file(root.join("gone.bin")).unwrap();
        let head = commit(&root, "b.txt", "two\n", "change");
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let id: [u8; 20] = gix::ObjectId::from_hex(head.as_bytes())
            .expect("hash")
            .as_bytes()
            .try_into()
            .expect("sha1");
        let diff = load_commit_diff(&repo, id).expect("load_commit_diff");
        let body = |path: &str| {
            let file = diff.files.iter().find(|file| file.path == path).unwrap();
            assert!(file.binary);
            let last = &diff.lines[file.lines.end - 1];
            assert_eq!(last.kind, DiffKind::Context);
            last.text.clone()
        };
        let blob = |data: &[u8]| {
            gix::objs::compute_hash(gix::hash::Kind::Sha1, gix::objs::Kind::Blob, data)
                .unwrap()
                .to_hex_with_len(7)
                .to_string()
        };
        assert_eq!(
            body("mod.bin"),
            format!(
                "Binary files differ: {} -> {} (10 B -> 3.0 MiB)",
                blob(&[0u8; 10]),
                blob(&vec![0u8; 3 * 1024 * 1024])
            )
        );
        assert_eq!(
            body("new.bin"),
            format!("Binary file (new) {} (1.5 KiB)", blob(&vec![0xffu8; 1536]))
        );
        assert_eq!(
            body("gone.bin"),
            format!("Binary file (deleted) {} (2.0 KiB)", blob(&vec![0u8; 2048]))
        );
    }

    #[test]
    fn load_commit_header_reads_the_signatures_and_the_whole_message() {
        let (_tmp, root) = temp_repo();
        let id = commit(
            &root,
            "a.txt",
            "one",
            "feat: one\n\nBody.\n\nSigned-off-by: test",
        );
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let bytes = hex::decode(&id).expect("hex");
        let id20 = <[u8; 20]>::try_from(bytes.as_slice()).expect("20 bytes");
        let header = load_commit_header(&repo, id20).expect("load_commit_header");

        assert_eq!(header.id, id20);
        assert_eq!(header.author.name, "test");
        assert_eq!(header.author.email, "test@example.com");
        assert_eq!(
            header.author.when, header.committer.when,
            "a commit made and committed at once has one time"
        );
        let split = split_message(&header.message);
        assert_eq!(split.summary, "feat: one");
        assert_eq!(split.body, "Body.");
        assert_eq!(
            split.trailers,
            vec![("Signed-off-by".to_string(), "test".to_string())]
        );
    }

    #[test]
    fn split_message_takes_the_summary_the_body_and_the_trailers_apart() {
        let split = split_message(
            "feat: one\n\nA body line.\nA second one.\n\nSigned-off-by: A\nCo-Authored-By: B\n",
        );
        assert_eq!(split.summary, "feat: one");
        assert_eq!(split.body, "A body line.\nA second one.");
        assert_eq!(
            split.trailers,
            vec![
                ("Signed-off-by".to_string(), "A".to_string()),
                ("Co-Authored-By".to_string(), "B".to_string()),
            ]
        );
    }

    #[test]
    fn split_message_keeps_the_body_whole_when_its_last_paragraph_is_not_all_trailers() {
        let split = split_message("feat: one\n\nBody.\nNote: this is prose\n");
        assert_eq!(split.body, "Body.\nNote: this is prose");
        assert!(split.trailers.is_empty());
    }

    #[test]
    fn split_message_reads_a_summary_only_message() {
        for message in ["feat: one", "feat: one\n", "feat: one\n\n\n"] {
            let split = split_message(message);
            assert_eq!(split.summary, "feat: one", "{message:?}");
            assert_eq!(split.body, "", "{message:?}");
            assert!(split.trailers.is_empty(), "{message:?}");
        }
    }

    #[test]
    fn split_message_keeps_a_body_that_is_only_trailers_out_of_the_body() {
        let split = split_message("feat: one\n\nSigned-off-by: A\n");
        assert_eq!(split.body, "");
        assert_eq!(
            split.trailers,
            vec![("Signed-off-by".to_string(), "A".to_string())]
        );
    }

    /// A URL ends in a colon and two slashes, which a trailer's colon never does on its
    /// own: the link stays in the body instead of being read as a `https` trailer.
    #[test]
    fn split_message_leaves_a_last_paragraph_that_is_a_url_in_the_body() {
        let split = split_message("feat: one\n\nSee the notes.\n\nhttps://example.com/a\n");
        assert_eq!(split.body, "See the notes.\n\nhttps://example.com/a");
        assert!(split.trailers.is_empty(), "{:?}", split.trailers);
    }

    #[test]
    fn commit_type_prefix_parses_conventional_summaries() {
        assert_eq!(commit_type_prefix("feat: add pane"), Some(("feat", 4)));
        assert_eq!(
            commit_type_prefix("feat(tui)!: add pane"),
            Some(("feat", 10))
        );
        assert_eq!(commit_type_prefix("fix(scope): x"), Some(("fix", 10)));
        assert_eq!(commit_type_prefix("chore!: x"), Some(("chore", 6)));
        assert_eq!(commit_type_prefix("weird: x"), None);
        assert_eq!(commit_type_prefix("notatype: x"), None);
        assert_eq!(commit_type_prefix("no colon here"), None);
        assert_eq!(commit_type_prefix("feat (x): y"), None);
        assert_eq!(commit_type_prefix(": empty type"), None);
    }

    #[test]
    fn load_log_decorates_head_with_its_branch_and_reports_no_truncation() {
        let (_tmp, root) = temp_repo();
        let head = commit(&root, "a.txt", "one", "init");
        git_output(&root, &["branch", "-M", "main"]).unwrap();

        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let history = load_log(&repo, None, MAX_LOG_ENTRIES).expect("load_log");
        assert!(!history.truncated);
        assert_eq!(hex::encode(history.entries[0].id), head);
        let head_refs = history.refs.get(&history.entries[0].id).expect("HEAD refs");
        assert!(
            head_refs
                .iter()
                .any(|r| r.kind == RefKind::Branch && r.name == "main")
        );
    }

    #[test]
    fn repo_status_sees_a_dirty_tree_a_detached_head_and_a_clean_one() {
        let (_tmp, root) = temp_repo();
        let status = repo_status(&root).expect("repo_status");
        assert!(!status.dirty);
        assert!(!status.detached);
        assert!(!status.changes);

        commit(&root, "a.txt", "one", "init");
        std::fs::write(root.join("b.txt"), "untracked").unwrap();
        let status = repo_status(&root).expect("repo_status");
        assert!(
            !status.dirty,
            "an untracked file is not a change to a tracked one"
        );
        assert!(status.changes, "but it does stop the worktree being still");

        detach(&root, "HEAD").expect("detach");
        let status = repo_status(&root).expect("repo_status");
        assert!(status.detached);
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        assert_eq!(head_branch(&repo), None);
    }

    #[test]
    fn detach_and_switch_move_head_and_is_ancestor_tells_what_is_in_the_branch() {
        let (_tmp, root) = temp_repo();
        let first = commit(&root, "a.txt", "one", "init");
        git_output(&root, &["branch", "-M", "main"]).unwrap();
        commit(&root, "a.txt", "two", "second");
        detach(&root, &first).expect("detach");
        let orphans = commit(&root, "b.txt", "three", "third");

        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        assert_eq!(
            head_commit_id(&repo).map(hex::encode),
            Some(orphans.clone()),
            "the commit made while detached is where HEAD sits"
        );
        assert!(is_ancestor(&root, &first, "main").expect("is_ancestor"));
        assert!(
            !is_ancestor(&root, &orphans, "main").expect("is_ancestor"),
            "a commit made while detached is not in the branch that was left"
        );

        switch_to(&root, "main").expect("switch_to");
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        assert_eq!(
            head_commit_id(&repo).map(hex::encode),
            Some(commit_id(&root))
        );
    }

    /// `git rev-parse HEAD`, which the test above checks `switch_to` landed on.
    fn commit_id(root: &camino::Utf8Path) -> String {
        git_output(root, &["rev-parse", "HEAD"])
            .expect("rev-parse")
            .trim()
            .to_string()
    }

    /// The status the UI keeps is a snapshot seconds old: the detach keys ask the worktree
    /// itself, or a detach made in a terminal would go unnoticed until the next refresh.
    #[test]
    fn head_is_detached_reads_the_worktree_and_not_the_handle_the_ui_keeps() {
        let (_tmp, root) = temp_repo();
        let first = commit(&root, "a.txt", "one", "init");
        git_output(&root, &["branch", "-M", "main"]).unwrap();
        assert_eq!(head_is_detached(&root), Ok(false));

        detach(&root, &first).expect("detach");
        assert_eq!(head_is_detached(&root), Ok(true));

        switch_to(&root, "main").expect("switch_to");
        assert_eq!(head_is_detached(&root), Ok(false));
    }

    #[test]
    fn head_branch_names_the_branch_head_is_on() {
        let (_tmp, root) = temp_repo();
        let head = commit(&root, "a.txt", "one", "init");
        git_output(&root, &["branch", "-M", "main"]).unwrap();

        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        assert_eq!(head_branch(&repo).as_deref(), Some("main"));
        assert_eq!(head_commit_id(&repo).map(hex::encode), Some(head.clone()));
        // The log of another branch still knows where the worktree sits.
        git_output(&root, &["checkout", "-q", "-b", "topic"]).unwrap();
        assert_eq!(head_branch(&repo).as_deref(), Some("topic"));
    }

    #[test]
    fn head_branch_is_none_on_a_detached_or_an_unborn_head() {
        let (_tmp, root) = temp_repo();
        let head = commit(&root, "a.txt", "one", "init");
        git_output(&root, &["checkout", "-q", "--detach", "HEAD"]).unwrap();

        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        assert_eq!(head_branch(&repo), None);
        assert_eq!(head_commit_id(&repo).map(hex::encode), Some(head));

        let (_tmp, root) = temp_repo();
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        assert_eq!(head_branch(&repo), None, "an unborn branch has no commit");
        assert_eq!(head_commit_id(&repo), None);
    }

    #[test]
    fn load_log_branch_resolves_and_load_refs_lists() {
        let (_tmp, root) = temp_repo();
        let first = commit(&root, "a.txt", "one", "init");
        git_output(&root, &["branch", "-M", "main"]).unwrap();
        git_output(&root, &["checkout", "-q", "-b", "topic"]).unwrap();
        let second = commit(&root, "a.txt", "two", "more");

        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let head = load_log(&repo, None, MAX_LOG_ENTRIES).expect("load_log");
        let main = load_log(&repo, Some("main"), MAX_LOG_ENTRIES).expect("load_log main");
        assert_eq!(head.entries.len(), 2);
        assert_eq!(hex::encode(head.entries[0].id), second);
        assert_eq!(main.entries.len(), 1);
        assert_eq!(hex::encode(main.entries[0].id), first);
        assert!(load_log(&repo, Some("no-such-ref-xyz"), MAX_LOG_ENTRIES).is_err());
        let refs = load_refs(&repo).expect("load_refs");
        for branch in ["main", "topic"] {
            assert!(
                refs.iter()
                    .any(|r| r.kind == RefKind::Branch && r.name == branch)
            );
        }
    }

    #[test]
    fn load_log_resolves_a_commit_hash_as_starting_point() {
        let root = camino::Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let head = load_log(&repo, None, MAX_LOG_ENTRIES).expect("load_log");
        let hex = hex::encode(head.entries[5].id);
        for take in [7, 12, 40] {
            let abbrev: String = hex.chars().take(take).collect();
            let at = load_log(&repo, Some(&abbrev), MAX_LOG_ENTRIES)
                .unwrap_or_else(|e| panic!("load_log at {take}-char prefix: {e}"));
            assert_eq!(at.entries[0].id, head.entries[5].id);
            assert!(at.entries.len() < head.entries.len());
        }
    }

    #[test]
    fn load_log_tolerates_a_dangling_symref() {
        let (_tmp, root) = temp_repo();
        let head = commit(&root, "a.txt", "one", "init");
        std::fs::create_dir_all(root.join(".git/refs/remotes/origin")).unwrap();
        std::fs::write(
            root.join(".git/refs/remotes/origin/HEAD"),
            "ref: refs/remotes/origin/master\n",
        )
        .unwrap();

        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let history =
            load_log(&repo, None, MAX_LOG_ENTRIES).expect("load_log skips the dangling symref");
        assert_eq!(history.entries.len(), 1);
        assert_eq!(hex::encode(history.entries[0].id), head);
    }

    #[test]
    fn load_log_returns_empty_for_unborn_head() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        gix::init(dir.path()).expect("init");
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let history = load_log(&repo, None, MAX_LOG_ENTRIES).expect("empty log");
        assert!(history.entries.is_empty());
        assert!(history.refs.is_empty());
    }

    /// A log window lists the newest commits and says so when it stopped short: the rest
    /// of the history is only walked when the `/` filter asks for it.
    #[test]
    fn load_log_stops_at_the_limit_and_reports_it() {
        let (_tmp, root) = temp_repo();
        git_output(&root, &["branch", "-M", "main"]).unwrap();
        for i in 0..5 {
            commit(&root, "a.txt", &format!("line {i}"), &format!("commit {i}"));
        }

        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let listed = load_log(&repo, None, 3).expect("load_log");
        assert_eq!(listed.entries.len(), 3);
        assert!(listed.truncated);

        let whole = load_log(&repo, None, 5).expect("load_log");
        assert_eq!(whole.entries.len(), 5);
        assert!(!whole.truncated, "a walk that reached the root is not cut");
    }
}
