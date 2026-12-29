//! A commit's diff, read with gix and cut into the files it touches.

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

/// One commit's diff, and the summary that names its window before the diff arrives.
#[derive(Clone, Debug)]
pub struct CommitDiff {
    pub summary: String,
    pub lines: std::sync::Arc<Vec<crate::git::diff::DiffLine>>,
    pub files: Vec<crate::git::diff::DiffFile>,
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
    crate::git::diff::diff_trees(&repo, &parent_tree, &tree)
}

/// The unified diff from tree `from` to tree `to`, cut into the files it touches, in path
/// order.
pub fn diff_trees(
    repo: &gix::Repository,
    from: &gix::Tree<'_>,
    to: &gix::Tree<'_>,
) -> Result<CommitChanges, String> {
    let mut options = gix::diff::Options::default();
    options.track_rewrites(None);
    let mut changes = repo
        .diff_tree_to_tree(Some(from), Some(to), Some(options))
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
        let Some(sides) = Sides::read(repo, old, new)? else {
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
    fn load_commit_diff_renders_unified_text_for_head() {
        let root = camino::Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let history = crate::git::log::load_log(&repo, None, crate::git::log::MAX_LOG_ENTRIES)
            .expect("load_log");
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
}
