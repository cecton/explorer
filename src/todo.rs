//! The personal todo list of one repository: developer notes that people and agents add
//! to and triage, not issues. Items live outside the repository, in
//! `<data_dir>/todos/<repo-hash>/<id>/`, next to the conversations they link to.
//!
//! The store enforces the rules itself so no caller can bypass them: only the user deletes
//! an item (with its sub-items), agents close them; an agent may not override what the
//! user set; comments are the only entries anyone edits, and only the user does;
//! every other change leaves an immutable event in the item's log.

use std::collections::HashMap;
use std::sync::Arc;

pub mod log;

const ID_PREFIX: &str = "todo-";

const METADATA: &str = "metadata.md";
const TITLE: &str = "title.md";
const SUMMARY: &str = "summary.md";
const BODY: &str = "body.md";

/// An item's directory name: `todo-YYYY-MM-DD-HH-MM`, the minute it was created on the
/// wall clock, with `-2`, `-3` for the next ones of that minute. It is shaped to be
/// composed from a date and a time, and to never look like an issue number or a node id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TodoId(Arc<str>);

/// `todo-YYYY-MM-DD-HH-MM`, without the suffix.
const MINUTE_ID_LEN: usize = ID_PREFIX.len() + "YYYY-MM-DD-HH-MM".len();

impl TodoId {
    pub fn new(name: &str) -> Self {
        Self(Arc::from(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// By minute, then by the numeric suffix, so the tenth item of a minute follows the
    /// ninth.
    fn order(&self) -> (&str, u32, &str) {
        let minute = self.as_str().get(..MINUTE_ID_LEN).unwrap_or(self.as_str());
        let suffix = self
            .as_str()
            .get(MINUTE_ID_LEN..)
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|digits| digits.parse().ok())
            .unwrap_or(1);
        (minute, suffix, self.as_str())
    }
}

impl PartialOrd for TodoId {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TodoId {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order().cmp(&other.order())
    }
}

impl std::fmt::Display for TodoId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Filed by an agent, not looked at yet.
    Backlog,
    Todo,
    Closed,
    InProgress,
    /// Done, but a person has to try it.
    Testing,
    Done,
}

impl Status {
    pub const ALL: [Self; 6] = [
        Self::Backlog,
        Self::Todo,
        Self::Closed,
        Self::InProgress,
        Self::Testing,
        Self::Done,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Todo => "todo",
            Self::Closed => "closed",
            Self::InProgress => "in-progress",
            Self::Testing => "testing",
            Self::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }

    /// Whether the item is out of the way: hidden from lists unless asked for.
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Closed | Self::Done)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    P0,
    P1,
    P2,
    P3,
    P4,
}

impl Priority {
    pub const ALL: [Self; 5] = [Self::P0, Self::P1, Self::P2, Self::P3, Self::P4];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::P0 => "P0",
            Self::P1 => "P1",
            Self::P2 => "P2",
            Self::P3 => "P3",
            Self::P4 => "P4",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|priority| priority.as_str().eq_ignore_ascii_case(value))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    User,
    Agent,
}

impl Actor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "agent" => Some(Self::Agent),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub actor: Actor,
    pub node: Option<String>,
}

impl Origin {
    pub fn user() -> Self {
        Self {
            actor: Actor::User,
            node: None,
        }
    }

    pub fn agent(node: Option<&crate::conversation::NodeId>) -> Self {
        Self {
            actor: Actor::Agent,
            node: node.map(|node| node.as_str().to_string()),
        }
    }
}

#[derive(Debug)]
pub enum Error {
    /// A rule of the list forbids the change; the message says which and why.
    Refused(String),
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(reason) => f.write_str(reason),
            Self::Io(e) => write!(f, "cannot write the todo list: {e}"),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

fn refused<T>(reason: impl Into<String>) -> Result<T, Error> {
    Err(Error::Refused(reason.into()))
}

/// What the list keeps of an item in memory: everything but the body and the log.
#[derive(Clone, Debug)]
pub struct Item {
    pub parent: Option<TodoId>,
    /// Oldest first.
    pub children: Vec<TodoId>,
    pub title: String,
    pub summary: String,
    /// Hash of the body as it is now, kept so that a stale summary is found without reading
    /// every body.
    body_hash: String,
    /// Hash of the body the summary was written for, `None` while nobody did.
    summarized_body: Option<String>,
    pub status: Status,
    pub status_set_by: Actor,
    /// UTC stamp.
    pub status_changed: String,
    pub priority: Priority,
    pub priority_reason: Option<String>,
    pub priority_set_by: Actor,
    /// UTC stamp.
    pub created: String,
    /// UTC stamp of the last change of any kind.
    pub updated: String,
    pub nodes: Vec<crate::conversation::NodeId>,
    /// The highest log number ever handed out, so a deleted comment's number is never
    /// reused: highlights are keyed by it.
    log_seq: u32,
}

/// The fingerprint of a body that a summary is kept against.
pub fn body_hash(body: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(body.as_bytes()))
}

impl Item {
    /// Whether the body changed since the summary was written, or no summary was written
    /// for it.
    pub fn summary_stale(&self) -> bool {
        self.summarized_body.as_deref() != Some(self.body_hash.as_str())
    }

    fn parse_metadata(&mut self, text: &str) {
        for (key, value) in crate::util::text::key_values(text) {
            match key {
                "parent" => self.parent = Some(TodoId::new(value)),
                "status" => self.status = Status::parse(value).unwrap_or(self.status),
                "status-set-by" => self.status_set_by = Actor::parse(value).unwrap_or(Actor::Agent),
                "status-changed" => self.status_changed = value.to_string(),
                "priority" => self.priority = Priority::parse(value).unwrap_or(self.priority),
                "priority-reason" => self.priority_reason = Some(value.to_string()),
                "priority-set-by" => {
                    self.priority_set_by = Actor::parse(value).unwrap_or(Actor::Agent);
                }
                "created" => self.created = value.to_string(),
                "updated" => self.updated = value.to_string(),
                "summarized-body" => self.summarized_body = Some(value.to_string()),
                "log-seq" => self.log_seq = value.parse().unwrap_or(self.log_seq),
                "nodes" => {
                    self.nodes = value
                        .split_whitespace()
                        .map(crate::conversation::NodeId::new)
                        .collect();
                }
                _ => {}
            }
        }
    }

    fn metadata_text(&self) -> String {
        let nodes = self
            .nodes
            .iter()
            .map(crate::conversation::NodeId::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        crate::util::text::write_key_values([
            ("parent", self.parent.as_ref().map(TodoId::as_str)),
            ("status", Some(self.status.as_str())),
            ("status-set-by", Some(self.status_set_by.as_str())),
            ("status-changed", Some(&self.status_changed)),
            ("priority", Some(self.priority.as_str())),
            ("priority-reason", self.priority_reason.as_deref()),
            ("priority-set-by", Some(self.priority_set_by.as_str())),
            ("created", Some(&self.created)),
            ("updated", Some(&self.updated)),
            ("summarized-body", self.summarized_body.as_deref()),
            ("log-seq", Some(&self.log_seq.to_string())),
            ("nodes", (!nodes.is_empty()).then_some(nodes.as_str())),
        ])
    }

    fn blank(created: String, actor: Actor) -> Self {
        Self {
            parent: None,
            children: Vec::new(),
            title: String::new(),
            summary: String::new(),
            body_hash: body_hash(""),
            summarized_body: None,
            status: Status::Backlog,
            status_set_by: actor,
            status_changed: created.clone(),
            priority: Priority::P2,
            priority_reason: None,
            priority_set_by: actor,
            created: created.clone(),
            updated: created,
            nodes: Vec::new(),
            log_seq: 0,
        }
    }
}

/// What `TodoStore::resolve` made of a typed id.
#[derive(Debug, PartialEq, Eq)]
pub enum Resolved {
    One(TodoId),
    /// The input is the start of several ids: the caller asks which.
    Candidates(Vec<TodoId>),
}

#[derive(Clone, Debug, Default)]
pub struct Changes<'a> {
    pub parent: Option<Option<&'a TodoId>>,
    pub title: Option<&'a str>,
    pub summary: Option<&'a str>,
    /// The hash of the body `summary` was written for, when that is not the body this change
    /// leaves: the summary model's, which read the body as it was.
    pub summary_of: Option<&'a str>,
    pub body: Option<&'a str>,
    pub status: Option<Status>,
    pub status_reason: Option<&'a str>,
    pub priority: Option<Priority>,
    pub priority_reason: Option<&'a str>,
    pub silent: bool,
}

/// The fields of a new item. Its status follows from who creates it: an agent's item
/// waits in the backlog, a person's is triaged by definition.
#[derive(Clone, Debug)]
pub struct NewItem<'a> {
    pub parent: Option<&'a TodoId>,
    pub title: &'a str,
    pub summary: &'a str,
    pub body: &'a str,
    pub priority: Priority,
    pub priority_reason: Option<&'a str>,
}

#[derive(Clone, Debug)]
pub struct TodoStore {
    /// Empty when there is no data directory: the store is then empty and refuses writes.
    dir: camino::Utf8PathBuf,
    items: HashMap<TodoId, Item>,
    /// Oldest first.
    roots: Vec<TodoId>,
    by_node: HashMap<crate::conversation::NodeId, Vec<TodoId>>,
    revision: u64,
}

impl Default for TodoStore {
    fn default() -> Self {
        Self {
            dir: camino::Utf8PathBuf::new(),
            items: HashMap::new(),
            roots: Vec::new(),
            by_node: HashMap::new(),
            revision: crate::util::revision::next(),
        }
    }
}

pub fn todos_dir(repo_root: &camino::Utf8Path) -> Option<camino::Utf8PathBuf> {
    crate::util::fs::repo_data_dir("todos", repo_root)
}

fn read_trimmed(dir: &camino::Utf8Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name))
        .map(|text| text.trim().to_string())
        .unwrap_or_default()
}

impl TodoStore {
    pub fn load(dir: &camino::Utf8Path) -> Self {
        let mut store = Self {
            dir: dir.to_owned(),
            ..Self::default()
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return store;
        };
        let mut ids: Vec<TodoId> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.starts_with(ID_PREFIX))
            .map(|name| TodoId::new(&name))
            .collect();
        ids.sort();
        for id in &ids {
            let item_dir = dir.join(id.as_str());
            let mut item = Item::blank(String::new(), Actor::Agent);
            if let Ok(text) = std::fs::read_to_string(item_dir.join(METADATA)) {
                item.parse_metadata(&text);
            }
            item.title = crate::util::text::single_line(&read_trimmed(&item_dir, TITLE));
            item.summary = crate::util::text::single_line(&read_trimmed(&item_dir, SUMMARY));
            item.body_hash =
                body_hash(&std::fs::read_to_string(item_dir.join(BODY)).unwrap_or_default());
            store.items.insert(id.clone(), item);
        }
        // A parent chain that loops (only a hand-edited file makes one) would hide its items
        // and never end a walk up the tree: the oldest item of the loop becomes a root.
        for id in &ids {
            let mut seen = std::collections::HashSet::new();
            let mut current = store.items.get(id).and_then(|item| item.parent.clone());
            while let Some(parent) = current {
                if &parent == id {
                    if let Some(item) = store.items.get_mut(id) {
                        item.parent = None;
                    }
                    break;
                }
                if !seen.insert(parent.clone()) {
                    break;
                }
                current = store
                    .items
                    .get(&parent)
                    .and_then(|item| item.parent.clone());
            }
        }
        for id in ids {
            let parent = store
                .items
                .get(&id)
                .and_then(|item| item.parent.clone())
                .filter(|parent| store.items.contains_key(parent));
            if let Some(item) = store.items.get_mut(&id) {
                item.parent.clone_from(&parent);
            }
            match parent.and_then(|parent| store.items.get_mut(&parent)) {
                Some(parent) => parent.children.push(id.clone()),
                None => store.roots.push(id.clone()),
            }
            let nodes = store.items[&id].nodes.clone();
            for node in nodes {
                store.by_node.entry(node).or_default().push(id.clone());
            }
        }
        store
    }

    /// Moves with every change to the list, so what a reader cached of it can tell when
    /// it is stale.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn touch(&mut self) {
        self.revision = crate::util::revision::next();
    }

    pub fn item(&self, id: &TodoId) -> Option<&Item> {
        self.items.get(id)
    }

    /// The items whose summary no longer describes their body, oldest first.
    pub fn stale_summaries(&self) -> Vec<TodoId> {
        let mut stale: Vec<TodoId> = self
            .items
            .iter()
            .filter(|(_, item)| item.summary_stale())
            .map(|(id, _)| id.clone())
            .collect();
        stale.sort();
        stale
    }

    pub fn items(&self) -> impl Iterator<Item = (&TodoId, &Item)> {
        self.items.iter()
    }

    pub fn roots(&self) -> &[TodoId] {
        &self.roots
    }

    /// `ids` in the order they are worked through: in progress, testing, todo, backlog, then
    /// finished, and by priority within a status. Ids the store does not hold are left out.
    pub fn sorted(&self, ids: &[TodoId]) -> Vec<TodoId> {
        let group = |status: Status| match status {
            Status::InProgress => 0,
            Status::Testing => 1,
            Status::Todo => 2,
            Status::Backlog => 3,
            Status::Done | Status::Closed => 4,
        };
        let mut known: Vec<_> = ids
            .iter()
            .filter_map(|id| Some((id, self.item(id)?)))
            .collect();
        // Stable, and the ids come oldest first: age settles what status and priority do not.
        known.sort_by_key(|(_, item)| (group(item.status), item.priority));
        known.into_iter().map(|(id, _)| id.clone()).collect()
    }

    /// The children of `id` as `(finished, total)`, when it has any that are wanted.
    pub fn progress(&self, id: &TodoId) -> Option<(usize, usize)> {
        let item = self.item(id)?;
        // A closed child is not wanted, so nothing is left to do for it: it leaves the count.
        let wanted: Vec<_> = item
            .children
            .iter()
            .filter_map(|child| self.item(child))
            .filter(|child| child.status != Status::Closed)
            .collect();
        if wanted.is_empty() {
            return None;
        }
        let finished = wanted
            .iter()
            .filter(|child| child.status == Status::Done)
            .count();
        Some((finished, wanted.len()))
    }

    pub fn linked_to(&self, node: &crate::conversation::NodeId) -> &[TodoId] {
        self.by_node.get(node).map_or(&[], Vec::as_slice)
    }

    fn item_dir(&self, id: &TodoId) -> Result<camino::Utf8PathBuf, Error> {
        if self.dir.as_str().is_empty() {
            return Err(Error::Refused("no todo directory".to_string()));
        }
        Ok(self.dir.join(id.as_str()))
    }

    pub fn body(&self, id: &TodoId) -> String {
        self.item_dir(id)
            .ok()
            .and_then(|dir| std::fs::read_to_string(dir.join(BODY)).ok())
            .unwrap_or_default()
    }

    /// The item's log, oldest first.
    pub fn log(&self, id: &TodoId) -> Vec<log::Entry> {
        self.item_dir(id)
            .map(|dir| log::read_all(&dir))
            .unwrap_or_default()
    }

    /// The id a person or an agent typed: with or without the `todo-` prefix, exact or
    /// the start of several. An exact id is always that item, whatever siblings it has.
    pub fn resolve(&self, input: &str) -> Result<Resolved, String> {
        let input = input.trim();
        if crate::util::time::parse_utc_stamp(input).is_some() {
            return Err(format!(
                "`{input}` is a conversation node id, not a todo id; todo ids look like \
                 todo-YYYY-MM-DD-HH-MM"
            ));
        }
        let name = if input.starts_with(ID_PREFIX) {
            input.to_string()
        } else {
            format!("{ID_PREFIX}{input}")
        };
        let not_found = || {
            format!("no todo item `{input}`; ids look like todo-YYYY-MM-DD-HH-MM, in local time")
        };
        if name.len() == ID_PREFIX.len() {
            return Err(not_found());
        }
        let exact = TodoId::new(&name);
        if self.items.contains_key(&exact) {
            return Ok(Resolved::One(exact));
        }
        let mut matches: Vec<TodoId> = self
            .items
            .keys()
            .filter(|id| id.as_str().starts_with(&name))
            .cloned()
            .collect();
        matches.sort();
        match matches.len() {
            0 => Err(not_found()),
            1 => Ok(Resolved::One(matches.remove(0))),
            _ => Ok(Resolved::Candidates(matches)),
        }
    }

    pub fn same_minute(&self, id: &TodoId) -> Vec<TodoId> {
        let minute = id.order().0;
        let mut ids: Vec<TodoId> = self
            .items
            .keys()
            .filter(|other| *other != id && other.order().0 == minute)
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    fn known(&self, id: &TodoId) -> Result<&Item, Error> {
        self.items
            .get(id)
            .map_or_else(|| refused(format!("unknown todo item {id}")), Ok)
    }

    /// Metadata goes last: a failed write can leave events and texts ahead of it, never the reverse.
    fn save(
        &self,
        id: &TodoId,
        next: &mut Item,
        now_secs: i64,
        mut entries: Vec<log::Entry>,
        text_files: &[(&str, String)],
    ) -> Result<(), Error> {
        let dir = self.item_dir(id)?;
        next.updated = crate::util::time::utc_stamp(now_secs);
        let first = log::next_seq(&dir, next.log_seq);
        for (seq, entry) in (first..).zip(entries.iter_mut()) {
            entry.seq = seq;
            next.log_seq = seq;
        }
        std::fs::create_dir_all(&dir)?;
        for entry in &entries {
            log::append(&dir, entry)?;
        }
        for (name, text) in text_files {
            crate::util::fs::write_atomic(&dir.join(name), text)?;
        }
        crate::util::fs::write_atomic(&dir.join(METADATA), &next.metadata_text())?;
        Ok(())
    }

    fn replace(&mut self, id: &TodoId, next: Item) {
        self.items.insert(id.clone(), next);
        self.touch();
    }

    /// Creates an item. The first free minute-stamped id is used.
    pub fn create(
        &mut self,
        now_secs: i64,
        new: &NewItem<'_>,
        origin: &Origin,
    ) -> Result<TodoId, Error> {
        Self::check_title(new.title)?;
        let title = crate::util::text::single_line(new.title);
        let reason = new
            .priority_reason
            .map(crate::util::text::single_line)
            .filter(|r| !r.is_empty());
        if origin.actor == Actor::Agent && reason.is_none() {
            return refused("give a reason for the priority");
        }
        if let Some(parent) = new.parent {
            self.known(parent)?;
        }
        let stamp = format!(
            "{ID_PREFIX}{}",
            crate::util::time::local_stamp(
                now_secs,
                crate::util::time::local_offset_secs(now_secs)
            )
        );
        // Refuses a store without a directory before any id is tried.
        self.item_dir(&TodoId::new(&stamp))?;
        let id = TodoId::new(&crate::util::text::next_free_id(&stamp, |id| {
            self.items.contains_key(&TodoId::new(id)) || self.dir.join(id).exists()
        }));
        let mut item = Item::blank(crate::util::time::utc_stamp(now_secs), origin.actor);
        item.status = match origin.actor {
            Actor::User => Status::Todo,
            Actor::Agent => Status::Backlog,
        };
        item.parent = new.parent.cloned();
        item.title = title;
        item.summary = crate::util::text::single_line(new.summary);
        item.body_hash = body_hash(new.body);
        if !item.summary.is_empty() {
            item.summarized_body = Some(item.body_hash.clone());
        }
        item.priority = new.priority;
        item.priority_reason = reason;
        let dir = self.item_dir(&id)?;
        let building = dir.with_file_name(format!(".{id}.tmp"));
        let written = (|| -> std::io::Result<()> {
            let _ = std::fs::remove_dir_all(&building);
            std::fs::create_dir_all(&building)?;
            std::fs::write(building.join(TITLE), &item.title)?;
            std::fs::write(building.join(SUMMARY), &item.summary)?;
            std::fs::write(building.join(BODY), new.body)?;
            std::fs::write(building.join(METADATA), item.metadata_text())?;
            std::fs::rename(&building, &dir)
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_dir_all(&building);
            return Err(e.into());
        }
        self.touch();
        match new.parent.and_then(|parent| self.items.get_mut(parent)) {
            Some(parent) => {
                parent.children.push(id.clone());
                parent.children.sort();
            }
            None => {
                self.roots.push(id.clone());
                self.roots.sort();
            }
        }
        self.items.insert(id.clone(), item);
        Ok(id)
    }

    fn check_title(title: &str) -> Result<(), Error> {
        if crate::util::text::single_line(title).is_empty() {
            return refused("a todo item needs a title");
        }
        Ok(())
    }

    fn check_status(
        item: &Item,
        status: Status,
        reason: Option<&str>,
        origin: &Origin,
    ) -> Result<(), Error> {
        if item.status == status
            && (origin.actor == Actor::Agent || item.status_set_by == Actor::User)
        {
            return Ok(());
        }
        if origin.actor == Actor::Agent {
            if reason.is_none_or(|r| r.trim().is_empty()) {
                return refused("give a reason for the status change");
            }
            if item.status == Status::Closed && item.status_set_by == Actor::User {
                return refused(
                    "the user closed this item; only the user may reopen it. \
                     Leave a comment if you think it should be reopened",
                );
            }
        }
        Ok(())
    }

    fn check_priority(item: &Item, reason: Option<&str>, origin: &Origin) -> Result<(), Error> {
        if origin.actor == Actor::Agent {
            if reason.is_none_or(|r| r.trim().is_empty()) {
                return refused("give a reason for the priority change");
            }
            if item.priority_set_by == Actor::User {
                return refused(
                    "the user set this priority; only the user may change it. \
                     Leave a comment if you think it is wrong",
                );
            }
        }
        Ok(())
    }

    fn check_move(&self, id: &TodoId, parent: Option<&TodoId>) -> Result<(), Error> {
        let Some(parent) = parent else {
            return Ok(());
        };
        self.known(parent)?;
        let mut ancestor = Some(parent);
        while let Some(current) = ancestor {
            if current == id {
                return refused("an item cannot be moved under itself or its own children");
            }
            ancestor = self
                .items
                .get(current)
                .and_then(|item| item.parent.as_ref());
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        id: &TodoId,
        changes: &Changes<'_>,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<Vec<&'static str>, Error> {
        let item = self.known(id)?;
        let mut next = item.clone();
        let old_parent = item.parent.clone();
        let mut done: Vec<&'static str> = Vec::new();
        let mut events: Vec<String> = Vec::new();
        let mut text_files: Vec<(&str, String)> = Vec::new();

        if let Some(parent) = changes.parent
            && item.parent.as_ref() != parent
        {
            self.check_move(id, parent)?;
            events.push(format!(
                "moved from {} to {}",
                item.parent.as_ref().map_or("the top level", TodoId::as_str),
                parent.map_or("the top level", TodoId::as_str)
            ));
            next.parent = parent.cloned();
            done.push("parent");
        }
        if let Some(title) = changes.title {
            Self::check_title(title)?;
            let title = crate::util::text::single_line(title);
            if title != item.title {
                next.title = title;
                text_files.push((TITLE, next.title.clone()));
                events.push("title edited".to_string());
                done.push("title");
            }
        }
        if let Some(summary) = changes.summary {
            let summary = crate::util::text::single_line(summary);
            if summary != item.summary {
                next.summary = summary;
                text_files.push((SUMMARY, next.summary.clone()));
                events.push("summary edited".to_string());
                done.push("summary");
            }
        }
        if let Some(body) = changes.body
            && body != self.body(id)
        {
            text_files.push((BODY, body.to_string()));
            next.body_hash = body_hash(body);
            events.push("body edited".to_string());
            done.push("body");
        }
        let written_for = match (changes.summary_of, changes.body, changes.summary) {
            (Some(hash), ..) => Some(hash.to_string()),
            (None, Some(_), Some(_)) if !next.summary.is_empty() => Some(next.body_hash.clone()),
            _ => None,
        };
        let mut fingerprint_moved = false;
        if let Some(hash) = written_for
            && next.summarized_body.as_ref() != Some(&hash)
        {
            next.summarized_body = Some(hash);
            fingerprint_moved = true;
        }
        if let Some(priority) = changes.priority {
            Self::check_priority(item, changes.priority_reason, origin)?;
            let reason = changes
                .priority_reason
                .map(crate::util::text::single_line)
                .filter(|r| !r.is_empty());
            let unchanged = item.priority == priority
                && item.priority_reason == reason
                && (origin.actor == Actor::Agent || item.priority_set_by == Actor::User);
            if !unchanged {
                events.push(change_text(
                    "priority",
                    item.priority.as_str(),
                    priority.as_str(),
                    reason.as_deref(),
                ));
                next.priority = priority;
                next.priority_reason = reason;
                next.priority_set_by = origin.actor;
                done.push("priority");
            }
        }
        if let Some(status) = changes.status {
            Self::check_status(item, status, changes.status_reason, origin)?;
            // Confirming a value the agent set still takes ownership for the user.
            let unchanged = item.status == status
                && (origin.actor == Actor::Agent || item.status_set_by == Actor::User);
            if !unchanged {
                let reason = changes
                    .status_reason
                    .map(crate::util::text::single_line)
                    .filter(|r| !r.is_empty());
                events.push(change_text(
                    "status",
                    item.status.as_str(),
                    status.as_str(),
                    reason.as_deref(),
                ));
                next.status = status;
                next.status_set_by = origin.actor;
                next.status_changed = crate::util::time::utc_stamp(now_secs);
                done.push("status");
            }
        }
        if done.is_empty() && !fingerprint_moved {
            return Ok(done);
        }

        let entries = if changes.silent {
            Vec::new()
        } else {
            events
                .into_iter()
                .map(|text| event_entry(origin, now_secs, text))
                .collect()
        };
        self.save(id, &mut next, now_secs, entries, &text_files)?;
        if changes.parent.is_some() && done.contains(&"parent") {
            match old_parent.as_ref().and_then(|old| self.items.get_mut(old)) {
                Some(old) => old.children.retain(|child| child != id),
                None => self.roots.retain(|root| root != id),
            }
            match next
                .parent
                .as_ref()
                .and_then(|parent| self.items.get_mut(parent))
            {
                Some(parent) => {
                    parent.children.push(id.clone());
                    parent.children.sort();
                }
                None => {
                    self.roots.push(id.clone());
                    self.roots.sort();
                }
            }
        }
        self.replace(id, next);
        Ok(done)
    }

    #[cfg(test)]
    pub fn set_status(
        &mut self,
        id: &TodoId,
        status: Status,
        reason: Option<&str>,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<(), Error> {
        let changes = Changes {
            status: Some(status),
            status_reason: reason,
            ..Changes::default()
        };
        self.apply(id, &changes, origin, now_secs).map(|_| ())
    }

    #[cfg(test)]
    pub fn set_priority(
        &mut self,
        id: &TodoId,
        priority: Priority,
        reason: Option<&str>,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<(), Error> {
        let changes = Changes {
            priority: Some(priority),
            priority_reason: reason,
            ..Changes::default()
        };
        self.apply(id, &changes, origin, now_secs).map(|_| ())
    }

    pub fn set_title(
        &mut self,
        id: &TodoId,
        title: &str,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<(), Error> {
        let changes = Changes {
            title: Some(title),
            ..Changes::default()
        };
        self.apply(id, &changes, origin, now_secs).map(|_| ())
    }

    #[cfg(test)]
    pub fn set_summary(
        &mut self,
        id: &TodoId,
        summary: &str,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<(), Error> {
        let changes = Changes {
            summary: Some(summary),
            ..Changes::default()
        };
        self.apply(id, &changes, origin, now_secs).map(|_| ())
    }

    pub fn set_body(
        &mut self,
        id: &TodoId,
        body: &str,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<(), Error> {
        let changes = Changes {
            body: Some(body),
            ..Changes::default()
        };
        self.apply(id, &changes, origin, now_secs).map(|_| ())
    }

    /// Links a conversation node to the item; linking twice does nothing.
    pub fn link_node(
        &mut self,
        id: &TodoId,
        node: &crate::conversation::NodeId,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<(), Error> {
        let item = self.known(id)?;
        if item.nodes.contains(node) {
            return Ok(());
        }
        let mut next = item.clone();
        next.nodes.push(node.clone());
        let text = format!("linked conversation {}", node.as_str());
        self.save(
            id,
            &mut next,
            now_secs,
            vec![event_entry(origin, now_secs, text)],
            &[],
        )?;
        let linked = self.by_node.entry(node.clone()).or_default();
        linked.push(id.clone());
        linked.sort();
        self.replace(id, next);
        Ok(())
    }

    pub fn add_comment(
        &mut self,
        id: &TodoId,
        text: &str,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<u32, Error> {
        let mut next = self.known(id)?.clone();
        let text = text.trim();
        if text.is_empty() {
            return refused("a comment cannot be empty");
        }
        let entry = log::Entry {
            seq: 0,
            kind: log::EntryKind::Comment,
            author: origin.actor,
            node: origin.node.clone(),
            created: crate::util::time::utc_stamp(now_secs),
            edited: None,
            text: text.to_string(),
        };
        self.save(id, &mut next, now_secs, vec![entry], &[])?;
        let seq = next.log_seq;
        self.replace(id, next);
        Ok(seq)
    }

    pub fn edit_comment(
        &mut self,
        id: &TodoId,
        seq: u32,
        text: &str,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<(), Error> {
        let mut next = self.known(id)?.clone();
        let mut entry = self.editable_comment(id, seq, origin, "edit")?;
        let text = text.trim();
        if text.is_empty() {
            return refused("a comment cannot be empty");
        }
        if text == entry.text {
            return Ok(());
        }
        entry.text = text.to_string();
        entry.edited = Some(crate::util::time::utc_stamp(now_secs));
        log::append(&self.item_dir(id)?, &entry)?;
        self.save(id, &mut next, now_secs, Vec::new(), &[])?;
        self.replace(id, next);
        Ok(())
    }

    pub fn delete_comment(
        &mut self,
        id: &TodoId,
        seq: u32,
        origin: &Origin,
        now_secs: i64,
    ) -> Result<(), Error> {
        let mut next = self.known(id)?.clone();
        self.editable_comment(id, seq, origin, "delete")?;
        log::remove(&self.item_dir(id)?, seq)?;
        self.save(id, &mut next, now_secs, Vec::new(), &[])?;
        self.replace(id, next);
        Ok(())
    }

    /// Removes an item and its sub-items, never the conversations linked to them.
    /// Directories go deepest first, so an interrupted delete leaves a list that still
    /// loads. Returns the removed ids.
    pub fn delete(&mut self, id: &TodoId, origin: &Origin) -> Result<Vec<TodoId>, Error> {
        if origin.actor != Actor::User {
            return refused("only the user may delete a todo item".to_string());
        }
        self.known(id)?;
        let removed = self.subtree(id);
        for gone in removed.iter().rev() {
            let dir = self.item_dir(gone)?;
            match std::fs::remove_dir_all(&dir) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(Error::Io(error));
                }
                _ => {}
            }
        }
        match self
            .items
            .get(id)
            .and_then(|item| item.parent.clone())
            .and_then(|parent| self.items.get_mut(&parent))
        {
            Some(parent) => parent.children.retain(|child| child != id),
            None => self.roots.retain(|root| root != id),
        }
        for gone in &removed {
            self.items.remove(gone);
        }
        self.by_node.retain(|_, linked| {
            linked.retain(|todo| !removed.contains(todo));
            !linked.is_empty()
        });
        self.touch();
        Ok(removed)
    }

    /// The item and everything below it, parents before their children.
    pub fn subtree(&self, id: &TodoId) -> Vec<TodoId> {
        let mut out = Vec::new();
        let mut pending = vec![id.clone()];
        while let Some(current) = pending.pop() {
            if let Some(item) = self.items.get(&current) {
                pending.extend(item.children.iter().rev().cloned());
                out.push(current);
            }
        }
        out
    }

    fn editable_comment(
        &self,
        id: &TodoId,
        seq: u32,
        origin: &Origin,
        verb: &str,
    ) -> Result<log::Entry, Error> {
        if origin.actor != Actor::User {
            return refused(format!("only the user may {verb} a comment"));
        }
        let Some(entry) = log::read_one(&self.item_dir(id)?, seq) else {
            return refused(format!("{id} has no log entry {seq}"));
        };
        if entry.kind != log::EntryKind::Comment {
            return refused(format!("entry {seq} is an event, and events cannot change"));
        }
        Ok(entry)
    }
}

fn event_entry(origin: &Origin, now_secs: i64, text: String) -> log::Entry {
    log::Entry {
        seq: 0,
        kind: log::EntryKind::Event,
        author: origin.actor,
        node: origin.node.clone(),
        created: crate::util::time::utc_stamp(now_secs),
        edited: None,
        text,
    }
}

fn change_text(what: &str, old: &str, new: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("{what} {old} -> {new}: {reason}"),
        None => format!("{what} {old} -> {new}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: i64 = 1_796_126_400;

    fn new<'a>(title: &'a str) -> NewItem<'a> {
        NewItem {
            parent: None,
            title,
            summary: "sum",
            body: "the body",
            priority: Priority::P2,
            priority_reason: Some("default"),
        }
    }

    fn agent() -> Origin {
        Origin::agent(Some(&crate::conversation::NodeId::new(
            "2026-10-05T14-32-07Z",
        )))
    }

    fn store() -> (tempfile::TempDir, TodoStore) {
        let (tmp, root) = crate::util::test_support::temp_root();
        (tmp, TodoStore::load(&root.join("todos")))
    }

    fn set_parent(
        store: &mut TodoStore,
        id: &TodoId,
        parent: Option<&TodoId>,
        origin: &Origin,
    ) -> Result<(), Error> {
        let changes = Changes {
            parent: Some(parent),
            ..Changes::default()
        };
        store.apply(id, &changes, origin, NOON).map(|_| ())
    }

    fn refusal(result: Result<(), Error>) -> String {
        match result {
            Err(Error::Refused(reason)) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn events(store: &TodoStore, id: &TodoId) -> Vec<String> {
        store
            .log(id)
            .into_iter()
            .filter(|entry| entry.kind == log::EntryKind::Event)
            .map(|entry| entry.text)
            .collect()
    }

    #[test]
    fn ids_are_the_local_minute_with_suffixes_for_the_same_minute() {
        let (_tmp, mut store) = store();
        let stamp = format!(
            "todo-{}",
            crate::util::time::local_stamp(NOON, crate::util::time::local_offset_secs(NOON))
        );
        let first = store.create(NOON, &new("a"), &Origin::user()).unwrap();
        let second = store.create(NOON + 5, &new("b"), &Origin::user()).unwrap();
        let third = store.create(NOON + 9, &new("c"), &Origin::user()).unwrap();
        assert_eq!(first.as_str(), stamp);
        assert_eq!(second.as_str(), format!("{stamp}-2"));
        assert_eq!(third.as_str(), format!("{stamp}-3"));
    }

    #[test]
    fn resolve_takes_the_prefix_or_not_and_names_the_candidates() {
        let (_tmp, mut store) = store();
        let first = store.create(NOON, &new("a"), &Origin::user()).unwrap();
        let second = store.create(NOON, &new("b"), &Origin::user()).unwrap();
        let bare = first.as_str().strip_prefix("todo-").unwrap();
        assert_eq!(
            store.resolve(first.as_str()),
            Ok(Resolved::One(first.clone()))
        );
        assert_eq!(store.resolve(bare), Ok(Resolved::One(first.clone())));
        assert_eq!(store.same_minute(&first), std::slice::from_ref(&second));
        assert_eq!(store.same_minute(&second), std::slice::from_ref(&first));
        assert_eq!(
            store.resolve(&format!(" {bare}-2 ")),
            Ok(Resolved::One(second.clone()))
        );
        let minute = &first.as_str()[..first.as_str().len() - 2];
        assert_eq!(
            store.resolve(minute),
            Ok(Resolved::Candidates(vec![first, second]))
        );
    }

    #[test]
    fn a_deleted_comments_number_is_never_handed_out_again() {
        let (tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let first = store.add_comment(&id, "a", &Origin::user(), NOON).unwrap();
        store
            .delete_comment(&id, first, &Origin::user(), NOON)
            .unwrap();
        assert_eq!(
            store.add_comment(&id, "b", &Origin::user(), NOON).unwrap(),
            first + 1
        );
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        let mut reloaded = TodoStore::load(&dir);
        reloaded
            .delete_comment(&id, first + 1, &Origin::user(), NOON)
            .unwrap();
        assert_eq!(
            reloaded
                .add_comment(&id, "c", &Origin::user(), NOON)
                .unwrap(),
            first + 2
        );
    }

    #[test]
    fn a_summary_is_stale_until_one_is_written_for_the_current_body() {
        let (tmp, mut store) = store();
        let described = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let bare = store
            .create(
                NOON + 60,
                &NewItem {
                    summary: "",
                    ..new("u")
                },
                &agent(),
            )
            .unwrap();
        assert!(!store.item(&described).unwrap().summary_stale());
        assert!(store.item(&bare).unwrap().summary_stale());

        store
            .set_body(&described, "another body", &Origin::user(), NOON)
            .unwrap();
        assert!(store.item(&described).unwrap().summary_stale());
        assert_eq!(store.stale_summaries(), [described.clone(), bare.clone()]);

        let both = Changes {
            body: Some("a third body"),
            summary: Some("new sum"),
            ..Changes::default()
        };
        store.apply(&described, &both, &agent(), NOON).unwrap();
        assert!(!store.item(&described).unwrap().summary_stale());

        let hash = body_hash("the body");
        let model = Changes {
            summary: Some("sum"),
            summary_of: Some(&hash),
            silent: true,
            ..Changes::default()
        };
        store.apply(&bare, &model, &agent(), NOON).unwrap();
        assert!(!store.item(&bare).unwrap().summary_stale());
        let kept = Changes {
            summary: Some("sum"),
            summary_of: Some(&hash),
            silent: true,
            ..Changes::default()
        };
        assert!(
            store
                .apply(&bare, &kept, &agent(), NOON)
                .unwrap()
                .is_empty()
        );

        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        let reloaded = TodoStore::load(&dir);
        assert!(reloaded.stale_summaries().is_empty());
    }

    #[test]
    fn a_summary_written_for_an_older_body_leaves_the_item_stale() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let old = body_hash("the body");
        store
            .set_body(&id, "changed meanwhile", &Origin::user(), NOON)
            .unwrap();
        let model = Changes {
            summary: Some("about the old body"),
            summary_of: Some(&old),
            silent: true,
            ..Changes::default()
        };
        store.apply(&id, &model, &agent(), NOON).unwrap();
        assert!(store.item(&id).unwrap().summary_stale());
    }

    #[test]
    fn a_blank_summary_given_with_a_body_leaves_the_item_stale() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let blank = Changes {
            body: Some("another body"),
            summary: Some(""),
            ..Changes::default()
        };
        store.apply(&id, &blank, &agent(), NOON).unwrap();
        assert!(store.item(&id).unwrap().summary_stale());
    }

    #[test]
    fn a_summary_is_kept_on_one_line_like_the_title() {
        let (_tmp, mut store) = store();
        let mut item = new("t");
        item.summary = "first\n  second";
        let id = store.create(NOON, &item, &Origin::user()).unwrap();
        assert_eq!(store.item(&id).unwrap().summary, "first second");
        store
            .set_summary(&id, "one\n\ntwo ", &Origin::user(), NOON)
            .unwrap();
        assert_eq!(store.item(&id).unwrap().summary, "one two");

        let dir = store.item_dir(&id).unwrap();
        std::fs::write(dir.join(SUMMARY), "kept\nby hand").unwrap();
        let mut reloaded = TodoStore::load(dir.parent().unwrap());
        assert_eq!(reloaded.item(&id).unwrap().summary, "kept by hand");
        let before = reloaded.log(&id).len();
        reloaded
            .set_summary(&id, "kept by hand", &Origin::user(), NOON)
            .unwrap();
        assert_eq!(reloaded.log(&id).len(), before);
    }

    #[test]
    fn an_edit_that_changes_nothing_records_no_event() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let user = Origin::user();
        store.set_title(&id, "t", &user, NOON).unwrap();
        store.set_summary(&id, " sum ", &user, NOON).unwrap();
        store.set_body(&id, "the body", &user, NOON).unwrap();
        assert!(store.log(&id).is_empty());
        store.set_body(&id, "other", &user, NOON).unwrap();
        assert_eq!(events(&store, &id), ["body edited"]);
    }

    #[test]
    fn a_failed_write_leaves_the_list_as_it_was() {
        let (tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let metadata = tmp.path().join("todos").join(id.as_str()).join(METADATA);
        std::fs::remove_file(&metadata).unwrap();
        std::fs::create_dir(&metadata).unwrap();
        assert!(
            store
                .set_status(&id, Status::Done, None, &Origin::user(), NOON)
                .is_err()
        );
        assert_eq!(store.item(&id).unwrap().status, Status::Todo);
    }

    #[test]
    fn a_change_whose_event_cannot_be_written_leaves_the_disk_as_it_was() {
        let (tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let log_dir = tmp
            .path()
            .join("todos")
            .join(id.as_str())
            .join(log::LOG_DIR);
        std::fs::write(&log_dir, "").unwrap();
        let user = Origin::user();
        assert!(store.set_title(&id, "other", &user, NOON).is_err());
        assert!(store.set_summary(&id, "other", &user, NOON).is_err());
        assert!(store.set_body(&id, "other", &user, NOON).is_err());
        assert!(
            store
                .set_status(&id, Status::Done, None, &user, NOON + 60)
                .is_err()
        );
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        let reloaded = TodoStore::load(&dir);
        let item = reloaded.item(&id).unwrap();
        assert_eq!((item.title.as_str(), item.summary.as_str()), ("t", "sum"));
        assert_eq!(item.status, Status::Todo);
        assert_eq!(item.updated, store.item(&id).unwrap().updated);
        assert_eq!(reloaded.body(&id), "the body");
    }

    #[test]
    fn no_half_written_item_is_left_behind() {
        let (tmp, mut store) = store();
        store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let names: Vec<String> = std::fs::read_dir(tmp.path().join("todos"))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        assert!(
            names.iter().all(|name| name.starts_with("todo-")),
            "{names:?}"
        );
    }

    #[test]
    fn an_exact_minute_alone_is_one_item() {
        let (_tmp, mut store) = store();
        let only = store.create(NOON, &new("a"), &Origin::user()).unwrap();
        assert_eq!(store.resolve(only.as_str()), Ok(Resolved::One(only)));
    }

    #[test]
    fn an_empty_id_matches_no_item_even_when_there_is_only_one() {
        let (_tmp, mut store) = store();
        store.create(NOON, &new("a"), &Origin::user()).unwrap();
        assert!(store.resolve("").is_err());
        assert!(store.resolve("todo-").is_err());
        assert!(store.resolve("  ").is_err());
    }

    #[test]
    fn resolve_explains_a_missing_id_and_a_node_id() {
        let (_tmp, store) = store();
        let missing = store.resolve("2026-01-01-00-00").unwrap_err();
        assert!(missing.contains("todo-YYYY-MM-DD-HH-MM"), "{missing}");
        let node = store.resolve("2026-10-05T14-32-07Z").unwrap_err();
        assert!(node.contains("conversation node id"), "{node}");
    }

    #[test]
    fn an_item_round_trips_through_the_disk() {
        let (tmp, mut store) = store();
        let parent = store.create(NOON, &new("parent"), &Origin::user()).unwrap();
        let child = store
            .create(
                NOON + 60,
                &NewItem {
                    parent: Some(&parent),
                    ..new("child")
                },
                &agent(),
            )
            .unwrap();
        let node = crate::conversation::NodeId::new("2026-10-05T14-32-07Z");
        store.link_node(&child, &node, &agent(), NOON + 61).unwrap();
        store
            .set_priority(
                &child,
                Priority::P1,
                Some("breaks reads"),
                &agent(),
                NOON + 62,
            )
            .unwrap();
        store
            .add_comment(&child, "found it", &agent(), NOON + 63)
            .unwrap();

        let reloaded =
            TodoStore::load(&camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap());
        assert_eq!(reloaded.roots(), std::slice::from_ref(&parent));
        let item = reloaded.item(&child).unwrap();
        assert_eq!(item.parent.as_ref(), Some(&parent));
        assert_eq!(item.title, "child");
        assert_eq!(item.summary, "sum");
        assert_eq!(item.status, Status::Backlog);
        assert_eq!(item.status_set_by, Actor::Agent);
        assert_eq!(item.priority, Priority::P1);
        assert_eq!(item.priority_reason.as_deref(), Some("breaks reads"));
        assert_eq!(item.created, crate::util::time::utc_stamp(NOON + 60));
        assert_eq!(item.updated, crate::util::time::utc_stamp(NOON + 63));
        assert_eq!(item.nodes, std::slice::from_ref(&node));
        assert_eq!(
            reloaded.item(&parent).unwrap().children,
            std::slice::from_ref(&child)
        );
        assert_eq!(reloaded.body(&child), "the body");
        assert_eq!(reloaded.linked_to(&node), [child]);
    }

    #[test]
    fn status_follows_the_creator() {
        let (_tmp, mut store) = store();
        let by_user = store.create(NOON, &new("u"), &Origin::user()).unwrap();
        let by_agent = store.create(NOON, &new("a"), &agent()).unwrap();
        assert_eq!(store.item(&by_user).unwrap().status, Status::Todo);
        assert_eq!(store.item(&by_agent).unwrap().status, Status::Backlog);
    }

    #[test]
    fn an_agent_must_give_a_reason() {
        let (_tmp, mut store) = store();
        let missing = NewItem {
            priority_reason: None,
            ..new("t")
        };
        assert!(store.create(NOON, &missing, &agent()).is_err());
        assert!(store.create(NOON, &missing, &Origin::user()).is_ok());
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        let no_reason = refusal(store.set_status(&id, Status::Todo, Some("  "), &agent(), NOON));
        assert!(no_reason.contains("reason"));
        assert!(
            store
                .set_priority(&id, Priority::P0, None, &agent(), NOON)
                .is_err()
        );
        store
            .set_status(&id, Status::Todo, None, &Origin::user(), NOON)
            .unwrap();
    }

    #[test]
    fn an_agent_cannot_reopen_what_the_user_closed_nor_change_the_users_priority() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        store
            .set_status(&id, Status::Closed, None, &Origin::user(), NOON)
            .unwrap();
        store
            .set_priority(&id, Priority::P4, None, &Origin::user(), NOON)
            .unwrap();
        let reopen = refusal(store.set_status(&id, Status::Todo, Some("why not"), &agent(), NOON));
        assert!(reopen.contains("closed"), "{reopen}");
        let reprioritize =
            refusal(store.set_priority(&id, Priority::P0, Some("urgent"), &agent(), NOON));
        assert!(reprioritize.contains("priority"), "{reprioritize}");
        assert_eq!(store.item(&id).unwrap().status, Status::Closed);
        assert_eq!(store.item(&id).unwrap().priority, Priority::P4);
        store
            .set_status(&id, Status::Todo, None, &Origin::user(), NOON)
            .unwrap();
        store
            .set_status(&id, Status::Done, Some("shipped"), &agent(), NOON)
            .unwrap();
    }

    #[test]
    fn the_user_confirming_the_current_status_takes_ownership_of_it() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        store
            .set_status(&id, Status::Closed, Some("noise"), &agent(), NOON)
            .unwrap();
        store
            .set_status(&id, Status::Closed, None, &Origin::user(), NOON)
            .unwrap();
        let refused = refusal(store.set_status(&id, Status::Todo, Some("again"), &agent(), NOON));
        assert!(refused.contains("closed"), "{refused}");
        assert_eq!(store.item(&id).unwrap().status, Status::Closed);
    }

    #[test]
    fn the_user_confirming_the_current_priority_takes_ownership_of_it() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        let current = store.item(&id).unwrap().clone();
        store
            .set_priority(
                &id,
                current.priority,
                current.priority_reason.as_deref(),
                &Origin::user(),
                NOON,
            )
            .unwrap();
        let refused =
            refusal(store.set_priority(&id, Priority::P0, Some("urgent"), &agent(), NOON));
        assert!(refused.contains("user"), "{refused}");
    }

    #[test]
    fn load_cuts_a_parent_loop_so_every_item_is_reachable() {
        let (tmp, mut store) = store();
        let a = store.create(NOON, &new("a"), &Origin::user()).unwrap();
        let b = store.create(NOON + 60, &new("b"), &Origin::user()).unwrap();
        let dir = tmp.path().join("todos");
        for (id, parent) in [(&a, &b), (&b, &a)] {
            let path = dir.join(id.as_str()).join(METADATA);
            let text = std::fs::read_to_string(&path).unwrap();
            let text: String = text
                .lines()
                .filter(|line| !line.starts_with("parent:"))
                .map(|line| format!("{line}\n"))
                .collect();
            std::fs::write(path, format!("parent: {parent}\n{text}")).unwrap();
        }
        let mut loaded = TodoStore::load(&camino::Utf8PathBuf::from_path_buf(dir).unwrap());
        assert_eq!(loaded.roots().len(), 1);
        let root = loaded.roots()[0].clone();
        let other = if root == a { &b } else { &a };
        assert_eq!(
            loaded.item(&root).unwrap().children,
            std::slice::from_ref(other)
        );
        let refused = refusal(set_parent(&mut loaded, &root, Some(other), &Origin::user()));
        assert!(refused.contains("under itself"), "{refused}");
    }

    #[test]
    fn an_agent_may_close_and_reopen_what_it_filed() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        store
            .set_status(&id, Status::Closed, Some("not an issue"), &agent(), NOON)
            .unwrap();
        store
            .set_status(&id, Status::Todo, Some("it is one"), &agent(), NOON)
            .unwrap();
    }

    #[test]
    fn every_mutation_leaves_an_event_with_who_and_why() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        let other = store.create(NOON, &new("o"), &agent()).unwrap();
        let node = crate::conversation::NodeId::new("2026-10-05T14-32-07Z");
        let user = Origin::user();
        store
            .set_status(&id, Status::Todo, Some("real"), &agent(), NOON)
            .unwrap();
        store
            .set_priority(&id, Priority::P1, Some("blocks"), &agent(), NOON)
            .unwrap();
        store.set_title(&id, "new title", &user, NOON).unwrap();
        store.set_summary(&id, "new summary", &user, NOON).unwrap();
        store.set_body(&id, "new body", &agent(), NOON).unwrap();
        store.link_node(&id, &node, &agent(), NOON).unwrap();
        set_parent(&mut store, &id, Some(&other), &user).unwrap();
        assert_eq!(
            events(&store, &id),
            [
                "status backlog -> todo: real".to_string(),
                "priority P2 -> P1: blocks".to_string(),
                "title edited".to_string(),
                "summary edited".to_string(),
                "body edited".to_string(),
                format!("linked conversation {}", node.as_str()),
                format!("moved from the top level to {other}"),
            ]
        );
        let log = store.log(&id);
        assert_eq!(log[0].author, Actor::Agent);
        assert_eq!(log[0].node.as_deref(), Some("2026-10-05T14-32-07Z"));
        assert_eq!(log[2].author, Actor::User);
        assert_eq!(log[2].node, None);
        assert_eq!(store.body(&id), "new body");
    }

    #[test]
    fn an_agent_without_a_node_records_no_node() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::agent(None)).unwrap();
        store
            .add_comment(&id, "hi", &Origin::agent(None), NOON)
            .unwrap();
        let entry = store.log(&id).remove(0);
        assert_eq!(entry.author, Actor::Agent);
        assert_eq!(entry.node, None);
    }

    #[test]
    fn a_reason_reads_the_same_in_memory_as_on_disk() {
        let (tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        store
            .set_priority(
                &id,
                Priority::P1,
                Some("breaks\n  reads"),
                &Origin::user(),
                NOON,
            )
            .unwrap();
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        assert_eq!(
            store.item(&id).unwrap().priority_reason.as_deref(),
            Some("breaks reads")
        );
        assert_eq!(
            TodoStore::load(&dir)
                .item(&id)
                .unwrap()
                .priority_reason
                .as_deref(),
            Some("breaks reads")
        );
    }

    #[test]
    fn the_tenth_item_of_a_minute_stays_after_the_ninth_on_reload() {
        let (tmp, mut store) = store();
        let ids: Vec<TodoId> = (0..11)
            .map(|_| store.create(NOON, &new("t"), &Origin::user()).unwrap())
            .collect();
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        assert_eq!(TodoStore::load(&dir).roots(), ids.as_slice());
    }

    #[test]
    fn a_clock_step_back_keeps_the_order_the_reload_gives() {
        let (tmp, mut store) = store();
        let later = store
            .create(NOON + 120, &new("later"), &Origin::user())
            .unwrap();
        let earlier = store
            .create(NOON, &new("earlier"), &Origin::user())
            .unwrap();
        assert_eq!(store.roots(), [earlier.clone(), later.clone()]);
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        assert_eq!(TodoStore::load(&dir).roots(), store.roots());
    }

    #[test]
    fn comments_are_the_users_to_edit_and_delete_and_events_are_nobodys() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        store
            .set_status(&id, Status::Todo, Some("real"), &agent(), NOON)
            .unwrap();
        let seq = store.add_comment(&id, "  note  ", &agent(), NOON).unwrap();
        assert_eq!(seq, 2);
        assert!(store.edit_comment(&id, seq, "x", &agent(), NOON).is_err());
        assert!(store.delete_comment(&id, seq, &agent(), NOON).is_err());
        let user = Origin::user();
        assert!(refusal(store.edit_comment(&id, 1, "x", &user, NOON)).contains("event"));
        assert!(refusal(store.delete_comment(&id, 1, &user, NOON)).contains("event"));
        assert!(store.delete_comment(&id, 9, &user, NOON).is_err());
        store
            .edit_comment(&id, seq, "edited", &user, NOON + 5)
            .unwrap();
        let entry = store.log(&id).remove(1);
        assert_eq!(entry.text, "edited");
        assert_eq!(entry.edited, Some(crate::util::time::utc_stamp(NOON + 5)));
        assert_eq!(entry.author, Actor::Agent);
        store
            .edit_comment(&id, seq, "edited", &user, NOON + 9)
            .unwrap();
        assert_eq!(store.log(&id).remove(1).edited, entry.edited);
        store.delete_comment(&id, seq, &user, NOON).unwrap();
        assert_eq!(store.log(&id).len(), 1);
        assert!(store.add_comment(&id, " ", &user, NOON).is_err());
    }

    #[test]
    fn reparenting_refuses_cycles_and_moves_the_item_between_lists() {
        let (_tmp, mut store) = store();
        let a = store.create(NOON, &new("a"), &Origin::user()).unwrap();
        let b = store
            .create(
                NOON,
                &NewItem {
                    parent: Some(&a),
                    ..new("b")
                },
                &Origin::user(),
            )
            .unwrap();
        assert!(set_parent(&mut store, &a, Some(&b), &Origin::user()).is_err());
        assert!(set_parent(&mut store, &a, Some(&a), &Origin::user()).is_err());
        set_parent(&mut store, &b, None, &Origin::user()).unwrap();
        assert_eq!(store.roots(), [a.clone(), b.clone()]);
        assert!(store.item(&a).unwrap().children.is_empty());
        assert_eq!(store.item(&b).unwrap().parent, None);
    }

    #[test]
    fn linking_a_node_twice_changes_nothing_and_a_node_can_link_several_items() {
        let (_tmp, mut store) = store();
        let a = store.create(NOON, &new("a"), &agent()).unwrap();
        let b = store.create(NOON, &new("b"), &agent()).unwrap();
        let node = crate::conversation::NodeId::new("2026-10-05T14-32-07Z");
        store.link_node(&a, &node, &agent(), NOON).unwrap();
        store.link_node(&a, &node, &agent(), NOON).unwrap();
        store.link_node(&b, &node, &agent(), NOON).unwrap();
        assert_eq!(events(&store, &a).len(), 1);
        assert_eq!(store.linked_to(&node), [a, b]);
        assert!(
            store
                .linked_to(&crate::conversation::NodeId::new("other"))
                .is_empty()
        );
    }

    #[test]
    fn linked_items_list_in_the_same_order_after_a_reload() {
        let (tmp, mut store) = store();
        let a = store.create(NOON, &new("a"), &agent()).unwrap();
        let b = store.create(NOON, &new("b"), &agent()).unwrap();
        let node = crate::conversation::NodeId::new("2026-10-05T14-32-07Z");
        store.link_node(&b, &node, &agent(), NOON).unwrap();
        store.link_node(&a, &node, &agent(), NOON).unwrap();
        assert_eq!(store.linked_to(&node), [a.clone(), b.clone()]);
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        assert_eq!(TodoStore::load(&dir).linked_to(&node), [a, b]);
    }

    #[test]
    fn deleting_removes_the_subtree_and_leaves_the_rest_and_the_conversations() {
        let (tmp, mut store) = store();
        let user = Origin::user();
        let keep = store.create(NOON, &new("keep"), &user).unwrap();
        let top = store.create(NOON, &new("top"), &user).unwrap();
        let child = store
            .create(
                NOON,
                &NewItem {
                    parent: Some(&top),
                    ..new("child")
                },
                &user,
            )
            .unwrap();
        let sibling = store
            .create(
                NOON,
                &NewItem {
                    parent: Some(&top),
                    ..new("sibling")
                },
                &user,
            )
            .unwrap();
        let grandchild = store
            .create(
                NOON,
                &NewItem {
                    parent: Some(&child),
                    ..new("grand")
                },
                &user,
            )
            .unwrap();
        let node = crate::conversation::NodeId::new("2026-10-05T14-32-07Z");
        store.link_node(&grandchild, &node, &user, NOON).unwrap();
        store.link_node(&keep, &node, &user, NOON).unwrap();
        let before = store.revision();
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();

        let removed = store.delete(&child, &user).unwrap();
        assert_eq!(removed, [child.clone(), grandchild.clone()]);
        assert_ne!(store.revision(), before);
        assert!(store.item(&child).is_none() && store.item(&grandchild).is_none());
        assert_eq!(
            store.item(&top).unwrap().children,
            std::slice::from_ref(&sibling)
        );
        assert_eq!(store.linked_to(&node), std::slice::from_ref(&keep));
        assert!(!dir.join(child.as_str()).exists());
        assert!(!dir.join(grandchild.as_str()).exists());

        store.delete(&top, &user).unwrap();
        assert_eq!(store.roots(), std::slice::from_ref(&keep));
        assert_eq!(TodoStore::load(&dir).items().count(), 1);
        assert!(store.delete(&top, &user).is_err());
    }

    #[test]
    fn an_agent_may_not_delete_an_item() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let reason = match store.delete(&id, &agent()) {
            Err(Error::Refused(reason)) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert!(reason.contains("only the user"));
        assert!(store.item(&id).is_some());
    }

    #[test]
    fn a_delete_cut_short_leaves_a_list_that_loads() {
        let (tmp, mut store) = store();
        let user = Origin::user();
        let top = store.create(NOON, &new("top"), &user).unwrap();
        let child = store
            .create(
                NOON,
                &NewItem {
                    parent: Some(&top),
                    ..new("child")
                },
                &user,
            )
            .unwrap();
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        std::fs::remove_dir_all(dir.join(child.as_str())).unwrap();
        let loaded = TodoStore::load(&dir);
        assert_eq!(loaded.roots(), [top]);
        assert!(loaded.item(&child).is_none());
    }

    #[test]
    fn nothing_is_created_without_a_title_a_known_parent_or_a_directory() {
        let (_tmp, mut store) = store();
        assert!(store.create(NOON, &new("  "), &Origin::user()).is_err());
        let ghost = TodoId::new("todo-1999-01-01-00-00");
        let orphan = NewItem {
            parent: Some(&ghost),
            ..new("t")
        };
        assert!(store.create(NOON, &orphan, &Origin::user()).is_err());
        assert!(store.set_title(&ghost, "x", &Origin::user(), NOON).is_err());
        let mut without_dir = TodoStore::default();
        assert!(
            without_dir
                .create(NOON, &new("t"), &Origin::user())
                .is_err()
        );
    }

    #[test]
    fn every_change_moves_the_revision_and_a_reloaded_store_never_reuses_one() {
        let (tmp, mut store) = store();
        let fresh = store.revision();
        assert_eq!(fresh, store.revision());
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        let mut seen = vec![fresh, store.revision()];
        store.set_body(&id, "b", &Origin::user(), NOON).unwrap();
        seen.push(store.revision());
        store.add_comment(&id, "c", &Origin::user(), NOON).unwrap();
        seen.push(store.revision());
        store.delete_comment(&id, 2, &Origin::user(), NOON).unwrap();
        seen.push(store.revision());
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        seen.push(TodoStore::load(&dir).revision());
        let mut unique = seen.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), seen.len(), "{seen:?}");
    }

    #[test]
    fn the_next_id_skips_a_directory_written_after_the_load() {
        let (tmp, mut store) = store();
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        let taken = TodoStore::load(&dir)
            .create(NOON, &new("elsewhere"), &Origin::user())
            .unwrap();
        let next = store.create(NOON, &new("here"), &Origin::user()).unwrap();
        assert_ne!(next, taken);
        assert_eq!(TodoStore::load(&dir).items().count(), 2);
    }

    #[test]
    fn the_next_id_never_reuses_a_closed_items() {
        let (tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        store
            .set_status(&id, Status::Closed, None, &Origin::user(), NOON)
            .unwrap();
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().join("todos")).unwrap();
        let mut reloaded = TodoStore::load(&dir);
        let next = reloaded.create(NOON, &new("u"), &Origin::user()).unwrap();
        assert_ne!(next, id);
        assert_eq!(reloaded.items().count(), 2);
    }

    #[test]
    fn apply_refuses_the_whole_change_when_one_part_is_refused() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &Origin::user()).unwrap();
        store
            .set_priority(&id, Priority::P1, None, &Origin::user(), NOON)
            .unwrap();
        let before = events(&store, &id);
        let changes = Changes {
            title: Some("renamed"),
            summary: Some("new summary"),
            priority: Some(Priority::P3),
            priority_reason: Some("meh"),
            ..Changes::default()
        };
        let refused = refusal(store.apply(&id, &changes, &agent(), NOON).map(|_| ()));
        assert!(refused.contains("user set this priority"), "{refused}");
        let item = store.item(&id).unwrap();
        assert_eq!((item.title.as_str(), item.summary.as_str()), ("t", "sum"));
        assert_eq!(events(&store, &id), before);
    }

    #[test]
    fn apply_writes_one_event_per_change_that_did_something() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        let before = events(&store, &id).len();
        let changes = Changes {
            title: Some("t"),
            summary: Some("other"),
            body: Some("another body"),
            status: Some(Status::Todo),
            status_reason: Some("real\nreally"),
            ..Changes::default()
        };
        let done = store.apply(&id, &changes, &agent(), NOON).unwrap();
        assert_eq!(done, ["summary", "body", "status"]);
        let events = events(&store, &id);
        assert_eq!(events.len(), before + 3, "{events:?}");
        assert!(
            events
                .iter()
                .any(|e| e == "status backlog -> todo: real really")
        );
        let loaded = TodoStore::load(&store.dir);
        assert_eq!(loaded.item(&id).unwrap().summary, "other");
        assert_eq!(loaded.body(&id), "another body");
    }

    #[test]
    fn a_silent_change_records_no_event() {
        let (_tmp, mut store) = store();
        let id = store.create(NOON, &new("t"), &agent()).unwrap();
        let before = events(&store, &id);
        let changes = Changes {
            title: Some("label"),
            summary: Some("a summary"),
            silent: true,
            ..Changes::default()
        };
        let done = store.apply(&id, &changes, &agent(), NOON).unwrap();
        assert_eq!(done, ["title", "summary"]);
        assert_eq!(store.item(&id).unwrap().title, "label");
        assert_eq!(events(&store, &id), before);
    }
}
