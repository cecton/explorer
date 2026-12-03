//! Test-tree builders shared by the tree's own test modules.

use std::collections::HashSet;

pub(crate) fn tree_with(
    paths: &[&str],
) -> (tempfile::TempDir, crate::conversation::ConversationTree) {
    use crate::conversation::ConversationTree;
    use crate::util::test_support::temp_root;
    let (tmp, root) = temp_root();
    for path in paths {
        std::fs::create_dir_all(root.join(path)).unwrap();
    }
    let tree = ConversationTree::load(&root);
    (tmp, tree)
}

pub(crate) fn described_tree(
    nodes: &[(&str, &str, &str)],
) -> (tempfile::TempDir, crate::conversation::ConversationTree) {
    use crate::conversation::ConversationTree;
    use crate::conversation::test_support::write_node;
    use crate::util::test_support::temp_root;
    let (tmp, root) = temp_root();
    for (path, title, summary) in nodes {
        let mut files = vec![(crate::conversation::files::TITLE, *title)];
        if !summary.is_empty() {
            files.push((crate::conversation::files::SUMMARY, *summary));
        }
        write_node(&root.join(path), &files);
    }
    let tree = ConversationTree::load(&root);
    (tmp, tree)
}

pub(crate) fn ids(names: &[&str]) -> HashSet<crate::conversation::NodeId> {
    use crate::conversation::NodeId;
    names.iter().map(|name| NodeId::new(name)).collect()
}

/// A todo list of `(title, parent index, status, priority)` items, created by the user in
/// order a minute apart; the ids come back in the same order.
pub(crate) fn todos_with(
    items: &[(
        &str,
        Option<usize>,
        crate::todo::Status,
        crate::todo::Priority,
    )],
) -> (
    tempfile::TempDir,
    crate::todo::TodoStore,
    Vec<crate::todo::TodoId>,
) {
    use crate::todo::NewItem;
    use crate::todo::Origin;
    use crate::todo::Priority;
    use crate::todo::TodoStore;
    use crate::util::test_support::temp_root;
    let (tmp, root) = temp_root();
    let mut store = TodoStore::load(&root);
    let mut ids: Vec<crate::todo::TodoId> = Vec::new();
    let user = Origin::user();
    for (index, (title, parent, status, priority)) in items.iter().enumerate() {
        let now = 1_800_000_000 + index as i64 * 60;
        let id = store
            .create(
                now,
                &NewItem {
                    parent: parent.map(|parent| &ids[parent]),
                    title,
                    summary: "",
                    body: "body",
                    priority: Priority::P2,
                    priority_reason: None,
                },
                &user,
            )
            .unwrap();
        store.set_status(&id, *status, None, &user, now).unwrap();
        store
            .set_priority(&id, *priority, None, &user, now)
            .unwrap();
        ids.push(id);
    }
    (tmp, store, ids)
}
