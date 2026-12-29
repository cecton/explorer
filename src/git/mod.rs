//! Git from the command line: status, the turn's commits, the write commands (detach,
//! switch, discard), and the `git` spawns they share. The gix readers live in the
//! submodules: `log` (history and refs), `diff` (a commit's changes) and `message`.

pub(crate) mod diff;
pub(crate) mod log;
pub(crate) mod message;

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
    crate::git::exit_code(root, args, &[0]).map(|(_, stdout)| stdout)
}

/// Runs `git` in `root` and returns its exit code and stdout, for commands that answer
/// a yes or no question with their code. A code outside `answers` is a failure, reported
/// with git's stderr.
pub(crate) fn exit_code(
    root: &camino::Utf8Path,
    args: &[&str],
    answers: &[i32],
) -> Result<(i32, String), String> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    match output.status.code() {
        Some(code) if answers.contains(&code) => {
            Ok((code, String::from_utf8_lossy(&output.stdout).into_owned()))
        }
        code => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr.trim();
            Err(match (code, stderr.is_empty()) {
                (_, false) => format!("git {}: {stderr}", args.join(" ")),
                (Some(code), true) => format!("git {}: exit {code}", args.join(" ")),
                (None, true) => format!("git {}: killed by a signal", args.join(" ")),
            })
        }
    }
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
    /// HEAD and the tip of every local and remote-tracking branch, sorted.
    pub tips: Vec<String>,
    /// Whether the branch tips could be listed. When not, `tips` is HEAD alone and holds
    /// back no branch, so only the commits reachable from HEAD may count.
    pub branches_listed: bool,
}

/// The start of a commit turn whose HEAD is `head`.
pub fn turn_start(root: &camino::Utf8Path, head: Option<&str>) -> TurnStart {
    // Remote-tracking tips count too: a branch the turn creates from one, such as a PR
    // branch only fetched so far, would otherwise bring all its older commits along.
    let listed = git_output(
        root,
        &[
            "for-each-ref",
            "--format=%(objectname)",
            "refs/heads",
            "refs/remotes",
        ],
    );
    let branches_listed = listed.is_ok();
    let mut tips: Vec<String> = match listed {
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
        tips,
        branches_listed,
    }
}

/// The commits a turn that started at `start` made, oldest first: those reachable from a
/// local branch or from `head` (HEAD now) and from none of the starting tips. An amend's
/// new commit is one of them; a branch's older commits never are. Without the starting
/// branch tips, only `head` is walked. A listing that fails falls back to `head` when it
/// is new, so a commit that exists is never lost.
pub fn commits_made(root: &camino::Utf8Path, start: &TurnStart, head: Option<&str>) -> Vec<String> {
    let Some(head) = head else {
        return Vec::new();
    };
    let mut args = vec!["rev-list", "--reverse"];
    if start.branches_listed {
        args.push("--branches");
    }
    args.extend([head, "--not"]);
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
    let (code, stdout) = crate::git::exit_code(root, &["config", "--get", key], &[0, 1])?;
    Ok((code == 0).then(|| stdout.trim().to_string()))
}

/// The short id a commit is spelled with in a label.
pub fn short_id(id: &[u8; 20]) -> String {
    hex::encode(&id[..4])
}

/// Whether HEAD points at a commit with no branch over it, read from the worktree's own
/// HEAD rather than from the handle the UI opened, which answers with what HEAD was.
pub fn head_is_detached(root: &camino::Utf8Path) -> Result<bool, String> {
    let (code, _) = crate::git::exit_code(root, &["symbolic-ref", "--quiet", "HEAD"], &[0, 1])?;
    Ok(code == 1)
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
    let (code, _) = crate::git::exit_code(root, &["check-ignore", "-q", "--", path], &[0, 1])?;
    Ok(code == 0)
}

/// Whether `commit` is already in `branch`'s history.
pub fn is_ancestor(root: &camino::Utf8Path, commit: &str, branch: &str) -> Result<bool, String> {
    let args = ["merge-base", "--is-ancestor", commit, branch];
    let (code, _) = crate::git::exit_code(root, &args, &[0, 1])?;
    Ok(code == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support::commit;
    use crate::util::test_support::temp_repo;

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
        assert_eq!(crate::git::log::head_branch(&repo), None);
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
            crate::git::log::head_commit_id(&repo).map(hex::encode),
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
            crate::git::log::head_commit_id(&repo).map(hex::encode),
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
}
