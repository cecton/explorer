//! Which files of the repository are held in memory: exactly what git sees, meaning tracked
//! files plus untracked ones that no exclude source ignores (every `.gitignore`,
//! `.git/info/exclude`, `core.excludesFile`).
//!
//! Two answers have to agree: [`walk`] lists the files at startup and on a rescan, and
//! [`Filter`] judges one path at a time for the watcher's events. Both ask gix, with the same
//! index and the same exclude sources. The rules themselves change when a `.gitignore`, the
//! repository's exclude file or the checked-out branch does; [`changes_rules`] names those
//! paths, and the watcher then rebuilds its [`Filter`] and rescans.
//!
//! Only regular files are kept: no symlinks, and nothing inside a nested repository or a
//! submodule, which git reports as one entry it does not enter.

use std::sync::atomic::AtomicBool;

/// Every file git sees under `root`, as absolute paths sorted by path.
pub fn walk(root: &camino::Utf8Path) -> Result<Vec<camino::Utf8PathBuf>, String> {
    walk_matching(root, None)
}

/// The files git sees under `dir`, a directory of the repository at `root`: what a directory
/// moved in at runtime stands for, since it reports no event for its files.
pub fn walk_dir(
    root: &camino::Utf8Path,
    dir: &camino::Utf8Path,
) -> Result<Vec<camino::Utf8PathBuf>, String> {
    let rel = dir
        .strip_prefix(root)
        .map_err(|_| format!("{dir} is outside {root}"))?;
    // Literal: a directory name holding `*` or `[` is not a glob.
    walk_matching(root, Some(format!(":(literal){rel}")))
}

fn walk_matching(
    root: &camino::Utf8Path,
    pattern: Option<String>,
) -> Result<Vec<camino::Utf8PathBuf>, String> {
    use gix::dir::walk::EmissionMode;

    let repo = gix::open(root.as_std_path()).map_err(|e| format!("cannot open {root}: {e}"))?;
    let index = repo
        .index_or_empty()
        .map_err(|e| format!("cannot read the index of {root}: {e}"))?;
    let options = repo
        .dirwalk_options()
        .map_err(|e| format!("cannot configure the walk of {root}: {e}"))?
        .emit_tracked(true)
        .emit_untracked(EmissionMode::Matching)
        .emit_ignored(None);
    let mut files = Files {
        root,
        paths: Vec::new(),
    };
    repo.dirwalk(
        &index,
        pattern.as_deref().map(gix::bstr::BStr::new),
        &AtomicBool::new(false),
        options,
        &mut files,
    )
    .map_err(|e| format!("cannot walk {root}: {e}"))?;
    files.paths.sort();
    Ok(files.paths)
}

struct Files<'a> {
    root: &'a camino::Utf8Path,
    paths: Vec<camino::Utf8PathBuf>,
}

impl gix::dir::walk::Delegate for Files<'_> {
    fn emit(
        &mut self,
        entry: gix::dir::EntryRef<'_>,
        _collapsed_directory_status: Option<gix::dir::entry::Status>,
    ) -> gix::dir::walk::Action {
        use gix::dir::entry::{Kind, Status};
        let seen = match entry.status {
            Status::Tracked | Status::Untracked => true,
            Status::Pruned | Status::Ignored(_) => false,
        };
        if seen
            && entry.disk_kind == Some(Kind::File)
            && let Ok(rel) = std::str::from_utf8(&entry.rela_path)
        {
            self.paths.push(self.root.join(rel));
        }
        std::ops::ControlFlow::Continue(())
    }
}

/// Whether a change at `rel`, relative to the root, can change which files git sees: a
/// `.gitignore` anywhere, the repository's own exclude file, or `HEAD`, which a checkout or a
/// switch rewrites and a commit does not. The global excludes file lives outside the
/// repository: an edit to it applies at the next rescan or restart.
pub fn changes_rules(rel: &camino::Utf8Path) -> bool {
    let git = camino::Utf8Path::new(crate::loader::GIT_DIR);
    if rel == git.join("HEAD") || rel == git.join("info/exclude") {
        return true;
    }
    rel.file_name() == Some(".gitignore") && !is_under_git_dir(rel)
}

pub fn is_under_git_dir(rel: &camino::Utf8Path) -> bool {
    rel.components()
        .any(|component| component.as_str() == crate::loader::GIT_DIR)
}

/// The per-path answer of [`walk`], for the watcher's events: built once and rebuilt when
/// [`changes_rules`] says the rules moved.
pub struct Filter {
    root: camino::Utf8PathBuf,
    repo: gix::Repository,
    excludes: gix::worktree::Stack,
}

impl Filter {
    pub fn open(root: &camino::Utf8Path) -> Result<Self, String> {
        use gix::worktree::stack::state::ignore::Source;

        let repo = gix::open(root.as_std_path()).map_err(|e| format!("cannot open {root}: {e}"))?;
        let index = repo
            .index_or_empty()
            .map_err(|e| format!("cannot read the index of {root}: {e}"))?;
        // The source the walk uses, so both judge a path the same way.
        let excludes = repo
            .excludes(&index, None, Source::WorktreeThenIdMappingIfNotSkipped)
            .map_err(|e| format!("cannot read the excludes of {root}: {e}"))?
            .detach();
        Ok(Self {
            root: root.to_owned(),
            repo,
            excludes,
        })
    }

    /// Whether the file at `rel`, relative to the root, is one [`walk`] would list, by its
    /// path alone: it may be gone already. For a directory, whether [`walk_dir`] could find
    /// anything in it: one git ignores is not worth opening the repository for, unless it
    /// holds a tracked file.
    pub fn keeps(&mut self, rel: &camino::Utf8Path, is_dir: bool) -> bool {
        use gix::index::entry::Mode;

        if is_under_git_dir(rel) {
            return false;
        }
        // Taken again on every call: gix reloads it only when the file changed, and `git add`
        // changes what is tracked without touching any rule.
        if let Ok(index) = self.repo.index_or_empty() {
            let tracked = if is_dir {
                index
                    .prefixed_entries(format!("{rel}/").as_str().into())
                    .is_some()
            } else {
                index.entry_by_path(rel.as_str().into()).is_some()
            };
            if tracked {
                return true;
            }
        }
        if self.is_in_nested_repository(rel) {
            return false;
        }
        let mode = if is_dir { Mode::DIR } else { Mode::FILE };
        match self
            .excludes
            .at_entry(rel.as_str(), Some(mode), &self.repo.objects)
        {
            Ok(platform) => !platform.is_excluded(),
            Err(e) => {
                tracing::debug!("cannot read the excludes for {rel}: {e}");
                true
            }
        }
    }

    fn is_in_nested_repository(&self, rel: &camino::Utf8Path) -> bool {
        rel.ancestors()
            .skip(1)
            .filter(|dir| !dir.as_str().is_empty())
            .any(|dir| self.root.join(dir).join(crate::loader::GIT_DIR).exists())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support::{git, temp_repo};

    fn write(root: &camino::Utf8Path, rel: &str, content: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn walked(root: &camino::Utf8Path) -> Vec<String> {
        walk(root)
            .unwrap()
            .into_iter()
            .map(|path| path.strip_prefix(root).unwrap().to_string())
            .collect()
    }

    /// The walk and the filter answer the same set, whatever made a file seen or not.
    fn assert_filter_agrees(root: &camino::Utf8Path, paths: &[&str]) {
        let seen = walked(root);
        let mut filter = Filter::open(root).unwrap();
        for path in paths {
            assert_eq!(
                filter.keeps(camino::Utf8Path::new(path), false),
                seen.iter().any(|s| s == path),
                "{path}"
            );
        }
    }

    #[test]
    fn git_decides_what_is_seen_not_the_names() {
        let (_tmp, root) = temp_repo();
        write(&root, ".gitignore", "/target/\n*.tmp\n");
        write(&root, ".cargo/config.toml", "[build]\n");
        write(&root, "src/main.rs", "fn main() {}\n");
        write(&root, "target/out.rs", "built\n");
        write(&root, "notes.tmp", "scratch\n");
        write(&root, "forced.tmp", "kept\n");
        write(&root, "new.rs", "untracked\n");
        git(&root, &["add", ".gitignore", ".cargo", "src"]);
        git(&root, &["add", "-f", "forced.tmp"]);
        git(&root, &["commit", "-q", "-m", "init"]);

        assert_eq!(
            walked(&root),
            [
                ".cargo/config.toml",
                ".gitignore",
                "forced.tmp",
                "new.rs",
                "src/main.rs"
            ]
        );
        assert_filter_agrees(
            &root,
            &[
                ".cargo/config.toml",
                ".gitignore",
                "forced.tmp",
                "new.rs",
                "src/main.rs",
                "target/out.rs",
                "notes.tmp",
                ".git/HEAD",
            ],
        );
    }

    #[test]
    fn a_repository_local_excludes_file_is_honored() {
        let (_tmp, root) = temp_repo();
        let excludes = root.join(".git/my-excludes");
        std::fs::write(&excludes, "local.txt\n").unwrap();
        git(&root, &["config", "core.excludesFile", excludes.as_str()]);
        write(&root, "local.txt", "mine\n");
        write(&root, ".git/info/exclude", "private/\n");
        write(&root, "private/x.md", "secret\n");
        write(&root, "shared.txt", "ours\n");

        assert_eq!(walked(&root), ["shared.txt"]);
        assert_filter_agrees(&root, &["local.txt", "private/x.md", "shared.txt"]);
    }

    #[test]
    fn a_nested_repository_is_not_entered() {
        let (_tmp, root) = temp_repo();
        write(&root, "top.rs", "top\n");
        write(&root, "vendor/lib/a.rs", "nested\n");
        git(&root.join("vendor/lib"), &["init", "-q"]);

        assert_eq!(walked(&root), ["top.rs"]);
        assert_filter_agrees(&root, &["top.rs", "vendor/lib/a.rs"]);
    }

    #[test]
    fn a_directory_walk_stays_inside_the_directory() {
        let (_tmp, root) = temp_repo();
        write(&root, ".gitignore", "*.log\n");
        write(&root, "moved/a.rs", "a\n");
        write(&root, "moved/sub/b.rs", "b\n");
        write(&root, "moved/debug.log", "noise\n");
        write(&root, "other.rs", "outside\n");

        assert_eq!(
            walk_dir(&root, &root.join("moved")).unwrap(),
            [root.join("moved/a.rs"), root.join("moved/sub/b.rs")]
        );
    }

    #[test]
    fn an_ignored_directory_is_dropped_unless_it_holds_a_tracked_file() {
        let (_tmp, root) = temp_repo();
        write(&root, ".gitignore", "/target/\n/build/\n");
        write(&root, "build/keep.txt", "forced\n");
        git(&root, &["add", "-f", "build/keep.txt"]);
        let mut filter = Filter::open(&root).unwrap();

        for dir in ["target", "target/debug", ".git/objects/ab"] {
            assert!(!filter.keeps(camino::Utf8Path::new(dir), true), "{dir}");
        }
        for dir in ["build", "src", "moved/sub"] {
            assert!(filter.keeps(camino::Utf8Path::new(dir), true), "{dir}");
        }
    }

    /// The rescan after a rule change is a fresh walk and a fresh filter: both have to answer
    /// the new rules, with no state carried over from the old ones.
    #[test]
    fn a_new_ignore_rule_hides_a_file_and_removing_it_brings_it_back() {
        let (_tmp, root) = temp_repo();
        write(&root, "notes.md", "draft\n");
        let rel = camino::Utf8Path::new("notes.md");
        assert_eq!(walked(&root), ["notes.md"]);

        write(&root, ".gitignore", "notes.md\n");
        assert_eq!(walked(&root), [".gitignore"]);
        assert!(!Filter::open(&root).unwrap().keeps(rel, false));

        write(&root, ".gitignore", "");
        assert_eq!(walked(&root), [".gitignore", "notes.md"]);
        assert!(Filter::open(&root).unwrap().keeps(rel, false));
    }

    #[test]
    fn switching_branches_changes_what_is_seen() {
        let (_tmp, root) = temp_repo();
        write(&root, ".gitignore", "*.out\n");
        write(&root, "a.rs", "a\n");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "main"]);
        git(&root, &["switch", "-q", "-c", "other"]);
        write(&root, ".gitignore", "");
        write(&root, "kept.out", "tracked here\n");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "other"]);
        write(&root, "local.out", "untracked\n");
        assert_eq!(
            walked(&root),
            [".gitignore", "a.rs", "kept.out", "local.out"]
        );

        git(&root, &["switch", "-q", "-"]);
        assert_eq!(walked(&root), [".gitignore", "a.rs"]);
        assert_filter_agrees(&root, &[".gitignore", "a.rs", "kept.out", "local.out"]);
    }

    #[test]
    fn the_rules_change_with_an_ignore_file_or_a_checkout() {
        for path in [
            ".gitignore",
            "src/.gitignore",
            ".git/info/exclude",
            ".git/HEAD",
        ] {
            assert!(changes_rules(camino::Utf8Path::new(path)), "{path}");
        }
        for path in [
            "src/main.rs",
            ".git/refs/heads/main",
            ".git/index",
            ".git/.gitignore",
            "gitignore",
        ] {
            assert!(!changes_rules(camino::Utf8Path::new(path)), "{path}");
        }
    }
}
