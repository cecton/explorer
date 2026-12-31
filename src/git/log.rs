//! The history and refs a log window lists, and a commit's header, read with gix.

use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub id: [u8; 20],
    pub summary: String,
    /// The author's time at the author's own offset, as the log pane spells it: rebases
    /// and amends rewrite the committer time, so a rebased run would all show one moment.
    /// Formatted once here because the pane draws every visible row again on every frame.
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
            .author()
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

pub fn load_subject(repo: &gix::ThreadSafeRepository, id: [u8; 20]) -> Result<String, String> {
    let repo = repo.to_thread_local();
    let commit = repo
        .find_commit(gix::ObjectId::from(id))
        .map_err(|e| format!("find commit: {e}"))?;
    let subject = first_message_line(commit.message_raw_sloppy());
    Ok(String::from_utf8_lossy(subject).into_owned())
}

fn first_message_line(message: &[u8]) -> &[u8] {
    message.split(|&b| b == b'\n').next().unwrap_or(b"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support::commit;
    use crate::util::test_support::temp_repo;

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
        let split = crate::git::message::split_message(&header.message);
        assert_eq!(split.summary, "feat: one");
        assert_eq!(split.body, "Body.");
        assert_eq!(
            split.trailers,
            vec![("Signed-off-by".to_string(), "test".to_string())]
        );
    }

    #[test]
    fn load_log_decorates_head_with_its_branch_and_reports_no_truncation() {
        let (_tmp, root) = temp_repo();
        let head = commit(&root, "a.txt", "one", "init");
        crate::git::git_output(&root, &["branch", "-M", "main"]).unwrap();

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
    fn head_branch_names_the_branch_head_is_on() {
        let (_tmp, root) = temp_repo();
        let head = commit(&root, "a.txt", "one", "init");
        crate::git::git_output(&root, &["branch", "-M", "main"]).unwrap();

        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        assert_eq!(head_branch(&repo).as_deref(), Some("main"));
        assert_eq!(head_commit_id(&repo).map(hex::encode), Some(head.clone()));
        // The log of another branch still knows where the worktree sits.
        crate::git::git_output(&root, &["checkout", "-q", "-b", "topic"]).unwrap();
        assert_eq!(head_branch(&repo).as_deref(), Some("topic"));
    }

    #[test]
    fn head_branch_is_none_on_a_detached_or_an_unborn_head() {
        let (_tmp, root) = temp_repo();
        let head = commit(&root, "a.txt", "one", "init");
        crate::git::git_output(&root, &["checkout", "-q", "--detach", "HEAD"]).unwrap();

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
        crate::git::git_output(&root, &["branch", "-M", "main"]).unwrap();
        crate::git::git_output(&root, &["checkout", "-q", "-b", "topic"]).unwrap();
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
        crate::git::git_output(&root, &["branch", "-M", "main"]).unwrap();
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
