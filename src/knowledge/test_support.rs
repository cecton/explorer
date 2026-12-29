//! Stores and entries for the knowledge base's tests and the `knowledge` tool's.

pub(crate) fn entry(title: &str, summary: &str) -> crate::knowledge::Entry {
    crate::knowledge::Entry {
        title: title.to_string(),
        summary: summary.to_string(),
        refs: Vec::new(),
        body: String::new(),
    }
}

/// A repository whose store holds `files`, each written as given.
pub(crate) fn store_of(files: &[(&str, String)]) -> (tempfile::TempDir, camino::Utf8PathBuf) {
    let (tmp, root) = crate::util::test_support::temp_root();
    std::fs::create_dir_all(root.join(crate::knowledge::DIR)).unwrap();
    for (id, text) in files {
        let path = root.join(crate::knowledge::DIR).join(format!("{id}.md"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    (tmp, root)
}

/// A repository, its store and a first commit, so the index has a HEAD to compare with.
pub(crate) fn staged_repo(files: &[(&str, String)]) -> (tempfile::TempDir, camino::Utf8PathBuf) {
    let (tmp, root) = store_of(files);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    crate::util::test_support::init_repo(&root);
    crate::util::test_support::git(&root, &["add", "-A"]);
    crate::util::test_support::git(&root, &["commit", "-q", "-m", "init"]);
    (tmp, root)
}

/// What the index holds against HEAD, as `git status --short` shows it.
pub(crate) fn staged(root: &camino::Utf8Path) -> String {
    crate::util::test_support::git(root, &["status", "--short"])
}

/// The entry `text` holds, if its layout is the one Explorer writes.
pub(crate) fn read_back(text: &str) -> Result<crate::knowledge::Entry, String> {
    crate::knowledge::entry_of(text)
}

pub(crate) fn rendered(
    entries: &[(&'static str, crate::knowledge::Entry)],
) -> Vec<(&'static str, String)> {
    entries
        .iter()
        .map(|(id, entry)| (*id, entry.render().unwrap()))
        .collect()
}

/// An entry `x` with a child, and in its directory what the store reads no id from: a
/// text file, a link and a file whose name is not UTF-8. All of it committed.
pub(crate) fn entry_with_strays() -> (tempfile::TempDir, camino::Utf8PathBuf) {
    use std::os::unix::ffi::OsStrExt;
    let (tmp, root) = store_of(&rendered(&[
        ("x", entry("X", "An entry.")),
        ("x/b", entry("B", "A child.")),
        ("keep", entry("K", "Kept.")),
    ]));
    let dir = root.join(crate::knowledge::DIR).join("x");
    std::fs::write(dir.join("notes.txt"), "loose").unwrap();
    std::os::unix::fs::symlink("b.md", dir.join("link.md")).unwrap();
    let odd = std::ffi::OsStr::from_bytes(b"bad-\xFF.md");
    std::fs::write(dir.as_std_path().join(odd), "odd").unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    crate::util::test_support::init_repo(&root);
    crate::util::test_support::git(&root, &["add", "-A"]);
    crate::util::test_support::git(&root, &["commit", "-q", "-m", "init"]);
    (tmp, root)
}

/// A store whose entries name `src/main.rs` and a symbol the code holds.
pub(crate) fn checked_repo() -> (tempfile::TempDir, camino::Utf8PathBuf) {
    let mut good = entry("A good entry", "It names code that exists.");
    good.refs = vec!["src/main.rs".to_string(), "main".to_string()];
    let (tmp, root) = staged_repo(&rendered(&[("good", good)]));
    (tmp, root)
}
