//! The diff of a commit, of a range of commits or between two of them, read with gix and cut
//! into the files it touches.
//!
//! A diff is named by the commits the reader picked, never by the parent git needs to compute
//! it: `a^..b` covers both `a` and `b`. Joining two diffs gives the range that covers
//! everything both showed. Only a line of history has such a range, so diverged diffs refuse
//! to join, except two single commits, which are then compared with each other.

mod words;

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
    /// The line this one was rewritten to or from, by its index in the lines of the diff.
    pub partner: Option<usize>,
    /// What differs from the partner, as byte ranges of `text`, its sign counted.
    pub changed: Vec<std::ops::Range<usize>>,
}

impl DiffLine {
    pub fn new(kind: DiffKind, text: String) -> Self {
        Self {
            kind,
            text,
            partner: None,
            changed: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
}

pub const DIVERGED: &str = "these diffs are on diverged branches";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffTarget {
    /// `first^..last`, both included: a single commit is both.
    Range {
        #[serde(with = "hex::serde")]
        first: [u8; 20],
        #[serde(with = "hex::serde")]
        last: [u8; 20],
        reversed: bool,
    },
    /// `from..to`, two commits on diverged branches: `from^..to` would leave out what `from`
    /// changed.
    Compare {
        #[serde(with = "hex::serde")]
        from: [u8; 20],
        #[serde(with = "hex::serde")]
        to: [u8; 20],
    },
}

impl DiffTarget {
    pub fn commit(id: [u8; 20]) -> Self {
        Self::Range {
            first: id,
            last: id,
            reversed: false,
        }
    }

    pub fn reversed(self) -> Self {
        match self {
            Self::Range {
                first,
                last,
                reversed,
            } => Self::Range {
                first,
                last,
                reversed: !reversed,
            },
            Self::Compare { from, to } => Self::Compare { from: to, to: from },
        }
    }

    /// The newest commit of the diff, or the one a comparison leads to.
    pub fn newest(self) -> [u8; 20] {
        match self {
            Self::Range { last, .. } => last,
            Self::Compare { to, .. } => to,
        }
    }

    pub fn label(self) -> String {
        let short = crate::git::short_id;
        match self {
            Self::Range { first, last, .. } if first == last => {
                format!("commit {}", short(&last))
            }
            Self::Range { first, last, .. } => {
                format!("diff {}^..{}", short(&first), short(&last))
            }
            Self::Compare { from, to } => format!("diff {}..{}", short(&from), short(&to)),
        }
    }

    pub fn join(
        repo: &gix::ThreadSafeRepository,
        root: &camino::Utf8Path,
        left: Self,
        right: Self,
    ) -> Result<Self, String> {
        let is_ancestor = |a: [u8; 20], b: [u8; 20]| {
            crate::git::is_ancestor(root, &hex::encode(a), &hex::encode(b))
        };
        let (
            Self::Range {
                first: left_first,
                last: left_last,
                ..
            },
            Self::Range {
                first: right_first,
                last: right_last,
                ..
            },
        ) = (left, right)
        else {
            return Err(DIVERGED.to_string());
        };
        let (last, newer_first, older_first) = if is_ancestor(right_last, left_last)? {
            (left_last, left_first, right_first)
        } else if is_ancestor(left_last, right_last)? {
            (right_last, right_first, left_first)
        } else if left_first == left_last && right_first == right_last {
            return Ok(Self::Compare {
                from: left_last,
                to: right_last,
            });
        } else {
            return Err(DIVERGED.to_string());
        };
        // The parents are ordered, not the commits: a merge descends from every commit of the
        // branch it merged, but starting from one of them would drop those before it.
        let repo = repo.to_thread_local();
        let first = match (
            parent_of(&repo, newer_first)?,
            parent_of(&repo, older_first)?,
        ) {
            (None, _) => newer_first,
            (_, None) => older_first,
            (Some(newer), Some(older)) => {
                if is_ancestor(newer, older)? {
                    newer_first
                } else if is_ancestor(older, newer)? {
                    older_first
                } else {
                    return Err(DIVERGED.to_string());
                }
            }
        };
        Ok(Self::Range {
            first,
            last,
            reversed: false,
        })
    }
}

fn parent_of(repo: &gix::Repository, id: [u8; 20]) -> Result<Option<[u8; 20]>, String> {
    let commit = repo
        .find_commit(gix::ObjectId::from(id))
        .map_err(|e| format!("find commit: {e}"))?;
    commit
        .parent_ids()
        .next()
        .map(|parent| {
            <[u8; 20]>::try_from(parent.as_bytes()).map_err(|e| format!("parent id: {e}"))
        })
        .transpose()
}

/// What git takes as the start of a diff that includes commit `first`: a root commit has no
/// `^` to resolve, so the empty tree stands in for its parent.
pub fn base_revision(repo: &gix::ThreadSafeRepository, first: [u8; 20]) -> Result<String, String> {
    let repo = repo.to_thread_local();
    Ok(match parent_of(&repo, first)? {
        Some(_) => format!("{}^", hex::encode(first)),
        None => gix::ObjectId::empty_tree(repo.object_hash()).to_string(),
    })
}

/// A loaded diff. `summary` completes its name in the window's title: the subject of a commit,
/// or how many commits a range covers; `None` when there is nothing to add.
#[derive(Clone, Debug)]
pub struct CommitDiff {
    pub summary: Option<String>,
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
            DiffLine::new(kind, expand_tabs(line))
        })
        .collect()
}

/// A terminal moves over a tab without painting the cells it skips, so what the last frame
/// had there would show through. The stops are counted after the sign, as in the file.
fn expand_tabs(line: &str) -> String {
    const TAB_WIDTH: usize = 4;
    let mut text = String::with_capacity(line.len());
    let mut width: usize = 0;
    for (index, piece) in line.split('\t').enumerate() {
        if index > 0 {
            let spaces = TAB_WIDTH - width.saturating_sub(1) % TAB_WIDTH;
            text.extend(std::iter::repeat_n(' ', spaces));
            width += spaces;
        }
        text.push_str(piece);
        width += unicode_width::UnicodeWidthStr::width(piece);
    }
    text
}

/// The diff of `target`. `subject` is the commit's, when the caller knows it.
pub fn load_diff(
    repo: &gix::ThreadSafeRepository,
    target: DiffTarget,
    subject: Option<String>,
) -> Result<CommitDiff, String> {
    let local = repo.to_thread_local();
    let (from, to, summary) = match target {
        DiffTarget::Range {
            first,
            last,
            reversed,
        } => {
            let base = match parent_of(&local, first)? {
                Some(parent) => tree_of(&local, parent)?,
                None => local.empty_tree(),
            };
            let tip = tree_of(&local, last)?;
            let summary = match subject {
                Some(subject) => Some(subject),
                None if first == last => Some(crate::git::log::load_subject(repo, last)?),
                None => count_commits(&local, first, last).map(|count| format!("{count} commits")),
            };
            if reversed {
                (tip, base, summary)
            } else {
                (base, tip, summary)
            }
        }
        DiffTarget::Compare { from, to } => (tree_of(&local, from)?, tree_of(&local, to)?, None),
    };
    let changes = diff_trees(&local, &from, &to)?;
    Ok(CommitDiff {
        summary,
        lines: std::sync::Arc::new(changes.lines),
        files: changes.files,
    })
}

fn tree_of(repo: &gix::Repository, id: [u8; 20]) -> Result<gix::Tree<'_>, String> {
    repo.find_commit(gix::ObjectId::from(id))
        .map_err(|e| format!("find commit: {e}"))?
        .tree()
        .map_err(|e| format!("find tree: {e}"))
}

/// How many commits `first^..last` holds on the first-parent line of `last`. `None` when
/// `first` is not on it, and when the history cannot be read, which must not fail the diff.
fn count_commits(repo: &gix::Repository, first: [u8; 20], last: [u8; 20]) -> Option<usize> {
    let mut commit = last;
    let mut count = 1;
    while commit != first {
        commit = parent_of(repo, commit).ok()??;
        count += 1;
    }
    Some(count)
}

/// The unified diff from tree `from` to tree `to`, cut into the files it touches. The files
/// come from the tree diff, not from the text: a path holding ` b/` would split a
/// `diff --git` line wrongly. They come in path order, compared byte by byte like `git diff`,
/// not in the breadth-first order of gix's tree walk, which lists a tree's own files before
/// its subdirectories.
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
        crate::git::diff::words::mark_changes(&mut out.lines, start);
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
        gix::diff::blob::unified_diff::ConsumeBinaryHunk::new(GitHunks(String::new()), "\n"),
        gix::diff::blob::unified_diff::ContextSize::default(),
    );
    let GitHunks(hunks) = unified.consume().map_err(|e| format!("render diff: {e}"))?;
    out.push_str(&hunks);
    Ok(false)
}

/// The hunks of a file under the headers git writes: gix numbers an empty side from 1 and
/// spells out a count of 1.
struct GitHunks(String);

impl gix::diff::blob::unified_diff::ConsumeBinaryHunkDelegate for GitHunks {
    fn consume_binary_hunk(
        &mut self,
        header: gix::diff::blob::unified_diff::HunkHeader,
        _header_str: &str,
        hunk: &[u8],
    ) -> std::io::Result<()> {
        let side = |start: u32, len: u32| match len {
            0 => format!("{},0", start - 1),
            1 => start.to_string(),
            _ => format!("{start},{len}"),
        };
        let old = side(header.before_hunk_start, header.before_hunk_len);
        let new = side(header.after_hunk_start, header.after_hunk_len);
        self.0.push_str(&format!("@@ -{old} +{new} @@\n"));
        self.0
            .push_str(std::str::from_utf8(hunk).map_err(std::io::Error::other)?);
        Ok(())
    }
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
    fn classify_diff_expands_tabs_to_stops_counted_after_the_sign() {
        let lines = classify_diff("@@ -1,2 +1,3 @@\n \tone\n-\t\ttwo\n+ab\tc\n+abcd\te\n+日\tf\n");
        let texts: Vec<&str> = lines[1..].iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            ["     one", "-        two", "+ab  c", "+abcd    e", "+日  f"]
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
    fn load_diff_renders_unified_text_for_head() {
        let root = camino::Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo = gix::ThreadSafeRepository::open(root.as_std_path()).expect("open repo");
        let history = crate::git::log::load_log(&repo, None, crate::git::log::MAX_LOG_ENTRIES)
            .expect("load_log");
        let diff =
            load_diff(&repo, DiffTarget::commit(history.entries[0].id), None).expect("load_diff");
        let lines = diff.lines;
        if !lines.is_empty() {
            assert_eq!(lines[0].kind, DiffKind::FileHeader);
            assert!(lines[0].text.starts_with("diff --git"));
        }
    }

    /// Each file of a commit gets the lines that are its own and its counts, read from the
    /// change itself: a binary file has no hunks to count, and no line of it starts a file.
    #[test]
    fn load_diff_cuts_the_diff_into_files_with_their_counts() {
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
        let diff = load_commit(&root, &head);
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

    fn load_commit(root: &camino::Utf8Path, id: &str) -> CommitDiff {
        load_diff(&open(root), DiffTarget::commit(id_of(id)), None).expect("load_diff")
    }

    fn load_head(root: &camino::Utf8Path) -> CommitDiff {
        let head = git(root, &["rev-parse", "HEAD"]);
        load_commit(root, &head)
    }

    fn summary(diff: &CommitDiff) -> Vec<(&str, FileStatus, usize, usize, bool)> {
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
    fn a_hunk_header_reads_as_git_writes_it() {
        let (_tmp, root) = temp_repo();
        let header = |root: &camino::Utf8Path| {
            let ours = load_head(root)
                .lines
                .iter()
                .find(|line| line.kind == DiffKind::Hunk)
                .map(|line| line.text.clone());
            let shown = git(root, &["show", "--format=", "HEAD"]);
            let theirs = shown.lines().find(|line| line.starts_with("@@"));
            assert_eq!(ours.as_deref(), theirs);
            ours.expect("a hunk")
        };
        commit(&root, "a.txt", "one\ntwo\n", "add");
        assert_eq!(header(&root), "@@ -0,0 +1,2 @@");
        git(&root, &["rm", "-q", "a.txt"]);
        git(&root, &["commit", "-q", "-m", "delete"]);
        assert_eq!(header(&root), "@@ -1,2 +0,0 @@");
        commit(&root, "b.txt", "one\n", "add one line");
        assert_eq!(header(&root), "@@ -0,0 +1 @@");
        commit(&root, "b.txt", "two\n", "change that line");
        assert_eq!(header(&root), "@@ -1 +1 @@");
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
        let diff = load_commit(&root, &head);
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

    fn id_of(hex_id: &str) -> [u8; 20] {
        <[u8; 20]>::try_from(hex::decode(hex_id).unwrap()).unwrap()
    }

    fn open(root: &camino::Utf8Path) -> gix::ThreadSafeRepository {
        gix::ThreadSafeRepository::open(root.as_std_path()).unwrap()
    }

    /// A repository holding four commits in a line, each adding a file, oldest first.
    fn line_of_four() -> (tempfile::TempDir, camino::Utf8PathBuf, [[u8; 20]; 4]) {
        let (tmp, root) = temp_repo();
        let ids = ["a", "b", "c", "d"].map(|name| id_of(&commit(&root, name, "x\n", name)));
        (tmp, root, ids)
    }

    /// Commits `file` on a new branch starting at `start`.
    fn commit_from(root: &camino::Utf8Path, start: [u8; 20], file: &str) -> [u8; 20] {
        let start = hex::encode(start);
        crate::util::test_support::git(root, &["switch", "-q", "-c", file, &start]);
        id_of(&commit(root, file, "x\n", file))
    }

    fn range(first: [u8; 20], last: [u8; 20]) -> DiffTarget {
        DiffTarget::Range {
            first,
            last,
            reversed: false,
        }
    }

    #[test]
    fn a_join_covers_everything_both_diffs_showed_whatever_their_sides() {
        let commit = DiffTarget::commit;
        let (_tmp, root, [a, b, c, d]) = line_of_four();
        let repo = open(&root);
        let cases = [
            (commit(c), commit(b), range(b, c)),
            (commit(d), commit(b), range(b, d)),
            (commit(d), range(b, c), range(b, d)),
            (range(b, d), commit(c), range(b, d)),
            (commit(d), range(b, c).reversed(), range(b, d)),
            (commit(b), commit(b).reversed(), commit(b)),
            (commit(b), commit(a), range(a, b)),
            (commit(c), commit(a).reversed(), range(a, c)),
            (range(a, b), range(b, d), range(a, d)),
        ];
        for (left, right, joined) in cases {
            assert_eq!(DiffTarget::join(&repo, &root, left, right), Ok(joined));
            assert_eq!(DiffTarget::join(&repo, &root, right, left), Ok(joined));
        }
    }

    #[test]
    fn diverged_commits_are_compared_by_position_and_other_diverged_diffs_refuse() {
        let commit = DiffTarget::commit;
        let (_tmp, root, [_, b, _, _]) = line_of_four();
        let x = commit_from(&root, b, "x");
        let y = commit_from(&root, b, "y");
        let repo = open(&root);
        let compared = DiffTarget::Compare { from: x, to: y };
        assert_eq!(
            DiffTarget::join(&repo, &root, commit(x), commit(y)),
            Ok(compared)
        );
        assert_eq!(
            DiffTarget::join(&repo, &root, commit(y), commit(x)),
            Ok(compared.reversed())
        );
        // A comparison refuses even an ancestor of both its commits.
        for (left, right) in [
            (compared, commit(b)),
            (commit(b), compared),
            (range(b, x), commit(y)),
        ] {
            assert_eq!(
                DiffTarget::join(&repo, &root, left, right),
                Err(DIVERGED.to_string())
            );
        }
    }

    /// A merge of a side branch holding two commits: joined with the later one alone, the
    /// diff would start after the earlier one and lose what it changed.
    #[test]
    fn a_merge_joins_the_first_commit_of_its_side_branch_and_refuses_a_later_one() {
        let commit = DiffTarget::commit;
        let (_tmp, root, [_, b, _, d]) = line_of_four();
        let early = commit_from(&root, b, "early");
        let late = commit_from(&root, early, "late");
        git(&root, &["switch", "-q", "--detach", &hex::encode(d)]);
        git(
            &root,
            &["merge", "-q", "--no-ff", "-m", "merge", &hex::encode(late)],
        );
        let merge = id_of(&git(&root, &["rev-parse", "HEAD"]));
        let repo = open(&root);
        for (left, right) in [(merge, late), (late, merge)] {
            assert_eq!(
                DiffTarget::join(&repo, &root, commit(left), commit(right)),
                Err(DIVERGED.to_string())
            );
        }
        let joined = DiffTarget::join(&repo, &root, commit(merge), commit(early));
        assert_eq!(joined, Ok(range(early, merge)));
        assert_eq!(
            loaded(&repo, range(early, merge)),
            (String::new(), "c d early late".to_string()),
            "no count: the first parents of the merge do not reach the side branch"
        );
    }

    #[test]
    fn a_join_git_cannot_answer_reports_git_not_a_divergence() {
        let (_tmp, root, [a, _, _, d]) = line_of_four();
        let missing = range(a, [7u8; 20]);
        let error = DiffTarget::join(&open(&root), &root, missing, DiffTarget::commit(d))
            .expect_err("a missing commit");
        assert_ne!(error, DIVERGED);
    }

    fn loaded(repo: &gix::ThreadSafeRepository, target: DiffTarget) -> (String, String) {
        let diff = load_diff(repo, target, None).expect("load_diff");
        let paths: Vec<String> = diff.files.into_iter().map(|file| file.path).collect();
        (diff.summary.unwrap_or_default(), paths.join(" "))
    }

    #[test]
    fn a_range_holds_both_its_ends_and_a_comparison_only_what_differs() {
        let (_tmp, root, [a, b, _, d]) = line_of_four();
        let x = commit_from(&root, a, "x");
        let repo = open(&root);
        let cases = [
            (range(b, d), "3 commits", "b c d"),
            (range(b, d).reversed(), "3 commits", "b c d"),
            (range(a, b), "2 commits", "a b"),
            (DiffTarget::commit(a), "a", "a"),
            (DiffTarget::Compare { from: b, to: x }, "", "b x"),
        ];
        for (target, summary, paths) in cases {
            assert_eq!(
                loaded(&repo, target),
                (summary.to_string(), paths.to_string())
            );
        }
    }

    #[test]
    fn a_reversed_diff_undoes_what_the_diff_does() {
        let (_tmp, root, [a, b, ..]) = line_of_four();
        let repo = open(&root);
        for target in [DiffTarget::commit(a), range(a, b)] {
            for (target, status) in [
                (target, FileStatus::Added),
                (target.reversed(), FileStatus::Deleted),
            ] {
                let diff = load_diff(&repo, target, None).expect("load_diff");
                assert!(diff.files.iter().all(|file| file.status == status));
            }
        }
    }
}
