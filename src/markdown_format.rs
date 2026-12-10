//! The markdown formatter behind `fmt-md`, the `format_markdown` tool and commit turns.

/// Directories (relative to the repository root) whose markdown is not ours to format.
const EXCLUDED: [&str; 3] = ["vendor", "target", "tests/fixtures"];

fn configuration() -> dprint_plugin_markdown::configuration::Configuration {
    // Maintain keeps the author's line breaks; Auto keeps a file's own CRLF or LF endings.
    dprint_plugin_markdown::configuration::ConfigurationBuilder::new()
        .text_wrap(dprint_plugin_markdown::configuration::TextWrap::Maintain)
        .new_line_kind(dprint_core::configuration::NewLineKind::Auto)
        .build()
}

/// `text` in the formatter's layout: tables aligned, prose line breaks kept.
pub fn format_markdown(text: &str) -> Result<String, String> {
    let formatted = dprint_plugin_markdown::format_text(text, &configuration(), |_, _, _| Ok(None))
        .map_err(|e| e.to_string())?;
    Ok(formatted.unwrap_or_else(|| text.to_string()))
}

/// Whether a repository-relative path is a markdown file the formatter owns.
fn is_formatted(relative: &camino::Utf8Path) -> bool {
    relative.as_str().ends_with(".md") && !EXCLUDED.iter().any(|dir| relative.starts_with(dir))
}

/// Replaces each directory with the files git lists under it; other paths are kept.
fn expand_directories(
    root: &camino::Utf8Path,
    relatives: Vec<camino::Utf8PathBuf>,
) -> Result<Vec<camino::Utf8PathBuf>, String> {
    let mut expanded = Vec::new();
    for relative in relatives {
        if root.join(&relative).is_dir() {
            expanded.extend(crate::git::files_under(root, &relative)?);
        } else {
            expanded.push(relative);
        }
    }
    Ok(expanded)
}

/// Formats the markdown of `paths` or of the working-tree changes; returns the paths rewritten.
pub fn format_paths(
    root: &camino::Utf8Path,
    paths: &[&str],
) -> Result<Vec<camino::Utf8PathBuf>, String> {
    let relatives = if paths.is_empty() {
        crate::git::working_tree_changes(root)?
    } else {
        paths
            .iter()
            .map(|path| {
                if path.is_empty() {
                    return Err("a path is empty".to_string());
                }
                let resolved = crate::util::fs::resolve_in(root, path)?;
                resolved
                    .strip_prefix(root)
                    .map(camino::Utf8Path::to_path_buf)
                    .map_err(|_| format!("{path} is outside the repository"))
            })
            .collect::<Result<Vec<_>, String>>()?
    };
    format_files(root, &expand_directories(root, relatives)?)
}

/// Formats the files in place and returns the paths rewritten; a read error writes nothing.
fn format_files(
    root: &camino::Utf8Path,
    relatives: &[camino::Utf8PathBuf],
) -> Result<Vec<camino::Utf8PathBuf>, String> {
    let mut rewrites: Vec<(&camino::Utf8PathBuf, camino::Utf8PathBuf, String)> = Vec::new();
    for relative in relatives {
        if !is_formatted(relative) || rewrites.iter().any(|(listed, _, _)| *listed == relative) {
            continue;
        }
        let path = root.join(relative);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{relative}: {e}"))?;
        let formatted = format_markdown(&text).map_err(|e| format!("{relative}: {e}"))?;
        if formatted != text {
            rewrites.push((relative, path, formatted));
        }
    }
    let mut changed = Vec::new();
    for (relative, path, formatted) in rewrites {
        std::fs::write(&path, formatted).map_err(|e| format!("{relative}: {e}"))?;
        changed.push(relative.clone());
    }
    Ok(changed)
}

/// The empty tree: the base of a repository that had no commit before the turn.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Amends the markdown a commit turn committed into HEAD; skipped while the tree is dirty,
/// when HEAD left the branch the turn started on, and when HEAD was pushed, since amending
/// it would rewrite what the remote holds.
pub fn format_committed(
    root: &camino::Utf8Path,
    start: &crate::git::TurnStart,
    before: Option<&str>,
    after: Option<&str>,
) -> bool {
    let Some(after) = after else {
        return false;
    };
    if before == Some(after) {
        return false;
    }
    let before = before.unwrap_or(EMPTY_TREE);
    let result = (|| {
        if !crate::git::status_short(root)?.trim().is_empty() {
            return Ok(false);
        }
        let branch = crate::git::current_branch(root);
        if branch != start.branch {
            tracing::warn!(
                "the turn ended on {} instead of {}: its markdown is left as committed",
                branch.as_deref().unwrap_or("a detached HEAD"),
                start.branch.as_deref().unwrap_or("a detached HEAD"),
            );
            return Ok(false);
        }
        if crate::git::is_pushed(root, after)? {
            tracing::warn!("{after} is already pushed: the turn's markdown is left as committed");
            return Ok(false);
        }
        let files = crate::git::files_changed_between(root, before, after)?;
        if format_files(root, &files)?.is_empty() {
            return Ok(false);
        }
        crate::git::amend_all(root)?;
        Ok::<_, String>(true)
    })();
    result.unwrap_or_else(|error| {
        tracing::warn!("cannot format the markdown of the turn: {error}");
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support::git;
    use crate::util::test_support::temp_repo;

    #[test]
    fn keeps_the_line_breaks_of_prose() {
        let text = "A short line\nand another one\nthat stays.\n";
        assert_eq!(format_markdown(text).unwrap(), text);
    }

    #[test]
    fn keeps_crlf_line_endings() {
        let text = "A short line\r\nand another one\r\n";
        assert_eq!(format_markdown(text).unwrap(), text);
    }

    #[test]
    fn aligns_tables() {
        let formatted = format_markdown("|a|bbb|\n|-|-|\n|cc|d|\n").unwrap();
        assert_eq!(formatted, "| a  | bbb |\n| -- | --- |\n| cc | d   |\n");
    }

    #[test]
    fn leaves_fences_alone() {
        let text = "```rust\nfn  main( ) {}\n```\n";
        assert_eq!(format_markdown(text).unwrap(), text);
    }

    #[test]
    fn is_idempotent() {
        let text =
            "# Title\n\n* one\n* two\n    * nested\n\n|a|b|\n|-|-|\n|1|22|\n\n\n\nText   here.\n";
        let once = format_markdown(text).unwrap();
        assert_ne!(once, text);
        assert_eq!(format_markdown(&once).unwrap(), once);
    }

    #[test]
    fn owns_markdown_outside_the_excluded_directories() {
        assert!(is_formatted(camino::Utf8Path::new("README.md")));
        assert!(is_formatted(camino::Utf8Path::new("prompts/commit.md")));
        assert!(!is_formatted(camino::Utf8Path::new("src/main.rs")));
        assert!(!is_formatted(camino::Utf8Path::new("vendor/x/README.md")));
        assert!(!is_formatted(camino::Utf8Path::new("target/doc/a.md")));
        assert!(!is_formatted(camino::Utf8Path::new(
            "tests/fixtures/jqwik/a.md"
        )));
    }

    #[test]
    fn formats_files_in_place_and_reports_the_changed_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let root = camino::Utf8Path::from_path(tmp.path()).unwrap();
        std::fs::write(root.join("a.md"), "|a|b|\n|-|-|\n|1|2|\n").unwrap();
        std::fs::write(root.join("b.md"), "fine\n").unwrap();
        std::fs::write(root.join("c.txt"), "|a|b|\n|-|-|\n").unwrap();
        let relatives = ["a.md", "b.md", "c.txt"].map(camino::Utf8PathBuf::from);
        let changed = format_files(root, &relatives).unwrap();
        assert_eq!(changed, [camino::Utf8PathBuf::from("a.md")]);
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).unwrap(),
            "| a | b |\n| - | - |\n| 1 | 2 |\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("c.txt")).unwrap(),
            "|a|b|\n|-|-|\n"
        );
        assert!(format_files(root, &relatives).unwrap().is_empty());
        std::fs::write(root.join("a.md"), "|a|b|\n|-|-|\n").unwrap();
        let twice = ["a.md", "a.md"].map(camino::Utf8PathBuf::from);
        assert_eq!(
            format_files(root, &twice).unwrap(),
            [camino::Utf8PathBuf::from("a.md")]
        );
    }

    #[test]
    fn writes_nothing_when_a_listed_file_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = camino::Utf8Path::from_path(tmp.path()).unwrap();
        std::fs::write(root.join("a.md"), "|a|b|\n|-|-|\n").unwrap();
        let relatives = ["a.md", "missing.md"].map(camino::Utf8PathBuf::from);
        assert!(format_files(root, &relatives).is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).unwrap(),
            "|a|b|\n|-|-|\n"
        );
    }

    #[test]
    fn lists_and_formats_untracked_files_with_non_ascii_names() {
        let (_tmp, root) = temp_repo();
        let root = root.as_path();
        std::fs::write(root.join("café.md"), "|a|b|\n|-|-|\n").unwrap();
        let changes = crate::git::working_tree_changes(root).unwrap();
        assert_eq!(changes, [camino::Utf8PathBuf::from("café.md")]);
        assert_eq!(
            format_files(root, &changes).unwrap(),
            [camino::Utf8PathBuf::from("café.md")]
        );
    }

    #[test]
    fn a_directory_expands_to_its_markdown_without_ignored_or_excluded_files() {
        let (_tmp, root) = temp_repo();
        let root = root.as_path();
        for dir in ["docs/deep", "vendor", "build"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let table = "|a|b|\n|-|-|\n";
        for file in [
            "top.md",
            "docs/a.md",
            "docs/deep/b.md",
            "vendor/c.md",
            "build/d.md",
        ] {
            std::fs::write(root.join(file), table).unwrap();
        }
        std::fs::write(root.join(".gitignore"), "build/\n").unwrap();
        let from_root = expand_directories(root, vec![camino::Utf8PathBuf::from("")]).unwrap();
        let mut changed = format_files(root, &from_root).unwrap();
        changed.sort();
        assert_eq!(
            changed,
            ["docs/a.md", "docs/deep/b.md", "top.md"].map(camino::Utf8PathBuf::from)
        );
        std::fs::write(root.join("docs/a.md"), table).unwrap();
        let from_docs = expand_directories(root, vec![camino::Utf8PathBuf::from("docs")]).unwrap();
        assert_eq!(
            format_files(root, &from_docs).unwrap(),
            [camino::Utf8PathBuf::from("docs/a.md")]
        );
    }

    #[test]
    fn a_directory_name_with_glob_characters_is_taken_literally() {
        let (_tmp, root) = temp_repo();
        let root = root.as_path();
        std::fs::create_dir_all(root.join("a[1]")).unwrap();
        std::fs::create_dir_all(root.join("a1")).unwrap();
        std::fs::write(root.join("a[1]/x.md"), "|a|b|\n|-|-|\n").unwrap();
        std::fs::write(root.join("a1/y.md"), "|a|b|\n|-|-|\n").unwrap();
        assert_eq!(
            expand_directories(root, vec![camino::Utf8PathBuf::from("a[1]")]).unwrap(),
            [camino::Utf8PathBuf::from("a[1]/x.md")]
        );
    }

    #[test]
    fn formats_what_a_turn_committed_into_its_newest_commit() {
        let (_tmp, root) = temp_repo();
        let root = root.as_path();
        std::fs::write(root.join("a.txt"), "1").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "init"]);
        let before = git(root, &["rev-parse", "HEAD"]);
        let start = crate::git::turn_start(root, Some(&before));

        std::fs::write(root.join("a.md"), "|a|b|\n|-|-|\n|1|2|\n").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "docs: table"]);
        let after = git(root, &["rev-parse", "HEAD"]);

        assert!(format_committed(root, &start, Some(&before), Some(&after)));
        assert_ne!(git(root, &["rev-parse", "HEAD"]), after);
        assert_eq!(git(root, &["log", "-1", "--format=%s"]), "docs: table");
        assert!(git(root, &["status", "--short"]).is_empty());
        let head = git(root, &["rev-parse", "HEAD"]);
        assert!(!format_committed(root, &start, Some(&before), Some(&head)));
    }

    /// A turn whose markdown is unformatted, committed on `branch` from a start on the
    /// default branch: the start and the HEAD before and after the commit.
    fn unformatted_commit_on(
        root: &camino::Utf8Path,
        branch: Option<&str>,
    ) -> (crate::git::TurnStart, String, String) {
        std::fs::write(root.join("a.txt"), "1").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "init"]);
        let before = git(root, &["rev-parse", "HEAD"]);
        let start = crate::git::turn_start(root, Some(&before));
        if let Some(branch) = branch {
            git(root, &["switch", "-qc", branch]);
        }
        std::fs::write(root.join("a.md"), "|a|b|\n|-|-|\n|1|2|\n").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "docs: table"]);
        let after = git(root, &["rev-parse", "HEAD"]);
        (start, before, after)
    }

    #[test]
    fn a_turn_that_ends_on_another_branch_is_not_amended() {
        let (_tmp, root) = temp_repo();
        let root = root.as_path();
        let (start, before, after) = unformatted_commit_on(root, Some("topic"));

        assert!(!format_committed(root, &start, Some(&before), Some(&after)));
        assert_eq!(git(root, &["rev-parse", "HEAD"]), after);
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).unwrap(),
            "|a|b|\n|-|-|\n|1|2|\n"
        );
    }

    #[test]
    fn a_pushed_head_is_not_amended() {
        let (_tmp, root) = temp_repo();
        let root = root.as_path();
        let (start, before, after) = unformatted_commit_on(root, None);
        git(root, &["update-ref", "refs/remotes/origin/topic", &after]);

        assert!(!format_committed(root, &start, Some(&before), Some(&after)));
        assert_eq!(git(root, &["rev-parse", "HEAD"]), after);
        assert!(git(root, &["status", "--short"]).is_empty());
    }

    #[test]
    fn formats_the_first_commit_of_a_repository_without_commits() {
        let (_tmp, root) = temp_repo();
        let root = root.as_path();
        let start = crate::git::turn_start(root, None);
        std::fs::write(root.join("a.md"), "|a|b|\n|-|-|\n|1|2|\n").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "docs: table"]);
        let after = git(root, &["rev-parse", "HEAD"]);

        assert!(format_committed(root, &start, None, Some(&after)));
        assert_ne!(git(root, &["rev-parse", "HEAD"]), after);
        assert_eq!(git(root, &["log", "-1", "--format=%s"]), "docs: table");
        assert_eq!(git(root, &["rev-list", "--count", "HEAD"]), "1");
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).unwrap(),
            "| a | b |\n| - | - |\n| 1 | 2 |\n"
        );
        assert!(git(root, &["status", "--short"]).is_empty());
    }

    #[test]
    fn format_paths_expands_directories_and_refuses_outside_paths() {
        let (_tmp, root) = temp_repo();
        let root = root.as_path();
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/a.md"), "|a|b|\n|-|-|\n|1|2|\n").unwrap();
        git(root, &["add", "-A"]);

        let changed = format_paths(root, &["docs"]).unwrap();
        assert_eq!(changed, [camino::Utf8PathBuf::from("docs/a.md")]);
        assert_eq!(
            std::fs::read_to_string(root.join("docs/a.md")).unwrap(),
            "| a | b |\n| - | - |\n| 1 | 2 |\n"
        );
        let outside = format_paths(root, &["../x.md"]).unwrap_err();
        assert!(outside.contains("outside the repository"), "{outside}");
    }

    #[test]
    fn format_paths_refuses_an_empty_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = camino::Utf8Path::from_path(dir.path()).unwrap();
        let error = format_paths(root, &[""]).unwrap_err();
        assert!(error.contains("empty"), "{error}");
    }
}
