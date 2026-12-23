//! The `todo` tool: how an agent reads and changes the repository's personal todo list.
//!
//! Every write goes through the one store in Explorer's main process, which a turn reaches
//! over its socket (see `privileged`), so the process is the only writer and the list's
//! revision moves on every change. The rules of the list (what an agent may not override)
//! are the store's, not this file's.

use std::sync::Arc;

/// Items on one page of `list`.
const LIST_PAGE: usize = 30;
/// Ids `read` returns at once.
const READ_MAX_IDS: usize = 10;
/// Log entries `read` shows of an item.
const READ_LOG_ENTRIES: usize = 50;
/// Near-duplicates `add` lists when it refuses.
const DUPLICATES_MAX: usize = 5;

/// What a run may do with the list; a read-only run (a sub-agent, or an MCP client with no
/// privileged socket) only reads it, so its findings go through whoever it answers to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Full,
    ReadOnly,
}

/// The list a run acts on, and how it tells the UI that it changed.
#[derive(Clone, Default)]
pub struct TodoHandle {
    pub store: Arc<parking_lot::RwLock<crate::todo::TodoStore>>,
    pub access: Access,
    pub changed: Option<Arc<dyn Fn() + Send + Sync>>,
}

pub fn spec(access: Access) -> crate::agent::llm::ToolSpec {
    let (actions, description): (&[&str], &str) = match access {
        Access::Full => (
            &["list", "read", "add", "update", "comment", "link"],
            "Consult and update the repository's personal todo list: notes of \
             things to look at, shared between the developer and agents. \
             `list` pages through items (30 per page, closed and done hidden \
             unless asked); `read` returns up to 10 items in full with their \
             log; `add` files an item (as backlog, or as todo for work the \
             user asked for) and refuses when similar open items exist; `update` changes an item's status, priority, \
             title, summary, body or parent; `comment` adds to its log; `link` \
             links your conversation to an item. Ids look like \
             todo-YYYY-MM-DD-HH-MM and never go in commit messages, code or docs.",
        ),
        Access::ReadOnly => (
            &["list", "read"],
            "Consult the repository's personal todo list: notes of things to look \
             at, shared between the developer and agents. `list` pages through \
             items (30 per page, closed and done hidden unless asked); `read` \
             returns up to 10 items in full with their log. You cannot change the \
             list from here: report what you found instead, so whoever you answer \
             to can file items. Ids look like todo-YYYY-MM-DD-HH-MM and never go in commit \
             messages, code or docs.",
        ),
    };
    crate::agent::llm::ToolSpec {
        name: "todo".into(),
        description: description.into(),
        schema: serde_json::json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": actions},
                "id": {"type": "string", "description": "Item id, for `update`, `comment` and `link`"},
                "ids": {"type": "array", "items": {"type": "string"}, "description": "Item ids (at most 10), for `read`"},
                "status": {"type": "string", "enum": crate::todo::Status::ALL.map(crate::todo::Status::as_str), "description": "The new status, for `update`; for `add`, `backlog` (the default) or `todo` when the user asked for the work"},
                "statuses": {"type": "array", "items": {"type": "string", "enum": crate::todo::Status::ALL.map(crate::todo::Status::as_str)}, "description": "For `list`: only the items in these statuses"},
                "status_reason": {"type": "string", "description": "Why the status changes; required with `status` for `update`, optional for `add`"},
                "priority": {"type": "string", "enum": crate::todo::Priority::ALL.map(crate::todo::Priority::as_str)},
                "priority_reason": {"type": "string", "description": "Why this priority; required by `add`, and by `update` with `priority`"},
                "title": {"type": "string"},
                "summary": {"type": "string", "description": "Optional, one or two sentences: written automatically from the body when left out, and again when the body changes"},
                "body": {"type": "string", "description": "Everything an agent with no context needs to start from this item alone"},
                "parent": {"type": "string", "description": "Parent item id, to make a sub-item (empty with `update`: move the item to the top level); for `list`, only the children of this item"},
                "text": {"type": "string", "description": "The comment, for `comment`"},
                "query": {"type": "string", "description": "Words to look for in titles, summaries and bodies, for `list`"},
                "include_closed": {"type": "boolean", "description": "For `list`: also show closed and done items"},
                "force": {"type": "boolean", "description": "For `add`: create the item although similar ones exist"},
                "page": {"type": "integer", "description": "Page of the list, for `list`"}
            },
            "required": ["action"]
        }),
    }
}

/// Refuses a call a run with `access` may not make, before it is sent anywhere.
pub fn check_access(access: Access, args: &serde_json::Value) -> Result<(), String> {
    let action = crate::agent::tools::str_arg(args, "action")?;
    match (access, action) {
        (Access::ReadOnly, "add" | "update" | "comment" | "link") => Err(format!(
            "You cannot change the list from here: report what you found instead, so \
             whoever you answer to can file items (`{action}` refused)"
        )),
        _ => Ok(()),
    }
}

/// Runs one call on behalf of `node`; `None` is a client with no conversation of its own.
pub fn run(
    handle: &TodoHandle,
    tree: &parking_lot::RwLock<crate::conversation::ConversationTree>,
    node: Option<&crate::conversation::NodeId>,
    args: &serde_json::Value,
) -> Result<String, String> {
    check_access(handle.access, args)?;
    let action = crate::agent::tools::str_arg(args, "action")?;
    let origin = crate::todo::Origin::agent(node);
    let now = crate::util::time::now_secs();
    let before = handle.store.read().revision();
    let outcome = match action {
        "list" => return list(&handle.store.read(), args),
        "read" => return read(&handle.store.read(), &tree.read(), args),
        "add" => add(&mut handle.store.write(), args, &origin, now),
        "update" => update(&mut handle.store.write(), args, &origin, now),
        "comment" => comment(&mut handle.store.write(), args, &origin, now),
        "link" => link(&mut handle.store.write(), args, &origin, node, now),
        other => Err(format!(
            "unknown action `{other}`: use list, read, add, update, comment or link"
        )),
    };
    // The revision decides, not the outcome: a write can fail after an earlier one landed.
    if handle.store.read().revision() != before
        && let Some(changed) = &handle.changed
    {
        changed();
    }
    outcome
}

fn resolve(store: &crate::todo::TodoStore, input: &str) -> Result<crate::todo::TodoId, String> {
    use crate::todo::Resolved;
    match store.resolve(input)? {
        Resolved::One(id) => Ok(id),
        Resolved::Candidates(ids) => {
            let mut message = format!("`{input}` matches several items, give the whole id:");
            for id in ids {
                let title = store.item(&id).map_or("", |item| item.title.as_str());
                message.push_str(&format!("\n{id}  {title}"));
            }
            Err(message)
        }
    }
}

fn opt_str<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(serde_json::Value::as_str)
}

fn flag(args: &serde_json::Value, key: &str) -> bool {
    args.get(key).and_then(serde_json::Value::as_bool) == Some(true)
}

fn parse_status(value: &str) -> Result<crate::todo::Status, String> {
    crate::todo::Status::parse(value).ok_or_else(|| {
        let known = crate::todo::Status::ALL.map(crate::todo::Status::as_str);
        format!("unknown status `{value}`: use {}", known.join(", "))
    })
}

fn parse_priority(value: &str) -> Result<crate::todo::Priority, String> {
    crate::todo::Priority::parse(value)
        .ok_or_else(|| format!("unknown priority `{value}`: use P0, P1, P2, P3 or P4"))
}

fn statuses(args: &serde_json::Value) -> Result<Vec<crate::todo::Status>, String> {
    match args.get("statuses") {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(serde_json::Value::Array(many)) => many
            .iter()
            .map(|status| parse_status(status.as_str().unwrap_or_default()))
            .collect(),
        Some(_) => Err("`statuses` is an array of statuses".to_string()),
    }
}

fn row(store: &crate::todo::TodoStore, id: &crate::todo::TodoId) -> String {
    let Some(item) = store.item(id) else {
        return id.to_string();
    };
    let mut line = format!(
        "{id}  {}  {}  {}",
        item.status.as_str(),
        item.priority.as_str(),
        item.title
    );
    if !item.summary.is_empty() {
        line.push_str(&format!(
            "  -  {}",
            crate::util::text::single_line(&item.summary)
        ));
    }
    if let Some(parent) = &item.parent {
        line.push_str(&format!("  (child of {parent})"));
    }
    if !item.children.is_empty() {
        line.push_str(&format!("  ({} sub-items)", item.children.len()));
    }
    line
}

fn list(store: &crate::todo::TodoStore, args: &serde_json::Value) -> Result<String, String> {
    use crate::util::fuzzy::Kind;
    use crate::util::fuzzy::Query;
    let wanted = statuses(args)?;
    let parent = opt_str(args, "parent")
        .map(|p| resolve(store, p))
        .transpose()?;
    let include_finished = flag(args, "include_closed");
    let mut query = Query::new(Kind::Substring);
    query.set(opt_str(args, "query").unwrap_or_default());
    let mut found: Vec<&crate::todo::TodoId> = Vec::new();
    for (id, item) in store.items() {
        let status_ok = if wanted.is_empty() {
            include_finished || !item.status.is_finished()
        } else {
            wanted.contains(&item.status)
        };
        let parent_ok = parent
            .as_ref()
            .is_none_or(|p| item.parent.as_ref() == Some(p));
        let text_ok = query.is_empty()
            || query
                .rank(&format!(
                    "{}\n{}\n{}",
                    item.title,
                    item.summary,
                    store.body(id)
                ))
                .is_some();
        if status_ok && parent_ok && text_ok {
            found.push(id);
        }
    }
    found.sort_by_key(|id| (store.item(id).map(|item| item.priority), *id));
    if found.is_empty() {
        return Ok("no items".to_string());
    }
    let page = args
        .get("page")
        .and_then(serde_json::Value::as_u64)
        .map_or(1, |page| page.max(1) as usize);
    let pages = found.len().div_ceil(LIST_PAGE);
    if page > pages {
        return Err(format!("page {page} does not exist: there are {pages}"));
    }
    let start = (page - 1) * LIST_PAGE;
    let mut out = format!(
        "{} items, page {page} of {pages}, most urgent first (id  status  priority  title  -  summary):\n",
        found.len()
    );
    for id in found.iter().skip(start).take(LIST_PAGE) {
        out.push_str(&row(store, id));
        out.push('\n');
    }
    if page < pages {
        out.push_str(&format!("more on page {}\n", page + 1));
    }
    Ok(out)
}

fn read(
    store: &crate::todo::TodoStore,
    tree: &crate::conversation::ConversationTree,
    args: &serde_json::Value,
) -> Result<String, String> {
    let ids: Vec<&str> = args
        .get("ids")
        .and_then(serde_json::Value::as_array)
        .map(|ids| ids.iter().filter_map(serde_json::Value::as_str).collect())
        .or_else(|| opt_str(args, "id").map(|id| vec![id]))
        .ok_or("missing array argument `ids`")?;
    if ids.is_empty() || ids.len() > READ_MAX_IDS {
        return Err(format!("give between 1 and {READ_MAX_IDS} ids"));
    }
    let mut out = String::new();
    for input in ids {
        let id = resolve(store, input)?;
        out.push_str(&read_one(store, tree, &id));
        out.push_str("\n\n");
    }
    Ok(out.trim_end().to_string())
}

fn read_one(
    store: &crate::todo::TodoStore,
    tree: &crate::conversation::ConversationTree,
    id: &crate::todo::TodoId,
) -> String {
    let Some(item) = store.item(id) else {
        return format!("{id}: unknown");
    };
    let by = |actor: crate::todo::Actor| actor.as_str();
    let mut out = format!(
        "# {id}: {}\nstatus: {} (set by {}, {})\npriority: {}{} (set by {})\ncreated: {}\nupdated: {}\n",
        item.title,
        item.status.as_str(),
        by(item.status_set_by),
        item.status_changed,
        item.priority.as_str(),
        item.priority_reason
            .as_ref()
            .map_or(String::new(), |reason| format!(": {reason}")),
        by(item.priority_set_by),
        item.created,
        item.updated,
    );
    if let Some(parent) = &item.parent {
        let title = store
            .item(parent)
            .map_or("", |parent| parent.title.as_str());
        out.push_str(&format!("parent: {parent}  {title}\n"));
    }
    out.push_str(&format!(
        "\nsummary: {}\n\n## Body\n\n{}\n",
        item.summary,
        store.body(id).trim_end()
    ));
    let siblings = store.same_minute(id);
    if !siblings.is_empty() {
        out.push_str("\n## Also created this minute\n\n");
        for sibling in &siblings {
            out.push_str(&row(store, sibling));
            out.push('\n');
        }
    }
    if !item.children.is_empty() {
        out.push_str("\n## Sub-items\n\n");
        for child in &item.children {
            out.push_str(&row(store, child));
            out.push('\n');
        }
    }
    if !item.nodes.is_empty() {
        out.push_str("\n## Linked conversations\n\n");
        for node in &item.nodes {
            match tree.node(node) {
                Some(found) => out.push_str(&format!(
                    "{}  {}  {}\n",
                    node.as_str(),
                    found
                        .meta
                        .status
                        .map_or("unknown", crate::conversation::NodeStatus::as_str),
                    found.display_title()
                )),
                None => out.push_str(&format!("{}  (not in the tree)\n", node.as_str())),
            }
        }
    }
    let log = store.log(id);
    out.push_str("\n## Log\n\n");
    let skipped = log.len().saturating_sub(READ_LOG_ENTRIES);
    if skipped > 0 {
        out.push_str(&format!("({skipped} older entries not shown)\n"));
    }
    use crate::todo::log::EntryKind;
    for entry in log.iter().skip(skipped) {
        let kind = match entry.kind {
            EntryKind::Comment => "comment",
            EntryKind::Event => "event",
        };
        let node = entry
            .node
            .as_deref()
            .map_or(String::new(), |node| format!(", {node}"));
        let edited = entry
            .edited
            .as_ref()
            .map_or(String::new(), |at| format!(", edited {at}"));
        out.push_str(&format!(
            "[{}] {kind} by {}{node} at {}{edited}: {}\n",
            entry.seq,
            by(entry.author),
            entry.created,
            entry.text
        ));
    }
    out.trim_end().to_string()
}

fn add(
    store: &mut crate::todo::TodoStore,
    args: &serde_json::Value,
    origin: &crate::todo::Origin,
    now: i64,
) -> Result<String, String> {
    use crate::todo::Priority;
    use crate::todo::Status;
    let title = crate::agent::tools::str_arg(args, "title")?;
    let summary = opt_str(args, "summary").unwrap_or_default();
    let body = crate::agent::tools::str_arg(args, "body")?;
    let priority = match opt_str(args, "priority") {
        Some(value) => parse_priority(value)?,
        None => Priority::P2,
    };
    let reason = crate::agent::tools::str_arg(args, "priority_reason")?;
    let parent = opt_str(args, "parent")
        .map(|p| resolve(store, p))
        .transpose()?;
    let status = match args.get("status") {
        None | Some(serde_json::Value::Null) => Status::Backlog,
        Some(serde_json::Value::String(status)) => match parse_status(status)? {
            status @ (Status::Backlog | Status::Todo) => status,
            other => {
                return Err(format!(
                    "`add` files an item as `backlog` or `todo`, not `{}`: `update` it once added",
                    other.as_str()
                ));
            }
        },
        Some(_) => return Err("`status` is one status".to_string()),
    };
    if !flag(args, "force") {
        let similar = similar_items(store, title);
        if !similar.is_empty() {
            let mut message = String::from(
                "not added: open items look like this one. If it is the same thing, `comment` \
                 on it; if it is really different, call `add` again with `force: true`.\n",
            );
            for id in similar {
                message.push_str(&row(store, &id));
                message.push('\n');
            }
            return Err(message.trim_end().to_string());
        }
    }
    let id = store
        .create(
            now,
            &crate::todo::NewItem {
                parent: parent.as_ref(),
                title,
                summary,
                body,
                priority,
                priority_reason: Some(reason),
            },
            origin,
        )
        .map_err(|e| e.to_string())?;
    if status != Status::Backlog {
        let changes = crate::todo::Changes {
            status: Some(status),
            status_reason: Some(
                opt_str(args, "status_reason")
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or("filed for work the user asked for"),
            ),
            ..Default::default()
        };
        store
            .apply(&id, &changes, origin, now)
            .map_err(|e| e.to_string())?;
    }
    Ok(format!("added {id} as {}", status.as_str()))
}

/// Half, not all, and never a single word of several: a reworded item keeps only some of
/// the words of the original title.
fn similar_items(store: &crate::todo::TodoStore, title: &str) -> Vec<crate::todo::TodoId> {
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 3)
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<crate::todo::TodoId> = store
        .items()
        .filter(|(_, item)| !item.status.is_finished())
        .filter(|(_, item)| {
            let text = format!("{}\n{}", item.title, item.summary).to_lowercase();
            let hits = words.iter().filter(|w| text.contains(w.as_str())).count();
            hits * 2 >= words.len() && hits >= words.len().min(2)
        })
        .map(|(id, _)| id.clone())
        .collect();
    found.sort();
    found.truncate(DUPLICATES_MAX);
    found
}

fn update(
    store: &mut crate::todo::TodoStore,
    args: &serde_json::Value,
    origin: &crate::todo::Origin,
    now: i64,
) -> Result<String, String> {
    let id = resolve(store, crate::agent::tools::str_arg(args, "id")?)?;
    // Every value is read before the first change, so a bad one refuses with nothing applied.
    let parent = match opt_str(args, "parent") {
        None => None,
        Some(p) if p.trim().is_empty() => Some(None),
        Some(p) => Some(Some(resolve(store, p)?)),
    };
    let priority = opt_str(args, "priority").map(parse_priority).transpose()?;
    let status = match args.get("status") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(status)) => Some(parse_status(status)?),
        Some(_) => return Err("`status` is one status for `update`".to_string()),
    };
    let changes = crate::todo::Changes {
        parent: parent.as_ref().map(Option::as_ref),
        title: opt_str(args, "title"),
        summary: opt_str(args, "summary"),
        summary_of: None,
        body: opt_str(args, "body"),
        status,
        status_reason: opt_str(args, "status_reason"),
        priority,
        priority_reason: opt_str(args, "priority_reason"),
        silent: false,
    };
    if parent.is_none()
        && changes.title.is_none()
        && changes.summary.is_none()
        && changes.body.is_none()
        && status.is_none()
        && priority.is_none()
    {
        return Err(
            "nothing to update: give a status, priority, title, summary, body or parent"
                .to_string(),
        );
    }
    let changed = store
        .apply(&id, &changes, origin, now)
        .map_err(|e| e.to_string())?;
    let changed = if changed.is_empty() {
        "nothing changed".to_string()
    } else {
        changed.join(", ")
    };
    Ok(format!("updated {id}: {changed}\n{}", row(store, &id)))
}

fn comment(
    store: &mut crate::todo::TodoStore,
    args: &serde_json::Value,
    origin: &crate::todo::Origin,
    now: i64,
) -> Result<String, String> {
    let id = resolve(store, crate::agent::tools::str_arg(args, "id")?)?;
    let seq = store
        .add_comment(
            &id,
            crate::agent::tools::str_arg(args, "text")?,
            origin,
            now,
        )
        .map_err(|e| e.to_string())?;
    Ok(format!("added comment {seq} to {id}"))
}

fn link(
    store: &mut crate::todo::TodoStore,
    args: &serde_json::Value,
    origin: &crate::todo::Origin,
    node: Option<&crate::conversation::NodeId>,
    now: i64,
) -> Result<String, String> {
    let node =
        node.ok_or("this client has no conversation of its own to link: use `comment` instead")?;
    let id = resolve(store, crate::agent::tools::str_arg(args, "id")?)?;
    store
        .link_node(&id, node, origin, now)
        .map_err(|e| e.to_string())?;
    Ok(format!("linked this conversation to {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::NodeId;

    fn handle() -> (tempfile::TempDir, TodoHandle) {
        let (tmp, root) = crate::util::test_support::temp_root();
        let store = crate::todo::TodoStore::load(&root.join("todos"));
        let handle = TodoHandle {
            store: Arc::new(parking_lot::RwLock::new(store)),
            ..TodoHandle::default()
        };
        (tmp, handle)
    }

    fn call(
        handle: &TodoHandle,
        node: Option<&NodeId>,
        args: serde_json::Value,
    ) -> Result<String, String> {
        let tree = parking_lot::RwLock::default();
        run(handle, &tree, node, &args)
    }

    fn add_args(title: &str) -> serde_json::Value {
        serde_json::json!({
            "action": "add", "title": title, "summary": "sum", "body": "the body",
            "priority": "P2", "priority_reason": "default",
        })
    }

    fn only_id(handle: &TodoHandle) -> String {
        handle.store.read().items().next().unwrap().0.to_string()
    }

    #[test]
    fn an_empty_parent_moves_an_item_to_the_top_level() {
        let (_tmp, handle) = handle();
        call(&handle, None, add_args("Parent item")).unwrap();
        let parent = only_id(&handle);
        call(
            &handle,
            None,
            serde_json::json!({
                "action": "add", "title": "Child", "summary": "other", "body": "b",
                "priority_reason": "default", "parent": parent,
            }),
        )
        .unwrap();
        let child = handle
            .store
            .read()
            .items()
            .find(|(_, item)| item.title == "Child")
            .map(|(id, _)| id.to_string())
            .unwrap();
        call(
            &handle,
            None,
            serde_json::json!({"action": "update", "id": child, "parent": ""}),
        )
        .unwrap();
        let store = handle.store.read();
        assert_eq!(store.roots().len(), 2);
        assert!(
            store
                .item(&crate::todo::TodoId::new(&child))
                .unwrap()
                .parent
                .is_none()
        );
    }

    #[test]
    fn an_agent_files_reads_updates_and_comments_on_an_item() {
        let (_tmp, handle) = handle();
        let node = NodeId::new("2026-10-05T14-32-07Z");
        let added = call(&handle, Some(&node), add_args("Fix the cursor")).unwrap();
        let id = only_id(&handle);
        assert_eq!(added, format!("added {id} as backlog"));

        let listed = call(&handle, Some(&node), serde_json::json!({"action": "list"})).unwrap();
        assert!(
            listed.contains(&id) && listed.contains("backlog  P2  Fix the cursor"),
            "{listed}"
        );

        call(
            &handle,
            Some(&node),
            serde_json::json!({"action": "comment", "id": id, "text": "reproduced"}),
        )
        .unwrap();
        let updated = call(
            &handle,
            Some(&node),
            serde_json::json!({
                "action": "update", "id": id.strip_prefix("todo-").unwrap(),
                "status": "todo", "status_reason": "reproduced",
                "priority": "P1", "priority_reason": "blocks typing",
            }),
        )
        .unwrap();
        assert!(
            updated.contains("status") && updated.contains("todo  P1"),
            "{updated}"
        );

        let read = call(
            &handle,
            Some(&node),
            serde_json::json!({"action": "read", "ids": [id]}),
        )
        .unwrap();
        for wanted in [
            "the body",
            "status: todo (set by agent",
            "priority: P1: blocks typing",
            "comment by agent, 2026-10-05T14-32-07Z",
            "reproduced",
            "status backlog -> todo: reproduced",
        ] {
            assert!(read.contains(wanted), "{wanted}: {read}");
        }
    }

    #[test]
    fn add_files_work_the_user_asked_for_as_todo_and_refuses_other_statuses() {
        use crate::todo::Status;
        let (_tmp, handle) = handle();
        let mut asked = add_args("Add the summary to the note");
        asked["status"] = "todo".into();
        let added = call(&handle, None, asked).unwrap();
        let id = only_id(&handle);
        assert_eq!(added, format!("added {id} as todo"));
        let store = handle.store.read();
        let item = store.item(&crate::todo::TodoId::new(&id)).unwrap();
        assert_eq!(item.status, Status::Todo);
        drop(store);

        let mut blank_reason = add_args("A second item, with a blank reason");
        blank_reason["status"] = "todo".into();
        blank_reason["status_reason"] = "  ".into();
        let added = call(&handle, None, blank_reason).unwrap();
        assert!(added.ends_with("as todo"), "{added}");
        assert_eq!(handle.store.read().items().count(), 2);

        let mut done = add_args("Something else entirely");
        done["status"] = "done".into();
        let refused = call(&handle, None, done).unwrap_err();
        assert!(refused.contains("`backlog` or `todo`"), "{refused}");
        assert_eq!(handle.store.read().items().count(), 2);
    }

    #[test]
    fn add_refuses_near_duplicates_until_forced() {
        let (_tmp, handle) = handle();
        call(&handle, None, add_args("Fix the cursor jump")).unwrap();
        let refused = call(&handle, None, add_args("cursor jump")).unwrap_err();
        assert!(
            refused.contains("Fix the cursor jump") && refused.contains("comment"),
            "{refused}"
        );
        assert_eq!(handle.store.read().items().count(), 1);
        let mut forced = add_args("cursor jump");
        forced["force"] = true.into();
        call(&handle, None, forced).unwrap();
        assert_eq!(handle.store.read().items().count(), 2);
        call(&handle, None, add_args("Something else entirely")).unwrap();
    }

    #[test]
    fn reworded_duplicates_match_on_half_of_the_significant_words() {
        let (_tmp, handle) = handle();
        call(&handle, None, add_args("Filter cache ignores theme change")).unwrap();
        let refused = call(
            &handle,
            None,
            add_args("Filter cache stale after theme change"),
        )
        .unwrap_err();
        assert!(
            refused.contains("Filter cache ignores theme change"),
            "{refused}"
        );
        call(&handle, None, add_args("Unrelated scrollbar glitch")).unwrap();
    }

    #[test]
    fn an_exact_id_reads_its_item_and_names_the_same_minute_siblings() {
        use crate::todo::NewItem;
        use crate::todo::Origin;
        use crate::todo::Priority;
        let (_tmp, handle) = handle();
        // Both items get the same `now`, so they share a minute whatever the clock does.
        let now = crate::util::time::now_secs();
        let origin = Origin::agent(None);
        let new = |title: &'static str| NewItem {
            parent: None,
            title,
            summary: "sum",
            body: "the body",
            priority: Priority::P2,
            priority_reason: Some("default"),
        };
        let first = {
            let mut store = handle.store.write();
            let first = store.create(now, &new("alpha one"), &origin).unwrap();
            store
                .create(now, &new("Scrollbar flicker"), &origin)
                .unwrap();
            first
        };
        let read = call(
            &handle,
            None,
            serde_json::json!({"action": "read", "ids": [first.to_string()]}),
        )
        .unwrap();
        assert!(read.contains("# todo-"), "{read}");
        assert!(read.contains("Also created this minute"), "{read}");
        assert!(read.contains("Scrollbar flicker"), "{read}");
    }

    #[test]
    fn one_shared_word_is_not_a_duplicate_of_a_two_word_title() {
        let (_tmp, handle) = handle();
        call(&handle, None, add_args("Scrollbar flicker")).unwrap();
        call(&handle, None, add_args("Scrollbar memory")).unwrap();
    }

    #[test]
    fn an_update_missing_a_reason_changes_nothing() {
        let (_tmp, handle) = handle();
        call(&handle, None, add_args("alpha")).unwrap();
        let id = only_id(&handle);
        let refused = call(
            &handle,
            None,
            serde_json::json!({
                "action": "update", "id": id, "body": "new body", "status": "todo",
            }),
        )
        .unwrap_err();
        assert!(refused.contains("reason"), "{refused}");
        assert!(!refused.contains("already applied"), "{refused}");
        let store = handle.store.read();
        let item = store.items().next().unwrap().0.clone();
        assert_eq!(store.body(&item), "the body");
    }

    #[test]
    fn list_hides_finished_items_and_filters() {
        let (_tmp, handle) = handle();
        call(&handle, None, add_args("alpha")).unwrap();
        let id = only_id(&handle);
        call(
            &handle,
            None,
            serde_json::json!({"action": "update", "id": id, "status": "closed", "status_reason": "no"}),
        )
        .unwrap();
        let list = |args: serde_json::Value| call(&handle, None, args).unwrap();
        assert_eq!(list(serde_json::json!({"action": "list"})), "no items");
        assert!(
            list(serde_json::json!({"action": "list", "include_closed": true})).contains("alpha")
        );
        assert!(
            list(serde_json::json!({"action": "list", "statuses": ["closed"]})).contains("alpha")
        );
        assert_eq!(
            list(serde_json::json!({"action": "list", "include_closed": true, "query": "zzz"})),
            "no items"
        );
        assert!(
            list(
                serde_json::json!({"action": "list", "include_closed": true, "query": "the body"})
            )
            .contains("alpha"),
            "the query reads bodies"
        );
    }

    #[test]
    fn link_takes_the_current_node_and_a_client_without_one_is_refused() {
        let (_tmp, handle) = handle();
        call(&handle, None, add_args("alpha")).unwrap();
        let id = only_id(&handle);
        let link = serde_json::json!({"action": "link", "id": id});
        let refused = call(&handle, None, link.clone()).unwrap_err();
        assert!(refused.contains("no conversation"), "{refused}");
        let node = NodeId::new("2026-10-05T14-32-07Z");
        call(&handle, Some(&node), link).unwrap();
        assert_eq!(handle.store.read().linked_to(&node).len(), 1);
    }

    #[test]
    fn the_stores_refusals_reach_the_agent_and_a_node_id_is_explained() {
        let (_tmp, handle) = handle();
        call(&handle, None, add_args("alpha")).unwrap();
        let id = only_id(&handle);
        let no_reason = call(
            &handle,
            None,
            serde_json::json!({"action": "update", "id": id, "status": "todo"}),
        )
        .unwrap_err();
        assert!(no_reason.contains("reason"), "{no_reason}");
        let wrong = call(
            &handle,
            None,
            serde_json::json!({"action": "read", "ids": ["2026-10-05T14-32-07Z"]}),
        )
        .unwrap_err();
        assert!(wrong.contains("node id"), "{wrong}");
        let bad = call(&handle, None, serde_json::json!({"action": "fly"})).unwrap_err();
        assert!(bad.contains("unknown action"), "{bad}");
    }

    #[test]
    fn a_bad_value_refuses_an_update_before_anything_changes() {
        use crate::todo::Priority;
        let (_tmp, handle) = handle();
        let mut args = add_args("alpha");
        args.as_object_mut().unwrap().remove("priority");
        call(&handle, None, args).unwrap();
        let id = only_id(&handle);
        assert!(
            handle.store.read().items().next().unwrap().1.priority == Priority::P2,
            "add defaults to P2"
        );
        let refused = call(
            &handle,
            None,
            serde_json::json!({
                "action": "update", "id": id, "title": "beta",
                "priority": "P9", "priority_reason": "x",
            }),
        )
        .unwrap_err();
        assert!(refused.contains("unknown priority"), "{refused}");
        assert_eq!(handle.store.read().items().next().unwrap().1.title, "alpha");
        let page = call(
            &handle,
            None,
            serde_json::json!({"action": "list", "page": u64::MAX}),
        )
        .unwrap_err();
        assert!(page.contains("does not exist"), "{page}");
    }

    #[test]
    fn a_read_only_run_can_list_and_read_but_not_write() {
        let (_tmp, mut handle) = handle();
        call(&handle, None, add_args("alpha")).unwrap();
        let id = only_id(&handle);
        handle.access = Access::ReadOnly;
        assert!(call(&handle, None, serde_json::json!({"action": "list"})).is_ok());
        assert!(
            call(
                &handle,
                None,
                serde_json::json!({"action": "read", "ids": [id]})
            )
            .is_ok()
        );
        for args in [
            add_args("beta"),
            serde_json::json!({"action": "update", "id": id, "title": "x"}),
            serde_json::json!({"action": "comment", "id": id, "text": "x"}),
            serde_json::json!({"action": "link", "id": id}),
        ] {
            let refused = call(&handle, None, args).unwrap_err();
            assert!(refused.contains("cannot change the list"), "{refused}");
        }
        assert_eq!(handle.store.read().items().count(), 1);
        let actions = spec(Access::ReadOnly).schema["properties"]["action"]["enum"].clone();
        assert_eq!(actions, serde_json::json!(["list", "read"]));
    }

    #[test]
    fn a_change_tells_the_ui_and_a_read_does_not() {
        let (_tmp, mut handle) = handle();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        handle.changed = Some(Arc::new(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }));
        call(&handle, None, add_args("alpha")).unwrap();
        call(&handle, None, serde_json::json!({"action": "list"})).unwrap();
        assert!(call(&handle, None, add_args("alpha")).is_err());
        assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn a_refused_update_applies_nothing_and_does_not_tell_the_ui() {
        use crate::todo::Origin;
        use crate::todo::Priority;
        use crate::todo::Status;
        let (_tmp, mut handle) = handle();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        handle.changed = Some(Arc::new(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }));
        call(&handle, None, add_args("alpha")).unwrap();
        let id = handle.store.read().items().next().unwrap().0.clone();
        handle
            .store
            .write()
            .set_status(
                &id,
                Status::Closed,
                Some("not wanted"),
                &Origin::user(),
                crate::util::time::now_secs(),
            )
            .unwrap();
        let refused = call(
            &handle,
            None,
            serde_json::json!({
                "action": "update", "id": id.to_string(), "priority": "P1",
                "priority_reason": "blocks typing", "status": "todo", "status_reason": "x",
            }),
        )
        .unwrap_err();
        assert!(refused.contains("closed"), "{refused}");
        assert_eq!(
            handle.store.read().item(&id).unwrap().priority,
            Priority::P2
        );
        assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_run_with_a_socket_changes_the_list_of_the_process_that_owns_it() {
        use crate::agent::mcp::McpTools;
        use crate::agent::privileged::PrivilegedSocket;
        use crate::agent::tools::ToolContext;
        use crate::knowledge::Access as KnowledgeAccess;
        use crate::todo::Actor;
        use crate::todo::Status;
        let (tmp, owner) = handle();
        let context = |privileged: Option<camino::Utf8PathBuf>, todo: TodoHandle| ToolContext {
            root: camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap(),
            tree: Arc::default(),
            node: NodeId::new("2026-10-05T14-32-07Z"),
            node_dir: None,
            background: Arc::default(),
            mcp: McpTools::default(),
            privileged,
            todo,
            knowledge: KnowledgeAccess::Write,
            ui: Default::default(),
        };
        let socket = PrivilegedSocket::start(context(None, owner.clone())).unwrap();
        let client = context(Some(socket.path()), TodoHandle::default());
        let call = crate::agent::ToolCall {
            id: String::new(),
            name: "todo".to_string(),
            arguments: add_args("alpha"),
        };
        crate::agent::tools::try_run(&client, &call).await.unwrap();
        assert_eq!(
            owner.store.read().items().count(),
            1,
            "the owner's list took it"
        );
        assert_eq!(
            client.todo.store.read().items().count(),
            0,
            "the client's own list did not"
        );
        let item = owner.store.read().items().next().unwrap().1.clone();
        assert_eq!(item.status, Status::Backlog);
        assert_eq!(item.priority_set_by, Actor::Agent);
    }
}
